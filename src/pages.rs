//! Where reader pages come from: backend URLs, a local CBZ/ZIP, a CBR/RAR/CB7/CBT (libarchive), or an image directory (SPEC §9.2, §9.5, §16.4).
use crate::backend::{Client, Result};
use std::cmp::Ordering;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

const IMAGE_EXT: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "avif", "bmp", "jxl"];
/// Per-entry decompressed size limit and max compression ratio (decompression-bomb guard).
const MAX_ENTRY: u64 = 128 << 20;
const MAX_RATIO: u64 = 100;

pub enum Pages {
    Remote(Vec<String>),
    Archive(PathBuf, Vec<String>),
    /// RAR (incl. RAR5), 7z, tar via the system libarchive.
    Libarchive(PathBuf, Vec<String>),
    Dir(Vec<PathBuf>),
    /// Several chapters back to back (continuous vertical reading). Appending keeps earlier indices stable.
    Concat(Vec<std::sync::Arc<Pages>>),
}

const LIBARCHIVE_EXT: &[&str] = &["cbr", "rar", "cb7", "7z", "cbt", "tar"];

/// Write sink that refuses more than MAX_ENTRY bytes (libarchive formats don't all declare sizes up front).
struct Capped(Vec<u8>);
impl std::io::Write for Capped {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if (self.0.len() + b.len()) as u64 > MAX_ENTRY {
            return Err(std::io::Error::other("archive entry too large"));
        }
        self.0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn is_image(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    !name.starts_with("__MACOSX/") && !base.starts_with('.') && base.rsplit_once('.').is_some_and(|(_, e)| IMAGE_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

/// Natural order: "2.png" < "10.png", case-insensitive.
pub fn natcmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let na = a.iter().take_while(|c| c.is_ascii_digit()).count();
                let nb = b.iter().take_while(|c| c.is_ascii_digit()).count();
                let (da, db) = (trim_zeros(&a[..na]), trim_zeros(&b[..nb]));
                let o = da.len().cmp(&db.len()).then(da.cmp(db));
                if o != Ordering::Equal {
                    return o;
                }
                (a, b) = (&a[na..], &b[nb..]);
            }
            (Some(x), Some(y)) => {
                let o = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                (a, b) = (&a[1..], &b[1..]);
            }
        }
    }
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let n = d.iter().take_while(|&&c| c == b'0').count().min(d.len().saturating_sub(1));
    &d[n..]
}

impl Pages {
    /// A local CBZ/ZIP or a directory of images.
    pub fn open(path: &Path) -> Result<Pages> {
        let mut names: Vec<String>;
        if path.is_dir() {
            names = std::fs::read_dir(path)?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| is_image(n)).collect();
            names.sort_by(|a, b| natcmp(a, b));
            if names.is_empty() {
                return Err(format!("no images in {}", path.display()).into());
            }
            return Ok(Pages::Dir(names.into_iter().map(|n| path.join(n)).collect()));
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if LIBARCHIVE_EXT.contains(&ext.as_str()) {
            names = compress_tools::list_archive_files(File::open(path)?).map_err(|e| format!("{}: unreadable archive ({e})", path.display()))?;
            names.retain(|n| is_image(n));
            names.sort_by(|a, b| natcmp(a, b));
            if names.is_empty() {
                return Err(format!("no images in {}", path.display()).into());
            }
            return Ok(Pages::Libarchive(path.to_path_buf(), names));
        }
        let zip = zip::ZipArchive::new(File::open(path)?).map_err(|e| format!("{}: not a readable ZIP/CBZ ({e})", path.display()))?;
        names = zip.file_names().filter_map(|n| n.ok()).filter(|n| is_image(n)).map(|n| n.into_owned()).collect();
        names.sort_by(|a, b| natcmp(a, b));
        if names.is_empty() {
            return Err(format!("no images in {}", path.display()).into());
        }
        Ok(Pages::Archive(path.to_path_buf(), names))
    }

    pub fn len(&self) -> usize {
        match self {
            Pages::Remote(v) => v.len(),
            Pages::Archive(_, v) | Pages::Libarchive(_, v) => v.len(),
            Pages::Dir(v) => v.len(),
            Pages::Concat(v) => v.iter().map(|p| p.len()).sum(),
        }
    }

