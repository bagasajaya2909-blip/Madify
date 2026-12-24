//! Velora VPN: router proxy lokal bawaan (Rust murni, ganti ON/OFF & negara secara langsung tanpa restart)
//! didukung oleh terowongan terenkripsi Tor resmi (multi-negara gratis tanpa akun) dan Proxy Kustom (HTTP/SOCKS5).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TOR_DL_API: &str = "https://aus1.torproject.org/torbrowser/update_3/release/downloads.json";

/// Daftar negara tujuan Velora VPN (kode ISO-3166 huruf kecil, nama tampilan).
pub const COUNTRIES: [(&str, &str); 10] = [
    ("", "Otomatis (Tercepat)"),
    ("sg", "Singapura"),
    ("jp", "Jepang"),
    ("us", "Amerika Serikat"),
    ("nl", "Belanda"),
    ("de", "Jerman"),
    ("gb", "Inggris"),
    ("fr", "Prancis"),
    ("ca", "Kanada"),
    ("ch", "Swiss"),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Direct,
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
    } else if let Some(r) = low.strip_prefix("http://").or_else(|| low.strip_prefix("https://")) {
        (false, &s[s.len() - r.len()..])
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

/// Cari kode negara asli (ISO-3166 2 huruf, mis. "US", "JP", "SG") dari basis data `geoip` Tor
/// ketika Cloudflare mengembalikan `loc=T1` (kode generik untuk node keluar Tor).
pub fn lookup_geoip_str(content: &str, ip: &str) -> Option<String> {
    let addr: std::net::Ipv4Addr = ip.trim().parse().ok()?;
    let n = u32::from(addr);
    for line in content.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.split(',');
        let start: u32 = it.next()?.parse().ok()?;
        let end: u32 = it.next()?.parse().ok()?;
        if n < start {
            break;
        }
        if n <= end {
            let cc = it.next()?.trim();
            if cc.len() == 2 && cc.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Some(cc.to_ascii_uppercase());
            }
        }
    }
    None
}

fn lookup_geoip_file(geoip_path: &Path, ip: &str) -> Option<String> {
    let content = std::fs::read_to_string(geoip_path).ok()?;
    lookup_geoip_str(&content, ip)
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

fn ensure_tor_installed(vpn_dir: &Path) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let tor_exe = vpn_dir.join("tor").join("tor.exe");
    let geoip = vpn_dir.join("data").join("geoip");
    let geoip6 = vpn_dir.join("data").join("geoip6");
    if tor_exe.is_file() && geoip.is_file() {
        return Ok((tor_exe, geoip, geoip6));
    }
    std::fs::create_dir_all(vpn_dir).map_err(|e| e.to_string())?;
    let raw_meta = crate::google::http_max("GET", TOR_DL_API, "", &[], 256_000)?;
    let v: serde_json::Value = serde_json::from_slice(&raw_meta).map_err(|_| "Gagal membaca versi Tor".to_string())?;
    let ver = v.get("version").and_then(|x| x.as_str()).ok_or_else(|| "Versi Tor tidak ditemukan".to_string())?.trim();
    if ver.is_empty() || !ver.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return Err("Format versi Tor tidak valid".into());
    }
    let fname = format!("tor-expert-bundle-windows-x86_64-{ver}.tar.gz");
    let base = format!("https://dist.torproject.org/torbrowser/{ver}");
    let sums_raw = crate::google::http_max("GET", &format!("{base}/sha256sums-signed-build.txt"), "", &[], 256_000)?;
    let sums_str = std::str::from_utf8(&sums_raw).map_err(|_| "Berkas checksum Tor tidak valid".to_string())?;
    let expected = parse_sha256_for_asset(sums_str, &fname).ok_or_else(|| "Checksum Tor tidak ditemukan".to_string())?;
    let archive = crate::google::http_max("GET", &format!("{base}/{fname}"), "", &[], 64_000_000)?;
    let got: String = crate::google::sha256(&archive).iter().map(|b| format!("{b:02x}")).collect();
    if !got.eq_ignore_ascii_case(&expected) {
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
    let mut last_err = std::io::Error::new(std::io::ErrorKind::NotFound, "no address");
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

type ActiveConns = Arc<Mutex<Vec<(u64, TcpStream, TcpStream)>>>;

struct ConnGuard {
    id: u64,
    conns: ActiveConns,
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        lock_or_recover(&self.conns).retain(|(id, _, _)| *id != self.id);
    }
}

