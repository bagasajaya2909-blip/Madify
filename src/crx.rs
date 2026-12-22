//! Ekstensi dari Chrome Web Store: unduh paketnya, cocokkan pemiliknya, bongkar, dan baca manifestnya.
use crate::google::{http_max, sha256};
use crate::lang::{tr, trf};
use serde_json::Value;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use windows::Win32::Security::Cryptography::*;

pub const STORE: &str = "https://chromewebstore.google.com/category/extensions";
const MAX: usize = 120_000_000;

#[derive(Clone, Default)]
pub struct Info {
    pub name: String,
    pub version: String,
    pub about: String,
    /// Halaman tombol dan halaman pilihan, relatif terhadap folder ekstensi.
    pub popup: String,
    pub options: String,
    pub icon: Option<PathBuf>,
    /// Yang bisa dilakukan ekstensi ini, dalam bahasa pengguna.
    pub access: Vec<String>,
    /// Izin mentah, untuk mengetahui apakah pembaruan meminta lebih.
    wants: Vec<String>,
}

const SENSITIVE_PERMS: &[&str] = &[
    "cookies",
    "webRequest",
    "webRequestBlocking",
    "proxy",
    "debugger",
    "nativeMessaging",
    "management",
    "clipboardRead",
];

fn is_broad_pattern(w: &str) -> bool {
    w == "<all_urls>" || w.split_once("://").is_some_and(|(_, r)| r == "*" || r.starts_with("*/"))
}

impl Info {
    /// Daftar izin mentah dari manifest (permissions, host_permissions, content_scripts matches).
    pub fn wants(&self) -> &[String] {
        &self.wants
    }

    /// Benar bila ekstensi meminta akses baca/ubah ke semua situs (`<all_urls>`, `*://*/*`, dll.).
    pub fn has_broad_access(&self) -> bool {
        self.wants.iter().any(|w| is_broad_pattern(w))
    }

    /// Benar bila ekstensi meminta API sensitif (cookie, jaringan, proxy, debugger, dll.).
    pub fn has_sensitive_perm(&self) -> bool {
        self.wants.iter().any(|w| SENSITIVE_PERMS.contains(&w.as_str()))
    }

    /// Label singkat untuk lencana peringatan di daftar & halaman detail ekstensi.
    pub fn risk_badge(&self) -> Option<&'static str> {
        if self.has_broad_access() {
            Some("Akses luas")
        } else if self.has_sensitive_perm() {
            Some("Izin sensitif")
        } else {
            None
        }
    }

    /// Pesan peringatan lengkap untuk dialog pasang & kartu izin.
    pub fn risk_warning(&self) -> Option<&'static str> {
        match (self.has_broad_access(), self.has_sensitive_perm()) {
            (true, true) => Some("Akses luas & izin sensitif: pastikan ekstensi ini terpercaya"),
            (true, false) => Some("Akses luas: bisa membaca & mengubah semua situs"),
            (false, true) => Some("Izin sensitif: pastikan ekstensi ini terpercaya"),
            (false, false) => None,
        }
    }
}

pub enum Msg {
    /// Unduhan/pembongkaran siap dikonfirmasi: (id, info, dari berkas .crx lokal).
    Ready(String, Info, bool),
    Failed(String),
    Refreshed {
        updated: usize,
        approvals: Vec<(String, Info, Vec<String>)>,
        manual: bool,
        checked_at: u64,
    },
}

pub enum Refresh {
    None,
    Staged,
    NeedsApproval(Box<Info>, Vec<String>),
}

fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// Id ekstensi bila alamat ini halaman ekstensi di Chrome Web Store (domain baru/lama, termasuk `/u/N/`).
pub fn store_id(url: &str) -> Option<&str> {
    let path = url
        .strip_prefix("https://chromewebstore.google.com/")
        .or_else(|| url.strip_prefix("https://chrome.google.com/"))?;
    let path = path.split(['?', '#']).next()?;
    let path = match path.strip_prefix("u/") {
        Some(rest) => rest.split_once('/').map_or(path, |(_, tail)| tail),
        None => path,
    };
    let rest = path.strip_prefix("detail/").or_else(|| path.strip_prefix("webstore/detail/"))?;
    rest.split('/').find(|p| valid(p))
}

