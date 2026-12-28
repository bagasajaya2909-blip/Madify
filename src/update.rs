//! Pembaruan: baca rilis terbaru di GitHub, unduh installernya, dan cocokkan sidik SHA-256.
//! Jika Velora yang sedang berjalan sudah ditandatangani Authenticode, installer baru wajib lolos WinVerifyTrust.
//! Alamat repo diambil dari `repository` di Cargo.toml.
use crate::google::{http, http_max, random_hex, sha256, sha256_reader};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Security::WinTrust::{
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO,
    WTD_CHOICE_FILE, WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};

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

const SETUP: &str = "Velora-Setup.exe";
const MAX_INSTALLER: usize = 200_000_000;

fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn ct_eq_hex(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x.to_ascii_lowercase() ^ y.to_ascii_lowercase();
    }
    diff == 0
}

fn is_pe(raw: &[u8]) -> bool {
    raw.len() >= 2 && raw[0] == b'M' && raw[1] == b'Z'
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// True bila Windows menerima tanda tangan Authenticode berkas ini.
pub fn authenticode_ok(path: &Path) -> bool {
    let wide = wide_path(path);
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    data.Anonymous.pFile = &mut file;
    // SAFETY: `wide`, `file`, dan `data` hidup selama panggilan; WinVerifyTrust hanya membaca path UTF-16.
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe { WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _) };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    let _ = unsafe { WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _) };
    status == 0
}

/// (alamat API rilis, awalan alamat unduhan yang dipercaya)
pub fn source() -> Option<(String, String)> {
    if let Some(t) = option_env!("VELORA_UJI_UPDATE") {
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
    if !valid_sha256(sha) {
        return None;
    }
    let ok = url.to_ascii_lowercase().starts_with(&trusted.to_ascii_lowercase());
    ok.then(|| News { version: tag.trim_start_matches(['v', 'V']).into(), url: url.into(), sha: sha.to_ascii_lowercase() })
}

/// Unduh installer ke `dir`. Berkas yang sidiknya tidak cocok atau bukan PE tidak pernah ditulis.
pub fn fetch(n: &News, dir: &Path) -> Result<(PathBuf, String), String> {
    if !valid_sha256(&n.sha) {
        return Err("SHA-256".into());
    }
    let raw = http_max("GET", &n.url, "", &[], MAX_INSTALLER)?;
    if !is_pe(&raw) {
        return Err("PE".into());
    }
    let got: String = sha256(&raw).iter().map(|b| format!("{b:02x}")).collect();
    if !ct_eq_hex(&got, &n.sha) {
        return Err("SHA-256".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let ver: String = n.version.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let file = dir.join(format!("Velora-Setup-{ver}-{}.exe", random_hex(4)));
    std::fs::write(&file, raw).map_err(|e| e.to_string())?;
    Ok((file, n.sha.clone()))
}

/// Pastikan berkas installer di disk belum berubah sambil menguncinya dari penulisan, lalu jalankan.
pub fn launch_verified(file: &Path, expected_sha: &str, current_exe: &Path) -> Result<(), String> {
    if !valid_sha256(expected_sha) {
        return Err("SHA-256".into());
    }
    const FILE_SHARE_READ: u32 = 1;
    let mut locked = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(file)
        .map_err(|e| e.to_string())?;
    let meta_len = locked.metadata().map_err(|e| e.to_string())?.len();
    if meta_len > MAX_INSTALLER as u64 {
        return Err("terlalu besar".into());
    }
    let (digest, total, head) = sha256_reader(&mut locked, MAX_INSTALLER)?;
    if total < 2 || !is_pe(&head) {
        return Err("PE".into());
    }
    let got: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if !ct_eq_hex(&got, expected_sha) {
        return Err("SHA-256".into());
    }
    // Rilis bertanda tangan menolak installer yang tidak lolos Authenticode.
    if authenticode_ok(current_exe) && !authenticode_ok(file) {
        return Err("Authenticode".into());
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
