//! Pekerjaan nyata installer: berkas, pintasan, dan daftar aplikasi Windows. Semuanya per pengguna.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::{w, Interface, Result as Win, HSTRING, PCWSTR};
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;

static APP: &[u8] = include_bytes!("../../dist/Velora.exe");
const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Velora");
const HIDDEN: u32 = 0x0800_0000; // CREATE_NO_WINDOW

/// Aplikasinya sedang terbuka, jadi berkasnya tidak bisa diganti.
pub const BUSY: &str = "Tutup Velora dulu, lalu coba lagi";

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok().and_then(|p| unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        let pb = PathBuf::from(s);
        pb.is_absolute().then_some(pb)
    })
}

fn env(name: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| match name {
            "LOCALAPPDATA" => known_folder(&FOLDERID_LocalAppData),
            "APPDATA" => known_folder(&FOLDERID_RoamingAppData),
            _ => None,
        })
        .unwrap_or_default()
}
pub fn home() -> PathBuf {
    let base = env("LOCALAPPDATA");
    if base.is_absolute() { base.join("Programs").join("Velora") } else { PathBuf::new() }
}
pub fn data() -> PathBuf {
    let base = env("LOCALAPPDATA");
    if base.is_absolute() { base.join("Velora") } else { PathBuf::new() }
}
fn links() -> [Option<PathBuf>; 2] {
    let desk = known_folder(&FOLDERID_Desktop).map(|d| d.join("Velora Browser.lnk"));
    let start = {
        let base = env("APPDATA");
        base.is_absolute().then(|| base.join("Microsoft\\Windows\\Start Menu\\Programs\\Velora Browser.lnk"))
    };
    [desk, start]
}

/// WebView2 Runtime terpasang untuk semua pengguna atau pengguna ini.
pub fn has_webview() -> bool {
    let id = "Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    [(HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\"), (HKEY_LOCAL_MACHINE, "SOFTWARE\\"), (HKEY_CURRENT_USER, "Software\\")].iter().any(|(root, pre)| {
        let (mut b, mut n) = ([0u16; 64], 128u32);
        let k = HSTRING::from(format!("{pre}{id}"));
        let r = unsafe { RegGetValueW(*root, &k, w!("pv"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)) };
        let v = String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1).min(64)]);
        r.is_ok() && !v.is_empty() && v != "0.0.0.0"
    })
}

/// Cek apakah alat bantu (`yt-dlp.exe` atau `ffmpeg.exe`) sudah tersedia di folder Madify, PATH, atau WinGet.
pub fn has_tool(exe: &str) -> bool {
    if data().join("tools").join(exe).is_file() {
        return true;
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(exe).is_file() {
                return true;
            }
        }
    }
    env("LOCALAPPDATA").join("Microsoft\\WinGet\\Links").join(exe).is_file()
}

pub fn has_media_tools() -> (bool, bool) {
    (has_tool("yt-dlp.exe"), has_tool("ffmpeg.exe"))
}

