//! Data tersimpan (pengaturan, bookmark, riwayat, sesi), pengurai alamat, dan daftar blokir.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

pub const HISTORY_MAX: usize = 5000;

pub const ENGINES: [(&str, &str); 5] = [
    ("Google", "https://www.google.com/search?q="),
    ("DuckDuckGo", "https://duckduckgo.com/?q="),
    ("Bing", "https://www.bing.com/search?q="),
    ("Brave", "https://search.brave.com/search?q="),
    ("Ecosia", "https://www.ecosia.org/search?q="),
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub engine: usize,
    pub adblock: bool,
    /// Detik sebelum tab yang tidak aktif ditidurkan.
    pub sleep_secs: u64,
    /// Menit sebelum tab tidur dilepas total dari memori. 0 = tidak pernah.
    pub discard_min: u64,
    pub restore: bool,
    pub bookmark_bar: bool,
    /// "tema:N" atau "file:nama-berkas" di folder data.
    pub wallpaper: String,
    pub accent: usize,
    /// 0 = ikut Windows, 1 = gelap, 2 = terang.
    pub mode: u8,
    /// Wallpaper Kawah mengikuti memori dan jam.
    pub live_wall: bool,
    /// MB; di atas ini tab lain langsung ditidurkan. 0 = tanpa batas.
    pub mem_limit: u64,
    /// Menit sampai Tab Bara hangus.
    pub burn_min: u64,
    /// Urutan di `lang::LANGS`; 0 = Inggris.
    pub lang: usize,
    /// Urutan di `ui::DNS`, dan alamat DoH ketikan sendiri.
    pub dns: usize,
    pub dns_own: String,
    /// Tanya GitHub apakah ada versi baru.
    pub updates: bool,
    /// Sambutan pertama kali sudah dilewati.
    pub welcomed: bool,
    /// Tab berjajar ke bawah di sisi kiri.
    pub side_tabs: bool,
    /// Mode pengembang di halaman Ekstensi (muat folder dan berkas .crx lokal).
    pub dev_ext: bool,
    /// Jumlah koneksi paralel unduhan Turbo ala IDM (0 = mati, 4 / 8 / 16).
    pub dl_conns: u8,
    /// Batas kecepatan Unduhan Turbo dalam KB/detik (0 = tanpa batas, 1024 = 1 MB/s, dst.).
    pub dl_limit_kb: u64,
    /// Batas jumlah unduhan aktif bersamaan (0 = tanpa batas, 1..=4; sisanya otomatis antre).
    pub dl_max_active: u8,
    /// Otomatis rapikan berkas yang sudah selesai diunduh ke subfolder jenis berkas (Video, Audio, Arsip, Dokumen, Program, Gambar).
    pub dl_auto_sort: bool,
    /// Sertakan subtitle otomatis (ID/EN) saat mengunduh video via `yt-dlp`.
    pub dl_yt_subs: bool,
    /// Otomatis tingkatkan tautan `http://` ke `https://` (kecuali localhost/LAN).
    pub https_only: bool,
    /// Otomatis bersihkan parameter pelacak (`utm_*`, `fbclid`, `gclid`, `si`, dll.) dari URL.
    pub strip_tracking: bool,
    /// Tingkat pencegahan pelacakan WebView2: 0 = Mati, 1 = Dasar, 2 = Seimbang, 3 = Ketat.
    pub tracking_level: u8,
    /// Isi otomatis formulir bawaan WebView2.
    pub autofill: bool,
    /// Simpan kata sandi bawaan WebView2.
    pub save_pass: bool,
    /// Tampilkan pratinjau URL tujuan di pojok kiri bawah saat kursor mengarah ke tautan.
    pub status_bar: bool,
    /// Simpan cache di RAM untuk mengurangi penulisan SSD (berlaku setelah mulai ulang).
    pub ram_cache: bool,
    /// Batas jumlah proses renderer Chromium (0 = bawaan, 2 / 3 / 5; berlaku setelah mulai ulang).
    pub proc_limit: u8,
    /// Mode akselerasi GPU: 0 = Otomatis (pakai saat butuh & pangkas saat idle), 1 = Nonaktif (--disable-gpu, hemat ~100 MB).
    pub gpu_mode: u8,
    /// Izinkan tab tersemat (Pinned) ikut ditidurkan saat idle tanpa reload.
    pub sleep_pinned: bool,
    /// Saat RAM lewat batas, lepas 1 tab biasa paling lama menganggur secara otomatis (tab Pin tetap aman).
    pub smart_discard: bool,
    /// Tampilkan saran kata kunci pencarian secara real-time saat mengetik di kotak alamat.
    pub search_suggest: bool,
    /// Otomatis bersihkan cache web & GPU saat Velora ditutup (tetap login).
    pub auto_clean_cache: bool,
    /// Otomatis hapus riwayat kunjungan yang lebih lama dari 30 hari.
    pub auto_prune_history: bool,
    /// Profil Velora VPN aktif (default `"fast:AS"` = Cepat Asia/Singapura; opsi `"fast:EU"`, `"fast:AM"`, `"warp"`, `"tor:<cc>"`).
    pub vpn_country: String,
    /// Alamat proxy kustom opsional (`socks5://...` atau `http://...`) untuk Velora VPN.
    pub vpn_proxy: String,
    /// Daftar domain yang dilewati (bypass / split tunneling) agar keluar langsung tanpa VPN.
    pub vpn_bypass: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            engine: 0,
            adblock: true,
            sleep_secs: 30,
            discard_min: 0,
            restore: true,
            bookmark_bar: true,
            wallpaper: "tema:0".into(),
            accent: 0,
            mode: 0,
            live_wall: true,
            mem_limit: 800,
            burn_min: 10,
            lang: 0,
            dns: 0,
            dns_own: String::new(),
            updates: true,
            welcomed: false,
            side_tabs: false,
            dev_ext: false,
            dl_conns: 8,
            dl_limit_kb: 0,
            dl_max_active: 2,
            dl_auto_sort: false,
            dl_yt_subs: false,
            https_only: true,
            strip_tracking: true,
            tracking_level: 2,
            autofill: true,
            save_pass: true,
            status_bar: true,
            ram_cache: false,
            proc_limit: 3,
            gpu_mode: 0,
            sleep_pinned: true,
            smart_discard: true,
            search_suggest: true,
            auto_clean_cache: false,
            auto_prune_history: true,
            vpn_country: "fast:AS".into(),
            vpn_proxy: String::new(),
            vpn_bypass: Vec::new(),
        }
    }
}

/// Paket cadangan (backup/restore) seluruh profil Madify dalam satu berkas JSON portabel.
#[derive(Clone, Serialize, Deserialize)]
pub struct ProfileBackup {
    pub version: u32,
    pub settings: Settings,
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub workspaces: Workspaces,
    #[serde(default)]
    pub allowlist: Vec<String>,
    #[serde(default)]
    pub custom_block: Vec<String>,
    #[serde(default)]
    pub perms: Vec<SitePerm>,
    #[serde(default)]
    pub dark_sites: Vec<String>,
    #[serde(default)]
    pub zooms: std::collections::HashMap<String, f64>,
}

/// Keputusan izin situs (kamera, mikrofon, lokasi, notifikasi, papan klip) per host.
#[derive(Clone, Serialize, Deserialize)]
pub struct SitePerm {
    pub host: String,
    pub kind: String,
    pub allow: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub time: u64,
}

/// Satu tab yang disimpan untuk sesi: alamat, judul, dan apakah disematkan atau ikut grup warna.
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub group: u8,
}

/// Grup tab: warna (1..=6), nama, dan apakah sedang dilipat.
#[derive(Clone, Serialize, Deserialize)]
pub struct Group {
    pub color: u8,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    #[serde(default)]
    pub groups: Vec<Group>,
}

/// Satu ruang kerja (workspace): nama, indeks warna (0..=5), dan sesi tab/grupnya.
/// Ruang kerja non-aktif hanya disimpan sebagai JSON (0 MB WebView2).
#[derive(Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    #[serde(default)]
    pub color: u8,
    #[serde(default)]
    pub session: Session,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Workspaces {
    pub active: usize,
    pub list: Vec<Workspace>,
}

pub fn default_workspaces(initial: Session) -> Workspaces {
    Workspaces {
        active: 0,
        list: vec![Workspace { name: "Utama".into(), color: 0, session: initial }],
    }
}

