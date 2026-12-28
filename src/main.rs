#![cfg_attr(not(test), windows_subsystem = "windows")]
//! Madify: browser ringan untuk Windows. Jendela, tab, dan semua halaman bawaan
//! digambar langsung oleh Rust; WebView2 hanya dinyalakan saat ada situs yang dibuka.
mod app;
mod crx;
mod engine;
mod gfx;
mod google;
mod idm;
mod lang;
mod scene;
mod shell;
mod store;
mod update;
mod vpn;

use app::{dispatch, drain, key_to_cmd, App, Ev, APP, MAIN, SETTING_TEXT, WM_DRAIN};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use windows::core::{w, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, HDROP, SIGDN_FILESYSPATH};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("VeloraJendela");
const POPUP: PCWSTR = w!("VeloraSaran");
const MENU: PCWSTR = w!("VeloraMenu");
pub const EXTWIN: PCWSTR = w!("VeloraEkstensi");
const COPY_ID: usize = 0x56454c4f;
const IPC_TOKEN_FILE: &str = "ipc.tok";

thread_local! {
    static IPC_TOKEN: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static PROP_TAG: std::cell::RefCell<Option<HSTRING>> = const { std::cell::RefCell::new(None) };
}

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn main() {
    let mut private = false;
    let mut url = None;
    let mut after_sep = false;
    for a in std::env::args().skip(1) {
        if !after_sep && a == "--" {
            after_sep = true;
        } else if !after_sep && a == "--private" {
            private = true;
        } else if after_sep || !a.starts_with("--") {
            url = Some(a);
        }
    }
    let dir = store::data_dir();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            fatal(&format!("Folder data tidak bisa dibuat:\n{}\n\n{e}", dir.display()));
            return;
        }
        // Satu jendela biasa per folder data, supaya riwayat tidak saling menimpa.
        let mut h = DefaultHasher::new();
        dir.hash(&mut h);
        let tag = HSTRING::from(format!("Velora-{:016x}", h.finish()));
        if !private {
            let _mutex = CreateMutexW(None, false, &tag); // sengaja dibiarkan hidup sampai proses selesai
            if GetLastError() == ERROR_ALREADY_EXISTS {
                hand_over(&dir, &tag, url);
                return;
            }
        }
        if let Err(e) = run(dir, private, url, &tag) {
            fatal(&format!("Velora gagal dibuka.\n\n{e}"));
        }
    }
}

fn fatal(t: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(t), w!("Velora Browser"), MB_OK | MB_ICONERROR) };
}

fn process_image(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])))
    }
}

fn same_velora_image(pid: u32) -> bool {
    let mine = unsafe { GetCurrentProcessId() };
    if pid == 0 || pid == mine {
        return false;
    }
    let Some(theirs) = process_image(pid) else { return false };
    let Some(ours) = process_image(mine) else { return false };
    let a = std::fs::canonicalize(&theirs).unwrap_or(theirs);
    let b = std::fs::canonicalize(&ours).unwrap_or(ours);
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

/// Hanya instance Velora lain dengan path biner identik yang boleh menitipkan URL lewat WM_COPYDATA.
fn copydata_sender_ok(sender: HWND) -> bool {
    if sender.is_invalid() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(sender, Some(&mut pid)) };
    pid != 0 && same_velora_image(pid)
}

/// Saring payload IPC agar hanya URL web atau dokumen lokal aman yang boleh dibuka dari proses luar.
fn ipc_url_allowed(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 4096 || s.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let low = s.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        return Some(s.to_string());
    }
    if s.starts_with(r"\\") {
        return None;
    }
    let p = std::path::Path::new(s);
    let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    let ok_ext = matches!(
        ext.as_deref(),
        Some("htm" | "html" | "xhtml" | "shtml" | "pdf" | "svg" | "webp" | "png" | "jpg" | "jpeg")
    );
    (ok_ext && p.is_file()).then(|| s.to_string())
}