/// Streaming pure-Rust SHA-256 (FIPS 180-4) agar verifikasi berkas besar (mis. FFmpeg ~90 MB) hanya memakai buffer 64 KB.
struct Sha256 {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    fn compress(h: &mut [u32; 8], chunk: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress(&mut self.h, &block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let block: [u8; 64] = data[..64].try_into().unwrap();
            Self::compress(&mut self.h, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            Self::compress(&mut self.h, &block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        Self::compress(&mut self.h, &block);
        let mut out = [0u8; 32];
        for (i, word) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

#[cfg(test)]
fn sha256(data: &[u8]) -> [u8; 32] {
    let mut s = Sha256::new();
    s.update(data);
    s.finalize()
}

#[cfg(test)]
fn sha256_hex(data: &[u8]) -> String {
    sha256(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn ct_eq_ascii_ci(a: &str, b: &str) -> bool {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x.to_ascii_lowercase() ^ y.to_ascii_lowercase();
    }
    diff == 0
}

fn parse_sha256_for(sums: &str, filename: &str) -> Option<String> {
    for line in sums.lines() {
        let mut it = line.split_whitespace();
        let Some(hash) = it.next() else { continue };
        let Some(name_raw) = it.next() else { continue };
        let name = name_raw.trim_start_matches('*').trim_start_matches("./");
        if is_sha256_hex(hash) && name.eq_ignore_ascii_case(filename) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn parse_single_sha256(text: &str) -> Option<String> {
    let hash = text.split_whitespace().next()?;
    is_sha256_hex(hash).then(|| hash.to_ascii_lowercase())
}

fn verify_file_sha256(path: &Path, expected_hex: &str) -> bool {
    use std::io::Read;
    if !is_sha256_hex(expected_hex) {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return false,
        }
    }
    let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    ct_eq_ascii_ci(&got, expected_hex)
}

fn system32_exe(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(name)
}

fn tar_entry_info(line: &str) -> Option<(u64, &str)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    let mut skip_cols = 8;
    let mut iter = trimmed.split_whitespace();
    let _mode = iter.next()?;
    let col1 = iter.next()?;
    let col2 = iter.next()?;
    let col3 = iter.next()?;
    let col4 = iter.next();
    let size = if col1.contains('/') && col3.contains('-') && col3.len() == 10 {
        skip_cols = 5;
        col2.parse::<u64>().unwrap_or(0)
    } else {
        col4.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0)
    };
    let mut idx = 0usize;
    let mut in_ws = false;
    let mut seen = 0usize;
    for (i, ch) in trimmed.char_indices() {
        if ch.is_whitespace() {
            in_ws = true;
        } else if in_ws {
            seen += 1;
            in_ws = false;
            if seen == skip_cols {
                idx = i;
                break;
            }
        }
    }
    if seen < skip_cols {
        return None;
    }
    Some((size, &trimmed[idx..]))
}

fn validate_tar_listing(listing: &str) -> Result<(), String> {
    const MAX_ENTRIES: usize = 5_000;
    const MAX_UNPACKED_BYTES: u64 = 512 * 1024 * 1024;
    let mut count = 0usize;
    let mut total = 0u64;
    for raw_line in listing.lines() {
        let line = raw_line.trim_start();
        if line.is_empty() {
            continue;
        }
        count += 1;
        if count > MAX_ENTRIES {
            return Err("Arsip memiliki terlalu banyak entri".into());
        }
        let first = line.chars().next().unwrap_or(' ');
        if matches!(first, 'l' | 'h' | 'L' | 'H') {
            return Err("Arsip mengandung symlink/hardlink".into());
        }
        let Some((sz, entry_path)) = tar_entry_info(line) else {
            return Err("Format entri arsip tidak dikenali".into());
        };
        total = total.saturating_add(sz);
        if total > MAX_UNPACKED_BYTES {
            return Err("Ukuran ekstraksi arsip melebihi batas".into());
        }
        if entry_path.is_empty()
            || entry_path.starts_with('/')
            || entry_path.starts_with('\\')
            || entry_path.contains(':')
            || entry_path.contains('\0')
        {
            return Err("Arsip mengandung path absolut atau tidak aman".into());
        }
        if entry_path.split(['/', '\\']).any(|seg| seg == "..") {
            return Err("Arsip mengandung path traversal (..)".into());
        }
    }
    Ok(())
}

fn check_no_reparse_points(dir: &Path, depth: u32) -> Result<(), String> {
    if depth > 32 {
        return Err("Struktur folder arsip terlalu dalam".into());
    }
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            return Err("Arsip mengandung symlink".into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x0400 != 0 {
                return Err("Arsip mengandung reparse point".into());
            }
        }
        if meta.is_dir() {
            check_no_reparse_points(&path, depth + 1)?;
        }
    }
    Ok(())
}

fn extract_ffmpeg_zip(zip: &Path, ext_dir: &Path) -> Result<(), String> {
    let tar = system32_exe("tar.exe");
    let list_out = Command::new(&tar)
        .args(["-tvf", &zip.to_string_lossy()])
        .creation_flags(HIDDEN)
        .output()
        .map_err(|e| format!("Gagal memeriksa arsip ffmpeg: {e}"))?;
    if !list_out.status.success() {
        return Err("Arsip ffmpeg tidak dapat dibaca".into());
    }
    let listing = String::from_utf8_lossy(&list_out.stdout);
    validate_tar_listing(&listing)?;
    let _ = std::fs::create_dir_all(ext_dir);
    let status = Command::new(&tar)
        .args(["-xf", &zip.to_string_lossy(), "-C", &ext_dir.to_string_lossy()])
        .creation_flags(HIDDEN)
        .status()
        .map_err(|e| format!("Gagal mengekstrak ffmpeg: {e}"))?;
    if !status.success() {
        return Err(format!("Ekstraksi ffmpeg gagal ({status})"));
    }
    check_no_reparse_points(ext_dir, 0)?;
    Ok(())
}

fn curl_download(url: &str, out: &Path, timeout: &str) -> bool {
    Command::new(system32_exe("curl.exe"))
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            timeout,
            "--max-time",
            "180",
            "--max-filesize",
            "209715200",
            "-o",
            &out.to_string_lossy(),
            url,
        ])
        .creation_flags(HIDDEN)
        .status()
        .is_ok_and(|s| s.success())
}

/// Pasang dependensi opsional Unduh Media (`yt-dlp.exe` dan `ffmpeg.exe`) per pengguna tanpa hak admin.
/// Mengembalikan `(yt_ok, ff_ok)` dan tidak pernah menggagalkan pemasangan utama Madify.
pub fn install_media_tools(status: &impl Fn(&'static str), step: &impl Fn(f32)) -> (bool, bool) {
    let tools = data().join("tools");
    let _ = std::fs::create_dir_all(&tools);

    let mut yt_ok = has_tool("yt-dlp.exe");
    if !yt_ok {
        status("Mengunduh yt-dlp…");
        step(0.78);
        let target = tools.join("yt-dlp.exe");
        let tmp = tools.join("yt-dlp.exe.tmp");
        let sums_tmp = tools.join("yt-dlp.sha256.tmp");
        let expected = curl_download("https://github.com/yt-dlp/yt-dlp/releases/latest/download/SHA2-256SUMS", &sums_tmp, "15")
            .then(|| std::fs::read_to_string(&sums_tmp).ok())
            .flatten()
            .and_then(|txt| parse_sha256_for(&txt, "yt-dlp.exe"));
        let _ = std::fs::remove_file(&sums_tmp);
        if let Some(exp) = expected {
            let ok = curl_download("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe", &tmp, "15");
            if ok && verify_file_sha256(&tmp, &exp) && std::fs::rename(&tmp, &target).is_ok() {
                yt_ok = true;
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    let mut ff_ok = has_tool("ffmpeg.exe");
    if !ff_ok {
        status("Memasang FFmpeg…");
        step(0.88);
        // 1. Coba WinGet resmi di WindowsApps (path penuh, hindari binary hijacking dari Downloads).
        let winget_exe = env("LOCALAPPDATA").join("Microsoft\\WindowsApps\\winget.exe");
        let wg_ok = winget_exe.is_file()
            && Command::new(&winget_exe)
                .args([
                    "install",
                    "--id",
                    "Gyan.FFmpeg.Essentials",
                    "-e",
                    "--accept-source-agreements",
                    "--accept-package-agreements",
                    "--silent",
                ])
                .creation_flags(HIDDEN)
                .status()
                .is_ok_and(|s| s.success());
        if wg_ok && has_tool("ffmpeg.exe") {
            ff_ok = true;
        } else {
            // 2. Fallback: unduh paket esensial, verifikasi SHA-256, lalu ekstrak hanya ffmpeg.exe ke folder tools Madify.
            let zip = tools.join("ffmpeg.zip");
            let sha_tmp = tools.join("ffmpeg.zip.sha256.tmp");
            let ext_dir = tools.join("ff_tmp");
            let _ = std::fs::remove_dir_all(&ext_dir);
            let expected = curl_download("https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip.sha256", &sha_tmp, "15")
                .then(|| std::fs::read_to_string(&sha_tmp).ok())
                .flatten()
                .and_then(|txt| parse_single_sha256(&txt));
            let _ = std::fs::remove_file(&sha_tmp);
            if let Some(exp) = expected {
                let dl_ok = curl_download("https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip", &zip, "20");
                if dl_ok && verify_file_sha256(&zip, &exp) && extract_ffmpeg_zip(&zip, &ext_dir).is_ok() {
                    if let Some(found) = find_ffmpeg_in(&ext_dir) {
                        if std::fs::rename(&found, tools.join("ffmpeg.exe")).is_ok() {
                            ff_ok = true;
                        }
                    }
                }
            }
            let _ = std::fs::remove_file(&zip);
            let _ = std::fs::remove_dir_all(&ext_dir);
        }
    }
    (yt_ok, ff_ok)
}

fn find_ffmpeg_in(root: &Path) -> Option<PathBuf> {
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x0400 != 0 {
                continue;
            }
        }
        if meta.is_file() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("ffmpeg.exe")) {
            return Some(p);
        }
        if meta.is_dir() {
            if let Some(found) = find_ffmpeg_in(&p) {
                return Some(found);
            }
        }
    }
    None
}

/// Velora yang sudah terpasang: exe dan versinya. Exe harus benar-benar ada, bukan hanya catatannya.
pub fn installed() -> Option<(PathBuf, String)> {
    let exe = home().join("Velora.exe");
    if !exe.exists() {
        return None;
    }
    let (mut b, mut n) = ([0u16; 64], 128u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, w!("DisplayVersion"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)) };
    let v = if r.is_ok() { String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1).min(64)]) } else { String::new() };
    Some((exe, v))
}