/// Ekstrak ID ekstensi 32 huruf dari nama berkas `.crx` (mis. `gighmmpiobklfepjocnamgkkbiglidom_28306.crx`).
pub fn id_from_crx_name(name: &str) -> Option<String> {
    let base = Path::new(name).file_name()?.to_str()?;
    let stem = base.strip_suffix(".crx").or_else(|| base.strip_suffix(".CRX"))?;
    let cand = stem.split(['_', '-', '.']).next()?.to_ascii_lowercase();
    valid(&cand).then_some(cand)
}

pub fn folder(dir: &Path, id: &str) -> PathBuf {
    dir.join("ekstensi").join(id)
}

pub fn pending_folder(dir: &Path, id: &str) -> PathBuf {
    dir.join("ekstensi").join(format!("{id}.baru"))
}

/// Izin baru yang diminta `new` dibandingkan `old`, dalam bahasa pengguna.
pub fn extra_access(old: &Info, new: &Info) -> Vec<String> {
    let added: Vec<String> = new.wants.iter().filter(|w| !old.wants.contains(w)).cloned().collect();
    if added.is_empty() { vec![] } else { access(&added) }
}

pub fn has_extra_wants(old: &Info, new: &Info) -> bool {
    new.wants.iter().any(|w| !old.wants.contains(w))
}

fn varint(b: &mut &[u8]) -> Option<u64> {
    let mut v = 0;
    for i in 0..10 {
        let (x, rest) = b.split_first()?;
        *b = rest;
        v |= ((x & 0x7f) as u64) << (7 * i);
        if x & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Isian bertipe byte dari satu pesan protobuf: (nomor, isi). Field tipe lain dilewati.
fn fields(mut b: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    let mut out = vec![];
    while !b.is_empty() {
        let tag = varint(&mut b)?;
        match tag & 7 {
            0 => {
                varint(&mut b)?;
            }
            1 => b = b.get(8..)?,
            2 => {
                let n = varint(&mut b)? as usize;
                out.push((tag >> 3, b.get(..n)?));
                b = &b[n..];
            }
            5 => b = b.get(4..)?,
            _ => return None,
        }
    }
    Some(out)
}

fn id_from_raw(raw16: &[u8]) -> Option<String> {
    if raw16.len() != 16 {
        return None;
    }
    Some(raw16.iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect())
}

fn sha256_parts(parts: &[&[u8]]) -> Option<[u8; 32]> {
    struct HashGuard(BCRYPT_HASH_HANDLE);
    impl Drop for HashGuard {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                let _ = unsafe { BCryptDestroyHash(self.0) };
            }
        }
    }
    unsafe {
        let mut h = BCRYPT_HASH_HANDLE::default();
        if BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, None, None, 0).is_err() {
            return None;
        }
        let guard = HashGuard(h);
        for p in parts {
            if BCryptHashData(guard.0, p, 0).is_err() {
                return None;
            }
        }
        let mut out = [0u8; 32];
        if BCryptFinishHash(guard.0, &mut out, 0).is_err() {
            return None;
        }
        Some(out)
    }
}

fn asn1_len(b: &mut &[u8]) -> Option<usize> {
    let (&first, rest) = b.split_first()?;
    *b = rest;
    if first & 0x80 == 0 {
        return Some(first as usize);
    }
    let count = (first & 0x7f) as usize;
    if count == 0 || count > 4 {
        return None;
    }
    let len_bytes = b.get(..count)?;
    *b = &b[count..];
    let mut n = 0usize;
    for &x in len_bytes {
        n = (n << 8) | x as usize;
    }
    Some(n)
}