/// Letak jendela terakhir: kiri, atas, kanan, bawah, dan apakah diperbesar.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Place(pub i32, pub i32, pub i32, pub i32, pub bool);

/// Nama keluarga paket bila Madify dipasang dari Microsoft Store (MSIX), selain itu None.
pub fn package() -> Option<String> {
    let (mut b, mut n) = ([0u16; 128], 128u32);
    let r = unsafe {
        windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFamilyName(&mut n, Some(windows::core::PWSTR(b.as_mut_ptr())))
    };
    (r.0 == 0 && n > 1).then(|| String::from_utf16_lossy(&b[..n as usize - 1]))
}

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("VELORA_DATA") {
        return d.into();
    }
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| ".".into()));
    // Paket Store: LocalState tidak dialihkan Windows, jadi Velora dan WebView2 melihat berkas yang sama.
    if let Some(p) = package() {
        return local.join("Packages").join(p).join("LocalState");
    }
    // Mode portabel: folder "data" di samping Velora.exe.
    if let Some(d) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("data"))) {
        if d.is_dir() {
            return d;
        }
    }
    local.join("Velora")
}

pub fn data_dir_is_default() -> bool {
    if std::env::var_os("VELORA_DATA").is_some() {
        return false;
    }
    if let Some(d) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("data"))) {
        if d.is_dir() {
            return false;
        }
    }
    true
}

fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Bungkus rahasia pengguna dengan DPAPI (terikat akun Windows ini).
pub fn dpapi_protect(plain: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let inn = CRYPT_INTEGER_BLOB { cbData: plain.len() as u32, pbData: plain.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptProtectData(&inn, windows::core::PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        if out.pbData.is_null() {
            return None;
        }
        let blob = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Some(blob)
    }
}

pub fn dpapi_unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let inn = CRYPT_INTEGER_BLOB { cbData: blob.len() as u32, pbData: blob.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptUnprotectData(&inn, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        if out.pbData.is_null() {
            return None;
        }
        let n = out.cbData as usize;
        let plain = std::slice::from_raw_parts(out.pbData, n).to_vec();
        for i in 0..n {
            std::ptr::write_volatile(out.pbData.add(i), 0);
        }
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Some(plain)
    }
}

const SECRET_MAGIC: &[u8] = b"VLRA1";

/// Tulis byte secara atomik: temp unik per proses+urutan -> `sync_all` -> `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`.
fn atomic_write_bytes(dir: &Path, name: &str, raw: &[u8]) -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{name}.{}.{seq}.tmp", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(raw)?;
        f.sync_all()?;
        drop(f);
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    let dst = dir.join(name);
    let src_w = HSTRING::from(tmp.as_os_str());
    let dst_w = HSTRING::from(dst.as_os_str());
    for attempt in 0..3 {
        if unsafe { MoveFileExW(&src_w, &dst_w, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) }.is_ok() {
            return true;
        }
        if attempt < 2 {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    let _ = std::fs::remove_file(&tmp);
    false
}

pub fn save_secret<T: Serialize + ?Sized>(dir: &Path, name: &str, value: &T) -> bool {
    let raw = match serde_json::to_vec(value) {
        Ok(r) => r,
        Err(_) => return false,
    };
    let Some(blob) = dpapi_protect(&raw) else { return false };
    let mut out = SECRET_MAGIC.to_vec();
    out.extend_from_slice(&blob);
    atomic_write_bytes(dir, name, &out)
}

pub fn load_secret<T: DeserializeOwned>(dir: &Path, name: &str) -> Option<T> {
    let path = dir.join(name);
    let raw = std::fs::read(&path).ok()?;
    if raw.starts_with(SECRET_MAGIC) {
        let plain = dpapi_unprotect(&raw[SECRET_MAGIC.len()..])?;
        return serde_json::from_slice(&plain).ok();
    }
    serde_json::from_slice(&raw).ok()
}

pub fn save_secret_bytes(dir: &Path, name: &str, plain: &[u8]) -> bool {
    let Some(blob) = dpapi_protect(plain) else { return false };
    let mut out = SECRET_MAGIC.to_vec();
    out.extend_from_slice(&blob);
    atomic_write_bytes(dir, name, &out)
}

pub fn load_secret_bytes(dir: &Path, name: &str) -> Option<Vec<u8>> {
    let raw = std::fs::read(dir.join(name)).ok()?;
    if raw.starts_with(SECRET_MAGIC) {
        dpapi_unprotect(&raw[SECRET_MAGIC.len()..])
    } else {
        Some(raw)
    }
}

pub fn seal_proxy(plain: &str) -> String {
    if plain.is_empty() || plain.starts_with("dpapi:") {
        return plain.to_string();
    }
    match dpapi_protect(plain.as_bytes()) {
        Some(b) => format!("dpapi:{}", hex_encode(&b)),
        // Jangan simpan kredensial user:pass dalam teks polos bila DPAPI gagal.
        None if plain.contains('@') => redact_proxy(plain),
        None => plain.to_string(),
    }
}

pub fn unseal_proxy(stored: &str) -> String {
    let Some(hex) = stored.strip_prefix("dpapi:") else { return stored.to_string() };
    hex_decode(hex).and_then(|b| dpapi_unprotect(&b)).and_then(|p| String::from_utf8(p).ok()).unwrap_or_default()
}

pub fn redact_proxy(raw: &str) -> String {
    let s = raw.trim();
    let Some((scheme, rest)) = s.split_once("://") else { return s.to_string() };
    let rest = rest.rsplit_once('@').map(|(_, host)| host).unwrap_or(rest);
    format!("{scheme}://{rest}")
}

pub fn load<T: DeserializeOwned>(dir: &Path, name: &str) -> Option<T> {
    let path = dir.join(name);
    let raw = std::fs::read(&path).ok()?;
    match serde_json::from_slice(&raw) {
        Ok(v) => Some(v),
        Err(_) => {
            // Jangan sampai berkas rusak tertimpa diam-diam: simpan salinannya.
            let mut backup = dir.join(format!("{name}.rusak"));
            if backup.exists() {
                backup = dir.join(format!("{name}.{}.rusak", now()));
            }
            let _ = std::fs::rename(&path, backup);
            None
        }
    }
}

/// Tulis ke berkas sementara unik lalu ganti secara atomik, supaya data lama aman dan tidak tabrakan antar thread.
pub fn save<T: Serialize + ?Sized>(dir: &Path, name: &str, value: &T) -> bool {
    let raw = match serde_json::to_vec(value) {
        Ok(r) => r,
        Err(_) => return false,
    };
    atomic_write_bytes(dir, name, &raw)
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn encode_query(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Pintasan mesin pencari cepat di kotak alamat (`!yt`, `!g`, `!ddg`, `!gh`, `!wiki`, `!id`, `!maps`, `!tr`).
pub fn bang_resolve(input: &str) -> Option<(&'static str, String)> {
    let text = input.trim();
    let rest = text.strip_prefix('!')?;
    let (cmd, q) = rest.split_once(char::is_whitespace)?;
    let q = q.trim();
    if q.is_empty() {
        return None;
    }
    let enc = encode_query(q);
    let (label, url) = match cmd.to_ascii_lowercase().as_str() {
        "yt" | "youtube" => ("YouTube", format!("https://www.youtube.com/results?search_query={enc}")),
        "g" | "google" => ("Google", format!("https://www.google.com/search?q={enc}")),
        "ddg" => ("DuckDuckGo", format!("https://duckduckgo.com/?q={enc}")),
        "gh" | "github" => ("GitHub", format!("https://github.com/search?q={enc}")),
        "wiki" | "w" => ("Wikipedia", format!("https://en.wikipedia.org/wiki/Special:Search?search={enc}")),
        "id" | "wid" => ("Wikipedia ID", format!("https://id.wikipedia.org/wiki/Special:Search?search={enc}")),
        "maps" | "map" => ("Google Maps", format!("https://www.google.com/maps/search/{enc}")),
        "tr" | "translate" => ("Google Translate", format!("https://translate.google.com/?sl=auto&tl=id&text={enc}&op=translate")),
        _ => return None,
    };
    Some((label, url))
}

/// Evaluasi ekspresi matematika sederhana di kotak alamat (mis. `125000*12`, `(45+55)/4`, `2^10`).
pub fn eval_math(input: &str) -> Option<String> {
    let s = input.trim();
    let s = s.strip_prefix('=').unwrap_or(s).trim();
    if s.is_empty() || s.len() > 120 {
        return None;
    }
    #[derive(Clone, Copy)]
    enum Tok { Num(f64), Op(u8), LParen, RParen }
    let mut toks = Vec::new();
    let mut has_op = false;
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' => i += 1,
            b'(' => { toks.push(Tok::LParen); i += 1; }
            b')' => { toks.push(Tok::RParen); i += 1; }
            b'+' | b'-' | b'*' | b'/' | b'%' | b'^' => {
                has_op = true;
                toks.push(Tok::Op(b[i]));
                i += 1;
            }
            b'0'..=b'9' | b'.' => {
                let start = i;
                let mut dots = 0;
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                    if b[i] == b'.' { dots += 1; }
                    i += 1;
                }
                if dots > 1 { return None; }
                let n: f64 = s[start..i].parse().ok()?;
                toks.push(Tok::Num(n));
            }
            _ => return None,
        }
    }
    if !has_op || toks.is_empty() {
        return None;
    }
    struct P<'a> { t: &'a [Tok], pos: usize }
    impl<'a> P<'a> {
        fn peek(&self) -> Option<Tok> { self.t.get(self.pos).copied() }
        fn expr(&mut self) -> Option<f64> {
            let mut v = self.term()?;
            while let Some(Tok::Op(op @ (b'+' | b'-'))) = self.peek() {
                self.pos += 1;
                let r = self.term()?;
                v = if op == b'+' { v + r } else { v - r };
            }
            Some(v)
        }
        fn term(&mut self) -> Option<f64> {
            let mut v = self.power()?;
            while let Some(Tok::Op(op @ (b'*' | b'/' | b'%'))) = self.peek() {
                self.pos += 1;
                let r = self.power()?;
                if (op == b'/' || op == b'%') && r == 0.0 { return None; }
                v = match op { b'*' => v * r, b'/' => v / r, _ => v % r };
            }
            Some(v)
        }
        fn power(&mut self) -> Option<f64> {
            let base = self.unary()?;
            if let Some(Tok::Op(b'^')) = self.peek() {
                self.pos += 1;
                let exp = self.power()?;
                if exp.abs() > 1000.0 { return None; }
                return Some(base.powf(exp));
            }
            Some(base)
        }
        fn unary(&mut self) -> Option<f64> {
            match self.peek()? {
                Tok::Op(b'+') => { self.pos += 1; self.unary() }
                Tok::Op(b'-') => { self.pos += 1; Some(-self.unary()?) }
                _ => self.primary(),
            }
        }
        fn primary(&mut self) -> Option<f64> {
            match self.peek()? {
                Tok::Num(n) => { self.pos += 1; Some(n) }
                Tok::LParen => {
                    self.pos += 1;
                    let v = self.expr()?;
                    matches!(self.peek(), Some(Tok::RParen)).then(|| { self.pos += 1; v })
                }
                _ => None,
            }
        }
    }
    let mut p = P { t: &toks, pos: 0 };
    let v = p.expr()?;
    if p.pos != toks.len() || !v.is_finite() {
        return None;
    }
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        Some(format!("{}", v.round() as i64))
    } else {
        let mut s = format!("{v:.6}");
        while s.ends_with('0') { s.pop(); }
        if s.ends_with('.') { s.pop(); }
        Some(s)
    }
}

