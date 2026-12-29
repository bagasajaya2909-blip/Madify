//! Mesin web: WebView2 bawaan Windows, dikendalikan lewat COM.
//! Callback di sini tidak pernah menyentuh state aplikasi langsung; semuanya lewat `post`.
use crate::app::{key_to_cmd, post, Ev, ExtEv};
use crate::gfx::Image;
use crate::lang::tr;
use crate::store::{host_of, is_allowed, is_blocked, BLOCKED};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{Interface, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, E_POINTER, HWND, RECT};
use windows::Win32::System::Com::{IStream, STGC_DEFAULT, STREAM_SEEK_SET};
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{SHCreateMemStream, SHCreateStreamOnFileEx};

thread_local! {
    pub static ADBLOCK: Cell<bool> = const { Cell::new(true) };
    /// Daftar domain yang dikecualikan dari pemblokir iklan (per situs).
    static ALLOWLIST: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Tema gelap, dan warna latar sebelum halaman pertama tampil.
    pub static LOOK: Cell<(bool, u32)> = const { Cell::new((true, 0)) };
    static DNS_ON: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    pub static BLOCK_COUNT: Cell<u64> = const { Cell::new(0) };
    /// Jumlah koneksi paralel untuk Unduhan Turbo (0 = mati / pakai unduhan bawaan WebView2).
    pub static DL_CONNS: Cell<u8> = const { Cell::new(8) };
    /// Peta PID proses renderer -> daftar host yang terbuka di proses tersebut (untuk rincian RAM per situs).
    static PROC_HOSTS: RefCell<HashMap<u32, Vec<String>>> = RefCell::new(HashMap::new());
    /// Daftar PID proses renderer yang sedang dipasang Windows Efficiency Mode (EcoQoS).
    static ECO_PIDS: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
    /// Keputusan izin situs tersimpan: (host, jenis) -> izinkan.
    static SITE_PERMS: RefCell<HashMap<(String, String), bool>> = RefCell::new(HashMap::new());
    /// Domain blokir iklan kustom buatan pengguna.
    static CUSTOM_BLOCK: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Daftar domain filter komunitas ringan (Velora Shield, O(1) lookup dengan Box<str> hemat RAM).
    static COMMUNITY_BLOCK: RefCell<HashSet<Box<str>>> = RefCell::new(HashSet::new());
    /// Pengaturan privasi mesin: (tracking_level 0..=3, autofill, save_pass, status_bar).
    pub static PRIVACY: Cell<(u8, bool, bool, bool)> = const { Cell::new((2, true, true, true)) };
}

pub fn set_custom_block(hosts: &[String]) {
    CUSTOM_BLOCK.with(|c| *c.borrow_mut() = hosts.to_vec());
}

pub fn set_community_block(hosts: HashSet<Box<str>>) {
    COMMUNITY_BLOCK.with(|c| *c.borrow_mut() = hosts);
}

pub fn community_block_len() -> usize {
    COMMUNITY_BLOCK.with(|c| c.borrow().len())
}

fn is_custom_blocked(url: &str) -> bool {
    let h = host_of(url);
    CUSTOM_BLOCK.with(|c| is_allowed(h, &c.borrow()))
}

fn is_community_blocked(url: &str) -> bool {
    let raw = host_of(url);
    if raw.is_empty() || raw.len() > 255 {
        return false;
    }
    // Zero-allocation ASCII lowercase di stack buffer (menghindari ribuan alokasi String/menit di XHR/script).
    let mut buf = [0u8; 256];
    let len = raw.len();
    for (dst, &b) in buf[..len].iter_mut().zip(raw.as_bytes()) {
        *dst = b.to_ascii_lowercase();
    }
    let Ok(host) = std::str::from_utf8(&buf[..len]) else {
        return false;
    };
    COMMUNITY_BLOCK.with(|set| {
        let s = set.borrow();
        if s.is_empty() {
            return false;
        }
        let mut tail = host;
        loop {
            if s.contains(tail) {
                return true;
            }
            match tail.split_once('.') {
                Some((_, next)) => tail = next,
                None => return false,
            }
        }
    })
}

fn is_ad_target(url: &str) -> bool {
    is_blocked(url) || is_custom_blocked(url) || is_community_blocked(url)
}

/// Permintaan izin situs WebView2 yang sedang menunggu keputusan pengguna di dialog Madify.
/// Menjamin `deferral.Complete()` selalu dipanggil (termasuk saat di-drop) agar WebView2 tidak menggantung.
pub struct PendingPerm {
    pub host: String,
    pub kind: String,
    args: Option<ICoreWebView2PermissionRequestedEventArgs>,
    deferral: Option<ICoreWebView2Deferral>,
}

impl PendingPerm {
    pub fn new(
        host: String,
        kind: String,
        args: ICoreWebView2PermissionRequestedEventArgs,
        deferral: ICoreWebView2Deferral,
    ) -> Self {
        Self { host, kind, args: Some(args), deferral: Some(deferral) }
    }

    pub fn complete(&mut self, allow: Option<bool>) {
        if let Some(args) = self.args.take() {
            let state = match allow {
                Some(true) => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                _ => COREWEBVIEW2_PERMISSION_STATE_DENY,
            };
            let _ = unsafe { args.SetState(state) };
        }
        if let Some(d) = self.deferral.take() {
            let _ = unsafe { d.Complete() };
        }
    }
}

impl Drop for PendingPerm {
    fn drop(&mut self) {
        self.complete(None);
    }
}

pub fn set_site_perms(list: &[crate::store::SitePerm]) {
    SITE_PERMS.with(|p| {
        let mut m = p.borrow_mut();
        m.clear();
        for item in list {
            m.insert((item.host.to_ascii_lowercase(), item.kind.clone()), item.allow);
        }
    });
}

pub fn perm_label(kind: &str) -> &'static str {
    match kind {
        "camera" => "kamera",
        "microphone" => "mikrofon",
        "geolocation" => "lokasi",
        "notifications" => "notifikasi",
        "clipboard" => "papan klip",
        "sensors" => "sensor perangkat",
        "fonts" => "font lokal",
        _ => "perangkat",
    }
}

/// Satu baris laporan memori: label tampil, ukuran memori privat (byte), dan host terkait (bila renderer).
#[derive(Clone)]
pub struct MemRow {
    pub name: String,
    pub bytes: u64,
    pub hosts: Vec<String>,
}

pub fn set_allowlist(hosts: &[String]) {
    ALLOWLIST.with(|a| *a.borrow_mut() = hosts.to_vec());
}

pub fn is_host_allowed(host: &str) -> bool {
    ALLOWLIST.with(|a| is_allowed(host, &a.borrow()))
}

/// Lepas working set proses Madify (Rust) saat jendela diminimize agar pemakaian RAM minimal.
pub fn trim_process() {
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

pub fn trim_pid(pid: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let _ = EmptyWorkingSet(h);
            let _ = CloseHandle(h);
        }
    }
}

/// Pasang atau lepas Windows Efficiency Mode (EcoQoS) + prioritas rendah pada proses renderer WebView2.
fn set_pid_eco(pid: u32, eco: bool) {
    unsafe {
        let access = PROCESS_SET_INFORMATION | PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION;
        let Ok(h) = OpenProcess(access, false, pid) else { return };
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if eco { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
        };
        let _ = SetProcessInformation(
            h,
            ProcessPowerThrottling,
            &state as *const _ as *const _,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
        let _ = SetPriorityClass(h, if eco { BELOW_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS });
        if eco {
            let _ = EmptyWorkingSet(h);
        }
        let _ = CloseHandle(h);
    }
    ECO_PIDS.with(|s| {
        let mut set = s.borrow_mut();
        if eco {
            set.insert(pid);
        } else {
            set.remove(&pid);
        }
    });
}

/// Kembalikan prioritas penuh pada proses renderer milik tab aktif/terlihat yang sebelumnya masuk EcoQoS.
pub fn wake_active_renderers(env: &Env, active_hosts: Vec<String>) {
    if active_hosts.is_empty() || ECO_PIDS.with(|s| s.borrow().is_empty()) {
        return;
    }
    let Ok(env13) = env.cast::<ICoreWebView2Environment13>() else {
        return;
    };
    let handler = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |hr, list| {
        if hr.is_err() {
            return Ok(());
        }
        let Some(list) = list else {
            return Ok(());
        };
        unsafe {
            let mut n = 0u32;
            if list.Count(&mut n).is_err() {
                return Ok(());
            }
            for i in 0..n {
                let Ok(ext) = list.GetValueAtIndex(i) else { continue };
                let Ok(info) = ext.ProcessInfo() else { continue };
                let (mut pid, mut kind) = (0i32, COREWEBVIEW2_PROCESS_KIND::default());
                if info.ProcessId(&mut pid).is_err() || info.Kind(&mut kind).is_err() {
                    continue;
                }
                if kind != COREWEBVIEW2_PROCESS_KIND_RENDERER || pid <= 0 {
                    continue;
                }
                let pid_u = pid as u32;
                if !ECO_PIDS.with(|s| s.borrow().contains(&pid_u)) {
                    continue;
                }
                let mut matches_active = false;
                if let Ok(frames) = ext.AssociatedFrameInfos() {
                    if let Ok(iter) = frames.GetIterator() {
                        let mut has = BOOL(0);
                        while iter.HasCurrent(&mut has).is_ok() && has.as_bool() {
                            if let Ok(frame) = iter.GetCurrent() {
                                let h = host_of(&read(|p| frame.Source(p))).to_ascii_lowercase();
                                if active_hosts.iter().any(|ah| ah == &h) {
                                    matches_active = true;
                                    break;
                                }
                            }
                            let mut moved = BOOL(0);
                            if iter.MoveNext(&mut moved).is_err() || !moved.as_bool() {
                                break;
                            }
                        }
                    }
                }
                if matches_active {
                    set_pid_eco(pid_u, false);
                }
            }
        }
        Ok(())
    }));
    let _ = unsafe { env13.GetProcessExtendedInfos(&handler) };
}

/// Tentukan apakah proses renderer dengan daftar host frame ini aman dipangkas working set-nya.
/// Proses yang memuat frame pada host terlindungi (tab aktif, Split View, audio, PiP, baru dipakai) dilewati.
pub(crate) fn should_trim_renderer(frame_hosts: &[String], protected_hosts: &[String]) -> bool {
    !frame_hosts.iter().any(|h| protected_hosts.iter().any(|p| p == h))
}

/// Perbarui peta PID -> host renderer secara asinkron untuk halaman `madify://memory`.
pub fn refresh_process_hosts(env: &Env) {
    let Ok(env13) = env.cast::<ICoreWebView2Environment13>() else {
        return;
    };
    let handler = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |hr, list| {
        if hr.is_err() {
            return Ok(());
        }
        let Some(list) = list else {
            return Ok(());
        };
        let mut map = HashMap::new();
        unsafe {
            let mut n = 0u32;
            if list.Count(&mut n).is_err() {
                return Ok(());
            }
            for i in 0..n {
                let Ok(ext) = list.GetValueAtIndex(i) else { continue };
                let Ok(info) = ext.ProcessInfo() else { continue };
                let (mut pid, mut kind) = (0i32, COREWEBVIEW2_PROCESS_KIND::default());
                if info.ProcessId(&mut pid).is_err() || info.Kind(&mut kind).is_err() {
                    continue;
                }
                if kind != COREWEBVIEW2_PROCESS_KIND_RENDERER || pid <= 0 {
                    continue;
                }
                let mut hosts = Vec::new();
                if let Ok(frames) = ext.AssociatedFrameInfos() {
                    if let Ok(iter) = frames.GetIterator() {
                        let mut has = BOOL(0);
                        while iter.HasCurrent(&mut has).is_ok() && has.as_bool() {
                            if let Ok(frame) = iter.GetCurrent() {
                                let src = read(|p| frame.Source(p));
                                let h = host_of(&src).to_ascii_lowercase();
                                if !h.is_empty() && !src.starts_with("chrome-extension://") && !hosts.contains(&h) {
                                    hosts.push(h);
                                }
                            }
                            let mut moved = BOOL(0);
                            if iter.MoveNext(&mut moved).is_err() || !moved.as_bool() {
                                break;
                            }
                        }
                    }
                }
                if !hosts.is_empty() {
                    map.insert(pid as u32, hosts);
                }
            }
        }
        PROC_HOSTS.with(|p| *p.borrow_mut() = map);
        Ok(())
    }));
    let _ = unsafe { env13.GetProcessExtendedInfos(&handler) };
}

/// Benar bila situs ini umumnya memakai akselerasi GPU intensif (video HD, editor kanvas, peta/3D WebGL).
pub fn is_gpu_heavy_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    const HEAVY: &[&str] = &[
        "youtube.com",
        "youtu.be",
        "twitch.tv",
        "netflix.com",
        "canva.com",
        "figma.com",
        "photopea.com",
        "sketchfab.com",
        "spline.design",
        "maps.google.com",
        "earth.google.com",
        "shadertoy.com",
        "bilibili.com",
        "vimeo.com",
        "tiktok.com",
    ];
    HEAVY.iter().any(|d| h == *d || h.strip_suffix(d).is_some_and(|p| p.ends_with('.')))
}

/// Pangkas working set & pasang EcoQoS pada proses renderer WebView2 yang sedang menganggur
/// tanpa melepas/memuat ulang tab. Bila `trim_aux` benar, proses Utility & Browser ikut dipangkas;
/// bila `trim_gpu` benar (mode GPU Otomatis saat tidak ada video/3D aktif), proses GPU juga dipangkas.
pub fn trim_idle_renderers(env: &Env, protected_hosts: Vec<String>, trim_aux: bool, trim_gpu: bool) {
    let Ok(env13) = env.cast::<ICoreWebView2Environment13>() else {
        return;
    };
    let handler = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |hr, list| {
        if hr.is_err() {
            return Ok(());
        }
        let Some(list) = list else {
            return Ok(());
        };
        let mut map = HashMap::new();
        let mut alive = HashSet::new();
        unsafe {
            let mut n = 0u32;
            if list.Count(&mut n).is_err() {
                return Ok(());
            }
            for i in 0..n {
                let Ok(ext) = list.GetValueAtIndex(i) else { continue };
                let Ok(info) = ext.ProcessInfo() else { continue };
                let (mut pid, mut kind) = (0i32, COREWEBVIEW2_PROCESS_KIND::default());
                if info.ProcessId(&mut pid).is_err() || info.Kind(&mut kind).is_err() {
                    continue;
                }
                if pid <= 0 {
                    continue;
                }
                let pid_u = pid as u32;
                if kind != COREWEBVIEW2_PROCESS_KIND_RENDERER {
                    let should_trim = (kind == COREWEBVIEW2_PROCESS_KIND_GPU && (trim_aux || trim_gpu))
                        || (trim_aux
                            && matches!(
                                kind,
                                COREWEBVIEW2_PROCESS_KIND_UTILITY | COREWEBVIEW2_PROCESS_KIND_BROWSER
                            ));
                    if should_trim {
                        trim_pid(pid_u);
                    }
                    continue;
                }
                alive.insert(pid_u);
                let mut hosts = Vec::new();
                let mut has_ext = false;
                if let Ok(frames) = ext.AssociatedFrameInfos() {
                    if let Ok(iter) = frames.GetIterator() {
                        let mut has = BOOL(0);
                        while iter.HasCurrent(&mut has).is_ok() && has.as_bool() {
                            if let Ok(frame) = iter.GetCurrent() {
                                let src = read(|p| frame.Source(p));
                                if src.starts_with("chrome-extension://") || src.starts_with("extension://") {
                                    has_ext = true;
                                    break;
                                }
                                let h = host_of(&src).to_ascii_lowercase();
                                if !h.is_empty() && !hosts.contains(&h) {
                                    hosts.push(h);
                                }
                            }
                            let mut moved = BOOL(0);
                            if iter.MoveNext(&mut moved).is_err() || !moved.as_bool() {
                                break;
                            }
                        }
                    }
                }
                if !has_ext && !hosts.is_empty() {
                    map.insert(pid_u, hosts.clone());
                }
                if !has_ext && should_trim_renderer(&hosts, &protected_hosts) {
                    set_pid_eco(pid_u, true);
                } else if ECO_PIDS.with(|s| s.borrow().contains(&pid_u)) {
                    set_pid_eco(pid_u, false);
                }
            }
        }
        ECO_PIDS.with(|s| s.borrow_mut().retain(|p| alive.contains(p)));
        PROC_HOSTS.with(|p| *p.borrow_mut() = map);
        Ok(())
    }));
    let _ = unsafe { env13.GetProcessExtendedInfos(&handler) };
}