/// Urutan versi untuk dibandingkan. Versi yang tidak terbaca dianggap paling lama.
pub fn order(v: &str) -> [u32; 3] {
    let mut n = [0; 3];
    for (o, p) in n.iter_mut().zip(v.split('.')) {
        *o = p.parse().unwrap_or(0);
    }
    n
}

fn link(at: &Path, exe: &Path) -> Win<()> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe))?;
        l.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap_or(exe)))?;
        l.SetDescription(w!("Velora Browser"))?;
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
    }
}

fn set(name: PCWSTR, v: &str) {
    let v: Vec<u16> = v.encode_utf16().chain([0]).collect();
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_SZ.0, Some(v.as_ptr() as _), v.len() as u32 * 2) };
}
fn set_num(name: PCWSTR, v: u32) {
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_DWORD.0, Some(&v as *const u32 as _), 4) };
}

/// Tunggu sampai exe tidak dipakai lagi. Berkas yang belum ada dianggap bebas.
fn free(exe: &Path, wait: Duration) -> bool {
    let end = Instant::now() + wait;
    loop {
        if !exe.exists() || std::fs::OpenOptions::new().write(true).open(exe).is_ok() {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Tulis di samping dulu, baru diganti, supaya exe lama tetap utuh bila disk penuh.
fn put(exe: &Path) -> Result<(), String> {
    let new = exe.with_extension("new");
    let r = std::fs::write(&new, APP).and_then(|_| std::fs::rename(&new, exe));
    if r.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    r.map_err(|e| e.to_string())
}

/// Daftarkan Velora sebagai kandidat Web Browser di Windows Default Apps (HKCU, tanpa hak admin).
fn register_browser(exe: &Path) {
    let exe = exe.display();
    let (icon, open) = (format!("\"{exe}\",0"), format!("\"{exe}\" -- \"%1\""));
    let prog = "Software\\Classes\\VeloraHTML";
    let client = "Software\\Clients\\StartMenuInternet\\Velora";
    let caps = format!("{client}\\Capabilities");
    let mut all: Vec<(String, &str, String)> = vec![
        (prog.into(), "", "Velora Document".into()),
        (format!("{prog}\\DefaultIcon"), "", icon.clone()),
        (format!("{prog}\\shell\\open\\command"), "", open),
        (format!("{prog}\\Application"), "ApplicationName", "Velora Browser".into()),
        (format!("{prog}\\Application"), "ApplicationDescription", "Fast, lightweight web browser written in Rust (based on Madify)".into()),
        (format!("{prog}\\Application"), "ApplicationIcon", icon.clone()),
        (client.into(), "", "Velora Browser".into()),
        (format!("{client}\\DefaultIcon"), "", icon.clone()),
        (format!("{client}\\shell\\open\\command"), "", format!("\"{exe}\"")),
        (caps.clone(), "ApplicationName", "Velora Browser".into()),
        (caps.clone(), "ApplicationDescription", "Fast, lightweight web browser written in Rust (based on Madify)".into()),
        (caps.clone(), "ApplicationIcon", icon),
        (format!("{caps}\\StartMenu"), "StartMenuInternet", "Velora".into()),
        ("Software\\RegisteredApplications".into(), "Velora", caps.clone()),
    ];
    all.extend(["http", "https"].map(|p| (format!("{caps}\\URLAssociations"), p, "VeloraHTML".into())));
    all.extend([".htm", ".html", ".xhtml", ".shtml", ".webp", ".svg"].map(|p| (format!("{caps}\\FileAssociations"), p, "VeloraHTML".into())));
    for (key, name, value) in all {
        let v: Vec<u16> = value.encode_utf16().chain([0]).collect();
        let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, Some(v.as_ptr() as _), v.len() as u32 * 2) };
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub fn install(desktop: bool, start: bool, media_tools: bool, lang: usize, status: impl Fn(&'static str), step: impl Fn(f32)) -> Result<PathBuf, String> {
    let dir = home();
    if !dir.is_absolute() {
        return Err("Folder LOCALAPPDATA tidak ditemukan".into());
    }
    let exe = dir.join("Velora.exe");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if !free(&exe, Duration::from_millis(1500)) {
        return Err(BUSY.into());
    }
    step(0.15);
    put(&exe)?;
    step(0.45);
    let un = dir.join("Uninstall.exe");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me != un {
        std::fs::copy(&me, &un).map_err(|e| e.to_string())?;
    }
    step(0.55);
    let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok());
    for (at, on) in links().into_iter().zip([desktop, start]) {
        if let (Some(at), true) = (at, on) {
            link(&at, &exe).map_err(|e| e.to_string())?;
        }
    }
    step(0.65);
    let q = |p: &Path| format!("\"{}\"", p.display());
    set(w!("DisplayName"), "Velora Browser");
    set(w!("DisplayVersion"), env!("CARGO_PKG_VERSION"));
    set(w!("Publisher"), "Velora Browser (based on Madify)");
    set(w!("DisplayIcon"), &q(&exe));
    set(w!("InstallLocation"), &dir.display().to_string());
    set(w!("UninstallString"), &format!("{} --uninstall", q(&un)));
    set(w!("QuietUninstallString"), &format!("{} --uninstall --silent", q(&un)));
    set_num(w!("NoModify"), 1);
    set_num(w!("NoRepair"), 1);
    set_num(w!("EstimatedSize"), ((APP.len() + std::fs::metadata(&un).map_or(0, |m| m.len() as usize)) / 1024) as u32);
    register_browser(&exe);
    // Bahasa yang dipilih di installer dipakai Madify saat pertama dibuka.
    let cfg = data().join("pengaturan.json");
    if !cfg.exists() {
        let _ = std::fs::create_dir_all(data()).and_then(|_| std::fs::write(&cfg, format!("{{\"lang\":{lang}}}")));
    }
    if media_tools {
        let _ = install_media_tools(&status, &step);
    }
    step(1.0);
    Ok(exe)
}

fn is_valid_update_target(exe: &Path, install_home: &Path) -> bool {
    if !exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("velora.exe")) {
        return false;
    }
    let (Ok(canon_exe), Ok(canon_home)) = (std::fs::canonicalize(exe), std::fs::canonicalize(install_home)) else {
        return false;
    };
    canon_exe == canon_home.join("Velora.exe")
        || (canon_exe.parent() == Some(canon_home.as_path())
            && canon_exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("velora.exe")))
}

/// Ganti exe yang memanggil pembaruan setelah ia tertutup. Pintasan dan data tidak disentuh.
pub fn update(exe: &Path, step: impl Fn(f32)) -> Result<PathBuf, String> {
    let dir = home();
    if !exe.exists() || !is_valid_update_target(exe, &dir) {
        return Err(exe.display().to_string());
    }
    if !free(exe, Duration::from_secs(20)) {
        return Err(BUSY.into());
    }
    step(0.4);
    put(exe)?;
    step(0.8);
    if is_valid_update_target(exe, &dir) {
        let _ = std::env::current_exe().and_then(|me| std::fs::copy(me, dir.join("Uninstall.exe")));
        set(w!("DisplayVersion"), env!("CARGO_PKG_VERSION"));
        register_browser(exe);
    }
    step(1.0);
    Ok(exe.into())
}

/// Hanya berkas milik Velora yang dihapus; folder pemasangan dibuang bila sudah kosong.
pub fn uninstall(with_data: bool, step: impl Fn(f32)) -> Result<PathBuf, String> {
    let dir = home();
    if !dir.is_absolute() {
        return Err("Folder LOCALAPPDATA tidak ditemukan".into());
    }
    let exe = dir.join("Velora.exe");
    if !free(&exe, Duration::from_millis(1500)) {
        return Err(BUSY.into());
    }
    let gone = |p: &Path| match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    };
    gone(&exe)?;
    step(0.3);
    let un = dir.join("Uninstall.exe");
    if std::env::current_exe().is_ok_and(|me| me == un) {
        // Mode diam-diam berjalan langsung dari sini. Exe yang berjalan tidak bisa dihapus, tapi bisa dipindah.
        let name = format!("velora-uninstall-{}.exe", std::process::id());
        let aside = std::env::temp_dir().join(&name);
        match std::fs::rename(&un, &aside) {
            Ok(()) => delete_later(&aside, None),
            Err(_) => {
                // Fallback lintas-volume saat %TEMP% berada di drive berbeda dari folder instalasi.
                let same_dir = dir.join(&name);
                std::fs::rename(&un, &same_dir).map_err(|e| e.to_string())?;
                delete_later(&same_dir, Some(&dir));
            }
        }
    } else {
        // Uninstall.exe yang asli baru saja menutup diri; beri waktu sebentar.
        free(&un, Duration::from_secs(5));
        gone(&un)?;
    }
    let _ = std::fs::remove_dir(&dir);
    step(0.5);
    for l in links().into_iter().flatten() {
        gone(&l)?;
    }
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, KEY) };
    // Pendaftaran sebagai browser, yang dibuat Velora saat pengguna menjadikannya default.
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, w!("Software\\Classes\\VeloraHTML"));
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, w!("Software\\Clients\\StartMenuInternet\\Velora"));
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\RegisteredApplications"), w!("Velora"));
    }
    step(0.7);
    let ddir = data();
    if with_data && ddir.is_absolute() && ddir.exists() {
        std::fs::remove_dir_all(ddir).map_err(|e| e.to_string())?;
    }
    step(1.0);
    Ok(dir)
}