/// Serahkan alamat ke jendela yang sudah terbuka.
unsafe fn hand_over(dir: &std::path::Path, tag: &HSTRING, url: Option<String>) {
    let mut after = None;
    while let Ok(hwnd) = FindWindowExW(None, after, CLASS, PCWSTR::null()) {
        after = Some(hwnd);
        if GetPropW(hwnd, tag).is_invalid() {
            continue;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
        if let Some(u) = &url {
            let tok = std::fs::read_to_string(dir.join(IPC_TOKEN_FILE)).unwrap_or_default();
            let tok = tok.trim();
            if tok.is_empty() {
                return;
            }
            let payload = format!("{tok}\n{u}");
            // Buat jendela message-only sementara agar `wParam` membawa HWND valid milik proses Velora pengirim
            // sehingga verifikasi `copydata_sender_ok` di proses penerima lolos.
            let sender = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .unwrap_or_default();
            let c = COPYDATASTRUCT { dwData: COPY_ID, cbData: payload.len() as u32, lpData: payload.as_ptr() as *mut _ };
            SendMessageW(hwnd, WM_COPYDATA, Some(WPARAM(sender.0 as usize)), Some(LPARAM(&c as *const _ as isize)));
            if !sender.is_invalid() {
                let _ = DestroyWindow(sender);
            }
        }
        return;
    }
}

/// Benar bila Windows memakai mode gelap untuk aplikasi.
pub fn system_dark() -> bool {
    let (mut v, mut n) = (1u32, 4u32);
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as *mut _),
            Some(&mut n),
        )
    };
    v == 0
}

/// Samakan bingkai jendela dengan tema aplikasi (warna judul: Windows 11 saja).
///
/// # Safety
/// `hwnd` harus handle jendela Win32 yang valid.
pub unsafe fn frame_mode(hwnd: HWND, dark: bool, bar: u32) {
    let (on, cap) = (BOOL::from(dark), gfx::cr(bar));
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as *const _, 4);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &cap as *const _ as *const _, 4);
}