/// Nomor tab untuk jendela kecil ekstensi, yang bukan tab.
pub const POP_ID: u64 = u64::MAX;

pub type Env = ICoreWebView2Environment;
type Res<T> = windows::core::Result<T>;

fn read(f: impl FnOnce(*mut PWSTR) -> Res<()>) -> String {
    let mut p = PWSTR::null();
    if f(&mut p).is_ok() {
        take_pwstr(p)
    } else {
        String::new()
    }
}

fn flag(f: impl FnOnce(*mut BOOL) -> Res<()>) -> bool {
    let mut b = BOOL(0);
    f(&mut b).is_ok() && b.as_bool()
}

static NEXT_DL_KEY: AtomicU64 = AtomicU64::new(1);

unsafe fn read_cookie_list(list: &ICoreWebView2CookieList) -> String {
    let mut cookie = String::new();
    let mut n = 0u32;
    let _ = list.Count(&mut n);
    for i in 0..n {
        if let Ok(ck) = list.GetValueAtIndex(i) {
            let name = read(|p| ck.Name(p));
            let val = read(|p| ck.Value(p));
            if !name.is_empty() {
                if !cookie.is_empty() {
                    cookie.push_str("; ");
                }
                cookie.push_str(&name);
                cookie.push('=');
                cookie.push_str(&val);
            }
        }
    }
    cookie
}

/// Seluruh isi IStream, untuk menyimpan logo situs ke disk.
fn stream_bytes(s: &IStream) -> Vec<u8> {
    let mut out = Vec::new();
    unsafe {
        let _ = s.Seek(0, windows::Win32::System::Com::STREAM_SEEK_SET, None);
        let mut buf = [0u8; 8192];
        loop {
            let mut got = 0u32;
            let _ = s.Read(buf.as_mut_ptr() as *mut core::ffi::c_void, buf.len() as u32, Some(&mut got));
            if got == 0 || out.len() > 2_000_000 {
                break;
            }
            out.extend_from_slice(&buf[..got as usize]);
        }
    }
    out
}

/// Pilihan DNS dibaca mesin dari berkas "Local State" saat menyala, jadi ditulis sebelum itu.
/// Berkas hanya disentuh bila pilihannya memang berubah dan mesin lama sudah benar-benar berhenti.
fn write_dns(root: &Path, url: &str) -> bool {
    let file = root.join("Local State");
    let old: Option<serde_json::Value> = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    if old.is_none() && url.is_empty() {
        return true;
    }
    let want = serde_json::json!({ "mode": if url.is_empty() { "automatic" } else { "secure" }, "templates": url });
    let now = old.as_ref().and_then(|v| v.get("dns_over_https"));
    if now == Some(&want) || now.is_none() && url.is_empty() {
        return true;
    }
    let end = std::time::Instant::now() + std::time::Duration::from_millis(350);
    while root.join("lockfile").exists() {
        if std::time::Instant::now() > end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    // Baca ulang: mesin yang baru berhenti bisa saja menulis keadaan terakhirnya.
    let mut v: serde_json::Value =
        std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| serde_json::json!({}));
    let Some(o) = v.as_object_mut() else { return false };
    o.insert("dns_over_https".into(), want);
    let tmp = root.join("Local State.velora");
    std::fs::create_dir_all(root).is_ok() && std::fs::write(&tmp, v.to_string()).is_ok() && std::fs::rename(&tmp, &file).is_ok()
}

/// Alamat DoH yang dipakai mesin yang sedang menyala.
pub fn dns_active() -> String {
    DNS_ON.with(|d| d.borrow().clone())
}

/// Judul dan keterangan untuk halaman yang gagal dibuka. None bila navigasinya hanya dibatalkan
/// (misalnya berubah menjadi unduhan) atau situsnya mengirim halaman galatnya sendiri.
pub fn why_failed(code: i32) -> Option<(&'static str, &'static str)> {
    match COREWEBVIEW2_WEB_ERROR_STATUS(code) {
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED => Some((tr("Alamat ini tidak ditemukan"), tr("Periksa ejaannya, koneksi internet, atau pilihan DNS"))),
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT => Some((tr("Situs ini terlalu lama menjawab"), tr("Coba lagi sebentar lagi"))),
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID => Some((tr("Koneksi ke situs ini tidak aman"), tr("Sertifikatnya bermasalah, jadi Velora tidak membukanya"))),
        COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE
        | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET
        | COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_REDIRECT_FAILED
        | COREWEBVIEW2_WEB_ERROR_STATUS_UNEXPECTED_ERROR => Some((tr("Situs ini tidak bisa dihubungi"), tr("Periksa koneksi internet, lalu coba lagi"))),
        _ => None,
    }
}

/// Susun argumen baris perintah Chromium:
/// - `ram_cache`: kecilkan cache disk/media/shader untuk mengurangi penulisan SSD
/// - `proc_limit`: batasi jumlah proses renderer (0 = bawaan, 2/3/5 = berbagi proses agar hemat 100-250 MB RAM)
/// - `gpu_mode`: 0 = Otomatis (GPU aktif saat butuh dengan cache program kecil 4 MB), 1 = Nonaktif (--disable-gpu)
/// - `proxy_port`: port router proxy lokal Velora VPN (`127.0.0.1:<port>`) agar VPN bisa ON/OFF & pindah negara live tanpa restart
pub(crate) fn chromium_args(ram_cache: bool, proc_limit: u8, gpu_mode: u8, proxy_port: u16) -> String {
    let cache = if ram_cache {
        "--disk-cache-size=1 --media-cache-size=1 --disable-gpu-shader-disk-cache"
    } else {
        "--disk-cache-size=104857600 --media-cache-size=33554432"
    };
    let proc = if proc_limit > 0 {
        format!(" --renderer-process-limit={}", proc_limit.clamp(1, 16))
    } else {
        String::new()
    };
    let gpu = if gpu_mode == 1 {
        " --disable-gpu --disable-gpu-compositing"
    } else {
        " --gpu-program-cache-size-kb=4096"
    };
    let proxy = if proxy_port > 0 {
        format!(
            " --proxy-server=http://127.0.0.1:{proxy_port} --proxy-bypass-list=localhost;127.0.0.1;[::1] --force-webrtc-ip-handling-policy=disable_non_proxied_udp"
        )
    } else {
        String::new()
    };
    format!(
        "{cache}{proc}{gpu}{proxy} --process-per-site \
         --js-flags=\"--optimize-for-size\" \
         --disable-background-networking --disable-component-update \
         --disable-domain-reliability --disable-sync --disable-breakpad \
         --no-first-run --metrics-recording-only \
         --disable-features=msWebOOUI,msPdfOOUI,BackForwardCache,Prerender2,SpareRendererForSitePerProcess,Translate,AutofillServerCommunication,OptimizationHints,MediaEngagementBypassAutoplayPolicies"
    )
}

fn cdp_port() -> Option<u16> {
    let from_cli = std::env::args().find_map(|arg| {
        arg.strip_prefix("--cdp-port=")
            .or_else(|| arg.strip_prefix("--remote-debugging-port="))
            .map(str::to_owned)
    });
    let raw = from_cli.or_else(|| std::env::var("VELORA_CDP_PORT").ok())?;
    raw.trim().parse::<u16>().ok().filter(|&p| p >= 1024)
}

pub fn create_env(dir: &Path, dns: &str, ram_cache: bool, proc_limit: u8, gpu_mode: u8, proxy_port: u16) -> Res<()> {
    if write_dns(&dir.join("mesin").join("EBWebView"), dns) {
        DNS_ON.with(|d| *d.borrow_mut() = dns.into());
    }
    let opts = CoreWebView2EnvironmentOptions::default();
    unsafe {
        // Tuning mesin Chromium untuk pemakaian RAM minimal tanpa mematikan fitur web modern:
        // - Cache disk 100 MB (atau 1 byte di mode RAM cache), cache media 32 MB, berbagi proses per situs
        // - Batas proses renderer opsional & mode GPU adaptif / nonaktif
        // - V8 --optimize-for-size agar heap JS lebih ramping & GC lebih aktif
        // - Matikan BFCache, Prerender2, SpareRenderer, dan layanan latar Edge yang tidak dipakai Madify
        let mut args = {
            #[cfg(debug_assertions)]
            {
                std::env::var("VELORA_ARGS").unwrap_or_else(|_| chromium_args(ram_cache, proc_limit, gpu_mode, proxy_port))
            }
            #[cfg(not(debug_assertions))]
            {
                chromium_args(ram_cache, proc_limit, gpu_mode, proxy_port)
            }
        };
        if let Some(port) = cdp_port() {
            if !args.contains("--remote-debugging-port=") {
                args.push_str(&format!(" --remote-debugging-port={port} --remote-debugging-address=127.0.0.1"));
            }
        }
        opts.set_additional_browser_arguments(args);
        opts.set_language(crate::lang::code().into());
        opts.set_scroll_bar_style(COREWEBVIEW2_SCROLLBAR_STYLE_FLUENT_OVERLAY);
        opts.set_are_browser_extensions_enabled(true);
        let opts: ICoreWebView2EnvironmentOptions = opts.into();
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(dir.join("mesin").as_path()),
            &opts,
            &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|hr, env| {
                post(Ev::EnvReady(hr.and_then(|_| env.ok_or_else(|| E_POINTER.into()))));
                Ok(())
            })),
        )
    }
}

pub fn create_view(env: &Env, hwnd: HWND, id: u64, private: bool) -> Res<()> {
    let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, c| {
        post(Ev::ViewReady(id, hr.and_then(|_| c.ok_or_else(|| E_POINTER.into()))));
        Ok(())
    }));
    unsafe {
        let env10: ICoreWebView2Environment10 = env.cast()?;
        let opts = env10.CreateCoreWebView2ControllerOptions()?;
        opts.SetIsInPrivateModeEnabled(private)?;
        env10.CreateCoreWebView2ControllerWithOptions(hwnd, &opts, &done)
    }
}

pub struct View {
    ctl: ICoreWebView2Controller,
    web: ICoreWebView2,
    env: Env,
    suspended: Rc<Cell<bool>>,
    suspending: Rc<Cell<bool>>,
    want_suspend: Rc<Cell<bool>>,
    ad_script: Rc<RefCell<Option<String>>>,
    ad_pending: Rc<Cell<bool>>,
    want_adblock: Rc<Cell<bool>>,
    ad_filters: Cell<bool>,
    community_filters: Cell<bool>,
    host: Rc<RefCell<String>>,
    is_ext: Rc<Cell<bool>>,
    is_ytdlp: Rc<Cell<bool>>,
}

#[inline]
fn uri_contains_ascii_ci(hay: &str, needle_low: &str) -> bool {
    let (hb, nb) = (hay.as_bytes(), needle_low.as_bytes());
    if nb.len() > hb.len() {
        return false;
    }
    let first = nb[0];
    for i in 0..=(hb.len() - nb.len()) {
        if hb[i].to_ascii_lowercase() == first && hb[i..i + nb.len()].eq_ignore_ascii_case(nb) {
            return true;
        }
    }
    false
}

/// Tolak cepat URL non-media (gambar, skrip, font, CSS, API/GraphQL, potongan HLS/DASH) tanpa alokasi heap sebelum COM Header IPC.
fn fast_skip_media_uri(uri: &str) -> bool {
    if !uri.starts_with("http://") && !uri.starts_with("https://") {
        return true;
    }
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    if uri_contains_ascii_ci(path, "/api/") || uri_contains_ascii_ci(path, "/graphql") {
        return true;
    }
    let last = path.rsplit('/').next().unwrap_or("");
    if let Some((_, ext)) = last.rsplit_once('.') {
        if ext.len() <= 5 {
            let mut buf = [0u8; 6];
            for (d, &b) in buf[..ext.len()].iter_mut().zip(ext.as_bytes()) {
                *d = b.to_ascii_lowercase();
            }
            if let Ok(e) = std::str::from_utf8(&buf[..ext.len()]) {
                if matches!(
                    e,
                    "js" | "mjs"
                        | "css"
                        | "png"
                        | "jpg"
                        | "jpeg"
                        | "webp"
                        | "gif"
                        | "svg"
                        | "ico"
                        | "avif"
                        | "bmp"
                        | "woff"
                        | "woff2"
                        | "ttf"
                        | "otf"
                        | "eot"
                        | "json"
                        | "xml"
                        | "html"
                        | "htm"
                        | "txt"
                        | "map"
                        | "wasm"
                        | "m3u8"
                        | "mpd"
                        | "ts"
                        | "m4s"
                        | "cmfv"
                        | "cmfa"
                        | "vtt"
                        | "srt"
                ) {
                    return true;
                }
            }
        }
    }
    false
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            let _ = self.ctl.Close();
        }
    }
}

impl View {
    pub fn new(ctl: ICoreWebView2Controller, env: &Env, id: u64) -> Res<Self> {
        let web = unsafe { ctl.CoreWebView2()? };
        let v = Self {
            ctl,
            web,
            env: env.clone(),
            suspended: Rc::new(Cell::new(false)),
            suspending: Rc::new(Cell::new(false)),
            want_suspend: Rc::new(Cell::new(false)),
            ad_script: Rc::new(RefCell::new(None)),
            ad_pending: Rc::new(Cell::new(false)),
            want_adblock: Rc::new(Cell::new(ADBLOCK.get())),
            ad_filters: Cell::new(false),
            community_filters: Cell::new(false),
            host: Rc::new(RefCell::new(String::new())),
            is_ext: Rc::new(Cell::new(false)),
            is_ytdlp: Rc::new(Cell::new(false)),
        };
        v.hook(env, id)?;
        if id != POP_ID {
            let _ = v.identity();
            v.apply_privacy();
        }
        v.scheme();
        v.paper(LOOK.get().1);
        Ok(v)
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended.get()
    }

