//! Pekerjaan nyata installer: berkas, pintasan, dan daftar aplikasi Windows. Semuanya per pengguna.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::{w, Interface, Result as Win, HSTRING, PCWSTR};
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;

static APP: &[u8] = include_bytes!("../../dist/Madify.exe");
const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Madify");
const HIDDEN: u32 = 0x0800_0000; // CREATE_NO_WINDOW

/// Aplikasinya sedang terbuka, jadi berkasnya tidak bisa diganti.
pub const BUSY: &str = "Tutup Madify dulu, lalu coba lagi";

fn env(name: &str) -> PathBuf {
    std::env::var_os(name).unwrap_or_default().into()
}
pub fn home() -> PathBuf {
    env("LOCALAPPDATA").join("Programs").join("Madify")
}
pub fn data() -> PathBuf {
    env("LOCALAPPDATA").join("Madify")
}
fn links() -> [PathBuf; 2] {
    let desk = unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) }
        .ok()
        .map(|p| unsafe {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            PathBuf::from(s)
        })
        .unwrap_or_default();
    [desk.join("Madify.lnk"), env("APPDATA").join("Microsoft\\Windows\\Start Menu\\Programs\\Madify.lnk")]
}

/// WebView2 Runtime terpasang untuk semua pengguna atau pengguna ini.
pub fn has_webview() -> bool {
    let id = "Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    [(HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\"), (HKEY_LOCAL_MACHINE, "SOFTWARE\\"), (HKEY_CURRENT_USER, "Software\\")].iter().any(|(root, pre)| {
        let (mut b, mut n) = ([0u16; 64], 128u32);
        let k = HSTRING::from(format!("{pre}{id}"));
        let r = unsafe { RegGetValueW(*root, &k, w!("pv"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)) };
        let v = String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1).min(64)]);
        r.is_ok() && !v.is_empty() && v != "0.0.0.0"
    })
}

/// Cek apakah alat bantu (`yt-dlp.exe` atau `ffmpeg.exe`) sudah tersedia di folder Madify, PATH, atau WinGet.
pub fn has_tool(exe: &str) -> bool {
    if data().join("tools").join(exe).is_file() {
        return true;
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(exe).is_file() {
                return true;
            }
        }
    }
    env("LOCALAPPDATA").join("Microsoft\\WinGet\\Links").join(exe).is_file()
}

pub fn has_media_tools() -> (bool, bool) {
    (has_tool("yt-dlp.exe"), has_tool("ffmpeg.exe"))
}

/// Pasang dependensi opsional Unduh Media (`yt-dlp.exe` dan `ffmpeg.exe`) per pengguna tanpa hak admin.
/// Mengembalikan `(yt_ok, ff_ok)` dan tidak pernah menggagalkan pemasangan utama Madify.
pub fn install_media_tools(status: &impl Fn(&'static str), step: &impl Fn(f32)) -> (bool, bool) {
    let tools = data().join("tools");
    let _ = std::fs::create_dir_all(&tools);

    let mut yt_ok = has_tool("yt-dlp.exe");
    if !yt_ok {
        status("Mengunduh yt-dlp…");
        step(0.78);
        let target = tools.join("yt-dlp.exe");
        let tmp = tools.join("yt-dlp.exe.tmp");
        let ok = Command::new("curl.exe")
            .args([
                "-fsSL",
                "--connect-timeout",
                "15",
                "-o",
                &tmp.to_string_lossy(),
                "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe",
            ])
            .creation_flags(HIDDEN)
            .status()
            .is_ok_and(|s| s.success());
        if ok && std::fs::rename(&tmp, &target).is_ok() {
            yt_ok = true;
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    let mut ff_ok = has_tool("ffmpeg.exe");
    if !ff_ok {
        status("Memasang FFmpeg…");
        step(0.88);
        // 1. Coba WinGet (cepat, resmi, tanpa admin).
        let wg_ok = Command::new("winget.exe")
            .args([
                "install",
                "--id",
                "Gyan.FFmpeg.Essentials",
                "-e",
                "--accept-source-agreements",
                "--accept-package-agreements",
                "--silent",
            ])
            .creation_flags(HIDDEN)
            .status()
            .is_ok_and(|s| s.success());
        if wg_ok && has_tool("ffmpeg.exe") {
            ff_ok = true;
        } else {
            // 2. Fallback: unduh paket esensial dan ekstrak hanya ffmpeg.exe ke folder tools Madify.
            let zip = tools.join("ffmpeg.zip");
            let ext_dir = tools.join("ff_tmp");
            let _ = std::fs::remove_dir_all(&ext_dir);
            let dl_ok = Command::new("curl.exe")
                .args([
                    "-fsSL",
                    "--connect-timeout",
                    "20",
                    "-o",
                    &zip.to_string_lossy(),
                    "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip",
                ])
                .creation_flags(HIDDEN)
                .status()
                .is_ok_and(|s| s.success());
            if dl_ok {
                let _ = std::fs::create_dir_all(&ext_dir);
                let _ = Command::new("tar.exe")
                    .args(["-xf", &zip.to_string_lossy(), "-C", &ext_dir.to_string_lossy()])
                    .creation_flags(HIDDEN)
                    .status();
                if let Some(found) = find_ffmpeg_in(&ext_dir) {
                    if std::fs::rename(&found, tools.join("ffmpeg.exe")).is_ok() {
                        ff_ok = true;
                    }
                }
            }
            let _ = std::fs::remove_file(&zip);
            let _ = std::fs::remove_dir_all(&ext_dir);
        }
    }
    (yt_ok, ff_ok)
}

fn find_ffmpeg_in(root: &Path) -> Option<PathBuf> {
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        if p.is_file() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("ffmpeg.exe")) {
            return Some(p);
        }
        if p.is_dir() {
            if let Some(found) = find_ffmpeg_in(&p) {
                return Some(found);
            }
        }
    }
    None
}

/// Madify yang sudah terpasang: exe dan versinya. Exe harus benar-benar ada, bukan hanya catatannya.
pub fn installed() -> Option<(PathBuf, String)> {
    let exe = home().join("Madify.exe");
    if !exe.exists() {
        return None;
    }
    let (mut b, mut n) = ([0u16; 64], 128u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, w!("DisplayVersion"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)) };
    let v = if r.is_ok() { String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1).min(64)]) } else { String::new() };
    Some((exe, v))
}