/// Ubah ketikan pengguna menjadi URL, atau pencarian bila bukan alamat.
pub fn resolve(input: &str, engine: usize) -> String {
    let text = input.trim();
    if let Some((_, url)) = bang_resolve(text) {
        return url;
    }
    let lower = text.to_ascii_lowercase();
    if ["http://", "https://", "file:///", "madify://", "view-source:", "chrome-extension://"].iter().any(|p| lower.starts_with(p))
        || lower == "about:blank"
    {
        return text.to_string();
    }
    let b = text.as_bytes();
    if b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
        let path = text.replace('\\', "/").replace('%', "%25").replace(' ', "%20").replace('#', "%23");
        return format!("file:///{path}");
    }
    if !text.contains(char::is_whitespace) {
        let host_port = text.split(['/', '?', '#']).next().unwrap_or("");
        let (host, port) = match host_port.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host_port, None),
        };
        let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok());
        let local = host.eq_ignore_ascii_case("localhost");
        let ip = host.parse::<std::net::Ipv4Addr>().is_ok();
        let tld_ok = host.rsplit_once('.').is_some_and(|(name, tld)| {
            !name.is_empty() && tld.chars().count() >= 2 && tld.chars().all(|c| c.is_alphabetic() || c == '-')
                || tld.starts_with("xn--")
        });
        let chars_ok = !host.starts_with('.')
            && !host.contains("..")
            && host.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.' || c == '_');
        if port_ok && (local || ip) {
            return format!("http://{text}");
        }
        if port_ok && chars_ok && tld_ok {
            return format!("https://{text}");
        }
    }
    let base = ENGINES.get(engine).unwrap_or(&ENGINES[0]).1;
    format!("{base}{}", encode_query(text))
}

pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or("", |x| x.1);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = auth.rsplit_once('@').map_or(auth, |x| x.1);
    if host.starts_with('[') {
        host.find(']').map_or(host, |e| &host[..=e])
    } else {
        host.split(':').next().unwrap_or("")
    }
}

/// Tingkatkan `http://` ke `https://` saat Mode HTTPS-Only aktif, kecuali alamat lokal/LAN.
pub fn upgrade_https(url: &str) -> String {
    if url.len() < 8 || url.get(..7).is_none_or(|p| !p.eq_ignore_ascii_case("http://")) {
        return url.to_string();
    }
    let host = host_of(url).to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host == "[::1]"
        || host == "::1"
    {
        return url.to_string();
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        let [a, b, ..] = ip.octets();
        if a == 127 || a == 10 || (a == 192 && b == 168) || (a == 172 && (16..=31).contains(&b)) || a == 169 && b == 254 {
            return url.to_string();
        }
    }
    if let Some(rest) = url.get(7..) {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

/// Bersihkan parameter pelacak lintas situs (`utm_*`, `fbclid`, `gclid`, `si`, `igshid`, dll.) dari URL HTTP/HTTPS.
pub fn strip_tracking_url(url: &str) -> String {
    let has_http = url.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://"));
    let has_https = url.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"));
    if !has_http && !has_https {
        return url.to_string();
    }
    let Some((base, after_q)) = url.split_once('?') else {
        return url.to_string();
    };
    let (query, frag) = match after_q.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (after_q, None),
    };
    let mut kept: Vec<&str> = Vec::new();
    let mut removed = false;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let key = pair.split_once('=').map_or(pair, |(k, _)| k).to_ascii_lowercase();
        let is_tracker = key.starts_with("utm_")
            || matches!(
                key.as_str(),
                "fbclid"
                    | "gclid"
                    | "gbraid"
                    | "wbraid"
                    | "dclid"
                    | "msclkid"
                    | "yclid"
                    | "twclid"
                    | "ttclid"
                    | "igshid"
                    | "si"
                    | "mc_cid"
                    | "mc_eid"
                    | "_hsenc"
                    | "_hsmi"
                    | "mkt_tok"
                    | "oly_enc_id"
                    | "oly_anon_id"
                    | "vero_id"
                    | "wickedid"
                    | "spm"
                    | "ref_src"
                    | "ref_url"
            );
        if is_tracker {
            removed = true;
        } else {
            kept.push(pair);
        }
    }
    if !removed {
        return url.to_string();
    }
    let mut out = String::from(base);
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// Rapikan ketikan domain kustom untuk pemblokir iklan (hapus protokol/path/spasi).
pub fn clean_domain(raw: &str) -> Option<String> {
    let t = raw.trim().to_ascii_lowercase();
    let host = if t.contains("://") {
        host_of(&t).to_string()
    } else {
        t.split(['/', '?', '#', ':']).next().unwrap_or("").trim_start_matches("*.").to_string()
    };
    if host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains("..")
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        Some(host)
    } else {
        None
    }
}

/// Buat URL pencarian langsung menggunakan mesin pencari yang dipilih.
pub fn search_url(query: &str, engine: usize) -> String {
    let base = ENGINES.get(engine).unwrap_or(&ENGINES[0]).1;
    format!("{base}{}", encode_query(query.trim()))
}

