//! Suwayomi lifecycle (SPEC §6.1) and the few GraphQL calls the app uses (§6.3).
use serde_json::{Value, json};
use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone)]
pub struct Client {
    port: String,
    agent: ureq::Agent,
    /// "Basic …" header when the backend's authMode is BASIC_AUTH (shared by every clone).
    auth: std::sync::Arc<std::sync::RwLock<Option<String>>>,
}

/// What went wrong, without graphql-java's preamble and the stack trace Suwayomi appends.
fn error_text(m: &str) -> &str {
    let line = m.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("GraphQL error");
    line.strip_prefix("Exception while fetching data (").and_then(|r| r.split_once(") : ")).map_or(line, |x| x.1)
}

#[cfg(test)]
#[test]
fn error_text_drops_the_trace() {
    assert_eq!(error_text("Exception while fetching data (/fetchChapters) : Collection is empty.\n\njava.util.X: Collection is empty.\n\tat a.b(C.kt:1)"), "Collection is empty.");
    assert_eq!(error_text("Sync is disabled"), "Sync is disabled");
    assert_eq!(error_text(""), "GraphQL error");
}

fn arr(v: Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a,
        _ => vec![],
    }
}

impl Client {
    pub fn new(port: &str) -> Self {
        // WebView-backed sources (e.g. Comix) can take ~2 min for one chapter-list fetch; 120 s cut them off.
        let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(300))).build().into();
        Client { port: port.to_string(), agent, auth: Default::default() }
    }

    pub fn set_auth(&self, user_pass: Option<(&str, &str)>) {
        *self.auth.write().unwrap() = user_pass.map(|(u, p)| format!("Basic {}", gtk::glib::base64_encode(format!("{u}:{p}").as_bytes())));
    }

    fn authed<B>(&self, req: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        match self.auth.read().unwrap().as_deref() {
            Some(h) => req.header("Authorization", h),
            None => req,
        }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn gql(&self, query: &str, variables: Value) -> Result<Value> {
        let mut v: Value = self
            .authed(self.agent.post(format!("{}/api/graphql", self.base())))
            .send_json(json!({ "query": query, "variables": variables }))?
            .body_mut()
            .read_json()?;
        if let Some(e) = v["errors"].get(0) {
            return Err(error_text(e["message"].as_str().unwrap_or("GraphQL error")).into());
        }
        if cfg!(debug_assertions) && std::env::var_os("MD_DEMO").is_some() {
            demo(&mut v["data"]);
        }
        Ok(v["data"].take())
    }

    /// GraphQL multipart upload (graphql-multipart-request-spec): one file bound to `$var`.
    pub fn upload(&self, query: &str, var: &str, filename: &str, file: Vec<u8>) -> Result<Value> {
        let boundary = format!("md{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos());
        let ops = json!({ "query": query, "variables": { var: null } });
        let map = json!({ "0": [format!("variables.{var}")] });
        let safe_name: String = filename.chars().filter(|c| !matches!(c, '"' | '\r' | '\n' | '\\')).collect();
        let mut body = Vec::with_capacity(file.len() + 1024);
        for (name, val) in [("operations", ops.to_string()), ("map", map.to_string())] {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{val}\r\n").as_bytes());
        }
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"0\"; filename=\"{safe_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
        body.extend(file);
        body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
        let mut v: Value = self
            .authed(self.agent.post(format!("{}/api/graphql", self.base())))
            .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
            .send(&body[..])?
            .body_mut()
            .read_json()?;
        if let Some(e) = v["errors"].get(0) {
            return Err(e["message"].as_str().unwrap_or("GraphQL error").into());
        }
        Ok(v["data"].take())
    }

    /// Page/thumbnail bytes; backend serves relative paths, extensions may hand back absolute URLs.
    pub fn bytes(&self, path: &str) -> Result<Vec<u8>> {
        if let (true, Some(n), Some(dir)) = (cfg!(debug_assertions), path.strip_prefix("demo-cover:"), std::env::var_os("MD_DEMO")) {
            return Ok(std::fs::read(std::path::Path::new(&dir).join(format!("cover-{n}.jpg")))?);
        }
        let url = if path.starts_with('/') { format!("{}{path}", self.base()) } else { path.to_string() };
        // Only our own backend gets the credentials, never an extension's absolute URL.
        let req = self.agent.get(&url);
        let req = if path.starts_with('/') { self.authed(req) } else { req };
        Ok(req.call()?.body_mut().with_config().limit(64 << 20).read_to_vec()?)
    }

    pub fn ready(&self) -> bool {
        self.gql("{aboutServer{version}}", json!({})).is_ok()
    }

    pub fn sources(&self) -> Result<Vec<Value>> {
        Ok(arr(self.gql("{sources{nodes{id displayName}}}", json!({}))?["sources"]["nodes"].take()))
    }

    pub fn search(&self, source: &str, query: &str) -> Result<Vec<Value>> {
        let q = "mutation($s:LongString!,$q:String){fetchSourceManga(input:{source:$s,type:SEARCH,page:1,query:$q}){mangas{id title}}}";
        Ok(arr(self.gql(q, json!({ "s": source, "q": query }))?["fetchSourceManga"]["mangas"].take()))
    }

    /// Newest first (backend returns ascending sourceOrder, i.e. oldest first).
    pub fn chapters(&self, manga: i64) -> Result<Vec<Value>> {
        let q = "mutation($i:Int!){fetchMangaAndChapters(input:{id:$i,fetchManga:true,fetchChapters:true}){chapters{id name isDownloaded}}}";
        let mut c = arr(self.gql(q, json!({ "i": manga }))?["fetchMangaAndChapters"]["chapters"].take());
        c.reverse();
        Ok(c)
    }

    fn is_downloaded(&self, chapter: i64) -> Result<bool> {
        let d = self.gql("query($c:Int!){chapter(id:$c){isDownloaded}}", json!({ "c": chapter }))?;
        Ok(d["chapter"]["isDownloaded"].as_bool() == Some(true))
    }

    /// Enqueue and block until the chapter is on disk.
    pub fn download(&self, chapter: i64) -> Result<()> {
        if self.is_downloaded(chapter)? {
            return Ok(());
        }
        self.gql("mutation($c:Int!){enqueueChapterDownload(input:{id:$c}){clientMutationId}}", json!({ "c": chapter }))?;
        // startDownloader times out (30s) when the chapter finishes before the downloader reports STARTED; the poll is the real check.
        if let Err(e) = self.gql("mutation{startDownloader(input:{}){clientMutationId}}", json!({})) {
            if !e.to_string().contains("Timed out") {
                return Err(e);
            }
        }
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(600) {
            if self.is_downloaded(chapter)? {
                return Ok(());
            }
            let q = self.gql("{downloadStatus{queue{state tries chapter{id}}}}", json!({}))?;
            let entry = arr(q["downloadStatus"]["queue"].clone()).into_iter().find(|d| d["chapter"]["id"].as_i64() == Some(chapter));
            match entry {
                Some(d) if d["state"] == "ERROR" => return Err(format!("download failed after {} tries", d["tries"]).into()),
                None if !self.is_downloaded(chapter)? => return Err("download was removed from the queue".into()),
                _ => sleep(Duration::from_secs(1)),
            }
        }
        Err("download not finished after 10 min".into())
    }

    /// Push the manga's read progress to its bound trackers (AniList, MAL…). Suwayomi does not do this on
    /// updateChapter by itself (verified 2026-11-26), so call it after every read-state change.
    pub fn track_progress(&self, manga: i64) -> Result<Value> {
        self.gql("mutation($m:Int!){trackProgress(input:{mangaId:$m}){clientMutationId}}", json!({ "m": manga }))
    }

    pub fn pages(&self, chapter: i64) -> Result<Vec<String>> {
        let d = self.gql("mutation($c:Int!){fetchChapterPages(input:{chapterId:$c}){pages}}", json!({ "c": chapter }))?;
        Ok(arr(d["fetchChapterPages"]["pages"].clone()).into_iter().filter_map(|p| p.as_str().map(String::from)).collect())
    }
}

pub fn data_dir() -> PathBuf {
    let base = env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    base.join("tsukiyo")
}

/// Stop backends whose command line names our data dir. Returns false if none was found.
fn stop_orphan(data: &Path) -> bool {
    let needle = format!(".rootDir={}\0", data.display());
    let pids: Vec<String> = fs::read_dir("/proc").into_iter().flatten().flatten()
        .filter(|e| fs::read(e.path().join("cmdline")).is_ok_and(|c| String::from_utf8_lossy(&c).contains(&needle)))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    if pids.is_empty() {
        return false;
    }
    for sig in ["-TERM", "-KILL"] {
        let _ = Command::new("kill").arg(sig).args(&pids).status();
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(10) {
            if pids.iter().all(|p| !Path::new("/proc").join(p).exists()) {
                return true;
            }
            sleep(Duration::from_millis(200));
        }
    }
    true
}

/// Owns the backend process when we spawned it; dropping it shuts the backend down.
pub struct Backend {
    child: Option<Child>,
    _lock: Option<File>,
}

impl Backend {
    /// Reuse a backend already answering on the port, else spawn the bundled one and wait until ready.
    /// Whoever owns our backend holds `.lock` (this app or scripts/run-backend.sh). One answering while the lock is
    /// free is an orphan of a crashed/killed app, possibly running from an unmounted AppImage, so it gets replaced.
    pub fn start(client: &Client, cfg: &crate::config::Config) -> Result<Self> {
        let data = data_dir().join("backend");
        fs::create_dir_all(&data)?;
        let lock = File::create(data.join(".lock"))?;
        if lock.try_lock().is_err() {
            if client.ready() {
                return Ok(Backend { child: None, _lock: None });
            }
            return Err(format!("{} is held by another process but no backend answers on port {}", data.join(".lock").display(), client.port).into());
        }
        if client.ready() && !stop_orphan(&data) {
            return Ok(Backend { child: None, _lock: None }); // not ours (e.g. a user-run Suwayomi): reuse as before
        }
        // shortcut: dev default points at the repo's runtime/, AppRun sets MANGA_RUNTIME_DIR once packaged (Phase 6).
        let root = PathBuf::from(env::var("MANGA_RUNTIME_DIR").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/runtime/suwayomi").into()));
        let log_path = data.join("stdout.log");
        let log = File::create(&log_path)?;
        let p = "-Dsuwayomi.tachidesk.config.server";
        let mut cmd = Command::new(root.join("jre/bin/java"));
        if let Some(heap) = &cfg.jvm_max_heap {
            cmd.arg(format!("-Xmx{heap}"));
        }
        let ip = if cfg.remote_access { "0.0.0.0" } else { "127.0.0.1" }; // upstream default is 0.0.0.0
        let mut child = cmd
            .current_dir(&root)
            .env("LD_PRELOAD", root.join("bin/catch_abort.so"))
            .arg(format!("{p}.rootDir={}", data.display()))
            .arg(format!("{p}.ip={ip}"))
            .arg(format!("{p}.port={}", client.port))
            .arg(format!("{p}.initialOpenInBrowserEnabled=false"))
            .arg(format!("{p}.systemTrayEnabled=false"))
            .args(["-jar", "bin/Suwayomi-Server.jar"])
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .map_err(|e| format!("cannot start backend in {}: {e} (run scripts/download-backend.sh)", root.display()))?;
        let t = Instant::now();
        while !client.ready() {
            if let Some(s) = child.try_wait()? {
                return Err(format!("backend exited early ({s}), see {}", log_path.display()).into());
            }
            if t.elapsed() > Duration::from_secs(180) {
                let _ = child.kill();
                return Err("backend not ready after 180s".into());
            }
            sleep(Duration::from_millis(500));
        }
        Ok(Backend { child: Some(child), _lock: Some(lock) })
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let Some(c) = &mut self.child else { return };
        // SIGTERM lets the JVM run its shutdown hooks (DB flush); std's kill() is SIGKILL.
        let _ = Command::new("kill").arg(c.id().to_string()).status();
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(15) {
            if matches!(c.try_wait(), Ok(Some(_))) {
                return;
            }
            sleep(Duration::from_millis(200));
        }
        let _ = c.kill();
        let _ = c.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs runtime/ (scripts/download-backend.sh) and a free port. `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn starts_answers_and_stops() {
        let c = Client::new("4599");
        let b = Backend::start(&c, &crate::config::Config { port: "4599".into(), remote_access: false, jvm_max_heap: None, auth: None }).unwrap();
        assert!(b.child.is_some(), "port 4599 already had a backend");
        assert!(!c.sources().unwrap().is_empty());
        drop(b);
        assert!(!c.ready(), "backend still answering after drop");
    }

    /// Restore a real backup through the app's upload path: `MD_RESTORE=/path/x.tachibk cargo test restore_file -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn restore_file() {
        let path = std::env::var("MD_RESTORE").expect("set MD_RESTORE");
        let c = Client::new("4567");
        let v = c.upload("mutation($b:Upload!){restoreBackup(input:{backup:$b}){id}}", "b", "restore.tachibk", fs::read(&path).unwrap()).unwrap();
        let id = v["restoreBackup"]["id"].as_str().unwrap().to_string();
        for _ in 0..1200 {
            let st = c.gql("query($i:String!){restoreStatus(id:$i){state mangaProgress totalManga}}", json!({"i": id})).unwrap();
            let s = &st["restoreStatus"];
            match s["state"].as_str().unwrap() {
                "SUCCESS" => {
                    let n = c.gql("{mangas(condition:{inLibrary:true}){totalCount}}", json!({})).unwrap();
                    return println!("restore ok; library now has {} manga", n["mangas"]["totalCount"]);
                }
                "FAILURE" => panic!("restore failed at {}/{}", s["mangaProgress"], s["totalManga"]),
                _ => sleep(Duration::from_millis(500)),
            }
        }
        panic!("restore did not finish in 10 min");
    }

    /// Needs a backend on 4567. Exercises the hand-built multipart upload: create a backup, restore it.
    #[test]
    #[ignore]
    fn backup_roundtrip() {
        let c = Client::new("4567");
        let url = c.gql("mutation{createBackup(input:{}){url}}", json!({})).unwrap()["createBackup"]["url"].as_str().unwrap().to_string();
        let bytes = c.bytes(&url).unwrap();
        assert!(bytes.len() > 20, "backup too small");
        let v = c.upload("mutation($b:Upload!){restoreBackup(input:{backup:$b}){id}}", "b", "test.tachibk", bytes).unwrap();
        let id = v["restoreBackup"]["id"].as_str().unwrap().to_string();
        for _ in 0..120 {
            let st = c.gql("query($i:String!){restoreStatus(id:$i){state}}", json!({"i": id})).unwrap();
            match st["restoreStatus"]["state"].as_str().unwrap() {
                "SUCCESS" => return,
                "FAILURE" => panic!("restore failed"),
                _ => sleep(Duration::from_millis(500)),
            }
        }
        panic!("restore did not finish");
    }
}

/// Dev-only MD_DEMO=<dir>, for README screenshots: sources become "Source A, B…", scanlator names and extension
/// icons go, and each cover becomes one of <dir>/cover-0..11.jpg, so no real cover art or source name shows.
fn demo(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                match (k.as_str(), x.as_str()) {
                    ("displayName", Some(n)) => {
                        let h = n.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
                        *x = Value::String(format!("Source {}", (b'A' + (h % 26) as u8) as char));
                    }
                    ("thumbnailUrl", Some(u)) if !u.is_empty() => {
                        let h = u.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
                        *x = Value::String(format!("demo-cover:{}", h % 12));
                    }
                    ("scanlator" | "iconUrl", Some(_)) => *x = Value::String(String::new()),
                    _ => demo(x),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(demo),
        _ => {}
    }
}
