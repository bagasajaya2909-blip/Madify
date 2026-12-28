//! Velora VPN: router proxy lokal bawaan (Rust murni, ganti ON/OFF, negara & bypass situs live tanpa restart)
//! mendukung 3 mesin gratis tanpa akun:
//! - Mode Cepat Anti-Blokir: Opera/SurfEasy TLS (SG/NL/US) & Cloudflare WARP MASQUE (HTTP/3)
//! - Mode Privasi Tinggi: Tor Expert Bundle resmi (multi-negara)
//! - Proxy Kustom (HTTP / SOCKS5) + Split Tunneling (Bypass per-situs).

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::os::windows::io::AsRawSocket;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TOR_DL_API: &str = "https://aus1.torproject.org/torbrowser/update_3/release/downloads.json";
/// Pin rilis yang diaudit. Naikkan bersama hash saat mengganti mesin VPN.
const OPERA_URL: &str = "https://github.com/Alexey71/opera-proxy/releases/download/v1.33.0/opera-proxy.windows-amd64.exe";
const OPERA_SHA256: &str = "7ac851f4836b5c94e73543e48cf0032987b86ac5c63f98952a81c5a05ddcaf4e";
const USQUE_URL: &str = "https://github.com/Diniboy1123/usque/releases/download/v5.0.0/usque_5.0.0_windows_amd64.zip";
const USQUE_SHA256: &str = "0d0f9d9083386a3e73922839d9ade8bcdd1347d12534a5b944e1850865484dd3";
const TOR_VERSION: &str = "16.0.4";
const TOR_BUNDLE_SHA256: &str = "a604c095282582fb7a466a47c945715f0ea148cbe8bbfe71a070970c702dbbd9";
const TOR_SUMS_SHA256: &str = "da542994efdd74d39980779220e6f1d3d517fcc4116499dde3ad0e4295fd1250";

/// Daftar profil Velora VPN: `(id, label, lencana)`.
/// 4 profil pertama memakai mesin Non-Tor (cepat & anti-blokir WAF/CAPTCHA);
/// 5 profil berikutnya memakai jaringan Tor untuk privasi ekstra.
pub const PROFILES: [(&str, &str, &str); 9] = [
    ("fast:AS", "Cepat · Asia (Singapura)", "SG"),
    ("fast:EU", "Cepat · Eropa (Belanda)", "NL"),
    ("fast:AM", "Cepat · Amerika (AS)", "US"),
    ("warp", "Cepat · Cloudflare WARP", "WARP"),
    ("tor:", "Privasi · Tor (Otomatis)", "TOR"),
    ("tor:jp", "Privasi · Tor (Jepang)", "JP"),
    ("tor:de", "Privasi · Tor (Jerman)", "DE"),
    ("tor:gb", "Privasi · Tor (Inggris)", "GB"),
    ("tor:ch", "Privasi · Tor (Swiss)", "CH"),
];

/// Samakan nilai `vpn_country` lama (v1.5.x) ke ID profil Velora VPN v1.6+.
pub fn normalize_profile(raw: &str) -> String {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("warp") {
        return "warp".into();
    }
    if let Some(region) = s.strip_prefix("fast:") {
        let up = region.trim().to_ascii_uppercase();
        if matches!(up.as_str(), "AS" | "EU" | "AM") {
            return format!("fast:{up}");
        }
        return "fast:AS".into();
    }
    if let Some(cc) = s.strip_prefix("tor:") {
        let low = cc.trim().to_ascii_lowercase();
        if low.is_empty() || (low.len() == 2 && low.bytes().all(|b| b.is_ascii_lowercase())) {
            return format!("tor:{low}");
        }
        return "tor:".into();
    }
    match s.to_ascii_lowercase().as_str() {
        "" | "sg" => "fast:AS".into(),
        "nl" => "fast:EU".into(),
        "us" => "fast:AM".into(),
        cc if cc.len() == 2 && cc.bytes().all(|b| b.is_ascii_lowercase()) => format!("tor:{cc}"),
        _ => "fast:AS".into(),
    }
}