/// Urai respons OpenSearch JSON `[query, ["s1", "s2", ...]]` (Google & DuckDuckGo Suggest).
pub fn parse_search_suggestions(raw: &[u8]) -> Vec<String> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let Some(arr) = v.as_array().and_then(|a| a.get(1)).and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if let Some(s) = item.as_str() {
            let t = s.trim();
            if !t.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(t)) {
                out.push(t.to_string());
                if out.len() >= 5 {
                    break;
                }
            }
        }
    }
    out
}

/// Ambil saran pencarian real-time sesuai mesin pencari (DuckDuckGo atau Google Suggest).
pub fn fetch_search_suggestions(q: &str, engine: usize) -> Vec<String> {
    let q = q.trim();
    if q.chars().count() < 2 {
        return Vec::new();
    }
    let enc = encode_query(q);
    let url = if engine == 1 {
        format!("https://duckduckgo.com/ac/?q={enc}&type=list")
    } else {
        format!("https://suggestqueries.google.com/complete/search?client=firefox&q={enc}")
    };
    match crate::google::http_max("GET", &url, "", &[], 64_000) {
        Ok(raw) => parse_search_suggestions(&raw),
        Err(_) => Vec::new(),
    }
}

/// Hapus riwayat kunjungan yang lebih lama dari `max_days` hari. Mengembalikan `true` jika ada yang dihapus.
pub fn prune_old_history(history: &mut Vec<Visit>, max_days: u64) -> bool {
    let cutoff = now().saturating_sub(max_days.saturating_mul(86_400));
    let before = history.len();
    history.retain(|v| v.time >= cutoff);
    history.len() != before
}

/// Domain iklan, pelacak, dan popunder pihak ketiga (terurut alfabetis untuk pencarian biner O(log N)).
pub const BLOCKED: &[&str] = &[
    "2mdn.net",
    "33across.com",
    "3lift.com",
    "a-ads.com",
    "a-mo.net",
    "aaxads.com",
    "acscdn.com",
    "ad-delivery.net",
    "ad-maven.com",
    "ad-score.com",
    "adblade.com",
    "adbrn.com",
    "adcash.com",
    "adcolony.com",
    "addthis.com",
    "adeventtracker.spotify.com",
    "adform.net",
    "adfox.ru",
    "adgrx.com",
    "adhigh.net",
    "adition.com",
    "adjust.com",
    "adkernel.com",
    "adlightning.com",
    "admanmedia.com",
    "admantx.com",
    "admarvel.com",
    "admaven.com",
    "admedo.com",
    "admixer.net",
    "adnxs.com",
    "adocean.pl",
    "adpushup.com",
    "adreactor.com",
    "adrecover.com",
    "adriver.ru",
    "adroll.com",
    "ads-twitter.com",
    "ads.linkedin.com",
    "ads.pinterest.com",
    "ads.pubmatic.com",
    "ads.reddit.com",
    "ads.tiktok.com",
    "ads.yahoo.com",
    "adsafeprotected.com",
    "adscale.de",
    "adservice.google.com",
    "adskom.com",
    "adsniper.ru",
    "adsrvr.org",
    "adsterra.com",
    "adsterratech.com",
    "adsymptotic.com",
    "adtelligent.com",
    "adthrive.com",
    "adtrue.com",
    "advertising.com",
    "adyoulike.com",
    "agkn.com",
    "alwingulla.com",
    "amazon-adsystem.com",
    "amplitude.com",
    "analytics.google.com",
    "analytics.s3.amazonaws.com",
    "analytics.spotify.com",
    "analytics.tiktok.com",
    "analytics.yahoo.com",
    "aniview.com",
    "anyclip.com",
    "app-measurement.com",
    "appboycdn.com",
    "applovin.com",
    "appsflyer.com",
    "atdmt.com",
    "bannersnack.com",
    "betrad.com",
    "bidr.io",
    "bidswitch.net",
    "bidvertiser.com",
    "bitmedia.io",
    "bluekai.com",
    "bounceexchange.com",
    "branch.io",
    "bttrack.com",
    "bugsnag.com",
    "buysellads.com",
    "carbonads.com",
    "casalemedia.com",
    "chartbeat.com",
    "chartboost.com",
    "clarity.ms",
    "clickadilla.com",
    "clickadu.com",
    "clicktale.net",
    "clksite.com",
    "coinzilla.com",
    "comscore.com",
    "connatix.com",
    "contextweb.com",
    "conversantmedia.com",
    "crazyegg.com",
    "criteo.com",
    "criteo.net",
    "crwdcntrl.net",
    "cxense.com",
    "dable.io",
    "demdex.net",
    "districtm.io",
    "dotomi.com",
    "doubleclick.net",
    "doubleverify.com",
    "dynatrace.com",
    "e-planning.net",
    "emxdgt.com",
    "evadav.com",
    "everesttech.net",
    "exdynsrv.com",
    "exoclick.com",
    "exosrv.com",
    "eyeota.net",
    "ezoic.net",
    "ezojs.com",
    "flashtalking.com",
    "footprintdns.com",
    "freestar.com",
    "fullstory.com",
    "fyber.com",
    "galaksion.com",
    "gemius.pl",
    "geniee.co.jp",
    "genieessp.com",
    "gliacloud.com",
    "go-mpulse.net",
    "google-analytics.com",
    "googleadservices.com",
    "googlesyndication.com",
    "googletagmanager.com",
    "googletagservices.com",
    "gumgum.com",
    "heapanalytics.com",
    "highcpmgate.com",
    "highperformanceformat.com",
    "hilltopads.com",
    "hilltopads.net",
    "histats.com",
    "hotjar.com",
    "id5-sync.com",
    "improvedigital.com",
    "imrworldwide.com",
    "indexww.com",
    "infolinks.com",
    "inmobi.com",
    "innity.com",
    "innity.net",
    "inspectlet.com",
    "intentiq.com",
    "ironsrc.com",
    "juicyads.com",
    "kargo.com",
    "kissmetrics.com",
    "kochava.com",
    "krxd.net",
    "liadm.com",
    "lijit.com",
    "liveintent.com",
    "liveramp.com",
    "logrocket.io",
    "lotame.com",
    "luckyorange.com",
    "mathtag.com",
    "matomo.cloud",
    "mc.yandex.ru",
    "media.net",
    "mediavine.com",
    "mgid.com",
    "mgid.net",
    "mixpanel.com",
    "moatads.com",
    "monetag.com",
    "mookie1.com",
    "mopub.com",
    "mouseflow.com",
    "mparticle.com",
    "nativo.com",
    "newrelic.com",
    "nr-data.net",
    "omtrdc.net",
    "onetag.com",
    "onetrust.com",
    "openx.net",
    "optimizely.com",
    "optinmonster.com",
    "outbrain.com",
    "parsely.com",
    "pendo.io",
    "permutive.com",
    "pixel.advertising.com",
    "pixel.facebook.com",
    "pixel.spotify.com",
    "playwire.com",
    "popads.net",
    "popcash.net",
    "popunder.net",
    "primis.tech",
    "profitablecpmrate.com",
    "propellerads.com",
    "pubmatic.com",
    "pubnative.net",
    "push.house",
    "pushwoosh.com",
    "quantcast.com",
    "quantserve.com",
    "realsrv.com",
    "revcontent.com",
    "revcontent.net",
    "revenuehits.com",
    "rhythmone.com",
    "richaudience.com",
    "richpush.co",
    "rlcdn.com",
    "rollerads.com",
    "rubiconproject.com",
    "s-onetag.com",
    "scorecardresearch.com",
    "seedtag.com",
    "segment.com",
    "segment.io",
    "serving-sys.com",
    "setupad.com",
    "sharethis.com",
    "sharethrough.com",
    "simpli.fi",
    "sitescout.com",
    "skimresources.com",
    "smaato.net",
    "smartadserver.com",
    "smartclip.net",
    "sonobi.com",
    "sovrn.com",
    "spotx.tv",
    "spotxchange.com",
    "springserve.com",
    "stackadapt.com",
    "statcounter.com",
    "static.ads-twitter.com",
    "stats.wp.com",
    "stickyadstv.com",
    "syndication.exdynsrv.com",
    "syndication.realsrv.com",
    "taboola.com",
    "tapad.com",
    "teads.tv",
    "thetradedesk.com",
    "topcreativeformat.com",
    "trafficfactory.biz",
    "trafficjunky.com",
    "trafficstars.com",
    "tremorhub.com",
    "tribalfusion.com",
    "triplelift.com",
    "trvdp.com",
    "turn.com",
    "tynt.com",
    "undertone.com",
    "unityads.unity3d.com",
    "unrulymedia.com",
    "valueimpression.com",
    "vidazoo.com",
    "viglink.com",
    "vungle.com",
    "yadro.ru",
    "yieldlab.net",
    "yieldmo.com",
    "zedo.com",
    "zemanta.com",
    "zeropark.com",
];