/// Exe tidak bisa menghapus dirinya sendiri, jadi pencopotan berjalan dari salinan di folder sementara.
pub fn move_to_temp() -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let h = home();
    if !h.is_absolute() || me.parent() != Some(h.as_path()) {
        return false;
    }
    let copy = std::env::temp_dir().join(format!("velora-uninstall-{}.exe", std::process::id()));
    std::fs::copy(&me, &copy).is_ok() && Command::new(&copy).arg("--uninstall").spawn().is_ok()
}

fn is_uninstall_temp_name(exe: &Path) -> bool {
    exe.file_name().is_some_and(|n| {
        let s = n.to_string_lossy();
        s.starts_with("velora-uninstall-") && s.ends_with(".exe")
    })
}

fn delete_later(exe: &Path, remove_dir: Option<&Path>) {
    if !is_uninstall_temp_name(exe) {
        return;
    }
    let mut cmd = Command::new(system32_exe("cmd.exe"));
    cmd.env("VELORA_DEL", exe);
    if let Some(d) = remove_dir {
        cmd.env("VELORA_DIR", d);
        cmd.raw_arg("/c \"ping -n 3 127.0.0.1 >nul & del /f /q \"%VELORA_DEL%\" & rd \"%VELORA_DIR%\" 2>nul\"");
    } else {
        cmd.raw_arg("/c \"ping -n 3 127.0.0.1 >nul & del /f /q \"%VELORA_DEL%\"\"");
    }
    let _ = cmd.creation_flags(HIDDEN).spawn();
}

