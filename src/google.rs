//! Login Google (OAuth 2.0 untuk aplikasi desktop, dengan PKCE).
//! Login dibuka di browser bawaan pengguna, karena Google menolak login dari browser tertanam.
//! Token hanya dipakai sekali untuk mengambil profil, lalu dibuang; tidak pernah ditulis ke disk.
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::*;

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    pub email: String,
}

pub struct Config {
    id: String,
    secret: String,
    auth: String,
    token: String,
    user: String,
}

/// google.json yang ditanam saat build (kosong bila tidak ada), supaya pengguna tidak perlu menyiapkan apa pun.
static BUILT_IN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/google.json"));

fn parse_config(raw: &[u8]) -> Option<Config> {
    let v: serde_json::Value = serde_json::from_slice(raw).ok()?;
    let v = v.get("installed")?;
    Some(Config {
        id: v.get("client_id")?.as_str()?.into(),
        secret: v.get("client_secret").and_then(|s| s.as_str()).unwrap_or("").into(),
        auth: "https://accounts.google.com/o/oauth2/v2/auth".into(),
        token: "https://oauth2.googleapis.com/token".into(),
        user: "https://openidconnect.googleapis.com/v1/userinfo".into(),
    })
}

/// Baca Client ID: utamakan google.json yang ditanam saat build. Folder data tidak dipakai
/// (bisa ditulis proses lain). Cadangan: google.json di samping exe, sesuai README.
pub fn config(_dir: &Path) -> Option<Config> {
    if let Some(c) = parse_config(BUILT_IN) {
        return Some(c);
    }
    let exe = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("google.json")))?;
    parse_config(&std::fs::read(exe).ok()?)
}

fn allow_loopback_http() -> bool {
    cfg!(test) || option_env!("VELORA_UJI_UPDATE").is_some()
}

fn allowed_picture_url(url: &str) -> bool {
    let Ok(u) = split_url(url) else { return false };
    if !u.tls {
        return allow_loopback_http()
            && (u.host.eq_ignore_ascii_case("localhost") || u.host == "127.0.0.1" || u.host == "::1");
    }
    let host = u.host.to_ascii_lowercase();
    host == "googleusercontent.com" || host.ends_with(".googleusercontent.com")
}

fn b64url(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn random() -> Result<String, String> {
    let mut b = [0u8; 32];
    match unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok() {
        true => Ok(b64url(&b)),
        false => Err("angka acak".into()),
    }
}

pub fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    let status = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(status.is_ok(), "BCryptGenRandom gagal: {status:?}");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256(s: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, s, &mut out) };
    assert!(status.is_ok(), "BCryptHash SHA-256 gagal: {status:?}");
    out
}

/// Hitung SHA-256 secara streaming (buffer 64 KB) tanpa memuat seluruh berkas ke RAM.
/// Mengembalikan `(digest, total_bytes, head_2_bytes)`.
pub fn sha256_reader<R: Read>(r: &mut R, max_bytes: usize) -> Result<([u8; 32], usize, [u8; 2]), String> {
    struct HashGuard(BCRYPT_HASH_HANDLE);
    impl Drop for HashGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                let _ = unsafe { BCryptDestroyHash(self.0) };
            }
        }
    }
    unsafe {
        let mut h = BCRYPT_HASH_HANDLE::default();
        BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, None, None, 0).ok().map_err(|e| e.to_string())?;
        let _guard = HashGuard(h);
        let mut buf = [0u8; 65_536];
        let mut total = 0usize;
        let mut head = [0u8; 2];
        loop {
            let n = r.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            if total < 2 {
                let take = (2 - total).min(n);
                head[total..total + take].copy_from_slice(&buf[..take]);
            }
            total = total.saturating_add(n);
            if total > max_bytes {
                return Err("berkas terlalu besar".into());
            }
            BCryptHashData(h, &buf[..n], 0).ok().map_err(|e| e.to_string())?;
        }
        let mut out = [0u8; 32];
        BCryptFinishHash(h, &mut out, 0).ok().map_err(|e| e.to_string())?;
        Ok((out, total, head))
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(if b[i] == b'+' { b' ' } else { b[i] });
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct H(*mut c_void);
impl Drop for H {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Url<'a> {
    host: &'a str,
    port: u16,
    path: String,
    tls: bool,
}