    fn hook(&self, env: &Env, id: u64) -> Res<()> {
        let (web, ctl) = (&self.web, &self.ctl);
        let mut t = 0i64;
        let t = &mut t;
        unsafe {
            web.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |w, _| {
                    if let Some(w) = w {
                        post(Ev::Title(id, read(|p| w.DocumentTitle(p))));
                    }
                    Ok(())
                })),
                t,
            )?;
            let host_src = self.host.clone();
            let is_ext_src = self.is_ext.clone();
            let is_yt_src = self.is_ytdlp.clone();
            web.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |w, a| {
                    if let (Some(w), Some(a)) = (w, a) {
                        let url = read(|p| w.Source(p));
                        *host_src.borrow_mut() = host_of(&url).to_ascii_lowercase();
                        is_ext_src.set(url.starts_with("chrome-extension://"));
                        is_yt_src.set(crate::idm::is_ytdlp_page(&url).is_some());
                        post(Ev::Source(id, url, flag(|p| a.IsNewDocument(p))));
                    }
                    Ok(())
                })),
                t,
            )?;
            web.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, _| {
                    post(Ev::Loading(id));
                    Ok(())
                })),
                t,
            )?;
            web.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, a| {
                    let mut code = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                    let ok = a.is_some_and(|a| {
                        let _ = a.WebErrorStatus(&mut code);
                        flag(|p| a.IsSuccess(p))
                    });
                    post(Ev::Loaded(id, ok, code.0));
                    Ok(())
                })),
                t,
            )?;
            web.add_HistoryChanged(
                &HistoryChangedEventHandler::create(Box::new(move |w, _| {
                    if let Some(w) = w {
                        post(Ev::Nav(id, flag(|p| w.CanGoBack(p)), flag(|p| w.CanGoForward(p))));
                    }
                    Ok(())
                })),
                t,
            )?;
            web.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    post(Ev::CloseTab(id));
                    Ok(())
                })),
                t,
            )?;
            web.add_ContainsFullScreenElementChanged(
                &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |w, _| {
                    if let Some(w) = w {
                        post(Ev::PageFullscreen(id, flag(|p| w.ContainsFullScreenElement(p))));
                    }
                    Ok(())
                })),
                t,
            )?;
            let host_nw = self.host.clone();
            web.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, a| {
                    let Some(a) = a else { return Ok(()) };
                    if !flag(|p| a.IsUserInitiated(p)) {
                        return a.SetHandled(true); // pop-up tanpa klik: blokir
                    }
                    let uri = read(|p| a.Uri(p));
                    // Tolak skema internal/lokal (`velora://`, `file://`, `edge://`, `chrome-extension://`) dari halaman web tak tepercaya.
                    let low = uri.trim().to_ascii_lowercase();
                    let allowed_scheme = low.is_empty()
                        || low == "about:blank"
                        || low.starts_with("http://")
                        || low.starts_with("https://");
                    if !allowed_scheme {
                        return a.SetHandled(true);
                    }
                    // Blokir pop-under/tab iklan:
                    // 1) domain iklan/popunder dari daftar inti, kustom, maupun komunitas (t.co & redirector sah sudah dilindungi SHIELD_SAFE),
                    // 2) tab kosong `about:blank` tanpa ukuran jendela khusus (trik pop-under untuk sembunyikan referrer).
                    let sized = a.WindowFeatures().is_ok_and(|f| flag(|p| f.HasSize(p)));
                    if ADBLOCK.get() && !is_host_allowed(&host_nw.borrow()) {
                        let empty_pop = !sized && (low.is_empty() || low == "about:blank");
                        if empty_pop || is_ad_target(&uri) {
                            BLOCK_COUNT.set(BLOCK_COUNT.get() + 1);
                            return a.SetHandled(true); // pop-under/tab iklan nyasar diblokir sebelum terbuka
                        }
                    }
                    // Jendela berukuran khusus (mis. login Google) butuh window.opener,
                    // jadi biarkan WebView2 membukanya sebagai jendela sungguhan.
                    if sized {
                        return Ok(());
                    }
                    a.SetHandled(true)?;
                    post(Ev::OpenTab(id, uri));
                    Ok(())
                })),
                t,
            )?;
            web.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, a| {
                    let mut k = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    if let Some(a) = a {
                        a.ProcessFailedKind(&mut k)?;
                        if k == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                            post(Ev::EngineDied);
                        } else if k == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                            post(Ev::TabCrashed(id));
                        }
                    }
                    Ok(())
                })),
                t,
            )?;
            if let Ok(w2) = web.cast::<ICoreWebView2_2>() {
                w2.add_DOMContentLoaded(
                    &DOMContentLoadedEventHandler::create(Box::new(move |_, _| {
                        post(Ev::Dom(id));
                        Ok(())
                    })),
                    t,
                )?;
            }
            if id != POP_ID {
                let _ = web.add_PermissionRequested(
                    &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                        if args.PermissionKind(&mut kind).is_err() {
                            return Ok(());
                        }
                        let key = match kind {
                            COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => "microphone",
                            COREWEBVIEW2_PERMISSION_KIND_CAMERA => "camera",
                            COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => "geolocation",
                            COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => "notifications",
                            COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS => "sensors",
                            COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => "clipboard",
                            COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => "fonts",
                            _ => return Ok(()),
                        };
                        let uri = read(|p| args.Uri(p));
                        let host = host_of(&uri).to_ascii_lowercase();
                        if host.is_empty() {
                            return Ok(());
                        }
                        if let Some(allow) = SITE_PERMS.with(|p| p.borrow().get(&(host.clone(), key.to_string())).copied()) {
                            let state = if allow {
                                COREWEBVIEW2_PERMISSION_STATE_ALLOW
                            } else {
                                COREWEBVIEW2_PERMISSION_STATE_DENY
                            };
                            let _ = args.SetState(state);
                            return Ok(());
                        }
                        if let Ok(deferral) = args.GetDeferral() {
                            post(Ev::PermReq(Box::new(PendingPerm::new(host, key.to_string(), args, deferral))));
                        }
                        Ok(())
                    })),
                    t,
                );
            }
            if let Ok(w4) = web.cast::<ICoreWebView2_4>() {
                w4.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(move |w, a| {
                        let Some(a) = a else { return Ok(()) };
                        let op = a.DownloadOperation()?;
                        let uri = read(|p| op.Uri(p));
                        let path = read(|p| a.ResultFilePath(p));
                        // WebView2 memblokir unduhan .crx langsung dari Chrome Web Store ke permanently-removed.invalid.
                        // Tangkap unduhan .crx tersebut dan alihkan ke alur pemasangan resmi Madify.
                        let crx_id = crate::crx::id_from_crx_name(&path)
                            .or_else(|| crate::crx::id_from_crx_name(&uri));
                        let blocked_store = uri.contains("permanently-removed.invalid")
                            || uri.contains("clients2.google.com/service/update2/crx");
                        if blocked_store || (crx_id.is_some() && path.to_ascii_lowercase().ends_with(".crx")) {
                            a.SetCancel(true)?;
                            a.SetHandled(true)?;
                            post(Ev::Ext(ExtEv::InstallFromStore(crx_id, id)));
                            return Ok(());
                        }
                        a.SetHandled(true)?; // panel bawaan diganti halaman Unduhan
                        let key = NEXT_DL_KEY.fetch_add(1, Ordering::Relaxed);
                        post(Ev::Download(id, 1));
                        post(Ev::DlNew(id, key, op.clone()));
                        let conns = DL_CONNS.get();
                        let mut total = 0i64;
                        let _ = op.TotalBytesToReceive(&mut total);
                        let is_http = uri.starts_with("https://") || uri.starts_with("http://");
                        if conns > 1 && is_http && (total <= 0 || total as u64 >= crate::idm::MIN_MULTI_BYTES) {
                            let _ = op.Pause();
                            let referer = w.as_ref().map(|wv| read(|p| wv.Source(p))).unwrap_or_default();
                            let path_buf = PathBuf::from(&path);
                            if let Some(cm) = w.as_ref().and_then(|wv| wv.cast::<ICoreWebView2_2>().ok()).and_then(|w2| w2.CookieManager().ok()) {
                                let u2 = uri.clone();
                                let p2 = path_buf.clone();
                                let r2 = referer.clone();
                                let h = GetCookiesCompletedHandler::create(Box::new(move |hr, list| {
                                    let cookie = if hr.is_ok() {
                                        list.as_ref().map(|l| read_cookie_list(l)).unwrap_or_default()
                                    } else {
                                        String::new()
                                    };
                                    post(Ev::DlProbe { key, url: u2.clone(), path: p2.clone(), cookie, referer: r2.clone() });
                                    Ok(())
                                }));
                                if cm.GetCookies(&HSTRING::from(&uri), &h).is_err() {
                                    post(Ev::DlProbe { key, url: uri.clone(), path: path_buf, cookie: String::new(), referer });
                                }
                            } else {
                                post(Ev::DlProbe { key, url: uri.clone(), path: path_buf, cookie: String::new(), referer });
                            }
                        }
                        let running = Cell::new(true);
                        op.add_StateChanged(
                            &StateChangedEventHandler::create(Box::new(move |op, _| {
                                let mut s = COREWEBVIEW2_DOWNLOAD_STATE::default();
                                if let Some(op) = op {
                                    op.State(&mut s)?;
                                }
                                let now = s == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS;
                                if running.replace(now) != now {
                                    post(Ev::Download(id, if now { 1 } else { -1 }));
                                }
                                Ok(())
                            })),
                            &mut 0,
                        )
                    })),
                    t,
                )?;
            }
            if let Ok(w8) = web.cast::<ICoreWebView2_8>() {
                w8.add_IsDocumentPlayingAudioChanged(
                    &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |w, _| {
                        if let Some(w) = w.and_then(|w| w.cast::<ICoreWebView2_8>().ok()) {
                            post(Ev::Audio(id, flag(|p| w.IsDocumentPlayingAudio(p))));
                        }
                        Ok(())
                    })),
                    t,
                )?;
            }
            if let Ok(w15) = web.cast::<ICoreWebView2_15>() {
                w15.add_FaviconChanged(
                    &FaviconChangedEventHandler::create(Box::new(move |w, _| {
                        let Some(w) = w.and_then(|w| w.cast::<ICoreWebView2_15>().ok()) else { return Ok(()) };
                        w.GetFavicon(
                            COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG,
                            &GetFaviconCompletedHandler::create(Box::new(move |_, s| {
                                let (img, bytes) = match s {
                                    Some(s) => (Image::from_stream(&s), stream_bytes(&s)),
                                    None => (None, Vec::new()),
                                };
                                post(Ev::Favicon(id, img, bytes));
                                Ok(())
                            })),
                        )
                    })),
                    t,
                )?;
            }
            // Filter per domain dicocokkan di proses mesin, jadi permintaan biasa tidak melambat.
            // Pasang filter hanya bila adblock menyala (atau nanti saat dinyalakan), dan tidak pada popup ekstensi.
            if id != POP_ID {
                if ADBLOCK.get() {
                    self.ensure_ad_filters();
                }
                let env = env.clone();
                let host_req = self.host.clone();
                let is_ext_req = self.is_ext.clone();
                web.add_WebResourceRequested(
                    &WebResourceRequestedEventHandler::create(Box::new(move |_, a| {
                        let Some(a) = a else { return Ok(()) };
                        if !ADBLOCK.get() || is_ext_req.get() || is_host_allowed(&host_req.borrow()) {
                            return Ok(());
                        }
                        let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                        a.ResourceContext(&mut ctx)?;
                        if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
                            return Ok(());
                        }
                        let req = a.Request()?;
                        let uri = read(|p| req.Uri(p));
                        let ad_hit = is_ad_target(&uri)
                            || (ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT
                                && crate::store::is_cross_origin_ad_script(&uri, &host_req.borrow()));
                        if ad_hit {
                            let r = env.CreateWebResourceResponse(
                                None,
                                403,
                                &HSTRING::from("Blocked"),
                                &HSTRING::new(),
                            )?;
                            a.SetResponse(&r)?;
                            BLOCK_COUNT.set(BLOCK_COUNT.get() + 1);
                        }
                        Ok(())
                    })),
                    t,
                )?;
            }
            if id != POP_ID {
                let _ = ctl.add_GotFocus(
                    &FocusChangedEventHandler::create(Box::new(move |_, _| {
                        post(Ev::PaneFocus(id));
                        Ok(())
                    })),
                    t,
                );
                if let Ok(find) = web.cast::<ICoreWebView2_28>().and_then(|w28| w28.Find()) {
                    let report = move |f: &ICoreWebView2Find| {
                        let (mut idx, mut cnt) = (0, 0);
                        let _ = f.ActiveMatchIndex(&mut idx);
                        let _ = f.MatchCount(&mut cnt);
                        post(Ev::FindCount(id, idx, cnt));
                    };
                    // Gunakan parameter `sender` (bukan clone `find`) agar tidak terbentuk COM reference cycle per tab.
                    let _ = find.add_MatchCountChanged(
                        &FindMatchCountChangedEventHandler::create(Box::new(move |sender, _| {
                            if let Some(f) = sender {
                                report(&f);
                            }
                            Ok(())
                        })),
                        t,
                    );
                    let _ = find.add_ActiveMatchIndexChanged(
                        &FindActiveMatchIndexChangedEventHandler::create(Box::new(move |sender, _| {
                            if let Some(f) = sender {
                                report(&f);
                            }
                            Ok(())
                        })),
                        t,
                    );
                }
                if let Ok(w2) = web.cast::<ICoreWebView2_2>() {
                    let is_yt_resp = self.is_ytdlp.clone();
                    let _ = w2.add_WebResourceResponseReceived(
                        &WebResourceResponseReceivedEventHandler::create(Box::new(move |_, args| {
                            // Situs yang sudah ditangani yt-dlp (YouTube/TikTok/IG/X) tidak butuh sniffing IPC per chunk.
                            if is_yt_resp.get() {
                                return Ok(());
                            }
                            let Some(args) = args else { return Ok(()) };
                            let Ok(resp) = args.Response() else { return Ok(()) };
                            let mut code = 0i32;
                            if resp.StatusCode(&mut code).is_err() || (code != 200 && code != 206) {
                                return Ok(());
                            }
                            let Ok(req) = args.Request() else { return Ok(()) };
                            let uri = read(|p| req.Uri(p));
                            if fast_skip_media_uri(&uri) {
                                return Ok(());
                            }
                            let Ok(hdrs) = resp.Headers() else { return Ok(()) };
                            let ct = read(|p| hdrs.GetHeader(windows::core::w!("Content-Type"), p));
                            // Cek Content-Type dulu agar respons HTML/JSON/text tidak memicu 2 COM IPC tambahan.
                            let ct_trim = ct.trim();
                            if !ct_trim.is_empty()
                                && !uri_contains_ascii_ci(ct_trim, "video/")
                                && !uri_contains_ascii_ci(ct_trim, "audio/")
                                && !uri_contains_ascii_ci(ct_trim, "octet-stream")
                            {
                                return Ok(());
                            }
                            let cr = read(|p| hdrs.GetHeader(windows::core::w!("Content-Range"), p));
                            let cl = read(|p| hdrs.GetHeader(windows::core::w!("Content-Length"), p));
                            if let Some(item) = crate::idm::classify_media(&uri, &ct, &cr, &cl) {
                                post(Ev::MediaFound(id, item));
                            }
                            Ok(())
                        })),
                        t,
                    );
                }
                if let (Ok(w11), Ok(env9)) = (web.cast::<ICoreWebView2_11>(), env.cast::<ICoreWebView2Environment9>()) {
                    // Gunakan parameter `sender` (bukan clone `web`) agar tidak terbentuk COM reference cycle per tab.
                    let _ = w11.add_ContextMenuRequested(
                        &ContextMenuRequestedEventHandler::create(Box::new(move |sender, args| {
                            let Some(args) = args else { return Ok(()) };
                            let Ok(target) = args.ContextMenuTarget() else { return Ok(()) };
                            let Ok(items) = args.MenuItems() else { return Ok(()) };
                            let mut count = 0u32;
                            let _ = items.Count(&mut count);
                            // 1. Klik kanan video/audio langsung -> Unduh media (Turbo)
                            let mut tkind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
                            let _ = target.Kind(&mut tkind);
                            if (tkind == COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_VIDEO
                                || tkind == COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_AUDIO)
                                && flag(|p| target.HasSourceUri(p))
                            {
                                let src = read(|p| target.SourceUri(p));
                                if src.starts_with("http://") || src.starts_with("https://") {
                                    if let Ok(mi) = env9.CreateContextMenuItem(
                                        &HSTRING::from(tr("Unduh media (Turbo)")),
                                        None,
                                        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
                                    ) {
                                        let u = src.clone();
                                        let w_ref = sender.clone();
                                        let mut tok = 0i64;
                                        let _ = mi.add_CustomItemSelected(
                                            &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                                                let Some(w_ref) = w_ref.as_ref() else {
                                                    post(Ev::DlAddUrl(u.clone(), String::new(), String::new(), None));
                                                    return Ok(());
                                                };
                                                let referer = read(|p| w_ref.Source(p));
                                                let u2 = u.clone();
                                                if let Ok(cm) = w_ref.cast::<ICoreWebView2_2>().and_then(|w2| w2.CookieManager()) {
                                                    let u3 = u2.clone();
                                                    let r3 = referer.clone();
                                                    let h = GetCookiesCompletedHandler::create(Box::new(move |hr, list| {
                                                        let cookie = if hr.is_ok() {
                                                            list.as_ref().map(|l| read_cookie_list(l)).unwrap_or_default()
                                                        } else {
                                                            String::new()
                                                        };
                                                        post(Ev::DlAddUrl(u3.clone(), cookie, r3.clone(), None));
                                                        Ok(())
                                                    }));
                                                    if cm.GetCookies(&HSTRING::from(&u2), &h).is_err() {
                                                        post(Ev::DlAddUrl(u2, String::new(), referer, None));
                                                    }
                                                } else {
                                                    post(Ev::DlAddUrl(u2, String::new(), referer, None));
                                                }
                                                Ok(())
                                            })),
                                            &mut tok,
                                        );
                                        let _ = items.InsertValueAtIndex(0, &mi);
                                    }
                                }
                            }
                            // 1b. Klik kanan teks yang diblok -> Cari langsung di mesin pencari pilihan
                            if flag(|p| target.HasSelection(p)) {
                                let sel = read(|p| target.SelectionText(p));
                                let trimmed = sel.trim();
                                if !trimmed.is_empty() {
                                    let preview: String = if trimmed.chars().count() > 26 {
                                        format!("{}…", trimmed.chars().take(26).collect::<String>())
                                    } else {
                                        trimmed.to_string()
                                    };
                                    let label = crate::lang::trf("Cari \"{}\"", &[&preview]);
                                    if let Ok(mi) = env9.CreateContextMenuItem(
                                        &HSTRING::from(label),
                                        None,
                                        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
                                    ) {
                                        let q = trimmed.to_string();
                                        let mut tok = 0i64;
                                        let _ = mi.add_CustomItemSelected(
                                            &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                                                post(Ev::SearchText(q.clone()));
                                                Ok(())
                                            })),
                                            &mut tok,
                                        );
                                        let _ = items.InsertValueAtIndex(0, &mi);
                                    }
                                }
                            }
                            if !flag(|p| target.HasLinkUri(p)) {
                                return Ok(());
                            }
                            let uri = read(|p| target.LinkUri(p));
                            if !uri.starts_with("http://") && !uri.starts_with("https://") {
                                return Ok(());
                            }
                            let mut pos = count.min(1);
                            for (label, kind) in [
                                ("Buka di Split View", 0u8),
                                ("Buka di Tab Bara", 1u8),
                                ("Unduh cepat (Turbo)", 2u8),
                                ("Salin tautan bersih", 3u8),
                            ] {
                                let Ok(mi) = env9.CreateContextMenuItem(
                                    &HSTRING::from(tr(label)),
                                    None,
                                    COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
                                ) else { continue };
                                let u = uri.clone();
                                let w_ref = sender.clone();
                                let mut tok = 0i64;
                                let _ = mi.add_CustomItemSelected(
                                    &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                                        match kind {
                                            0 => post(Ev::OpenSplitUrl(u.clone())),
                                            1 => post(Ev::OpenBurnUrl(u.clone())),
                                            3 => post(Ev::CopyCleanUrl(u.clone())),
                                            _ => {
                                                let Some(w_ref) = w_ref.as_ref() else {
                                                    post(Ev::DlAddUrl(u.clone(), String::new(), String::new(), None));
                                                    return Ok(());
                                                };
                                                let referer = read(|p| w_ref.Source(p));
                                                let u2 = u.clone();
                                                if let Ok(cm) = w_ref.cast::<ICoreWebView2_2>().and_then(|w2| w2.CookieManager()) {
                                                    let u3 = u2.clone();
                                                    let r3 = referer.clone();
                                                    let h = GetCookiesCompletedHandler::create(Box::new(move |hr, list| {
                                                        let cookie = if hr.is_ok() {
                                                            list.as_ref().map(|l| read_cookie_list(l)).unwrap_or_default()
                                                        } else {
                                                            String::new()
                                                        };
                                                        post(Ev::DlAddUrl(u3.clone(), cookie, r3.clone(), None));
                                                        Ok(())
                                                    }));
                                                    if cm.GetCookies(&HSTRING::from(&u2), &h).is_err() {
                                                        post(Ev::DlAddUrl(u2, String::new(), referer, None));
                                                    }
                                                } else {
                                                    post(Ev::DlAddUrl(u2, String::new(), referer, None));
                                                }
                                            }
                                        }
                                        Ok(())
                                    })),
                                    &mut tok,
                                );
                                if items.InsertValueAtIndex(pos, &mi).is_ok() {
                                    pos += 1;
                                }
                            }
                            Ok(())
                        })),
                        t,
                    );
                }
            }
            ctl.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, a| {
                    let Some(a) = a else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                    a.KeyEventKind(&mut kind)?;
                    if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                    {
                        return Ok(());
                    }
                    let mut vk = 0;
                    a.VirtualKey(&mut vk)?;
                    if let Some(cmd) = key_to_cmd(vk as u16) {
                        a.SetHandled(true)?;
                        post(Ev::Cmd(cmd));
                    }
                    Ok(())
                })),
                t,
            )?;
        }
        Ok(())
    }

    /// Madify memperkenalkan diri sebagai Madify, bukan Edge: tanda Edg/ dibuang dari user agent
    /// dan daftar merek (Sec-CH-UA, navigator.userAgentData) diganti.
    fn identity(&self) -> Res<()> {
        unsafe {
            let set: ICoreWebView2Settings2 = self.web.Settings()?.cast()?;
            set.SetIsBuiltInErrorPageEnabled(false)?; // diganti halaman galat Madify
            let ua = read(|p| set.UserAgent(p));
            let ua: Vec<&str> = ua.split(' ').filter(|w| !w.starts_with("Edg")).collect();
            let ua = ua.join(" ");
            set.SetUserAgent(&HSTRING::from(&ua))?;
            let full = version();
            let full = full.split(' ').next().unwrap_or("").to_string();
            let major = full.split('.').next().unwrap_or("");
            let list = |engine: &str, own: &str, other: &str| {
                serde_json::json!([
                    { "brand": "Chromium", "version": engine },
                    { "brand": "Madify", "version": own },
                    { "brand": "Not_A Brand", "version": other },
                ])
            };
            let me = env!("CARGO_PKG_VERSION");
            // Bingkai lintas situs berjalan di proses lain yang tidak terjangkau penggantian di bawah.
            let fix = BRANDS_JS.replace("$FULL", me).replace("$MAJOR", me.split('.').next().unwrap_or("1"));
            let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(())));
            self.web.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(fix), &done)?;
            // Chrome Web Store: buang rayuan "pindah ke Chrome" supaya alur Madify yang tampil.
            let d3 = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(())));
            self.web.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(STOREFIX), &d3)?;
            // Pembersih iklan untuk YouTube dan Spotify, bagian dari pemblokir iklan.
            if ADBLOCK.get() && !is_host_allowed(&self.host.borrow()) {
                self.set_adblock(true);
            }
            let meta = serde_json::json!({
                "userAgent": ua,
                "userAgentMetadata": {
                    "brands": list(major, me.split('.').next().unwrap_or("1"), "99"),
                    "fullVersionList": list(&full, me, "99.0.0.0"),
                    "platform": "Windows",
                    "platformVersion": platform_version(),
                    "architecture": if cfg!(target_arch = "aarch64") { "arm" } else { "x86" },
                    "bitness": "64",
                    "model": "",
                    "mobile": false,
                },
            });
            self.web.CallDevToolsProtocolMethod(windows::core::w!("Emulation.setUserAgentOverride"), &HSTRING::from(meta.to_string()), None)
        }
    }
    /// Pasang filter domain pemblokir iklan ke mesin WebView2 (sekali saja per tab).
    fn ensure_ad_filters(&self) {
        if self.ad_filters.replace(true) {
            return;
        }
        let has_community = community_block_len() > 0;
        unsafe {
            // Bila daftar komunitas sudah aktif, pakai 3 wildcard subresource saja (pangkas 520+ panggilan COM per tab).
            if !has_community {
                for d in BLOCKED {
                    for p in [format!("*://{d}/*"), format!("*://*.{d}/*")] {
                        let _ = self.web.AddWebResourceRequestedFilter(&HSTRING::from(p), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
                    }
                }
            }
            for pat in [
                "*://*.youtube.com/pagead/*",
                "*://*.youtube.com/api/stats/ads*",
                "*://*.youtube.com/youtubei/v1/player/ad_break*",
                "*://*.youtube.com/ptracking*",
                "*://*.youtube.com/get_midroll_info*",
                "*://*.googlevideo.com/ptracking*",
            ] {
                let _ = self.web.AddWebResourceRequestedFilter(&HSTRING::from(pat), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
            }
            let custom: Vec<String> = CUSTOM_BLOCK.with(|c| c.borrow().clone());
            for d in &custom {
                for p in [format!("*://{d}/*"), format!("*://*.{d}/*")] {
                    let _ = self.web.AddWebResourceRequestedFilter(&HSTRING::from(p), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
                }
            }
        }
        if has_community {
            self.attach_community_filter();
        }
    }
    /// Aktifkan pencocokan subresource untuk daftar filter komunitas ringan (~1–2 MB) tanpa restart.
    /// Mencakup SCRIPT/XHR/FETCH/PING/OTHER tanpa mencegat IMAGE/MEDIA agar pemutaran video tetap lancar.
    pub fn attach_community_filter(&self) {
        if self.community_filters.replace(true) {
            return;
        }
        let star = HSTRING::from("*://*/*");
        unsafe {
            for ctx in [
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER,
            ] {
                let _ = self.web.AddWebResourceRequestedFilter(&star, ctx);
            }
        }
    }
    fn detach_community_filter(&self) {
        if !self.community_filters.replace(false) {
            return;
        }
        let star = HSTRING::from("*://*/*");
        unsafe {
            for ctx in [
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER,
            ] {
                let _ = self.web.RemoveWebResourceRequestedFilter(&star, ctx);
            }
        }
    }
    /// Pasang atau lepas skrip pembersih iklan untuk dokumen berikutnya dan halaman saat ini.
    pub fn set_adblock(&self, on: bool) {
        self.want_adblock.set(on);
        unsafe {
            if on {
                self.ensure_ad_filters();
                if community_block_len() > 0 {
                    self.attach_community_filter();
                }
                if self.ad_script.borrow().is_some() || self.ad_pending.get() {
                    return;
                }
                self.ad_pending.set(true);
                let slot = self.ad_script.clone();
                let pending = self.ad_pending.clone();
                let want = self.want_adblock.clone();
                let web = self.web.clone();
                let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |hr, id| {
                    pending.set(false);
                    if hr.is_ok() && !id.is_empty() {
                        if want.get() && ADBLOCK.get() {
                            *slot.borrow_mut() = Some(id);
                        } else {
                            let _ = web.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id));
                        }
                    }
                    Ok(())
                }));
                if self.web.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(ADCLEAN), &done).is_err() {
                    self.ad_pending.set(false);
                }
            } else {
                self.detach_community_filter();
                if let Some(id) = self.ad_script.borrow_mut().take() {
                    let _ = self.web.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id));
                }
                let _ = self.web.ExecuteScript(
                    windows::core::w!("try{window.__mad_ad_stop?.()}catch(e){}document.getElementById('mad-ad-css')?.remove()"),
                    None,
                );
            }
        }
    }
    /// Situs yang mendukung mode gelap ikut tema Madify.
    pub fn scheme(&self) {
        let v = if LOOK.get().0 { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK } else { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT };
        if let Ok(p) = self.web.cast::<ICoreWebView2_13>().and_then(|w| unsafe { w.Profile() }) {
            let _ = unsafe { p.SetPreferredColorScheme(v) };
        }
    }
    /// Terapkan sakelar privasi WebView2 (tracking prevention, autofill, simpan kata sandi, dan pratinjau URL status bar).
    pub fn apply_privacy(&self) {
        let (track, autofill, save_pass, status_bar) = PRIVACY.get();
        unsafe {
            if let Ok(set) = self.web.Settings() {
                let _ = set.SetIsStatusBarEnabled(status_bar);
            }
            if let Ok(prof) = self.web.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()) {
                if let Ok(p3) = prof.cast::<ICoreWebView2Profile3>() {
                    let lv = match track {
                        0 => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE,
                        1 => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BASIC,
                        3 => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT,
                        _ => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED,
                    };
                    let _ = p3.SetPreferredTrackingPreventionLevel(lv);
                }
                if let Ok(p6) = prof.cast::<ICoreWebView2Profile6>() {
                    let _ = p6.SetIsGeneralAutofillEnabled(autofill);
                    let _ = p6.SetIsPasswordAutosaveEnabled(save_pass);
                }
            }
        }
    }
    /// Daftarkan domain blokir kustom baru secara langsung pada tab yang sudah terbuka.
    pub fn add_block_domain(&self, domain: &str) {
        unsafe {
            for p in [format!("*://{domain}/*"), format!("*://*.{domain}/*")] {
                let _ = self.web.AddWebResourceRequestedFilter(&HSTRING::from(p), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
            }
        }
    }
    /// Hapus seluruh cookie & localStorage/sessionStorage hanya untuk situs yang sedang terbuka.
    pub fn clear_site_cookies(&self, url: String) {
        let host = host_of(&url).to_ascii_lowercase();
        if host.is_empty() {
            return;
        }
        unsafe {
            let _ = self.web.ExecuteScript(
                windows::core::w!("try{localStorage.clear();sessionStorage.clear();}catch{}"),
                None,
            );
            if let Ok(cm) = self.web.cast::<ICoreWebView2_2>().and_then(|w2| w2.CookieManager()) {
                let cm2 = cm.clone();
                let h = host.clone();
                let done = GetCookiesCompletedHandler::create(Box::new(move |hr, list| {
                    let mut removed = 0usize;
                    if hr.is_ok() {
                        if let Some(list) = list {
                            let mut n = 0u32;
                            let _ = list.Count(&mut n);
                            for i in 0..n {
                                if let Ok(ck) = list.GetValueAtIndex(i) {
                                    if cm2.DeleteCookie(&ck).is_ok() {
                                        removed += 1;
                                    }
                                }
                            }
                        }
                    }
                    post(Ev::SiteCookiesCleared(h.clone(), removed));
                    Ok(())
                }));
                if cm.GetCookies(&HSTRING::from(&url), &done).is_err() {
                    post(Ev::SiteCookiesCleared(host, 0));
                }
            } else {
                post(Ev::SiteCookiesCleared(host, 0));
            }
        }
    }
    /// Warna di balik halaman yang belum tergambar.
    pub fn paper(&self, rgb: u32) {
        if let Ok(c) = self.ctl.cast::<ICoreWebView2Controller2>() {
            let v = COREWEBVIEW2_COLOR { A: 255, R: (rgb >> 16) as u8, G: (rgb >> 8) as u8, B: rgb as u8 };
            let _ = unsafe { c.SetDefaultBackgroundColor(v) };
        }
    }
    pub fn source(&self) -> String {
        read(|p| unsafe { self.web.Source(p) })
    }
    pub fn go(&self, url: &str) -> bool {
        let h = host_of(url).to_ascii_lowercase();
        *self.host.borrow_mut() = h.clone();
        let is_ext = url.starts_with("chrome-extension://");
        self.is_ext.set(is_ext);
        self.is_ytdlp.set(crate::idm::is_ytdlp_page(url).is_some());
        self.set_adblock(!is_ext && ADBLOCK.get() && !is_host_allowed(&h));
        unsafe { self.web.Navigate(&HSTRING::from(url)).is_ok() }
    }
    pub fn back(&self) {
        let _ = unsafe { self.web.GoBack() };
    }
    pub fn forward(&self) {
        let _ = unsafe { self.web.GoForward() };
    }
    pub fn reload(&self) {
        let _ = unsafe { self.web.Reload() };
    }
    pub fn stop(&self) {
        let _ = unsafe { self.web.Stop() };
    }
    pub fn bounds(&self, r: RECT) {
        let _ = unsafe { self.ctl.SetBounds(r) };
    }
    pub fn moved(&self) {
        let _ = unsafe { self.ctl.NotifyParentWindowPositionChanged() };
    }
    pub fn focus(&self) {
        let _ = unsafe { self.ctl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
    }
    pub fn show(&mut self, on: bool) {
        unsafe {
            if on {
                self.want_suspend.set(false);
                // Panggil Resume() tanpa syarat saat tab ditampilkan: bila tab lain pada proses renderer
                // yang sama sempat memanggil TrySuspend(), tab ini ikut bangun dan tidak macet putih kosong.
                if let Ok(w) = self.web.cast::<ICoreWebView2_3>() {
                    let _ = w.Resume();
                }
                self.suspended.set(false);
                self.memory(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
            }
            let _ = self.ctl.SetIsVisible(on);
        }
    }
    /// Minta Chromium membebaskan cache gambar/font/Skia & menjalankan GC V8 secara internal (tanpa reload).
    pub fn purge_memory(&self, critical: bool) {
        let param = if critical {
            windows::core::w!(r#"{"level":"critical"}"#)
        } else {
            windows::core::w!(r#"{"level":"moderate"}"#)
        };
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe {
            self.web.CallDevToolsProtocolMethod(windows::core::w!("Memory.simulatePressureNotification"), param, &done)
        };
    }
    pub fn set_low_memory(&self, low: bool) {
        unsafe {
            self.memory(if low {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            });
        }
    }
    unsafe fn memory(&self, level: COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL) {
        if let Ok(w) = self.web.cast::<ICoreWebView2_19>() {
            let _ = w.SetMemoryUsageTargetLevel(level);
        }
    }
    /// Minta Chromium membuang cache internal + GC V8 terlebih dulu, lalu bekukan skrip/timer (`TrySuspend`).
    pub fn suspend(&mut self) {
        if self.suspended.get() || self.suspending.get() {
            return;
        }
        self.want_suspend.set(true);
        self.suspending.set(true);
        unsafe {
            self.memory(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
            let web_cb = self.web.clone();
            let slot = self.suspended.clone();
            let inflight = self.suspending.clone();
            let want = self.want_suspend.clone();
            let do_suspend = move |web: &ICoreWebView2, slot: Rc<Cell<bool>>, inflight: Rc<Cell<bool>>, want: Rc<Cell<bool>>| {
                if !want.get() {
                    inflight.set(false);
                    return;
                }
                if let Ok(w) = web.cast::<ICoreWebView2_3>() {
                    let w_resume = w.clone();
                    let inflight_cb = inflight.clone();
                    let h = TrySuspendCompletedHandler::create(Box::new(move |hr, ok| {
                        inflight_cb.set(false);
                        if hr.is_ok() && ok {
                            if want.get() {
                                slot.set(true);
                            } else {
                                // Tab keburu diaktifkan lagi saat TrySuspend sedang berjalan -> langsung bangun!
                                let _ = w_resume.Resume();
                                slot.set(false);
                            }
                        } else {
                            slot.set(false);
                        }
                        Ok(())
                    }));
                    if w.TrySuspend(&h).is_err() {
                        inflight.set(false);
                    }
                } else {
                    inflight.set(false);
                }
            };
            let web_done = web_cb.clone();
            let slot_done = slot.clone();
            let inflight_done = inflight.clone();
            let want_done = want.clone();
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, _| {
                do_suspend(&web_done, slot_done.clone(), inflight_done.clone(), want_done.clone());
                Ok(())
            }));
            if self
                .web
                .CallDevToolsProtocolMethod(
                    windows::core::w!("Memory.simulatePressureNotification"),
                    windows::core::w!(r#"{"level":"critical"}"#),
                    &done,
                )
                .is_err()
            {
                do_suspend(&web_cb, slot, inflight, want);
            }
        }
    }
    pub fn mute(&self, on: bool) {
        if let Ok(w) = self.web.cast::<ICoreWebView2_8>() {
            let _ = unsafe { w.SetIsMuted(on) };
        }
    }
    pub fn downloads(&self) {
        if let Ok(w) = self.web.cast::<ICoreWebView2_9>() {
            let _ = unsafe { w.OpenDefaultDownloadDialog() };
        }
    }
    pub fn clear_data(&self) {
        unsafe {
            if let Ok(p) = self.web.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile2>()) {
                let _ = p.ClearBrowsingDataAll(&ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(()))));
            }
        }
    }
    /// Hapus hanya cache disk & cache Service Worker tanpa menyentuh cookie, LocalStorage, atau akun login.
    pub fn clear_cache_only(&self) {
        unsafe {
            if let Ok(p) = self.web.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile2>()) {
                let kinds = COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE;
                let _ = p.ClearBrowsingData(kinds, &ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(()))));
            }
        }
    }
    pub fn print(&self) {
        if let Ok(w) = self.web.cast::<ICoreWebView2_16>() {
            let _ = unsafe { w.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER) };
        }
    }
    /// Samakan ekstensi yang dimuat mesin dengan daftar (id, folder, nyala, dihapus).
    /// Ekstensi yang tidak ada di daftar tidak disentuh: itu bawaan mesin.
    pub fn sync_exts(&self, want: Vec<(String, PathBuf, bool, bool)>) {
        let Ok(p) = self.web.cast::<ICoreWebView2_13>().and_then(|w| unsafe { w.Profile() }).and_then(|p| p.cast::<ICoreWebView2Profile7>()) else {
            return;
        };
        let q = p.clone();
        let done = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |hr, list| {
            hr?;
            let Some(list) = list else { return Ok(()) };
            let mut n = 0;
            unsafe { list.Count(&mut n)? };
            let have: Vec<_> = (0..n).filter_map(|i| unsafe { list.GetValueAtIndex(i) }.ok()).map(|e| (read(|p| unsafe { e.Id(p) }), e)).collect();
            for (id, dir, on, gone) in want {
                let old = have.iter().find(|h| h.0 == id).map(|h| h.1.clone());
                match (old, gone) {
                    (Some(e), true) => {
                        let done = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |hr| {
                            if hr.is_ok() {
                                post(Ev::Ext(ExtEv::Gone(id)));
                            }
                            Ok(())
                        }));
                        let _ = unsafe { e.Remove(&done) };
                    }
                    (None, true) => post(Ev::Ext(ExtEv::Gone(id))),
                    (Some(e), false) => {
                        if flag(|p| unsafe { e.IsEnabled(p) }) != on {
                            let _ = unsafe { e.Enable(on, &BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(())))) };
                        }
                    }
                    (None, false) => {
                        let key = id.clone();
                        let done = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |hr, e| {
                            let r = hr.and_then(|_| e.ok_or_else(|| E_POINTER.into())).map(|e| {
                                let real = read(|p| unsafe { e.Id(p) });
                                if !on {
                                    let _ = unsafe { e.Enable(false, &BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(())))) };
                                }
                                (if real.is_empty() { id.clone() } else { real }, on)
                            });
                            post(Ev::Ext(ExtEv::Added(id, r)));
                            Ok(())
                        }));
                        if let Err(e) = unsafe { q.AddBrowserExtension(&HSTRING::from(dir.as_path()), &done) } {
                            post(Ev::Ext(ExtEv::Added(key, Err(e))));
                        }
                    }
                }
            }
            Ok(())
        }));
        let _ = unsafe { p.GetBrowserExtensions(&done) };
    }

    /// Lepas lalu muat ulang satu ekstensi dari foldernya (mode pengembang).
    pub fn reload_ext(&self, id: String, dir: PathBuf, on: bool) {
        let Ok(p) = self.web.cast::<ICoreWebView2_13>().and_then(|w| unsafe { w.Profile() }).and_then(|p| p.cast::<ICoreWebView2Profile7>()) else {
            return;
        };
        let q = p.clone();
        let done = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |hr, list| {
            hr?;
            let add = move |q: ICoreWebView2Profile7, id: String, dir: PathBuf, on: bool| {
                let key = id.clone();
                let done = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |hr, e| {
                    let r = hr.and_then(|_| e.ok_or_else(|| E_POINTER.into())).map(|e| {
                        let real = read(|p| unsafe { e.Id(p) });
                        if !on {
                            let _ = unsafe { e.Enable(false, &BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(())))) };
                        }
                        (if real.is_empty() { id.clone() } else { real }, false)
                    });
                    post(Ev::Ext(ExtEv::Added(id, r)));
                    Ok(())
                }));
                if let Err(e) = unsafe { q.AddBrowserExtension(&HSTRING::from(dir.as_path()), &done) } {
                    post(Ev::Ext(ExtEv::Added(key, Err(e))));
                }
            };
            let mut found = None;
            if let Some(list) = list {
                let mut n = 0;
                unsafe { list.Count(&mut n)? };
                for i in 0..n {
                    if let Ok(e) = unsafe { list.GetValueAtIndex(i) } {
                        if read(|p| unsafe { e.Id(p) }) == id {
                            found = Some(e);
                            break;
                        }
                    }
                }
            }
            if let Some(e) = found {
                let q2 = q.clone();
                let id2 = id.clone();
                let dir2 = dir.clone();
                let rem = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                    add(q2, id2, dir2, on);
                    Ok(())
                }));
                let _ = unsafe { e.Remove(&rem) };
            } else {
                add(q, id, dir, on);
            }
            Ok(())
        }));
        let _ = unsafe { p.GetBrowserExtensions(&done) };
    }
    /// Ukur isi halaman ekstensi setelah `wait` milidetik.
    pub fn measure(&self, wait: u32) {
        let js = format!(
            "new Promise(r=>setTimeout(()=>{{const b=document.body,s=getComputedStyle(b),n=x=>parseFloat(x)||0;\
             r([Math.ceil(Math.max(b.offsetWidth,b.scrollWidth)+n(s.marginLeft)+n(s.marginRight)),\
             Math.ceil(Math.max(b.offsetHeight,b.scrollHeight)+n(s.marginTop)+n(s.marginBottom))])}},{wait}))"
        );
        let ask = serde_json::json!({ "expression": js, "awaitPromise": true, "returnByValue": true });
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, r| {
            let v: serde_json::Value = serde_json::from_str(&r).unwrap_or_default();
            let v = &v["result"]["value"];
            if let (Some(w), Some(h)) = (v[0].as_i64(), v[1].as_i64()) {
                post(Ev::Ext(ExtEv::Size(w as i32, h as i32)));
            }
            Ok(())
        }));
        let _ = unsafe { self.web.CallDevToolsProtocolMethod(windows::core::w!("Runtime.evaluate"), &HSTRING::from(ask.to_string()), &done) };
    }
    /// Pindahkan video di halaman ke jendela kecil yang selalu di atas, atau kembalikan.
    pub fn pip(&self, id: u64) {
        let ask = serde_json::json!({ "expression": PIP_JS, "userGesture": true, "awaitPromise": true, "returnByValue": true });
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, r| {
            let v: serde_json::Value = serde_json::from_str(&r).unwrap_or_default();
            post(Ev::Pip(id, v["result"]["value"].as_str() == Some("on"), v["result"]["value"].as_str() == Some("off")));
            Ok(())
        }));
        let _ = unsafe { self.web.CallDevToolsProtocolMethod(windows::core::w!("Runtime.evaluate"), &HSTRING::from(ask.to_string()), &done) };
    }
    /// Mode Baca: menyederhanakan halaman jadi kolom artikel yang bersih, atau mengembalikannya.
    pub fn reader(&self, dark: bool) {
        let js = READER_JS.replace("__DARK__", if dark { "1" } else { "0" });
        let ask = serde_json::json!({ "expression": js, "userGesture": true, "returnByValue": true });
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe { self.web.CallDevToolsProtocolMethod(windows::core::w!("Runtime.evaluate"), &HSTRING::from(ask.to_string()), &done) };
    }
    /// Mode gelap paksa per situs: membalik warna halaman terang dengan tetap menjaga foto/video alami.
    pub fn set_force_dark(&self, on: bool) {
        let js = if on { FORCE_DARK_ON_JS } else { FORCE_DARK_OFF_JS };
        let ask = serde_json::json!({ "expression": js });
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe { self.web.CallDevToolsProtocolMethod(windows::core::w!("Runtime.evaluate"), &HSTRING::from(ask.to_string()), &done) };
    }
    /// Terjemahkan teks terlihat di halaman (Alt+T) atau kembalikan ke teks asli bila sudah aktif.
    pub fn translate(&self, target_lang: &str) {
        let js = translate_script(target_lang);
        let ask = serde_json::json!({ "expression": js, "userGesture": true, "returnByValue": true });
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe { self.web.CallDevToolsProtocolMethod(windows::core::w!("Runtime.evaluate"), &HSTRING::from(ask.to_string()), &done) };
    }
    /// Cari teks di halaman: pakai API native `ICoreWebView2Find`, jatuh ke `window.find` bila runtime lama.
    pub fn find_start(&self, id: u64, term: &str, match_case: bool) {
        if term.is_empty() {
            self.find_stop();
            post(Ev::FindCount(id, 0, 0));
            return;
        }
        unsafe {
            if let (Ok(find), Ok(env15)) = (
                self.web.cast::<ICoreWebView2_28>().and_then(|w| w.Find()),
                self.env.cast::<ICoreWebView2Environment15>(),
            ) {
                if let Ok(opts) = env15.CreateFindOptions() {
                    let _ = opts.SetFindTerm(&HSTRING::from(term));
                    let _ = opts.SetIsCaseSensitive(match_case);
                    let _ = opts.SetShouldHighlightAllMatches(true);
                    let _ = opts.SetSuppressDefaultFindDialog(true);
                    let f = find.clone();
                    let done = FindStartCompletedHandler::create(Box::new(move |_| {
                        let (mut idx, mut cnt) = (0, 0);
                        let _ = f.ActiveMatchIndex(&mut idx);
                        let _ = f.MatchCount(&mut cnt);
                        post(Ev::FindCount(id, idx, cnt));
                        Ok(())
                    }));
                    if find.Start(&opts, &done).is_ok() {
                        return;
                    }
                }
            }
        }
        self.find_js(id, term, match_case, false);
    }

    pub fn find_next(&self, id: u64, term: &str, match_case: bool, backward: bool) {
        if term.is_empty() {
            return;
        }
        unsafe {
            if let Ok(find) = self.web.cast::<ICoreWebView2_28>().and_then(|w| w.Find()) {
                let ok = if backward { find.FindPrevious() } else { find.FindNext() }.is_ok();
                if ok {
                    let (mut idx, mut cnt) = (0, 0);
                    let _ = find.ActiveMatchIndex(&mut idx);
                    let _ = find.MatchCount(&mut cnt);
                    post(Ev::FindCount(id, idx, cnt));
                    return;
                }
            }
        }
        self.find_js(id, term, match_case, backward);
    }

    pub fn find_stop(&self) {
        unsafe {
            if let Ok(find) = self.web.cast::<ICoreWebView2_28>().and_then(|w| w.Find()) {
                let _ = find.Stop();
                return;
            }
            let _ = self.web.ExecuteScript(windows::core::w!("window.getSelection?.()?.removeAllRanges?.()"), None);
        }
    }

    fn find_js(&self, id: u64, term: &str, match_case: bool, backward: bool) {
        let q = serde_json::to_string(term).unwrap_or_else(|_| "\"\"".into());
        let js = format!("window.find({q},{match_case},{backward},true,false,false,false)?1:0");
        let ask = serde_json::json!({ "expression": js, "returnByValue": true });
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, r| {
            let v: serde_json::Value = serde_json::from_str(&r).unwrap_or_default();
            let hit = v["result"]["value"].as_i64().unwrap_or(0) as i32;
            post(Ev::FindCount(id, hit, hit));
            Ok(())
        }));
        let _ = unsafe { self.web.CallDevToolsProtocolMethod(windows::core::w!("Runtime.evaluate"), &HSTRING::from(ask.to_string()), &done) };
    }

    pub fn zoom_now(&self) -> f64 {
        let mut z = 1.0;
        let _ = unsafe { self.ctl.ZoomFactor(&mut z) };
        z
    }
    pub fn set_zoom(&self, z: f64) -> f64 {
        let z = ((z.clamp(0.3, 4.0)) * 100.0).round() / 100.0;
        let _ = unsafe { self.ctl.SetZoomFactor(z) };
        z
    }
    pub fn zoom(&self, step: f64) -> f64 {
        let now = self.zoom_now();
        let next = if step == 0.0 { 1.0 } else { now + step };
        self.set_zoom(next)
    }
    /// Buka jendela DevTools bawaan WebView2 untuk halaman aktif (`F12` / `Ctrl+Shift+I`).
    pub fn devtools(&self) {
        let _ = unsafe { self.web.OpenDevToolsWindow() };
    }
    /// Pindai elemen `<video>` / `<audio>` langsung di DOM (satu kali, tanpa timer latar).
    pub fn scan_media(&self, id: u64) {
        let ask = serde_json::json!({ "expression": MEDIA_SCAN_JS, "returnByValue": true });
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, r| {
            let v: serde_json::Value = serde_json::from_str(&r).unwrap_or_default();
            if let Some(arr) = v["result"]["value"].as_array() {
                for item in arr {
                    if let Some(u) = item.as_str() {
                        if let Some(m) = crate::idm::classify_media(u, "", "", "") {
                            post(Ev::MediaFound(id, m));
                        }
                    }
                }
            }
            Ok(())
        }));
        let _ = unsafe { self.web.CallDevToolsProtocolMethod(windows::core::w!("Runtime.evaluate"), &HSTRING::from(ask.to_string()), &done) };
    }

    /// Ambil cookie halaman untuk tautan media lalu mulai Unduhan Turbo dengan referer asli.
    pub fn download_with_cookies(&self, url: String, suggested: Option<String>) {
        let referer = self.source();
        unsafe {
            if let Ok(cm) = self.web.cast::<ICoreWebView2_2>().and_then(|w2| w2.CookieManager()) {
                let u2 = url.clone();
                let r2 = referer.clone();
                let s2 = suggested.clone();
                let h = GetCookiesCompletedHandler::create(Box::new(move |hr, list| {
                    let cookie = if hr.is_ok() {
                        list.as_ref().map(|l| read_cookie_list(l)).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    post(Ev::DlAddUrl(u2.clone(), cookie, r2.clone(), s2.clone()));
                    Ok(())
                }));
                if cm.GetCookies(&HSTRING::from(&url), &h).is_err() {
                    post(Ev::DlAddUrl(url, String::new(), referer, suggested));
                }
            } else {
                post(Ev::DlAddUrl(url, String::new(), referer, suggested));
            }
        }
    }

    /// Simpan tangkapan layar viewport halaman aktif sebagai berkas PNG.
    pub fn capture_png(&self, path: PathBuf) {
        // STGM_CREATE (0x1000) | STGM_WRITE (0x1) | STGM_SHARE_DENY_NONE (0x40)
        const MODE: u32 = 0x0000_1000 | 0x0000_0001 | 0x0000_0040;
        unsafe {
            let Ok(stream) = SHCreateStreamOnFileEx(&HSTRING::from(path.as_os_str()), MODE, 0, true, None) else {
                post(Ev::ShotSaved(path, false));
                return;
            };
            let p_done = path.clone();
            let s_done = stream.clone();
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |hr| {
                let _ = s_done.Commit(STGC_DEFAULT);
                drop(s_done);
                post(Ev::ShotSaved(p_done.clone(), hr.is_ok()));
                Ok(())
            }));
            if self.web.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler).is_err() {
                post(Ev::ShotSaved(path, false));
            }
        }
    }

    /// Tangkap tampilan halaman aktif langsung di RAM (`SHCreateMemStream`, tanpa menulis ke `%TEMP%`)
    /// lalu salin sebagai gambar (`CF_BITMAP`) ke papan klip Windows.
    pub fn capture_clipboard(&self) {
        unsafe {
            let Some(stream) = SHCreateMemStream(None) else {
                post(Ev::ShotCopied(false));
                return;
            };
            let s_done = stream.clone();
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |hr| {
                let mut ok = false;
                if hr.is_ok() && s_done.Seek(0, STREAM_SEEK_SET, None).is_ok() {
                    ok = Image::from_stream(&s_done)
                        .and_then(|img| img.to_hbitmap())
                        .is_some_and(|hb| crate::shell::copy_bitmap(crate::app::MAIN.get(), hb));
                }
                drop(s_done);
                post(Ev::ShotCopied(ok));
                Ok(())
            }));
            if self.web.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler).is_err() {
                post(Ev::ShotCopied(false));
            }
        }
    }

    /// Tangkap tangkapan layar penuh (seluruh tinggi halaman) via CDP `Page.captureScreenshot`.
    pub fn capture_full_page(&self, path: PathBuf) {
        let ask = serde_json::json!({
            "format": "png",
            "captureBeyondViewport": true,
            "fromSurface": true,
        });
        let p_done = path.clone();
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, r| {
            let ok = hr.is_ok()
                && serde_json::from_str::<serde_json::Value>(&r)
                    .ok()
                    .and_then(|v| v["data"].as_str().map(decode_b64))
                    .is_some_and(|bytes| !bytes.is_empty() && std::fs::write(&p_done, bytes).is_ok());
            post(Ev::ShotSaved(p_done.clone(), ok));
            Ok(())
        }));
        let _ = unsafe {
            self.web.CallDevToolsProtocolMethod(
                windows::core::w!("Page.captureScreenshot"),
                &HSTRING::from(ask.to_string()),
                &done,
            )
        };
    }
}