    pub fn load(&self, client: &Client, i: usize) -> Result<Vec<u8>> {
        match self {
            Pages::Remote(urls) => client.bytes(&urls[i]),
            Pages::Concat(parts) => {
                let mut i = i;
                for p in parts {
                    if i < p.len() {
                        return p.load(client, i);
                    }
                    i -= p.len();
                }
                Err("page index out of range".into())
            }
            Pages::Dir(paths) => {
                let p = &paths[i];
                if p.metadata()?.len() > MAX_ENTRY {
                    return Err(format!("{} is larger than {} MB", p.display(), MAX_ENTRY >> 20).into());
                }
                Ok(std::fs::read(p)?)
            }
            Pages::Libarchive(path, names) => {
                let mut out = Capped(Vec::new());
                compress_tools::uncompress_archive_file(File::open(path)?, &mut out, &names[i]).map_err(|e| format!("{}: {e}", names[i]))?;
                Ok(out.0)
            }
            Pages::Archive(path, names) => {
                // shortcut: reopens the archive per page (central directory re-read); keep a ZipArchive per reader if profiling shows it matters.
                let mut zip = zip::ZipArchive::new(File::open(path)?)?;
                let entry = zip.by_name(&names[i])?;
                let (size, packed) = (entry.size(), entry.compressed_size().max(1));
                if size > MAX_ENTRY || size / packed > MAX_RATIO {
                    return Err(format!("refusing archive entry {} ({size} bytes, ratio {})", names[i], size / packed).into());
                }
                let mut buf = Vec::with_capacity(size as usize);
                entry.take(MAX_ENTRY + 1).read_to_end(&mut buf)?;
                if buf.len() as u64 > MAX_ENTRY {
                    return Err("archive entry exceeds its declared size".into());
                }
                Ok(buf)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn natural_sort() {
        let mut v = vec!["p10.png", "p2.png", "P1.png", "p02b.png", "a/p3.jpg", "p002.png"];
        v.sort_by(|a, b| natcmp(a, b));
        assert_eq!(v, ["a/p3.jpg", "P1.png", "p2.png", "p002.png", "p02b.png", "p10.png"]);
    }

    #[test]
    fn libarchive_tar_and_size_cap() {
        let dir = std::env::temp_dir().join(format!("md-cbt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.cbt");
        let st = std::process::Command::new("tar").current_dir(&dir).args(["-cf", "t.cbt"]).args({
            for (n, len) in [("10.png", 5usize), ("2.png", 5), ("big.png", (MAX_ENTRY + 1) as usize)] {
                std::fs::write(dir.join(n), vec![7u8; len]).unwrap();
            }
            ["10.png", "2.png", "big.png"]
        }).status().unwrap();
        assert!(st.success());
        let p = Pages::open(&path).unwrap();
        let Pages::Libarchive(_, names) = &p else { panic!() };
        assert_eq!(names, &["2.png", "10.png", "big.png"]);
        let c = Client::new("1");
        assert_eq!(p.load(&c, 0).unwrap(), vec![7; 5]);
        assert!(p.load(&c, 2).is_err(), "entry over MAX_ENTRY must be refused");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn archive_order_filter_and_bomb_guard() {
        let path = std::env::temp_dir().join(format!("md-test-{}.cbz", std::process::id()));
        let mut w = zip::ZipWriter::new(File::create(&path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for (name, data) in [("10.png", vec![1u8; 10]), ("2.png", vec![2; 10]), ("__MACOSX/._1.png", vec![0; 4]), ("ComicInfo.xml", vec![0; 4]), ("bomb.png", vec![0; 20 << 20])] {
            w.start_file(name, o).unwrap();
            w.write_all(&data).unwrap();
        }
        w.finish().unwrap();
        let p = Pages::open(&path).unwrap();
        let Pages::Archive(_, names) = &p else { panic!() };
        assert_eq!(names, &["2.png", "10.png", "bomb.png"]);
        let c = Client::new("1");
        assert_eq!(p.load(&c, 0).unwrap(), vec![2; 10]);
        assert!(p.load(&c, 2).unwrap_err().to_string().contains("refusing"));
        std::fs::remove_file(path).unwrap();
    }
}
