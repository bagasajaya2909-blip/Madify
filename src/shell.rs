//! Hubungan dengan Windows dan browser lain: browser default, dan bookmark yang bisa diimpor.
use crate::store::Bookmark;
use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const PROG: &str = "VeloraHTML";
const CLIENT: &str = "Software\\Clients\\StartMenuInternet\\Velora";

/// Velora sudah menjadi browser default untuk alamat https.
pub fn is_default() -> bool {
    unsafe {
        let Ok(r) = CoCreateInstance::<_, IApplicationAssociationRegistration>(&ApplicationAssociationRegistration, None, CLSCTX_INPROC_SERVER) else {
            return false;
        };
        let Ok(p) = r.QueryCurrentDefault(w!("https"), AT_URLPROTOCOL, AL_EFFECTIVE) else { return false };
        let id = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        id == PROG
    }
}

/// Daftarkan Velora sebagai browser, khusus pengguna ini. Uninstaller menghapus kunci yang sama.
fn register(exe: &Path) -> windows::core::Result<()> {
    let exe = exe.display();
    let (icon, open) = (format!("\"{exe}\",0"), format!("\"{exe}\" -- \"%1\""));
    let prog = format!("Software\\Classes\\{PROG}");
    let caps = format!("{CLIENT}\\Capabilities");
    let mut all: Vec<(String, &str, String)> = vec![
        (prog.clone(), "", "Velora Document".into()),
        (format!("{prog}\\DefaultIcon"), "", icon.clone()),
        (format!("{prog}\\shell\\open\\command"), "", open),
        (format!("{prog}\\Application"), "ApplicationName", "Velora Browser".into()),
        (format!("{prog}\\Application"), "ApplicationIcon", icon.clone()),
        (CLIENT.into(), "", "Velora Browser".into()),
        (format!("{CLIENT}\\DefaultIcon"), "", icon.clone()),
        (format!("{CLIENT}\\shell\\open\\command"), "", format!("\"{exe}\"")),
        (caps.clone(), "ApplicationName", "Velora Browser".into()),
        (caps.clone(), "ApplicationDescription", "Lightweight web browser written in Rust (based on Madify)".into()),
        (caps.clone(), "ApplicationIcon", icon),
        (format!("{caps}\\StartMenu"), "StartMenuInternet", "Velora".into()),
        ("Software\\RegisteredApplications".into(), "Velora", caps.clone()),
    ];
    all.extend(["http", "https"].map(|p| (format!("{caps}\\URLAssociations"), p, PROG.into())));
    all.extend([".htm", ".html", ".xhtml", ".shtml", ".webp", ".svg"].map(|p| (format!("{caps}\\FileAssociations"), p, PROG.into())));
    for (key, name, value) in all {
        let v: Vec<u16> = value.encode_utf16().chain([0]).collect();
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, Some(v.as_ptr() as _), v.len() as u32 * 2) }.ok()?;
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    Ok(())
}

/// Windows hanya mengizinkan pengguna sendiri yang memilih, jadi halaman pengaturannya dibuka.
pub fn ask_default() -> windows::core::Result<()> {
    register(&std::env::current_exe()?)?;
    let h = unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:defaultapps?registeredAppUser=Velora"), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if (h.0 as isize) <= 32 {
        return Err(windows::core::Error::from_thread());
    }
    Ok(())
}

/// Folder Unduhan bawaan pengguna Windows (fallback ke `%USERPROFILE%\Downloads`).
pub fn downloads_dir() -> PathBuf {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_else(|| ".".into())).join("Downloads")
}

/// Salin teks UTF-16 ke papan klip Windows.
pub fn copy_text(hwnd: HWND, text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let bytes = wide.len() * 2;
    unsafe {
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) else { return false };
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(hmem);
        if OpenClipboard(Some(hwnd)).is_err() {
            let _ = GlobalFree(Some(hmem));
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hmem.0))).is_ok();
        let _ = CloseClipboard();
        if !ok {
            let _ = GlobalFree(Some(hmem));
        }
        ok
    }
}

/// Salin `HBITMAP` (misalnya tangkapan layar) ke papan klip Windows sebagai `CF_BITMAP`.
pub fn copy_bitmap(hwnd: HWND, hbmp: HBITMAP) -> bool {
    const CF_BITMAP: u32 = 2;
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            let _ = DeleteObject(hbmp.into());
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF_BITMAP, Some(HANDLE(hbmp.0))).is_ok();
        let _ = CloseClipboard();
        if !ok {
            let _ = DeleteObject(hbmp.into());
        }
        ok
    }
}