fn decode_b64(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        buf = (buf << 6) | val as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    out
}

/// Video yang sedang diputar didahulukan, lalu yang paling besar. Bingkai dari situs lain tidak terjangkau.
const READER_JS: &str = r#"(()=>{try{const ID='__madify_reader__';
const old=document.getElementById(ID);
if(old){old.remove();document.documentElement.style.overflow='';return 'off';}
const score=e=>{let n=0;for(const p of e.querySelectorAll('p')){const t=(p.innerText||'').trim();if(t.length>20)n+=t.length;}return n;};
let best=document.querySelector('article')||document.querySelector('main');
if(!best||score(best)<400){let b=null,s=0;for(const e of document.querySelectorAll('article,main,section,div')){const v=score(e);if(v>s){s=v;b=e;}}if(b&&s>=400)best=b;}
if(!best||score(best)<200)return 'none';
const title=(document.querySelector('h1')||{}).innerText||document.title||'';
const art=best.cloneNode(true);
art.querySelectorAll('script,style,noscript,iframe,object,embed,template,svg,math,base,meta,link,form,button,input,nav,aside,footer,header,[role=navigation],[aria-hidden=true]').forEach(x=>x.remove());
const badUrl=v=>{const s=(v||'').replace(/[\u0000-\u0020]+/g,'').toLowerCase();return s.startsWith('javascript:')||s.startsWith('vbscript:')||(s.startsWith('data:')&&!s.startsWith('data:image/'));};
const badSrcset=v=>String(v||'').split(',').some(p=>badUrl(p));
art.querySelectorAll('*').forEach(e=>{
 for(const a of [...e.attributes]){
  const n=a.name.toLowerCase();
  if(n.startsWith('on')||n==='srcdoc'||n==='style'||n==='class'||n==='width'||n==='height'||((n==='href'||n==='src'||n==='xlink:href'||n==='formaction'||n==='action'||n==='data'||n==='poster'||n==='background')&&badUrl(a.value))||(n==='srcset'&&badSrcset(a.value)))e.removeAttribute(a.name);
 }
 e.style.maxWidth='100%';
});
const dark=__DARK__;const bg=dark?'#15110f':'#faf7f2',fg=dark?'#e8e3dc':'#20242c',lk=dark?'#ff9a5a':'#c23a2b';
const wrap=document.createElement('div');wrap.id=ID;
wrap.setAttribute('style',`position:fixed;inset:0;z-index:2147483647;overflow:auto;background:${bg};color:${fg};`);
const col=document.createElement('div');
col.setAttribute('style','max-width:720px;margin:0 auto;padding:64px 24px 120px;font:19px/1.7 Georgia,\'Times New Roman\',serif;');
const h=document.createElement('h1');h.textContent=title;h.setAttribute('style',`font:700 34px/1.25 Georgia,serif;margin:0 0 28px;color:${fg};`);
col.appendChild(h);
const body=document.createElement('div');
while(art.firstChild)body.appendChild(art.firstChild);
body.querySelectorAll('img').forEach(i=>i.setAttribute('style','max-width:100%;height:auto;border-radius:8px;margin:16px 0;display:block;'));
body.querySelectorAll('a').forEach(a=>a.style.color=lk);
col.appendChild(body);wrap.appendChild(col);
document.documentElement.style.overflow='hidden';document.body.appendChild(wrap);
wrap.tabIndex=-1;wrap.focus();
wrap.addEventListener('keydown',e=>{if(e.key==='Escape'){wrap.remove();document.documentElement.style.overflow='';}});
return 'on';}catch(e){return String(e);}})()"#;