/// Hapus salinan sementara sesaat setelah jendela ditutup.
pub fn forget_self() {
    if let Ok(me) = std::env::current_exe() {
        let ours = me.file_name().is_some_and(|n| n.to_string_lossy().starts_with("velora-uninstall-"));
        if ours && me.parent() == Some(std::env::temp_dir().as_path()) {
            delete_later(&me, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_fips_180_4_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parse_checksums_positive_and_negative() {
        let valid = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let sums = format!(
            "0000000000000000000000000000000000000000000000000000000000000000  other.exe\n\
             {}  *yt-dlp.exe\n",
            valid.to_ascii_uppercase()
        );
        assert_eq!(parse_sha256_for(&sums, "yt-dlp.exe"), Some(valid.to_string()));
        assert_eq!(parse_sha256_for(&sums, "missing.exe"), None);
        assert_eq!(parse_sha256_for("short  yt-dlp.exe\n", "yt-dlp.exe"), None);
        assert_eq!(parse_sha256_for("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz  yt-dlp.exe\n", "yt-dlp.exe"), None);

        assert_eq!(parse_single_sha256(&format!("{valid} *ffmpeg-release-essentials.zip\n")), Some(valid.to_string()));
        assert_eq!(parse_single_sha256("not-a-hash"), None);
        assert_eq!(parse_single_sha256(""), None);
    }

    #[test]
    fn update_target_rejects_outside_home() {
        let base = std::env::temp_dir().join(format!("velora-setup-test-{}", std::process::id()));
        let fake_home = base.join("home");
        let outside = base.join("outside");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&fake_home).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let good_exe = fake_home.join("Velora.exe");
        let bad_exe = outside.join("Velora.exe");
        let wrong_name = fake_home.join("other.exe");
        std::fs::write(&good_exe, b"ok").unwrap();
        std::fs::write(&bad_exe, b"bad").unwrap();
        std::fs::write(&wrong_name, b"no").unwrap();

        assert!(is_valid_update_target(&good_exe, &fake_home));
        assert!(!is_valid_update_target(&bad_exe, &fake_home));
        assert!(!is_valid_update_target(&wrong_name, &fake_home));
        assert!(!is_valid_update_target(&outside.join("..\\outside\\Velora.exe"), &fake_home));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn validate_tar_listing_positif_dan_negatif() {
        // Entri bsdtar normal (Windows tar.exe -tvf)
        let ok_bsd = "\
drwxrwxr-x  0 0      0           0 Jan  1  2026 ffmpeg-7.0/
-rw-rw-r--  0 0      0       12345 Jan  1  2026 ffmpeg-7.0/bin/ffmpeg.exe
";
        assert!(validate_tar_listing(ok_bsd).is_ok());

        // Entri GNU tar normal
        let ok_gnu = "-rw-r--r-- root/root 1024 2026-01-01 12:00 ffmpeg/bin/ffmpeg.exe\n";
        assert!(validate_tar_listing(ok_gnu).is_ok());

        // Tolak symlink (l) dan hardlink (h)
        assert!(validate_tar_listing("lrwxrwxrwx  0 0 0 0 Jan  1  2026 bad -> /etc/passwd\n").is_err());
        assert!(validate_tar_listing("hrw-rw-r--  0 0 0 0 Jan  1  2026 bad -> target.exe\n").is_err());

        // Tolak path traversal (..)
        assert!(validate_tar_listing("-rw-rw-r--  0 0 0 10 Jan  1  2026 ../evil.exe\n").is_err());
        assert!(validate_tar_listing("-rw-rw-r--  0 0 0 10 Jan  1  2026 a/..\\evil.exe\n").is_err());
        assert!(validate_tar_listing("-rw-rw-r--  0 0 0 10 Jan  1  2026 dir/sub/../../evil.exe\n").is_err());

        // Tolak path absolut Unix, Windows, dan drive letter
        assert!(validate_tar_listing("-rw-rw-r--  0 0 0 10 Jan  1  2026 /etc/passwd\n").is_err());
        assert!(validate_tar_listing("-rw-rw-r--  0 0 0 10 Jan  1  2026 \\Windows\\System32\\evil.dll\n").is_err());
        assert!(validate_tar_listing("-rw-rw-r--  0 0 0 10 Jan  1  2026 C:\\Temp\\evil.exe\n").is_err());
        assert!(validate_tar_listing("-rw-rw-r--  0 0 0 10 Jan  1  2026 C:/Temp/evil.exe\n").is_err());

        // Tolak path traversal pada GNU tar dengan nama mengandung banyak spasi (regression test)
        assert!(validate_tar_listing("-rw-r--r-- root/root 10 2026-01-01 12:00 ../evil a b c\n").is_err());
        // Tolak NTFS ADS (:) dan link uppercase (L/H)
        assert!(validate_tar_listing("-rw-rw-r--  0 0 0 10 Jan  1  2026 normal.txt:ads\n").is_err());
        assert!(validate_tar_listing("Lrwxrwxrwx  0 0 0 0 Jan  1  2026 bad\n").is_err());

        // Tolak format tidak dikenali
        assert!(validate_tar_listing("garbage\n").is_err());
    }

    #[test]
    fn system32_exe_resolves_system32_path() {
        let p = system32_exe("tar.exe");
        assert!(p.ends_with(Path::new("System32").join("tar.exe")));
    }

    #[test]
    fn uninstall_temp_name_positif_dan_negatif() {
        assert!(is_uninstall_temp_name(Path::new("velora-uninstall-1234.exe")));
        assert!(is_uninstall_temp_name(Path::new("C:\\Temp\\velora-uninstall-99.exe")));
        assert!(!is_uninstall_temp_name(Path::new("Uninstall.exe")));
        assert!(!is_uninstall_temp_name(Path::new("velora-uninstall-1234.bat")));
        assert!(!is_uninstall_temp_name(Path::new("evil-velora-uninstall-1234.exe")));
        assert!(!is_uninstall_temp_name(Path::new("velora-uninstall-1234.exe.bak")));
        assert!(!is_uninstall_temp_name(Path::new("")));
    }
}
