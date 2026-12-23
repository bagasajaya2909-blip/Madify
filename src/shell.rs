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

const PROG: &str = "MadifyHTML";
const CLIENT: &str = "Software\\Clients\\StartMenuInternet\\Madify";

/// Madify sudah menjadi browser default untuk alamat https.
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

/// Daftarkan Madify sebagai browser, khusus pengguna ini. Uninstaller menghapus kunci yang sama.
fn register(exe: &Path) -> windows::core::Result<()> {
    let exe = exe.display();
    let (icon, open) = (format!("\"{exe}\",0"), format!("\"{exe}\" \"%1\""));
    let prog = format!("Software\\Classes\\{PROG}");
    let caps = format!("{CLIENT}\\Capabilities");
    let mut all: Vec<(String, &str, String)> = vec![
        (prog.clone(), "", "Madify Document".into()),
        (format!("{prog}\\DefaultIcon"), "", icon.clone()),
        (format!("{prog}\\shell\\open\\command"), "", open),
        (format!("{prog}\\Application"), "ApplicationName", "Madify".into()),
        (format!("{prog}\\Application"), "ApplicationIcon", icon.clone()),
        (CLIENT.into(), "", "Madify".into()),
        (format!("{CLIENT}\\DefaultIcon"), "", icon.clone()),
        (format!("{CLIENT}\\shell\\open\\command"), "", format!("\"{exe}\"")),
        (caps.clone(), "ApplicationName", "Madify".into()),
        (caps.clone(), "ApplicationDescription", "Lightweight web browser written in Rust".into()),
        (caps.clone(), "ApplicationIcon", icon),
        (format!("{caps}\\StartMenu"), "StartMenuInternet", "Madify".into()),
        ("Software\\RegisteredApplications".into(), "Madify", caps.clone()),
    ];
    all.extend(["http", "https"].map(|p| (format!("{caps}\\URLAssociations"), p, PROG.into())));
    all.extend([".htm", ".html", ".xhtml"].map(|p| (format!("{caps}\\FileAssociations"), p, PROG.into())));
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
    unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:defaultapps?registeredAppUser=Madify"), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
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
         \x20\x20<DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Madify</H3>\n\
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
    let env = |n: &str| PathBuf::from(std::env::var_os(n).unwrap_or_default());
    let (local, roam) = (env("LOCALAPPDATA"), env("APPDATA"));
    let mut out = vec![];
    for (name, root) in [
        ("Chrome", local.join("Google\\Chrome\\User Data")),
        ("Edge", local.join("Microsoft\\Edge\\User Data")),
        ("Brave", local.join("BraveSoftware\\Brave-Browser\\User Data")),
        ("Vivaldi", local.join("Vivaldi\\User Data")),
        ("Chromium", local.join("Chromium\\User Data")),
        ("Opera", roam.join("Opera Software\\Opera Stable")),
    ] {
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
}