const FORCE_DARK_ON_JS: &str = r#"(()=>{try{const ID='__madify_dark__';if(document.getElementById(ID))return;const s=document.createElement('style');s.id=ID;s.textContent='html{filter:invert(0.92) hue-rotate(180deg)!important;background:#111!important;color-scheme:dark!important}img,video,picture,canvas,iframe,svg,[style*="background-image"]{filter:invert(1) hue-rotate(180deg)!important}img img,video video{filter:none!important}';(document.head||document.documentElement).appendChild(s);}catch{}})()"#;

const FORCE_DARK_OFF_JS: &str = r#"(()=>{try{const s=document.getElementById('__madify_dark__');if(s)s.remove();}catch{}})()"#;

/// Susun skrip penerjemah halaman dengan validasi & escaping `target_lang` yang aman.
pub(crate) fn translate_script(target_lang: &str) -> String {
    let t = target_lang.trim();
    let safe = if !t.is_empty() && t.len() <= 16 && t.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-') {
        t
    } else {
        "id"
    };
    let quoted = serde_json::to_string(safe).unwrap_or_else(|_| "\"id\"".into());
    TRANSLATE_JS.replace("__TL__", &quoted)
}

const TRANSLATE_JS: &str = r#"(()=>{try{
const PID='__madify_tr_pill__';
const tl=__TL__;
const restore=()=>{
  const orig=window.__madify_tr_orig||[];
  for(let i=0;i<orig.length;i++){try{orig[i][0].nodeValue=orig[i][1];}catch{}}
  window.__madify_tr_orig=[];
  window.__madify_tr_on=false;
  const p=document.getElementById(PID);
  if(p)p.remove();
};
if(window.__madify_tr_on){restore();return 'off';}
window.__madify_tr_on=true;
const SKIP={SCRIPT:1,STYLE:1,CODE:1,PRE:1,TEXTAREA:1,INPUT:1,NOSCRIPT:1,SVG:1,MATH:1,SELECT:1,OPTION:1};
const nodes=[];
const w=document.createTreeWalker(document.body||document.documentElement,NodeFilter.SHOW_TEXT,null);
let n;
while((n=w.nextNode())){
  const el=n.parentElement;
  if(!el||SKIP[el.tagName]||el.isContentEditable)continue;
  if(el.closest&&el.closest('script,style,code,pre,textarea,input,noscript,svg,#'+PID))continue;
  const raw=n.nodeValue||'';
  const core=raw.trim();
  if(!core||core.length<2)continue;
  let cs;
  try{cs=getComputedStyle(el);}catch{cs=null;}
  if(cs&&(cs.display==='none'||cs.visibility==='hidden'||cs.opacity==='0'))continue;
  const lead=(raw.match(/^\s*/)||[''])[0];
  const trail=(raw.match(/\s*$/)||[''])[0];
  nodes.push({node:n,raw,core,lead,trail});
}
if(!nodes.length){window.__madify_tr_on=false;return 'empty';}
const batches=[];
let cur=[],len=0;
for(const it of nodes){
  const q=it.core.replace(/\r?\n+/g,' ');
  if(cur.length&&len+q.length+1>1400){batches.push(cur);cur=[];len=0;}
  cur.push({node:it.node,raw:it.raw,q,lead:it.lead,trail:it.trail});
  len+=q.length+1;
}
if(cur.length)batches.push(cur);
const showPill=()=>{
  let p=document.getElementById(PID);
  if(!p){
    p=document.createElement('div');
    p.id=PID;
    p.setAttribute('style','position:fixed;right:14px;bottom:14px;z-index:2147483647;background:rgba(20,22,28,0.92);color:#f3f4f6;border:1px solid rgba(255,255,255,0.16);border-radius:999px;padding:7px 14px;font:500 12.5px/1.3 system-ui,-apple-system,sans-serif;box-shadow:0 8px 24px rgba(0,0,0,0.35);cursor:pointer;backdrop-filter:blur(8px);user-select:none;');
    p.addEventListener('click',restore);
    (document.body||document.documentElement).appendChild(p);
  }
  p.textContent='Diterjemahkan ('+tl.toUpperCase()+') \u00b7 Alt+T untuk asli';
};
window.__madify_tr_orig=[];
const run=async()=>{
  let done=0;
  for(let i=0;i<batches.length;i++){
    if(!window.__madify_tr_on)return 'off';
    const b=batches[i];
    const joined=b.map(x=>x.q).join('\n');
    try{
      const url='https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl='+encodeURIComponent(tl)+'&dt=t&q='+encodeURIComponent(joined);
      const r=await fetch(url);
      if(!r.ok)throw new Error('HTTP '+r.status);
      const d=await r.json();
      const out=(d&&Array.isArray(d[0]))?d[0].map(x=>(x&&x[0])||'').join(''):'';
      if(!out)throw new Error('empty');
      const parts=out.split('\n');
      if(parts.length===b.length){
        for(let k=0;k<b.length;k++){
          window.__madify_tr_orig.push([b[k].node,b[k].raw]);
          b[k].node.nodeValue=b[k].lead+parts[k]+b[k].trail;
          done++;
        }
      }else if(b.length===1){
        window.__madify_tr_orig.push([b[0].node,b[0].raw]);
        b[0].node.nodeValue=b[0].lead+out+b[0].trail;
        done++;
      }
      if(i===0&&done>0)showPill();
    }catch(err){
      if(i===0){
        window.__madify_tr_on=false;
        location.href='https://translate.google.com/translate?sl=auto&tl='+encodeURIComponent(tl)+'&u='+encodeURIComponent(location.href);
        return 'fallback';
      }
      break;
    }
  }
  if(done>0&&window.__madify_tr_on)showPill();
  return 'on';
};
return run();
}catch(e){window.__madify_tr_on=false;return String(e);}})()"#;