/// Konversi tanda tangan ECDSA DER (`SEQUENCE { INTEGER r, INTEGER s }`) ke format P1363 (`r || s`).
fn der_ecdsa_to_p1363(mut der: &[u8], coord: usize) -> Option<Vec<u8>> {
    if *der.first()? != 0x30 {
        return None;
    }
    der = &der[1..];
    let seq_len = asn1_len(&mut der)?;
    if seq_len != der.len() {
        return None;
    }
    let mut out = vec![0u8; coord * 2];
    for part in 0..2 {
        if *der.first()? != 0x02 {
            return None;
        }
        der = &der[1..];
        let n = asn1_len(&mut der)?;
        let mut val = der.get(..n)?;
        der = &der[n..];
        if val.is_empty() {
            return None;
        }
        if val.len() > 1 && val[0] == 0 {
            val = &val[1..];
        }
        if val.len() > coord {
            return None;
        }
        let start = part * coord + (coord - val.len());
        out[start..start + val.len()].copy_from_slice(val);
    }
    der.is_empty().then_some(out)
}

/// Verifikasi satu bukti tanda tangan CRX3 (RSA PKCS#1 v1.5 SHA-256 atau ECDSA SHA-256) via CNG.
fn verify_proof(is_rsa: bool, key_der: &[u8], sig: &[u8], digest: &[u8; 32]) -> bool {
    struct KeyGuard(BCRYPT_KEY_HANDLE);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                let _ = unsafe { BCryptDestroyKey(self.0) };
            }
        }
    }
    unsafe {
        let mut cb = 0u32;
        if CryptDecodeObjectEx(X509_ASN_ENCODING, X509_PUBLIC_KEY_INFO, key_der, 0, None, None, &mut cb).is_err() || cb == 0 {
            return false;
        }
        let words = (cb as usize).div_ceil(size_of::<usize>());
        let mut aligned = vec![0usize; words];
        if CryptDecodeObjectEx(X509_ASN_ENCODING, X509_PUBLIC_KEY_INFO, key_der, 0, None, Some(aligned.as_mut_ptr() as *mut _), &mut cb).is_err() {
            return false;
        }
        let mut hkey = BCRYPT_KEY_HANDLE::default();
        if CryptImportPublicKeyInfoEx2(
            X509_ASN_ENCODING,
            aligned.as_ptr() as *const CERT_PUBLIC_KEY_INFO,
            CRYPT_IMPORT_PUBLIC_KEY_FLAGS(0),
            None,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let guard = KeyGuard(hkey);
        if is_rsa {
            let pad = BCRYPT_PKCS1_PADDING_INFO { pszAlgId: BCRYPT_SHA256_ALGORITHM };
            BCryptVerifySignature(guard.0, Some(&pad as *const _ as *const _), digest, sig, BCRYPT_PAD_PKCS1).is_ok()
        } else {
            let mut bits = [0u8; 4];
            let mut got = 0u32;
            if BCryptGetProperty(BCRYPT_HANDLE(guard.0 .0), BCRYPT_KEY_LENGTH, Some(&mut bits), &mut got, 0).is_err() || got != 4 {
                return false;
            }
            let coord = (u32::from_ne_bytes(bits) as usize).div_ceil(8);
            if coord == 0 {
                return false;
            }
            let Some(p1363) = der_ecdsa_to_p1363(sig, coord) else { return false };
            BCryptVerifySignature(guard.0, None, digest, &p1363, BCRYPT_FLAGS(0)).is_ok()
        }
    }
}