/// Benar bila `host` cocok (persis atau subdomain) dengan salah satu domain di daftar bypass VPN.
pub fn is_host_bypassed(host: &str, list: &[String]) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    list.iter().any(|entry| {
        let d = entry.trim().trim_end_matches('.').to_ascii_lowercase();
        !d.is_empty() && (h == d || h.strip_suffix(&d).is_some_and(|pre| pre.ends_with('.')))
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Direct,
    /// Kill-Switch aktif: mesin VPN terhenti mendadak, trafik non-bypass diblokir (503) agar IP asli tidak bocor.
    Blocked,
    HttpProxy { host: String, port: u16, auth_b64: Option<String> },
    Socks5 { host: String, port: u16, user: Option<String>, pass: Option<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum VpnState {
    Off,
    Downloading,
    Connecting(u8),
    Connected { ip: String, loc: String },
    Error(String),
}

impl VpnState {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Downloading | Self::Connecting(_) | Self::Connected { .. })
    }
}

fn lock_or_recover<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn b64_encode(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let v = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((v >> 18) & 63) as usize] as char);
        out.push(T[((v >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { T[((v >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(v & 63) as usize] as char } else { '=' });
    }
    out
}

/// Urai alamat proxy kustom: `http://[user:pass@]host:port`, `socks5://[user:pass@]host:port`, atau `host:port`.
pub fn parse_custom_proxy(raw: &str) -> Result<Route, &'static str> {
    let s = raw.trim();
    if s.is_empty() || s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0 || b.is_ascii_whitespace()) {
        return Err("Format proxy tidak valid. Contoh: socks5://127.0.0.1:1080 atau http://host:8080");
    }
    let low = s.to_ascii_lowercase();
    let (is_socks, rest) = if let Some(r) = low.strip_prefix("socks5://").or_else(|| low.strip_prefix("socks5h://")) {
        (true, &s[s.len() - r.len()..])
    } else if let Some(r) = low.strip_prefix("http://") {
        (false, &s[s.len() - r.len()..])
    } else if low.starts_with("https://") {
        return Err("Proxy HTTPS-TLS belum didukung; gunakan http:// atau socks5://");
    } else if s.contains("://") {
        return Err("Skema proxy harus http:// atau socks5://");
    } else {
        (false, s)
    };
    let rest = rest.trim_end_matches('/');
    let (auth, hostport) = match rest.rsplit_once('@') {
        Some((a, hp)) => (Some(a), hp),
        None => (None, rest),
    };
    let (host, port_str) = if hostport.starts_with('[') {
        let end = hostport.find("]:").ok_or("Format IPv6 proxy tidak valid")?;
        (&hostport[1..end], &hostport[end + 2..])
    } else {
        hostport.rsplit_once(':').ok_or("Sertakan nomor port, contoh: host:8080")?
    };
    if host.is_empty() {
        return Err("Nama host proxy kosong");
    }
    let port: u16 = port_str.parse().map_err(|_| "Nomor port proxy tidak valid")?;
    if port == 0 {
        return Err("Nomor port proxy tidak valid");
    }
    if is_socks {
        let (user, pass) = match auth {
            Some(a) => match a.split_once(':') {
                Some((u, p)) => (Some(u.to_string()), Some(p.to_string())),
                None => (Some(a.to_string()), Some(String::new())),
            },
            None => (None, None),
        };
        Ok(Route::Socks5 { host: host.to_string(), port, user, pass })
    } else {
        let auth_b64 = auth.map(|a| b64_encode(a.as_bytes()));
        Ok(Route::HttpProxy { host: host.to_string(), port, auth_b64 })
    }
}

/// Ambil persentase `Bootstrapped XX%` dari baris log Tor.
pub fn parse_tor_bootstrap(line: &str) -> Option<u8> {
    let pos = line.find("Bootstrapped ")?;
    let rest = &line[pos + "Bootstrapped ".len()..];
    let pct_str = rest.split('%').next()?.trim();
    pct_str.parse::<u8>().ok().map(|v| v.min(100))
}

/// Ambil `ip=` dan `loc=` dari output `cloudflare.com/cdn-cgi/trace`.
pub fn parse_cf_trace(body: &str) -> Option<(String, String)> {
    let mut ip = String::new();
    let mut loc = String::new();
    for line in body.lines() {
        if let Some(v) = line.strip_prefix("ip=") {
            ip = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("loc=") {
            loc = v.trim().to_string();
        }
    }
    (!ip.is_empty()).then_some((ip, loc))
}

fn parse_geoip_line(line: &str) -> Option<(u32, u32, &str)> {
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut it = line.split(',');
    let start: u32 = it.next()?.trim().parse().ok()?;
    let end: u32 = it.next()?.trim().parse().ok()?;
    let cc = it.next()?.trim();
    (cc.len() == 2 && cc.bytes().all(|b| b.is_ascii_alphabetic())).then_some((start, end, cc))
}

/// Cari kode negara asli (ISO-3166 2 huruf, mis. "US", "JP", "SG") dari basis data `geoip` Tor
/// ketika Cloudflare mengembalikan `loc=T1` (kode generik untuk node keluar Tor).
#[cfg(test)]
pub fn lookup_geoip_str(content: &str, ip: &str) -> Option<String> {
    let addr: std::net::Ipv4Addr = ip.trim().parse().ok()?;
    let n = u32::from(addr);
    for line in content.lines() {
        let Some((start, end, cc)) = parse_geoip_line(line) else { continue };
        if n < start {
            break;
        }
        if n <= end {
            return Some(cc.to_ascii_uppercase());
        }
    }
    None
}

/// Binary search langsung pada berkas `data/geoip` (~10 MB) memakai `File::seek` (< 8 KB RAM, < 0,2 ms)
/// tanpa memuat seluruh berkas ke heap.
pub fn lookup_geoip_file(geoip_path: &Path, ip: &str) -> Option<String> {
    let addr: std::net::Ipv4Addr = ip.trim().parse().ok()?;
    let target = u32::from(addr);
    let mut file = std::fs::File::open(geoip_path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    // Lewati baris komentar `#` di awal berkas untuk menentukan batas bawah data terurut.
    let data_start = {
        let mut reader = BufReader::with_capacity(4096, &mut file);
        let mut line = String::new();
        loop {
            line.clear();
            let pos = reader.stream_position().ok()?;
            let n = reader.read_line(&mut line).ok()?;
            if n == 0 {
                return None;
            }
            if !line.trim().is_empty() && !line.starts_with('#') {
                break pos;
            }
        }
    };
    let mut lo = data_start;
    let mut hi = len;
    let mut chunk = [0u8; 256];
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        file.seek(SeekFrom::Start(mid)).ok()?;
        let n = file.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        let slice = &chunk[..n];
        // Jika `mid` di tengah baris (bukan `data_start`), maju ke baris lengkap berikutnya.
        let (line_rel, line_str) = if mid == data_start {
            let end = slice.iter().position(|&b| b == b'\n').unwrap_or(n);
            (0usize, std::str::from_utf8(&slice[..end]).ok()?.trim())
        } else if let Some(nl) = slice.iter().position(|&b| b == b'\n') {
            let after = &slice[nl + 1..];
            if after.is_empty() {
                hi = mid;
                continue;
            }
            let end = after.iter().position(|&b| b == b'\n').unwrap_or(after.len());
            (nl + 1, std::str::from_utf8(&after[..end]).ok()?.trim())
        } else {
            hi = mid;
            continue;
        };
        let line_start = mid + line_rel as u64;
        let line_next = line_start + line_str.len() as u64 + 1;
        let Some((start, end, cc)) = parse_geoip_line(line_str) else {
            // Jika jatuh di ujung akhir yang tidak utuh, persempit ke kiri.
            if mid <= lo {
                break;
            }
            hi = mid;
            continue;
        };
        if target < start {
            hi = mid;
        } else if target > end {
            if line_next <= lo {
                break;
            }
            lo = line_next;
        } else {
            return Some(cc.to_ascii_uppercase());
        }
    }
    // Cek terakhir di posisi `lo` bila rentang menyempit ke satu baris.
    if lo < len {
        file.seek(SeekFrom::Start(lo)).ok()?;
        let mut reader = BufReader::with_capacity(256, &mut file);
        let mut line = String::new();
        for _ in 0..3 {
            line.clear();
            if reader.read_line(&mut line).ok()? == 0 {
                break;
            }
            if let Some((start, end, cc)) = parse_geoip_line(line.trim()) {
                if target >= start && target <= end {
                    return Some(cc.to_ascii_uppercase());
                }
                if target < start {
                    break;
                }
            }
        }
    }
    None
}

fn system32_exe(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").filter(|s| !s.is_empty()).unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

/// Validasi daftar berkas arsip `.tar.gz` terhadap path traversal & path absolut sebelum diekstrak.
pub fn validate_tar_paths(listing: &str) -> Result<(), &'static str> {
    for raw in listing.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('/') || line.starts_with('\\') {
            return Err("Arsip VPN mengandung path absolut");
        }
        if line.as_bytes().get(1) == Some(&b':') {
            return Err("Arsip VPN mengandung drive letter");
        }
        for comp in line.split(['/', '\\']) {
            if comp == ".." {
                return Err("Arsip VPN mengandung path traversal");
            }
        }
    }
    Ok(())
}

fn parse_sha256_for_asset(sums: &str, filename: &str) -> Option<String> {
    for line in sums.lines() {
        let mut it = line.split_whitespace();
        let hash = it.next()?;
        let name = it.next()?.trim_start_matches('*').trim_start_matches("./");
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && name.eq_ignore_ascii_case(filename) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn sha256_hex(raw: &[u8]) -> String {
    crate::google::sha256(raw).iter().map(|b| format!("{b:02x}")).collect()
}

fn hash_eq(got: &str, expected: &str) -> bool {
    got.len() == expected.len() && got.eq_ignore_ascii_case(expected)
}

static ENGINE_INSTALL_LOCK: Mutex<()> = Mutex::new(());

fn ensure_opera_installed(vpn_dir: &Path) -> Result<PathBuf, String> {
    let exe = vpn_dir.join("opera-proxy.exe");
    if exe.is_file() {
        return Ok(exe);
    }
    let _guard = lock_or_recover(&ENGINE_INSTALL_LOCK);
    if exe.is_file() {
        return Ok(exe);
    }
    std::fs::create_dir_all(vpn_dir).map_err(|e| e.to_string())?;
    let bin = crate::google::http_max("GET", OPERA_URL, "", &[], 32_000_000)?;
    if !hash_eq(&sha256_hex(&bin), OPERA_SHA256) {
        return Err("Verifikasi SHA-256 mesin VPN cepat gagal".into());
    }
    let tmp = vpn_dir.join(format!("opera-proxy.{}.tmp", std::process::id()));
    std::fs::write(&tmp, &bin).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &exe).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(exe)
}

fn ensure_usque_installed(vpn_dir: &Path) -> Result<(PathBuf, PathBuf), String> {
    let usque_dir = vpn_dir.join("usque");
    let exe = usque_dir.join("usque.exe");
    let cfg = usque_dir.join("config.json");
    if exe.is_file() && cfg.is_file() {
        return Ok((exe, cfg));
    }
    let _guard = lock_or_recover(&ENGINE_INSTALL_LOCK);
    if !exe.is_file() {
        std::fs::create_dir_all(&usque_dir).map_err(|e| e.to_string())?;
        let archive = crate::google::http_max("GET", USQUE_URL, "", &[], 32_000_000)?;
        if !hash_eq(&sha256_hex(&archive), USQUE_SHA256) {
            return Err("Verifikasi SHA-256 mesin WARP gagal".into());
        }
        let zip = usque_dir.join(format!("usque.{}.zip", std::process::id()));
        std::fs::write(&zip, &archive).map_err(|e| e.to_string())?;
        let tar = system32_exe("tar.exe");
        let list_out = Command::new(&tar)
            .args(["-tzf", &zip.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("tar.exe gagal: {e}"))?;
        if !list_out.status.success() {
            let _ = std::fs::remove_file(&zip);
            return Err("Arsip mesin WARP tidak bisa dibaca".into());
        }
        if let Err(e) = validate_tar_paths(&String::from_utf8_lossy(&list_out.stdout)) {
            let _ = std::fs::remove_file(&zip);
            return Err(e.into());
        }
        let ext = Command::new(&tar)
            .args(["-xf", &zip.to_string_lossy(), "-C", &usque_dir.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| format!("Ekstrak WARP gagal: {e}"))?;
        let _ = std::fs::remove_file(&zip);
        if !ext.success() || !exe.is_file() {
            return Err("Ekstraksi mesin WARP gagal".into());
        }
    }
    if !cfg.is_file() {
        let reg = Command::new(&exe)
            .args(["register", "--accept-tos", "-c", &cfg.to_string_lossy()])
            .current_dir(&usque_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| format!("Registrasi WARP gagal: {e}"))?;
        if !reg.success() || !cfg.is_file() {
            return Err("Registrasi Cloudflare WARP gagal".into());
        }
    }
    Ok((exe, cfg))
}

fn ensure_tor_installed(vpn_dir: &Path) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let tor_exe = vpn_dir.join("tor").join("tor.exe");
    let geoip = vpn_dir.join("data").join("geoip");
    let geoip6 = vpn_dir.join("data").join("geoip6");
    if tor_exe.is_file() && geoip.is_file() {
        return Ok((tor_exe, geoip, geoip6));
    }
    let _guard = lock_or_recover(&ENGINE_INSTALL_LOCK);
    if tor_exe.is_file() && geoip.is_file() {
        return Ok((tor_exe, geoip, geoip6));
    }
    std::fs::create_dir_all(vpn_dir).map_err(|e| e.to_string())?;
    let raw_meta = crate::google::http_max("GET", TOR_DL_API, "", &[], 256_000)?;
    let v: serde_json::Value = serde_json::from_slice(&raw_meta).map_err(|_| "Gagal membaca versi Tor".to_string())?;
    let ver = v.get("version").and_then(|x| x.as_str()).ok_or_else(|| "Versi Tor tidak ditemukan".to_string())?.trim();
    if ver != TOR_VERSION {
        return Err("Mesin Tor baru tersedia. Perbarui Velora untuk memakai versi yang sudah dipin.".into());
    }
    let fname = format!("tor-expert-bundle-windows-x86_64-{ver}.tar.gz");
    let base = format!("https://dist.torproject.org/torbrowser/{ver}");
    let sums_raw = crate::google::http_max("GET", &format!("{base}/sha256sums-signed-build.txt"), "", &[], 256_000)?;
    if !hash_eq(&sha256_hex(&sums_raw), TOR_SUMS_SHA256) {
        return Err("Berkas checksum Tor tidak cocok dengan pin Velora".into());
    }
    let asc = crate::google::http_max("GET", &format!("{base}/sha256sums-signed-build.txt.asc"), "", &[], 16_000)?;
    if !asc.starts_with(b"-----BEGIN PGP SIGNATURE-----") {
        return Err("Tanda tangan checksum Tor tidak ditemukan".into());
    }
    let sums_str = std::str::from_utf8(&sums_raw).map_err(|_| "Berkas checksum Tor tidak valid".to_string())?;
    let expected = parse_sha256_for_asset(sums_str, &fname).ok_or_else(|| "Checksum Tor tidak ditemukan".to_string())?;
    if !hash_eq(&expected, TOR_BUNDLE_SHA256) {
        return Err("Checksum Tor tidak cocok dengan pin Velora".into());
    }
    let archive = crate::google::http_max("GET", &format!("{base}/{fname}"), "", &[], 64_000_000)?;
    if !hash_eq(&sha256_hex(&archive), TOR_BUNDLE_SHA256) {
        return Err("Verifikasi SHA-256 mesin VPN gagal".into());
    }
    let tgz = vpn_dir.join("tor-bundle.tar.gz");
    std::fs::write(&tgz, &archive).map_err(|e| e.to_string())?;
    let tar = system32_exe("tar.exe");
    let list_out = Command::new(&tar)
        .args(["-tzf", &tgz.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("tar.exe gagal: {e}"))?;
    if !list_out.status.success() {
        let _ = std::fs::remove_file(&tgz);
        return Err("Arsip mesin VPN tidak bisa dibaca".into());
    }
    if let Err(e) = validate_tar_paths(&String::from_utf8_lossy(&list_out.stdout)) {
        let _ = std::fs::remove_file(&tgz);
        return Err(e.into());
    }
    let ext = Command::new(&tar)
        .args(["-xzf", &tgz.to_string_lossy(), "-C", &vpn_dir.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("Ekstrak VPN gagal: {e}"))?;
    let _ = std::fs::remove_file(&tgz);
    if !ext.success() || !tor_exe.is_file() {
        return Err("Ekstraksi mesin VPN gagal".into());
    }
    Ok((tor_exe, geoip, geoip6))
}

fn free_loopback_port() -> std::io::Result<u16> {
    let l = TcpListener::bind("127.0.0.1:0")?;
    Ok(l.local_addr()?.port())
}

// ---- Router Proxy Lokal Rust (HTTP / CONNECT / SOCKS5) ----

fn connect_timeout(host: &str, port: u16, timeout: Duration) -> std::io::Result<TcpStream> {
    let deadline = Instant::now() + timeout;
    let mut addrs: Vec<std::net::SocketAddr> = (host, port).to_socket_addrs()?.collect();
    // Utamakan IPv4 terlebih dulu agar jaringan ISP dengan IPv6 bermasalah tidak menunda setiap koneksi 4 detik.
    addrs.sort_by_key(|a| if a.is_ipv4() { 0u8 } else { 1u8 });
    let mut last_err = std::io::Error::new(std::io::ErrorKind::NotFound, "no address");
    for addr in addrs {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "connect deadline"));
        };
        if rem.is_zero() {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "connect deadline"));
        }
        let step = rem.min(Duration::from_secs(4));
        match TcpStream::connect_timeout(&addr, step) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Stack kecil (128 KB vs bawaan Windows 1 MB) untuk pool handshake & thread tunggal reactor.
const PROXY_STACK: usize = 128 * 1024;
const REACTOR_BUF_CAP: usize = 64 * 1024;
/// Pool tetap untuk handshake proxy agar lonjakan koneksi situs modern (Google/Cloud/YouTube) tidak antre panjang.
const HANDSHAKE_WORKERS: usize = 24;
const HANDSHAKE_QUEUE: usize = 128;
/// Batas atas tunnel aktif simultan pada reactor (cukup besar untuk puluhan tab HTTP/2 + WebSocket).
const MAX_ACTIVE_TUNNELS: usize = 1024;

fn spawn_proxy_thread(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().stack_size(PROXY_STACK).spawn(f);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WsaPollFd {
    fd: usize,
    events: i16,
    revents: i16,
}

const POLLERR: i16 = 0x0001;
const POLLHUP: i16 = 0x0002;
const POLLNVAL: i16 = 0x0004;
const POLLWRNORM: i16 = 0x0010;
const POLLRDNORM: i16 = 0x0100;

#[link(name = "ws2_32")]
extern "system" {
    fn WSAPoll(fdarray: *mut WsaPollFd, nfds: u32, timeout: i32) -> i32;
}

enum ReactorCmd {
    Add(TcpStream, TcpStream),
    CloseAll,
    Shutdown,
}

/// Handle ringan ke 1 thread reactor `WSAPoll` yang menangani seluruh tunnel aktif
/// tanpa membuat thread baru per koneksi & tanpa memutus WebSocket/SSE jangka panjang.
#[derive(Clone)]
struct ReactorHandle {
    tx: mpsc::Sender<ReactorCmd>,
    wake: Arc<Mutex<Option<TcpStream>>>,
}

impl ReactorHandle {
    fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let pair = (|| -> std::io::Result<(TcpStream, TcpStream)> {
            let l = TcpListener::bind("127.0.0.1:0")?;
            let addr = l.local_addr()?;
            let wtx = TcpStream::connect(addr)?;
            let (wrx, _) = l.accept()?;
            let _ = wtx.set_nodelay(true);
            let _ = wtx.set_nonblocking(true);
            let _ = wrx.set_nonblocking(true);
            Ok((wtx, wrx))
        })();
        let (wtx, wrx) = match pair {
            Ok((a, b)) => (Some(a), Some(b)),
            Err(_) => (None, None),
        };
        spawn_proxy_thread(move || run_reactor(rx, wrx));
        Self { tx, wake: Arc::new(Mutex::new(wtx)) }
    }

    fn wake_now(&self) {
        if let Some(ref mut s) = *lock_or_recover(&self.wake) {
            let _ = s.write(&[1u8]);
        }
    }

    fn add(&self, a: TcpStream, b: TcpStream) {
        if self.tx.send(ReactorCmd::Add(a, b)).is_ok() {
            self.wake_now();
        }
    }

    fn close_all(&self) {
        if self.tx.send(ReactorCmd::CloseAll).is_ok() {
            self.wake_now();
        }
    }

    fn shutdown(&self) {
        let _ = self.tx.send(ReactorCmd::Shutdown);
        self.wake_now();
    }
}

struct Tunnel {
    a: TcpStream,
    b: TcpStream,
    a_to_b: Vec<u8>,
    a_to_b_off: usize,
    b_to_a: Vec<u8>,
    b_to_a_off: usize,
    a_eof: bool,
    b_eof: bool,
    a_shut: bool,
    b_shut: bool,
    dead: bool,
    last_activity: Instant,
}

impl Tunnel {
    fn new(a: TcpStream, b: TcpStream) -> Self {
        let _ = a.set_read_timeout(None);
        let _ = a.set_write_timeout(None);
        let _ = b.set_read_timeout(None);
        let _ = b.set_write_timeout(None);
        let _ = a.set_nodelay(true);
        let _ = b.set_nodelay(true);
        let _ = a.set_nonblocking(true);
        let _ = b.set_nonblocking(true);
        Self {
            a,
            b,
            a_to_b: Vec::new(),
            a_to_b_off: 0,
            b_to_a: Vec::new(),
            b_to_a_off: 0,
            a_eof: false,
            b_eof: false,
            a_shut: false,
            b_shut: false,
            dead: false,
            last_activity: Instant::now(),
        }
    }

    fn done(&self, now: Instant) -> bool {
        self.dead
            || (self.a_eof && self.b_shut && self.b_eof && self.a_shut)
            || ((self.a_eof || self.b_eof) && now.duration_since(self.last_activity) > Duration::from_secs(30))
    }
}

fn flush_buf(dst: &mut TcpStream, buf: &mut Vec<u8>, off: &mut usize, src_eof: bool, dst_shut: &mut bool, dead: &mut bool) {
    while *off < buf.len() {
        match dst.write(&buf[*off..]) {
            Ok(0) => {
                *dead = true;
                return;
            }
            Ok(n) => *off += n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                *dead = true;
                return;
            }
        }
    }
    if *off >= buf.len() {
        buf.clear();
        *off = 0;
        if buf.capacity() > REACTOR_BUF_CAP {
            buf.shrink_to(0);
        }
    } else if *off > 0 && (*off >= buf.len() / 2 || buf.len() >= REACTOR_BUF_CAP) {
        // Padatkan prefix yang sudah terkirim agar Vec tidak tumbuh tanpa batas saat backpressure.
        let rem = buf.len() - *off;
        buf.copy_within(*off.., 0);
        buf.truncate(rem);
        *off = 0;
    }
    if src_eof && buf.is_empty() && !*dst_shut {
        let _ = dst.shutdown(Shutdown::Write);
        *dst_shut = true;
    }
}

fn read_into(
    src: &mut TcpStream,
    buf: &mut Vec<u8>,
    off: &mut usize,
    src_eof: &mut bool,
    dead: &mut bool,
    tmp: &mut [u8],
) {
    while !*src_eof && (buf.len() - *off) < REACTOR_BUF_CAP {
        let avail = (REACTOR_BUF_CAP - (buf.len() - *off)).min(tmp.len());
        match src.read(&mut tmp[..avail]) {
            Ok(0) => {
                *src_eof = true;
                break;
            }
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                *dead = true;
                break;
            }
        }
    }
}

