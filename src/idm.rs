//! Mesin unduh multi-koneksi ala IDM (WinHTTP native, tanpa dependensi tambahan).
//! Memecah berkas besar menjadi beberapa segmen paralel (Range HTTP), mendukung jeda/lanjut
//! lintas sesi lewat berkas `.madpart` + `.madpart.json`, serta work-stealing dinamis di akhir unduhan.
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Ambil kunci Mutex tanpa panic jika thread lain sempat panic (poison recovery).
fn lock_or_recover<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

/// Batas kecepatan Unduhan Turbo global (byte per detik; 0 = tanpa batas).
static DL_LIMIT_BPS: AtomicU64 = AtomicU64::new(0);

pub fn set_speed_limit_kb(kb: u64) {
    DL_LIMIT_BPS.store(kb.saturating_mul(1024), Ordering::Relaxed);
}

/// Rem lembut per worker agar total kecepatan Unduhan Turbo mengikuti `DL_LIMIT_BPS` secara langsung.
fn pace_download(s: &Shared, win_start: &mut Instant, win_bytes: &mut u64, added: u64) {
    let limit = DL_LIMIT_BPS.load(Ordering::Relaxed);
    if limit == 0 {
        *win_bytes = 0;
        *win_start = Instant::now();
        return;
    }
    *win_bytes = win_bytes.saturating_add(added);
    let active = s.active.load(Ordering::Relaxed).max(1) as u64;
    let per_worker = (limit / active).max(16 * 1024);
    let want_ms = (*win_bytes * 1000) / per_worker;
    let elapsed_ms = win_start.elapsed().as_millis() as u64;
    if want_ms > elapsed_ms + 8 {
        let mut rem = (want_ms - elapsed_ms).min(1000);
        while rem > 0 {
            if s.paused.load(Ordering::Relaxed) || s.canceled.load(Ordering::Relaxed) || DL_LIMIT_BPS.load(Ordering::Relaxed) == 0 {
                break;
            }
            let step = rem.min(40);
            std::thread::sleep(Duration::from_millis(step));
            rem -= step;
        }
    }
    if win_start.elapsed() >= Duration::from_millis(250) {
        *win_start = Instant::now();
        *win_bytes = 0;
    }
}

/// Ukuran minimum berkas untuk dipecah menjadi multi-koneksi (256 KB).
pub const MIN_MULTI_BYTES: u64 = 256 * 1024;
/// Ukuran minimum per segmen (128 KB).
const MIN_SEG_BYTES: u64 = 128 * 1024;
/// Ambang sisa byte untuk work-stealing dinamis ala IDM (512 KB).
const STEAL_MIN_BYTES: u64 = 512 * 1024;

struct H(*mut c_void);
impl Drop for H {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Seg {
    pub start: u64,
    pub end: u64,
    pub done: u64,
    #[serde(skip)]
    pub active: bool,
}

impl Seg {
    pub fn len(&self) -> u64 {
        self.end.saturating_sub(self.start) + 1
    }
    pub fn remaining(&self) -> u64 {
        self.len().saturating_sub(self.done)
    }
    pub fn finished(&self) -> bool {
        self.done >= self.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Probing,
    Running,
    Paused,
    Done,
    Error(String),
}

#[derive(Clone)]
pub struct Snapshot {
    pub status: Status,
    pub got: u64,
    pub total: u64,
    pub active: u32,
    pub segments: Vec<(u64, u64)>,
    pub path: PathBuf,
    pub can_resume: bool,
}

#[derive(Serialize, Deserialize)]
struct Sidecar {
    url: String,
    total: u64,
    segments: Vec<Seg>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaItem {
    pub url: String,
    pub kind: &'static str,
    /// Keterangan ramah pengguna (mis. `Video 360p (MP4 + Audio)`, `Audio M4A (128k)`, `Video MP4`, `Audio MP3`).
    pub note: String,
    pub label: String,
    pub size: u64,
}

fn is_ui_sound_url(ul: &str, path_only: &str) -> bool {
    if ul.contains("/s/search/audio/") || ul.contains("/sfx/") || ul.contains("/sounds/") {
        return true;
    }
    let fname = path_only.rsplit('/').next().unwrap_or("");
    matches!(
        fname,
        "open.mp3"
            | "close.mp3"
            | "no_input.mp3"
            | "failure.mp3"
            | "success.mp3"
            | "click.mp3"
            | "beep.mp3"
            | "ding.mp3"
            | "notify.mp3"
            | "notification.mp3"
            | "pop.mp3"
            | "chime.mp3"
    )
}

fn query_param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    let q = url.split_once('?')?.1.split('#').next().unwrap_or("");
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

fn strip_yt_chunk_params(url: &str) -> String {
    let Some((base, q)) = url.split_once('?') else { return url.to_string() };
    let q = q.split('#').next().unwrap_or(q);
    let kept: Vec<&str> = q
        .split('&')
        .filter(|p| {
            let k = p.split_once('=').map_or(*p, |(k, _)| k);
            !matches!(k, "range" | "rn" | "rbuf" | "alr")
        })
        .collect();
    if kept.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", kept.join("&"))
    }
}

fn classify_yt_stream(url: &str, ct: &str) -> Option<MediaItem> {
    // Lewati format UMP/SABR yang bukan berkas MP4/M4A/WEBM standar.
    if ct.contains("yt-ump") || query_param(url, "ump") == Some("1") {
        return None;
    }
    let size = query_param(url, "clen").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    if size > 0 && size < 150_000 {
        return None;
    }
    let itag = query_param(url, "itag").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let mime = query_param(url, "mime").unwrap_or("").to_ascii_lowercase();
    let (kind, note) = match itag {
        18 => ("MP4", "Video 360p (MP4 + Audio)"),
        22 => ("MP4", "Video 720p (MP4 + Audio)"),
        37 => ("MP4", "Video 1080p (MP4 + Audio)"),
        140 => ("M4A", "Audio M4A (128k)"),
        141 => ("M4A", "Audio M4A (256k)"),
        139 => ("M4A", "Audio M4A (48k)"),
        251 => ("WEBA", "Audio WEBM (Opus 160k)"),
        250 => ("WEBA", "Audio WEBM (Opus 70k)"),
        249 => ("WEBA", "Audio WEBM (Opus 50k)"),
        137 | 399 => ("MP4", "Video 1080p (MP4, tanpa audio)"),
        136 | 398 => ("MP4", "Video 720p (MP4, tanpa audio)"),
        135 | 397 => ("MP4", "Video 480p (MP4, tanpa audio)"),
        134 | 396 => ("MP4", "Video 360p (MP4, tanpa audio)"),
        248 => ("WEBM", "Video 1080p (WEBM, tanpa audio)"),
        247 => ("WEBM", "Video 720p (WEBM, tanpa audio)"),
        _ if ct.starts_with("audio/mp4") || mime.contains("audio%2fmp4") => ("M4A", "Audio M4A"),
        _ if ct.starts_with("audio/webm") || mime.contains("audio%2fwebm") => ("WEBA", "Audio WEBM"),
        _ if ct.starts_with("video/mp4") || mime.contains("video%2fmp4") => ("MP4", "Video MP4"),
        _ if ct.starts_with("video/webm") || mime.contains("video%2fwebm") => ("WEBM", "Video WEBM"),
        _ => return None,
    };
    let clean_url = strip_yt_chunk_params(url);
    let ext = if kind == "WEBA" { "webm" } else { kind };
    Some(MediaItem {
        url: clean_url,
        kind,
        note: note.to_string(),
        label: format!("video.{}", ext.to_ascii_lowercase()),
        size,
    })
}

/// Deteksi apakah URL/respons HTTP merupakan berkas video/audio langsung (non-DRM, bukan efek suara UI).
pub fn classify_media(url: &str, content_type: &str, content_range: &str, content_len: &str) -> Option<MediaItem> {
    let u = url.trim();
    if !u.starts_with("http://") && !u.starts_with("https://") {
        return None;
    }
    let ul = u.to_ascii_lowercase();
    let path_only = ul.split(['?', '#']).next().unwrap_or(&ul);
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if is_ui_sound_url(&ul, path_only) {
        return None;
    }
    if ul.contains("googlevideo.com/videoplayback") {
        return classify_yt_stream(u, &ct);
    }
    // Lewati aliran terpecah/DRM/chunk HLS & DASH yang tidak bisa langsung diputar utuh.
    if path_only.ends_with(".m3u8")
        || path_only.ends_with(".mpd")
        || path_only.ends_with(".ts")
        || path_only.ends_with(".m4s")
        || path_only.ends_with(".cmfv")
        || path_only.ends_with(".cmfa")
        || path_only.ends_with("/init.mp4")
    {
        return None;
    }
    if ct.contains("mpegurl") || ct.contains("dash+xml") || ct.contains("mp2t") || ct.contains("yt-ump") {
        return None;
    }
    let from_ct = match ct.as_str() {
        "video/mp4" | "video/x-m4v" => Some("MP4"),
        "video/webm" => Some("WEBM"),
        "video/x-matroska" | "video/mkv" => Some("MKV"),
        "video/quicktime" => Some("MOV"),
        "video/ogg" => Some("OGV"),
        "audio/mpeg" | "audio/mp3" => Some("MP3"),
        "audio/mp4" | "audio/x-m4a" | "audio/aac" => Some("M4A"),
        "audio/webm" => Some("WEBA"),
        "audio/ogg" => Some("OGG"),
        "audio/wav" | "audio/x-wav" => Some("WAV"),
        "audio/flac" => Some("FLAC"),
        _ => None,
    };
    let from_ext = if ct.is_empty() || ct == "application/octet-stream" || ct == "binary/octet-stream" {
        if path_only.ends_with(".mp4") || path_only.ends_with(".m4v") {
            Some("MP4")
        } else if path_only.ends_with(".webm") {
            Some("WEBM")
        } else if path_only.ends_with(".mkv") {
            Some("MKV")
        } else if path_only.ends_with(".mov") {
            Some("MOV")
        } else if path_only.ends_with(".mp3") {
            Some("MP3")
        } else if path_only.ends_with(".m4a") {
            Some("M4A")
        } else if path_only.ends_with(".ogg") {
            Some("OGG")
        } else if path_only.ends_with(".wav") {
            Some("WAV")
        } else if path_only.ends_with(".flac") {
            Some("FLAC")
        } else {
            None
        }
    } else {
        None
    };
    let kind = from_ct.or(from_ext)?;
    let size = parse_content_range(content_range)
        .or_else(|| content_len.trim().parse::<u64>().ok())
        .unwrap_or(0);
    // Lewati efek suara/klip UI kecil di bawah 150 KB.
    if size > 0 && size < 150_000 {
        return None;
    }
    let is_vid = matches!(kind, "MP4" | "WEBM" | "MKV" | "MOV" | "OGV");
    let note = if is_vid { format!("Video {kind}") } else { format!("Audio {kind}") };
    let mut label = filename_from_url(u);
    let ext_str = if kind == "WEBA" { "webm" } else { kind };
    let ext_dot = format!(".{}", ext_str.to_ascii_lowercase());
    if label == "download.bin" {
        label = format!("media{ext_dot}");
    } else if !label.contains('.') {
        label.push_str(&ext_dot);
    }
    Some(MediaItem { url: u.to_string(), kind, note, label, size })
}

/// Pilih nama berkas yang rapi dari judul tab bila nama di URL terlalu umum (`media.mp4`, `video.mp4`, dll.).
pub fn media_filename(item: &MediaItem, tab_title: &str) -> String {
    let stem = Path::new(&item.label).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    let generic = stem.is_empty() || matches!(stem.as_str(), "media" | "video" | "audio" | "stream" | "file" | "index" | "play" | "watch");
    if generic {
        let clean = sanitize_filename(tab_title);
        if !clean.is_empty() {
            let ext = if item.kind == "WEBA" { "webm" } else { item.kind };
            return format!("{clean}.{}", ext.to_ascii_lowercase());
        }
    }
    item.label.clone()
}

pub struct ProbeResult {
    pub final_url: String,
    pub total: u64,
    pub range_ok: bool,
    pub filename: Option<String>,
}

struct ParsedUrl {
    host: String,
    port: u16,
    path: String,
    tls: bool,
}

fn parse_url(url: &str) -> Result<ParsedUrl, String> {
    let (scheme, rest) = url.split_once("://").ok_or_else(|| "Alamat tidak valid".to_string())?;
    let tls = match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => false,
        _ => return Err("Hanya mendukung tautan HTTP/HTTPS".into()),
    };
    let rest = rest.split('#').next().unwrap_or(rest);
    let cut = rest.find(['/', '?']).unwrap_or(rest.len());
    let (auth, tail) = rest.split_at(cut);
    if auth.is_empty()
        || auth.contains('@')
        || auth.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || tail.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err("Alamat tidak valid".into());
    }
    let (host, port_s) = if let Some(after) = auth.strip_prefix('[') {
        let end = after.find(']').ok_or_else(|| "Alamat tidak valid".to_string())?;
        let h = &after[..end];
        let rem = &after[end + 1..];
        let p = rem.strip_prefix(':');
        (h, p)
    } else {
        match auth.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (auth, None),
        }
    };
    if host.is_empty() {
        return Err("Alamat tidak valid".into());
    }
    let port = match port_s {
        Some(p) => {
            let n: u16 = p.parse().map_err(|_| "Port tidak valid".to_string())?;
            if n == 0 {
                return Err("Port tidak valid".into());
            }
            n
        }
        None => if tls { 443 } else { 80 },
    };
    let path = if tail.is_empty() {
        "/".into()
    } else if tail.starts_with('?') {
        format!("/{tail}")
    } else {
        tail.into()
    };
    Ok(ParsedUrl { host: host.into(), port, path, tls })
}