/// Pisahkan paket CRX3 menjadi (id, kunci publik pemilik, arsip ZIP) setelah memverifikasi
/// bahwa `signed_header_data.crx_id` cocok dengan kunci publik dan tanda tangan kriptografinya valid.
fn split<'a>(raw: &'a [u8], expected_id: Option<&str>) -> Option<(String, &'a [u8], &'a [u8])> {
    let num = |at: usize| Some(u32::from_le_bytes(raw.get(at..at + 4)?.try_into().ok()?) as usize);
    if !raw.starts_with(b"Cr24") || num(4)? != 3 {
        return None;
    }
    let end = num(8)?.checked_add(12)?;
    let (head, zip) = (raw.get(12..end)?, raw.get(end..)?);
    if !zip.starts_with(b"PK") {
        return None;
    }
    let head_fields = fields(head)?;
    let signed_header_data = head_fields.iter().find(|f| f.0 == 10_000)?.1;
    let crx_id = fields(signed_header_data)?.into_iter().find(|f| f.0 == 1)?.1;
    let id = id_from_raw(crx_id)?;
    if expected_id.is_some_and(|want| want != id) {
        return None;
    }
    let shd_len = u32::try_from(signed_header_data.len()).ok()?.to_le_bytes();
    let digest = sha256_parts(&[b"CRX3 SignedData\0", &shd_len, signed_header_data, zip])?;
    let key = head_fields.iter().filter(|f| f.0 == 2 || f.0 == 3).find_map(|(tag, proof)| {
        let pf = fields(proof)?;
        let key = pf.iter().find(|f| f.0 == 1)?.1;
        let sig = pf.iter().find(|f| f.0 == 2)?.1;
        if &sha256(key)[..16] != crx_id {
            return None;
        }
        verify_proof(*tag == 2, key, sig, &digest).then_some(key)
    })?;
    Some((id, key, zip))
}

fn b64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn json(file: &Path) -> Option<Value> {
    let raw = std::fs::read(file).ok()?;
    serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw)).ok()
}

/// Teks manifest; `__MSG_nama__` diambil dari folder bahasa ekstensi.
fn text(dir: &Path, m: &Value, s: &str) -> String {
    let Some(key) = s.strip_prefix("__MSG_").and_then(|s| s.strip_suffix("__")) else { return s.into() };
    let code = crate::lang::code().replace('-', "_");
    let own = m["default_locale"].as_str().unwrap_or("en");
    for l in [code.as_str(), code.split('_').next().unwrap_or("en"), own, "en"] {
        let Some(v) = json(&dir.join("_locales").join(l).join("messages.json")) else { continue };
        let hit = v.as_object().and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)));
        if let Some(t) = hit.and_then(|(_, v)| v["message"].as_str()) {
            return t.into();
        }
    }
    key.into()
}

/// Berkas di dalam folder ekstensi; alamat yang keluar dari folder itu tidak dipakai.
fn page(v: &Value) -> String {
    let p = v.as_str().unwrap_or("").trim_start_matches('/');
    if p.contains("..") || p.contains(':') || p.contains('\\') { String::new() } else { p.into() }
}

fn access(wants: &[String]) -> Vec<String> {
    let host = |w: &&String| w.contains("://") || *w == "<all_urls>";
    let mut out = vec![];
    if wants.iter().any(|w| is_broad_pattern(w)) {
        out.push(tr("Membaca dan mengubah isi semua situs yang kamu buka").to_string());
    } else {
        let mut sites: Vec<&str> = wants.iter().filter(host).filter_map(|w| w.split("://").nth(1)?.split('/').next()).map(|h| h.trim_start_matches("*.")).collect();
        sites.sort();
        sites.dedup();
        if !sites.is_empty() {
            let more = if sites.len() > 3 { ", …" } else { "" };
            out.push(trf("Membaca dan mengubah isi {}", &[&format!("{}{more}", sites[..sites.len().min(3)].join(", "))]));
        }
    }
    let has = |n: &[&str]| wants.iter().any(|w| n.contains(&w.as_str()));
    for (names, line) in [
        (&["cookies"][..], "Membaca dan mengubah cookie situs"),
        (&["webRequest", "webRequestBlocking"][..], "Memantau atau mengubah lalu lintas jaringan"),
        (&["tabs", "webNavigation", "history"][..], "Melihat alamat yang kamu kunjungi"),
        (&["downloads"][..], "Mengatur unduhan"),
        (&["clipboardRead"][..], "Membaca papan klip"),
        (&["proxy", "debugger"][..], "Mengendalikan koneksi atau halaman"),
        (&["nativeMessaging"][..], "Berbicara dengan aplikasi lain di komputer ini"),
        (&["management"][..], "Mengatur ekstensi lain"),
    ] {
        if has(names) {
            out.push(tr(line).into());
        }
    }
    out
}