const MEDIA_SCAN_JS: &str = r#"(()=>{try{const out=new Set();const add=u=>{if(u&&/^https?:\/\//i.test(u)&&!/\/s\/search\/audio\//i.test(u))out.add(u);};const walk=d=>{for(const v of d.querySelectorAll('video,audio')){if(v.duration&&isFinite(v.duration)&&v.duration<8)continue;add(v.currentSrc);add(v.src);for(const s of v.querySelectorAll('source'))add(s.src);}for(const f of d.querySelectorAll('iframe')){try{if(f.contentDocument)walk(f.contentDocument);}catch{}}};walk(document);const sd=window.ytInitialPlayerResponse&&window.ytInitialPlayerResponse.streamingData;if(sd){for(const f of (sd.formats||[]).concat(sd.adaptiveFormats||[])){if(f&&typeof f.url==='string')add(f.url);}}return [...out].slice(0,12);}catch{return [];}})()"#;

const PIP_JS: &str = r#"(async()=>{const all=[];const walk=d=>{all.push(...d.querySelectorAll('video'));
for(const f of d.querySelectorAll('iframe')){try{if(f.contentDocument)walk(f.contentDocument)}catch{}}};walk(document);
const on=all.map(v=>v.ownerDocument).find(d=>d.pictureInPictureElement);
if(on){await on.exitPictureInPicture();return 'off'}
const size=v=>v.clientWidth*v.clientHeight;
const v=all.filter(v=>v.readyState>0).sort((a,b)=>(a.paused-b.paused)||size(b)-size(a))[0];
if(!v)return 'none';v.disablePictureInPicture=false;
try{await v.requestPictureInPicture();return 'on'}catch(e){return String(e)}})()"#;