fn close_active_conns(conns: &ActiveConns) {
    let list = std::mem::take(&mut *lock_or_recover(conns));
    for (_, a, b) in list {
        let _ = a.shutdown(Shutdown::Both);
        let _ = b.shutdown(Shutdown::Both);
    }
}

fn pipe_both_tracked(a: TcpStream, b: TcpStream, conns: &ActiveConns, next_id: &AtomicU64) {
    let id = next_id.fetch_add(1, Ordering::Relaxed);
    let _guard = if let (Ok(ca), Ok(cb)) = (a.try_clone(), b.try_clone()) {
        lock_or_recover(conns).push((id, ca, cb));
        Some(ConnGuard { id, conns: conns.clone() })
    } else {
        None
    };
    pipe_both(a, b);
}

fn pipe_both(mut a: TcpStream, mut b: TcpStream) {
    let _ = a.set_read_timeout(None);
    let _ = b.set_read_timeout(None);
    let (Ok(mut a2), Ok(mut b2)) = (a.try_clone(), b.try_clone()) else { return };
    let t = std::thread::spawn(move || {
        let _ = std::io::copy(&mut a2, &mut b2);
        let _ = b2.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut b, &mut a);
    let _ = a.shutdown(Shutdown::Write);
    let _ = t.join();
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
    let mut rebuilt = Vec::with_capacity(head_bytes.len() + rest_body.len());
    let _ = write!(rebuilt, "{method} {origin_path} {ver}\r\n");
    for line in lines {
        if line.is_empty() {
            break;
        }
        if line.to_ascii_lowercase().starts_with("proxy-connection:") {
            continue;
        }
        rebuilt.extend_from_slice(line.as_bytes());
        rebuilt.extend_from_slice(b"\r\n");
    }
    rebuilt.extend_from_slice(b"\r\n");
    rebuilt.extend_from_slice(rest_body);
    Some((host, port, rebuilt))
}

fn handle_client(mut client: TcpStream, route_lock: &RwLock<Route>, conns: &ActiveConns, next_id: &AtomicU64) {
    let _ = client.set_nodelay(true);
    let Some((head_end, buf)) = read_http_head(&mut client) else { return };
    let first_line = std::str::from_utf8(&buf[..head_end]).ok().and_then(|s| s.lines().next()).unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let route = route_lock.read().map(|g| g.clone()).unwrap_or(Route::Direct);

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = parse_host_port(target, 443) else {
            let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            return;
        };
        match route {
            Route::Direct => match connect_timeout(&host, port, Duration::from_secs(15)) {
                Ok(mut up) => {
                    if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_err() {
                        return;
                    }
                    if buf.len() > head_end && up.write_all(&buf[head_end..]).is_err() {
                        return;
                    }
                    pipe_both_tracked(client, up, conns, next_id);
                }
                Err(_) => {
                    let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                }
            },
            Route::HttpProxy { host: ph, port: pp, auth_b64 } => match connect_timeout(&ph, pp, Duration::from_secs(15)) {
                Ok(mut up) => {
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
                    pipe_both_tracked(client, up, conns, next_id);
                }
                Err(_) => {
                    let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                }
            },
            Route::Socks5 { host: ph, port: pp, user, pass } => {
                match socks5_connect(&ph, pp, user.as_deref(), pass.as_deref(), &host, port) {
                    Ok(mut up) => {
                        if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_err() {
                            return;
                        }
                        if buf.len() > head_end && up.write_all(&buf[head_end..]).is_err() {
                            return;
                        }
                        pipe_both_tracked(client, up, conns, next_id);
                    }
                    Err(_) => {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                    }
                }
            }
        }
    } else {
        match route {
            Route::HttpProxy { host: ph, port: pp, auth_b64 } => match connect_timeout(&ph, pp, Duration::from_secs(15)) {
                Ok(mut up) => {
                    let head = match auth_b64 {
                        Some(ref a) => inject_proxy_auth(&buf[..head_end], a),
                        None => buf[..head_end].to_vec(),
                    };
                    if up.write_all(&head).is_err() || up.write_all(&buf[head_end..]).is_err() {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                        return;
                    }
                    pipe_both_tracked(client, up, conns, next_id);
                }
                Err(_) => {
                    let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                }
            },
            Route::Direct => {
                let Some((host, port, rebuilt)) = rewrite_origin_form(&buf[..head_end], &buf[head_end..]) else {
                    let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
                    return;
                };
                match connect_timeout(&host, port, Duration::from_secs(15)) {
                    Ok(mut up) => {
                        if up.write_all(&rebuilt).is_err() {
                            return;
                        }
                        pipe_both_tracked(client, up, conns, next_id);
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
                match socks5_connect(&ph, pp, user.as_deref(), pass.as_deref(), &host, port) {
                    Ok(mut up) => {
                        if up.write_all(&rebuilt).is_err() {
                            return;
                        }
                        pipe_both_tracked(client, up, conns, next_id);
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
    conns: ActiveConns,
    state: Arc<Mutex<VpnState>>,
    child: Arc<Mutex<Option<Child>>>,
    gen: Arc<AtomicU64>,
}

impl VpnManager {
    pub fn new() -> Self {
        let route = Arc::new(RwLock::new(Route::Direct));
        let conns: ActiveConns = Arc::new(Mutex::new(Vec::new()));
        let next_id = Arc::new(AtomicU64::new(1));
        let listener = TcpListener::bind("127.0.0.1:0").ok();
        let proxy_port = listener.as_ref().and_then(|l| l.local_addr().ok()).map_or(0, |a| a.port());
        if let Some(l) = listener {
            let r = route.clone();
            let c = conns.clone();
            let n = next_id.clone();
            std::thread::spawn(move || {
                for stream in l.incoming().flatten() {
                    let (r2, c2, n2) = (r.clone(), c.clone(), n.clone());
                    std::thread::spawn(move || handle_client(stream, &r2, &c2, &n2));
                }
            });
        }
        Self {
            proxy_port,
            route,
            conns,
            state: Arc::new(Mutex::new(VpnState::Off)),
            child: Arc::new(Mutex::new(None)),
            gen: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn proxy_port(&self) -> u16 {
        self.proxy_port
    }

    pub fn state(&self) -> VpnState {
        lock_or_recover(&self.state).clone()
    }

    fn set_route(&self, next: Route) {
        if let Ok(mut g) = self.route.write() {
            *g = next;
        }
        // Putus segera koneksi keep-alive lama agar tab yang sudah terbuka langsung memakai rute baru tanpa restart.
        close_active_conns(&self.conns);
    }

    fn kill_child(child_slot: &Mutex<Option<Child>>) {
        if let Some(mut c) = lock_or_recover(child_slot).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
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

    /// Nyalakan Velora VPN bawaan (terowongan terenkripsi Tor, gratis tanpa akun, dukung pilih negara).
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
        let conns_arc = self.conns.clone();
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
            if is_stale() {
                let _ = proc.kill();
                let _ = proc.wait();
                return;
            }
            *lock_or_recover(&child_arc) = Some(proc);

            let mut ready = false;
            if let Some(out) = stdout {
                let reader = BufReader::new(out);
                for line in reader.lines().map_while(Result::ok) {
                    if is_stale() {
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
            if is_stale() {
                return;
            }
            if !ready {
                Self::kill_child(&child_arc);
                *lock_or_recover(&state_arc) = VpnState::Error("Koneksi VPN terputus saat menghubungkan".into());
                Self::notify_ui(hwnd);
                return;
            }
            if let Ok(mut g) = route_arc.write() {
                *g = Route::HttpProxy { host: "127.0.0.1".into(), port: tor_port, auth_b64: None };
            }
            close_active_conns(&conns_arc);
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
        let gen_arc = self.gen.clone();
        let local_port = self.proxy_port;
        std::thread::spawn(move || {
            let res = Self::probe_exit_ip(local_port);
            if gen_arc.load(Ordering::Acquire) != my_gen {
                return;
            }
            match res {
                Some((ip, loc)) => *lock_or_recover(&state_arc) = VpnState::Connected { ip, loc },
                None => *lock_or_recover(&state_arc) = VpnState::Error("Proxy kustom tidak merespons".into()),
            }
            Self::notify_ui(hwnd);
        });
        Ok(())
    }
}

impl Drop for VpnManager {
    fn drop(&mut self) {
        self.stop();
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
    fn lookup_geoip_cocok_dan_abaikan_komentar() {
        let sample = "# header\n1729206784,1729207295,US\n2886729728,2886795263,JP\n";
        assert_eq!(lookup_geoip_str(sample, "103.17.154.206").as_deref(), Some("US"));
        assert_eq!(lookup_geoip_str(sample, "1.1.1.1"), None);
        assert_eq!(lookup_geoip_str(sample, "not-an-ip"), None);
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

        // Switch LIVE kembali ke Direct
        mgr.stop();
        assert!(fetch().ends_with("DIRECT_OK"));
    }
}