/// Baca manifest ekstensi yang sudah dibongkar.
pub fn read(dir: &Path) -> Result<Info, String> {
    let m = json(&dir.join("manifest.json")).ok_or_else(|| tr("Paket ekstensinya rusak.").to_string())?;
    if m.get("theme").is_some() || m.get("app").is_some() {
        return Err(tr("Ini tema atau aplikasi Chrome, bukan ekstensi.").into());
    }
    if m["manifest_version"].as_u64() != Some(3) {
        return Err(tr("Ekstensi ini memakai format lama (Manifest V2) yang sudah tidak didukung mesin Chromium.").into());
    }
    let list = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(String::from).collect() };
    let mut wants = list(&m["permissions"]);
    wants.extend(list(&m["host_permissions"]));
    wants.extend(m["content_scripts"].as_array().into_iter().flatten().flat_map(|c| list(&c["matches"])));
    wants.sort();
    wants.dedup();
    let icon = m["icons"].as_object().and_then(|o| {
        let mut all: Vec<(i32, &Value)> = o.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v))).collect();
        all.sort_by_key(|(n, _)| if *n >= 48 { *n } else { 10_000 - n });
        let p = page(all.first()?.1);
        (!p.is_empty()).then(|| dir.join(p))
    });
    let options = page(&m["options_ui"]["page"]);
    Ok(Info {
        name: text(dir, &m, m["name"].as_str().unwrap_or("?")),
        version: m["version"].as_str().unwrap_or("0").into(),
        about: text(dir, &m, m["description"].as_str().unwrap_or("")),
        popup: page(&m["action"]["default_popup"]),
        options: if options.is_empty() { page(&m["options_page"]) } else { options },
        icon,
        access: access(&wants),
        wants,
    })
}

fn address(id: &str, version: &str, response: &str) -> String {
    let engine = crate::engine::version().split(' ').next().filter(|s| !s.is_empty()).unwrap_or("120.0.0.0");
    format!(
        "https://clients2.google.com/service/update2/crx?response={response}&os=win&arch=x64&os_arch=x86_64&prod=chromiumcrx\
         &prodchannel=&prodversion={engine}&lang={}&acceptformat=crx3&x=id%3D{id}{version}%26uc",
        crate::lang::code()
    )
}

/// Unduh ekstensi dan siapkan di `<id>.baru`. Belum dipasang ke mesin.
/// Unduhannya lewat HTTPS dari Google, dan kunci di paketnya harus cocok dengan `id`.
pub fn fetch(dir: &Path, id: &str) -> Result<Info, String> {
    let bad = || tr("Paket ekstensinya rusak.").to_string();
    if !valid(id) {
        return Err(bad());
    }
    let raw = http_max("GET", &address(id, "%26installsource%3Dondemand", "redirect"), "", &[], MAX).map_err(|e| match e.as_str() {
        "HTTP 204" | "HTTP 404" => tr("Chrome Web Store tidak menyediakan ekstensi ini untuk Madify.").into(),
        _ => e,
    })?;
    let (_, key, zip) = split(&raw, Some(id)).ok_or_else(bad)?;
    unpack(dir, id, key, zip)
}

fn unpack(dir: &Path, id: &str, key: &[u8], zip: &[u8]) -> Result<Info, String> {
    let e = |e: std::io::Error| e.to_string();
    let new = dir.join("ekstensi").join(format!("{id}.baru"));
    if new.exists() {
        std::fs::remove_dir_all(&new).map_err(e)?;
    }
    std::fs::create_dir_all(&new).map_err(e)?;
    let out = (|| {
        let file = new.join("paket.zip");
        std::fs::write(&file, zip).map_err(e)?;
        // tar bawaan Windows membaca ZIP dan menolak nama berkas yang keluar dari folder tujuan.
        let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32\\tar.exe");
        let run = std::process::Command::new(tar).arg("-xf").arg(&file).arg("-C").arg(&new).creation_flags(0x0800_0000).output().map_err(e)?;
        std::fs::remove_file(&file).map_err(e)?;
        if !run.status.success() {
            return Err(tr("Paket ekstensinya rusak.").to_string());
        }
        // Folder tanda tangan toko tidak diterima mesin untuk ekstensi yang dimuat dari folder.
        let _ = std::fs::remove_dir_all(new.join("_metadata"));
        let info = read(&new)?;
        // Dengan kunci aslinya, id ekstensi sama seperti di Chrome.
        let file = new.join("manifest.json");
        let mut m = json(&file).unwrap_or_default();
        m["key"] = b64(key).into();
        if let Some(o) = m.as_object_mut() {
            o.remove("update_url");
        }
        std::fs::write(&file, m.to_string()).map_err(e)?;
        Ok(info)
    })();
    if out.is_err() {
        let _ = std::fs::remove_dir_all(&new);
    }
    out
}