unsafe fn run(dir: PathBuf, private: bool, url: Option<String>, tag: &HSTRING) -> windows::core::Result<()> {
    let _com = ComGuard(CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok());
    gfx::startup();
    let tok_path = dir.join(IPC_TOKEN_FILE);
    if !private {
        let tok = google::random_hex(16);
        let _ = std::fs::write(&tok_path, &tok);
        IPC_TOKEN.with_borrow_mut(|t| *t = tok);
    }
    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    let base = WNDCLASSW {
        hInstance: inst,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hIcon: LoadIconW(Some(inst), PCWSTR(1 as _)).unwrap_or_default(),
        lpszClassName: CLASS,
        lpfnWndProc: Some(main_proc),
        style: CS_DBLCLKS,
        ..Default::default()
    };
    RegisterClassW(&base);
    RegisterClassW(&WNDCLASSW { lpszClassName: POPUP, lpfnWndProc: Some(popup_proc), style: CS_DROPSHADOW, ..base });
    RegisterClassW(&WNDCLASSW { lpszClassName: MENU, lpfnWndProc: Some(menu_proc), style: CS_DROPSHADOW, ..base });
    RegisterClassW(&WNDCLASSW { lpszClassName: EXTWIN, lpfnWndProc: Some(ext_proc), style: CS_DROPSHADOW, ..base });

    let dpi = (GetDpiForSystem() as i32).max(96);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0), CLASS, w!("Velora Browser"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        CW_USEDEFAULT, CW_USEDEFAULT, 1200 * dpi / 96, 780 * dpi / 96, None, None, Some(inst), None,
    )?;
    MAIN.set(hwnd);
    DragAcceptFiles(hwnd, true);
    if !private {
        let _ = SetPropW(hwnd, tag, Some(HANDLE(1 as _)));
        PROP_TAG.with_borrow_mut(|slot| *slot = Some(tag.clone()));
    }
    let edit = CreateWindowExW(
        WINDOW_EX_STYLE(0), w!("EDIT"), None, WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
        0, 0, 10, 10, Some(hwnd), Some(HMENU(1 as _)), Some(inst), None,
    )?;
    let find_edit = CreateWindowExW(
        WINDOW_EX_STYLE(0), w!("EDIT"), None, WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
        0, 0, 10, 10, Some(hwnd), Some(HMENU(2 as _)), Some(inst), None,
    )?;
    let popup = CreateWindowExW(
        WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, POPUP, None, WS_POPUP, 0, 0, 10, 10, Some(hwnd), None, Some(inst), None,
    )?;
    let menu = CreateWindowExW(
        WS_EX_TOOLWINDOW, MENU, None, WS_POPUP | WS_CLIPCHILDREN, 0, 0, 10, 10, Some(hwnd), None, Some(inst), None,
    )?;
    let round = DWMWCP_ROUND;
    for w in [popup, menu] {
        let _ = DwmSetWindowAttribute(w, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, 4);
    }
    let app = App::new(hwnd, edit, find_edit, popup, menu, dir, private, GetDpiForWindow(hwnd).max(96));
    APP.set(Some(app));
    // Tab harus ada lebih dulu: ShowWindow langsung memicu WM_SIZE.
    APP.with_borrow_mut(|a| {
        if let Some(a) = a.as_mut() {
            a.start(url);
        }
    });
    let big = APP.with_borrow_mut(|a| a.as_mut().and_then(|a| a.saved_place())).is_some_and(|p| {
        let r = RECT { left: p.0, top: p.1, right: p.2, bottom: p.3 };
        // Monitornya bisa saja sudah dicabut: bilah atas harus tetap terjangkau.
        let bar = RECT { bottom: r.top + 40, ..r };
        if r.right - r.left < 200 || r.bottom - r.top < 200 || MonitorFromRect(&bar, MONITOR_DEFAULTTONULL).is_invalid() {
            return false;
        }
        let wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, showCmd: SW_HIDE.0 as u32, rcNormalPosition: r, ..Default::default() };
        let _ = SetWindowPlacement(hwnd, &wp);
        p.4
    });
    // Terapkan WM_NCCALCSIZE: bar judul bawaan hilang, bar tab naik ke atas.
    let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    let _ = ShowWindow(hwnd, if big { SW_SHOWMAXIMIZED } else { SW_SHOWDEFAULT });
    drain();
    SetTimer(Some(hwnd), 1, 5000, None);

    let mut m = MSG::default();
    while GetMessageW(&mut m, None, 0, 0).0 > 0 {
        if !pre_translate(&m, hwnd, edit, find_edit, menu) {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    if !private {
        let _ = std::fs::remove_file(&tok_path);
    }
    Ok(())
}

/// Pintasan keyboard dan tombol khusus kotak alamat, cari, serta Command Palette. Benar bila pesan sudah ditangani.
unsafe fn pre_translate(m: &MSG, hwnd: HWND, edit: HWND, find_edit: HWND, menu: HWND) -> bool {
    if (m.message == WM_KEYDOWN || m.message == WM_SYSKEYDOWN) && (m.hwnd == menu || GetParent(m.hwnd) == Ok(menu)) {
        let vk = m.wParam.0 as u16;
        let in_edit = m.hwnd != menu;
        let catch = if in_edit {
            matches!(VIRTUAL_KEY(vk), VK_RETURN | VK_ESCAPE | VK_UP | VK_DOWN)
        } else {
            matches!(VIRTUAL_KEY(vk), VK_RETURN | VK_ESCAPE | VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_TAB | VK_SPACE)
        };
        if catch {
            dispatch(Ev::PopKey(vk));
            return true;
        }
        return false;
    }
    if m.hwnd != hwnd && m.hwnd != edit && m.hwnd != find_edit {
        return false;
    }
    if m.message == WM_LBUTTONDOWN && m.hwnd == edit && GetFocus() != edit {
        dispatch(Ev::Cmd(app::Cmd::FocusUrl));
        return true;
    }
    if m.message != WM_KEYDOWN && m.message != WM_SYSKEYDOWN {
        return false;
    }
    let vk = m.wParam.0 as u16;
    if m.hwnd == find_edit {
        match VIRTUAL_KEY(vk) {
            VK_RETURN => {
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                dispatch(Ev::Cmd(if shift { app::Cmd::FindPrev } else { app::Cmd::FindNext }));
                return true;
            }
            VK_ESCAPE => {
                dispatch(Ev::FindClose);
                return true;
            }
            _ => {}
        }
    }
    if let Some(c) = key_to_cmd(vk) {
        dispatch(Ev::Cmd(c));
        return true;
    }
    if m.hwnd == edit {
        let ev = match VIRTUAL_KEY(vk) {
            VK_RETURN => Ev::UrlEnter,
            VK_ESCAPE => Ev::UrlEsc,
            VK_DOWN => Ev::UrlArrow(1),
            VK_UP => Ev::UrlArrow(-1),
            _ => return false,
        };
        dispatch(ev);
        return true;
    }
    false
}

fn xy(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

fn client_xy(hwnd: HWND, l: LPARAM) -> (i32, i32) {
    let (x, y) = xy(l);
    let mut p = POINT { x, y };
    let _ = unsafe { ScreenToClient(hwnd, &mut p) };
    (p.x, p.y)
}

/// Tebal bingkai yang tidak terlihat di tepi jendela.
unsafe fn frame_px(hwnd: HWND) -> i32 {
    let d = GetDpiForWindow(hwnd).max(96);
    GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d)
}

unsafe fn hit_test(hwnd: HWND, lp: LPARAM) -> u32 {
    let (x, y) = client_xy(hwnd, lp);
    let at = APP.with(|a| a.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.strip_at(x, y)))).unwrap_or(0);
    let mut r = RECT::default();
    let _ = GetClientRect(hwnd, &mut r);
    let edge = frame_px(hwnd);
    if at != 0 && y < edge * 2 / 3 && !IsZoomed(hwnd).as_bool() {
        return if x < edge * 2 { HTTOPLEFT } else if x > r.right - edge * 2 { HTTOPRIGHT } else { HTTOP };
    }
    match at {
        1 => HTCAPTION,
        2 => HTMAXBUTTON, // membuat Windows 11 menampilkan pilihan Snap
        _ => HTCLIENT,
    }
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DRAIN => drain(),
        app::WM_SCENE => dispatch(Ev::SceneReady),
        app::WM_LOGIN => dispatch(Ev::LoginDone),
        app::WM_EXT => dispatch(Ev::ExtMsg),
        app::WM_DL => dispatch(Ev::DlProbeMsg),
        app::WM_UPDATE => dispatch(Ev::Update),
        WM_KEYDOWN => dispatch(Ev::Key(wp.0 as u16)),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            APP.with(|a| {
                if let Ok(mut a) = a.try_borrow_mut() {
                    if let Some(a) = a.as_mut() {
                        a.paint(dc);
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_CTLCOLOREDIT => {
            let (fg, bg, brush) = app::EDIT_COLORS.get();
            if brush.is_invalid() {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            let dc = HDC(wp.0 as _);
            SetTextColor(dc, fg);
            SetBkColor(dc, bg);
            return LRESULT(brush.0 as isize);
        }
        WM_COMMAND if lp.0 != 0 => match ((wp.0 & 0xffff) as u32, (wp.0 >> 16) as u32) {
            (1, EN_CHANGE) if !SETTING_TEXT.get() => dispatch(Ev::UrlTyped),
            (1, EN_KILLFOCUS) => dispatch(Ev::UrlBlur),
            (2, EN_CHANGE) if !SETTING_TEXT.get() => dispatch(Ev::FindTyped),
            _ => {}
        },
        WM_SIZE => dispatch(Ev::Size(wp.0 as u32 == SIZE_MINIMIZED)),
        WM_MOVE => dispatch(Ev::Moved),
        WM_SETFOCUS => dispatch(Ev::Focus),
        WM_TIMER => dispatch(match wp.0 {
            2 => Ev::Anim,
            3 => Ev::DlTick,
            4 => Ev::Peek,
            _ => Ev::Tick,
        }),
        WM_SETTINGCHANGE => dispatch(Ev::Theme),
        WM_NCCALCSIZE if wp.0 != 0 && lp.0 != 0 => {
            // Bingkai kiri, kanan, dan bawah tetap milik Windows; bagian atas dipakai bar tab.
            // Pakai raw pointer tanpa `&mut` lintas `DefWindowProcW` agar tidak terjadi aliasing UB.
            let p = lp.0 as *mut NCCALCSIZE_PARAMS;
            let top = (*p).rgrc[0].top;
            let r = DefWindowProcW(hwnd, msg, wp, lp);
            let framed = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
            (*p).rgrc[0].top = top + if framed && IsZoomed(hwnd).as_bool() { frame_px(hwnd) } else { 0 };
            return r;
        }
        WM_NCHITTEST => {
            let r = DefWindowProcW(hwnd, msg, wp, lp);
            return if r.0 as u32 == HTCLIENT { LRESULT(hit_test(hwnd, lp) as isize) } else { r };
        }
        WM_NCMOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: hwnd, dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut t);
            let (x, y) = client_xy(hwnd, lp);
            dispatch(Ev::MouseMove(x, y, false));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_NCMOUSELEAVE => {
            dispatch(Ev::MouseLeave);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wp.0 as u32 == HTMAXBUTTON => {
            let (x, y) = client_xy(hwnd, lp);
            dispatch(Ev::MouseDown(x, y, 0));
        }
        WM_NCLBUTTONUP if wp.0 as u32 == HTMAXBUTTON => {
            let (x, y) = client_xy(hwnd, lp);
            dispatch(Ev::MouseUp(x, y));
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            SetCapture(hwnd);
            let (x, y) = xy(lp);
            dispatch(Ev::MouseDown(x, y, 0));
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let (x, y) = xy(lp);
            dispatch(Ev::MouseUp(x, y));
        }
        WM_MBUTTONDOWN => {
            let (x, y) = xy(lp);
            dispatch(Ev::MouseDown(x, y, 1));
        }
        WM_RBUTTONUP => {
            let (x, y) = xy(lp);
            dispatch(Ev::MouseDown(x, y, 2));
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut t);
            let (x, y) = xy(lp);
            dispatch(Ev::MouseMove(x, y, wp.0 & 1 != 0));
        }
        WM_MOUSELEAVE => dispatch(Ev::MouseLeave),
        WM_MOUSEWHEEL => dispatch(Ev::Wheel((wp.0 >> 16) as i16 as i32)),
        WM_XBUTTONUP => {
            dispatch(Ev::Cmd(if (wp.0 >> 16) & 1 != 0 { app::Cmd::Back } else { app::Cmd::Forward }));
            return LRESULT(1);
        }
        WM_DPICHANGED => {
            if lp.0 != 0 {
                let r = *(lp.0 as *const RECT);
                dispatch(Ev::Dpi(wp.0 as u32 & 0xffff));
                let _ = SetWindowPos(
                    hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        WM_GETMINMAXINFO => {
            if lp.0 != 0 {
                let d = GetDpiForWindow(hwnd).max(96) as i32;
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: 480 * d / 96, y: 360 * d / 96 };
            }
        }
        WM_COPYDATA => {
            if lp.0 != 0 && copydata_sender_ok(HWND(wp.0 as _)) {
                // SAFETY: `lp` menunjuk COPYDATASTRUCT yang dikirim Windows; `lpData` dibaca sepanjang `cbData`.
                let c = &*(lp.0 as *const COPYDATASTRUCT);
                if c.dwData == COPY_ID && !c.lpData.is_null() && c.cbData < 8192 {
                    let b = std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize);
                    let raw = String::from_utf8_lossy(b);
                    if let Some((tok, rest)) = raw.split_once('\n') {
                        let tok_ok = IPC_TOKEN.with_borrow(|expected| !expected.is_empty() && expected == tok);
                        if tok_ok {
                            if let Some(clean) = ipc_url_allowed(rest) {
                                app::post(Ev::Go(clean));
                            }
                        }
                    }
                }
            }
            return LRESULT(1);
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wp.0 as _);
            let n = DragQueryFileW(hdrop, u32::MAX, None).min(16);
            for i in 0..n {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 && len < 4096 {
                    let mut buf = vec![0u16; len as usize + 1];
                    let got = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
                    let s = String::from_utf16_lossy(&buf[..got]);
                    if s.starts_with(r"\\") {
                        continue;
                    }
                    let p = PathBuf::from(&s);
                    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("crx")) {
                        app::post(Ev::Ext(app::ExtEv::InstallCrxFile(p)));
                        break;
                    } else if p.is_file() {
                        app::post(Ev::Go(s));
                    }
                }
            }
            DragFinish(hdrop);
        }
        WM_ENDSESSION => dispatch(Ev::Save),
        WM_CLOSE => dispatch(Ev::Cmd(app::Cmd::Quit)),
        WM_DESTROY => {
            if let Some(tag) = PROP_TAG.with_borrow_mut(|slot| slot.take()) {
                let _ = RemovePropW(hwnd, &tag);
            }
            let app = APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.take()));
            drop(app);
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            APP.with(|a| {
                if let Ok(a) = a.try_borrow() {
                    if let Some(a) = a.as_ref() {
                        a.paint_suggest(dc);
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            dispatch(Ev::SuggestClick(xy(lp).1));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Jendela menu dan dialog buatan sendiri.
unsafe extern "system" fn menu_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            APP.with(|a| {
                if let Ok(a) = a.try_borrow() {
                    if let Some(a) = a.as_ref() {
                        a.paint_pop(dc);
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_CTLCOLOREDIT => {
            let (fg, bg, brush) = app::EDIT_COLORS.get();
            if brush.is_invalid() {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            let dc = HDC(wp.0 as _);
            SetTextColor(dc, fg);
            SetBkColor(dc, bg);
            return LRESULT(brush.0 as isize);
        }
        WM_COMMAND if lp.0 != 0 && !SETTING_TEXT.get() => match (wp.0 >> 16) as u32 {
            EN_CHANGE => dispatch(Ev::PalTyped),
            EN_KILLFOCUS => app::post(Ev::PopBlur),
            _ => {}
        },
        WM_MOUSEMOVE => {
            let (x, y) = xy(lp);
            dispatch(Ev::PopMove(x, y));
        }
        WM_LBUTTONUP => {
            let (x, y) = xy(lp);
            dispatch(Ev::PopClick(x, y));
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            // Dengan tangkapan tetikus, klik di luar menu menutupnya (seperti menu asli Windows).
            let (x, y) = xy(lp);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            if x < 0 || y < 0 || x >= rc.right || y >= rc.bottom {
                dispatch(Ev::PopKey(VK_ESCAPE.0));
            }
        }
        WM_CAPTURECHANGED => dispatch(Ev::PopKey(VK_ESCAPE.0)),
        WM_KEYDOWN => dispatch(Ev::PopKey(wp.0 as u16)),
        WM_ACTIVATE if wp.0 & 0xffff == 0 => app::post(Ev::PopBlur),
        WM_ACTIVATEAPP if wp.0 == 0 => app::post(Ev::PopBlur),
        WM_CLOSE => dispatch(Ev::PopKey(VK_ESCAPE.0)),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// Jendela kecil ekstensi: isinya milik mesin web, dan tertutup saat ditinggalkan.
unsafe extern "system" fn ext_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_ACTIVATE && wp.0 & 0xffff == 0 || msg == WM_CLOSE {
        app::post(Ev::Ext(app::ExtEv::Blur(hwnd.0 as isize)));
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// Dialog pilih gambar untuk wallpaper.
pub fn pick_image(owner: HWND) -> Option<PathBuf> {
    pick_file(owner, "Pilih wallpaper", "JPG, PNG, BMP\0*.jpg;*.jpeg;*.png;*.bmp\0\0")
}

/// Dialog pilih berkas ekstensi `.crx`.
pub fn pick_crx(owner: HWND) -> Option<PathBuf> {
    pick_file(owner, "Pilih berkas ekstensi (.crx)", "Chrome Extension (*.crx)\0*.crx\0\0")
}

/// Dialog pilih berkas cadangan profil Velora (`.json`).
pub fn pick_backup_open(owner: HWND) -> Option<PathBuf> {
    pick_file(owner, "Pulihkan profil Velora", "Velora Backup (*.json)\0*.json\0\0")
}

/// Dialog simpan berkas ekspor bookmark HTML.
pub fn pick_export_bookmarks(owner: HWND) -> Option<PathBuf> {
    save_file(owner, "Ekspor bookmark (HTML)", "HTML Bookmarks (*.html)\0*.html\0\0", "velora-bookmarks.html", "html")
}

/// Dialog simpan berkas cadangan profil Velora (`.json`).
pub fn pick_backup_save(owner: HWND) -> Option<PathBuf> {
    save_file(owner, "Backup profil Velora", "Velora Backup (*.json)\0*.json\0\0", "velora-backup.json", "json")
}

fn save_file(owner: HWND, title_key: &str, filter_s: &str, default_name: &str, def_ext: &str) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    for (i, ch) in default_name.encode_utf16().enumerate().take(buf.len() - 1) {
        buf[i] = ch;
    }
    let title = HSTRING::from(lang::tr(title_key));
    let ext = HSTRING::from(def_ext);
    let filter: Vec<u16> = filter_s.encode_utf16().collect();
    let mut o = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        lpstrDefExt: PCWSTR(ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if !unsafe { GetSaveFileNameW(&mut o) }.as_bool() {
        return None;
    }
    let n = buf.iter().position(|c| *c == 0)?;
    Some(String::from_utf16_lossy(&buf[..n]).into())
}

fn pick_file(owner: HWND, title_key: &str, filter_s: &str) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let title = HSTRING::from(lang::tr(title_key));
    let filter: Vec<u16> = filter_s.encode_utf16().collect();
    let mut o = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut o) }.as_bool() {
        return None;
    }
    let n = buf.iter().position(|c| *c == 0)?;
    Some(String::from_utf16_lossy(&buf[..n]).into())
}

/// Dialog pilih folder ekstensi untuk mode pengembang.
pub fn pick_folder(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        let title = HSTRING::from(lang::tr("Pilih folder ekstensi"));
        let _ = dlg.SetTitle(&title);
        dlg.Show(Some(owner)).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = PathBuf::from(p.to_string().unwrap_or_default());
        CoTaskMemFree(Some(p.0 as _));
        (!path.as_os_str().is_empty()).then_some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copydata_tolak_null_self_spoof_dan_skema_berbahaya() {
        assert!(!copydata_sender_ok(HWND(std::ptr::null_mut())));
        // Jendela milik proses sendiri harus ditolak agar proses luar tidak bisa memalsukan wParam = hwnd penerima.
        let sender = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .unwrap()
        };
        assert!(!copydata_sender_ok(sender));
        unsafe {
            let _ = DestroyWindow(sender);
        }
        assert_eq!(ipc_url_allowed("https://example.com/a?b=1").as_deref(), Some("https://example.com/a?b=1"));
        assert!(ipc_url_allowed("velora://settings").is_none());
        assert!(ipc_url_allowed("file:///C:/Windows/win.ini").is_none());
        assert!(ipc_url_allowed(r"\\attacker\share\x.html").is_none());
        assert!(ipc_url_allowed("https://example.com/\r\nX").is_none());
    }
}