fn esc_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Format bookmark standar Netscape HTML (`bookmarks.html`) yang bisa diimpor Chrome/Edge/Brave/Firefox.
pub fn bookmarks_to_html(marks: &[Bookmark]) -> String {
    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n\
         <META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n\
         <TITLE>Bookmarks</TITLE>\n\
         <H1>Bookmarks</H1>\n\
         <DL><p>\n\
         \x20\x20<DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Velora</H3>\n\
         \x20\x20<DL><p>\n",
    );
    for m in marks {
        out.push_str(&format!(
            "    <DT><A HREF=\"{}\">{}</A>\n",
            esc_html(&m.url),
            esc_html(if m.title.is_empty() { &m.url } else { &m.title })
        ));
    }
    out.push_str("  </DL><p>\n</DL><p>\n");
    out
}

/// Berkas bookmark dari browser Chromium di komputer ini: nama browser dan profilnya.
pub fn sources() -> Vec<(String, PathBuf)> {
    let env = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute());
    let (local, roam) = (env("LOCALAPPDATA"), env("APPDATA"));
    let mut roots: Vec<(&str, PathBuf)> = Vec::new();
    if let Some(local) = local {
        roots.extend([
            ("Chrome", local.join("Google\\Chrome\\User Data")),
            ("Edge", local.join("Microsoft\\Edge\\User Data")),
            ("Brave", local.join("BraveSoftware\\Brave-Browser\\User Data")),
            ("Vivaldi", local.join("Vivaldi\\User Data")),
            ("Chromium", local.join("Chromium\\User Data")),
        ]);
    }
    if let Some(roam) = roam {
        roots.push(("Opera", roam.join("Opera Software\\Opera Stable")));
    }
    let mut out = vec![];
    for (name, root) in roots {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()).collect();
        dirs.push(root);
        dirs.sort();
        let found: Vec<PathBuf> = dirs.into_iter().map(|d| d.join("Bookmarks")).filter(|f| f.is_file()).collect();
        for f in &found {
            let profile = f.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy();
            out.push((if found.len() > 1 { format!("{name} ({profile})") } else { name.into() }, f.clone()));
        }
    }
    out
}

/// Isi berkas bookmark, bar bookmark lebih dulu. Folder diratakan karena Madify tidak memakainya.
pub fn read(raw: &[u8]) -> Option<Vec<Bookmark>> {
    fn walk(v: &serde_json::Value, out: &mut Vec<Bookmark>, depth: u32) {
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default();
        let url = text("url");
        if url.starts_with("http://") || url.starts_with("https://") {
            let title = if text("name").is_empty() { crate::store::host_of(url) } else { text("name") };
            out.push(Bookmark { url: url.into(), title: title.into() });
        }
        for c in v.get("children").and_then(|c| c.as_array()).into_iter().flatten().filter(|_| depth < 64) {
            walk(c, out, depth + 1);
        }
    }
    let v: serde_json::Value = serde_json::from_slice(raw).ok()?;
    let roots = v.get("roots")?;
    let mut out = vec![];
    for k in ["bookmark_bar", "other", "synced"] {
        if let Some(r) = roots.get(k) {
            walk(r, &mut out, 0);
        }
    }
    Some(out)
}