/// Berkas logo situs yang disimpan (favicon), supaya bookmark tetap berlogo setelah dibuka ulang.
pub fn icon_file(dir: &Path, host: &str) -> PathBuf {
    let folder = dir.join("ikon");
    if !folder.is_dir() {
        let _ = std::fs::create_dir_all(&folder);
    }
    let mut safe: String = host
        .trim()
        .chars()
        .take(120)
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c.to_ascii_lowercase() } else { '_' })
        .collect();
    let stem = safe.trim_matches('.');
    let reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "" | "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if reserved {
        safe = format!("h_{safe}");
    }
    folder.join(format!("{safe}.png"))
}

/// Pencarian substring ASCII case-insensitive tanpa alokasi heap (`needle_lower` sudah huruf kecil).
#[inline]
fn contains_ascii_ci(haystack: &str, needle_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.is_empty() {
        return true;
    }
    if nb.len() > hb.len() {
        return false;
    }
    let first = nb[0];
    let last = hb.len() - nb.len();
    let mut i = 0;
    while i <= last {
        if hb[i].to_ascii_lowercase() == first && hb[i..i + nb.len()].eq_ignore_ascii_case(nb) {
            return true;
        }
        i += 1;
    }
    false
}

/// Pola URL iklan pihak pertama & endpoint popunder / In-Page Push / vignette / DGA membandel.
pub fn is_ad_url_pattern(url: &str) -> bool {
    const PATS: &[&str] = &[
        "youtube.com/pagead/",
        "youtube.com/api/stats/ads",
        "youtube.com/youtubei/v1/player/ad_break",
        "youtube.com/ptracking",
        "youtube.com/get_midroll_info",
        "googlevideo.com/ptracking",
        "/pagead/js/adsbygoogle",
        "/afu.php",
        "/ntfc.php",
        "/pfe/current/tag.min.js",
        "/vignette.min.js",
        "/static/admanager.js",
        "/popunder.js",
        "/popads.js",
        "/inpage-push",
        "inpagepush",
        "popunder=",
        "wpadmngr.com",
        "samletfalco.com",
        "alwingulla.",
        "dolohen.com",
        "onmarshtompor.",
        "tzegilo.",
        "rollerads.",
        "magsrv.com",
        "tsyndicate.com",
        "realsrv.com",
        "acscdn.com",
    ];
    if PATS.iter().any(|p| contains_ascii_ci(url, p)) {
        return true;
    }
    // Deteksi DGA AdSpyglass/wpadmngr: `https://<10-hex>.<10-hex>.com/<32-hex>.js` (domain acak MD5 harian).
    is_wpadmngr_dga(url)
}

#[inline]
fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_wpadmngr_dga(url: &str) -> bool {
    let rest = if url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://") {
        &url[8..]
    } else if url.len() >= 7 && url[..7].eq_ignore_ascii_case("http://") {
        &url[7..]
    } else {
        return false;
    };
    let (host, path) = match rest.split_once('/') {
        Some((h, p)) => (h, p),
        None => return false,
    };
    let mut parts = host.split('.');
    let (Some(a), Some(b), Some(tld), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if !is_hex(a, 10) || !is_hex(b, 10) || tld.len() < 2 {
        return false;
    }
    let clean_path = path.split(['?', '#']).next().unwrap_or("");
    let stem = if clean_path.len() >= 3 && clean_path[clean_path.len() - 3..].eq_ignore_ascii_case(".js") {
        &clean_path[..clean_path.len() - 3]
    } else {
        clean_path
    };
    is_hex(stem, 32)
}

fn same_registrable_root(a: &str, b: &str) -> bool {
    let mut ia = a.rsplit('.');
    let mut ib = b.rsplit('.');
    match (ia.next(), ia.next(), ib.next(), ib.next()) {
        (Some(ta), Some(sa), Some(tb), Some(sb)) => ta.eq_ignore_ascii_case(tb) && sa.eq_ignore_ascii_case(sb),
        _ => a.eq_ignore_ascii_case(b),
    }
}

/// Deteksi skrip iklan popunder/IPP lintas domain yang merotasi nama domain setiap minggu
/// dengan pola path khas `/<12..24 alfanumerik campuran>/<4..8 digit>` (contoh: `//ve.samletfalco.com/r2ZFo1QowXYGy0Q5G/121024`).
pub fn is_cross_origin_ad_script(url: &str, page_host: &str) -> bool {
    let rest = if url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://") {
        &url[8..]
    } else if url.len() >= 7 && url[..7].eq_ignore_ascii_case("http://") {
        &url[7..]
    } else {
        return false;
    };
    let (host, path) = match rest.split_once('/') {
        Some((h, p)) => (h.split(':').next().unwrap_or(h), p),
        None => return false,
    };
    if host.is_empty() || host.eq_ignore_ascii_case(page_host) {
        return false;
    }
    if !page_host.is_empty() && same_registrable_root(host, page_host) {
        return false;
    }
    let clean = path.split(['?', '#']).next().unwrap_or("");
    let mut segs = clean.split('/');
    let (Some(token), Some(zone), None) = (segs.next(), segs.next(), segs.next()) else {
        return false;
    };
    let token_ok = (12..=24).contains(&token.len())
        && token.bytes().all(|b| b.is_ascii_alphanumeric())
        && token.bytes().any(|b| b.is_ascii_uppercase())
        && token.bytes().any(|b| b.is_ascii_lowercase())
        && token.bytes().any(|b| b.is_ascii_digit());
    let zone_ok = (4..=8).contains(&zone.len()) && zone.bytes().all(|b| b.is_ascii_digit());
    token_ok && zone_ok
}

/// Berkas daftar domain filter komunitas ringan (Velora Shield).
pub const SHIELD_FILE: &str = "shield_hosts.txt";

/// Sumber daftar filter komunitas ringan (~1-2 MB total, minim false positive).
const SHIELD_YOYO: &str = "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=nohtml&showintro=0&mimetype=plaintext";
const SHIELD_HAGEZI_MAIN: &str = "https://raw.githubusercontent.com/hagezi/dns-blocklists/main/domains/light.txt";

/// Endpoint ringan (~1 KB) untuk mengecek revisi terbaru daftar HaGeZi Light tanpa mengunduh seluruh berkas.
const SHIELD_REV_API: &str = "https://api.github.com/repos/hagezi/dns-blocklists/commits?path=domains/light.txt&per_page=1";

/// Baca revisi `# rev: <sha>` dari tajuk berkas `shield_hosts.txt`.
pub fn parse_shield_rev(raw: &str) -> Option<String> {
    for line in raw.lines().take(5) {
        if let Some(rest) = line.trim().strip_prefix("# rev:") {
            let rev = rest.trim();
            if !rev.is_empty() && rev.len() <= 64 {
                return Some(rev.to_string());
            }
        }
    }
    None
}