fn run_reactor(rx: mpsc::Receiver<ReactorCmd>, mut wake_rx: Option<TcpStream>) {
    let mut tunnels: Vec<Tunnel> = Vec::new();
    let mut pollfds: Vec<WsaPollFd> = Vec::new();
    let mut owners: Vec<(usize, bool)> = Vec::new();
    let mut tmp = vec![0u8; 32 * 1024];
    let mut wake_drain = [0u8; 64];

    loop {
        loop {
            match rx.try_recv() {
                Ok(ReactorCmd::Add(a, b)) => {
                    if tunnels.len() < MAX_ACTIVE_TUNNELS {
                        tunnels.push(Tunnel::new(a, b));
                    }
                }
                Ok(ReactorCmd::CloseAll) => tunnels.clear(),
                Ok(ReactorCmd::Shutdown) | Err(mpsc::TryRecvError::Disconnected) => {
                    tunnels.clear();
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if tunnels.is_empty() && wake_rx.is_none() {
            match rx.recv() {
                Ok(ReactorCmd::Add(a, b)) => {
                    if tunnels.len() < MAX_ACTIVE_TUNNELS {
                        tunnels.push(Tunnel::new(a, b));
                    }
                }
                Ok(ReactorCmd::CloseAll) => {}
                Ok(ReactorCmd::Shutdown) | Err(_) => return,
            }
            continue;
        }
        pollfds.clear();
        owners.clear();
        let has_wake = if let Some(ref w) = wake_rx {
            pollfds.push(WsaPollFd { fd: w.as_raw_socket() as usize, events: POLLRDNORM, revents: 0 });
            true
        } else {
            false
        };
        let mut has_half_closed = false;
        for (idx, t) in tunnels.iter().enumerate() {
            if t.a_eof || t.b_eof {
                has_half_closed = true;
            }
            let mut ev_a = 0i16;
            if !t.a_eof && (t.a_to_b.len() - t.a_to_b_off) < REACTOR_BUF_CAP {
                ev_a |= POLLRDNORM;
            }
            if t.b_to_a_off < t.b_to_a.len() {
                ev_a |= POLLWRNORM;
            }
            if ev_a != 0 {
                pollfds.push(WsaPollFd { fd: t.a.as_raw_socket() as usize, events: ev_a, revents: 0 });
                owners.push((idx, false));
            }
            let mut ev_b = 0i16;
            if !t.b_eof && (t.b_to_a.len() - t.b_to_a_off) < REACTOR_BUF_CAP {
                ev_b |= POLLRDNORM;
            }
            if t.a_to_b_off < t.a_to_b.len() {
                ev_b |= POLLWRNORM;
            }
            if ev_b != 0 {
                pollfds.push(WsaPollFd { fd: t.b.as_raw_socket() as usize, events: ev_b, revents: 0 });
                owners.push((idx, true));
            }
        }
        let timeout = if !has_wake {
            15
        } else if has_half_closed {
            1000
        } else {
            -1
        };
        let rc = unsafe { WSAPoll(pollfds.as_mut_ptr(), pollfds.len() as u32, timeout) };
        if rc < 0 {
            // Bila satu handle socket rusak memicu WSAENOTSOCK, bersihkan tunnel mati agar seluruh koneksi lain tidak macet.
            tunnels.retain(|t| t.a.peer_addr().is_ok() && t.b.peer_addr().is_ok());
            if let Some(ref w) = wake_rx {
                if w.peer_addr().is_err() {
                    wake_rx = None;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let now = Instant::now();
        let start_idx = if has_wake {
            let wrev = pollfds[0].revents;
            let mut drop_wake = (wrev & (POLLHUP | POLLERR | POLLNVAL)) != 0;
            if !drop_wake && (wrev & POLLRDNORM) != 0 {
                if let Some(ref mut w) = wake_rx {
                    loop {
                        match w.read(&mut wake_drain) {
                            Ok(0) => {
                                drop_wake = true;
                                break;
                            }
                            Ok(_) => {}
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => {
                                drop_wake = true;
                                break;
                            }
                        }
                    }
                }
            }
            if drop_wake {
                wake_rx = None;
            }
            1
        } else {
            0
        };
        for (slot, &(tidx, is_b)) in pollfds[start_idx..].iter().zip(owners.iter()) {
            let rev = slot.revents;
            if rev == 0 {
                continue;
            }
            let t = &mut tunnels[tidx];
            if t.dead {
                continue;
            }
            if (rev & (POLLNVAL | POLLERR)) != 0 {
                t.dead = true;
                continue;
            }
            t.last_activity = now;
            if !is_b {
                if (rev & POLLHUP) != 0 && (t.a_eof || (slot.events & POLLWRNORM) != 0) {
                    t.dead = true;
                    continue;
                }
                if rev & (POLLRDNORM | POLLHUP) != 0 {
                    if (t.a_to_b.len() - t.a_to_b_off) >= REACTOR_BUF_CAP {
                        flush_buf(&mut t.b, &mut t.a_to_b, &mut t.a_to_b_off, t.a_eof, &mut t.b_shut, &mut t.dead);
                    }
                    if !t.dead {
                        let before_len = t.a_to_b.len();
                        let before_eof = t.a_eof;
                        read_into(&mut t.a, &mut t.a_to_b, &mut t.a_to_b_off, &mut t.a_eof, &mut t.dead, &mut tmp);
                        if !t.dead && (rev & POLLHUP) != 0 && t.a_to_b.len() == before_len && t.a_eof == before_eof {
                            // Peer HUP tetapi buffer masih penuh / tidak bisa maju -> tutup agar WSAPoll tidak busy-spin.
                            t.dead = true;
                        }
                    }
                    if !t.dead {
                        flush_buf(&mut t.b, &mut t.a_to_b, &mut t.a_to_b_off, t.a_eof, &mut t.b_shut, &mut t.dead);
                    }
                }
                if !t.dead && (rev & POLLWRNORM != 0) {
                    flush_buf(&mut t.a, &mut t.b_to_a, &mut t.b_to_a_off, t.b_eof, &mut t.a_shut, &mut t.dead);
                }
            } else {
                if (rev & POLLHUP) != 0 && (t.b_eof || (slot.events & POLLWRNORM) != 0) {
                    t.dead = true;
                    continue;
                }
                if rev & (POLLRDNORM | POLLHUP) != 0 {
                    if (t.b_to_a.len() - t.b_to_a_off) >= REACTOR_BUF_CAP {
                        flush_buf(&mut t.a, &mut t.b_to_a, &mut t.b_to_a_off, t.b_eof, &mut t.a_shut, &mut t.dead);
                    }
                    if !t.dead {
                        let before_len = t.b_to_a.len();
                        let before_eof = t.b_eof;
                        read_into(&mut t.b, &mut t.b_to_a, &mut t.b_to_a_off, &mut t.b_eof, &mut t.dead, &mut tmp);
                        if !t.dead && (rev & POLLHUP) != 0 && t.b_to_a.len() == before_len && t.b_eof == before_eof {
                            t.dead = true;
                        }
                    }
                    if !t.dead {
                        flush_buf(&mut t.a, &mut t.b_to_a, &mut t.b_to_a_off, t.b_eof, &mut t.a_shut, &mut t.dead);
                    }
                }
                if !t.dead && (rev & POLLWRNORM != 0) {
                    flush_buf(&mut t.b, &mut t.a_to_b, &mut t.a_to_b_off, t.a_eof, &mut t.b_shut, &mut t.dead);
                }
            }
        }
        let mut i = 0;
        while i < tunnels.len() {
            if tunnels[i].done(now) {
                tunnels.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }
}

/// Baca kepala permintaan HTTP sampai `\r\n\r\n` (maks 64 KB). Mengembalikan `(head_end_offset, buf)`.
fn read_http_head(stream: &mut TcpStream) -> Option<(usize, Vec<u8>)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    while buf.len() < 65_536 {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            return Some((pos + 4, buf));
        }
    }
    None
}

fn parse_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let a = authority.trim();
    if a.starts_with('[') {
        if let Some(end) = a.find("]:") {
            let p: u16 = a[end + 2..].parse().ok()?;
            return Some((a[1..end].to_string(), p));
        }
        return Some((a.trim_matches(['[', ']']).to_string(), default_port));
    }
    if let Some((h, p)) = a.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() {
            return Some((h.to_string(), port));
        }
    }
    (!a.is_empty()).then(|| (a.to_string(), default_port))
}

fn socks5_connect(
    proxy_host: &str,
    proxy_port: u16,
    user: Option<&str>,
    pass: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> std::io::Result<TcpStream> {
    let mut s = connect_timeout(proxy_host, proxy_port, Duration::from_secs(15))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(15)));
    let has_auth = user.is_some();
    if has_auth {
        s.write_all(&[5, 2, 0, 2])?;
    } else {
        s.write_all(&[5, 1, 0])?;
    }
    let mut resp = [0u8; 2];
    s.read_exact(&mut resp)?;
    if resp[0] != 5 || (resp[1] != 0 && resp[1] != 2) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "SOCKS5 auth failed"));
    }
    if resp[1] == 2 {
        let u = user.unwrap_or("").as_bytes();
        let p = pass.unwrap_or("").as_bytes();
        if u.len() > 255 || p.len() > 255 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "SOCKS5 cred too long"));
        }
        let mut msg = Vec::with_capacity(3 + u.len() + p.len());
        msg.push(1);
        msg.push(u.len() as u8);
        msg.extend_from_slice(u);
        msg.push(p.len() as u8);
        msg.extend_from_slice(p);
        s.write_all(&msg)?;
        let mut ar = [0u8; 2];
        s.read_exact(&mut ar)?;
        if ar[1] != 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "SOCKS5 login rejected"));
        }
    }
    let hb = target_host.as_bytes();
    if hb.is_empty() || hb.len() > 255 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad target host"));
    }
    let mut req = Vec::with_capacity(7 + hb.len());
    req.extend_from_slice(&[5, 1, 0, 3, hb.len() as u8]);
    req.extend_from_slice(hb);
    req.extend_from_slice(&target_port.to_be_bytes());
    s.write_all(&req)?;
    let mut hdr = [0u8; 4];
    s.read_exact(&mut hdr)?;
    if hdr[0] != 5 || hdr[1] != 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "SOCKS5 connect refused"));
    }
    match hdr[3] {
        1 => {
            let mut skip = [0u8; 6];
            s.read_exact(&mut skip)?;
        }
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l)?;
            let mut skip = vec![0u8; l[0] as usize + 2];
            s.read_exact(&mut skip)?;
        }
        4 => {
            let mut skip = [0u8; 18];
            s.read_exact(&mut skip)?;
        }
        _ => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "SOCKS5 bad atyp")),
    }
    Ok(s)
}