/// Urutan versi untuk dibandingkan. Versi yang tidak terbaca dianggap paling lama.
pub fn order(v: &str) -> [u32; 3] {
    let mut n = [0; 3];
    for (o, p) in n.iter_mut().zip(v.split('.')) {
        *o = p.parse().unwrap_or(0);
    }
    n
}

fn link(at: &Path, exe: &Path) -> Win<()> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe))?;
        l.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap_or(exe)))?;
        l.SetDescription(w!("Madify Browser"))?;
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
    }
}

fn set(name: PCWSTR, v: &str) {
    let v: Vec<u16> = v.encode_utf16().chain([0]).collect();
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_SZ.0, Some(v.as_ptr() as _), v.len() as u32 * 2) };
}
fn set_num(name: PCWSTR, v: u32) {
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_DWORD.0, Some(&v as *const u32 as _), 4) };
}

/// Tunggu sampai exe tidak dipakai lagi. Berkas yang belum ada dianggap bebas.
fn free(exe: &Path, wait: Duration) -> bool {
    let end = Instant::now() + wait;
    loop {
        if !exe.exists() || std::fs::OpenOptions::new().write(true).open(exe).is_ok() {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Tulis di samping dulu, baru diganti, supaya exe lama tetap utuh bila disk penuh.
fn put(exe: &Path) -> Result<(), String> {
    let new = exe.with_extension("new");
    let r = std::fs::write(&new, APP).and_then(|_| std::fs::rename(&new, exe));
    if r.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    r.map_err(|e| e.to_string())
}

pub fn install(desktop: bool, start: bool, media_tools: bool, lang: usize, status: impl Fn(&'static str), step: impl Fn(f32)) -> Result<PathBuf, String> {
    let dir = home();
    let exe = dir.join("Madify.exe");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if !free(&exe, Duration::from_millis(1500)) {
        return Err(BUSY.into());
    }
    step(0.15);
    put(&exe)?;
    step(0.45);
    let un = dir.join("Uninstall.exe");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me != un {
        std::fs::copy(&me, &un).map_err(|e| e.to_string())?;
    }
    step(0.55);
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    for (at, on) in links().iter().zip([desktop, start]) {
        if on {
            link(at, &exe).map_err(|e| e.to_string())?;
        }
    }
    step(0.65);
    let q = |p: &Path| format!("\"{}\"", p.display());
    set(w!("DisplayName"), "Madify");
    set(w!("DisplayVersion"), env!("CARGO_PKG_VERSION"));
    set(w!("Publisher"), "Madify");
    set(w!("DisplayIcon"), &q(&exe));
    set(w!("InstallLocation"), &dir.display().to_string());
    set(w!("UninstallString"), &format!("{} --uninstall", q(&un)));
    set(w!("QuietUninstallString"), &format!("{} --uninstall --silent", q(&un)));
    set_num(w!("NoModify"), 1);
    set_num(w!("NoRepair"), 1);
    set_num(w!("EstimatedSize"), ((APP.len() + std::fs::metadata(&un).map_or(0, |m| m.len() as usize)) / 1024) as u32);
    // Bahasa yang dipilih di installer dipakai Madify saat pertama dibuka.
    let cfg = data().join("pengaturan.json");
    if !cfg.exists() {
        let _ = std::fs::create_dir_all(data()).and_then(|_| std::fs::write(&cfg, format!("{{\"lang\":{lang}}}")));
    }
    if media_tools {
        let _ = install_media_tools(&status, &step);
    }
    step(1.0);
    Ok(exe)
}

/// Ganti exe yang memanggil pembaruan setelah ia tertutup. Pintasan dan data tidak disentuh.
pub fn update(exe: &Path, step: impl Fn(f32)) -> Result<PathBuf, String> {
    if !exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("madify.exe")) || !exe.exists() {
        return Err(exe.display().to_string());
    }
    if !free(exe, Duration::from_secs(20)) {
        return Err(BUSY.into());
    }
    step(0.4);
    put(exe)?;
    step(0.8);
    if exe == home().join("Madify.exe") {
        let _ = std::env::current_exe().and_then(|me| std::fs::copy(me, home().join("Uninstall.exe")));
        set(w!("DisplayVersion"), env!("CARGO_PKG_VERSION"));
    }
    step(1.0);
    Ok(exe.into())
}

/// Hanya berkas milik Madify yang dihapus; folder pemasangan dibuang bila sudah kosong.
pub fn uninstall(with_data: bool, step: impl Fn(f32)) -> Result<PathBuf, String> {
    let dir = home();
    let exe = dir.join("Madify.exe");
    if !free(&exe, Duration::from_millis(1500)) {
        return Err(BUSY.into());
    }
    let gone = |p: &Path| match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    };
    gone(&exe)?;
    step(0.3);
    let un = dir.join("Uninstall.exe");
    if std::env::current_exe().is_ok_and(|me| me == un) {
        // Mode diam-diam berjalan langsung dari sini. Exe yang berjalan tidak bisa dihapus, tapi bisa dipindah.
        let aside = dir.with_file_name(format!("madify-uninstall-{}.exe", std::process::id()));
        std::fs::rename(&un, &aside).map_err(|e| e.to_string())?;
        delete_later(&aside);
    } else {
        // Uninstall.exe yang asli baru saja menutup diri; beri waktu sebentar.
        free(&un, Duration::from_secs(5));
        gone(&un)?;
    }
    let _ = std::fs::remove_dir(&dir);
    step(0.5);
    for l in links() {
        gone(&l)?;
    }
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, KEY) };
    // Pendaftaran sebagai browser, yang dibuat Madify saat pengguna menjadikannya default.
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, w!("Software\\Classes\\MadifyHTML"));
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, w!("Software\\Clients\\StartMenuInternet\\Madify"));
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\RegisteredApplications"), w!("Madify"));
    }
    step(0.7);
    if with_data && data().exists() {
        std::fs::remove_dir_all(data()).map_err(|e| e.to_string())?;
    }
    step(1.0);
    Ok(dir)
}

