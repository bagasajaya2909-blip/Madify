//! Pembaruan: baca rilis terbaru di GitHub, unduh installernya, dan cocokkan sidik SHA-256.
//! Alamat repo diambil dari `repository` di Cargo.toml.
use crate::google::{http, random_hex, sha256};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct News {
    pub version: String,
    url: String,
    sha: String,
}

pub enum Msg {
    News(News),
    Ready(PathBuf, String),
    Failed(String),
}

const SETUP: &str = "Madify-Setup.exe";

/// (alamat API rilis, awalan alamat unduhan yang dipercaya)
pub fn source() -> Option<(String, String)> {
    if let Some(t) = option_env!("MADIFY_UJI_UPDATE") {
        return Some((format!("{t}latest"), t.into())); // hanya untuk build uji
    }
    let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    let path = repo.strip_prefix("https://github.com/")?;
    Some((format!("https://api.github.com/repos/{path}/releases/latest"), format!("{repo}/releases/download/")))
}

fn numbers(v: &str) -> Option<[u32; 3]> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let mut n = [0; 3];
    for (i, p) in v.split('.').enumerate() {
        *n.get_mut(i)? = p.parse().ok()?;
    }
    Some(n)
}

/// Benar bila `new` lebih baru dari `now`. Versi yang tidak terbaca dianggap tidak baru.
fn newer(new: &str, now: &str) -> bool {
    matches!((numbers(new), numbers(now)), (Some(a), Some(b)) if a > b)
}

/// Rilis terbaru, bila lebih baru dari versi ini dan installernya punya sidik.
pub fn check(api: &str, trusted: &str) -> Option<News> {
    let raw = http("GET", api, "Accept: application/vnd.github+json", &[]).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let tag = v.get("tag_name")?.as_str()?;
    if !newer(tag, env!("CARGO_PKG_VERSION")) {
        return None;
    }
    let a = v.get("assets")?.as_array()?.iter().find(|a| a.get("name").and_then(|n| n.as_str()) == Some(SETUP))?;
    let url = a.get("browser_download_url")?.as_str()?;
    let sha = a.get("digest")?.as_str()?.strip_prefix("sha256:")?;
    let ok = url.to_ascii_lowercase().starts_with(&trusted.to_ascii_lowercase());
    ok.then(|| News { version: tag.trim_start_matches(['v', 'V']).into(), url: url.into(), sha: sha.to_ascii_lowercase() })
}

/// Unduh installer ke `dir`. Berkas yang sidiknya tidak cocok tidak pernah ditulis.
pub fn fetch(n: &News, dir: &Path) -> Result<(PathBuf, String), String> {
    let raw = http("GET", &n.url, "", &[])?;
    let got: String = sha256(&raw).iter().map(|b| format!("{b:02x}")).collect();
    if got != n.sha {
        return Err("SHA-256".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let ver: String = n.version.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let file = dir.join(format!("Madify-Setup-{ver}-{}.exe", random_hex(4)));
    std::fs::write(&file, raw).map_err(|e| e.to_string())?;
    Ok((file, n.sha.clone()))
}

/// Pastikan berkas installer di disk belum berubah sambil menguncinya dari penulisan, lalu jalankan.
pub fn launch_verified(file: &Path, expected_sha: &str, current_exe: &Path) -> Result<(), String> {
    const FILE_SHARE_READ: u32 = 1;
    let mut locked = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(file)
        .map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    locked.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let got: String = sha256(&raw).iter().map(|b| format!("{b:02x}")).collect();
    if got != expected_sha {
        return Err("SHA-256".into());
    }
    std::process::Command::new(file)
        .arg("--update")
        .arg(current_exe)
        .spawn()
        .map_err(|e| e.to_string())?;
    drop(locked);
    Ok(())
}

/// Bersihkan sisa installer pembaruan sebelumnya di folder data.
pub fn clean(dir: &Path) {
    let folder = dir.join("pembaruan");
    if let Ok(entries) = std::fs::read_dir(&folder) {
        for e in entries.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let _ = std::fs::remove_dir(folder);
}

#[cfg(test)]
#[path = "update_test.rs"]
mod tests;