/// Pasang folder yang sudah disiapkan. Folder lama baru dihapus setelah penggantinya di tempat.
pub fn swap(dir: &Path, id: &str) -> std::io::Result<()> {
    let base = dir.join("ekstensi");
    let (now, new, old) = (base.join(id), base.join(format!("{id}.baru")), base.join(format!("{id}.lama")));
    if new.join("manifest.json").is_file() {
        if now.exists() {
            if old.exists() {
                std::fs::remove_dir_all(&old)?;
            }
            std::fs::rename(&now, &old)?;
        }
        if let Err(e) = std::fs::rename(&new, &now) {
            let _ = std::fs::rename(&old, &now);
            return Err(e);
        }
    }
    let _ = std::fs::remove_dir_all(old);
    Ok(())
}

pub fn discard(dir: &Path, id: &str) {
    let _ = std::fs::remove_dir_all(dir.join("ekstensi").join(format!("{id}.baru")));
}

fn offered(xml: &str) -> Option<&str> {
    let t = &xml[xml.find("<updatecheck")?..];
    let t = &t[..t.find('>')?];
    let v = t.split(" version=\"").nth(1)?.split('"').next()?;
    (t.contains("status=\"ok\"") && !v.is_empty()).then_some(v)
}

/// Baca berkas `.crx` lokal, verifikasi tanda tangan CRX3, lalu siapkan di `<id>.baru`.
pub fn fetch_file(dir: &Path, path: &Path) -> Result<(String, Info), String> {
    let bad = || tr("Paket ekstensinya rusak.").to_string();
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() as usize > MAX {
        return Err(bad());
    }
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    let (id, key, zip) = split(&raw, None).ok_or_else(bad)?;
    let info = unpack(dir, &id, key, zip)?;
    Ok((id, info))
}