fn query_header_str(req: *mut c_void, flag: u32) -> Option<String> {
    unsafe {
        let mut len = 0u32;
        let _ = WinHttpQueryHeaders(req, flag, PCWSTR::null(), None, &mut len, std::ptr::null_mut());
        if !(2..=16_384).contains(&len) {
            return None;
        }
        let mut buf = vec![0u16; (len as usize) / 2];
        WinHttpQueryHeaders(req, flag, PCWSTR::null(), Some(buf.as_mut_ptr() as *mut _), &mut len, std::ptr::null_mut()).ok()?;
        let n = (len as usize) / 2;
        let s = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
        let s = s.trim_end_matches('\0').trim();
        (!s.is_empty()).then(|| s.to_string())
    }
}

fn query_final_url(req: *mut c_void) -> Option<String> {
    unsafe {
        let mut len = 0u32;
        let _ = WinHttpQueryOption(req, WINHTTP_OPTION_URL, None, &mut len);
        if !(2..=16_384).contains(&len) {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        WinHttpQueryOption(req, WINHTTP_OPTION_URL, Some(buf.as_mut_ptr() as *mut _), &mut len).ok()?;
        let wide: Vec<u16> = buf[..len as usize].as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
        let s = String::from_utf16_lossy(&wide);
        let s = s.trim_end_matches('\0').trim();
        (!s.is_empty()).then(|| s.to_string())
    }
}

/// Ekstrak total byte dari header `Content-Range: bytes 0-0/123456`.
pub(crate) fn parse_content_range(h: &str) -> Option<u64> {
    let (_, total) = h.trim().rsplit_once('/')?;
    let total = total.trim();
    if total == "*" {
        return None;
    }
    total.parse::<u64>().ok().filter(|&n| n > 0)
}

/// Ekstrak `(byte_awal, total_opsional)` dari header `Content-Range: bytes start-end/total`.
pub(crate) fn parse_content_range_start(hdr: &str) -> Option<(u64, Option<u64>)> {
    let trimmed = hdr.trim();
    let (unit, rest) = trimmed.split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (range_part, total_part) = rest.trim().split_once('/')?;
    let (start_s, end_s) = range_part.trim().split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    if end < start {
        return None;
    }
    let total_s = total_part.trim();
    let total = if total_s == "*" {
        None
    } else {
        let t = total_s.parse::<u64>().ok()?;
        if t == 0 || end >= t {
            return None;
        }
        Some(t)
    };
    Some((start, total))
}

/// Ekstrak nama berkas aman dari header `Content-Disposition`.
pub(crate) fn parse_disposition_filename(h: &str) -> Option<String> {
    for part in h.split(';') {
        let p = part.trim();
        if let Some(rest) = p.strip_prefix("filename*=").or_else(|| p.strip_prefix("FILENAME*=")) {
            let val = rest.split("''").nth(1).unwrap_or(rest).trim_matches('"');
            let dec = pct_decode(val);
            let clean = sanitize_filename(&dec);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    for part in h.split(';') {
        let p = part.trim();
        if let Some(rest) = p.strip_prefix("filename=").or_else(|| p.strip_prefix("FILENAME=")) {
            let clean = sanitize_filename(rest.trim_matches('"'));
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten();
        if let Some(v) = hex.and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_reserved_windows_name(stem: &str) -> bool {
    let u = stem.to_ascii_uppercase();
    matches!(
        u.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

pub(crate) fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let mut out: String = base
        .chars()
        .filter(|&c| {
            let u = c as u32;
            !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                && u >= 0x20
                && u != 0x7F
                && !(0x202A..=0x202E).contains(&u)
                && !(0x2066..=0x2069).contains(&u)
                && u != 0x200E
                && u != 0x200F
        })
        .collect();
    while out.starts_with('.') {
        out.remove(0);
    }
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    while out.len() > 140 {
        out.pop();
    }
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    let stem = out.split('.').next().unwrap_or("").trim_end();
    if is_reserved_windows_name(stem) {
        out.insert(0, '_');
    }
    out
}

pub(crate) fn filename_from_url(url: &str) -> String {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let last = clean.rsplit('/').next().unwrap_or("");
    let name = sanitize_filename(&pct_decode(last));
    if name.is_empty() { "download.bin".into() } else { name }
}

/// Pastikan berkas tujuan tidak menimpa berkas yang sudah ada (`file.zip` -> `file (1).zip`).
pub fn unique_path(dir: &Path, filename: &str) -> PathBuf {
    let clean = sanitize_filename(filename);
    let name = if clean.is_empty() { "download.bin".to_string() } else { clean };
    let first = dir.join(&name);
    if !first.exists() && !part_path(&first).exists() {
        return first;
    }
    let p = Path::new(&name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("download");
    let ext = p.extension().and_then(|s| s.to_str());
    for n in 1..10_000u32 {
        let cand_name = match ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let cand = dir.join(cand_name);
        if !cand.exists() && !part_path(&cand).exists() {
            return cand;
        }
    }
    first
}

fn part_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn sidecar_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".part.tmp");
    PathBuf::from(os)
}

pub(crate) fn build_segments(total: u64, conns: u8) -> Vec<Seg> {
    let want = (conns.clamp(1, 16) as u64).min((total / MIN_SEG_BYTES).max(1));
    let mut out = Vec::with_capacity(want as usize);
    let step = total / want;
    for i in 0..want {
        let start = i * step;
        let end = if i + 1 == want { total - 1 } else { (i + 1) * step - 1 };
        out.push(Seg { start, end, done: 0, active: false });
    }
    out
}

fn strip_header_crlf(s: &str) -> String {
    s.chars().filter(|&c| c != '\r' && c != '\n' && c != '\0').collect()
}

fn build_headers(range: Option<(u64, u64)>, cookie: &str, referer: &str) -> String {
    let mut h = String::new();
    if let Some((a, b)) = range {
        h.push_str(&format!("Range: bytes={a}-{b}\r\n"));
    }
    let cookie = strip_header_crlf(cookie);
    if !cookie.is_empty() {
        h.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    let referer = strip_header_crlf(referer);
    if !referer.is_empty() {
        h.push_str(&format!("Referer: {referer}\r\n"));
    }
    h.push_str("Accept-Encoding: identity\r\n");
    h
}

fn open_session(timeout_ms: i32) -> Result<H, String> {
    unsafe {
        let s = H(WinHttpOpen(
            w!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36 Velora/1.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if s.0.is_null() {
            return Err("Gagal membuka sesi jaringan".into());
        }
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
        let _ = WinHttpSetOption(Some(s.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy));
        let _ = WinHttpSetTimeouts(s.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
        Ok(s)
    }
}

fn resolve_redirect(base: &ParsedUrl, location: &str) -> Result<String, String> {
    let loc = location.trim();
    if loc.is_empty() || loc.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err("Alamat pengalihan tidak valid".into());
    }
    let lb = loc.as_bytes();
    if lb.get(..7).is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
        || lb.get(..8).is_some_and(|p| p.eq_ignore_ascii_case(b"https://"))
    {
        return Ok(loc.to_string());
    }
    let scheme = if base.tls { "https" } else { "http" };
    if loc.starts_with("//") {
        return Ok(format!("{scheme}:{loc}"));
    }
    let default_port = if base.tls { 443 } else { 80 };
    let port_part = if base.port == default_port { String::new() } else { format!(":{}", base.port) };
    let host_part = if base.host.contains(':') { format!("[{}]", base.host) } else { base.host.clone() };
    if loc.starts_with('/') {
        Ok(format!("{scheme}://{host_part}{port_part}{loc}"))
    } else {
        let base_path = base.path.split('?').next().unwrap_or("/");
        let dir = base_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        Ok(format!("{scheme}://{host_part}{port_part}{dir}/{loc}"))
    }
}

/// Buka permintaan GET dengan mengikuti redirect 301/302/303/307/308 secara manual (maks 5 hop).
/// Header `Cookie` otomatis dihapus saat host tujuan berubah, dan downgrade HTTPS -> HTTP ditolak.
fn open_request_following_redirects(
    sess: &H,
    start_url: &str,
    range: Option<(u64, u64)>,
    cookie: &str,
    referer: &str,
) -> Result<(H, H, String, u32), String> {
    const MAX_REDIRECTS: usize = 5;
    let mut cur_url = start_url.to_string();
    let mut cur_cookie = cookie.to_string();
    let mut cur_referer = referer.to_string();
    let mut cur_u = parse_url(&cur_url)?;
    for hop in 0..=MAX_REDIRECTS {
        unsafe {
            let c = H(WinHttpConnect(sess.0, &HSTRING::from(&cur_u.host), cur_u.port, 0));
            if c.0.is_null() {
                return Err("Gagal terhubung ke server".into());
            }
            let flags = if cur_u.tls { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let r = H(WinHttpOpenRequest(c.0, w!("GET"), &HSTRING::from(&cur_u.path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
            if r.0.is_null() {
                return Err("Gagal membuat permintaan".into());
            }
            let hdrs: Vec<u16> = build_headers(range, &cur_cookie, &cur_referer).encode_utf16().collect();
            WinHttpSendRequest(r.0, Some(&hdrs), None, 0, 0, 0).map_err(|_| "Koneksi terputus".to_string())?;
            WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| "Server tidak menjawab".to_string())?;
            let (mut code, mut n) = (0u32, 4u32);
            WinHttpQueryHeaders(
                r.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut code as *mut _ as *mut _),
                &mut n,
                std::ptr::null_mut(),
            )
            .map_err(|_| "Respons server tidak valid".to_string())?;
            if matches!(code, 301 | 302 | 303 | 307 | 308) {
                if hop >= MAX_REDIRECTS {
                    return Err("Terlalu banyak pengalihan (redirect)".into());
                }
                let loc = query_header_str(r.0, WINHTTP_QUERY_LOCATION)
                    .ok_or_else(|| "Alamat pengalihan kosong".to_string())?;
                let next_url = resolve_redirect(&cur_u, &loc)?;
                let next_u = parse_url(&next_url)?;
                if cur_u.tls && !next_u.tls {
                    return Err("Pengalihan tidak aman dari HTTPS ke HTTP ditolak".into());
                }
                if !next_u.host.eq_ignore_ascii_case(&cur_u.host) {
                    cur_cookie.clear();
                    cur_referer.clear();
                }
                cur_url = next_url;
                cur_u = next_u;
                continue;
            }
            return Ok((c, r, cur_url, code));
        }
    }
    Err("Terlalu banyak pengalihan (redirect)".into())
}

/// Uji apakah server menerima `Range: bytes=0-0` (206 Partial Content) dan ambil ukuran + nama berkas.
pub fn probe_range(url: &str, cookie: &str, referer: &str, timeout_ms: i32) -> Result<ProbeResult, String> {
    let s = open_session(timeout_ms)?;
    let (_c, r, resolved_url, code) = open_request_following_redirects(&s, url, Some((0, 0)), cookie, referer)?;
    if code != 206 && code != 200 {
        return Err(format!("Server menolak (HTTP {code})"));
    }
    let final_url = query_final_url(r.0).unwrap_or(resolved_url);
    let filename = query_header_str(r.0, WINHTTP_QUERY_CONTENT_DISPOSITION).and_then(|d| parse_disposition_filename(&d));
    if code == 206 {
        if let Some(total) = query_header_str(r.0, WINHTTP_QUERY_CONTENT_RANGE).and_then(|cr| parse_content_range(&cr)) {
            return Ok(ProbeResult { final_url, total, range_ok: true, filename });
        }
    }
    let total = query_header_str(r.0, WINHTTP_QUERY_CONTENT_LENGTH).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    Ok(ProbeResult { final_url, total, range_ok: false, filename })
}

struct Shared {
    url: Mutex<String>,
    cookie: String,
    referer: String,
    conns: u8,
    path: Mutex<PathBuf>,
    total: AtomicU64,
    got: AtomicU64,
    active: AtomicU32,
    range_ok: AtomicBool,
    need_verify: AtomicBool,
    paused: AtomicBool,
    canceled: AtomicBool,
    running_loop: AtomicBool,
    segs: Mutex<Vec<Seg>>,
    status: Mutex<Status>,
}

pub struct Job {
    shared: Arc<Shared>,
}

fn validate_sidecar(sc: &Sidecar, expected_total: u64) -> bool {
    if sc.total == 0 || sc.segments.is_empty() {
        return false;
    }
    if expected_total > 0 && sc.total != expected_total {
        return false;
    }
    sc.segments.iter().all(|seg| {
        seg.start <= seg.end
            && seg.end < sc.total
            && seg.done <= seg.len()
    })
}

impl Job {
    /// Mulai unduhan Turbo baru. Jika `target` berupa folder, nama berkas ditentukan otomatis.
    pub fn start(url: String, target: PathBuf, conns: u8, cookie: String, referer: String, pre_probed: Option<(String, u64, bool)>) -> Self {
        let (eff_url, total, range_ok, init_status) = match pre_probed {
            Some((u, t, ok)) => (u, t, ok, Status::Running),
            None => (url, 0, false, Status::Probing),
        };
        let shared = Arc::new(Shared {
            url: Mutex::new(eff_url),
            cookie,
            referer,
            conns: conns.clamp(1, 16),
            path: Mutex::new(target),
            total: AtomicU64::new(total),
            got: AtomicU64::new(0),
            active: AtomicU32::new(0),
            range_ok: AtomicBool::new(range_ok),
            need_verify: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            canceled: AtomicBool::new(false),
            running_loop: AtomicBool::new(false),
            segs: Mutex::new(Vec::new()),
            status: Mutex::new(init_status),
        });
        let job = Self { shared };
        job.spawn_runner();
        job
    }

    /// Muat unduhan Turbo yang sebelumnya dijeda/terhenti (termasuk dari sesi sebelumnya).
    pub fn from_saved(url: String, target: PathBuf, total: u64, conns: u8) -> Self {
        let (segs, got, range_ok) = if let Ok(raw) = std::fs::read(sidecar_path(&target)) {
            if let Ok(sc) = serde_json::from_slice::<Sidecar>(&raw) {
                if validate_sidecar(&sc, total) {
                    let g: u64 = sc.segments.iter().fold(0u64, |a, s| a.saturating_add(s.done));
                    (sc.segments, g, true)
                } else {
                    (Vec::new(), 0, false)
                }
            } else {
                (Vec::new(), 0, false)
            }
        } else {
            (Vec::new(), 0, false)
        };
        let shared = Arc::new(Shared {
            url: Mutex::new(url),
            cookie: String::new(),
            referer: String::new(),
            conns: conns.clamp(1, 16),
            path: Mutex::new(target),
            total: AtomicU64::new(total),
            got: AtomicU64::new(got),
            active: AtomicU32::new(0),
            range_ok: AtomicBool::new(range_ok),
            need_verify: AtomicBool::new(false),
            paused: AtomicBool::new(true),
            canceled: AtomicBool::new(false),
            running_loop: AtomicBool::new(false),
            segs: Mutex::new(segs),
            status: Mutex::new(Status::Paused),
        });
        Self { shared }
    }

    pub fn pause(&self) {
        self.shared.paused.store(true, Ordering::Release);
    }

    /// Jeda unduhan saat aplikasi keluar dan simpan sidecar `.part.tmp` agar progres bisa dilanjutkan.
    pub fn pause_and_flush(&self) {
        self.shared.paused.store(true, Ordering::Release);
        let target = lock_or_recover(&self.shared.path).clone();
        if !self.shared.canceled.load(Ordering::Acquire) {
            save_sidecar(&self.shared, &target);
        }
    }

    pub fn resume(&self) {
        if self.shared.canceled.load(Ordering::Acquire) {
            return;
        }
        self.shared.paused.store(false, Ordering::Release);
        {
            let mut st = lock_or_recover(&self.shared.status);
            if self.shared.canceled.load(Ordering::Acquire) {
                return;
            }
            *st = Status::Running;
        }
        self.spawn_runner();
    }

    /// Ganti tautan unduhan (ala IDM "Refresh Download Address") lalu lanjutkan dari progres `.part` tanpa mengulang dari 0%.
    pub fn refresh_url(&self, new_url: String) -> Result<(), &'static str> {
        let u = new_url.trim().to_string();
        if (!u.starts_with("http://") && !u.starts_with("https://"))
            || u.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
        {
            return Err("Masukkan tautan HTTP/HTTPS yang valid.");
        }
        if self.shared.canceled.load(Ordering::Acquire) {
            return Err("Unduhan sudah dibatalkan.");
        }
        if self.shared.running_loop.load(Ordering::Acquire) {
            return Err("Jeda unduhan dulu sebelum mengganti tautan.");
        }
        *lock_or_recover(&self.shared.url) = u;
        self.shared.need_verify.store(true, Ordering::Release);
        self.shared.paused.store(false, Ordering::Release);
        *lock_or_recover(&self.shared.status) = Status::Probing;
        self.spawn_runner();
        Ok(())
    }

    pub fn cancel(&self) {
        self.shared.canceled.store(true, Ordering::Release);
        self.shared.paused.store(false, Ordering::Release);
        let was_running = {
            let mut st = lock_or_recover(&self.shared.status);
            let running = self.shared.running_loop.load(Ordering::Acquire);
            *st = Status::Error("Dibatalkan".into());
            running
        };
        if !was_running {
            let target = lock_or_recover(&self.shared.path).clone();
            let _ = std::fs::remove_file(part_path(&target));
            let _ = std::fs::remove_file(sidecar_path(&target));
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let status = lock_or_recover(&self.shared.status).clone();
        let segs = lock_or_recover(&self.shared.segs);
        let segments: Vec<(u64, u64)> = segs.iter().map(|s| (s.done, s.len())).collect();
        let path = lock_or_recover(&self.shared.path).clone();
        let total = self.shared.total.load(Ordering::Relaxed);
        let got = self.shared.got.load(Ordering::Relaxed);
        let can_resume = matches!(status, Status::Paused | Status::Error(_))
            && !self.shared.canceled.load(Ordering::Acquire)
            && !lock_or_recover(&self.shared.url).is_empty();
        Snapshot {
            status,
            got,
            total,
            active: self.shared.active.load(Ordering::Relaxed),
            segments,
            path,
            can_resume,
        }
    }

    fn spawn_runner(&self) {
        if self.shared.running_loop.swap(true, Ordering::AcqRel) {
            return;
        }
        let s = self.shared.clone();
        std::thread::spawn(move || {
            while run_job(&s) {}
            s.running_loop.store(false, Ordering::Release);
        });
    }
}

fn save_sidecar(s: &Shared, target: &Path) {
    let segs = lock_or_recover(&s.segs).clone();
    if segs.is_empty() {
        return;
    }
    let sc = Sidecar {
        url: lock_or_recover(&s.url).clone(),
        total: s.total.load(Ordering::Relaxed),
        segments: segs,
    };
    if let Ok(raw) = serde_json::to_vec(&sc) {
        let dest = sidecar_path(target);
        let mut tmp_os = dest.as_os_str().to_os_string();
        tmp_os.push(".new");
        let tmp = PathBuf::from(tmp_os);
        let written = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut f = File::create(&tmp)?;
            f.write_all(&raw)?;
            f.sync_all()?;
            drop(f);
            Ok(())
        })();
        if written.is_ok() {
            if std::fs::rename(&tmp, &dest).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

fn run_job(s: &Arc<Shared>) -> bool {
    // 0. Jika tautan baru saja diganti (Refresh Link), verifikasi ukuran & dukungan Range terlebih dahulu
    //    agar berkas `.part` lama tetap aman dan dilanjutkan dari byte terakhir tanpa korup.
    if s.need_verify.swap(false, Ordering::AcqRel) {
        let cur_url = lock_or_recover(&s.url).clone();
        *lock_or_recover(&s.status) = Status::Probing;
        match probe_range(&cur_url, &s.cookie, &s.referer, 12_000) {
            Ok(pr) => {
                let old_total = s.total.load(Ordering::Relaxed);
                if old_total > 0 && pr.total > 0 && pr.total != old_total {
                    *lock_or_recover(&s.status) = Status::Error("Ukuran berkas di tautan baru tidak cocok".into());
                    return false;
                }
                if s.got.load(Ordering::Relaxed) > 0 && !pr.range_ok {
                    *lock_or_recover(&s.status) = Status::Error("Tautan baru tidak mendukung lanjut (Range)".into());
                    return false;
                }
                *lock_or_recover(&s.url) = pr.final_url;
                s.range_ok.store(pr.range_ok, Ordering::Relaxed);
                if old_total == 0 && pr.total > 0 {
                    s.total.store(pr.total, Ordering::Relaxed);
                }
                let target = lock_or_recover(&s.path).clone();
                save_sidecar(s, &target);
            }
            Err(e) => {
                *lock_or_recover(&s.status) = Status::Error(e);
                return false;
            }
        }
    }

    // 1. Probe jika ukuran/Range belum diketahui.
    if s.total.load(Ordering::Relaxed) == 0 || lock_or_recover(&s.segs).is_empty() {
        let cur_url = lock_or_recover(&s.url).clone();
        if s.total.load(Ordering::Relaxed) == 0 {
            *lock_or_recover(&s.status) = Status::Probing;
            match probe_range(&cur_url, &s.cookie, &s.referer, 12_000) {
                Ok(pr) => {
                    *lock_or_recover(&s.url) = pr.final_url.clone();
                    s.total.store(pr.total, Ordering::Relaxed);
                    s.range_ok.store(pr.range_ok, Ordering::Relaxed);
                    let mut p = lock_or_recover(&s.path);
                    if p.is_dir() {
                        let fname = pr.filename.unwrap_or_else(|| filename_from_url(&pr.final_url));
                        *p = unique_path(&p, &fname);
                    }
                }
                Err(e) => {
                    *lock_or_recover(&s.status) = Status::Error(e);
                    return false;
                }
            }
        } else {
            let mut p = lock_or_recover(&s.path);
            if p.is_dir() {
                let fname = filename_from_url(&cur_url);
                *p = unique_path(&p, &fname);
            }
        }
        if s.canceled.load(Ordering::Relaxed) {
            *lock_or_recover(&s.status) = Status::Error("Dibatalkan".into());
            return false;
        }
        if s.paused.load(Ordering::Relaxed) {
            *lock_or_recover(&s.status) = Status::Paused;
            return false;
        }
        let total = s.total.load(Ordering::Relaxed);
        let range_ok = s.range_ok.load(Ordering::Relaxed);
        let mut segs = lock_or_recover(&s.segs);
        if segs.is_empty() {
            if range_ok && total >= MIN_MULTI_BYTES && s.conns > 1 {
                *segs = build_segments(total, s.conns);
            } else if total > 0 {
                segs.push(Seg { start: 0, end: total - 1, done: 0, active: false });
            }
        }
    }

    let target = lock_or_recover(&s.path).clone();
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let part = part_path(&target);
    let total = s.total.load(Ordering::Relaxed);
    let range_ok = s.range_ok.load(Ordering::Relaxed);

    // Jika berkas `.part` hilang (mis. dihapus/dipindah aplikasi lain), reset progres segmen
    // agar tidak pernah menghasilkan berkas berisi nol byte.
    let part_existed = part.is_file();
    if !part_existed {
        let mut segs = lock_or_recover(&s.segs);
        for seg in segs.iter_mut() {
            seg.done = 0;
            seg.active = false;
        }
        s.got.store(0, Ordering::Relaxed);
    }

    // Kunci berkas `.part` hanya untuk baca (FILE_SHARE_READ = 1) tanpa SHARE_DELETE/SHARE_WRITE
    // agar skrip perapi folder atau proses lain tidak bisa memindahkannya saat sedang diunduh.
    const FILE_SHARE_READ: u32 = 1;
    let file = match OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ)
        .open(&part)
    {
        Ok(f) => f,
        Err(_) => {
            *lock_or_recover(&s.status) = Status::Error("Berkas gagal ditulis".into());
            return false;
        }
    };
    if !range_ok {
        // Non-Range selalu mengunduh dari byte 0: kosongkan .part agar sisa percobaan lama tidak korup.
        if file.set_len(0).is_err() {
            *lock_or_recover(&s.status) = Status::Error("Berkas gagal ditulis".into());
            return false;
        }
    } else if total > 0 && file.metadata().map(|m| m.len()).unwrap_or(0) < total && file.set_len(total).is_err() {
        *lock_or_recover(&s.status) = Status::Error("Ruang disk tidak cukup".into());
        return false;
    }
    let file = Arc::new(file);
    {
        let mut st = lock_or_recover(&s.status);
        if s.canceled.load(Ordering::Acquire) {
            *st = Status::Error("Dibatalkan".into());
            drop(st);
            drop(file);
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(sidecar_path(&target));
            return false;
        }
        *st = Status::Running;
    }

    // 2. Jalankan unduhan: multi-koneksi (Range) atau satu aliran (non-Range).
    let err_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    if range_ok && total > 0 {
        {
            let mut segs = lock_or_recover(&s.segs);
            for seg in segs.iter_mut() {
                seg.active = false;
            }
            s.got.store(segs.iter().map(|x| x.done).sum(), Ordering::Relaxed);
        }
        let n_workers = (s.conns.clamp(1, 16) as usize).min(lock_or_recover(&s.segs).len().max(1));
        let mut handles = Vec::with_capacity(n_workers);
        for _ in 0..n_workers {
            let s2 = s.clone();
            let f2 = file.clone();
            let e2 = err_slot.clone();
            handles.push(std::thread::spawn(move || worker_range(&s2, &f2, &e2)));
        }
        for h in handles {
            let _ = h.join();
        }
    } else {
        s.got.store(0, Ordering::Relaxed);
        s.active.store(1, Ordering::Relaxed);
        if let Err(e) = download_single(s, &file) {
            *lock_or_recover(&err_slot) = Some(e);
        }
        s.active.store(0, Ordering::Relaxed);
    }

    drop(file);

    // 3. Finalisasi sesuai status akhir di bawah kunci `status` agar tidak menimpa `cancel()`.
    if s.canceled.load(Ordering::Acquire) {
        *lock_or_recover(&s.status) = Status::Error("Dibatalkan".into());
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(sidecar_path(&target));
        return false;
    }
    if s.paused.load(Ordering::Acquire) {
        save_sidecar(s, &target);
        let canceled = {
            let mut st = lock_or_recover(&s.status);
            if s.canceled.load(Ordering::Acquire) {
                *st = Status::Error("Dibatalkan".into());
                true
            } else {
                *st = Status::Paused;
                false
            }
        };
        if canceled {
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(sidecar_path(&target));
        }
        return false;
    }
    let all_done = if range_ok && total > 0 {
        let segs_ok = {
            let segs = lock_or_recover(&s.segs);
            !segs.is_empty() && segs.iter().all(Seg::finished)
        };
        let disk_ok = std::fs::metadata(&part).map(|m| m.len() >= total).unwrap_or(false);
        segs_ok && disk_ok && s.got.load(Ordering::Relaxed) >= total
    } else {
        lock_or_recover(&err_slot).is_none() && part.is_file()
    };
    if all_done {
        let final_target = if target.exists() {
            unique_path(target.parent().unwrap_or(Path::new(".")), &target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download.bin".into()))
        } else {
            target.clone()
        };
        let canceled = {
            let mut st = lock_or_recover(&s.status);
            if s.canceled.load(Ordering::Acquire) {
                *st = Status::Error("Dibatalkan".into());
                true
            } else {
                if std::fs::rename(&part, &final_target).is_ok() {
                    let _ = std::fs::remove_file(sidecar_path(&target));
                    *lock_or_recover(&s.path) = final_target;
                    let got = s.got.load(Ordering::Relaxed);
                    if s.total.load(Ordering::Relaxed) == 0 {
                        s.total.store(got, Ordering::Relaxed);
                    }
                    *st = Status::Done;
                } else {
                    *st = Status::Error("Berkas gagal ditulis".into());
                }
                false
            }
        };
        if canceled {
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(sidecar_path(&target));
        }
        false
    } else if lock_or_recover(&err_slot).is_none() && !s.paused.load(Ordering::Acquire) && !s.canceled.load(Ordering::Acquire) {
        // Worker berhenti bersih karena jeda lalu pengguna langsung menekan Lanjut sebelum loop selesai:
        // ulangi loop tanpa gagal "Koneksi terputus".
        true
    } else {
        save_sidecar(s, &target);
        let canceled = {
            let mut st = lock_or_recover(&s.status);
            if s.canceled.load(Ordering::Acquire) {
                *st = Status::Error("Dibatalkan".into());
                true
            } else {
                let msg = lock_or_recover(&err_slot).clone().unwrap_or_else(|| "Koneksi terputus".into());
                *st = Status::Error(msg);
                false
            }
        };
        if canceled {
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(sidecar_path(&target));
        }
        false
    }
}

/// Ambil segmen bebas berikutnya, atau curi separuh sisa segmen aktif terbesar (work-stealing ala IDM).
fn claim_segment(segs: &mut Vec<Seg>) -> Option<usize> {
    if let Some((idx, seg)) = segs.iter_mut().enumerate().find(|(_, x)| !x.active && !x.finished()) {
        seg.active = true;
        return Some(idx);
    }
    // Semua segmen sedang dikerjakan: cari segmen aktif dengan sisa terbesar >= STEAL_MIN_BYTES.
    let (victim_idx, rem) = segs
        .iter()
        .enumerate()
        .filter(|(_, x)| x.active)
        .map(|(i, x)| (i, x.remaining()))
        .max_by_key(|&(_, r)| r)?;
    if rem < STEAL_MIN_BYTES || segs.len() >= 32 {
        return None;
    }
    let old_end = segs[victim_idx].end;
    let cur = segs[victim_idx].start + segs[victim_idx].done;
    let mid = cur + rem / 2;
    if mid <= cur || mid > old_end {
        return None;
    }
    segs[victim_idx].end = mid - 1;
    segs.push(Seg { start: mid, end: old_end, done: 0, active: true });
    Some(segs.len() - 1)
}

fn worker_range(s: &Arc<Shared>, file: &File, err_slot: &Arc<Mutex<Option<String>>>) {
    let url = lock_or_recover(&s.url).clone();
    let Ok(sess) = open_session(20_000) else {
        let mut slot = lock_or_recover(err_slot);
        if slot.is_none() {
            *slot = Some("Gagal membuka sesi HTTP".into());
        }
        return;
    };
    loop {
        if s.paused.load(Ordering::Relaxed) || s.canceled.load(Ordering::Relaxed) {
            return;
        }
        let idx = {
            let mut segs = lock_or_recover(&s.segs);
            claim_segment(&mut segs)
        };
        let Some(idx) = idx else { return };
        s.active.fetch_add(1, Ordering::Relaxed);
        let mut attempt = 0u32;
        loop {
            if s.paused.load(Ordering::Relaxed) || s.canceled.load(Ordering::Relaxed) {
                break;
            }
            let (cur, end) = {
                let segs = lock_or_recover(&s.segs);
                let seg = &segs[idx];
                if seg.finished() {
                    break;
                }
                (seg.start + seg.done, seg.end)
            };
            match stream_range(&sess, s, file, &url, idx, cur, end) {
                Ok(()) => break,
                Err(e) => {
                    attempt += 1;
                    if attempt >= 3 || s.paused.load(Ordering::Relaxed) || s.canceled.load(Ordering::Relaxed) {
                        let mut slot = lock_or_recover(err_slot);
                        if slot.is_none() {
                            *slot = Some(e);
                        }
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(400 * attempt as u64));
                }
            }
        }
        lock_or_recover(&s.segs)[idx].active = false;
        s.active.fetch_sub(1, Ordering::Relaxed);
    }
}

fn stream_range(sess: &H, s: &Shared, file: &File, url: &str, idx: usize, from: u64, to: u64) -> Result<(), String> {
    let (_c, r, _final_url, code) = open_request_following_redirects(sess, url, Some((from, to)), &s.cookie, &s.referer)?;
    if code != 206 && !(code == 200 && from == 0) {
        return Err(format!("Server menolak rentang (HTTP {code})"));
    }
    if code == 206 {
        let cr = query_header_str(r.0, WINHTTP_QUERY_CONTENT_RANGE)
            .ok_or_else(|| "Header Content-Range tidak ada".to_string())?;
        let (cr_start, cr_total) = parse_content_range_start(&cr)
            .ok_or_else(|| "Header Content-Range tidak valid".to_string())?;
        if cr_start != from {
            return Err("Offset Content-Range tidak cocok".into());
        }
        let expected_total = s.total.load(Ordering::Relaxed);
        if let Some(t) = cr_total {
            if expected_total > 0 && t != expected_total {
                return Err("Ukuran total Content-Range berubah".into());
            }
        }
    }
    unsafe {
        let mut buf = vec![0u8; 65_536];
        let mut offset = from;
        let (mut win_start, mut win_bytes) = (Instant::now(), 0u64);
        loop {
            if s.paused.load(Ordering::Relaxed) || s.canceled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let cur_end = lock_or_recover(&s.segs)[idx].end;
            if offset > cur_end {
                return Ok(());
            }
            let mut got = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got).map_err(|_| "Koneksi terputus".to_string())?;
            if got == 0 {
                break;
            }
            let cur_end = lock_or_recover(&s.segs)[idx].end;
            let allowed = (cur_end.saturating_sub(offset) + 1).min(got as u64) as usize;
            if allowed == 0 {
                return Ok(());
            }
            write_all_at(file, &buf[..allowed], offset)?;
            offset += allowed as u64;
            {
                let mut segs = lock_or_recover(&s.segs);
                segs[idx].done += allowed as u64;
            }
            s.got.fetch_add(allowed as u64, Ordering::Relaxed);
            pace_download(s, &mut win_start, &mut win_bytes, allowed as u64);
            if offset > cur_end {
                return Ok(());
            }
        }
        let finished = lock_or_recover(&s.segs)[idx].finished();
        if finished { Ok(()) } else { Err("Koneksi terputus".into()) }
    }
}

fn download_single(s: &Shared, file: &File) -> Result<(), String> {
    let url = lock_or_recover(&s.url).clone();
    let sess = open_session(30_000)?;
    let (_c, r, _final_url, code) = open_request_following_redirects(&sess, &url, None, &s.cookie, &s.referer)?;
    if code != 200 {
        return Err(format!("Server menolak (HTTP {code})"));
    }
    unsafe {
        let mut buf = vec![0u8; 65_536];
        let mut offset = 0u64;
        let (mut win_start, mut win_bytes) = (Instant::now(), 0u64);
        loop {
            if s.paused.load(Ordering::Relaxed) || s.canceled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let mut got = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got).map_err(|_| "Koneksi terputus".to_string())?;
            if got == 0 {
                break;
            }
            write_all_at(file, &buf[..got as usize], offset)?;
            offset += got as u64;
            s.got.store(offset, Ordering::Relaxed);
            pace_download(s, &mut win_start, &mut win_bytes, got as u64);
            let mut segs = lock_or_recover(&s.segs);
            if let Some(first) = segs.first_mut() {
                first.done = offset.min(first.len());
            }
        }
        let expected_total = s.total.load(Ordering::Relaxed);
        if expected_total > 0 && offset < expected_total {
            return Err("Koneksi terputus".into());
        }
        if file.set_len(offset).is_err() {
            return Err("Berkas gagal ditulis".into());
        }
        Ok(())
    }
}

fn write_all_at(file: &File, mut buf: &[u8], mut offset: u64) -> Result<(), String> {
    while !buf.is_empty() {
        let n = file.seek_write(buf, offset).map_err(|_| "Berkas gagal ditulis".to_string())?;
        if n == 0 {
            return Err("Berkas gagal ditulis".into());
        }
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

/// Pilihan format unduhan untuk YouTube & media sosial via `yt-dlp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YtdlpFmt {
    BestMp4,
    Mp4720,
    Mp4480,
    AudioMp3,
    AudioM4a,
}

impl YtdlpFmt {
    pub fn ext(self) -> &'static str {
        match self {
            Self::BestMp4 | Self::Mp4720 | Self::Mp4480 => "mp4",
            Self::AudioMp3 => "mp3",
            Self::AudioM4a => "m4a",
        }
    }
    pub fn tag(self) -> &'static str {
        match self {
            Self::BestMp4 => "MP4 HD",
            Self::Mp4720 => "720p",
            Self::Mp4480 => "480p",
            Self::AudioMp3 => "MP3",
            Self::AudioM4a => "M4A",
        }
    }
}

/// Deteksi cepat halaman video/audio yang didukung `yt-dlp` (0 MB RAM, tanpa panggilan jaringan).
pub fn is_ytdlp_page(url: &str) -> Option<&'static str> {
    let u = url.trim();
    if !u.starts_with("http://") && !u.starts_with("https://") {
        return None;
    }
    let host = crate::store::host_of(u).to_ascii_lowercase();
    let after = u.split_once("://").map_or("", |x| x.1);
    let path_q = after.find('/').map_or("", |i| &after[i..]).to_ascii_lowercase();
    let path = path_q.split(['?', '#']).next().unwrap_or("");
    let is_host = |d: &str| host == d || host.ends_with(&format!(".{d}"));

    if is_host("youtube.com") {
        if (path == "/watch" && path_q.contains("v="))
            || path.starts_with("/shorts/")
            || path.starts_with("/live/")
        {
            return Some("YouTube");
        }
        return None;
    }
    if host == "youtu.be" && path.len() > 1 {
        return Some("YouTube");
    }
    if is_host("tiktok.com") && (path.contains("/video/") || path.contains("/photo/")) {
        return Some("TikTok");
    }
    if is_host("instagram.com")
        && (path.starts_with("/reel/") || path.starts_with("/reels/") || path.starts_with("/p/") || path.starts_with("/tv/"))
    {
        return Some("Instagram");
    }
    if (is_host("x.com") || is_host("twitter.com")) && path.contains("/status/") {
        return Some("X");
    }
    if (is_host("facebook.com") && (path.starts_with("/watch") || path.starts_with("/reel/") || path.contains("/videos/")))
        || host == "fb.watch"
    {
        return Some("Facebook");
    }
    if is_host("twitch.tv") && (path.starts_with("/videos/") || host.starts_with("clips.")) {
        return Some("Twitch");
    }
    if is_host("bilibili.com") && path.starts_with("/video/") {
        return Some("Bilibili");
    }
    if is_host("dailymotion.com") && path.starts_with("/video/") {
        return Some("Dailymotion");
    }
    if is_host("vimeo.com") && path.trim_start_matches('/').chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return Some("Vimeo");
    }
    if is_host("soundcloud.com") {
        let segs = path.trim_matches('/').split('/').filter(|s| !s.is_empty()).count();
        if segs >= 2 {
            return Some("SoundCloud");
        }
    }
    if is_host("reddit.com") && path.contains("/comments/") {
        return Some("Reddit");
    }
    None
}

fn find_tool(data_dir: &Path, exe: &str) -> Option<PathBuf> {
    let local = data_dir.join("tools").join(exe);
    if local.is_file() {
        return Some(local);
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join(exe);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(la) = std::env::var_os("LOCALAPPDATA") {
        let wg = PathBuf::from(la).join("Microsoft\\WinGet\\Links").join(exe);
        if wg.is_file() {
            return Some(wg);
        }
    }
    None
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

/// Unduh `yt-dlp.exe` resmi terbaru dari GitHub ke `<data_dir>\tools\yt-dlp.exe` bila belum terpasang.
/// Wajib lolos verifikasi SHA-256 terhadap `SHA2-256SUMS` sebelum dipindahkan ke target.
fn ensure_ytdlp(data_dir: &Path, canceled: &AtomicBool) -> Result<PathBuf, String> {
    static INSTALL_LOCK: Mutex<()> = Mutex::new(());
    const MAX_YTDLP_BYTES: usize = 64 * 1024 * 1024;
    if let Some(p) = find_tool(data_dir, "yt-dlp.exe") {
        return Ok(p);
    }
    let _guard = lock_or_recover(&INSTALL_LOCK);
    if let Some(p) = find_tool(data_dir, "yt-dlp.exe") {
        return Ok(p);
    }
    let dir = data_dir.join("tools");
    std::fs::create_dir_all(&dir).map_err(|_| "Folder tools gagal dibuat".to_string())?;
    let target = dir.join("yt-dlp.exe");
    let tmp = dir.join(format!("yt-dlp.{}.tmp", std::process::id()));
    let sums_url = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/SHA2-256SUMS";
    let sess = open_session(30_000)?;
    let (_c0, r0, resolved_sums, code0) = open_request_following_redirects(&sess, sums_url, None, "", "")?;
    if code0 != 200 {
        return Err("Gagal mengunduh checksum yt-dlp".into());
    }
    let final_sums = query_final_url(r0.0).unwrap_or(resolved_sums);
    let mut sums_raw = Vec::new();
    unsafe {
        let mut buf = [0u8; 8192];
        loop {
            if canceled.load(Ordering::Relaxed) {
                return Err("Dibatalkan".into());
            }
            let mut got = 0u32;
            WinHttpReadData(r0.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got)
                .map_err(|_| "Gagal mengunduh checksum yt-dlp".to_string())?;
            if got == 0 {
                break;
            }
            sums_raw.extend_from_slice(&buf[..got as usize]);
            if sums_raw.len() > 1_048_576 {
                return Err("Checksum yt-dlp terlalu besar".into());
            }
        }
    }
    let sums_txt = String::from_utf8_lossy(&sums_raw);
    let expected = parse_sha256_for(&sums_txt, "yt-dlp.exe")
        .ok_or_else(|| "Checksum yt-dlp.exe tidak ditemukan".to_string())?;
    let url = final_sums
        .rsplit_once('/')
        .map(|(base, _)| format!("{base}/yt-dlp.exe"))
        .unwrap_or_else(|| "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe".into());
    let (_c, r, _final_url, code) = open_request_following_redirects(&sess, &url, None, "", "")?;
    if code != 200 {
        return Err(format!("Gagal mengunduh yt-dlp (HTTP {code})"));
    }
    unsafe {
        let mut f = File::create(&tmp).map_err(|_| "Gagal menulis yt-dlp.exe".to_string())?;
        let mut buf = vec![0u8; 65_536];
        let mut written = 0usize;
        loop {
            if canceled.load(Ordering::Relaxed) {
                drop(f);
                let _ = std::fs::remove_file(&tmp);
                return Err("Dibatalkan".into());
            }
            let mut got = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got).map_err(|_| {
                let _ = std::fs::remove_file(&tmp);
                "Koneksi terputus".to_string()
            })?;
            if got == 0 {
                break;
            }
            written = written.saturating_add(got as usize);
            if written > MAX_YTDLP_BYTES {
                drop(f);
                let _ = std::fs::remove_file(&tmp);
                return Err("Ukuran yt-dlp.exe melebihi batas".into());
            }
            std::io::Write::write_all(&mut f, &buf[..got as usize]).map_err(|_| {
                let _ = std::fs::remove_file(&tmp);
                "Gagal menulis yt-dlp.exe".to_string()
            })?;
        }
    }
    let mut verify_f = File::open(&tmp).map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        "Gagal memverifikasi yt-dlp.exe".to_string()
    })?;
    let (digest, _, _) = crate::google::sha256_reader(&mut verify_f, MAX_YTDLP_BYTES).map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        "Gagal memverifikasi yt-dlp.exe".to_string()
    })?;
    drop(verify_f);
    let got_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if !ct_eq_ascii_ci(&got_hex, &expected) {
        let _ = std::fs::remove_file(&tmp);
        return Err("Verifikasi SHA-256 yt-dlp.exe gagal".into());
    }
    std::fs::rename(&tmp, &target).map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        "Gagal memasang yt-dlp.exe".to_string()
    })?;
    Ok(target)
}

#[derive(Clone)]
pub struct YtdlpSnap {
    pub status: Status,
    pub note: String,
    pub got: u64,
    pub total: u64,
    pub speed: f64,
    pub path: PathBuf,
}

struct YtShared {
    status: Mutex<Status>,
    note: Mutex<String>,
    got: AtomicU64,
    total: AtomicU64,
    speed_bps: AtomicU64,
    path: Mutex<PathBuf>,
    canceled: AtomicBool,
    child: Mutex<Option<Child>>,
}

/// Tugas unduhan media YouTube/Sosmed via `yt-dlp` (0 MB RAM saat selesai).
pub struct YtdlpJob {
    shared: Arc<YtShared>,
}

impl Drop for YtdlpJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(crate) fn parse_ytdlp_prog(line: &str) -> Option<(u64, u64, u64)> {
    let rest = line.trim().strip_prefix("MADIFY_PROG|")?;
    let mut parts = rest.split('|');
    let got = parts.next()?.trim().parse::<f64>().ok().map(|v| v.max(0.0) as u64).unwrap_or(0);
    let tot_a = parts.next()?.trim().parse::<f64>().ok().map(|v| v.max(0.0) as u64).unwrap_or(0);
    let tot_b = parts.next()?.trim().parse::<f64>().ok().map(|v| v.max(0.0) as u64).unwrap_or(0);
    let spd = parts.next().and_then(|s| s.trim().parse::<f64>().ok()).map(|v| v.max(0.0) as u64).unwrap_or(0);
    Some((got, if tot_a > 0 { tot_a } else { tot_b }, spd))
}

fn kill_process_tree(pid: u32) {
    let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let taskkill = PathBuf::from(sys_root).join("System32").join("taskkill.exe");
    let _ = Command::new(taskkill)
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .status();
}

impl YtdlpJob {
    pub fn start(url: String, fmt: YtdlpFmt, subs: bool, data_dir: PathBuf, out_dir: PathBuf, init_path: PathBuf) -> Self {
        let shared = Arc::new(YtShared {
            status: Mutex::new(Status::Probing),
            note: Mutex::new("Menyiapkan yt-dlp…".into()),
            got: AtomicU64::new(0),
            total: AtomicU64::new(0),
            speed_bps: AtomicU64::new(0),
            path: Mutex::new(init_path),
            canceled: AtomicBool::new(false),
            child: Mutex::new(None),
        });
        let s = shared.clone();
        std::thread::spawn(move || run_ytdlp(&s, &url, fmt, subs, &data_dir, &out_dir));
        Self { shared }
    }

    pub fn cancel(&self) {
        self.shared.canceled.store(true, Ordering::Release);
        let child = lock_or_recover(&self.shared.child).take();
        *lock_or_recover(&self.shared.status) = Status::Error("Dibatalkan".into());
        if let Some(mut ch) = child {
            let pid = ch.id();
            std::thread::spawn(move || {
                kill_process_tree(pid);
                let _ = ch.kill();
                let _ = ch.wait();
            });
        }
    }

    pub fn snapshot(&self) -> YtdlpSnap {
        YtdlpSnap {
            status: lock_or_recover(&self.shared.status).clone(),
            note: lock_or_recover(&self.shared.note).clone(),
            got: self.shared.got.load(Ordering::Relaxed),
            total: self.shared.total.load(Ordering::Relaxed),
            speed: self.shared.speed_bps.load(Ordering::Relaxed) as f64,
            path: lock_or_recover(&self.shared.path).clone(),
        }
    }
}

fn is_valid_ytdlp_output(path: &Path, out_dir: &Path) -> bool {
    let (Ok(canon_p), Ok(canon_dir)) = (std::fs::canonicalize(path), std::fs::canonicalize(out_dir)) else {
        return false;
    };
    canon_p.is_file() && canon_p.starts_with(&canon_dir)
}

fn handle_ytdlp_line(s: &Arc<YtShared>, line: &str, last_err: &Mutex<Option<String>>, allow_file: bool, out_dir: &Path) {
    let trimmed = line.trim();
    if let Some((got, total, spd)) = parse_ytdlp_prog(trimmed) {
        s.got.store(got, Ordering::Relaxed);
        if total > 0 {
            s.total.store(total, Ordering::Relaxed);
        }
        s.speed_bps.store(spd, Ordering::Relaxed);
        *lock_or_recover(&s.status) = Status::Running;
        lock_or_recover(&s.note).clear();
    } else if allow_file {
        if let Some(fp) = trimmed.strip_prefix("MADIFY_FILE|") {
            let fp = fp.trim();
            if !fp.is_empty() {
                let p = PathBuf::from(fp);
                if is_valid_ytdlp_output(&p, out_dir) {
                    *lock_or_recover(&s.path) = p;
                }
            }
        } else if trimmed.starts_with("[Merger]") || trimmed.starts_with("[ExtractAudio]") {
            *lock_or_recover(&s.note) = "Menggabungkan audio & video…".into();
            s.speed_bps.store(0, Ordering::Relaxed);
        } else if let Some(err) = trimmed.strip_prefix("ERROR:") {
            let msg = err.trim();
            if !msg.is_empty() {
                let short: String = msg.chars().take(120).collect();
                *lock_or_recover(last_err) = Some(short);
            }
        }
    } else if trimmed.starts_with("[Merger]") || trimmed.starts_with("[ExtractAudio]") {
        *lock_or_recover(&s.note) = "Menggabungkan audio & video…".into();
        s.speed_bps.store(0, Ordering::Relaxed);
    } else if let Some(err) = trimmed.strip_prefix("ERROR:") {
        let msg = err.trim();
        if !msg.is_empty() {
            let short: String = msg.chars().take(120).collect();
            *lock_or_recover(last_err) = Some(short);
        }
    }
}

fn run_ytdlp(s: &Arc<YtShared>, url: &str, fmt: YtdlpFmt, subs: bool, data_dir: &Path, out_dir: &Path) {
    let yt_exe = match ensure_ytdlp(data_dir, &s.canceled) {
        Ok(p) => p,
        Err(e) => {
            *lock_or_recover(&s.status) = Status::Error(e);
            return;
        }
    };
    if s.canceled.load(Ordering::Relaxed) {
        *lock_or_recover(&s.status) = Status::Error("Dibatalkan".into());
        return;
    }
    let has_ffmpeg = find_tool(data_dir, "ffmpeg.exe");
    let tmp_dir = data_dir.join("dl_tmp");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let _ = std::fs::create_dir_all(out_dir);

    *lock_or_recover(&s.note) = "Mengambil info video…".into();
    let mut cmd = Command::new(&yt_exe);
    cmd.args([
        "--no-playlist",
        "--no-simulate",
        "--newline",
        "--progress",
        "--no-color",
        "--windows-filenames",
        "--encoding",
        "utf-8",
        "--progress-template",
        "download:MADIFY_PROG|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s",
        "--print",
        "after_move:MADIFY_FILE|%(filepath)s",
        "-o",
        "%(title).110B.%(ext)s",
    ]);
    cmd.arg("-P").arg(format!("home:{}", out_dir.display()));
    cmd.arg("-P").arg(format!("temp:{}", tmp_dir.display()));
    if let Some(ff) = &has_ffmpeg {
        if let Some(dir) = ff.parent() {
            cmd.arg("--ffmpeg-location").arg(dir);
        }
    }
    let limit_bps = DL_LIMIT_BPS.load(Ordering::Relaxed);
    if limit_bps > 0 {
        cmd.arg("-r").arg(format!("{}K", (limit_bps / 1024).max(64)));
    }
    match fmt {
        YtdlpFmt::BestMp4 => {
            if has_ffmpeg.is_some() {
                cmd.args(["-f", "bv*[ext=mp4]+ba[ext=m4a]/b[ext=mp4]/bv*+ba/b", "--merge-output-format", "mp4"]);
            } else {
                cmd.args(["-f", "b[ext=mp4]/b"]);
            }
        }
        YtdlpFmt::Mp4720 => {
            if has_ffmpeg.is_some() {
                cmd.args([
                    "-f",
                    "bv*[height<=720][ext=mp4]+ba[ext=m4a]/b[height<=720][ext=mp4]/bv*[height<=720]+ba/b",
                    "--merge-output-format",
                    "mp4",
                ]);
            } else {
                cmd.args(["-f", "b[height<=720][ext=mp4]/b[height<=720]/b"]);
            }
        }
        YtdlpFmt::Mp4480 => {
            if has_ffmpeg.is_some() {
                cmd.args([
                    "-f",
                    "bv*[height<=480][ext=mp4]+ba[ext=m4a]/b[height<=480][ext=mp4]/bv*[height<=480]+ba/b",
                    "--merge-output-format",
                    "mp4",
                ]);
            } else {
                cmd.args(["-f", "b[height<=480][ext=mp4]/b[height<=480]/b"]);
            }
        }
        YtdlpFmt::AudioMp3 => {
            if has_ffmpeg.is_some() {
                cmd.args(["-x", "--audio-format", "mp3", "--audio-quality", "0"]);
            } else {
                cmd.args(["-f", "ba[ext=m4a]/ba"]);
            }
        }
        YtdlpFmt::AudioM4a => {
            cmd.args(["-f", "ba[ext=m4a]/ba"]);
        }
    }
    if subs && matches!(fmt, YtdlpFmt::BestMp4 | YtdlpFmt::Mp4720 | YtdlpFmt::Mp4480) {
        cmd.args(["--write-subs", "--write-auto-subs", "--sub-langs", "id,en,id-orig,en-orig"]);
        if has_ffmpeg.is_some() {
            cmd.arg("--embed-subs");
        } else {
            cmd.args(["--convert-subs", "srt"]);
        }
    }
    cmd.arg("--").arg(url);
    // CREATE_NO_WINDOW (0x0800_0000): jangan munculkan jendela konsol hitam.
    cmd.creation_flags(0x0800_0000).stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            *lock_or_recover(&s.status) = Status::Error("Gagal menjalankan yt-dlp".into());
            return;
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    {
        let mut slot = lock_or_recover(&s.child);
        *slot = Some(child);
        if s.canceled.load(Ordering::Acquire) {
            if let Some(mut ch) = slot.take() {
                let pid = ch.id();
                let _ = ch.kill();
                drop(slot);
                kill_process_tree(pid);
            }
            *lock_or_recover(&s.status) = Status::Error("Dibatalkan".into());
            return;
        }
    }

    let last_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let s_err = s.clone();
    let err_clone = last_err.clone();
    let out_dir_err = out_dir.to_path_buf();
    let err_thread = stderr.map(|pipe| {
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                handle_ytdlp_line(&s_err, &line, &err_clone, false, &out_dir_err);
            }
        })
    });
    if let Some(pipe) = stdout {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            handle_ytdlp_line(s, &line, &last_err, true, out_dir);
        }
    }
    if let Some(t) = err_thread {
        let _ = t.join();
    }
    let exit_ok = lock_or_recover(&s.child)
        .take()
        .and_then(|mut ch| ch.wait().ok())
        .is_some_and(|st| st.success());

    let mut st = lock_or_recover(&s.status);
    if s.canceled.load(Ordering::Acquire) {
        *st = Status::Error("Dibatalkan".into());
        return;
    }
    if exit_ok {
        let final_p = lock_or_recover(&s.path).clone();
        if let Ok(meta) = std::fs::metadata(&final_p) {
            s.got.store(meta.len(), Ordering::Relaxed);
            s.total.store(meta.len(), Ordering::Relaxed);
        } else {
            let g = s.got.load(Ordering::Relaxed);
            if s.total.load(Ordering::Relaxed) == 0 {
                s.total.store(g, Ordering::Relaxed);
            }
        }
        s.speed_bps.store(0, Ordering::Relaxed);
        lock_or_recover(&s.note).clear();
        *st = Status::Done;
    } else {
        let msg = lock_or_recover(&last_err).clone().unwrap_or_else(|| "Unduhan media gagal".into());
        *st = Status::Error(msg);
    }
}