fn unescape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(semi) = after.find(';').filter(|&p| p <= 8) {
            let ent = &after[..semi];
            let rep = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "#39" | "apos" | "#x27" | "#X27" => Some('\''),
                _ => None,
            };
            if let Some(ch) = rep {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn is_http_url(url: &str) -> bool {
    url.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || url.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"))
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn extract_href(attrs: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("href") {
        let idx = pos + rel;
        let before_ok = idx == 0 || attrs.as_bytes()[idx - 1].is_ascii_whitespace();
        let after_idx = idx + 4;
        if before_ok {
            let mut val = attrs[after_idx..].trim_start();
            if let Some(rest) = val.strip_prefix('=') {
                val = rest.trim_start();
                let raw = if let Some(q) = val.strip_prefix('"') {
                    q.split_once('"').map(|(u, _)| u)
                } else if let Some(q) = val.strip_prefix('\'') {
                    q.split_once('\'').map(|(u, _)| u)
                } else {
                    val.split(|c: char| c.is_ascii_whitespace() || c == '>').next()
                };
                if let Some(u) = raw {
                    return Some(unescape_html(u.trim()));
                }
            }
        }
        pos = after_idx;
    }
    None
}

fn push_unique(out: &mut Vec<Bookmark>, seen: &mut std::collections::HashSet<String>, b: Bookmark) {
    if seen.insert(b.url.clone()) {
        out.push(b);
    }
}

/// Baca berkas bookmark format Netscape HTML (`bookmarks.html` ekspor Chrome/Edge/Firefox).
/// Hanya menerima URL `http://` atau `https://` dan meng-unescape entitas HTML dasar.
pub fn read_html(raw: &[u8]) -> Vec<Bookmark> {
    let text = String::from_utf8_lossy(raw);
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<a") {
        let start = pos + rel;
        let after_a = start + 2;
        if after_a >= text.len() {
            break;
        }
        let next = text.as_bytes()[after_a];
        if !next.is_ascii_whitespace() && next != b'>' {
            pos = after_a;
            continue;
        }
        // Cari '>' penutup tag <a ...> sambil menghormati tanda kutip atribut.
        let mut quote: Option<u8> = None;
        let mut gt_pos = None;
        for (idx, &b) in text.as_bytes()[after_a..].iter().enumerate() {
            match quote {
                Some(q) if b == q => quote = None,
                None if b == b'"' || b == b'\'' => quote = Some(b),
                None if b == b'>' => {
                    gt_pos = Some(after_a + idx);
                    break;
                }
                _ => {}
            }
        }
        let Some(gt_abs) = gt_pos else {
            break;
        };
        let attrs = &text[after_a..gt_abs];
        let body_start = gt_abs + 1;
        let Some(end_rel) = lower[body_start..].find("</a>") else {
            pos = body_start;
            continue;
        };
        let raw_title = &text[body_start..body_start + end_rel];
        pos = body_start + end_rel + 4;
        if let Some(url) = extract_href(attrs) {
            if is_http_url(&url) {
                let clean = unescape_html(&strip_tags(raw_title));
                let title = clean.trim();
                let title = if title.is_empty() {
                    crate::store::host_of(&url).to_string()
                } else {
                    title.to_string()
                };
                out.push(Bookmark { url, title });
            }
        }
    }
    out
}

fn read_capped(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    let mut limited = f.take((max_bytes + 1) as u64);
    limited.read_to_end(&mut buf).ok()?;
    (buf.len() <= max_bytes).then_some(buf)
}

/// Baca `session.startup_urls` dari berkas `Preferences` JSON di folder profil Chromium yang sama.
pub fn read_chrome_startup(bookmarks_file: &Path) -> Vec<Bookmark> {
    let Some(prefs_path) = bookmarks_file.parent().map(|p| p.join("Preferences")) else {
        return Vec::new();
    };
    let Some(raw) = read_capped(&prefs_path, 32 * 1024 * 1024) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let Some(urls) = v.get("session").and_then(|s| s.get("startup_urls")).and_then(|u| u.as_array()) else {
        return out;
    };
    for item in urls {
        if let Some(u) = item.as_str().map(str::trim) {
            if is_http_url(u) {
                let host = crate::store::host_of(u);
                out.push(Bookmark {
                    url: u.to_string(),
                    title: if host.is_empty() { u.to_string() } else { host.to_string() },
                });
            }
        }
    }
    out
}

/// Baca berkas bookmark secara otomatis: JSON Chromium (`Bookmarks`) + `startup_urls` dari `Preferences`,
/// atau Netscape HTML (`bookmarks.html`). URL duplikat disaring.
pub fn read_any(path: &Path) -> Option<Vec<Bookmark>> {
    let raw = read_capped(path, 32 * 1024 * 1024)?;
    let trimmed = raw
        .strip_prefix(&[0xEF, 0xBB, 0xBF])
        .unwrap_or(&raw)
        .iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace());
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if trimmed == Some(b'{') {
        let marks = read(&raw)?;
        for b in marks {
            push_unique(&mut out, &mut seen, b);
        }
        for b in read_chrome_startup(path) {
            push_unique(&mut out, &mut seen, b);
        }
        return Some(out);
    }
    let ext_html = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"));
    let head = String::from_utf8_lossy(&raw[..raw.len().min(4096)]).to_ascii_lowercase();
    if ext_html || head.contains("netscape-bookmark") || head.contains("<dl") || head.contains("<a ") {
        for b in read_html(&raw) {
            push_unique(&mut out, &mut seen, b);
        }
        return (!out.is_empty()).then_some(out);
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn bookmark_chrome() {
        let raw = br#"{"roots":{"other":{"children":[{"name":"C","url":"https://c.id/"}]},
            "bookmark_bar":{"children":[{"name":"A","url":"https://a.id/"},{"name":"F","children":[{"name":"","url":"http://b.id/x"},
            {"name":"js","url":"javascript:alert(1)"}]}]}}}"#;
        let b = super::read(raw).unwrap();
        assert_eq!(b.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), ["A", "b.id", "C"]);
        assert!(super::read(b"{}").is_none() && super::read(b"rusak").is_none());
        let html = super::bookmarks_to_html(&b);
        assert!(html.contains("NETSCAPE-Bookmark-file-1"));
        assert!(html.contains("https://a.id/"));
    }

    #[test]
    fn bookmark_html_valid_dan_negatif() {
        let raw = br#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
        <DL><p>
          <DT><A HREF="https://example.com/a?x=1&amp;y=2">Contoh &lt;Satu&gt; &amp; &quot;Dua&quot; &#39;3&#39;</A>
          <DT><a href='http://sub.domain.id/path'></a>
          <DT><A HREF="javascript:alert(1)">XSS</A>
          <DT><A HREF="data:text/html,hi">Data</A>
          <DT><A HREF="file:///C:/secret.txt">File</A>
          <DT><A HREF="https://ok.id/1"><b>Tebal</b></A>
        </DL><p>"#;
        let b = super::read_html(raw);
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].url, "https://example.com/a?x=1&y=2");
        assert_eq!(b[0].title, "Contoh <Satu> & \"Dua\" '3'");
        assert_eq!(b[1].url, "http://sub.domain.id/path");
        assert_eq!(b[1].title, "sub.domain.id");
        assert_eq!(b[2].url, "https://ok.id/1");
        assert_eq!(b[2].title, "Tebal");
        // HTML rusak tidak panik dan tidak meloloskan tautan tidak lengkap.
        assert!(super::read_html(b"<A HREF=\"https://a.id\"").is_empty());
        assert!(super::read_html(b"<A HREF=\"https://a.id\">tanpa tutup").is_empty());
        assert!(super::read_html(b"bukan html sama sekali").is_empty());
        assert_eq!(super::unescape_html("&amp;lt;"), "&lt;");
    }

    #[test]
    fn chrome_startup_dan_read_any() {
        let d = std::env::temp_dir().join(format!("velora-uji-shell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let bm = d.join("Bookmarks");
        std::fs::write(
            &bm,
            br#"{"roots":{"bookmark_bar":{"children":[{"name":"A","url":"https://a.id/"}]}}}"#,
        )
        .unwrap();
        assert!(super::read_chrome_startup(&bm).is_empty());
        std::fs::write(
            d.join("Preferences"),
            br#"{"session":{"startup_urls":["https://a.id/","https://start.id/home","javascript:alert(1)","http://lokal.id"]}}"#,
        )
        .unwrap();
        let st = super::read_chrome_startup(&bm);
        assert_eq!(st.len(), 3);
        assert_eq!(st[1].url, "https://start.id/home");
        let all = super::read_any(&bm).unwrap();
        // https://a.id/ terdeduplikasi
        assert_eq!(all.iter().map(|x| x.url.as_str()).collect::<Vec<_>>(), ["https://a.id/", "https://start.id/home", "http://lokal.id"]);

        let html = d.join("bookmarks.html");
        std::fs::write(&html, b"<DT><A HREF=\"https://x.id/\">X</A><DT><A HREF=\"https://x.id/\">X2</A>").unwrap();
        let hs = super::read_any(&html).unwrap();
        assert_eq!(hs.len(), 1);
        assert_eq!(hs[0].url, "https://x.id/");

        let bad = d.join("bad.bin");
        std::fs::write(&bad, b"random garbage").unwrap();
        assert!(super::read_any(&bad).is_none());

        // Preferences rusak
        std::fs::write(d.join("Preferences"), b"{rusak").unwrap();
        assert!(super::read_chrome_startup(&bm).is_empty());

        let _ = std::fs::remove_dir_all(&d);
    }
}