/// Pemblokir iklan sisi halaman, gaya Brave: sembunyikan unit iklan umum di SEMUA situs, dan di
/// YouTube buang iklan video dari respons player API (adPlacements/adSlots/playerAds) sebelum
/// pemutar membacanya, lalu lewati sisa iklan yang sempat muncul. Iklan audio Spotify tidak bisa
/// dihapus dari sini karena bercampur dengan lagu di saluran yang sama; slot iklannya disembunyikan.
const ADCLEAN: &str = r#"(()=>{try{
if(window.__mad_ad_on)return;
window.__mad_ad_on=1;
var _iv=0,_ob=null,_dm=null,_mnt=null,_wasMuted=null;
var h=location.hostname,yt=/(^|\.)youtube(-nocookie)?\.com$/.test(h),sp=/(^|\.)spotify\.com$/.test(h);
var major=/(^|\.)(youtube(-nocookie)?|google|github|canva|figma|notion|whatsapp|spotify|microsoft|live|office|x|twitter|telegram|discord|reddit|instagram|facebook|tiktok)\.com$|\.(so|id|org|gov|edu)$|^localhost$/.test(h);
// Lacak apakah klik terakhir pengguna benar-benar mengenai tautan <a> asli yang terlihat (bukan klik video/area kosong yang dibajak skrip pop-under).
var _tap={ts:0,link:false,href:""};
var _safeAuth=/oauth|login|signin|sign-in|auth|accounts\.|checkout|payment|stripe\.com|paypal\.com|midtrans|xendit|dana\.id|gopay|qris/i;
var _xOrigin=function(u){
 if(!u)return true;
 var s=String(u).trim();
 if(!s||s==="about:blank"||/^javascript:/i.test(s))return true;
 try{
  var p=new URL(s,location.href);
  if(p.origin===location.origin)return false;
  var cur=location.hostname.split(".").slice(-2).join(".");
  var dst=p.hostname.split(".").slice(-2).join(".");
  return cur!==dst;
 }catch(e){return false;}
};
var _visLink=function(el){
 try{
  var a=el&&el.closest?el.closest("a[href]"):null;
  if(!a)return null;
  var st=getComputedStyle(a);
  if(st.display==="none"||st.visibility==="hidden"||parseFloat(st.opacity)<0.08)return null;
  var r=a.getBoundingClientRect();
  var vw=window.innerWidth||1,vh=window.innerHeight||1;
  // Tolak jebakan <a style="position:fixed;inset:0"> transparan yang menutupi layar/video
  if(st.position==="fixed"&&r.width>=vw*0.45&&r.height>=vh*0.45)return null;
  return a;
 }catch(e){return null;}
};
var _recTap=function(ev){
 try{
  if(!ev.isTrusted||!window.__mad_ad_on)return;
  var now=Date.now();
  var rawA=ev.target&&ev.target.closest?ev.target.closest("a[href]"):null;
  if(rawA){
   var rs=getComputedStyle(rawA),rr=rawA.getBoundingClientRect();
   var vw=window.innerWidth||1,vh=window.innerHeight||1;
   var posAbs=rs.position==="fixed"||rs.position==="absolute";
   var emptyA=!(rawA.innerText||"").trim()&&!rawA.querySelector("img,svg,video,picture,canvas");
   if(posAbs&&emptyA&&rr.width>=vw*0.35&&rr.height>=vh*0.35&&_xOrigin(rawA.href)){
    ev.preventDefault();ev.stopImmediatePropagation();
    rawA.style.setProperty("pointer-events","none","important");
    rawA.remove();
    _tap={ts:now,link:false,href:""};
    return;
   }
  }
  if(ev.type!=="pointerdown"&&(now-_tap.ts)<60)return;
  var a=_visLink(ev.target);
  _tap={ts:now,link:!!a,href:a?(a.href||""):""};
 }catch(e){}
};
var _restores=[];
if(!major&&!yt&&!sp){
 try{
  window.addEventListener("pointerdown",_recTap,true);
  window.addEventListener("click",_recTap,true);
  _restores.push(function(){window.removeEventListener("pointerdown",_recTap,true);window.removeEventListener("click",_recTap,true);});
 }catch(e){}
}
var _shouldBlockPop=function(u){
 if(!window.__mad_ad_on)return false;
 var s=typeof u==="string"?u:"";
 if(POP.test(s))return true;
 if(major||yt||sp)return false;
 if(!_xOrigin(s)||_safeAuth.test(s))return false;
 // Jika pengguna baru saja klik video/area kosong (bukan tautan <a> terlihat), blokir pop-under lintas domain / about:blank
 var recent=(Date.now()-_tap.ts)<1500;
 if(!recent||!_tap.link)return true;
 return false;
};
// Anti-popunder & In-Page Push: blokir window.open, detached <a>.click(), dan <form target=_blank>.submit() pembajak klik.
var POP=/popads|popcash|adsterra|monetag|exoclick|hilltopads|propellerads|clickadu|clickadilla|galaksion|juicyads|trafficjunky|trafficstars|admaven|revenuehits|adcash|highcpmgate|highperformanceformat|profitablecpmrate|topcreativeformat|alwingulla|realsrv|magsrv|tsyndicate|rollerads|dolohen|onmarshtompor|\/afu\.php|\/ntfc\.php|\/popunder|popunder=|inpagepush/i;
try{
 var WO=window.open;
 window.open=function(u){
  try{
   if(_shouldBlockPop(u)){
    var fake={closed:true,focus:function(){},blur:function(){},close:function(){},postMessage:function(){}};
    try{Object.defineProperty(fake,"location",{get:function(){return {href:""};},set:function(){}});}catch(e){}
    return fake;
   }
  }catch(e){}
  return WO.apply(this,arguments);
 };
 _restores.push(function(){window.open=WO;});
}catch(e){}
if(!major&&!yt&&!sp){
 try{
  var AC=HTMLAnchorElement.prototype.click;
  HTMLAnchorElement.prototype.click=function(){
   try{
    if(window.__mad_ad_on&&!this.hasAttribute("download")){
     var tgt=(this.target||"").toLowerCase();
     var u=this.href||"";
     if((!this.isConnected||tgt==="_blank")&&_shouldBlockPop(u))return;
    }
   }catch(e){}
   return AC.apply(this,arguments);
  };
  _restores.push(function(){HTMLAnchorElement.prototype.click=AC;});
 }catch(e){}
 try{
  var FS=HTMLFormElement.prototype.submit;
  HTMLFormElement.prototype.submit=function(){
   try{
    if(window.__mad_ad_on){
     var tgt=(this.target||"").toLowerCase();
     var u=this.action||"";
     if((!this.isConnected&&tgt==="_blank")&&_shouldBlockPop(u))return;
    }
   }catch(e){}
   return FS.apply(this,arguments);
  };
  _restores.push(function(){HTMLFormElement.prototype.submit=FS;});
 }catch(e){}
}
// Lacak Shadow DOM yang disisipkan skrip iklan (termasuk custom tag ber-hyphen seperti wpadmngr)
// serta cegat penyisipan <script> iklan DGA/wpadmngr sebelum sempat dieksekusi.
var _shHosts=new Set();
if(!major&&!yt&&!sp){
 try{
  var AS=Element.prototype.attachShadow;
  Element.prototype.attachShadow=function(init){
   var sr=AS.apply(this,arguments);
   try{if(window.__mad_ad_on)_shHosts.add(this);}catch(e){}
   return sr;
  };
  _restores.push(function(){Element.prototype.attachShadow=AS;_shHosts.clear();});
 }catch(e){}
 try{
  var _badScript=function(n){
   if(!n||n.nodeType!==1||n.tagName!=="SCRIPT")return false;
   if(n.hasAttribute&&n.hasAttribute("data-admpid"))return true;
   var src=(n.getAttribute&&n.getAttribute("src"))||n.src||"";
   if(!src)return false;
   if(/wpadmngr\.com|samletfalco\.com|\/static\/admanager\.js|https?:\/\/[0-9a-f]{10}\.[0-9a-f]{10}\.[a-z]{2,}\/[0-9a-f]{32}(\.js)?/i.test(src))return true;
   if(_xOrigin(src)&&/\/[A-Za-z0-9]{12,24}\/\d{4,8}(\?.*)?$/.test(src))return true;
   return false;
  };
  var _AC=Node.prototype.appendChild,_IB=Node.prototype.insertBefore;
  Node.prototype.appendChild=function(n){if(window.__mad_ad_on&&_badScript(n))return n;return _AC.apply(this,arguments);};
  Node.prototype.insertBefore=function(n,r){if(window.__mad_ad_on&&_badScript(n))return n;return _IB.apply(this,arguments);};
  _restores.push(function(){Node.prototype.appendChild=_AC;Node.prototype.insertBefore=_IB;});
 }catch(e){}
}
if(yt){
 var scrub=function(o){if(!o||typeof o!=="object")return o;delete o.adPlacements;delete o.adSlots;delete o.playerAds;delete o.adBreakHeartbeatParams;delete o.adBreakParams;delete o.adSafetyReason;if(o.playerResponse)scrub(o.playerResponse);return o;};
 var has=function(r){return r&&typeof r==="object"&&(r.adPlacements||r.adSlots||r.playerAds||r.adBreakParams||r.playerResponse);};
 try{var _y;Object.defineProperty(window,"ytInitialPlayerResponse",{configurable:true,get:function(){return _y;},set:function(v){try{if(window.__mad_ad_on)scrub(v);}catch(e){}_y=v;}});}catch(e){}
 try{var _d;Object.defineProperty(window,"ytInitialData",{configurable:true,get:function(){return _d;},set:function(v){try{if(window.__mad_ad_on)scrub(v);}catch(e){}_d=v;}});}catch(e){}
 try{var JP=JSON.parse;JSON.parse=function(){var r=JP.apply(this,arguments);try{if(window.__mad_ad_on&&has(r))scrub(r);}catch(e){}return r;};_restores.push(function(){JSON.parse=JP;});}catch(e){}
 try{var RJ=Response.prototype.json;Response.prototype.json=function(){return RJ.apply(this,arguments).then(function(r){try{if(window.__mad_ad_on&&has(r))scrub(r);}catch(e){}return r;});};_restores.push(function(){Response.prototype.json=RJ;});}catch(e){}
 try{var YAD=/\/(youtubei\/v1\/player\/ad_break|pagead\/|api\/stats\/ads|ptracking|get_midroll_info)/i,YF=window.fetch;window.fetch=function(u){try{var s=typeof u==="string"?u:(u&&u.url)||"";if(window.__mad_ad_on&&YAD.test(s))return Promise.resolve(new Response("{}",{status:200,headers:{"content-type":"application/json"}}));}catch(e){}return YF.apply(this,arguments);};_restores.push(function(){window.fetch=YF;});}catch(e){}
}
if(sp){
 try{var AD=/\/(ads|ad-logic|gabo-receiver-service|slots)\b/i,F=window.fetch;window.fetch=function(u){try{var s=typeof u==="string"?u:(u&&u.url)||"";if(window.__mad_ad_on&&AD.test(s))return Promise.resolve(new Response("{}",{status:200,headers:{"content-type":"application/json"}}));}catch(e){}return F.apply(this,arguments);};_restores.push(function(){window.fetch=F;});}catch(e){}
}
var css='ins.adsbygoogle,.adsbygoogle,[data-ad-client],[data-ad-slot],[id^="google_ads_"],[id^="div-gpt-ad"],[id^="gpt-"],iframe[src*="googlesyndication"],iframe[src*="doubleclick"],iframe[src*="adservice"],iframe[src*="/ads/"],.ad-banner,.ad-container,.ad-wrapper,.ad-slot,.adslot,.advertisement,[class*="sponsored-"],[id*="ScriptRoot"],.mgbox,[id^="taboola-"],.trc_related_container,.OUTBRAIN,.ob-widget,[class*="rc-wc"],.ads-floating,.floating-ads,.sticky-ads,.parallax-ad,.billboard-ad,.banner-ads,.iklan,#iklan,[id*="ads-sticky"],[class*="ads-sticky"],.fc-ab-root,.fc-dialog-overlay,#adblock-notice,.adblock-modal,.adb-overlay{display:none!important}';
if(yt)css+=' .video-ads,.ytp-ad-module,.ytp-ad-overlay-container,.ytp-ad-image-overlay,.ytp-ad-player-overlay,.ytp-ad-player-overlay-layout,ytd-ad-slot-renderer,ytd-in-feed-ad-layout-renderer,ytd-banner-promo-renderer,ytd-promoted-sparkles-web-renderer,ytd-promoted-video-renderer,ytd-display-ad-renderer,ytd-companion-slot-renderer,#masthead-ad,#player-ads,ytmusic-mealbar-promo-renderer,ytd-ad-inline-playback-meta-block,ytd-enforcement-message-view-model,yt-mealbar-promo-renderer,tp-yt-paper-dialog:has(ytd-enforcement-message-view-model){display:none!important}';
if(sp)css+=' [data-testid="ad-slot-container"],[data-testid="hpto-container"],.ad-container,[aria-label="Advertisement"]{display:none!important}';
var mount=function(){try{if(!window.__mad_ad_on)return;var root=document.head||document.documentElement;if(!root||document.getElementById("mad-ad-css"))return;var s=document.createElement("style");s.id="mad-ad-css";s.textContent=css;root.appendChild(s);}catch(e){}};
_mnt=mount;
mount();try{document.addEventListener("DOMContentLoaded",mount);}catch(e){}
if(yt){
 var _ytob=null,_ytpo=null;
 var skip=function(){try{mount();var p=document.querySelector(".html5-video-player"),v=document.querySelector("video");
  if(p&&p.classList.contains("ad-showing")){
   if(v){if(_wasMuted===null)_wasMuted=!!v.muted;v.muted=true;if(isFinite(v.duration)&&v.duration>0){try{v.currentTime=v.duration;}catch(e){}}}
   var b=document.querySelector(".ytp-ad-skip-button,.ytp-ad-skip-button-modern,.ytp-skip-ad-button,.ytp-ad-skip-button-container button");if(b)b.click();
  }else if(v&&_wasMuted!==null){try{v.muted=_wasMuted;}catch(e){}_wasMuted=null;}
  var o=document.querySelector(".ytp-ad-overlay-close-button,.ytp-ad-overlay-close-container button");if(o)o.click();
  var enf=document.querySelector("ytd-enforcement-message-view-model");
  if(enf){var dlg=enf.closest("tp-yt-paper-dialog");if(dlg)dlg.remove();document.querySelectorAll("tp-yt-iron-overlay-backdrop").forEach(function(x){x.remove();});if(v&&v.paused){try{v.play();}catch(e){}}}
 }catch(e){}};
 var hookYt=function(){try{
  if(!window.__mad_ad_on)return;
  var p=document.querySelector(".html5-video-player");
  if(p&&!_ytob){_ytob=new MutationObserver(skip);_ytob.observe(p,{attributes:true,attributeFilter:["class"]});skip();}
  var pc=document.querySelector("ytd-popup-container");
  if(pc&&!_ytpo){_ytpo=new MutationObserver(skip);_ytpo.observe(pc,{childList:true,subtree:true});}
 }catch(e){}};
 hookYt();
 _iv=setInterval(function(){if(document.hidden)return;if(!_ytob||!_ytpo)hookYt();if(document.querySelector(".ad-showing,.ytp-ad-overlay-close-button,ytd-enforcement-message-view-model"))skip();},1200);
 _ob={disconnect:function(){try{if(_ytob)_ytob.disconnect();if(_ytpo)_ytpo.disconnect();}catch(e){}_ytob=null;_ytpo=null;}};
}else{
 var sweep=function(){try{
  if(!window.__mad_ad_on)return;
  mount();
  // Buka kunci scroll bila halaman dikunci modal anti-adblock
  if(document.querySelector(".fc-ab-root,#adblock-notice,.adblock-modal,.adb-overlay")){
   if(document.body)document.body.style.overflow="auto";
   if(document.documentElement)document.documentElement.style.overflow="auto";
  }
  // Netralkan iklan In-Page Push (notif palsu pojok), Fake Alert (CANCEL/OK), Shadow DOM iklan, dan pembajak klik
  if(!major&&document.body){
   var vw=window.innerWidth||0,vh=window.innerHeight||0;
   if(vw>200&&vh>200){
    var safeEl=function(el){
     if(!el||el.nodeType!==1)return true;
     var tn=(el.tagName||"").toLowerCase();
     if(tn==="video"||tn==="audio"||tn==="nav"||tn==="header"||tn==="main"||tn==="footer"||tn==="form")return true;
     if(el.querySelector&&el.querySelector("video,audio,input,textarea,select,form,nav,header"))return true;
     return false;
    };
    var kill=function(el){
     try{
      el.style.setProperty("pointer-events","none","important");
      el.style.setProperty("display","none","important");
      el.style.setProperty("visibility","hidden","important");
      el.remove();
     }catch(e){}
    };
    var checkFixed=function(el){
     if(!el||el.nodeType!==1)return;
     if(el.id==="vv-vpn")return;
     var st=getComputedStyle(el);
     var z=parseInt(st.zIndex,10)||0;
     var isShadow=_shHosts.has(el);
     if(st.position!=="fixed"&&!isShadow)return;
     var r=el.getBoundingClientRect();
     if(r.width<=0&&r.height<=0&&!isShadow)return;
     // 0) Kotak iklan pojok (outstream video "Advertisement / View more" atau notif palsu "Messages / Reply | Like | View")
     //    diperiksa SEBELUM safeEl karena iklan outstream sering menaruh tag <video> di dalamnya!
     var nearCorner=(r.right>=vw-48||r.left<=48)&&(r.bottom>=vh-48||r.top<=48);
     if(z>=999&&r.width<=520&&r.height<=460&&nearCorner){
      var ctx=(el.innerText||"").toLowerCase().replace(/\s+/g," ").trim();
      if(/\badvertisement\b/.test(ctx)||/\bview more\b/.test(ctx)||(/\bmessages?\b/.test(ctx)&&(/\breply\b/.test(ctx)||/\bview\b/.test(ctx)||/\bwaiting\b/.test(ctx)))){
       kill(el);return;
      }
     }
     if(safeEl(el))return;
     // 1) Shadow DOM milik jaringan iklan IPP/fake alert (termasuk custom tag ber-hyphen di z-index tinggi)
     if(isShadow&&(st.position==="fixed"||z>=9999||el.parentElement===document.body||el.parentElement===document.documentElement)){
      kill(el);return;
     }
     // 2) Lapisan transparan pembajak klik (div atau <a> menutupi >=50% layar)
     if(z>=9999&&r.width>=vw*0.5&&r.height>=vh*0.5){
      var op=parseFloat(st.opacity);
      var bg=st.backgroundColor||"";
      var trans=(!isNaN(op)&&op<0.06)||bg==="transparent"||bg==="rgba(0, 0, 0, 0)";
      if(trans&&(el.tagName==="A"||el.children.length<=2)){kill(el);return;}
     }
     // 3) Iframe iklan melayang (fixed + z-index tinggi + lintas domain / about:blank)
     if(el.tagName==="IFRAME"&&z>=9999){
      var src=(el.getAttribute("src")||"").trim();
      var xdom=!src||src==="about:blank"||(src.indexOf("://")>0&&src.indexOf(location.hostname)<0);
      if(xdom){kill(el);return;}
     }
     // 4) Fake Alert (CANCEL + OK) — baik kartu kecil maupun yang dibungkus backdrop layar penuh!
     var tx=(el.innerText||"").toLowerCase().replace(/\s+/g," ").trim();
     var fakeAlert=z>=9999&&/\bcancel\b/.test(tx)&&/\bok\b/.test(tx)&&tx.length<140;
     var fakePush=z>=9999&&r.width<=520&&r.height<=460&&(/\bmessages?\b/.test(tx)||/\bnotification\b/.test(tx)||/\bwarning\b/.test(tx))&&(/\breply\b/.test(tx)||/\bview\b/.test(tx))&&tx.length<260;
     if(fakeAlert||fakePush){kill(el);return;}
     // 5) Kartu melayang z-index ekstrem (2147483647) tanpa konten video/form
     if(z>=2147480000&&r.width<vw*0.92&&r.height<vh*0.92){
      kill(el);return;
     }
    };
    var roots=[document.body,document.documentElement];
    for(var ri=0;ri<roots.length;ri++){
     var rt=roots[ri];if(!rt)continue;
     var nodes=rt.children;
     for(var i=nodes.length-1;i>=0;i--){
      var el=nodes[i];
      if(el===document.body||el===document.head)continue;
      checkFixed(el);
     }
    }
    _shHosts.forEach(function(el){if(el.isConnected)checkFixed(el);else _shHosts.delete(el);});
   }
  }
 }catch(e){}};
 var _bObs=null,_timers=[];
 var obs=function(){try{
  if(!window.__mad_ad_on||!document.documentElement)return;
  var q=false,sched=function(){if(!q){q=true;setTimeout(function(){q=false;sweep();},250);}};
  _ob=new MutationObserver(sched);
  _ob.observe(document.documentElement,{childList:true});
  var bindBody=function(){if(document.body&&!_bObs){_bObs=new MutationObserver(sched);_bObs.observe(document.body,{childList:true});}};
  bindBody();
  [300,1000,2500,5000,9000].forEach(function(ms){_timers.push(setTimeout(function(){bindBody();sweep();},ms));});
 }catch(e){}};
 if(document.documentElement){obs();}else{_dm=function(){obs();};document.addEventListener("DOMContentLoaded",_dm);}
}
window.__mad_ad_stop=function(){try{if(_iv){clearInterval(_iv);_iv=0;}if(_ob){_ob.disconnect();_ob=null;}if(typeof _bObs!=="undefined"&&_bObs){_bObs.disconnect();_bObs=null;}if(typeof _timers!=="undefined"){_timers.forEach(clearTimeout);_timers=[];}if(_dm){document.removeEventListener("DOMContentLoaded",_dm);_dm=null;}if(_mnt){document.removeEventListener("DOMContentLoaded",_mnt);_mnt=null;}for(var i=_restores.length-1;i>=0;i--){try{_restores[i]();}catch(e){}}_restores=[];window.__mad_ad_on=0;}catch(e){}};
}catch(e){}})()"#;

