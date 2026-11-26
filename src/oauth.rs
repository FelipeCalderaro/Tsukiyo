//! Tracker OAuth callback catcher. AniList etc. redirect to https://suwayomi.org/tracker-oauth, whose script reads
//! `state` (query, or the hash turned into a query), parses {redirectUrl, clientName} and sets
//! `location.href = redirectUrl + "?access_token=…&state=…"` (verified in its JS bundle, 2026-11-26). We send the
//! same state shape as Suwayomi-WebUI with redirectUrl pointing at a one-shot loopback listener, so the token
//! arrives as a query string. If a token ever arrives only in a fragment (never sent to servers), a tiny page
//! hands `location.href` back via /done.
use crate::backend::Result;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const PATH: &str = "/tracker/login/oauth";
const PAGE: &str = "<!doctype html><meta charset=utf-8><title>Manga Desktop</title>\
<body style='font:16px monospace;background:#0e0e0d;color:#edeae2;padding:48px'>[RUN] finishing login…\
<script>fetch('/done?u='+encodeURIComponent(location.href)).then(r=>{document.body.textContent=r.ok?'[OK] Logged in. You can close this tab.':'[ERR] Login failed, see the app.'})</script>";

pub fn pct_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 3 <= b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Bind on loopback; returns the listener and the auth URL with our `state` appended.
pub fn prepare(auth_url: &str, tracker_id: i64, tracker_name: &str) -> Result<(TcpListener, String)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let state = serde_json::json!({
        "redirectUrl": format!("http://127.0.0.1:{port}{PATH}"),
        "clientName": "Manga Desktop",
        "trackerId": tracker_id,
        "trackerName": tracker_name,
    });
    let sep = if auth_url.contains('?') { '&' } else { '?' };
    Ok((listener, format!("{auth_url}{sep}state={}", pct_encode(&state.to_string()))))
}

/// Serve the bridge page until the browser reports back its full URL (with the fragment), or time out / cancel.
pub fn wait(listener: TcpListener, cancel: Arc<AtomicBool>) -> Result<String> {
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
        let (mut stream, _) = match listener.accept() {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        let target = line.split_whitespace().nth(1).unwrap_or("/");
        if let Some(q) = target.strip_prefix("/done?u=") {
            let url = pct_decode(q.split('&').next().unwrap_or(""));
            let ok = url.contains("access_token=") || url.contains("code=");
            let status = if ok { "200 OK" } else { "400 Bad Request" };
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            if ok {
                return Ok(url);
            }
        } else if target.starts_with(PATH) && (target.contains("access_token=") || target.contains("code=")) {
            let done = "<!doctype html><meta charset=utf-8><body style='font:16px monospace;background:#0e0e0d;color:#edeae2;padding:48px'>[OK] Logged in. You can close this tab.";
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{done}", done.len());
            return Ok(format!("http://127.0.0.1:{port}{target}"));
        } else if target.starts_with(PATH) {
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{PAGE}", PAGE.len());
        } else {
            let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    }
    Err("login window closed or timed out".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_callback() {
        let s = r#"{"redirectUrl":"http://127.0.0.1:1/x","n":"Ani List"}"#;
        assert_eq!(pct_decode(&pct_encode(s)), s);
        let (l, url) = prepare("https://anilist.co/api/v2/oauth/authorize?client_id=1&response_type=token", 2, "AniList").unwrap();
        assert!(url.contains("&state=%7B%22clientName%22") || url.contains("&state=%7B"));
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || wait(l, Arc::new(AtomicBool::new(false))));
        let get = |path: &str| {
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut r = String::new();
            let _ = std::io::Read::read_to_string(&mut s, &mut r);
            r
        };
        assert!(get("/tracker/login/oauth").contains("location.href"), "fragment fallback page");
        let cb = format!("http://127.0.0.1:{port}/tracker/login/oauth?state=x#access_token=abc&token_type=Bearer");
        assert!(get(&format!("/done?u={}", pct_encode(&cb))).starts_with("HTTP/1.1 200"));
        assert_eq!(t.join().unwrap().unwrap(), cb);

        // The real path: suwayomi.org forwards with the token as a query string.
        let (l, _) = prepare("https://x/a?b=1", 2, "AniList").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || wait(l, Arc::new(AtomicBool::new(false))));
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET /tracker/login/oauth?access_token=tok&state=%7B%7D HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        assert_eq!(t.join().unwrap().unwrap(), format!("http://127.0.0.1:{port}/tracker/login/oauth?access_token=tok&state=%7B%7D"));
    }
}