/// Kelompok subfolder otomatis untuk berkas yang sudah selesai diunduh (tidak pernah menyentuh berkas `.part`).
pub fn sort_category(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "flv" | "wmv" | "m4v" | "3gp" => Some("Video"),
        "mp3" | "m4a" | "flac" | "wav" | "ogg" | "opus" | "aac" | "wma" => Some("Audio"),
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "iso" | "cab" => Some("Arsip"),
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "csv" | "md" | "rtf" | "odt" | "epub" => Some("Dokumen"),
        "exe" | "msi" | "msix" | "appx" | "bat" | "ps1" | "apk" | "crx" => Some("Program"),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" | "psd" | "ai" => Some("Gambar"),
        _ => None,
    }
}

/// Pindahkan berkas selesai dari folder `downloads_root` ke subfolder kategorinya (aman dari tabrakan nama).
pub fn auto_sort_file(path: &Path, downloads_root: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    // Hanya rapikan berkas yang berada langsung di folder Unduhan utama (hindari subfolder berlapis).
    if path.parent() != Some(downloads_root) {
        return None;
    }
    let cat = sort_category(path)?;
    let fname = path.file_name()?.to_str()?;
    let cat_dir = downloads_root.join(cat);
    std::fs::create_dir_all(&cat_dir).ok()?;
    let dest = unique_path(&cat_dir, fname);
    std::fs::rename(path, &dest).ok()?;
    Some(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn urai_header_dan_segmen() {
        assert_eq!(parse_content_range("bytes 0-0/1048576"), Some(1_048_576));
        assert_eq!(parse_content_range("bytes 0-0/*"), None);
        assert_eq!(parse_disposition_filename("attachment; filename=\"video_hd.mp4\""), Some("video_hd.mp4".into()));
        assert_eq!(parse_disposition_filename("attachment; filename*=UTF-8''laporan%202026.pdf"), Some("laporan 2026.pdf".into()));
        assert_eq!(filename_from_url("https://cdn.example.com/dl/setup%20v1.exe?token=1"), "setup v1.exe");
        assert_eq!(sanitize_filename("../evil:file?.exe"), "evilfile.exe");

        let segs = build_segments(1_000_000, 4);
        assert_eq!(segs.len(), 4);
        assert_eq!(segs.iter().map(Seg::len).sum::<u64>(), 1_000_000);
        assert_eq!(segs[0].start, 0);
        assert_eq!(segs[3].end, 999_999);
    }

    #[test]
    fn unduh_multi_segmen_nyata() {
        // Server HTTP Range tiruan di localhost dengan 1.2 MB data deterministik.
        let payload: Arc<Vec<u8>> = Arc::new((0..1_200_000usize).map(|i| ((i * 31 + 17) & 0xff) as u8).collect());
        let srv = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = srv.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let data = payload.clone();
        std::thread::spawn(move || {
            let _ = srv.set_nonblocking(true);
            while !stop2.load(Ordering::Relaxed) {
                match srv.accept() {
                    Ok((mut stream, _)) => {
                        let d = data.clone();
                        std::thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let mut buf = [0u8; 4096];
                            let n = stream.read(&mut buf).unwrap_or(0);
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let range = req.lines().find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("range").then(|| v.trim())
                            });
                            if let Some(r) = range.and_then(|v| v.strip_prefix("bytes=")) {
                                if let Some((a, b)) = r.split_once('-') {
                                    let start: usize = a.parse().unwrap_or(0);
                                    let end: usize = b.parse().unwrap_or(d.len() - 1).min(d.len() - 1);
                                    let slice = &d[start..=end];
                                    let head = format!(
                                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"uji.bin\"\r\nConnection: close\r\n\r\n",
                                        d.len(),
                                        slice.len()
                                    );
                                    let _ = stream.write_all(head.as_bytes());
                                    let _ = stream.write_all(slice);
                                    return;
                                }
                            }
                            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", d.len());
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(&d);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });

        let dir = std::env::temp_dir().join(format!("madify-uji-idm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("http://{addr}/berkas.bin");
        let job = Job::start(url, dir.clone(), 4, String::new(), String::new(), None);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let snap = loop {
            let s = job.snapshot();
            if matches!(s.status, Status::Done | Status::Error(_)) || std::time::Instant::now() > deadline {
                break s;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        stop.store(true, Ordering::Relaxed);
        assert_eq!(snap.status, Status::Done);
        assert_eq!(snap.path.file_name().unwrap(), "uji.bin");
        assert_eq!(snap.got, payload.len() as u64);
        assert!(snap.segments.len() >= 4);
        assert_eq!(std::fs::read(&snap.path).unwrap(), *payload);
        // Pastikan nama file sementara memakai `.part` & `.part.tmp` (diabaikan perapi folder).
        let sample = Path::new("C:\\Downloads\\file.rar");
        assert_eq!(part_path(sample), Path::new("C:\\Downloads\\file.rar.part"));
        assert_eq!(sidecar_path(sample), Path::new("C:\\Downloads\\file.rar.part.tmp"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deteksi_media_langsung() {
        let m = classify_media(
            "https://cdn.example.com/stream/ep01?tok=abc",
            "video/mp4",
            "bytes 0-1048575/125829120",
            "1048576",
        )
        .unwrap();
        assert_eq!(m.kind, "MP4");
        assert_eq!(m.size, 125_829_120);
        assert_eq!(m.label, "ep01.mp4");
        // Audio MP3 dari URL langsung tanpa header (hasil pindai DOM)
        let a = classify_media("https://cdn.example.com/lagu%20santai.mp3", "", "", "").unwrap();
        assert_eq!(a.kind, "MP3");
        assert_eq!(a.label, "lagu santai.mp3");
        // Lewati efek suara UI, potongan kecil, HLS/DASH, blob, dan UMP
        assert!(classify_media("https://www.youtube.com/s/search/audio/open.mp3", "", "", "").is_none());
        assert!(classify_media("https://cdn.example.com/no_input.mp3", "audio/mpeg", "", "0").is_none());
        assert!(classify_media("https://cdn.example.com/click.mp3", "audio/mpeg", "", "8000").is_none());
        assert!(classify_media("https://cdn.example.com/live.m3u8", "application/vnd.apple.mpegurl", "", "0").is_none());
        assert!(classify_media("https://rr1---sn.googlevideo.com/videoplayback?itag=140&ump=1", "application/vnd.yt-ump", "", "5000000").is_none());
        assert!(classify_media("blob:https://example.com/1234", "video/mp4", "", "5000000").is_none());
        // Aliran langsung YouTube non-UMP (audio M4A & video progressive MP4+Audio)
        let yt_a = classify_media(
            "https://rr1---sn.googlevideo.com/videoplayback?itag=140&clen=4821902&mime=audio%2Fmp4&range=0-131071&rn=1",
            "audio/mp4",
            "",
            "131072",
        )
        .unwrap();
        assert_eq!(yt_a.kind, "M4A");
        assert_eq!(yt_a.note, "Audio M4A (128k)");
        assert_eq!(yt_a.size, 4_821_902);
        assert!(!yt_a.url.contains("range="));
        let yt_v = classify_media(
            "https://rr1---sn.googlevideo.com/videoplayback?itag=18&clen=18500000&mime=video%2Fmp4",
            "video/mp4",
            "",
            "18500000",
        )
        .unwrap();
        assert_eq!(yt_v.note, "Video 360p (MP4 + Audio)");
        // Nama file rapi dari judul tab bila nama URL terlalu umum
        let g = classify_media("https://cdn.example.com/video", "video/mp4", "", "5000000").unwrap();
        assert_eq!(media_filename(&g, "Anime Ep 1: Petualangan"), "Anime Ep 1 Petualangan.mp4");
        // Deteksi halaman YouTube & media sosial untuk yt-dlp
        assert_eq!(is_ytdlp_page("https://www.youtube.com/watch?v=e1mOmdykmwI&list=RDPZf11D5pTgU&index=4"), Some("YouTube"));
        assert_eq!(is_ytdlp_page("https://www.youtube.com/shorts/abc123"), Some("YouTube"));
        assert_eq!(is_ytdlp_page("https://youtu.be/e1mOmdykmwI"), Some("YouTube"));
        assert_eq!(is_ytdlp_page("https://www.youtube.com/"), None);
        assert_eq!(is_ytdlp_page("https://www.tiktok.com/@user/video/123456"), Some("TikTok"));
        assert_eq!(is_ytdlp_page("https://www.instagram.com/reel/abc123/"), Some("Instagram"));
        assert_eq!(is_ytdlp_page("https://x.com/user/status/99999"), Some("X"));
        assert_eq!(parse_ytdlp_prog("MADIFY_PROG|524288|1048576|NA|262144.5"), Some((524_288, 1_048_576, 262_144)));
        assert_eq!(parse_ytdlp_prog("MADIFY_PROG|1000|NA|2000|500"), Some((1000, 2000, 500)));
        // Kategori perapi folder otomatis (hanya berkas jadi, bukan .part)
        assert_eq!(sort_category(Path::new("film.mp4")), Some("Video"));
        assert_eq!(sort_category(Path::new("lagu.MP3")), Some("Audio"));
        assert_eq!(sort_category(Path::new("game.rar")), Some("Arsip"));
        assert_eq!(sort_category(Path::new("materi.pdf")), Some("Dokumen"));
        assert_eq!(sort_category(Path::new("installer.exe")), Some("Program"));
        assert_eq!(sort_category(Path::new("foto.png")), Some("Gambar"));
        assert_eq!(sort_category(Path::new("film.mp4.part")), None);
    }

    #[test]
    fn build_headers_strip_crlf_dan_nul() {
        let h = build_headers(Some((0, 10)), "sid=1\r\nX-Evil: 1\0", "https://example.com/\r\nInjected: yes");
        assert!(h.contains("Cookie: sid=1X-Evil: 1\r\n"));
        assert!(h.contains("Referer: https://example.com/Injected: yes\r\n"));
        assert!(!h.contains("\r\nX-Evil:"));
        assert!(!h.contains("\r\nInjected:"));
        assert!(!h.contains('\0'));

        let empty = build_headers(None, "\r\n", "\n\0");
        assert!(!empty.contains("Cookie:"));
        assert!(!empty.contains("Referer:"));
    }

    #[test]
    fn resolve_redirect_tolak_crlf_dan_relatif() {
        let base = parse_url("https://example.com/a/b.bin?x=1").unwrap();
        assert_eq!(resolve_redirect(&base, "/c.bin").unwrap(), "https://example.com/c.bin");
        assert_eq!(resolve_redirect(&base, "next.bin").unwrap(), "https://example.com/a/next.bin");
        assert_eq!(resolve_redirect(&base, "//cdn.example.net/f.bin").unwrap(), "https://cdn.example.net/f.bin");
        assert!(resolve_redirect(&base, "https://evil.com/\r\nX-Test: 1").is_err());
        assert!(resolve_redirect(&base, "").is_err());
    }

    #[test]
    fn madify_file_stderr_dan_luar_outdir_ditolak() {
        let base = std::env::temp_dir().join(format!("madify-yt-sec-{}", std::process::id()));
        let out_dir = base.join("out");
        let outside = base.join("outside");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&out_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let init = out_dir.join("init.mp4");
        let valid_file = out_dir.join("video.mp4");
        let evil_file = outside.join("evil.exe");
        std::fs::write(&valid_file, b"ok").unwrap();
        std::fs::write(&evil_file, b"bad").unwrap();

        let shared = Arc::new(YtShared {
            status: Mutex::new(Status::Running),
            note: Mutex::new(String::new()),
            got: AtomicU64::new(0),
            total: AtomicU64::new(0),
            speed_bps: AtomicU64::new(0),
            path: Mutex::new(init.clone()),
            canceled: AtomicBool::new(false),
            child: Mutex::new(None),
        });
        let last_err = Mutex::new(None);

        // 1. Dari stderr (allow_file = false) harus ditolak meski path valid
        handle_ytdlp_line(&shared, &format!("MADIFY_FILE|{}", valid_file.display()), &last_err, false, &out_dir);
        assert_eq!(*shared.path.lock().unwrap(), init);

        // 2. Dari stdout tapi di luar out_dir harus ditolak
        handle_ytdlp_line(&shared, &format!("MADIFY_FILE|{}", evil_file.display()), &last_err, true, &out_dir);
        assert_eq!(*shared.path.lock().unwrap(), init);

        // 3. Dari stdout dan file valid di dalam out_dir diterima
        handle_ytdlp_line(&shared, &format!("MADIFY_FILE|{}", valid_file.display()), &last_err, true, &out_dir);
        assert_eq!(*shared.path.lock().unwrap(), valid_file);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parse_sha256_ytdlp_sums() {
        let valid = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let sums = format!("{} *yt-dlp.exe\n", valid.to_ascii_uppercase());
        assert_eq!(parse_sha256_for(&sums, "yt-dlp.exe"), Some(valid.to_string()));
        assert_eq!(parse_sha256_for(&sums, "other.exe"), None);
        assert_eq!(parse_sha256_for("bad  yt-dlp.exe\n", "yt-dlp.exe"), None);
    }

    #[test]
    fn sanitize_filename_utf8_dan_reserved_windows() {
        // 40 emoji × 4 byte = 160 byte (> 140 byte, tidak boleh panic pada batas char UTF-8)
        let emoji_title = "🎬".repeat(40);
        let cleaned = sanitize_filename(&emoji_title);
        assert!(cleaned.len() <= 140);
        assert_eq!(cleaned.len() % 4, 0);
        assert!(cleaned.chars().all(|c| c == '🎬'));

        // Reserved Windows device names (case-insensitive, sebelum titik pertama)
        assert_eq!(sanitize_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_filename("nul"), "_nul");
        assert_eq!(sanitize_filename("prn.pdf"), "_prn.pdf");
        assert_eq!(sanitize_filename("AUX"), "_AUX");
        assert_eq!(sanitize_filename("com1.tar.gz"), "_com1.tar.gz");
        assert_eq!(sanitize_filename("LPT9.log"), "_LPT9.log");
        // Nama normal yang hanya diawali prefiks serupa tidak boleh diubah
        assert_eq!(sanitize_filename("console.txt"), "console.txt");
        assert_eq!(sanitize_filename("com10.txt"), "com10.txt");
    }

    #[test]
    fn parse_content_range_start_valid_dan_malformed() {
        // Valid
        assert_eq!(parse_content_range_start("bytes 0-1023/2048"), Some((0, Some(2048))));
        assert_eq!(parse_content_range_start("bytes 100-199/*"), Some((100, None)));
        assert_eq!(parse_content_range_start("BYTES 50-50/100"), Some((50, Some(100))));

        // Mismatch / malformed
        assert_eq!(parse_content_range_start(""), None);
        assert_eq!(parse_content_range_start("bytes */100"), None);
        assert_eq!(parse_content_range_start("items 0-10/100"), None);
        assert_eq!(parse_content_range_start("bytes 0-10"), None);
        assert_eq!(parse_content_range_start("bytes abc-10/100"), None);
        assert_eq!(parse_content_range_start("bytes 10-5/100"), None);
        assert_eq!(parse_content_range_start("bytes 0-10/0"), None);
        assert_eq!(parse_content_range_start("bytes 0-10/xyz"), None);
        assert_eq!(parse_content_range_start("bytes 10-20/15"), None);
    }

    #[test]
    fn resolve_redirect_skema_case_insensitive() {
        let base = parse_url("https://example.com/a/b.bin").unwrap();
        assert_eq!(resolve_redirect(&base, "HTTPS://cdn.example.net/f.bin").unwrap(), "HTTPS://cdn.example.net/f.bin");
        assert_eq!(resolve_redirect(&base, "HTTP://cdn.example.net/f.bin").unwrap(), "HTTP://cdn.example.net/f.bin");
        // Pastikan tidak panic saat panjang string >= 7 byte tetapi ada char UTF-8 multi-byte di batas indeks.
        assert_eq!(resolve_redirect(&base, "éééééé.bin").unwrap(), "https://example.com/a/éééééé.bin");
    }

    #[test]
    fn sidecar_korup_ditolak_dan_fallback() {
        let valid = Sidecar {
            url: "https://example.com/file.bin".into(),
            total: 1000,
            segments: vec![
                Seg { start: 0, end: 499, done: 200, active: false },
                Seg { start: 500, end: 999, done: 500, active: false },
            ],
        };
        assert!(validate_sidecar(&valid, 1000));
        assert!(validate_sidecar(&valid, 0));
        // Total tidak cocok dengan expected_total
        assert!(!validate_sidecar(&valid, 2000));
        // Total nol atau segmen kosong
        assert!(!validate_sidecar(&Sidecar { url: String::new(), total: 0, segments: vec![] }, 0));
        assert!(!validate_sidecar(&Sidecar { url: String::new(), total: 1000, segments: vec![] }, 1000));
        // seg.start > seg.end
        let bad_order = Sidecar {
            url: "https://example.com/file.bin".into(),
            total: 1000,
            segments: vec![Seg { start: 600, end: 500, done: 0, active: false }],
        };
        assert!(!validate_sidecar(&bad_order, 1000));
        // seg.end >= sc.total
        let bad_end = Sidecar {
            url: "https://example.com/file.bin".into(),
            total: 1000,
            segments: vec![Seg { start: 0, end: 1000, done: 0, active: false }],
        };
        assert!(!validate_sidecar(&bad_end, 1000));
        // seg.done > seg.len()
        let bad_done = Sidecar {
            url: "https://example.com/file.bin".into(),
            total: 1000,
            segments: vec![Seg { start: 0, end: 499, done: 501, active: false }],
        };
        assert!(!validate_sidecar(&bad_done, 1000));

        // End-to-end Job::from_saved fallback bersih saat sidecar korup
        let dir = std::env::temp_dir().join(format!("madify-sidecar-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("arsip.bin");
        let sc_bytes = serde_json::to_vec(&bad_done).unwrap();
        std::fs::write(sidecar_path(&target), sc_bytes).unwrap();
        let job = Job::from_saved("https://example.com/arsip.bin".into(), target, 1000, 4);
        let snap = job.snapshot();
        assert_eq!(snap.got, 0);
        assert!(snap.segments.is_empty());
        assert!(!job.shared.range_ok.load(Ordering::Relaxed));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refresh_url_lanjut_dari_progres_tanpa_ulang() {
        use std::io::{Read, Write};
        use std::sync::atomic::AtomicBool;
        // Payload deterministik 64 KB
        let payload: Vec<u8> = (0..65_536usize).map(|i| ((i * 73 + 19) & 0xff) as u8).collect();
        let fresh_saw_zero_range = Arc::new(AtomicBool::new(false));
        let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = srv.local_addr().unwrap();
        let p_srv = payload.clone();
        let saw_zero = fresh_saw_zero_range.clone();
        std::thread::spawn(move || {
            for stream in srv.incoming().flatten() {
                let p = p_srv.clone();
                let sz_flag = saw_zero.clone();
                std::thread::spawn(move || {
                    let mut c = stream;
                    let mut buf = [0u8; 2048];
                    let n = c.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                    let range = req.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("range").then(|| v.trim().to_string())
                    });
                    if path == "/wrongsize" {
                        let body = b"small";
                        let _ = write!(c, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/{}\r\nContent-Length: 1\r\nConnection: close\r\n\r\n", body.len());
                        let _ = c.write_all(&body[..1]);
                        return;
                    }
                    if path == "/fresh" {
                        if let Some(r) = range.as_deref().and_then(|x| x.strip_prefix("bytes=")) {
                            if let Some((a, b)) = r.split_once('-') {
                                let start: usize = a.parse().unwrap_or(0);
                                let end: usize = b.parse().unwrap_or(p.len() - 1).min(p.len() - 1);
                                // Probe selalu 0-0; unduhan segmen lanjut harus mulai di >= 32768!
                                if start == 0 && end > 0 {
                                    sz_flag.store(true, Ordering::Relaxed);
                                }
                                let slice = &p[start..=end];
                                let _ = write!(
                                    c,
                                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    p.len(),
                                    slice.len()
                                );
                                let _ = c.write_all(slice);
                                return;
                            }
                        }
                    }
                    let _ = write!(c, "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                });
            }
        });

        let dir = std::env::temp_dir().join(format!("velora-refresh-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("arsip.bin");
        // Simulasikan 50% pertama (0..32768) sudah selesai terunduh di `.part` + sidecar.
        let mut part_bytes = vec![0u8; payload.len()];
        part_bytes[..32_768].copy_from_slice(&payload[..32_768]);
        std::fs::write(part_path(&target), &part_bytes).unwrap();
        let sc = Sidecar {
            url: format!("http://{addr}/expired"),
            total: payload.len() as u64,
            segments: vec![
                Seg { start: 0, end: 32_767, done: 32_768, active: false },
                Seg { start: 32_768, end: 65_535, done: 0, active: false },
            ],
        };
        std::fs::write(sidecar_path(&target), serde_json::to_vec(&sc).unwrap()).unwrap();

        let job = Job::from_saved(format!("http://{addr}/expired"), target.clone(), payload.len() as u64, 2);
        assert_eq!(job.snapshot().got, 32_768);

        // 1. Tautan baru dengan ukuran berbeda harus ditolak aman tanpa menghapus `.part`!
        job.refresh_url(format!("http://{addr}/wrongsize")).unwrap();
        for _ in 0..80 {
            if matches!(job.snapshot().status, Status::Error(_)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(matches!(job.snapshot().status, Status::Error(_)));
        assert!(part_path(&target).is_file());

        // 2. Tautan baru yang valid melanjutkan tepat dari byte 32768 dan menghasilkan berkas utuh!
        job.refresh_url(format!("http://{addr}/fresh")).unwrap();
        for _ in 0..160 {
            if job.snapshot().status == Status::Done {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(job.snapshot().status, Status::Done);
        assert!(!fresh_saw_zero_range.load(Ordering::Relaxed), "segmen awal tidak boleh diunduh ulang");
        assert_eq!(std::fs::read(&target).unwrap(), payload);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pct_decode_utf8_multibyte_dan_bidi_filename_aman() {
        // Tidak boleh panic ketika '%' diikuti karakter UTF-8 multibyte.
        assert_eq!(pct_decode("100%\u{1F600}.mp4"), "100%\u{1F600}.mp4");
        assert_eq!(pct_decode("%a\u{00E9}%20ok"), "%a\u{00E9} ok");
        // BiDi/RTLO spoofing dibuang dari nama berkas.
        assert_eq!(sanitize_filename("invoice_\u{202E}gpj.exe"), "invoice_gpj.exe");
        // Control chars di tail URL ditolak.
        assert!(parse_url("https://example.com/a\r\nX-Inject: 1").is_err());
    }
}