fn inject_proxy_auth(head: &[u8], auth_b64: &str) -> Vec<u8> {
    if let Some(pos) = head.windows(4).position(|w| w == b"\r\n\r\n") {
        let mut out = Vec::with_capacity(head.len() + auth_b64.len() + 32);
        out.extend_from_slice(&head[..pos]);
        out.extend_from_slice(b"\r\nProxy-Authorization: Basic ");
        out.extend_from_slice(auth_b64.as_bytes());
        out.extend_from_slice(&head[pos..]);
        out
    } else {
        head.to_vec()
    }
}

fn prepare_http_proxy_head(head_bytes: &[u8], auth_b64: Option<&str>) -> Vec<u8> {
    let Ok(head) = std::str::from_utf8(head_bytes) else {
        return match auth_b64 {
            Some(a) => inject_proxy_auth(head_bytes, a),
            None => head_bytes.to_vec(),
        };
    };
    let mut lines = head.split("\r\n");
    let Some(first) = lines.next() else { return head_bytes.to_vec() };
    let mut out = Vec::with_capacity(head_bytes.len() + 96);
    out.extend_from_slice(first.as_bytes());
    out.extend_from_slice(b"\r\n");
    for line in lines {
        if line.is_empty() {
            break;
        }
        let low = line.to_ascii_lowercase();
        if low.starts_with("connection:") || low.starts_with("proxy-connection:") || low.starts_with("proxy-authorization:") {
            continue;
        }
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if let Some(a) = auth_b64 {
        out.extend_from_slice(b"Proxy-Authorization: Basic ");
        out.extend_from_slice(a.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"Connection: close\r\nProxy-Connection: close\r\n\r\n");
    out
}

fn rewrite_origin_form(head_bytes: &[u8], rest_body: &[u8]) -> Option<(String, u16, Vec<u8>)> {
    let head = std::str::from_utf8(head_bytes).ok()?;
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    let mut parts = first.splitn(3, ' ');
    let method = parts.next()?;
    let target = parts.next()?;
    let ver = parts.next()?;
    let (host, port, origin_path) = if let Some(after) = target.strip_prefix("http://") {
        let (auth, path) = match after.find('/') {
            Some(i) => (&after[..i], &after[i..]),
            None => (after, "/"),
        };
        let (h, p) = parse_host_port(auth, 80)?;
        (h, p, path.to_string())
    } else {
        // Fallback: ambil Host header
        let h_hdr = head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("host").then(|| v.trim())
        })?;
        let (h, p) = parse_host_port(h_hdr, 80)?;
        (h, p, target.to_string())
    };
    let mut rebuilt = Vec::with_capacity(head_bytes.len() + rest_body.len() + 32);
    let _ = write!(rebuilt, "{method} {origin_path} {ver}\r\n");
    for line in lines {
        if line.is_empty() {
            break;
        }
        let low = line.to_ascii_lowercase();
        if low.starts_with("proxy-connection:") || low.starts_with("connection:") || low.starts_with("proxy-authorization:") {
            continue;
        }
        rebuilt.extend_from_slice(line.as_bytes());
        rebuilt.extend_from_slice(b"\r\n");
    }
    rebuilt.extend_from_slice(b"Connection: close\r\n\r\n");
    rebuilt.extend_from_slice(rest_body);
    Some((host, port, rebuilt))
}