fn copy_tree(src: &Path, dst: &Path, depth: u32) -> std::io::Result<()> {
    if depth > 32 {
        return Ok(());
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "_metadata" || name == ".git" {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let target = dst.join(&name);
        if ft.is_dir() {
            copy_tree(&entry.path(), &target, depth + 1)?;
        } else if ft.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Validasi folder ekstensi pengembang, salin ke `ekstensi/<slot>`, dan kembalikan infonya.
pub fn stage_folder(dir: &Path, src: &Path, slot: &str) -> Result<Info, String> {
    let _ = read(src)?;
    let e = |e: std::io::Error| e.to_string();
    let new = dir.join("ekstensi").join(format!("{slot}.baru"));
    if new.exists() {
        std::fs::remove_dir_all(&new).map_err(e)?;
    }
    let res = copy_tree(src, &new, 0).map_err(e).and_then(|_| {
        let info = read(&new)?;
        swap(dir, slot).map_err(e)?;
        Ok(info)
    });
    if res.is_err() {
        let _ = std::fs::remove_dir_all(&new);
    }
    res
}

/// Siapkan versi baru sebuah ekstensi; dipakai saat Madify dibuka berikutnya.
/// Bila versi baru meminta izin tambahan, paket tetap disimpan di `.baru` untuk diminta persetujuan pengguna.
pub fn refresh(dir: &Path, id: &str, now: &Info) -> Refresh {
    let ask = address(id, &format!("%26v%3D{}", now.version), "updatecheck");
    let Ok(raw) = http_max("GET", &ask, "", &[], 1_000_000) else { return Refresh::None };
    let xml = String::from_utf8_lossy(&raw);
    if offered(&xml).is_none_or(|v| v == now.version) {
        return Refresh::None;
    }
    match fetch(dir, id) {
        Ok(new) if has_extra_wants(now, &new) => {
            let added = extra_access(now, &new);
            Refresh::NeedsApproval(Box::new(new), added)
        }
        Ok(_) => Refresh::Staged,
        Err(_) => Refresh::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alamat_toko() {
        let id = "ddkjiahejlhfcafbddmgiahcphecmpfh";
        assert_eq!(store_id(&format!("https://chromewebstore.google.com/detail/ublock-origin-lite/{id}?hl=en")), Some(id));
        assert_eq!(store_id(&format!("https://chromewebstore.google.com/detail/{id}")), Some(id));
        assert_eq!(store_id(&format!("https://chromewebstore.google.com/u/0/detail/adblock/{id}")), Some(id));
        assert_eq!(store_id(&format!("https://chrome.google.com/webstore/detail/adblock/{id}?hl=id")), Some(id));
        assert_eq!(store_id("https://chromewebstore.google.com/category/extensions"), None);
        assert_eq!(store_id(&format!("https://palsu.com/detail/x/{id}")), None);
        assert_eq!(id_from_crx_name("gighmmpiobklfepjocnamgkkbiglidom_28306.crx").as_deref(), Some("gighmmpiobklfepjocnamgkkbiglidom"));
        assert_eq!(id_from_crx_name("C:\\Downloads\\GIGHMMPIOBKLFEPJOCNAMGKKBIGLIDOM_6_58_1_0.crx").as_deref(), Some("gighmmpiobklfepjocnamgkkbiglidom"));
        assert_eq!(id_from_crx_name("biasa.zip"), None);
    }

    fn pb_bytes(field: u64, data: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        let mut v = (field << 3) | 2;
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
        let mut n = data.len() as u64;
        loop {
            let mut b = (n & 0x7f) as u8;
            n >>= 7;
            if n != 0 {
                b |= 0x80;
            }
            out.push(b);
            if n == 0 {
                break;
            }
        }
        out.extend_from_slice(data);
        out
    }

    fn der_int(mut b: &[u8]) -> Vec<u8> {
        while b.len() > 1 && b[0] == 0 {
            b = &b[1..];
        }
        let mut out = vec![0x02];
        let pad = b[0] & 0x80 != 0;
        out.push((b.len() + pad as usize) as u8);
        if pad {
            out.push(0);
        }
        out.extend_from_slice(b);
        out
    }

    #[test]
    fn paket_crx() {
        // Bangun paket CRX3 bertanda tangan ECDSA P-256 sungguhan memakai CNG.
        let mut hkey = BCRYPT_KEY_HANDLE::default();
        unsafe {
            assert!(BCryptGenerateKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, &mut hkey, 256, 0).is_ok());
            assert!(BCryptFinalizeKeyPair(hkey, 0).is_ok());
        }
        let mut blob_len = 0u32;
        unsafe { assert!(BCryptExportKey(hkey, None, BCRYPT_ECCPUBLIC_BLOB, None, &mut blob_len, 0).is_ok()) };
        let mut blob = vec![0u8; blob_len as usize];
        unsafe { assert!(BCryptExportKey(hkey, None, BCRYPT_ECCPUBLIC_BLOB, Some(&mut blob), &mut blob_len, 0).is_ok()) };
        // BCRYPT_ECCKEY_BLOB header = 8 byte (dwMagic + cbKey), diikuti X (32 byte) dan Y (32 byte).
        assert_eq!(blob.len(), 8 + 64);
        let mut spki: Vec<u8> = vec![
            0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01,
            0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04,
        ];
        spki.extend_from_slice(&blob[8..]);
        let crx_id_raw = &sha256(&spki)[..16];
        let id = id_from_raw(crx_id_raw).unwrap();
        let shd = pb_bytes(1, crx_id_raw);
        let zip = b"PK isi zip uji";
        let digest = sha256_parts(&[b"CRX3 SignedData\0", &(shd.len() as u32).to_le_bytes(), &shd, zip]).unwrap();
        let mut sig_raw = [0u8; 64];
        let mut sig_len = 0u32;
        unsafe {
            assert!(BCryptSignHash(hkey, None, &digest, Some(&mut sig_raw), &mut sig_len, BCRYPT_FLAGS(0)).is_ok());
            let _ = BCryptDestroyKey(hkey);
        }
        assert_eq!(sig_len, 64);
        let mut der_body = der_int(&sig_raw[..32]);
        der_body.extend(der_int(&sig_raw[32..]));
        let mut sig_der = vec![0x30, der_body.len() as u8];
        sig_der.extend(der_body);

        let mut proof = pb_bytes(1, &spki);
        proof.extend(pb_bytes(2, &sig_der));
        let mut head = pb_bytes(3, &proof);
        head.extend(pb_bytes(10_000, &shd));

        let mut raw = b"Cr24\x03\0\0\0".to_vec();
        raw.extend((head.len() as u32).to_le_bytes());
        raw.extend(&head);
        raw.extend(zip);

        assert_eq!(split(&raw, Some(&id)), Some((id.clone(), spki.as_slice(), &zip[..])));
        assert_eq!(split(&raw, None), Some((id.clone(), spki.as_slice(), &zip[..])));
        assert_eq!(split(&raw, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")), None);
        // Ubah 1 byte di ZIP -> tanda tangan harus menolak.
        let mut tampered = raw.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert_eq!(split(&tampered, Some(&id)), None);
        // Ubah 1 byte di header -> tanda tangan harus menolak.
        let mut bad_sig = raw.clone();
        let last_head = 12 + head.len() - 1;
        bad_sig[last_head] ^= 1;
        assert_eq!(split(&bad_sig, Some(&id)), None);
        // Potong di mana saja sebelum akhir ZIP -> ditolak.
        for n in 0..raw.len() - 1 {
            assert_eq!(split(&raw[..n], Some(&id)), None);
        }
        assert_eq!((b64(b"abcd"), b64(b"abc")), ("YWJjZA==".into(), "YWJj".into()));
    }

    #[test]
    fn paket_crx_nyata() {
        let Some(p) = std::env::var_os("MADIFY_UJI_CRX") else { return };
        let raw = std::fs::read(&p).expect("baca crx");
        let (id, key, zip) = split(&raw, None).expect("verifikasi CRX3 nyata gagal");
        assert_eq!(id.len(), 32);
        assert!(!key.is_empty());
        assert!(zip.starts_with(b"PK"));
        let dir = std::env::temp_dir().join(format!("madify-uji-crx-{}", std::process::id()));
        let info = unpack(&dir, &id, key, zip).expect("unpack CRX3 nyata gagal");
        assert!(!info.name.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn izin_dan_versi() {
        let w = |v: &[&str]| access(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>()).len();
        assert_eq!((w(&["storage"]), w(&["<all_urls>", "*://*/*", "tabs"]), w(&["https://a.com/*"])), (0, 2, 1));
        assert_eq!(w(&["cookies", "webRequest"]), 2);
        let mk = |v: &[&str]| Info { wants: v.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        assert_eq!(mk(&["storage"]).risk_badge(), None);
        assert_eq!(mk(&["<all_urls>"]).risk_badge(), Some("Akses luas"));
        assert_eq!(mk(&["https://*/*"]).risk_warning(), Some("Akses luas: bisa membaca & mengubah semua situs"));
        assert_eq!(mk(&["cookies"]).risk_badge(), Some("Izin sensitif"));
        assert_eq!(mk(&["<all_urls>", "proxy"]).risk_warning(), Some("Akses luas & izin sensitif: pastikan ekstensi ini terpercaya"));
        assert_eq!(offered("<app><updatecheck codebase=\"x\" version=\"1.2\" status=\"ok\"/></app>"), Some("1.2"));
        assert_eq!(offered("<app><updatecheck status=\"noupdate\"/></app>"), None);
        assert_eq!(page(&"../x.html".into()), "");
    }
}