const BRANDS_JS: &str = r#"(()=>{const d=navigator.userAgentData,P=self.NavigatorUAData&&NavigatorUAData.prototype;
if(!d||!P||!d.brands.some(b=>/Edge/.test(b.brand)))return;
const g=Object.getOwnPropertyDescriptor(P,'brands'),h=P.getHighEntropyValues,j=P.toJSON,
f=(l,v)=>l.filter(b=>!/Edge/.test(b.brand)).concat({brand:'Velora',version:v}),
w=o=>{if(o.brands)o.brands=f(o.brands,'$MAJOR');if(o.fullVersionList)o.fullVersionList=f(o.fullVersionList,'$FULL');return o};
Object.defineProperty(P,'brands',{...g,get(){return f(g.get.call(this),'$MAJOR')}});
P.getHighEntropyValues=function(x){return h.call(this,x).then(w)};P.toJSON=function(){return w(j.call(this))}})()"#;

/// Di Chrome Web Store, Google menyodorkan spanduk "Switch to Chrome", popup promo, dan tombol
/// "Add to Chrome" ke peramban non-Chrome. Madify punya tombol "Pasang di Madify" sendiri di kotak
/// alamat, jadi semua rayuan itu disembunyikan agar halaman toko bersih dan identitas tetap Madify.
const STOREFIX: &str = r#"(()=>{try{
if(!/(^|\.)(chromewebstore\.google\.com|chrome\.google\.com)$/.test(location.hostname))return;
const BAD=['switch to chrome','get chrome','choose chrome','download chrome','install chrome','available on chrome','to add this extension','beralih ke chrome','dapatkan chrome','unduh chrome','pasang chrome','tersedia di chrome','cambiar a chrome','obtener chrome','descargar chrome','切换到 chrome','获取 chrome','下载 chrome'];
const bad=s=>{s=(s||'').toLowerCase();return BAD.some(b=>s.includes(b))};
const scrub=()=>{
  for(const d of document.querySelectorAll('[role=dialog],[role=alertdialog]')){ if(bad(d.textContent)) d.remove(); }
  for(const el of document.querySelectorAll('a,button,[role=button]')){
    const t=(el.textContent||el.getAttribute('aria-label')||'').trim();
    if(t && t.length<48 && bad(t)) el.style.display='none';
  }
  for(const el of document.querySelectorAll('[role=alert],[role=banner]')){
    const t=(el.textContent||'').trim();
    if(t && t.length<120 && bad(t)) el.style.display='none';
  }
};
const go=()=>{try{scrub()}catch(e){}};
go(); document.addEventListener('DOMContentLoaded',go);
let timer=0;
new MutationObserver(()=>{if(!timer){timer=setTimeout(()=>{timer=0;go()},150)}}).observe(document.documentElement,{childList:true,subtree:true});
}catch(e){}})()"#;

/// Nomor versi Windows seperti yang dilaporkan browser Chromium.
fn platform_version() -> &'static str {
    let mut v = windows::Win32::System::SystemInformation::OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<windows::Win32::System::SystemInformation::OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    let _ = unsafe { windows::Wdk::System::SystemServices::RtlGetVersion(&mut v) };
    match v.dwBuildNumber {
        26100.. => "19.0.0",
        22621.. => "15.0.0",
        22000.. => "14.0.0",
        _ => "10.0.0",
    }
}

pub const DL_HELD: &str = "Ditahan pemeriksaan keamanan";

pub enum DlEnd {
    Done,
    Paused,
    Stopped(&'static str),
}

pub struct DlRead {
    pub path: std::path::PathBuf,
    pub got: i64,
    pub total: i64,
    pub end: Option<DlEnd>,
}

/// Keadaan unduhan saat ini, langsung dari mesin.
pub fn dl_read(op: &ICoreWebView2DownloadOperation) -> DlRead {
    let (mut got, mut total) = (0, 0);
    let (mut st, mut why) = (COREWEBVIEW2_DOWNLOAD_STATE::default(), COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default());
    unsafe {
        let _ = op.BytesReceived(&mut got);
        let _ = op.TotalBytesToReceive(&mut total);
        let _ = op.State(&mut st);
        let _ = op.InterruptReason(&mut why);
    }
    let end = match st {
        COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS => None,
        COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => Some(DlEnd::Done),
        _ => Some(match why {
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => DlEnd::Paused,
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN => DlEnd::Stopped("Dibatalkan"),
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED => DlEnd::Stopped(DL_HELD),
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE => DlEnd::Stopped("Ruang disk tidak cukup"),
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_TIMEOUT
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_SERVER_DOWN
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CONTENT_LENGTH_MISMATCH => DlEnd::Stopped("Koneksi terputus"),
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FAILED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_BAD_CONTENT
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNAUTHORIZED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNEXPECTED_RESPONSE => DlEnd::Stopped("Server menolak unduhan ini"),
            _ => DlEnd::Stopped("Berkas gagal ditulis"),
        }),
    };
    DlRead { path: read(|p| unsafe { op.ResultFilePath(p) }).into(), got, total, end }
}

pub fn dl_url(op: &ICoreWebView2DownloadOperation) -> String {
    read(|p| unsafe { op.Uri(p) })
}

pub fn dl_can_resume(op: &ICoreWebView2DownloadOperation) -> bool {
    flag(|p| unsafe { op.CanResume(p) })
}

/// Versi WebView2 yang terpasang.
pub fn version() -> &'static str {
    static V: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    V.get_or_init(|| read(|p| unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), p) }))
}

fn private_bytes(pid: u32) -> Option<u64> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut m = PROCESS_MEMORY_COUNTERS_EX2::default();
        let n = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        m.cb = n;
        let ok = GetProcessMemoryInfo(h, &mut m as *mut _ as *mut _, n);
        let _ = CloseHandle(h);
        ok.ok()?;
        Some(m.PrivateWorkingSetSize as u64)
    }
}

pub(crate) fn format_renderer_hosts(hosts: &[String]) -> String {
    match hosts.len() {
        0 => "Mesin web: halaman".to_string(),
        1 => hosts[0].clone(),
        2 => format!("{}, {}", hosts[0], hosts[1]),
        n => format!("{}, {} (+{})", hosts[0], hosts[1], n - 2),
    }
}

/// Nama proses dan memori privatnya (angka yang sama dengan kolom Memory di Task Manager).
pub fn memory_report(env: Option<&Env>, vpn_pid: Option<u32>) -> Vec<MemRow> {
    let mut out = vec![MemRow {
        name: "Aplikasi Velora (Rust)".to_string(),
        bytes: private_bytes(std::process::id()).unwrap_or(0),
        hosts: Vec::new(),
    }];
    if let Some(pid) = vpn_pid {
        if let Some(b) = private_bytes(pid) {
            out.push(MemRow { name: "Velora VPN".to_string(), bytes: b, hosts: Vec::new() });
        }
    }
    let Some(list) = env
        .and_then(|e| e.cast::<ICoreWebView2Environment8>().ok())
        .and_then(|e| unsafe { e.GetProcessInfos().ok() })
    else {
        return out;
    };
    let mut n = 0;
    let _ = unsafe { list.Count(&mut n) };
    for i in 0..n {
        let Ok(p) = (unsafe { list.GetValueAtIndex(i) }) else { continue };
        let (mut pid, mut kind) = (0, COREWEBVIEW2_PROCESS_KIND::default());
        let _ = unsafe { p.ProcessId(&mut pid) };
        let _ = unsafe { p.Kind(&mut kind) };
        let (name, hosts) = match kind {
            COREWEBVIEW2_PROCESS_KIND_BROWSER => ("Mesin web: induk".to_string(), Vec::new()),
            COREWEBVIEW2_PROCESS_KIND_RENDERER => {
                let hs = PROC_HOSTS.with(|m| m.borrow().get(&(pid as u32)).cloned().unwrap_or_default());
                let label = format_renderer_hosts(&hs);
                (label, hs)
            }
            COREWEBVIEW2_PROCESS_KIND_GPU => ("Mesin web: grafis (GPU)".to_string(), Vec::new()),
            COREWEBVIEW2_PROCESS_KIND_UTILITY => ("Mesin web: jaringan/audio/penyimpanan".to_string(), Vec::new()),
            _ => ("Mesin web: lainnya".to_string(), Vec::new()),
        };
        if let Some(b) = private_bytes(pid as u32) {
            out.push(MemRow { name, bytes: b, hosts });
        }
    }
    out[1..].sort_by_key(|x| std::cmp::Reverse(x.bytes));
    out
}

#[cfg(test)]
mod tests {
    use super::{chromium_args, format_renderer_hosts, should_trim_renderer, translate_script};

    #[test]
    fn pangkas_hanya_renderer_menganggur() {
        let protected = vec!["www.youtube.com".to_string(), "gemini.google.com".to_string()];
        // Renderer tab aktif atau berbagi proses dengan tab aktif tidak boleh dipangkas.
        assert!(!should_trim_renderer(&["www.youtube.com".into()], &protected));
        assert!(!should_trim_renderer(&["aistudio.google.com".into(), "gemini.google.com".into()], &protected));
        // Renderer tab tidur dari situs lain aman dipangkas.
        assert!(should_trim_renderer(&["aistudio.google.com".into()], &protected));
        // Renderer cadangan tanpa frame aman dipangkas.
        assert!(should_trim_renderer(&[], &protected));
        assert_eq!(format_renderer_hosts(&[]), "Mesin web: halaman");
        assert_eq!(format_renderer_hosts(&["youtube.com".into()]), "youtube.com");
        assert_eq!(format_renderer_hosts(&["a.com".into(), "b.com".into(), "c.com".into()]), "a.com, b.com (+1)");
    }

    #[test]
    fn chromium_args_ram_cache() {
        let normal = chromium_args(false, 3, 0, 18080);
        assert!(normal.contains("--disk-cache-size=104857600"));
        assert!(normal.contains("--media-cache-size=33554432"));
        assert!(!normal.contains("--disable-gpu-shader-disk-cache"));
        assert!(normal.contains("--renderer-process-limit=3"));
        assert!(normal.contains("--gpu-program-cache-size-kb=4096"));
        assert!(!normal.contains("--force-gpu-mem-available-mb="));
        assert!(!normal.contains("--disable-gpu "));
        assert!(normal.contains("--proxy-server=http://127.0.0.1:18080"));
        assert!(normal.contains("--proxy-bypass-list=localhost;127.0.0.1;[::1]"));
        assert!(normal.contains("--force-webrtc-ip-handling-policy=disable_non_proxied_udp"));
        assert!(normal.contains("--process-per-site"));
        assert!(normal.contains("--js-flags=\"--optimize-for-size\""));
        assert!(normal.contains("--disable-features="));

        let ram = chromium_args(true, 0, 1, 0);
        assert!(ram.contains("--disk-cache-size=1"));
        assert!(ram.contains("--media-cache-size=1"));
        assert!(ram.contains("--disable-gpu-shader-disk-cache"));
        assert!(!ram.contains("--renderer-process-limit="));
        assert!(ram.contains("--disable-gpu --disable-gpu-compositing"));
        assert!(!ram.contains("--proxy-server="));
        assert!(!ram.contains("104857600"));
        assert!(ram.contains("--process-per-site"));
        assert!(ram.contains("--js-flags=\"--optimize-for-size\""));
        assert!(ram.contains("--disable-features="));

        assert!(super::is_gpu_heavy_host("www.youtube.com"));
        assert!(super::is_gpu_heavy_host("www.canva.com"));
        assert!(super::is_gpu_heavy_host("figma.com"));
        assert!(!super::is_gpu_heavy_host("gemini.google.com"));
        assert!(!super::is_gpu_heavy_host("github.com"));
    }

    #[test]
    fn translate_script_aman() {
        let en = translate_script("en");
        assert!(en.contains("const tl=\"en\";"));
        assert!(!en.contains("__TL__"));
        assert!(en.contains("translate.googleapis.com/translate_a/single"));
        assert!(en.contains("translate.google.com/translate"));
        // Karakter berbahaya atau di luar ASCII alpha/hyphen jatuh kembali ke "id".
        let bad = translate_script("en\";alert(1);//");
        assert!(bad.contains("const tl=\"id\";"));
        assert!(!bad.contains("alert(1)"));
        let empty = translate_script("   ");
        assert!(empty.contains("const tl=\"id\";"));
        let dash = translate_script("zh-CN");
        assert!(dash.contains("const tl=\"zh-CN\";"));
    }
}
