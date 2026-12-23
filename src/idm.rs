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
    if auth.is_empty() || auth.contains('@') || auth.bytes().any(|b| b <= 0x20 || b == 0x7f) {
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
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let mut out: String = base
        .chars()
        .filter(|&c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && (c as u32) >= 0x20)
        .collect();
    while out.starts_with('.') {
        out.remove(0);
    }
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    if out.len() > 140 {
        out.truncate(140);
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

fn build_headers(range: Option<(u64, u64)>, cookie: &str, referer: &str) -> String {
    let mut h = String::new();
    if let Some((a, b)) = range {
        h.push_str(&format!("Range: bytes={a}-{b}\r\n"));
    }
    if !cookie.is_empty() {
        h.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if !referer.is_empty() {
        h.push_str(&format!("Referer: {referer}\r\n"));
    }
    h.push_str("Accept-Encoding: identity\r\n");
    h
}

fn open_session(timeout_ms: i32) -> Result<H, String> {
    unsafe {
        let s = H(WinHttpOpen(
            w!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36 Madify/1.5"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if s.0.is_null() {
            return Err("Gagal membuka sesi jaringan".into());
        }
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_ne_bytes();
        let _ = WinHttpSetOption(Some(s.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy));
        let _ = WinHttpSetTimeouts(s.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
        Ok(s)
    }
}

/// Uji apakah server menerima `Range: bytes=0-0` (206 Partial Content) dan ambil ukuran + nama berkas.
pub fn probe_range(url: &str, cookie: &str, referer: &str, timeout_ms: i32) -> Result<ProbeResult, String> {
    let u = parse_url(url)?;
    let s = open_session(timeout_ms)?;
    unsafe {
        let c = H(WinHttpConnect(s.0, &HSTRING::from(&u.host), u.port, 0));
        if c.0.is_null() {
            return Err("Gagal terhubung ke server".into());
        }
        let flags = if u.tls { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let r = H(WinHttpOpenRequest(c.0, w!("GET"), &HSTRING::from(&u.path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
        if r.0.is_null() {
            return Err("Gagal membuat permintaan".into());
        }
        let hdrs: Vec<u16> = build_headers(Some((0, 0)), cookie, referer).encode_utf16().collect();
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
        if code != 206 && code != 200 {
            return Err(format!("Server menolak (HTTP {code})"));
        }
        let final_url = query_final_url(r.0).unwrap_or_else(|| url.to_string());
        let filename = query_header_str(r.0, WINHTTP_QUERY_CONTENT_DISPOSITION).and_then(|d| parse_disposition_filename(&d));
        if code == 206 {
            if let Some(total) = query_header_str(r.0, WINHTTP_QUERY_CONTENT_RANGE).and_then(|cr| parse_content_range(&cr)) {
                return Ok(ProbeResult { final_url, total, range_ok: true, filename });
            }
        }
        let total = query_header_str(r.0, WINHTTP_QUERY_CONTENT_LENGTH).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        Ok(ProbeResult { final_url, total, range_ok: false, filename })
    }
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
    paused: AtomicBool,
    canceled: AtomicBool,
    running_loop: AtomicBool,
    segs: Mutex<Vec<Seg>>,
    status: Mutex<Status>,
}

pub struct Job {
    shared: Arc<Shared>,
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
                let g: u64 = sc.segments.iter().map(|s| s.done).sum();
                (sc.segments, g, sc.total > 0)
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
            paused: AtomicBool::new(true),
            canceled: AtomicBool::new(false),
            running_loop: AtomicBool::new(false),
            segs: Mutex::new(segs),
            status: Mutex::new(Status::Paused),
        });
        Self { shared }
    }

    pub fn pause(&self) {
        self.shared.paused.store(true, Ordering::Relaxed);
    }

    pub fn resume(&self) {
        if self.shared.canceled.load(Ordering::Relaxed) {
            return;
        }
        self.shared.paused.store(false, Ordering::Relaxed);
        *self.shared.status.lock().unwrap() = Status::Running;
        self.spawn_runner();
    }

    pub fn cancel(&self) {
        self.shared.canceled.store(true, Ordering::Relaxed);
        self.shared.paused.store(false, Ordering::Relaxed);
        if !self.shared.running_loop.load(Ordering::Acquire) {
            let target = self.shared.path.lock().unwrap().clone();
            let _ = std::fs::remove_file(part_path(&target));
            let _ = std::fs::remove_file(sidecar_path(&target));
            *self.shared.status.lock().unwrap() = Status::Error("Dibatalkan".into());
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let status = self.shared.status.lock().unwrap().clone();
        let segs = self.shared.segs.lock().unwrap();
        let segments: Vec<(u64, u64)> = segs.iter().map(|s| (s.done, s.len())).collect();
        let path = self.shared.path.lock().unwrap().clone();
        let total = self.shared.total.load(Ordering::Relaxed);
        let got = self.shared.got.load(Ordering::Relaxed);
        let can_resume = matches!(status, Status::Paused | Status::Error(_))
            && !self.shared.canceled.load(Ordering::Relaxed)
            && !self.shared.url.lock().unwrap().is_empty();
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
            run_job(&s);
            s.running_loop.store(false, Ordering::Release);
        });
    }
}

fn save_sidecar(s: &Shared, target: &Path) {
    let segs = s.segs.lock().unwrap().clone();
    if segs.is_empty() {
        return;
    }
    let sc = Sidecar {
        url: s.url.lock().unwrap().clone(),
        total: s.total.load(Ordering::Relaxed),
        segments: segs,
    };
    if let Ok(raw) = serde_json::to_vec(&sc) {
        let _ = std::fs::write(sidecar_path(target), raw);
    }
}

fn run_job(s: &Arc<Shared>) {
    // 1. Probe jika ukuran/Range belum diketahui.
    if s.total.load(Ordering::Relaxed) == 0 || s.segs.lock().unwrap().is_empty() {
        let cur_url = s.url.lock().unwrap().clone();
        if s.total.load(Ordering::Relaxed) == 0 {
            *s.status.lock().unwrap() = Status::Probing;
            match probe_range(&cur_url, &s.cookie, &s.referer, 12_000) {
                Ok(pr) => {
                    *s.url.lock().unwrap() = pr.final_url.clone();
                    s.total.store(pr.total, Ordering::Relaxed);
                    s.range_ok.store(pr.range_ok, Ordering::Relaxed);
                    let mut p = s.path.lock().unwrap();
                    if p.is_dir() {
                        let fname = pr.filename.unwrap_or_else(|| filename_from_url(&pr.final_url));
                        *p = unique_path(&p, &fname);
                    }
                }
                Err(e) => {
                    *s.status.lock().unwrap() = Status::Error(e);
                    return;
                }
            }
        } else {
            let mut p = s.path.lock().unwrap();
            if p.is_dir() {
                let fname = filename_from_url(&cur_url);
                *p = unique_path(&p, &fname);
            }
        }
        if s.canceled.load(Ordering::Relaxed) {
            *s.status.lock().unwrap() = Status::Error("Dibatalkan".into());
            return;
        }
        if s.paused.load(Ordering::Relaxed) {
            *s.status.lock().unwrap() = Status::Paused;
            return;
        }
        let total = s.total.load(Ordering::Relaxed);
        let range_ok = s.range_ok.load(Ordering::Relaxed);
        let mut segs = s.segs.lock().unwrap();
        if segs.is_empty() {
            if range_ok && total >= MIN_MULTI_BYTES && s.conns > 1 {
                *segs = build_segments(total, s.conns);
            } else if total > 0 {
                segs.push(Seg { start: 0, end: total - 1, done: 0, active: false });
            }
        }
    }

    let target = s.path.lock().unwrap().clone();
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
        let mut segs = s.segs.lock().unwrap();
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
            *s.status.lock().unwrap() = Status::Error("Berkas gagal ditulis".into());
            return;
        }
    };
    if total > 0 && file.metadata().map(|m| m.len()).unwrap_or(0) < total && file.set_len(total).is_err() {
        *s.status.lock().unwrap() = Status::Error("Ruang disk tidak cukup".into());
        return;
    }
    let file = Arc::new(file);
    *s.status.lock().unwrap() = Status::Running;

    // 2. Jalankan unduhan: multi-koneksi (Range) atau satu aliran (non-Range).
    let err_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    if range_ok && total > 0 {
        {
            let mut segs = s.segs.lock().unwrap();
            for seg in segs.iter_mut() {
                seg.active = false;
            }
            s.got.store(segs.iter().map(|x| x.done).sum(), Ordering::Relaxed);
        }
        let n_workers = (s.conns.clamp(1, 16) as usize).min(s.segs.lock().unwrap().len().max(1));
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
            *err_slot.lock().unwrap() = Some(e);
        }
        s.active.store(0, Ordering::Relaxed);
    }

    drop(file);

    // 3. Finalisasi sesuai status akhir.
    if s.canceled.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(sidecar_path(&target));
        *s.status.lock().unwrap() = Status::Error("Dibatalkan".into());
        return;
    }
    if s.paused.load(Ordering::Relaxed) {
        save_sidecar(s, &target);
        *s.status.lock().unwrap() = Status::Paused;
        return;
    }
    let all_done = if range_ok && total > 0 {
        let segs_ok = {
            let segs = s.segs.lock().unwrap();
            !segs.is_empty() && segs.iter().all(Seg::finished)
        };
        let disk_ok = std::fs::metadata(&part).map(|m| m.len() >= total).unwrap_or(false);
        segs_ok && disk_ok && s.got.load(Ordering::Relaxed) >= total
    } else {
        err_slot.lock().unwrap().is_none() && part.is_file()
    };
    if all_done {
        let final_target = if target.exists() {
            unique_path(target.parent().unwrap_or(Path::new(".")), &target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download.bin".into()))
        } else {
            target.clone()
        };
        if std::fs::rename(&part, &final_target).is_ok() {
            let _ = std::fs::remove_file(sidecar_path(&target));
            *s.path.lock().unwrap() = final_target;
            let got = s.got.load(Ordering::Relaxed);
            if s.total.load(Ordering::Relaxed) == 0 {
                s.total.store(got, Ordering::Relaxed);
            }
            *s.status.lock().unwrap() = Status::Done;
        } else {
            *s.status.lock().unwrap() = Status::Error("Berkas gagal ditulis".into());
        }
    } else {
        save_sidecar(s, &target);
        let msg = err_slot.lock().unwrap().clone().unwrap_or_else(|| "Koneksi terputus".into());
        *s.status.lock().unwrap() = Status::Error(msg);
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
    let url = s.url.lock().unwrap().clone();
    loop {
        if s.paused.load(Ordering::Relaxed) || s.canceled.load(Ordering::Relaxed) {
            return;
        }
        let idx = {
            let mut segs = s.segs.lock().unwrap();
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
                let segs = s.segs.lock().unwrap();
                let seg = &segs[idx];
                if seg.finished() {
                    break;
                }
                (seg.start + seg.done, seg.end)
            };
            match stream_range(s, file, &url, idx, cur, end) {
                Ok(()) => break,
                Err(e) => {
                    attempt += 1;
                    if attempt >= 3 || s.paused.load(Ordering::Relaxed) || s.canceled.load(Ordering::Relaxed) {
                        let mut slot = err_slot.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(e);
                        }
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(400 * attempt as u64));
                }
            }
        }
        s.segs.lock().unwrap()[idx].active = false;
        s.active.fetch_sub(1, Ordering::Relaxed);
    }
}

fn stream_range(s: &Shared, file: &File, url: &str, idx: usize, from: u64, to: u64) -> Result<(), String> {
    let u = parse_url(url)?;
    let sess = open_session(20_000)?;
    unsafe {
        let c = H(WinHttpConnect(sess.0, &HSTRING::from(&u.host), u.port, 0));
        if c.0.is_null() {
            return Err("Gagal terhubung ke server".into());
        }
        let flags = if u.tls { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let r = H(WinHttpOpenRequest(c.0, w!("GET"), &HSTRING::from(&u.path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
        if r.0.is_null() {
            return Err("Gagal membuka aliran".into());
        }
        let hdrs: Vec<u16> = build_headers(Some((from, to)), &s.cookie, &s.referer).encode_utf16().collect();
        WinHttpSendRequest(r.0, Some(&hdrs), None, 0, 0, 0).map_err(|_| "Koneksi terputus".to_string())?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| "Koneksi terputus".to_string())?;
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
        if code != 206 && !(code == 200 && from == 0) {
            return Err(format!("Server menolak rentang (HTTP {code})"));
        }
        let mut buf = vec![0u8; 65_536];
        let mut offset = from;
        let (mut win_start, mut win_bytes) = (Instant::now(), 0u64);
        loop {
            if s.paused.load(Ordering::Relaxed) || s.canceled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let cur_end = s.segs.lock().unwrap()[idx].end;
            if offset > cur_end {
                return Ok(());
            }
            let mut got = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got).map_err(|_| "Koneksi terputus".to_string())?;
            if got == 0 {
                break;
            }
            let cur_end = s.segs.lock().unwrap()[idx].end;
            let allowed = (cur_end.saturating_sub(offset) + 1).min(got as u64) as usize;
            if allowed == 0 {
                return Ok(());
            }
            write_all_at(file, &buf[..allowed], offset)?;
            offset += allowed as u64;
            {
                let mut segs = s.segs.lock().unwrap();
                segs[idx].done += allowed as u64;
            }
            s.got.fetch_add(allowed as u64, Ordering::Relaxed);
            pace_download(s, &mut win_start, &mut win_bytes, allowed as u64);
            if offset > cur_end {
                return Ok(());
            }
        }
        let finished = s.segs.lock().unwrap()[idx].finished();
        if finished { Ok(()) } else { Err("Koneksi terputus".into()) }
    }
}

fn download_single(s: &Shared, file: &File) -> Result<(), String> {
    let url = s.url.lock().unwrap().clone();
    let u = parse_url(&url)?;
    let sess = open_session(30_000)?;
    unsafe {
        let c = H(WinHttpConnect(sess.0, &HSTRING::from(&u.host), u.port, 0));
        if c.0.is_null() {
            return Err("Gagal terhubung ke server".into());
        }
        let flags = if u.tls { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let r = H(WinHttpOpenRequest(c.0, w!("GET"), &HSTRING::from(&u.path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
        if r.0.is_null() {
            return Err("Gagal membuka aliran".into());
        }
        let hdrs: Vec<u16> = build_headers(None, &s.cookie, &s.referer).encode_utf16().collect();
        WinHttpSendRequest(r.0, Some(&hdrs), None, 0, 0, 0).map_err(|_| "Koneksi terputus".to_string())?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| "Koneksi terputus".to_string())?;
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
        if code != 200 {
            return Err(format!("Server menolak (HTTP {code})"));
        }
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
            let mut segs = s.segs.lock().unwrap();
            if let Some(first) = segs.first_mut() {
                first.done = offset.min(first.len());
            }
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

/// Unduh `yt-dlp.exe` resmi terbaru dari GitHub ke `<data_dir>\tools\yt-dlp.exe` bila belum terpasang.
fn ensure_ytdlp(data_dir: &Path, canceled: &AtomicBool) -> Result<PathBuf, String> {
    if let Some(p) = find_tool(data_dir, "yt-dlp.exe") {
        return Ok(p);
    }
    let dir = data_dir.join("tools");
    std::fs::create_dir_all(&dir).map_err(|_| "Folder tools gagal dibuat".to_string())?;
    let target = dir.join("yt-dlp.exe");
    let tmp = dir.join("yt-dlp.exe.tmp");
    let url = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
    let u = parse_url(url)?;
    let sess = open_session(30_000)?;
    unsafe {
        let c = H(WinHttpConnect(sess.0, &HSTRING::from(&u.host), u.port, 0));
        if c.0.is_null() {
            return Err("Gagal mengunduh yt-dlp".into());
        }
        let r = H(WinHttpOpenRequest(c.0, w!("GET"), &HSTRING::from(&u.path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        if r.0.is_null() {
            return Err("Gagal mengunduh yt-dlp".into());
        }
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).map_err(|_| "Gagal mengunduh yt-dlp".to_string())?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| "Gagal mengunduh yt-dlp".to_string())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(
            r.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut code as *mut _ as *mut _),
            &mut n,
            std::ptr::null_mut(),
        )
        .map_err(|_| "Gagal mengunduh yt-dlp".to_string())?;
        if code != 200 {
            return Err(format!("Gagal mengunduh yt-dlp (HTTP {code})"));
        }
        let mut f = File::create(&tmp).map_err(|_| "Gagal menulis yt-dlp.exe".to_string())?;
        let mut buf = vec![0u8; 65_536];
        loop {
            if canceled.load(Ordering::Relaxed) {
                drop(f);
                let _ = std::fs::remove_file(&tmp);
                return Err("Dibatalkan".into());
            }
            let mut got = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got).map_err(|_| "Koneksi terputus".to_string())?;
            if got == 0 {
                break;
            }
            std::io::Write::write_all(&mut f, &buf[..got as usize]).map_err(|_| "Gagal menulis yt-dlp.exe".to_string())?;
        }
    }
    std::fs::rename(&tmp, &target).map_err(|_| "Gagal memasang yt-dlp.exe".to_string())?;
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

pub(crate) fn parse_ytdlp_prog(line: &str) -> Option<(u64, u64, u64)> {
    let rest = line.trim().strip_prefix("MADIFY_PROG|")?;
    let mut parts = rest.split('|');
    let got = parts.next()?.trim().parse::<f64>().ok().map(|v| v.max(0.0) as u64).unwrap_or(0);
    let tot_a = parts.next()?.trim().parse::<f64>().ok().map(|v| v.max(0.0) as u64).unwrap_or(0);
    let tot_b = parts.next()?.trim().parse::<f64>().ok().map(|v| v.max(0.0) as u64).unwrap_or(0);
    let spd = parts.next().and_then(|s| s.trim().parse::<f64>().ok()).map(|v| v.max(0.0) as u64).unwrap_or(0);
    Some((got, if tot_a > 0 { tot_a } else { tot_b }, spd))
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
        self.shared.canceled.store(true, Ordering::Relaxed);
        if let Some(mut ch) = self.shared.child.lock().unwrap().take() {
            let _ = ch.kill();
        }
        *self.shared.status.lock().unwrap() = Status::Error("Dibatalkan".into());
    }

    pub fn snapshot(&self) -> YtdlpSnap {
        YtdlpSnap {
            status: self.shared.status.lock().unwrap().clone(),
            note: self.shared.note.lock().unwrap().clone(),
            got: self.shared.got.load(Ordering::Relaxed),
            total: self.shared.total.load(Ordering::Relaxed),
            speed: self.shared.speed_bps.load(Ordering::Relaxed) as f64,
            path: self.shared.path.lock().unwrap().clone(),
        }
    }
}

fn handle_ytdlp_line(s: &Arc<YtShared>, line: &str, last_err: &Mutex<Option<String>>) {
    let trimmed = line.trim();
    if let Some((got, total, spd)) = parse_ytdlp_prog(trimmed) {
        s.got.store(got, Ordering::Relaxed);
        if total > 0 {
            s.total.store(total, Ordering::Relaxed);
        }
        s.speed_bps.store(spd, Ordering::Relaxed);
        *s.status.lock().unwrap() = Status::Running;
        s.note.lock().unwrap().clear();
    } else if let Some(fp) = trimmed.strip_prefix("MADIFY_FILE|") {
        let fp = fp.trim();
        if !fp.is_empty() {
            *s.path.lock().unwrap() = PathBuf::from(fp);
        }
    } else if trimmed.starts_with("[Merger]") || trimmed.starts_with("[ExtractAudio]") {
        *s.note.lock().unwrap() = "Menggabungkan audio & video…".into();
        s.speed_bps.store(0, Ordering::Relaxed);
    } else if let Some(err) = trimmed.strip_prefix("ERROR:") {
        let msg = err.trim();
        if !msg.is_empty() {
            let short: String = msg.chars().take(120).collect();
            *last_err.lock().unwrap() = Some(short);
        }
    }
}

fn run_ytdlp(s: &Arc<YtShared>, url: &str, fmt: YtdlpFmt, subs: bool, data_dir: &Path, out_dir: &Path) {
    let yt_exe = match ensure_ytdlp(data_dir, &s.canceled) {
        Ok(p) => p,
        Err(e) => {
            *s.status.lock().unwrap() = Status::Error(e);
            return;
        }
    };
    if s.canceled.load(Ordering::Relaxed) {
        *s.status.lock().unwrap() = Status::Error("Dibatalkan".into());
        return;
    }
    let has_ffmpeg = find_tool(data_dir, "ffmpeg.exe");
    let tmp_dir = data_dir.join("dl_tmp");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let _ = std::fs::create_dir_all(out_dir);

    *s.note.lock().unwrap() = "Mengambil info video…".into();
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
    cmd.arg(url);
    // CREATE_NO_WINDOW (0x0800_0000): jangan munculkan jendela konsol hitam.
    cmd.creation_flags(0x0800_0000).stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            *s.status.lock().unwrap() = Status::Error("Gagal menjalankan yt-dlp".into());
            return;
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    *s.child.lock().unwrap() = Some(child);

    let last_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let s_err = s.clone();
    let err_clone = last_err.clone();
    let err_thread = stderr.map(|pipe| {
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                handle_ytdlp_line(&s_err, &line, &err_clone);
            }
        })
    });
    if let Some(pipe) = stdout {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            handle_ytdlp_line(s, &line, &last_err);
        }
    }
    if let Some(t) = err_thread {
        let _ = t.join();
    }
    let exit_ok = s
        .child
        .lock()
        .unwrap()
        .take()
        .and_then(|mut ch| ch.wait().ok())
        .is_some_and(|st| st.success());

    if s.canceled.load(Ordering::Relaxed) {
        *s.status.lock().unwrap() = Status::Error("Dibatalkan".into());
        return;
    }
    if exit_ok {
        let final_p = s.path.lock().unwrap().clone();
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
        s.note.lock().unwrap().clear();
        *s.status.lock().unwrap() = Status::Done;
    } else {
        let msg = last_err.lock().unwrap().clone().unwrap_or_else(|| "Unduhan media gagal".into());
        *s.status.lock().unwrap() = Status::Error(msg);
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
}