/// Ambil SHA commit terbaru dari respons JSON GitHub Commits API.
pub fn parse_github_commit_sha(raw: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(raw).ok()?;
    let sha = v.as_array()?.first()?.get("sha")?.as_str()?.trim();
    (!sha.is_empty() && sha.len() <= 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then(|| sha.to_string())
}

fn fetch_shield_remote_rev() -> Option<String> {
    let raw = crate::google::http_max("GET", SHIELD_REV_API, "Accept: application/vnd.github+json", &[], 64_000).ok()?;
    parse_github_commit_sha(&raw)
}

/// Cek ringan apakah ada pembaruan daftar filter Velora Shield:
/// - `true` bila belum pernah diunduh, atau revisi HaGeZi Light di GitHub lebih baru dari yang tersimpan,
///   atau berkas lokal sudah berumur >= 7 hari saat API tidak terjangkau.
pub fn check_shield_update(dir: &Path) -> bool {
    let path = dir.join(SHIELD_FILE);
    let Ok(meta) = std::fs::metadata(&path) else {
        return true; // belum pernah diunduh
    };
    let age_secs = meta.modified().ok().and_then(|m| m.elapsed().ok()).map_or(u64::MAX, |d| d.as_secs());
    // Jangan ganggu bila baru diperbarui < 12 jam yang lalu.
    if age_secs < 12 * 3600 {
        return false;
    }
    // Baca hanya 512 byte pertama agar tidak memuat seluruh ~2 MB berkas ke RAM saat mengecek revisi.
    let local_rev = (|| {
        use std::io::Read;
        let mut f = std::fs::File::open(&path).ok()?;
        let mut head = [0u8; 512];
        let n = f.read(&mut head).ok()?;
        parse_shield_rev(&String::from_utf8_lossy(&head[..n]))
    })();
    if let Some(remote_rev) = fetch_shield_remote_rev() {
        return local_rev.as_deref() != Some(remote_rev.as_str());
    }
    // Fallback offline/rate-limit: ingatkan bila daftar sudah lebih dari 7 hari.
    age_secs >= 7 * 24 * 3600
}

/// Domain inti dan pemendek/pengalih tautan sah yang tidak pernah boleh masuk daftar blokir komunitas.
const SHIELD_SAFE: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "googlevideo.com",
    "google.com",
    "googleapis.com",
    "gstatic.com",
    "accounts.google.com",
    "mail.google.com",
    "github.com",
    "githubusercontent.com",
    "cloudflare.com",
    "microsoft.com",
    "windows.com",
    "whatsapp.com",
    "t.co",
    "x.com",
    "twitter.com",
    "l.facebook.com",
    "lm.facebook.com",
    "l.instagram.com",
    "bit.ly",
    "tinyurl.com",
    "linktr.ee",
    "s.id",
    "amzn.to",
    "goo.gl",
    "localhost",
];

/// Urai daftar domain iklan dari format plain, hosts (`0.0.0.0 dom`), atau AdBlock (`||dom^`).
pub fn parse_filter_hosts(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut s = line.trim();
        if s.is_empty() || s.starts_with('#') || s.starts_with('!') || s.starts_with(';') || s.starts_with('/') {
            continue;
        }
        if let Some((head, _)) = s.split_once('#') {
            s = head.trim();
        }
        // Format hosts: `0.0.0.0 domain.com` atau `127.0.0.1 domain.com`
        if let Some(rest) = s.strip_prefix("0.0.0.0").or_else(|| s.strip_prefix("127.0.0.1")) {
            s = rest.trim();
        }
        // Format AdBlock: `||domain.com^`
        if let Some(rest) = s.strip_prefix("||") {
            s = rest.trim_end_matches('^').trim_end_matches('$');
        }
        // Ambil token pertama saja bila ada komentar/kolom tambahan
        if let Some(first) = s.split_whitespace().next() {
            s = first;
        }
        let dom = s.trim_matches('.').to_ascii_lowercase();
        if dom.len() < 4 || dom.len() > 253 || !dom.contains('.') {
            continue;
        }
        if !dom.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-') {
            continue;
        }
        if dom.starts_with('-') || dom.ends_with('-') || dom.contains("..") {
            continue;
        }
        if SHIELD_SAFE.iter().any(|&safe| dom == safe) {
            continue;
        }
        out.push(dom);
    }
    out
}

/// Muat daftar domain Velora Shield dari disk ke HashSet<Box<str>> (O(1) lookup, hemat RAM).
pub fn load_shield_hosts(dir: &Path) -> std::collections::HashSet<Box<str>> {
    let Ok(raw) = std::fs::read_to_string(dir.join(SHIELD_FILE)) else {
        return std::collections::HashSet::new();
    };
    parse_filter_hosts(&raw).into_iter().map(String::into_boxed_str).collect()
}

/// Hapus folder cache sementara WebView2 saat mesin tidak berjalan (cookie & login tetap utuh).
pub fn clear_offline_cache(dir: &Path) {
    let eb = dir.join("mesin").join("EBWebView");
    let def = eb.join("Default");
    for p in [
        def.join("Cache"),
        def.join("Code Cache"),
        def.join("GPUCache"),
        def.join("DawnWebGPUCache"),
        def.join("DawnGraphiteCache"),
        eb.join("GPUPersistentCache"),
        eb.join("ShaderCache"),
    ] {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// Unduh & perbarui daftar filter komunitas ringan (~1–2 MB) secara atomik ke `shield_hosts.txt`.
pub fn update_shield_list(dir: &Path) -> Result<(usize, std::collections::HashSet<Box<str>>), String> {
    let mut set: std::collections::HashSet<Box<str>> = std::collections::HashSet::new();
    let mut ok_sources = 0usize;
    let mut last_err = String::new();
    let rev = fetch_shield_remote_rev();
    let hagezi = rev
        .as_deref()
        .filter(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|sha| format!("https://raw.githubusercontent.com/hagezi/dns-blocklists/{sha}/domains/light.txt"))
        .unwrap_or_else(|| SHIELD_HAGEZI_MAIN.to_string());
    let sources = [SHIELD_YOYO.to_string(), hagezi];
    for url in &sources {
        match crate::google::http_max("GET", url, "", &[], 8_000_000) {
            Ok(bytes) => {
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    for dom in parse_filter_hosts(text) {
                        set.insert(dom.into_boxed_str());
                    }
                    ok_sources += 1;
                }
            }
            Err(e) => last_err = e,
        }
    }
    if ok_sources == 0 || set.is_empty() {
        return Err(if last_err.is_empty() { "Daftar filter kosong".into() } else { last_err });
    }
    let mut sorted: Vec<&str> = set.iter().map(|s| s.as_ref()).collect();
    sorted.sort_unstable();
    let mut body = String::with_capacity(sorted.len() * 20);
    body.push_str("# Velora Shield community filter list (Peter Lowe + HaGeZi Light)\n");
    if let Some(r) = &rev {
        body.push_str("# rev: ");
        body.push_str(r);
        body.push('\n');
    }
    for d in &sorted {
        body.push_str(d);
        body.push('\n');
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    if !atomic_write_bytes(dir, SHIELD_FILE, body.as_bytes()) {
        return Err("Gagal menyimpan daftar filter Velora Shield".into());
    }
    Ok((set.len(), set))
}

pub fn is_blocked(url: &str) -> bool {
    if is_ad_url_pattern(url) {
        return true;
    }
    let raw_host = host_of(url);
    if raw_host.is_empty() || raw_host.len() > 255 {
        return false;
    }
    let mut stack = [0u8; 256];
    let n = raw_host.len();
    for (dst, &b) in stack[..n].iter_mut().zip(raw_host.as_bytes()) {
        *dst = b.to_ascii_lowercase();
    }
    let Ok(mut tail) = std::str::from_utf8(&stack[..n]) else {
        return false;
    };
    loop {
        if BLOCKED.binary_search(&tail).is_ok() {
            return true;
        }
        match tail.split_once('.') {
            Some((_, next)) => tail = next,
            None => return false,
        }
    }
}

/// Benar bila `host` (atau induk domainnya) termasuk daftar pengecualian adblock per situs (tanpa alokasi heap).
pub fn is_allowed(host: &str, list: &[String]) -> bool {
    let host = host.trim();
    if host.is_empty() {
        return false;
    }
    list.iter().any(|d| {
        let d = d.trim();
        if d.is_empty() || d.len() > host.len() {
            return false;
        }
        if host.len() == d.len() {
            host.eq_ignore_ascii_case(d)
        } else {
            let cut = host.len() - d.len();
            host.as_bytes().get(cut - 1) == Some(&b'.') && host[cut..].eq_ignore_ascii_case(d)
        }
    })
}

/// Cari saran untuk kotak alamat: bookmark dulu, lalu riwayat terbaru (zero-alloc untuk kueri ASCII).
pub fn suggest(q: &str, marks: &[Bookmark], history: &[Visit], max: usize) -> Vec<Bookmark> {
    let q_trim = q.trim();
    let mut out: Vec<Bookmark> = Vec::new();
    if q_trim.is_empty() {
        return out;
    }
    let ascii = q_trim.is_ascii();
    let q_low = if ascii { q_trim.to_ascii_lowercase() } else { q_trim.to_lowercase() };
    let all = marks
        .iter()
        .map(|b| (&b.url, &b.title))
        .chain(history.iter().rev().map(|v| (&v.url, &v.title)));
    for (url, title) in all {
        let hit = if ascii {
            contains_ascii_ci(url, &q_low) || contains_ascii_ci(title, &q_low)
        } else {
            url.to_lowercase().contains(&q_low) || title.to_lowercase().contains(&q_low)
        };
        if hit && !out.iter().any(|o| o.url == *url) {
            out.push(Bookmark { url: url.clone(), title: title.clone() });
            if out.len() == max {
                break;
            }
        }
    }
    out
}

/// Berkas wallpaper milik pengguna di folder data; tolak path dengan subfolder atau traversal.
pub fn wall_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(f)), None) if f == std::ffi::OsStr::new(name) => Some(dir.join(f)),
        _ => None,
    }
}