/// Exe tidak bisa menghapus dirinya sendiri, jadi pencopotan berjalan dari salinan di folder sementara.
pub fn move_to_temp() -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    if me.parent() != Some(home().as_path()) {
        return false;
    }
    let copy = std::env::temp_dir().join(format!("madify-uninstall-{}.exe", std::process::id()));
    std::fs::copy(&me, &copy).is_ok() && Command::new(&copy).arg("--uninstall").spawn().is_ok()
}

fn delete_later(exe: &Path) {
    let ok = exe.file_name().is_some_and(|n| {
        let s = n.to_string_lossy();
        s.starts_with("madify-uninstall-") && s.ends_with(".exe")
    });
    if !ok {
        return;
    }
    let _ = Command::new("cmd")
        .env("MADIFY_DEL", exe)
        .raw_arg("/v:on /c \"ping -n 3 127.0.0.1 >nul & del \"!MADIFY_DEL!\"\"")
        .creation_flags(HIDDEN)
        .spawn();
}

/// Hapus salinan sementara sesaat setelah jendela ditutup.
pub fn forget_self() {
    if let Ok(me) = std::env::current_exe() {
        let ours = me.file_name().is_some_and(|n| n.to_string_lossy().starts_with("madify-uninstall-"));
        if ours && me.parent() == Some(std::env::temp_dir().as_path()) {
            delete_later(&me);
        }
    }
}