fn split_url(url: &str) -> Result<Url<'_>, &'static str> {
    let (scheme, rest) = url.split_once("://").ok_or("alamat")?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let cut = rest.find(['/', '?']).unwrap_or(rest.len());
    let (auth, tail) = rest.split_at(cut);
    if auth.is_empty()
        || auth.contains('@')
        || auth.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || tail.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err("alamat");
    }
    let (host, port_s) = if let Some(after) = auth.strip_prefix('[') {
        let end = after.find(']').ok_or("alamat")?;
        let h = &after[..end];
        let rem = &after[end + 1..];
        let p = if rem.is_empty() {
            None
        } else {
            Some(rem.strip_prefix(':').ok_or("port")?)
        };
        (h, p)
    } else {
        match auth.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (auth, None),
        }
    };
    if host.is_empty() || (!auth.starts_with('[') && host.contains(':')) {
        return Err("alamat");
    }
    let tls = match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => {
            let local = allow_loopback_http()
                && (host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1");
            if !local {
                return Err("skema");
            }
            false
        }
        _ => return Err("skema"),
    };
    let port = match port_s {
        Some(p) => {
            let n: u16 = p.parse().map_err(|_| "port")?;
            if n == 0 {
                return Err("port");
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
    Ok(Url { host, port, path, tls })
}

pub fn http(method: &str, url: &str, headers: &str, body: &[u8]) -> Result<Vec<u8>, String> {
    http_max(method, url, headers, body, 20_000_000)
}

pub fn http_max(method: &str, url: &str, headers: &str, body: &[u8], max: usize) -> Result<Vec<u8>, String> {
    let u = split_url(url)?;
    let e = |e: windows::core::Error| e.to_string();
    unsafe {
        // SAFETY: handle WinHTTP ditutup oleh Drop `H`; buffer body hanya dibaca selama SendRequest.
        let s = H(WinHttpOpen(w!("Velora"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if s.0.is_null() {
            return Err("sesi".into());
        }
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_ne_bytes();
        WinHttpSetOption(Some(s.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy)).map_err(e)?;
        let _ = WinHttpSetTimeouts(s.0, 10_000, 10_000, 30_000, 30_000);
        let c = H(WinHttpConnect(s.0, &HSTRING::from(u.host), u.port, 0));
        if c.0.is_null() {
            return Err("koneksi".into());
        }
        let flags = if u.tls { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let r = H(WinHttpOpenRequest(
            c.0, &HSTRING::from(method), &HSTRING::from(&u.path),
            PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags,
        ));
        if r.0.is_null() {
            return Err("koneksi".into());
        }
        if headers.lines().any(|l| l.trim_start().to_ascii_lowercase().starts_with("authorization:")) {
            let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
            WinHttpSetOption(Some(r.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never)).map_err(e)?;
        }
        let h: Vec<u16> = headers.encode_utf16().collect();
        let data = (!body.is_empty()).then_some(body.as_ptr() as *const c_void);
        let body_len = u32::try_from(body.len()).map_err(|_| "terlalu besar".to_string())?;
        WinHttpSendRequest(r.0, (!h.is_empty()).then_some(&h[..]), data, body_len, body_len, 0).map_err(e)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(e)?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(
            r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(),
            Some(&mut code as *mut _ as *mut _), &mut n, std::ptr::null_mut(),
        )
        .map_err(e)?;
        if code != 200 {
            return Err(format!("HTTP {code}"));
        }
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let mut got = 0;
            WinHttpReadData(r.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got).map_err(e)?;
            if got == 0 {
                break;
            }
            out.extend_from_slice(&buf[..got as usize]);
            if out.len() > max {
                return Err("jawaban terlalu besar".into());
            }
        }
        Ok(out)
    }
}

fn param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('=')).map(dec)
}

/// Tunggu browser kembali ke alamat lokal membawa kode login.
fn wait_code(l: &TcpListener, state: &str, stop: &AtomicBool) -> Result<String, String> {
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    let end = Instant::now() + Duration::from_secs(300);
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        let mut c = match l.accept() {
            Ok((c, _)) => c,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        let _ = c.set_nonblocking(false);
        let _ = c.set_read_timeout(Some(Duration::from_secs(3)));
        let (mut req, mut buf) = (Vec::new(), [0u8; 2048]);
        while req.len() < 16_384 && !req.windows(4).any(|w| w == b"\r\n\r\n") {
            match c.read(&mut buf) {
                Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                _ => break,
            }
        }
        let text = String::from_utf8_lossy(&req).into_owned();
        let query = text.split_whitespace().nth(1).and_then(|p| p.split_once('?')).map_or("", |p| p.1);
        // Permintaan tanpa state yang cocok (favicon, situs lain) diabaikan.
        let ours = param(query, "state").as_deref() == Some(state);
        let code = if ours { param(query, "code") } else { None };
        let msg = if code.is_some() {
            "Velora: OK. You can close this tab. / Tab ini boleh ditutup."
        } else if ours {
            "Velora: Login cancelled. / Login dibatalkan."
        } else {
            "Velora"
        };
        let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{msg}", msg.len());
        let _ = c.flush();
        let _ = c.shutdown(std::net::Shutdown::Write);
        if ours {
            return code.ok_or_else(|| "ditolak".into());
        }
    }
    Err("waktu habis".into())
}

/// Jalankan seluruh alur login. `open` membuka alamat di browser pengguna.
/// Hasilnya akun dan isi berkas foto (boleh kosong).
pub fn login(cfg: &Config, stop: &AtomicBool, open: impl FnOnce(&str)) -> Result<(Account, Vec<u8>), String> {
    let l = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let back = format!("http://127.0.0.1:{}", l.local_addr().map_err(|e| e.to_string())?.port());
    let (state, verifier) = (random()?, random()?);
    open(&format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope=openid%20email%20profile&state={state}&code_challenge={}&code_challenge_method=S256&prompt=select_account",
        cfg.auth, enc(&cfg.id), enc(&back), b64url(&sha256(verifier.as_bytes())),
    ));
    let code = wait_code(&l, &state, stop)?;
    let form = format!(
        "client_id={}&client_secret={}&code={}&code_verifier={verifier}&grant_type=authorization_code&redirect_uri={}",
        enc(&cfg.id), enc(&cfg.secret), enc(&code), enc(&back),
    );
    let raw = http("POST", &cfg.token, "Content-Type: application/x-www-form-urlencoded", form.as_bytes())?;
    let v: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    let token = v.get("access_token").and_then(|t| t.as_str()).ok_or("token")?;
    if token.is_empty() || token.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("token".into());
    }
    let raw = http("GET", &cfg.user, &format!("Authorization: Bearer {token}"), &[])?;
    let u: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    let get = |k: &str| u.get(k).and_then(|t| t.as_str()).unwrap_or("").to_string();
    let (name, email, pic) = (get("name"), get("email"), get("picture"));
    let name = if name.is_empty() { email.clone() } else { name };
    if name.is_empty() {
        return Err("profil kosong".into());
    }
    let photo = if pic.is_empty() || !allowed_picture_url(&pic) {
        vec![]
    } else {
        http_max("GET", &pic, "", &[], 2_000_000).unwrap_or_default()
    };
    Ok((Account { name, email }, photo))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urai_url_http() {
        assert_eq!(split_url("https://example.com?a=1#frag"), Ok(Url { host: "example.com", port: 443, path: "/?a=1".into(), tls: true }));
        assert_eq!(split_url("https://[::1]:8443/x"), Ok(Url { host: "::1", port: 8443, path: "/x".into(), tls: true }));
        assert_eq!(split_url("http://127.0.0.1:8080/cb?code=1"), Ok(Url { host: "127.0.0.1", port: 8080, path: "/cb?code=1".into(), tls: false }));
        assert_eq!(split_url("http://localhost/x"), Ok(Url { host: "localhost", port: 80, path: "/x".into(), tls: false }));
        assert_eq!(split_url("http://[::1]:9000"), Ok(Url { host: "::1", port: 9000, path: "/".into(), tls: false }));
        assert!(split_url("http://example.com/x").is_err());
        assert!(split_url("ftp://example.com/x").is_err());
        assert!(split_url("https://example.com:0/x").is_err());
        assert!(split_url("https://example.com:abc/x").is_err());
        assert!(split_url("https://user@example.com/x").is_err());
        assert!(split_url("https://::1/x").is_err());
        assert!(allowed_picture_url("https://lh3.googleusercontent.com/a/photo"));
        assert!(!allowed_picture_url("https://evil.example/a.png"));
        assert!(!allowed_picture_url("http://lh3.googleusercontent.com/a"));
        assert!(allowed_picture_url("http://127.0.0.1:9/foto"));
    }

    #[test]
    fn penyandian() {
        // Contoh resmi PKCE dari RFC 7636 lampiran B.
        assert_eq!(b64url(&sha256(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(dec("4%2F0Ab+c%zz"), "4/0Ab c%zz");
        assert_eq!(enc("a b/ñ"), "a%20b%2F%C3%B1");
    }

    /// Alur penuh memakai server tiruan lokal sebagai pengganti Google.
    #[test]
    fn alur_login_tiruan() {
        let srv = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", srv.local_addr().unwrap());
        let pic = format!("{base}/foto");
        let server = std::thread::spawn(move || {
            let mut seen = vec![];
            for _ in 0..3 {
                let (mut c, _) = srv.accept().unwrap();
                let (mut req, mut buf) = (String::new(), [0u8; 4096]);
                loop {
                    let n = c.read(&mut buf).unwrap();
                    req.push_str(&String::from_utf8_lossy(&buf[..n]));
                    let done = req.split_once("\r\n\r\n").is_some_and(|(h, b)| {
                        let len = h.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |v| v.trim().parse().unwrap());
                        b.len() >= len
                    });
                    if done || n == 0 {
                        break;
                    }
                }
                let body = if req.starts_with("POST /token") {
                    r#"{"access_token":"rahasia"}"#.to_string()
                } else if req.starts_with("GET /user") {
                    format!(r#"{{"name":"Uji Coba","email":"uji@contoh.test","picture":"{pic}"}}"#)
                } else {
                    "GAMBAR".into()
                };
                write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                seen.push(req);
            }
            seen
        });
        let cfg = Config {
            id: "id-uji".into(), secret: "s".into(), auth: "http://x/auth".into(), token: format!("{base}/token"), user: format!("{base}/user"),
        };
        let r = login(&cfg, &AtomicBool::new(false), |url| {
            let q = url.split_once('?').unwrap().1.to_string();
            std::thread::spawn(move || {
                let (back, state) = (param(&q, "redirect_uri").unwrap(), param(&q, "state").unwrap());
                // state palsu harus diabaikan
                let _ = http("GET", &format!("{back}/?state=palsu&code=jahat"), "", &[]);
                http("GET", &format!("{back}/?state={state}&code=4%2Fkode"), "", &[]).unwrap();
            });
        });
        let (a, photo) = r.unwrap();
        assert_eq!((a.name.as_str(), a.email.as_str(), &photo[..]), ("Uji Coba", "uji@contoh.test", &b"GAMBAR"[..]));
        let seen = server.join().unwrap();
        assert!(seen[0].contains("code=4%2Fkode") && seen[0].contains("code_verifier="));
        assert!(seen[1].contains("Authorization: Bearer rahasia"));
    }
}