/// Rapikan alamat server DoH. "1.1.1.1" atau nama server saja dilengkapi menjadi alamat penuh.
pub fn doh_url(t: &str) -> Option<String> {
    let t = t.trim().trim_end_matches('/');
    let rest = t.strip_prefix("https://").unwrap_or(t);
    let (auth, path) = rest.split_once('/').map_or((rest, "dns-query"), |(h, p)| (h, p));
    let (host, port) = if let Some(after) = auth.strip_prefix('[') {
        let end = after.find(']')?;
        let h = &after[..end];
        let rem = &after[end + 1..];
        let p = if rem.is_empty() { None } else { Some(rem.strip_prefix(':')?) };
        (h, p)
    } else {
        match auth.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (auth, None),
        }
    };
    let host_ok = if auth.starts_with('[') {
        host.parse::<std::net::Ipv6Addr>().is_ok()
    } else {
        host.contains('.')
            && !host.starts_with('.')
            && !host.ends_with('.')
            && !host.contains("..")
            && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    };
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|n| n > 0));
    let path_ok = !path.is_empty() && path.chars().all(|c| c.is_ascii_graphic());
    (host_ok && port_ok && path_ok).then(|| format!("https://{auth}/{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alamat_dns() {
        assert_eq!(doh_url(" 1.1.1.1 ").as_deref(), Some("https://1.1.1.1/dns-query"));
        assert_eq!(doh_url("https://dns.nextdns.io/abc12").as_deref(), Some("https://dns.nextdns.io/abc12"));
        assert_eq!(doh_url("https://dns.example.com:8443/dns-query").as_deref(), Some("https://dns.example.com:8443/dns-query"));
        assert_eq!(doh_url("https://[2606:4700:4700::1111]/dns-query").as_deref(), Some("https://[2606:4700:4700::1111]/dns-query"));
        assert_eq!(doh_url("http://dns.google/dns-query"), None);
        assert_eq!(doh_url("a.b:bukanport"), None);
        assert_eq!(doh_url("a.b:0"), None);
        assert_eq!(doh_url("https://"), None);
        assert_eq!(doh_url("bukan alamat"), None);
    }

    #[test]
    fn daftar_blokir_unik_dan_wallpaper_aman() {
        for w in BLOCKED.windows(2) {
            assert!(w[0] < w[1], "BLOCKED harus terurut ketat & unik: {} >= {}", w[0], w[1]);
        }
        assert!(BLOCKED.len() >= 200);
        assert_eq!(upgrade_https("http://example.com/a?b=1"), "https://example.com/a?b=1");
        assert_eq!(upgrade_https("https://example.com/"), "https://example.com/");
        assert_eq!(upgrade_https("http://localhost:3000/app"), "http://localhost:3000/app");
        assert_eq!(upgrade_https("http://127.0.0.1:8080/"), "http://127.0.0.1:8080/");
        assert_eq!(upgrade_https("http://192.168.1.1/"), "http://192.168.1.1/");
        assert_eq!(upgrade_https("http://10.0.0.5/"), "http://10.0.0.5/");
        assert_eq!(upgrade_https("http://172.16.0.1/"), "http://172.16.0.1/");
        assert_eq!(upgrade_https("http://[::1]:8000/"), "http://[::1]:8000/");
        assert_eq!(
            strip_tracking_url("https://example.com/p?id=42&utm_source=ig&fbclid=abc#top"),
            "https://example.com/p?id=42#top"
        );
        assert_eq!(
            strip_tracking_url("https://youtu.be/abc?si=12345"),
            "https://youtu.be/abc"
        );
        assert_eq!(
            strip_tracking_url("https://example.com/search?q=rust"),
            "https://example.com/search?q=rust"
        );
        assert_eq!(clean_domain("https://ads.example.com/x"), Some("ads.example.com".into()));
        assert_eq!(clean_domain("*.tracker.net"), Some("tracker.net".into()));
        assert_eq!(clean_domain("bukan domain"), None);
        let d = Path::new("C:\\data");
        assert_eq!(wall_file(d, "wallpaper-1.jpg"), Some(d.join("wallpaper-1.jpg")));
        assert!(wall_file(d, "../rahasia.jpg").is_none());
        assert!(wall_file(d, "sub\\a.jpg").is_none());
        assert!(wall_file(d, "C:\\a.jpg").is_none());
        assert!(wall_file(d, "").is_none());
        let allow = vec!["kompas.com".to_string(), "bank.co.id".to_string()];
        assert!(is_allowed("kompas.com", &allow));
        assert!(is_allowed("news.kompas.com", &allow));
        assert!(is_allowed("BANK.CO.ID", &allow));
        assert!(!is_allowed("notkompas.com", &allow));
        assert!(!is_allowed("", &allow));
    }

    #[test]
    fn alamat_dan_pencarian() {
        assert_eq!(resolve("youtube.com", 0), "https://youtube.com");
        assert_eq!(resolve(" https://a.b/c ", 0), "https://a.b/c");
        assert_eq!(resolve("localhost:3000/x", 0), "http://localhost:3000/x");
        assert_eq!(resolve("192.168.1.1", 0), "http://192.168.1.1");
        assert_eq!(resolve("tokopedia.com/cari?q=a", 0), "https://tokopedia.com/cari?q=a");
        assert_eq!(resolve("C:\\a b\\x.html", 0), "file:///C:/a%20b/x.html");
        assert_eq!(resolve("harga beras", 0), "https://www.google.com/search?q=harga+beras");
        assert_eq!(resolve("1+1=2 & é", 1), "https://duckduckgo.com/?q=1%2B1%3D2+%26+%C3%A9");
        assert!(resolve("javascript:alert(1)", 0).starts_with("https://www.google.com/search"));
        assert!(resolve("3.14", 0).starts_with("https://www.google.com/search"));
        assert!(resolve("node.js:abc", 0).starts_with("https://www.google.com/search"));
        assert!(resolve("x", 99).starts_with("https://www.google.com/"));
    }

    #[test]
    fn blokir_hanya_domain_yang_tepat() {
        assert!(is_blocked("https://ad.doubleclick.net/x"));
        assert!(is_blocked("https://doubleclick.net"));
        assert!(!is_blocked("https://notdoubleclick.net/"));
        assert!(!is_blocked("https://example.com/?u=https://ad.doubleclick.net/"));
        assert!(!is_blocked("https://www.youtube.com/watch?v=1"));
        assert!(!is_blocked("https://doubleclick.net@example.com/"));
    }

    #[test]
    fn saran_tanpa_duplikat() {
        let m = vec![Bookmark { url: "https://y.com/".into(), title: "YouTube".into() }];
        let h = vec![
            Visit { url: "https://y.com/".into(), title: "YouTube".into(), time: 1 },
            Visit { url: "https://z.com/you".into(), title: "Z".into(), time: 2 },
        ];
        assert_eq!(suggest("YOU", &m, &h, 7).len(), 2);
        assert_eq!(suggest("you", &m, &h, 1).len(), 1);
        assert!(suggest("  ", &m, &h, 7).is_empty());
    }

    #[test]
    fn simpan_muat_dan_berkas_rusak() {
        let d = std::env::temp_dir().join(format!("madify-uji-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let s = Settings { engine: 2, ..Default::default() };
        assert!(save(&d, "a.json", &s) && save(&d, "a.json", &s));
        assert_eq!(load::<Settings>(&d, "a.json").unwrap().engine, 2);
        std::fs::write(d.join("a.json"), b"{rusak").unwrap();
        assert!(load::<Settings>(&d, "a.json").is_none());
        assert!(d.join("a.json.rusak").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn default_tidak_melepas_tab() {
        let s = Settings::default();
        assert_eq!(s.discard_min, 0);
        assert!(s.sleep_secs > 0);
    }

    #[test]
    fn bang_dan_kalkulator_omnibox() {
        assert_eq!(bang_resolve("!yt lofi beats"), Some(("YouTube", "https://www.youtube.com/results?search_query=lofi+beats".into())));
        assert_eq!(bang_resolve("!gh rust webview2"), Some(("GitHub", "https://github.com/search?q=rust+webview2".into())));
        assert_eq!(bang_resolve("!yt"), None);
        assert_eq!(bang_resolve("!unknown test"), None);
        assert_eq!(resolve("!yt rust", 0), "https://www.youtube.com/results?search_query=rust");
        assert_eq!(eval_math("125000*12"), Some("1500000".into()));
        assert_eq!(eval_math("(45 + 55) / 4"), Some("25".into()));
        assert_eq!(eval_math("2^10"), Some("1024".into()));
        assert_eq!(eval_math("= 10 / 4"), Some("2.5".into()));
        assert_eq!(eval_math("10 / 0"), None);
        assert_eq!(eval_math("192.168.1.1"), None);
        assert_eq!(eval_math("42"), None);
    }

    #[test]
    fn ruang_kerja_simpan_muat() {
        let d = std::env::temp_dir().join(format!("madify-uji-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut ws = default_workspaces(Session {
            tabs: vec![SavedTab { url: "https://example.com".into(), title: "Ex".into(), pinned: true, group: 0 }],
            active: 0,
            groups: vec![],
        });
        ws.list.push(Workspace { name: "Kerja".into(), color: 4, session: Session::default() });
        ws.active = 1;
        assert!(save(&d, "workspaces.json", &ws));
        let loaded = load::<Workspaces>(&d, "workspaces.json").unwrap();
        assert_eq!(loaded.active, 1);
        assert_eq!(loaded.list.len(), 2);
        assert_eq!(loaded.list[0].session.tabs.len(), 1);
        assert!(loaded.list[0].session.tabs[0].pinned);
        assert_eq!(loaded.list[1].name, "Kerja");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn upgrade_https_utf8_dan_lokal() {
        assert_eq!(upgrade_https("🔥🔥"), "🔥🔥");
        assert_eq!(upgrade_https("🔥abcde"), "🔥abcde");
        assert_eq!(upgrade_https("http://"), "http://");
        assert_eq!(upgrade_https("http://contoh.id"), "https://contoh.id");
        assert_eq!(upgrade_https("HTTP://CONTOH.ID/a"), "https://CONTOH.ID/a");
        assert_eq!(upgrade_https("http://localhost:8080"), "http://localhost:8080");
        assert_eq!(upgrade_https("http://192.168.1.1"), "http://192.168.1.1");
    }

    #[test]
    fn ram_cache_default_dan_serde() {
        let s = Settings::default();
        assert!(!s.ram_cache);
        let on = Settings { ram_cache: true, ..Default::default() };
        let raw = serde_json::to_vec(&on).unwrap();
        let back: Settings = serde_json::from_slice(&raw).unwrap();
        assert!(back.ram_cache);
        // Kompatibilitas mundur: JSON lama tanpa field `ram_cache` harus bernilai `false`.
        let old: Settings = serde_json::from_slice(br#"{"engine":2,"adblock":false}"#).unwrap();
        assert_eq!(old.engine, 2);
        assert!(!old.adblock);
        assert!(!old.ram_cache);
        // Field yang hilang memakai default baru: HTTPS-Only aktif.
        assert!(old.https_only);
        assert!(Settings::default().https_only);
    }

    #[test]
    fn dpapi_dan_proxy_rahasia() {
        let sealed = seal_proxy("socks5://alice:secret@10.0.0.2:1080");
        assert!(sealed.starts_with("dpapi:"));
        assert_eq!(unseal_proxy(&sealed), "socks5://alice:secret@10.0.0.2:1080");
        assert_eq!(unseal_proxy("socks5://127.0.0.1:1080"), "socks5://127.0.0.1:1080");
        assert_eq!(redact_proxy("http://alice:secret@10.0.0.2:8080/"), "http://10.0.0.2:8080/");
        let d = std::env::temp_dir().join(format!("velora-dpapi-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let acc = crate::google::Account { name: "Uji".into(), email: "uji@contoh.test".into() };
        assert!(save_secret(&d, "akun.json", &acc));
        let raw = std::fs::read(d.join("akun.json")).unwrap();
        assert!(raw.starts_with(b"VLRA1"));
        let back: crate::google::Account = load_secret(&d, "akun.json").unwrap();
        assert_eq!(back.email, "uji@contoh.test");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn strip_tracking_url_case_insensitive() {
        assert_eq!(strip_tracking_url("HTTPS://example.com/?utm_source=x"), "HTTPS://example.com/");
        assert_eq!(strip_tracking_url("HTTP://example.com/p?a=1&FBCLID=abc&b=2#sec"), "HTTP://example.com/p?a=1&b=2#sec");
        assert_eq!(strip_tracking_url("HtTpS://example.com/?gclid=1"), "HtTpS://example.com/");
        assert_eq!(strip_tracking_url("ftp://example.com/?utm_source=x"), "ftp://example.com/?utm_source=x");
    }

    #[test]
    fn velora_shield_terurut_dan_parser() {
        // Pastikan BLOCKED selalu terurut ketat untuk pencarian biner O(log N).
        for w in BLOCKED.windows(2) {
            assert!(w[0] < w[1], "BLOCKED tidak terurut: {} >= {}", w[0], w[1]);
        }
        assert!(is_blocked("https://www.youtube.com/youtubei/v1/player/ad_break?key=x"));
        assert!(is_blocked("https://www.youtube.com/pagead/interaction/"));
        assert!(is_blocked("https://cdn.monetag.com/script.js"));
        assert!(is_blocked("https://cdn.random-ad.xyz/ntfc.php?p=12345"));
        assert!(is_blocked("https://cdn.random-ad.xyz/pfe/current/tag.min.js?z=99"));
        assert!(is_blocked("https://js.wpadmngr.com/static/adManager.js"));
        assert!(is_blocked("https://a1b2c3d4e5.0f1e2d3c4b.com/0123456789abcdef0123456789abcdef.js"));
        assert!(is_cross_origin_ad_script("https://ve.samletfalco.com/r2ZFo1QowXYGy0Q5G/121024", "twgd.online"));
        assert!(is_cross_origin_ad_script("https://cd.new-rotated-ad.xyz/AbC123dEf456GhI78/987654", "twgz.online"));
        assert!(!is_cross_origin_ad_script("https://cdnjs.cloudflare.com/ajax/libs/jquery/3.5.1/jquery.min.js", "twgd.online"));
        assert!(!is_cross_origin_ad_script("https://twgd.online/r2ZFo1QowXYGy0Q5G/121024", "twgd.online"));
        assert!(!is_blocked("https://www.youtube.com/watch?v=dQw4w9WgXcQ"));

        let parsed = parse_filter_hosts(
            "# comment\n! adblock comment\n0.0.0.0 ads.bad.test\n127.0.0.1 track.bad.test # note\n||pop.bad.test^\nyoutube.com\nt.co\nbit.ly\nlocalhost\nnot a host\n",
        );
        assert_eq!(parsed, vec!["ads.bad.test", "track.bad.test", "pop.bad.test"]);
        assert_eq!(parse_shield_rev("# Velora Shield\n# rev: deadbeef1234\nads.test\n").as_deref(), Some("deadbeef1234"));
        assert_eq!(parse_shield_rev("ads.test\n"), None);
        assert_eq!(parse_github_commit_sha(br#"[{"sha":"0123abcd"}] "#).as_deref(), Some("0123abcd"));
        assert_eq!(parse_github_commit_sha(br#"[{"sha":"not-hex!"}]"#), None);
        assert_eq!(
            parse_search_suggestions(br#"["rust",["rust lang","rust tutorial","RUST LANG",""]]"#),
            vec!["rust lang", "rust tutorial"]
        );
        let mut h = vec![
            Visit { url: "https://old.test".into(), title: "Old".into(), time: now().saturating_sub(40 * 86_400) },
            Visit { url: "https://new.test".into(), title: "New".into(), time: now() },
        ];
        assert!(prune_old_history(&mut h, 30));
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].url, "https://new.test");
    }
}