fn is_self_proxy(host: &str, port: u16, local_port: u16) -> bool {
    local_port != 0
        && port == local_port
        && (host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost"))
}

fn extract_http_host(head_bytes: &[u8]) -> Option<String> {
    let head = std::str::from_utf8(head_bytes).ok()?;
    let first = head.lines().next()?;
    let target = first.split_whitespace().nth(1)?;
    if let Some(after) = target.strip_prefix("http://") {
        let auth = after.split('/').next().unwrap_or(after);
        return parse_host_port(auth, 80).map(|(h, _)| h);
    }
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("host").then(|| parse_host_port(v.trim(), 80).map(|(h, _)| h))?
    })
}

fn handle_client(
    mut client: TcpStream,
    local_port: u16,
    route_lock: &RwLock<Route>,
    bypass_lock: &RwLock<Vec<String>>,
    reactor: &ReactorHandle,
) {
    let _ = client.set_nodelay(true);
    let _ = client.set_write_timeout(Some(Duration::from_secs(10)));
    let Some((head_end, buf)) = read_http_head(&mut client) else { return };
    let first_line = std::str::from_utf8(&buf[..head_end]).ok().and_then(|s| s.lines().next()).unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let req_host = if method.eq_ignore_ascii_case("CONNECT") {
        parse_host_port(target, 443).map(|(h, _)| h).unwrap_or_default()
    } else {
        extract_http_host(&buf[..head_end]).unwrap_or_default()
    };
    let bypassed = bypass_lock.read().map(|b| is_host_bypassed(&req_host, &b)).unwrap_or(false);
    let route = if bypassed {
        Route::Direct
    } else {
        route_lock.read().map(|g| g.clone()).unwrap_or(Route::Direct)
    };

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = parse_host_port(target, 443) else {
            let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            return;
        };
        if is_self_proxy(&host, port, local_port) {
            let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n");
            return;
        }
        match route {
            Route::Blocked => {
                let _ = client.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
            Route::Direct => match connect_timeout(&host, port, Duration::from_secs(15)) {
                Ok(mut up) => {
                    let _ = up.set_write_timeout(Some(Duration::from_secs(10)));
                    if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_err() {
                        return;
                    }
                    if buf.len() > head_end && up.write_all(&buf[head_end..]).is_err() {
                        return;
                    }
                    reactor.add(client, up);
                }
                Err(_) => {
                    let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                }
            },
            Route::HttpProxy { host: ph, port: pp, auth_b64 } => match connect_timeout(&ph, pp, Duration::from_secs(15)) {
                Ok(mut up) => {
                    let _ = up.set_write_timeout(Some(Duration::from_secs(10)));
                    let payload = match auth_b64 {
                        Some(ref a) => inject_proxy_auth(&buf[..head_end], a),
                        None => buf[..head_end].to_vec(),
                    };
                    if up.write_all(&payload).is_err() {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                        return;
                    }
                    if buf.len() > head_end && up.write_all(&buf[head_end..]).is_err() {
                        return;
                    }
                    reactor.add(client, up);
                }
                Err(_) => {
                    let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                }
            },
            Route::Socks5 { host: ph, port: pp, user, pass } => {
                match socks5_connect(&ph, pp, user.as_deref(), pass.as_deref(), &host, port) {
                    Ok(mut up) => {
                        let _ = up.set_write_timeout(Some(Duration::from_secs(10)));
                        if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_err() {
                            return;
                        }
                        if buf.len() > head_end && up.write_all(&buf[head_end..]).is_err() {
                            return;
                        }
                        reactor.add(client, up);
                    }
                    Err(_) => {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                    }
                }
            }
        }
    } else {
        match route {
            Route::Blocked => {
                let _ = client.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
            Route::HttpProxy { host: ph, port: pp, auth_b64 } => {
                if let Some((h, p, _)) = rewrite_origin_form(&buf[..head_end], &[]) {
                    if is_self_proxy(&h, p, local_port) {
                        let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n");
                        return;
                    }
                }
                match connect_timeout(&ph, pp, Duration::from_secs(15)) {
                    Ok(mut up) => {
                        let _ = up.set_write_timeout(Some(Duration::from_secs(10)));
                        let head = prepare_http_proxy_head(&buf[..head_end], auth_b64.as_deref());
                        if up.write_all(&head).is_err() || up.write_all(&buf[head_end..]).is_err() {
                            let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                            return;
                        }
                        reactor.add(client, up);
                    }
                    Err(_) => {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                    }
                }
            }
            Route::Direct => {
                let Some((host, port, rebuilt)) = rewrite_origin_form(&buf[..head_end], &buf[head_end..]) else {
                    let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
                    return;
                };
                if is_self_proxy(&host, port, local_port) {
                    let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n");
                    return;
                }
                match connect_timeout(&host, port, Duration::from_secs(15)) {
                    Ok(mut up) => {
                        let _ = up.set_write_timeout(Some(Duration::from_secs(10)));
                        if up.write_all(&rebuilt).is_err() {
                            return;
                        }
                        reactor.add(client, up);
                    }
                    Err(_) => {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                    }
                }
            }
            Route::Socks5 { host: ph, port: pp, user, pass } => {
                let Some((host, port, rebuilt)) = rewrite_origin_form(&buf[..head_end], &buf[head_end..]) else {
                    let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
                    return;
                };
                if is_self_proxy(&host, port, local_port) {
                    let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n");
                    return;
                }
                match socks5_connect(&ph, pp, user.as_deref(), pass.as_deref(), &host, port) {
                    Ok(mut up) => {
                        if up.write_all(&rebuilt).is_err() {
                            return;
                        }
                        reactor.add(client, up);
                    }
                    Err(_) => {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                    }
                }
            }
        }
    }
}

/// Pengelola Velora VPN + router proxy lokal yang hidup selama aplikasi berjalan.
pub struct VpnManager {
    proxy_port: u16,
    route: Arc<RwLock<Route>>,
    bypass: Arc<RwLock<Vec<String>>>,
    reactor: ReactorHandle,
    alive: Arc<AtomicBool>,
    state: Arc<Mutex<VpnState>>,
    child: Arc<Mutex<Option<Child>>>,
    gen: Arc<AtomicU64>,
}

impl VpnManager {
    pub fn new() -> Self {
        let route = Arc::new(RwLock::new(Route::Direct));
        let bypass = Arc::new(RwLock::new(Vec::new()));
        let reactor = ReactorHandle::start();
        let alive = Arc::new(AtomicBool::new(true));
        let listener = TcpListener::bind("127.0.0.1:0").ok();
        let proxy_port = listener.as_ref().and_then(|l| l.local_addr().ok()).map_or(0, |a| a.port());
        if let Some(l) = listener {
            // Bounded handshake worker pool (12 thread tetap, antrean maks 64) mencegah lonjakan OS thread saat buka situs berat.
            let (job_tx, job_rx) = mpsc::sync_channel::<TcpStream>(HANDSHAKE_QUEUE);
            let job_rx = Arc::new(Mutex::new(job_rx));
            for _ in 0..HANDSHAKE_WORKERS {
                let (rx_slot, r2, b2, reac) = (job_rx.clone(), route.clone(), bypass.clone(), reactor.clone());
                spawn_proxy_thread(move || loop {
                    let stream = match lock_or_recover(&rx_slot).recv() {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                    handle_client(stream, proxy_port, &r2, &b2, &reac);
                });
            }
            let alive_accept = alive.clone();
            spawn_proxy_thread(move || {
                for stream in l.incoming().flatten() {
                    if !alive_accept.load(Ordering::Acquire) {
                        return;
                    }
                    match job_tx.try_send(stream) {
                        Ok(()) => {}
                        Err(mpsc::TrySendError::Full(mut s)) => {
                            let _ = s.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                        Err(mpsc::TrySendError::Disconnected(_)) => return,
                    }
                }
            });
        }
        Self {
            proxy_port,
            route,
            bypass,
            reactor,
            alive,
            state: Arc::new(Mutex::new(VpnState::Off)),
            child: Arc::new(Mutex::new(None)),
            gen: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn proxy_port(&self) -> u16 {
        self.proxy_port
    }

    pub fn child_pid(&self) -> Option<u32> {
        lock_or_recover(&self.child).as_ref().map(|c| c.id())
    }

    pub fn state(&self) -> VpnState {
        lock_or_recover(&self.state).clone()
    }

    /// Benar bila Kill-Switch sedang memblokir trafik non-bypass karena proses VPN mati mendadak.
    pub fn is_kill_switched(&self) -> bool {
        self.route.read().map(|g| *g == Route::Blocked).unwrap_or(false)
    }

    /// Watchdog berkala (dipanggil tiap 5 detik): jika proses VPN (`opera-proxy`/`usque`/`tor`)
    /// mati mendadak saat sedang terhubung, aktifkan Kill-Switch (`Route::Blocked`) agar IP asli tidak bocor.
    pub fn check_health(&self, hwnd: isize) -> bool {
        if !matches!(self.state(), VpnState::Connected { .. }) {
            return false;
        }
        let crashed = {
            let mut g = lock_or_recover(&self.child);
            match g.as_mut() {
                Some(c) => match c.try_wait() {
                    Ok(Some(_)) => {
                        *g = None;
                        true
                    }
                    _ => false,
                },
                None => false,
            }
        };
        if crashed {
            self.set_route(Route::Blocked);
            *lock_or_recover(&self.state) = VpnState::Error("Proses VPN terhenti (Kill-Switch aktif)".into());
            Self::notify_ui(hwnd);
            return true;
        }
        false
    }

    pub fn set_bypass(&self, hosts: &[String]) {
        if let Ok(mut g) = self.bypass.write() {
            *g = hosts.to_vec();
        }
        self.reactor.close_all();
    }

    fn set_route(&self, next: Route) {
        if let Ok(mut g) = self.route.write() {
            *g = next;
        }
        // Putus segera koneksi keep-alive lama agar tab yang sudah terbuka langsung memakai rute baru tanpa restart.
        self.reactor.close_all();
    }

    fn kill_child(child_slot: &Mutex<Option<Child>>) {
        let child = lock_or_recover(child_slot).take();
        if let Some(mut c) = child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn install_child(child_slot: &Mutex<Option<Child>>, gen_arc: &AtomicU64, my_gen: u64, mut proc: Child) -> bool {
        let prev = {
            let mut g = lock_or_recover(child_slot);
            if gen_arc.load(Ordering::Acquire) != my_gen {
                drop(g);
                let _ = proc.kill();
                let _ = proc.wait();
                return false;
            }
            g.replace(proc)
        };
        if let Some(mut old) = prev {
            let _ = old.kill();
            let _ = old.wait();
        }
        true
    }

    fn set_route_if_current(route_arc: &RwLock<Route>, gen_arc: &AtomicU64, my_gen: u64, next: Route, reactor: &ReactorHandle) -> bool {
        let ok = if let Ok(mut g) = route_arc.write() {
            if gen_arc.load(Ordering::Acquire) != my_gen {
                false
            } else {
                *g = next;
                true
            }
        } else {
            false
        };
        if ok {
            reactor.close_all();
        }
        ok
    }

    pub fn stop(&self) {
        self.gen.fetch_add(1, Ordering::AcqRel);
        self.set_route(Route::Direct);
        Self::kill_child(&self.child);
        *lock_or_recover(&self.state) = VpnState::Off;
    }

    fn notify_ui(hwnd: isize) {
        if hwnd != 0 {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), crate::app::WM_UPDATE, WPARAM(0), LPARAM(0)) };
        }
    }

    fn probe_exit_ip(local_proxy_port: u16) -> Option<(String, String)> {
        let out = Command::new(system32_exe("curl.exe"))
            .args([
                "-fsSL",
                "--max-time",
                "12",
                "--proxy",
                &format!("http://127.0.0.1:{local_proxy_port}"),
                "https://www.cloudflare.com/cdn-cgi/trace",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_cf_trace(&String::from_utf8_lossy(&out.stdout))
    }

    fn wait_local_port(
        port: u16,
        timeout: Duration,
        child_arc: &Mutex<Option<Child>>,
        state_arc: &Mutex<VpnState>,
        gen_arc: &AtomicU64,
        my_gen: u64,
        hwnd: isize,
    ) -> Result<(), &'static str> {
        let start = Instant::now();
        let mut last_pct = 20u8;
        while start.elapsed() < timeout {
            if gen_arc.load(Ordering::Acquire) != my_gen {
                return Err("dibatalkan");
            }
            if let Ok(s) = TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
                Duration::from_millis(250),
            ) {
                let _ = s.shutdown(Shutdown::Both);
                return Ok(());
            }
            {
                let mut g = lock_or_recover(child_arc);
                if let Some(c) = g.as_mut() {
                    if let Ok(Some(_)) = c.try_wait() {
                        *g = None;
                        return Err("Mesin VPN berhenti sebelum terhubung");
                    }
                }
            }
            let pct = (20 + (start.elapsed().as_millis() as u64 * 65 / timeout.as_millis().max(1) as u64).min(65)) as u8;
            if pct >= last_pct + 10 {
                last_pct = pct;
                *lock_or_recover(state_arc) = VpnState::Connecting(pct);
                Self::notify_ui(hwnd);
            }
            std::thread::sleep(Duration::from_millis(180));
        }
        Err("Koneksi VPN melewati batas waktu")
    }

    /// Nyalakan profil Velora VPN (`fast:AS`, `fast:EU`, `fast:AM`, `warp`, atau `tor:<cc>`).
    pub fn start_profile(&self, data_dir: PathBuf, profile: String, hwnd: isize) {
        let norm = normalize_profile(&profile);
        if norm == "warp" {
            self.start_warp(data_dir, hwnd);
        } else if let Some(region) = norm.strip_prefix("fast:") {
            self.start_opera(data_dir, region.to_string(), hwnd);
        } else if let Some(cc) = norm.strip_prefix("tor:") {
            self.start_tor(data_dir, cc.to_string(), hwnd);
        } else {
            self.start_opera(data_dir, "AS".into(), hwnd);
        }
    }

    fn start_opera(&self, data_dir: PathBuf, region: String, hwnd: isize) {
        if self.proxy_port == 0 {
            *lock_or_recover(&self.state) = VpnState::Error("Router proxy lokal gagal dibuat".into());
            Self::notify_ui(hwnd);
            return;
        }
        let my_gen = self.gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.set_route(Route::Direct);
        Self::kill_child(&self.child);
        let vpn_dir = data_dir.join("vpn");
        let need_dl = !vpn_dir.join("opera-proxy.exe").is_file();
        *lock_or_recover(&self.state) = if need_dl { VpnState::Downloading } else { VpnState::Connecting(15) };
        Self::notify_ui(hwnd);

        let state_arc = self.state.clone();
        let route_arc = self.route.clone();
        let reactor = self.reactor.clone();
        let child_arc = self.child.clone();
        let gen_arc = self.gen.clone();
        let local_port = self.proxy_port;

        std::thread::spawn(move || {
            let is_stale = || gen_arc.load(Ordering::Acquire) != my_gen;
            let exe = match ensure_opera_installed(&vpn_dir) {
                Ok(p) => p,
                Err(e) => {
                    if !is_stale() {
                        *lock_or_recover(&state_arc) = VpnState::Error(e);
                        Self::notify_ui(hwnd);
                    }
                    return;
                }
            };
            if is_stale() {
                return;
            }
            let Ok(up_port) = free_loopback_port() else {
                if !is_stale() {
                    *lock_or_recover(&state_arc) = VpnState::Error("Gagal memilih port lokal".into());
                    Self::notify_ui(hwnd);
                }
                return;
            };
            *lock_or_recover(&state_arc) = VpnState::Connecting(25);
            Self::notify_ui(hwnd);
            let proc = match Command::new(&exe)
                .args(["-bind-address", &format!("127.0.0.1:{up_port}"), "-country", &region])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
            {
                Ok(c) => c,
                Err(e) => {
                    if !is_stale() {
                        *lock_or_recover(&state_arc) = VpnState::Error(format!("Gagal menjalankan VPN cepat: {e}"));
                        Self::notify_ui(hwnd);
                    }
                    return;
                }
            };
            if !Self::install_child(&child_arc, &gen_arc, my_gen, proc) {
                return;
            }
            if let Err(e) = Self::wait_local_port(up_port, Duration::from_secs(15), &child_arc, &state_arc, &gen_arc, my_gen, hwnd) {
                if !is_stale() {
                    Self::kill_child(&child_arc);
                    *lock_or_recover(&state_arc) = VpnState::Error(e.into());
                    Self::notify_ui(hwnd);
                }
                return;
            }
            if !Self::set_route_if_current(
                &route_arc,
                &gen_arc,
                my_gen,
                Route::HttpProxy { host: "127.0.0.1".into(), port: up_port, auth_b64: None },
                &reactor,
            ) {
                return;
            }
            *lock_or_recover(&state_arc) = VpnState::Connecting(90);
            Self::notify_ui(hwnd);
            let fallback_loc = match region.as_str() {
                "AS" => "SG",
                "EU" => "NL",
                "AM" => "US",
                _ => "VPN",
            };
            let (ip, loc) = Self::probe_exit_ip(local_port)
                .map(|(ip, loc)| (ip, if loc.is_empty() { fallback_loc.into() } else { loc }))
                .unwrap_or_else(|| ("Terhubung".into(), fallback_loc.into()));
            if !is_stale() {
                *lock_or_recover(&state_arc) = VpnState::Connected { ip, loc };
                Self::notify_ui(hwnd);
            }
        });
    }

    fn start_warp(&self, data_dir: PathBuf, hwnd: isize) {
        if self.proxy_port == 0 {
            *lock_or_recover(&self.state) = VpnState::Error("Router proxy lokal gagal dibuat".into());
            Self::notify_ui(hwnd);
            return;
        }
        let my_gen = self.gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.set_route(Route::Direct);
        Self::kill_child(&self.child);
        let vpn_dir = data_dir.join("vpn");
        let need_dl = !vpn_dir.join("usque").join("usque.exe").is_file();
        *lock_or_recover(&self.state) = if need_dl { VpnState::Downloading } else { VpnState::Connecting(15) };
        Self::notify_ui(hwnd);

        let state_arc = self.state.clone();
        let route_arc = self.route.clone();
        let reactor = self.reactor.clone();
        let child_arc = self.child.clone();
        let gen_arc = self.gen.clone();
        let local_port = self.proxy_port;

        std::thread::spawn(move || {
            let is_stale = || gen_arc.load(Ordering::Acquire) != my_gen;
            let (exe, cfg) = match ensure_usque_installed(&vpn_dir) {
                Ok(p) => p,
                Err(e) => {
                    if !is_stale() {
                        *lock_or_recover(&state_arc) = VpnState::Error(e);
                        Self::notify_ui(hwnd);
                    }
                    return;
                }
            };
            if is_stale() {
                return;
            }
            let Ok(up_port) = free_loopback_port() else {
                if !is_stale() {
                    *lock_or_recover(&state_arc) = VpnState::Error("Gagal memilih port lokal".into());
                    Self::notify_ui(hwnd);
                }
                return;
            };
            *lock_or_recover(&state_arc) = VpnState::Connecting(30);
            Self::notify_ui(hwnd);
            let proc = match Command::new(&exe)
                .args(["l4-http-proxy", "-c", &cfg.to_string_lossy(), "-b", "127.0.0.1", "-p", &up_port.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
            {
                Ok(c) => c,
                Err(e) => {
                    if !is_stale() {
                        *lock_or_recover(&state_arc) = VpnState::Error(format!("Gagal menjalankan Cloudflare WARP: {e}"));
                        Self::notify_ui(hwnd);
                    }
                    return;
                }
            };
            if !Self::install_child(&child_arc, &gen_arc, my_gen, proc) {
                return;
            }
            if let Err(e) = Self::wait_local_port(up_port, Duration::from_secs(12), &child_arc, &state_arc, &gen_arc, my_gen, hwnd) {
                if !is_stale() {
                    Self::kill_child(&child_arc);
                    *lock_or_recover(&state_arc) = VpnState::Error(e.into());
                    Self::notify_ui(hwnd);
                }
                return;
            }
            if !Self::set_route_if_current(
                &route_arc,
                &gen_arc,
                my_gen,
                Route::HttpProxy { host: "127.0.0.1".into(), port: up_port, auth_b64: None },
                &reactor,
            ) {
                return;
            }
            *lock_or_recover(&state_arc) = VpnState::Connecting(85);
            Self::notify_ui(hwnd);
            let res = Self::probe_exit_ip(local_port);
            if is_stale() {
                return;
            }
            match res {
                Some((ip, _)) => *lock_or_recover(&state_arc) = VpnState::Connected { ip, loc: "WARP".into() },
                None => {
                    Self::kill_child(&child_arc);
                    Self::set_route_if_current(&route_arc, &gen_arc, my_gen, Route::Direct, &reactor);
                    *lock_or_recover(&state_arc) = VpnState::Error("Cloudflare WARP tidak merespons".into());
                }
            }
            Self::notify_ui(hwnd);
        });
    }

    /// Nyalakan Velora VPN mode Privasi (terowongan terenkripsi Tor, gratis tanpa akun, dukung pilih negara).
    pub fn start_tor(&self, data_dir: PathBuf, country: String, hwnd: isize) {
        if self.proxy_port == 0 {
            *lock_or_recover(&self.state) = VpnState::Error("Router proxy lokal gagal dibuat".into());
            Self::notify_ui(hwnd);
            return;
        }
        let my_gen = self.gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.set_route(Route::Direct);
        Self::kill_child(&self.child);
        let vpn_dir = data_dir.join("vpn");
        let need_dl = !vpn_dir.join("tor").join("tor.exe").is_file();
        *lock_or_recover(&self.state) = if need_dl { VpnState::Downloading } else { VpnState::Connecting(0) };
        Self::notify_ui(hwnd);

        let state_arc = self.state.clone();
        let route_arc = self.route.clone();
        let reactor = self.reactor.clone();
        let child_arc = self.child.clone();
        let gen_arc = self.gen.clone();
        let local_port = self.proxy_port;

        std::thread::spawn(move || {
            let is_stale = || gen_arc.load(Ordering::Acquire) != my_gen;
            let (tor_exe, geoip, geoip6) = match ensure_tor_installed(&vpn_dir) {
                Ok(t) => t,
                Err(e) => {
                    if !is_stale() {
                        *lock_or_recover(&state_arc) = VpnState::Error(e);
                        Self::notify_ui(hwnd);
                    }
                    return;
                }
            };
            if is_stale() {
                return;
            }
            *lock_or_recover(&state_arc) = VpnState::Connecting(5);
            Self::notify_ui(hwnd);

            let Ok(tor_port) = free_loopback_port() else {
                if !is_stale() {
                    *lock_or_recover(&state_arc) = VpnState::Error("Gagal memilih port lokal".into());
                    Self::notify_ui(hwnd);
                }
                return;
            };
            let tor_data = vpn_dir.join("tor-data");
            let _ = std::fs::create_dir_all(&tor_data);
            let q = |p: &Path| p.to_string_lossy().replace('\\', "/");
            let cc = country.trim().to_ascii_lowercase();
            let mut torrc = format!(
                "DataDirectory \"{}\"\nGeoIPFile \"{}\"\nGeoIPv6File \"{}\"\nSocksPort 0\nHTTPTunnelPort 127.0.0.1:{tor_port}\n",
                q(&tor_data),
                q(&geoip),
                q(&geoip6)
            );
            if cc.len() == 2 && cc.bytes().all(|b| b.is_ascii_lowercase()) {
                torrc.push_str(&format!("ExitNodes {{{cc}}}\nStrictNodes 0\n"));
            }
            let torrc_path = vpn_dir.join("torrc");
            if std::fs::write(&torrc_path, &torrc).is_err() {
                if !is_stale() {
                    *lock_or_recover(&state_arc) = VpnState::Error("Gagal menulis konfigurasi VPN".into());
                    Self::notify_ui(hwnd);
                }
                return;
            }
            let mut proc = match Command::new(&tor_exe)
                .args(["-f", &torrc_path.to_string_lossy()])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
            {
                Ok(c) => c,
                Err(e) => {
                    if !is_stale() {
                        *lock_or_recover(&state_arc) = VpnState::Error(format!("Gagal menjalankan mesin VPN: {e}"));
                        Self::notify_ui(hwnd);
                    }
                    return;
                }
            };
            let stdout = proc.stdout.take();
            if !Self::install_child(&child_arc, &gen_arc, my_gen, proc) {
                return;
            }

            // Batas bootstrap Tor 60 detik: bila macet di tengah jalan, hentikan child agar reader keluar.
            let done_boot = Arc::new(AtomicBool::new(false));
            {
                let done_w = done_boot.clone();
                let child_w = child_arc.clone();
                let gen_w = gen_arc.clone();
                std::thread::spawn(move || {
                    for _ in 0..120 {
                        if done_w.load(Ordering::Acquire) || gen_w.load(Ordering::Acquire) != my_gen {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    if !done_w.load(Ordering::Acquire) && gen_w.load(Ordering::Acquire) == my_gen {
                        Self::kill_child(&child_w);
                    }
                });
            }

            let mut ready = false;
            if let Some(out) = stdout {
                let reader = BufReader::new(out);
                for line in reader.lines().map_while(Result::ok) {
                    if is_stale() {
                        done_boot.store(true, Ordering::Release);
                        return;
                    }
                    if let Some(pct) = parse_tor_bootstrap(&line) {
                        if pct >= 100 {
                            ready = true;
                            break;
                        }
                        *lock_or_recover(&state_arc) = VpnState::Connecting(pct);
                        Self::notify_ui(hwnd);
                    }
                }
            }
            done_boot.store(true, Ordering::Release);
            if is_stale() {
                return;
            }
            if !ready {
                Self::kill_child(&child_arc);
                *lock_or_recover(&state_arc) = VpnState::Error("Koneksi VPN terputus saat menghubungkan".into());
                Self::notify_ui(hwnd);
                return;
            }
            if !Self::set_route_if_current(
                &route_arc,
                &gen_arc,
                my_gen,
                Route::HttpProxy { host: "127.0.0.1".into(), port: tor_port, auth_b64: None },
                &reactor,
            ) {
                return;
            }
            *lock_or_recover(&state_arc) = VpnState::Connecting(99);
            Self::notify_ui(hwnd);
            let (ip, raw_loc) = Self::probe_exit_ip(local_port)
                .unwrap_or_else(|| ("Terhubung".into(), if cc.is_empty() { "VPN".into() } else { cc.to_ascii_uppercase() }));
            let loc = if raw_loc.is_empty() || raw_loc.eq_ignore_ascii_case("T1") {
                lookup_geoip_file(&geoip, &ip).unwrap_or_else(|| if cc.is_empty() { "VPN".into() } else { cc.to_ascii_uppercase() })
            } else {
                raw_loc
            };
            if !is_stale() {
                *lock_or_recover(&state_arc) = VpnState::Connected { ip, loc };
                Self::notify_ui(hwnd);
            }
        });
    }

    /// Nyalakan VPN lewat Proxy Kustom (HTTP / SOCKS5 milik pengguna) tanpa restart browser.
    pub fn start_custom(&self, raw: &str, hwnd: isize) -> Result<(), &'static str> {
        if self.proxy_port == 0 {
            return Err("Router proxy lokal gagal dibuat");
        }
        let parsed = parse_custom_proxy(raw)?;
        let my_gen = self.gen.fetch_add(1, Ordering::AcqRel) + 1;
        Self::kill_child(&self.child);
        self.set_route(parsed);
        *lock_or_recover(&self.state) = VpnState::Connecting(50);
        Self::notify_ui(hwnd);

        let state_arc = self.state.clone();
        let route_arc = self.route.clone();
        let reactor = self.reactor.clone();
        let gen_arc = self.gen.clone();
        let local_port = self.proxy_port;
        std::thread::spawn(move || {
            let res = Self::probe_exit_ip(local_port);
            if gen_arc.load(Ordering::Acquire) != my_gen {
                return;
            }
            match res {
                Some((ip, loc)) => *lock_or_recover(&state_arc) = VpnState::Connected { ip, loc },
                None => {
                    Self::set_route_if_current(&route_arc, &gen_arc, my_gen, Route::Direct, &reactor);
                    *lock_or_recover(&state_arc) = VpnState::Error("Proxy kustom tidak merespons".into());
                }
            }
            Self::notify_ui(hwnd);
        });
        Ok(())
    }
}

impl Drop for VpnManager {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        self.stop();
        self.reactor.shutdown();
        if self.proxy_port != 0 {
            let _ = TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], self.proxy_port)),
                Duration::from_millis(50),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_custom_proxy_valid_dan_invalid() {
        assert_eq!(
            parse_custom_proxy("socks5://127.0.0.1:1080").unwrap(),
            Route::Socks5 { host: "127.0.0.1".into(), port: 1080, user: None, pass: None }
        );
        assert_eq!(
            parse_custom_proxy("socks5h://u:p@proxy.test:9050").unwrap(),
            Route::Socks5 { host: "proxy.test".into(), port: 9050, user: Some("u".into()), pass: Some("p".into()) }
        );
        assert_eq!(
            parse_custom_proxy("http://alice:secret@10.0.0.2:8080/").unwrap(),
            Route::HttpProxy { host: "10.0.0.2".into(), port: 8080, auth_b64: Some("YWxpY2U6c2VjcmV0".into()) }
        );
        assert_eq!(
            parse_custom_proxy("127.0.0.1:8888").unwrap(),
            Route::HttpProxy { host: "127.0.0.1".into(), port: 8888, auth_b64: None }
        );
        assert!(parse_custom_proxy("").is_err());
        assert!(parse_custom_proxy("ftp://1.2.3.4:21").is_err());
        assert!(parse_custom_proxy("http://host-no-port").is_err());
        assert!(parse_custom_proxy("http://127.0.0.1:80\r\nX: y").is_err());
    }

    #[test]
    fn parse_tor_bootstrap_dan_trace() {
        assert_eq!(parse_tor_bootstrap("Dec 24 11:51:00.000 [notice] Bootstrapped 45% (requesting_descriptors)"), Some(45));
        assert_eq!(parse_tor_bootstrap("Dec 24 11:51:10.000 [notice] Bootstrapped 100% (done): Done"), Some(100));
        assert_eq!(parse_tor_bootstrap("no bootstrap here"), None);
        assert_eq!(
            parse_cf_trace("fl=1\nip=172.234.92.148\nloc=JP\nwarp=off\n"),
            Some(("172.234.92.148".into(), "JP".into()))
        );
        assert_eq!(parse_cf_trace("loc=JP\n"), None);
    }

    #[test]
    fn validate_tar_paths_tolak_traversal() {
        assert!(validate_tar_paths("tor/tor.exe\ndata/geoip\n").is_ok());
        assert!(validate_tar_paths("../evil.exe\n").is_err());
        assert!(validate_tar_paths("/etc/passwd\n").is_err());
        assert!(validate_tar_paths("C:\\Windows\\evil.dll\n").is_err());
    }

    #[test]
    fn pin_mesin_vpn_https_dan_sha256() {
        assert!(OPERA_URL.starts_with("https://github.com/Alexey71/opera-proxy/releases/download/"));
        assert!(USQUE_URL.starts_with("https://github.com/Diniboy1123/usque/releases/download/"));
        assert_eq!(OPERA_SHA256.len(), 64);
        assert_eq!(USQUE_SHA256.len(), 64);
        assert_eq!(TOR_BUNDLE_SHA256.len(), 64);
        assert_eq!(TOR_SUMS_SHA256.len(), 64);
        assert!(OPERA_SHA256.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn lookup_geoip_cocok_dan_abaikan_komentar() {
        let sample = "# header\n1729206784,1729207295,US\n2886729728,2886795263,JP\n";
        assert_eq!(lookup_geoip_str(sample, "103.17.154.206").as_deref(), Some("US"));
        assert_eq!(lookup_geoip_str(sample, "1.1.1.1"), None);
        assert_eq!(lookup_geoip_str(sample, "not-an-ip"), None);
    }

    #[test]
    fn lookup_geoip_file_binary_search() {
        let dir = std::env::temp_dir().join(format!("velora-geoip-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("geoip");
        let content = concat!(
            "# GeoIP header line 1\n",
            "# GeoIP header line 2\n",
            "16777216,16777471,AU\n",
            "16778240,16779263,CN\n",
            "134744064,134744319,US\n",
            "1729206784,1729207295,US\n",
            "2886729728,2886795263,JP\n",
            "3758096384,3758096639,DE\n"
        );
        std::fs::write(&p, content).unwrap();
        assert_eq!(lookup_geoip_file(&p, "1.0.0.5").as_deref(), Some("AU"));
        assert_eq!(lookup_geoip_file(&p, "1.0.5.10").as_deref(), Some("CN"));
        assert_eq!(lookup_geoip_file(&p, "8.8.8.8").as_deref(), Some("US"));
        assert_eq!(lookup_geoip_file(&p, "103.17.154.206").as_deref(), Some("US"));
        assert_eq!(lookup_geoip_file(&p, "172.16.0.10").as_deref(), Some("JP"));
        assert_eq!(lookup_geoip_file(&p, "224.0.0.1").as_deref(), Some("DE"));
        assert_eq!(lookup_geoip_file(&p, "2.2.2.2"), None);
        assert_eq!(lookup_geoip_file(&p, "250.0.0.1"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_proxy_direct_dan_chain_live_switch() {
        // 1. Origin server lokal yang membalas "DIRECT_OK"
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin_port = origin.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in origin.incoming().flatten() {
                let mut b = [0u8; 512];
                let _ = s.read(&mut b);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nDIRECT_OK");
            }
        });

        // 2. Upstream proxy tiruan (seperti Tor HTTPTunnelPort) yang membalas "VPN_UPSTREAM"
        let up = TcpListener::bind("127.0.0.1:0").unwrap();
        let up_port = up.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in up.incoming().flatten() {
                let mut b = [0u8; 512];
                let _ = s.read(&mut b);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\nVPN_UPSTREAM");
            }
        });

        let mgr = VpnManager::new();
        let lp = mgr.proxy_port();
        assert!(lp > 0);

        let fetch = || {
            let mut c = TcpStream::connect(("127.0.0.1", lp)).unwrap();
            let req = format!("GET http://127.0.0.1:{origin_port}/hello HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n");
            c.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            c.read_to_string(&mut out).unwrap();
            out
        };

        // Route Direct -> langsung ke origin
        assert!(fetch().ends_with("DIRECT_OK"));

        // Switch LIVE ke upstream proxy (tanpa restart port!) -> membalas VPN_UPSTREAM
        mgr.set_route(Route::HttpProxy { host: "127.0.0.1".into(), port: up_port, auth_b64: None });
        assert!(fetch().ends_with("VPN_UPSTREAM"));

        // Bypass per-situs (Split Tunneling): host 127.0.0.1 masuk bypass -> langsung ke origin meski VPN aktif!
        mgr.set_bypass(&["127.0.0.1".into()]);
        assert!(fetch().ends_with("DIRECT_OK"));
        mgr.set_bypass(&[]);
        assert!(fetch().ends_with("VPN_UPSTREAM"));

        // Switch LIVE kembali ke Direct
        mgr.stop();
        assert!(fetch().ends_with("DIRECT_OK"));

        // Uji multiplex paralel (16 koneksi bersamaan melalui 1 thread reactor WSAPoll)
        let handles: Vec<_> = (0..16)
            .map(|_| {
                std::thread::spawn(move || {
                    let mut c = TcpStream::connect(("127.0.0.1", lp)).unwrap();
                    let req = format!("GET http://127.0.0.1:{origin_port}/p HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n");
                    c.write_all(req.as_bytes()).unwrap();
                    let mut out = String::new();
                    c.read_to_string(&mut out).unwrap();
                    assert!(out.ends_with("DIRECT_OK"));
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
    }

    #[test]
    fn kill_switch_blokir_trafik_saat_vpn_jatuh() {
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin_port = origin.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in origin.incoming().flatten() {
                let mut b = [0u8; 512];
                let _ = s.read(&mut b);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nDIRECT_OK");
            }
        });
        let mgr = VpnManager::new();
        let lp = mgr.proxy_port();
        let fetch = || {
            let mut c = TcpStream::connect(("127.0.0.1", lp)).unwrap();
            let req = format!("GET http://127.0.0.1:{origin_port}/ks HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n");
            c.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            c.read_to_string(&mut out).unwrap();
            out
        };

        // Aktifkan Kill-Switch (Route::Blocked): trafik non-bypass harus ditolak 503, tidak bocor ke DIRECT_OK!
        mgr.set_route(Route::Blocked);
        assert!(mgr.is_kill_switched());
        let resp = fetch();
        assert!(resp.starts_with("HTTP/1.1 503"), "harus 503 saat Kill-Switch aktif, dapat: {resp}");
        assert!(!resp.contains("DIRECT_OK"));

        // Situs yang memang di-bypass tetap boleh langsung
        mgr.set_bypass(&["127.0.0.1".into()]);
        assert!(fetch().ends_with("DIRECT_OK"));
        mgr.set_bypass(&[]);

        // Matikan Kill-Switch lewat stop() -> kembali ke Direct normal
        mgr.stop();
        assert!(!mgr.is_kill_switched());
        assert!(fetch().ends_with("DIRECT_OK"));
    }

    #[test]
    fn normalize_profile_dan_bypass_host() {
        assert_eq!(normalize_profile(""), "fast:AS");
        assert_eq!(normalize_profile("sg"), "fast:AS");
        assert_eq!(normalize_profile("nl"), "fast:EU");
        assert_eq!(normalize_profile("us"), "fast:AM");
        assert_eq!(normalize_profile("jp"), "tor:jp");
        assert_eq!(normalize_profile("warp"), "warp");
        assert_eq!(normalize_profile("fast:eu"), "fast:EU");
        assert_eq!(normalize_profile("tor:DE"), "tor:de");

        let list = vec!["bca.co.id".into(), "youtube.com".into()];
        assert!(is_host_bypassed("bca.co.id", &list));
        assert!(is_host_bypassed("klik.bca.co.id", &list));
        assert!(is_host_bypassed("WWW.YOUTUBE.COM.", &list));
        assert!(!is_host_bypassed("notyoutube.com", &list));
        assert!(!is_host_bypassed("ip8.com", &list));
        // Proxy https:// (tanpa TLS-to-proxy) harus ditolak agar kredensial tidak bocor plaintext.
        assert!(parse_custom_proxy("https://user:pass@proxy.example.com:8443").is_err());
        // Plain-HTTP rewrite harus memaksa Connection: close dan membuang Proxy-Authorization.
        let req = b"GET http://example.com/a HTTP/1.1\r\nHost: example.com\r\nConnection: keep-alive\r\nProxy-Authorization: Basic secret\r\n\r\n";
        let (_, _, rebuilt) = rewrite_origin_form(req, b"").unwrap();
        let text = String::from_utf8_lossy(&rebuilt);
        assert!(text.contains("Connection: close\r\n"));
        assert!(!text.to_ascii_lowercase().contains("keep-alive"));
        assert!(!text.to_ascii_lowercase().contains("proxy-authorization"));
    }
}
