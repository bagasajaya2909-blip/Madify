//! State aplikasi, penanganan kejadian, dan gambar antarmuka.
//!
//! Aturan penting: semua kejadian masuk antrean dan diproses satu per satu di `drain`.
//! Menu dan dialog (yang memutar message loop sendiri) dijalankan sebagai `Modal`
//! setelah pinjaman `APP` dilepas, sehingga tidak ada pinjaman ganda.
use crate::engine::{self, Env, View};
use crate::gfx::*;
use crate::google::Account;
use crate::lang::{self, tr, trf};
use crate::update;
use crate::scene;
use crate::store::{self, *};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Controller, ICoreWebView2DownloadOperation};
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OPENFILENAMEW};
use windows::Win32::UI::Controls::SetWindowTheme;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[path = "dl.rs"]
mod dl;
#[path = "ext.rs"]
mod ext;
#[path = "intro.rs"]
mod intro;
#[path = "ui.rs"]
mod ui;

thread_local! {
    pub static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static QUEUE: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) };
    pub static MAIN: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// Benar selama teks kotak alamat diubah oleh program, bukan pengguna.
    pub static SETTING_TEXT: Cell<bool> = const { Cell::new(false) };
    /// Layar penuh sedang aktif, jadi Esc berarti keluar darinya.
    static FULL: Cell<bool> = const { Cell::new(false) };
    /// Warna teks, latar, dan kuas kotak alamat. Terpisah dari `APP` karena Windows
    /// memintanya juga saat `APP` sedang dipinjam (kalau gagal, kotaknya jadi putih).
    pub static EDIT_COLORS: Cell<(COLORREF, COLORREF, HBRUSH)> =
        const { Cell::new((COLORREF(0), COLORREF(0), HBRUSH(std::ptr::null_mut()))) };
}

pub const WM_DRAIN: u32 = WM_APP + 1;
/// Dikirim thread pelukis saat wallpaper selesai.
pub const WM_SCENE: u32 = WM_APP + 2;
/// Dikirim thread login Google saat selesai.
pub const WM_LOGIN: u32 = WM_APP + 3;
/// Dikirim thread pembaruan saat ada kabar.
pub const WM_UPDATE: u32 = WM_APP + 4;
/// Dikirim thread ekstensi saat unduhannya selesai.
pub const WM_EXT: u32 = WM_APP + 5;
/// Dikirim thread probe unduhan Turbo saat server selesai diperiksa.
pub const WM_DL: u32 = WM_APP + 6;
type Painted = (String, i32, i32, Vec<u32>);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    NewTab, CloseTab, Reopen, NextTab, PrevTab, TabN(usize), FocusUrl, Reload, Back, Forward, Home,
    Star, History, Bookmarks, Downloads, Settings, Memory, Private, ToggleBar, Fullscreen, Print,
    ZoomIn, ZoomOut, ZoomReset, Quit, Burn, Unfull,
    Pip, SideTabs, Extensions, Reader, Translate,
    PinTab, Find, FindNext, FindPrev, Split, Palette, DevTools, Screenshot, ShotCopy, ShotFull, CloseDupes,
}

pub enum ExtEv {
    /// Pengguna setuju memasang ekstensi yang sudah disiapkan: (id, dari berkas .crx lokal).
    Install(String, bool),
    /// Mesin selesai memuatnya (id asli dari mesin, aktif), atau menolaknya.
    Added(String, windows::core::Result<(String, bool)>),
    /// Unduhan .crx dari Chrome Web Store ditangkap WebView2 -> pasang lewat alur Madify.
    InstallFromStore(Option<String>, u64),
    /// Pasang berkas `.crx` lokal (dialog atau seret-lepas).
    InstallCrxFile(PathBuf),
    /// Pasang folder ekstensi pengembang.
    InstallFolder(PathBuf),
    /// Setujui atau tolak pembaruan ekstensi yang meminta izin tambahan.
    ApproveUpdate(String),
    RejectUpdate(String),
    /// Muat ulang ekstensi mode pengembang dari folder asalnya.
    Reload(String),
    Remove(String),
    Gone(String),
    Open(String),
    /// Sematkan / lepas ikon ekstensi dari toolbar.
    Pin(String),
    /// Nyalakan atau matikan ekstensi.
    Switch(String),
    /// Minta konfirmasi sebelum menghapus ekstensi.
    Confirm(String),
    /// Jendela kecilnya ditinggalkan.
    Blur(isize),
    Size(i32, i32),
}

pub enum Ev {
    EnvReady(windows::core::Result<Env>),
    ViewReady(u64, windows::core::Result<ICoreWebView2Controller>),
    EngineDied,
    Title(u64, String),
    Source(u64, String, bool),
    Loading(u64),
    /// Selesai dimuat: berhasil atau tidak, dan kode galat mesin.
    Loaded(u64, bool, i32),
    Nav(u64, bool, bool),
    Favicon(u64, Option<Image>, Vec<u8>),
    Audio(u64, bool),
    Download(u64, i32),
    PageFullscreen(u64, bool),
    OpenTab(u64, String),
    CloseTab(u64),
    ForceClose(u64),
    CloseOthers(u64),
    Duplicate(u64),
    Mute(u64),
    Pin(u64),
    Group(u64, u8),
    GroupMenu(u64),
    NewGroup(u64),
    Recolor(u8, u8),
    RenameGroup(u8),
    Collapse(u8),
    DelBookmark(usize),
    EditBookmark(usize),
    DelHistory(usize),
    Wallpaper(String),
    PickedImage(PathBuf),
    ClearHistory,
    ClearData,
    Cmd(Cmd),
    Go(String),
    Size(bool),
    Moved,
    Dpi(u32),
    Focus,
    Save,
    Tick,
    SceneReady,
    MouseDown(i32, i32, u8),
    MouseUp(i32, i32),
    MouseMove(i32, i32, bool),
    MouseLeave,
    Wheel(i32),
    UrlTyped,
    UrlEnter,
    UrlEsc,
    UrlArrow(i32),
    UrlBlur,
    SuggestClick(i32),
    Anim,
    Theme,
    /// Tidurkan semua tab lain sekarang.
    Douse,
    /// Buka pengaturan pada bagian tertentu.
    Section(usize),
    /// Isi ulang waktu Tab Bara.
    Refuel(u64),
    PickImage,
    ForceQuit,
    PopMove(i32, i32),
    PopClick(i32, i32),
    PopKey(u16),
    PopBlur,
    DlNew(u64, u64, ICoreWebView2DownloadOperation),
    DlProbe { key: u64, url: String, path: PathBuf, cookie: String, referer: String },
    DlProbeMsg,
    DlAddUrl(String, String, String, Option<String>),
    /// Deteksi media langsung (video/audio non-DRM) pada halaman aktif ala IDM.
    MediaFound(u64, crate::idm::MediaItem),
    MediaGrab(usize),
    MediaYtdlp(crate::idm::YtdlpFmt),
    ToggleYtSubs,
    MediaCopy(usize),
    MediaRescan,
    DlTick,
    LoginDone,
    Update,
    /// Isi halaman pertama sudah ada: latar kembali ke putih bawaan web.
    Dom(u64),
    /// Periksa apakah kursor menyentuh tepi atas saat layar penuh.
    Peek,
    Key(u16),
    /// Hasil picture-in-picture: menyala, atau dimatikan. Keduanya salah berarti gagal.
    Pip(u64, bool, bool),
    /// Impor bookmark dari berkas browser lain.
    Import(PathBuf),
    /// Buka tautan dari menu klik kanan halaman web ke Split View atau Tab Bara.
    OpenSplitUrl(String),
    OpenBurnUrl(String),
    /// Hasil simpan tangkapan layar PNG (path, berhasil).
    ShotSaved(PathBuf, bool),
    /// Tidurkan atau lepas tab latar yang berbagi proses renderer pada baris `velora://memory`.
    MemSleep(usize),
    MemDiscard(usize),
    /// Lepas 1 tab latar dari RAM (0 MB, judul & ikon tetap di tab bar).
    DiscardTab(u64),
    /// Renderer WebView2 untuk tab ini berhenti mendadak (OOM/crash): pulihkan agar tidak macet putih kosong.
    TabCrashed(u64),
    Ext(ExtEv),
    ExtMsg,
    /// Cari di halaman & filter riwayat/bookmark.
    FindTyped,
    FindClose,
    FindCase,
    FindCount(u64, i32, i32),
    /// Adblock per-situs (allowlist).
    ToggleAllow(String),
    DelAllow(usize),
    /// Split View (2 tab berdampingan).
    SplitWith(u64),
    SwapSplit,
    ExitSplit,
    PaneFocus(u64),
    /// Command Palette / Quick Tab Switcher.
    PalTyped,
    SwitchTab(u64),
    /// Ruang kerja (Workspace) ringan: workspace non-aktif disimpan sebagai JSON (0 MB WebView2).
    WsSwitch(usize),
    WsNew,
    WsRename(usize),
    WsDelete(usize),
    WsMoveMenu(u64),
    WsMoveTab(u64, usize),
    /// Kontrol izin situs (kamera, mikrofon, lokasi, notifikasi, papan klip).
    PermReq(Box<engine::PendingPerm>),
    PermDel(usize),
    /// Mode gelap paksa per situs.
    ToggleDarkSite(String),
    /// Klik kanan teks -> cari langsung, dan salin tautan bersih tanpa parameter pelacak.
    SearchText(String),
    CopyCleanUrl(String),
    /// Hapus cookie & penyimpanan hanya untuk situs aktif.
    ClearSiteCookies,
    SiteCookiesCleared(String, usize),
    /// Filter adblock kustom buatan pengguna.
    AddCustomBlock(String),
    DelCustomBlock(usize),
    /// Pulihkan satu tab dari daftar tab yang baru ditutup & buka submenunya.
    ReopenClosed(usize),
    ClosedMenu,
    ToolsMenu,
    MainMenu,
    /// Bisukan semua tab yang sedang bersuara.
    MuteAllAudio,
    /// Hasil salin tangkapan layar ke papan klip.
    ShotCopied(bool),
    /// Ekspor bookmark HTML dan backup/restore profil Madify.
    ExportBookmarks(PathBuf),
    BackupProfile(PathBuf),
    RestoreProfile(PathBuf),
    PickImportBookmarks,
    /// Velora VPN: nyalakan/matikan, ganti negara, atau pakai proxy kustom (HTTP/SOCKS5) secara langsung.
    VpnToggle,
    VpnOff,
    VpnCountry(String),
    VpnCustom(String),
    VpnClearCustom,
    VpnOpenProxy,
    VpnRotate,
    VpnToggleBypass(String),
    OpenDl(usize),
}

pub enum Modal {
    MainMenu,
    TabMenu(u64, bool),
    GroupMenu(u64),
    MarkMenu(usize),
    EditMark(usize),
    WsMenu,
    WsNew,
    WsRename(usize),
    WsMoveMenu(u64),
    WallMenu,
    ImportMenu,
    RowMenu(usize),
    ShieldMenu,
    MediaMenu,
    ClosedMenu,
    ToolsMenu,
    AudioMenu,
    VpnMenu,
    VpnProxy,
    AddBlockDomain,
    Palette,
    ExtMenu,
    /// Menu klik-kanan satu ikon ekstensi di toolbar.
    ExtOne(usize),
    AskExt(String, Box<crate::crx::Info>, bool),
    AskExtGone(String),
    AskPerm(String, String),
    PickCrx,
    PickExtFolder,
    PickExportBookmarks,
    PickBackupSave,
    PickBackupOpen,
    PickImportBookmarks,
    Meter,
    PickImage,
    AddDl,
    RefreshDl(usize),
    Msg(String),
    ConfirmClose(u64),
    ConfirmQuit,
    ConfirmClearHistory,
    ConfirmClearData,
    ConfirmOpenDl(usize),
    Private,
    Destroy,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Hit {
    Tab(u64), TabClose(u64), TabAudio(u64), NewTab, Back, Forward, Reload, Home, Star, Menu, Omni,
    Mark(usize), Wall, Row(usize), RowDel(usize), RowEdit(usize), ClearHistory, AddMark,
    Close, Max, Min, Meter, Burn, Shield, Nav(usize), Set(u8, u8), Group(u8), Workspace,
    Downloads, PickDns, Upgrade, NoNews, ShieldUpgrade, NoShieldNews, Dl(usize, u8), Ext(usize, u8), Intro(u8), Login, Logout,
    FindPrev, FindNext, FindCase, FindClose, FindBox, AllowDel(usize), PermDel(usize),
    CustomBlockDel(usize), AddCustomBlock, AudioCtl, Splitter, SplitSwap, SplitClose, Palette,
    ZoomReset, MemSleep(usize), MemDiscard(usize), AddDl, DlTurbo, DlLimit, DlQueue, DlSort, Media, Vpn,
}

#[derive(Clone, Copy, PartialEq)]
enum Page { Web, Home, History, Bookmarks, Settings, Memory, Downloads, Extensions }

impl Page {
    const INTERNAL: [(Page, &'static str, &'static str); 7] = [
        (Page::Home, "velora://home", "Tab baru"),
        (Page::History, "velora://history", "Riwayat"),
        (Page::Bookmarks, "velora://bookmarks", "Bookmark"),
        (Page::Settings, "velora://settings", "Pengaturan"),
        (Page::Memory, "velora://memory", "Pemakaian memori"),
        (Page::Downloads, "velora://downloads", "Unduhan"),
        (Page::Extensions, "velora://extensions", "Ekstensi"),
    ];
    fn is_internal(u: &str) -> bool {
        let low = u.to_ascii_lowercase();
        low.starts_with("velora://") || low.starts_with("madify://")
    }
    fn from_url(u: &str) -> Page {
        let u = u.trim_end_matches('/').to_ascii_lowercase();
        let u = u.strip_prefix("madify://").map_or(u.clone(), |rest| format!("velora://{rest}"));
        // Nama lama / alias berbahasa Indonesia, supaya tab tersimpan tetap terbuka.
        let u = match u.as_str() {
            "velora://riwayat" => "velora://history",
            "velora://bookmark" => "velora://bookmarks",
            "velora://pengaturan" => "velora://settings",
            "velora://memori" => "velora://memory",
            "velora://unduhan" => "velora://downloads",
            u => u,
        };
        Self::INTERNAL.iter().find(|p| p.1 == u).map_or(Page::Home, |p| p.0)
    }
    fn info(self) -> Option<&'static (Page, &'static str, &'static str)> {
        Self::INTERNAL.iter().find(|p| p.0 == self)
    }
}

struct Tab {
    id: u64,
    page: Page,
    url: String,
    title: String,
    icon: Option<Rc<Image>>,
    view: Option<View>,
    creating: bool,
    shown: bool,
    /// Halaman gagal dibuka: judul dan keterangannya.
    err: Option<(&'static str, &'static str)>,
    loading: bool,
    back: bool,
    fwd: bool,
    audio: bool,
    muted: bool,
    downloads: i32,
    seen: Instant,
    /// Videonya sedang tampil di jendela kecil, jadi tab ini tidak ditidurkan.
    pip: bool,
    /// Tab Bara: saat tab ini hangus.
    burn: Option<Instant>,
    /// Tab disematkan: tampil ringkas di kiri dan tidak pernah ditidurkan.
    pinned: bool,
    /// Grup warna, 0 = tanpa grup, 1..=6 = warna.
    group: u8,
    /// Tingkat zoom terakhir pada tab ini (1.0 = 100%).
    zoom: f64,
    /// Media langsung (MP4/WebM/MP3, non-DRM) yang terdeteksi di halaman ini.
    media: Vec<crate::idm::MediaItem>,
}

impl Tab {
    fn can_sleep(&self, sleep_pinned: bool) -> bool {
        !self.shown && (!self.pinned || sleep_pinned) && !self.audio && !self.pip && !self.loading && self.downloads == 0 && self.view.as_ref().is_some_and(|v| !v.is_suspended())
    }
    fn address(&self) -> &str {
        match self.page.info() {
            Some((Page::Home, ..)) => "",
            Some(p) => p.1,
            None if self.url == "about:blank" => "",
            None => &self.url,
        }
    }
    fn label(&self) -> &str {
        match self.page.info() {
            Some(p) => tr(p.2),
            None if self.title.is_empty() => &self.url,
            None => &self.title,
        }
    }
}

#[derive(Clone, Copy)]
struct Colors {
    bar: u32,
    field: u32,
    text: u32,
    dim: u32,
    hover: u32,
    page: u32,
    /// Border kaca 1px specular (`0xAARRGGBB`) untuk kartu, pil, dan popup.
    border: u32,
}

/// Palet Aurora Glass v2.0:
/// - Mode Gelap: Deep Obsidian-Indigo yang kaya, tidak abu-abu kusam, dengan border specular halus.
/// - Mode Terang: Frosted Pearl yang bersih dan lembut di mata.
fn colors(theme: usize, dark: bool) -> Colors {
    let tint = ui::THEMES[theme.min(ui::THEMES.len() - 1)].3;
    let m = |base: u32, t: f32| ui::lerp(base, tint, t);
    if dark {
        Colors {
            bar: m(0x0b0d14, 0.08),
            field: m(0x131724, 0.11),
            text: 0xf4f6fb,
            dim: m(0x959eb4, 0.10),
            hover: m(0x1e2438, 0.19),
            page: m(0x090b11, 0.05),
            border: 0x24ffffff,
        }
    } else {
        Colors {
            bar: m(0xe8ecf4, 0.08),
            field: m(0xf7f9fd, 0.04),
            text: 0x141824,
            dim: m(0x59637a, 0.10),
            hover: m(0xdbe2ef, 0.14),
            page: m(0xedf1f8, 0.06),
            border: 0x1f141824,
        }
    }
}
/// Tinggi kartu pemberitahuan di bawah toolbar.
const NOTICE: i32 = 66;

struct Fonts { ui: Font, semi: Font, title: Font, hello: Font, big: Font, bold: Font, small: Font, icon: Font, clock: Font, head: Font, tiny: Font }

impl Fonts {
    fn new(d: i32) -> Self {
        let s = |v: i32| v * d / 96;
        Self {
            ui: Font::new(s(13), 400, false),
            semi: Font::new(s(13), 500, false),
            title: Font::new(s(18), 600, false),
            hello: Font::new(s(42), 300, false),
            big: Font::new(s(30), 400, true),
            bold: Font::new(s(14), 600, false),
            small: Font::new(s(12), 400, false),
            icon: Font::new(s(14), 400, true),
            clock: Font::new(s(96), 250, false),
            tiny: Font::new(s(10), 400, true),
            head: Font::new(s(26), 600, false),
        }
    }
}

type ShieldUpdate = Result<(usize, std::collections::HashSet<Box<str>>), String>;

pub struct App {
    hwnd: HWND,
    pub edit: HWND,
    find_edit: HWND,
    popup: HWND,
    dir: PathBuf,
    private: bool,
    set: Settings,
    marks: Vec<Bookmark>,
    history: Vec<Visit>,
    allowlist: Vec<String>,
    custom_block: Vec<String>,
    perms: Vec<store::SitePerm>,
    pending_perm: Option<engine::PendingPerm>,
    dark_sites: Vec<String>,
    zooms: HashMap<String, f64>,
    history_dirty: bool,
    session_dirty: bool,
    mem_tick: u8,
    save_tick: u8,
    ram_cache_changed: bool,
    saved_session: String,
    saved_ws: String,
    workspaces: Vec<store::Workspace>,
    ws_active: usize,
    save_warned: bool,
    env: Option<Env>,
    env_creating: bool,
    last_death: Option<Instant>,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    closed: Vec<(String, String)>,
    icons: HashMap<String, Rc<Image>>,
    icon_order: VecDeque<String>,
    /// Byte PNG favicon terbaru per host, untuk disimpan saat situs di-bookmark.
    fav_bytes: HashMap<String, Vec<u8>>,
    fav_order: VecDeque<String>,
    /// Daftar grup tab (indeks = id grup - 1).
    groups: Vec<store::Group>,
    modals: Vec<Modal>,
    dpi: i32,
    fonts: Fonts,
    pub dark: bool,
    edit_brush: HBRUSH,
    hits: Vec<(RECT, Hit)>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    drag_start: Option<(i32, i32)>,
    pub(super) drag_delta: (i32, i32),
    pub(super) dragging_tab: bool,
    pub(super) dragging_mark: bool,
    tab_w: i32,
    tab_scroll: i32,
    tab_scroll_max: i32,
    tab_seen: u64,
    scroll: i32,
    typed: bool,
    shown_url: (u64, String),
    sugg: Vec<Bookmark>,
    sugg_sel: i32,
    sugg_gen: u64,
    sugg_gen_shared: std::sync::Arc<std::sync::atomic::AtomicU64>,
    sugg_rx: Option<std::sync::mpsc::Receiver<(u64, String, Vec<String>)>>,
    last_edit_rect: RECT,
    last_find_rect: RECT,
    last_title: String,
    last_split_bounds: Option<(u64, RECT, u64, RECT)>,
    /// Tooltip tab saat kursor diarahkan ke tab (id tab, kotak tab).
    pub(super) tab_tip: Option<(u64, RECT)>,
    minimized: bool,
    min_at: Option<Instant>,
    hist_saving: std::sync::Arc<std::sync::atomic::AtomicBool>,
    hist_saved_at: Option<Instant>,
    icons_all_loaded: bool,
    page_full: bool,
    user_full: bool,
    windowed: Option<(isize, WINDOWPLACEMENT)>,
    wall: Option<(String, Surface)>,
    backbuf: Option<Surface>,
    sidebuf: Option<Surface>,
    partbuf: Option<Surface>,
    popbuf: std::cell::RefCell<Option<Surface>>,
    suggbuf: std::cell::RefCell<Option<Surface>>,
    google_ready: bool,
    wall_custom_ok: bool,
    painting: Option<std::sync::mpsc::Receiver<Painted>>,
    mem: Vec<engine::MemRow>,
    minute: u16,
    content: RECT,
    menu: HWND,
    pop: Option<ui::Pop>,
    pop_closed: Option<(u8, Instant)>,
    anim: HashMap<Hit, f32>,
    /// Posisi sakelar 0..1: blokir iklan, bar bookmark, pulihkan tab, Aurora Hidup, pembaruan, tab vertikal, HTTPS-Only, strip tracking, autofill, simpan sandi, pratinjau tautan, cache di RAM, tidur tab pin, lepas tab cerdas, saran pencarian, auto cache, auto riwayat.
    tog: [f32; 17],
    side_scroll: i32,
    /// Lebar tombol "Pasang di Madify" di kotak alamat.
    offer_w: i32,
    /// Tab yang terakhir dipastikan terlihat di bar samping.
    side_seen: u64,
    place: Option<Place>,
    is_default: bool,
    spin: f32,
    /// Jeda timer animasi yang sedang menyala; 0 = mati.
    anim_ms: u32,
    section: usize,
    scroll_max: i32,
    thumbs: Vec<Surface>,
    own_thumb: Option<(String, Surface)>,
    /// Memori sebelum dipadamkan, MB yang hemat (setelah diukur), waktu mulai.
    doused: Option<(u64, Option<u64>, Instant)>,
    /// Terakhir kali working set renderer latar dipangkas, dan jadwal pangkas tertunda setelah TrySuspend.
    last_trim: Option<Instant>,
    trim_due: Option<Instant>,
    /// Terakhir kali satu tab tidur terlama dilepas otomatis saat RAM lewat batas.
    last_smart_discard: Option<Instant>,
    /// Tingkat lava Kawah Hidup, 0 sampai 4.
    lava: i32,
    /// Bar ditampilkan sementara di layar penuh karena kursor menyentuh tepi atas.
    peek: bool,
    timers: (bool, bool),
    dls: Vec<dl::Dl>,
    dl_tx: std::sync::mpsc::Sender<dl::DlProbeResult>,
    dl_rx: std::sync::mpsc::Receiver<dl::DlProbeResult>,
    intro: Option<intro::Intro>,
    account: Option<Account>,
    photo: Option<Rc<Image>>,
    login: Option<intro::Login>,
    /// Versi baru yang ditawarkan, dan apakah installernya sedang diunduh.
    news: Option<update::News>,
    fetching: bool,
    upd: Option<std::sync::mpsc::Receiver<update::Msg>>,
    shield_rx: Option<std::sync::mpsc::Receiver<ShieldUpdate>>,
    shield_load_rx: Option<std::sync::mpsc::Receiver<std::collections::HashSet<Box<str>>>>,
    shield_check_rx: Option<std::sync::mpsc::Receiver<bool>>,
    shield_checked: Option<Instant>,
    pub(super) shield_news: bool,
    asked: Option<Instant>,
    exts: Vec<ext::Ext>,
    ext_pop: Option<ext::ExtPop>,
    /// Ekstensi yang sedang diunduh.
    ext_busy: Option<String>,
    /// Daftar ekstensi sudah dicocokkan dengan mesin yang sedang menyala.
    ext_synced: bool,
    ext_asked: Option<Instant>,
    ext_checked_at: Option<u64>,
    ext_checking: bool,
    ext_detail: Option<String>,
    ext_tx: std::sync::mpsc::Sender<crate::crx::Msg>,
    ext_rx: std::sync::mpsc::Receiver<crate::crx::Msg>,
    /// Cari di halaman (Ctrl+F) & filter halaman daftar (Riwayat/Bookmark).
    find_open: bool,
    find_case: bool,
    find_term: String,
    find_match: (i32, i32),
    list_filter: String,
    list_rows: Vec<usize>,
    /// Split View: (id tab kiri, id tab kanan, rasio kiri 0.25..0.75).
    split: Option<(u64, u64, f32)>,
    /// Velora VPN: router proxy lokal + terowongan terenkripsi Tor / Proxy Kustom.
    pub(super) vpn: crate::vpn::VpnManager,
}

pub fn post(ev: Ev) {
    QUEUE.with_borrow_mut(|q| q.push_back(ev));
    let _ = unsafe { PostMessageW(Some(MAIN.get()), WM_DRAIN, WPARAM(0), LPARAM(0)) };
}

pub fn dispatch(ev: Ev) {
    QUEUE.with_borrow_mut(|q| q.push_back(ev));
    drain();
}

pub fn drain() {
    loop {
        let modals = APP.with(|a| {
            let Ok(mut a) = a.try_borrow_mut() else { return None };
            let app = a.as_mut()?;
            let ev = QUEUE.with_borrow_mut(|q| q.pop_front())?;
            app.handle(ev);
            // Saat keluar, pesan ditampilkan sebagai dialog Windows karena jendela segera ditutup.
            if !app.modals.iter().any(|m| matches!(m, Modal::Destroy)) {
                app.flush_modals();
            }
            Some(std::mem::take(&mut app.modals))
        });
        let Some(modals) = modals else { return };
        for m in modals {
            run_modal(m);
        }
    }
}

pub fn key_to_cmd(vk: u16) -> Option<Cmd> {
    if VIRTUAL_KEY(vk) == VK_ESCAPE && FULL.get() {
        return Some(Cmd::Unfull);
    }
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    map_key(vk, down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU))
}

fn map_key(vk: u16, ctrl: bool, shift: bool, alt: bool) -> Option<Cmd> {
    use Cmd::*;
    let v = VIRTUAL_KEY(vk);
    Some(match (ctrl, shift, alt) {
        (true, false, false) => match v {
            VK_T | VK_N => NewTab,
            VK_W | VK_F4 => CloseTab,
            VK_L | VK_K => FocusUrl,
            VK_F => Find,
            VK_SPACE => Palette,
            VK_R => Reload,
            VK_D => Star,
            VK_H => History,
            VK_J => Downloads,
            VK_OEM_PLUS | VK_ADD => ZoomIn,
            VK_OEM_MINUS | VK_SUBTRACT => ZoomOut,
            VK_0 | VK_NUMPAD0 => ZoomReset,
            VK_TAB | VK_NEXT => NextTab,
            VK_PRIOR => PrevTab,
            _ if (0x31..=0x39).contains(&vk) => TabN((vk - 0x31) as usize),
            _ => return None,
        },
        (true, true, false) => match v {
            VK_T => Reopen,
            VK_N => Private,
            VK_B => ToggleBar,
            VK_O => Bookmarks,
            VK_E => Burn,
            VK_P => Palette,
            VK_S => Split,
            VK_I => DevTools,
            VK_X => Screenshot,
            VK_C => ShotCopy,
            VK_OEM_COMMA => SideTabs,
            VK_TAB => PrevTab,
            _ => return None,
        },
        (false, true, true) => match v {
            VK_P => PinTab,
            _ => return None,
        },
        (false, true, false) => match v {
            VK_F3 => FindPrev,
            _ => return None,
        },
        (false, false, true) => match v {
            VK_LEFT => Back,
            VK_RIGHT => Forward,
            VK_HOME => Home,
            VK_D => FocusUrl,
            VK_P => Pip,
            VK_T => Translate,
            _ => return None,
        },
        (false, false, false) => match v {
            VK_F3 => FindNext,
            VK_F5 => Reload,
            VK_F6 => FocusUrl,
            VK_F11 => Fullscreen,
            VK_F12 => DevTools,
            _ => return None,
        },
        _ => return None,
    })
}

impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn new(hwnd: HWND, edit: HWND, find_edit: HWND, popup: HWND, menu: HWND, dir: PathBuf, private: bool, dpi: u32) -> Self {
        let mut set: Settings = load(&dir, "pengaturan.json").unwrap_or_default();
        set.vpn_proxy = store::unseal_proxy(&set.vpn_proxy);
        set.sleep_secs = set.sleep_secs.clamp(5, 3600);
        set.burn_min = set.burn_min.clamp(1, 240);
        set.engine = set.engine.min(ENGINES.len() - 1);
        engine::ADBLOCK.set(set.adblock);
        engine::DL_CONNS.set(set.dl_conns);
        engine::PRIVACY.set((set.tracking_level, set.autofill, set.save_pass, set.status_bar));
        crate::idm::set_speed_limit_kb(set.dl_limit_kb);
        let allowlist: Vec<String> = load(&dir, "allowlist.json").unwrap_or_default();
        engine::set_allowlist(&allowlist);
        let custom_block: Vec<String> = load(&dir, "custom_block.json").unwrap_or_default();
        engine::set_custom_block(&custom_block);
        // Muat shield_hosts.txt (~55 rb domain) di thread latar agar jendela tampil seketika.
        let shield_load_rx = if dir.join(store::SHIELD_FILE).is_file() {
            let (stx, srx) = std::sync::mpsc::channel();
            let sdir = dir.clone();
            let shwnd = hwnd.0 as isize;
            std::thread::spawn(move || {
                let set = store::load_shield_hosts(&sdir);
                let _ = stx.send(set);
                let _ = unsafe { PostMessageW(Some(HWND(shwnd as _)), WM_UPDATE, WPARAM(0), LPARAM(0)) };
            });
            Some(srx)
        } else {
            None
        };
        let perms: Vec<store::SitePerm> = load(&dir, "permissions.json").unwrap_or_default();
        engine::set_site_perms(&perms);
        let dark_sites: Vec<String> = load(&dir, "dark_sites.json").unwrap_or_default();
        let zooms: HashMap<String, f64> = load(&dir, "zoom.json").unwrap_or_default();
        let marks = load(&dir, "bookmark.json").unwrap_or_else(|| {
            [("Google", "https://www.google.com/"), ("YouTube", "https://www.youtube.com/"), ("Gmail", "https://mail.google.com/")]
                .map(|(t, u)| Bookmark { url: u.into(), title: t.into() })
                .to_vec()
        });
        let tog = [
            set.adblock, set.bookmark_bar, set.restore, set.live_wall, set.updates, set.side_tabs,
            set.https_only, set.strip_tracking, set.autofill, set.save_pass, set.status_bar, set.ram_cache,
            set.sleep_pinned, set.smart_discard, set.search_suggest, set.auto_clean_cache, set.auto_prune_history,
        ]
        .map(|b| b as u8 as f32);
        let google_ready = crate::google::config(&dir).is_some();
        let wall_custom_ok = set.wallpaper.strip_prefix("file:").is_some_and(|n| store::wall_file(&dir, n).is_some());
        let (ext_tx, ext_rx) = std::sync::mpsc::channel();
        let (dl_tx, dl_rx) = std::sync::mpsc::channel();
        let mut history: Vec<Visit> = if private { vec![] } else { load(&dir, "riwayat.json").unwrap_or_default() };
        let history_dirty = !private && set.auto_prune_history && store::prune_old_history(&mut history, 30);
        let mut app = Self {
            hwnd, edit, find_edit, popup, private, set, marks,
            history,
            allowlist,
            custom_block,
            perms,
            pending_perm: None,
            dark_sites,
            zooms,
            dir,
            history_dirty,
            session_dirty: true,
            mem_tick: 0,
            save_tick: 0,
            ram_cache_changed: false,
            saved_session: String::new(),
            saved_ws: String::new(),
            workspaces: store::default_workspaces(Session::default()).list,
            ws_active: 0,
            save_warned: false,
            env: None,
            env_creating: false,
            last_death: None,
            tabs: vec![],
            active: 0,
            next_id: 1,
            closed: vec![],
            icons: HashMap::new(),
            icon_order: VecDeque::new(),
            fav_bytes: HashMap::new(),
            fav_order: VecDeque::new(),
            groups: Vec::new(),
            modals: vec![],
            dpi: dpi.max(96) as i32,
            fonts: Fonts::new(dpi.max(96) as i32),
            dark: true,
            edit_brush: HBRUSH::default(),
            hits: vec![],
            hover: None,
            pressed: None,
            drag_start: None,
            drag_delta: (0, 0),
            dragging_tab: false,
            dragging_mark: false,
            tab_w: 1,
            tab_scroll: 0,
            tab_scroll_max: 0,
            tab_seen: 0,
            scroll: 0,
            typed: false,
            shown_url: (0, "\0".into()),
            sugg: vec![],
            sugg_sel: -1,
            sugg_gen: 0,
            sugg_gen_shared: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            sugg_rx: None,
            last_edit_rect: RECT::default(),
            last_find_rect: RECT::default(),
            last_title: String::new(),
            last_split_bounds: None,
            tab_tip: None,
            minimized: false,
            min_at: None,
            hist_saving: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            hist_saved_at: None,
            icons_all_loaded: false,
            page_full: false,
            user_full: false,
            windowed: None,
            wall: None,
            backbuf: None,
            sidebuf: None,
            partbuf: None,
            popbuf: std::cell::RefCell::new(None),
            suggbuf: std::cell::RefCell::new(None),
            google_ready,
            wall_custom_ok,
            painting: None,
            mem: vec![],
            minute: 99,
            content: RECT::default(),
            menu,
            pop: None,
            pop_closed: None,
            anim: HashMap::new(),
            tog,
            side_scroll: 0,
            offer_w: 0,
            side_seen: 0,
            place: None,
            is_default: false,
            spin: 0.0,
            anim_ms: 0,
            section: 0,
            scroll_max: 0,
            thumbs: vec![],
            own_thumb: None,
            doused: None,
            last_trim: None,
            trim_due: None,
            last_smart_discard: None,
            lava: 0,
            peek: false,
            timers: (false, false),
            dls: vec![],
            dl_tx,
            dl_rx,
            intro: None,
            account: None,
            photo: None,
            login: None,
            news: None,
            fetching: false,
            upd: None,
            shield_rx: None,
            shield_load_rx,
            shield_check_rx: None,
            shield_checked: None,
            shield_news: false,
            asked: None,
            exts: vec![],
            ext_pop: None,
            ext_busy: None,
            ext_synced: false,
            ext_asked: None,
            ext_checked_at: None,
            ext_checking: false,
            ext_detail: None,
            ext_tx,
            ext_rx,
            find_open: false,
            find_case: false,
            find_term: String::new(),
            find_match: (0, 0),
            list_filter: String::new(),
            list_rows: Vec::new(),
            split: None,
            vpn: crate::vpn::VpnManager::new(),
        };
        app.vpn.set_bypass(&app.set.vpn_bypass);
        lang::set(app.set.lang);
        if !app.private {
            update::clean(&app.dir);
        }
        app.load_dls();
        app.load_exts();
        app.load_icons(16);
        app.load_account();
        app.mem = engine::memory_report(None, app.vpn.child_pid());
        app.set_edit_font();
        app.apply_mode();
        app
    }

    pub fn start(&mut self, url: Option<String>) {
        if !self.private {
            let ws_data = load::<store::Workspaces>(&self.dir, "workspaces.json")
                .filter(|w| !w.list.is_empty())
                .unwrap_or_else(|| {
                    let legacy = if self.set.restore {
                        load::<Session>(&self.dir, "sesi.json").unwrap_or_default()
                    } else {
                        Session::default()
                    };
                    store::default_workspaces(legacy)
                });
            self.workspaces = ws_data.list;
            self.ws_active = ws_data.active.min(self.workspaces.len() - 1);
            if self.set.restore {
                let s = self.workspaces[self.ws_active].session.clone();
                for t in &s.tabs {
                    let i = self.add_tab(&t.url, &t.title);
                    self.tabs[i].pinned = t.pinned;
                    self.tabs[i].group = t.group;
                }
                self.groups = s.groups;
                self.active = s.active.min(self.tabs.len().saturating_sub(1));
            }
        }
        if let Some(u) = url {
            self.add_tab(&store::resolve(&u, self.set.engine), "");
            self.active = self.tabs.len() - 1;
        }
        if self.tabs.is_empty() {
            self.add_tab("velora://home", "");
        }
        self.reorder();
        self.activate(self.active);
        if !self.private && !self.set.welcomed {
            self.intro_start();
        }
        if !store::data_dir_is_default() {
            self.modals.push(Modal::Msg(tr("Velora memakai folder data khusus. Ekstensi dan pengaturan dibaca dari folder itu.").into()));
        }
        self.sync();
        self.drive();
    }

    fn s(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }
    fn col(&self) -> Colors {
        colors(self.set.accent, self.dark)
    }
    /// Pasang tema gelap/terang sesuai pengaturan atau Windows.
    fn apply_mode(&mut self) {
        self.dark = match self.set.mode {
            1 => true,
            2 => false,
            _ => crate::system_dark(),
        };
        unsafe {
            let brush = CreateSolidBrush(cr(self.col().field));
            let old = std::mem::replace(&mut self.edit_brush, brush);
            EDIT_COLORS.set((cr(self.col().text), cr(self.col().field), self.edit_brush));
            let _ = DeleteObject(old.into());
            engine::LOOK.set((self.dark, self.col().page));
            for v in self.tabs.iter().filter_map(|t| t.view.as_ref()) {
                v.scheme();
            }
            crate::frame_mode(self.hwnd, self.dark, self.col().bar);
            let theme = if self.dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
            let _ = SetWindowTheme(self.edit, theme, None);
            let _ = SetWindowTheme(self.find_edit, theme, None);
            let _ = InvalidateRect(Some(self.edit), None, true);
            let _ = InvalidateRect(Some(self.find_edit), None, true);
        }
    }
    /// Memori seluruh proses, dalam MB.
    fn mem_total(&self) -> u64 {
        self.mem.iter().map(|m| m.bytes).sum::<u64>() / 1_048_576
    }
    fn site_zoom(&self, url: &str) -> f64 {
        let h = host_of(url).to_ascii_lowercase();
        if h.is_empty() {
            1.0
        } else {
            self.zooms.get(&h).copied().unwrap_or(1.0).clamp(0.3, 4.0)
        }
    }
    fn apply_site_zoom(&mut self, i: usize) {
        let z = self.site_zoom(&self.tabs[i].url);
        self.tabs[i].zoom = z;
        if let Some(v) = &self.tabs[i].view {
            v.set_zoom(z);
        }
    }
    fn save_zooms(&mut self) {
        if !self.private {
            Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "zoom.json", &self.zooms);
        }
    }
    pub(super) fn mem_row_can_sleep(&self, i: usize) -> bool {
        let Some(row) = self.mem.get(i) else { return false };
        if row.hosts.is_empty() {
            return false;
        }
        self.tabs.iter().any(|t| {
            t.can_sleep(self.set.sleep_pinned) && {
                let h = host_of(&t.url).to_ascii_lowercase();
                !h.is_empty() && row.hosts.iter().any(|rh| rh == &h)
            }
        })
    }
    pub(super) fn mem_row_can_discard(&self, i: usize) -> bool {
        let Some(row) = self.mem.get(i) else { return false };
        if row.hosts.is_empty() {
            return false;
        }
        let split_pair = self.split_active().map(|(l, r, _)| (l, r));
        self.tabs.iter().enumerate().any(|(idx, t)| {
            idx != self.active
                && !split_pair.is_some_and(|(l, r)| idx == l || idx == r)
                && !t.shown
                && t.view.is_some()
                && t.downloads == 0
                && {
                    let h = host_of(&t.url).to_ascii_lowercase();
                    !h.is_empty() && row.hosts.iter().any(|rh| rh == &h)
                }
        })
    }
    /// Pemakaian memori terhadap batas, 0 sampai 1.
    fn heat(&self) -> f32 {
        let limit = if self.set.mem_limit == 0 { 800 } else { self.set.mem_limit };
        (self.mem_total() as f32 / limit as f32).clamp(0.0, 1.0)
    }
    fn sleepable(&self) -> usize {
        self.tabs.iter().filter(|t| t.can_sleep(self.set.sleep_pinned)).count()
    }
    /// Isi bar tab pada satu titik: 0 = bukan bar tab, 1 = kosong (untuk menggeser jendela),
    /// 2 = tombol perbesar, 3 = tombol lain.
    pub fn strip_at(&self, x: i32, y: i32) -> u8 {
        // Di layar penuh jendela tidak digeser atau diubah ukurannya; semua klik milik aplikasi.
        if self.full() || y >= self.s(if self.set.side_tabs { 48 } else { 40 }) {
            return 0;
        }
        match self.find(x, y) {
            None => 1,
            Some(Hit::Max) => 2,
            Some(_) => 3,
        }
    }
    fn set_edit_font(&self) {
        unsafe {
            SendMessageW(self.edit, WM_SETFONT, Some(WPARAM(self.fonts.bold.0 .0 as usize)), Some(LPARAM(1)));
            SendMessageW(self.find_edit, WM_SETFONT, Some(WPARAM(self.fonts.ui.0 .0 as usize)), Some(LPARAM(1)));
        }
    }
    fn index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
    fn cur(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }
    fn full(&self) -> bool {
        self.page_full || self.user_full
    }
    /// Toolbar disembunyikan: layar penuh tanpa intipan, atau sedang di sambutan.
    fn bar_hidden(&self) -> bool {
        self.intro.is_some() || self.full() && !self.peek
    }
    pub(super) fn find_bar_visible(&self) -> bool {
        !self.bar_hidden() && self.find_open && self.tabs[self.active].page == Page::Web
    }
    pub(super) fn list_filter_visible(&self) -> bool {
        !self.bar_hidden() && matches!(self.tabs[self.active].page, Page::History | Page::Bookmarks | Page::Downloads) && self.split_active().is_none()
    }
    fn chrome_h(&self) -> i32 {
        if self.bar_hidden() {
            0
        } else {
            self.s(88) - self.lift()
                + if self.set.bookmark_bar && !self.marks.is_empty() { self.s(32) } else { 0 }
                + if self.news.is_some() || self.shield_news { self.s(NOTICE) } else { 0 }
                + if self.find_bar_visible() { self.s(42) } else { 0 }
        }
    }

    /// Pasangan tab Split View yang sedang aktif: (indeks kiri, indeks kanan, rasio kiri).
    pub(super) fn split_active(&self) -> Option<(usize, usize, f32)> {
        let (lid, rid, ratio) = self.split?;
        if lid == rid {
            return None;
        }
        let (li, ri) = (self.index(lid)?, self.index(rid)?);
        (self.active == li || self.active == ri).then_some((li, ri, ratio))
    }

    /// Bagi `area` menjadi (panel kiri, pembatas geser 6 px, panel kanan).
    pub(super) fn split_rects(&self, area: RECT) -> Option<(RECT, RECT, RECT)> {
        let (_, _, ratio) = self.split_active()?;
        let sw = self.s(6);
        let total = (area.right - area.left - sw).max(0);
        let lw = ((total as f32 * ratio).round() as i32).clamp(self.s(120).min(total / 2), (total - self.s(120)).max(total / 2));
        let left = RECT { right: area.left + lw, ..area };
        let div = RECT { left: left.right, right: left.right + sw, ..area };
        let right = RECT { left: div.right, ..area };
        Some((left, div, right))
    }

    /// Dengan tab vertikal, toolbar naik mengisi tempat bar tab.
    fn lift(&self) -> i32 {
        if self.set.side_tabs { self.s(40) } else { 0 }
    }
    /// Lebar bar tab samping. Di jendela sempit hanya ikonnya.
    fn side_w(&self, w: i32) -> i32 {
        match self.set.side_tabs && !self.bar_hidden() {
            false => 0,
            true if w < self.s(760) => self.s(60),
            true => self.s(224),
        }
    }

    /// Letak jendela dari pemakaian terakhir.
    pub fn saved_place(&mut self) -> Option<Place> {
        self.place = load(&self.dir, "jendela.json");
        self.place
    }
    fn save_place(&mut self) {
        let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        // Selama layar penuh, yang diingat adalah letak sebelumnya.
        match &self.windowed {
            Some((_, w)) => wp = *w,
            None if unsafe { GetWindowPlacement(self.hwnd, &mut wp) }.is_err() => return,
            None => {}
        }
        let show = SHOW_WINDOW_CMD(wp.showCmd as i32);
        let big = show == SW_SHOWMAXIMIZED || show == SW_SHOWMINIMIZED && wp.flags.contains(WPF_RESTORETOMAXIMIZED);
        let r = wp.rcNormalPosition;
        let p = Some(Place(r.left, r.top, r.right, r.bottom, big));
        if p != self.place && Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "jendela.json", &p) {
            self.place = p;
        }
    }

    // ---- tab ----

    fn add_tab(&mut self, url: &str, title: &str) -> usize {
        let internal = Page::is_internal(url);
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab {
            id,
            page: if internal { Page::from_url(url) } else { Page::Web },
            url: if internal { String::new() } else { url.into() },
            title: if internal { String::new() } else if title.is_empty() { host_of(url).into() } else { title.into() },
            icon: self.icons.get(host_of(url)).cloned(),
            view: None, creating: false, shown: false, err: None, loading: false, back: false, fwd: false,
            audio: false, muted: false, downloads: 0, seen: Instant::now(), pip: false, burn: None, pinned: false, group: 0, zoom: 1.0,
            media: Vec::new(),
        });
        self.session_dirty = true;
        self.tabs.len() - 1
    }

    fn activate_keep_focus(&mut self, i: usize) {
        let i = i.min(self.tabs.len() - 1);
        self.cur().seen = Instant::now();
        self.active = i;
        self.session_dirty = true;
        if let Some(g) = self.tabs[i].group.checked_sub(1).and_then(|idx| self.groups.get_mut(idx as usize)) {
            g.collapsed = false;
        }
        self.scroll = 0;
        self.typed = false;
        self.page_full = false;
        self.find_match = (0, 0);
        self.hide_suggest();
        self.cur().seen = Instant::now();
        self.entered_page();
        self.wake_visible_renderers();
        self.rebuild_list_rows();
    }

    fn activate(&mut self, i: usize) {
        self.activate_keep_focus(i);
        self.focus_content();
    }

    fn entered_page(&mut self) {
        match self.cur().page {
            Page::Web => self.ensure_view(self.active),
            Page::Memory => {
                if let Some(env) = &self.env {
                    engine::refresh_process_hosts(env);
                }
                self.mem = engine::memory_report(self.env.as_ref(), self.vpn.child_pid());
            }
            Page::History => self.rebuild_list_rows(),
            Page::Bookmarks => {
                if !self.icons_all_loaded {
                    self.load_icons(usize::MAX);
                }
                self.rebuild_list_rows();
            }
            _ => {}
        }
        if let Some((li, ri, _)) = self.split_active() {
            let other = if self.active == li { ri } else { li };
            if self.tabs[other].page == Page::Web {
                self.ensure_view(other);
            }
        }
    }

    fn focus_content(&mut self) {
        self.sync();
        match (self.cur().page, &self.tabs[self.active].view) {
            (Page::Web, Some(v)) => v.focus(),
            (Page::Home, _) => self.focus_url(),
            _ => unsafe {
                let _ = SetFocus(Some(self.hwnd));
            },
        }
    }

    fn focus_url(&mut self) {
        unsafe {
            let _ = SetFocus(Some(self.edit));
            SendMessageW(self.edit, 0x00B1 /* EM_SETSEL */, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }

    fn ensure_view(&mut self, i: usize) {
        if self.tabs[i].view.is_some() || self.tabs[i].creating {
            return;
        }
        self.tabs[i].creating = true;
        self.tabs[i].loading = true;
        if let Some(env) = &self.env {
            if let Err(e) = engine::create_view(env, self.hwnd, self.tabs[i].id, self.private || self.tabs[i].burn.is_some()) {
                self.view_failed(i, &e);
            }
        } else if !self.env_creating {
            self.env_creating = true;
            if let Err(e) = engine::create_env(&self.dir, &self.dns_url(), self.set.ram_cache, self.set.proc_limit, self.set.gpu_mode, self.vpn.proxy_port()) {
                self.env_failed(&e);
            }
        }
    }

    /// Tutup mesin web lalu nyalakan lagi, supaya pilihan DNS, cache RAM, batas proses, atau GPU dipakai. Tab lain dimuat saat dibuka.
    fn restart_engine(&mut self) {
        if self.dl_running() {
            self.modals.push(Modal::Msg(tr("Tunggu unduhan selesai dulu, lalu coba lagi.").into()));
            return;
        }
        for t in &mut self.tabs {
            t.view = None;
            t.creating = false;
            t.shown = false;
            t.loading = false;
            t.audio = false;
        }
        self.ext_pop = None;
        self.ext_synced = false;
        self.page_full = false;
        self.env = None;
        self.env_creating = true;
        self.ram_cache_changed = false;
        if let Err(e) = engine::create_env(&self.dir, &self.dns_url(), self.set.ram_cache, self.set.proc_limit, self.set.gpu_mode, self.vpn.proxy_port()) {
            self.env_failed(&e);
        }
    }

    // ---- pembaruan ----

    /// Cek ringan di latar belakang apakah ada pembaruan daftar filter Velora Shield (tiap 12 jam).
    fn ask_shield_update(&mut self) {
        let due = self.shield_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(12 * 3600));
        if self.private || !self.set.adblock || !due || self.shield_rx.is_some() || self.shield_check_rx.is_some() {
            return;
        }
        self.shield_checked = Some(Instant::now());
        let (tx, rx) = std::sync::mpsc::channel();
        self.shield_check_rx = Some(rx);
        let dir = self.dir.clone();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let has_upd = store::check_shield_update(&dir);
            let _ = tx.send(has_upd);
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_UPDATE, WPARAM(0), LPARAM(0)) };
        });
    }

    /// Unduh & perbarui daftar filter komunitas Velora Shield (~1–2 MB) di latar belakang.
    pub(super) fn start_shield_update(&mut self) {
        if self.shield_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.shield_rx = Some(rx);
        let dir = self.dir.clone();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let res = store::update_shield_list(&dir);
            let _ = tx.send(res);
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_UPDATE, WPARAM(0), LPARAM(0)) };
        });
    }

    fn poll_shield_update(&mut self) {
        if let Some(set) = self.shield_load_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.shield_load_rx = None;
            let has = !set.is_empty();
            engine::set_community_block(set);
            if has && self.set.adblock {
                for v in self.tabs.iter().filter_map(|t| t.view.as_ref()) {
                    v.attach_community_filter();
                }
            }
        }
        if let Some(has_upd) = self.shield_check_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.shield_check_rx = None;
            if has_upd && self.set.adblock {
                self.shield_news = true;
            }
        }
        if let Some((gen, orig_q, items)) = self.sugg_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.sugg_rx = None;
            if gen == self.sugg_gen && self.typed && self.edit_text() == orig_q && !items.is_empty() {
                for term in items {
                    if !self.sugg.iter().any(|b| b.title.eq_ignore_ascii_case(&term)) {
                        self.sugg.push(Bookmark { url: format!("velora-search:{term}"), title: term });
                    }
                    if self.sugg.len() >= 8 {
                        break;
                    }
                }
                self.show_suggest();
            }
        }
        let Some(res) = self.shield_rx.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return;
        };
        self.shield_rx = None;
        match res {
            Ok((count, set)) => {
                self.shield_news = false;
                engine::set_community_block(set);
                if self.set.adblock {
                    for v in self.tabs.iter().filter_map(|t| t.view.as_ref()) {
                        v.attach_community_filter();
                    }
                }
                self.modals.push(Modal::Msg(trf("Velora Shield diperbarui ({} domain aktif).", &[&count])));
            }
            Err(e) => {
                self.modals.push(Modal::Msg(trf("Gagal memperbarui daftar filter: {}", &[&e])));
            }
        }
    }

    /// Bersihkan cache disk & cache GPU tanpa keluar dari akun yang sedang login.
    pub(super) fn clear_cache(&mut self) {
        if let Some(v) = self.tabs.iter().find_map(|t| t.view.as_ref()) {
            v.clear_cache_only();
        } else {
            store::clear_offline_cache(&self.dir);
        }
        engine::trim_process();
        let any_av = self.tabs.iter().any(|t| t.audio || t.pip);
        let trim_gpu = self.set.gpu_mode == 0 && !self.visible_needs_gpu();
        self.trim_background_renderers(false, !any_av, trim_gpu);
        self.modals.push(Modal::Msg(tr("Cache dibersihkan. Semua akun tetap login.").into()));
    }

    /// Jalankan pekerjaan pembaruan di thread lain; hasilnya datang lewat WM_UPDATE.
    fn update_job(&mut self, f: impl FnOnce() -> Option<update::Msg> + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.upd = Some(rx);
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            if let Some(m) = f() {
                let _ = tx.send(m);
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_UPDATE, WPARAM(0), LPARAM(0)) };
            }
        });
    }

    /// Tanya versi baru sesaat setelah dibuka, lalu tiap enam jam.
    fn ask_update(&mut self) {
        let due = self.asked.is_none_or(|t| t.elapsed() > Duration::from_secs(6 * 3600));
        // Versi Store diperbarui oleh Microsoft Store.
        if self.private || !self.set.updates || !due || self.fetching || crate::store::package().is_some() {
            return;
        }
        self.asked = Some(Instant::now());
        if let Some((api, trusted)) = update::source() {
            self.update_job(move || update::check(&api, &trusted).map(update::Msg::News));
        }
    }

    fn upgrade(&mut self) {
        let (Some(n), false) = (self.news.clone(), self.fetching) else { return };
        if self.dl_running() {
            self.modals.push(Modal::Msg(tr("Tunggu unduhan selesai dulu, lalu coba lagi.").into()));
            return;
        }
        self.fetching = true;
        let dir = self.dir.join("pembaruan");
        self.update_job(move || {
            Some(match update::fetch(&n, &dir) {
                Ok((f, sha)) => update::Msg::Ready(f, sha),
                Err(e) => update::Msg::Failed(e),
            })
        });
    }

    fn update_msg(&mut self) {
        let Some(m) = self.upd.as_ref().and_then(|r| r.try_recv().ok()) else { return };
        let fail = |e: String| Modal::Msg(format!("{}\n\n{e}", tr("Pembaruan gagal. Coba lagi nanti.")));
        match m {
            update::Msg::News(n) => self.news = Some(n),
            update::Msg::Ready(setup, sha) => {
                // Installer menunggu Madify tertutup, mengganti exe ini, lalu membukanya lagi.
                self.fetching = false;
                let r = std::env::current_exe()
                    .map_err(|e| e.to_string())
                    .and_then(|e| update::launch_verified(&setup, &sha, &e));
                match r {
                    Ok(()) => self.handle(Ev::ForceQuit),
                    Err(e) => self.modals.push(fail(e)),
                }
            }
            update::Msg::Failed(e) => {
                self.fetching = false;
                self.modals.push(fail(e));
            }
        }
    }

    fn view_failed(&mut self, i: usize, e: &windows::core::Error) {
        self.tabs[i].creating = false;
        self.tabs[i].loading = false;
        self.modals.push(Modal::Msg(format!("{}\n\n{e}", tr("Halaman tidak bisa dibuka."))));
    }

    fn env_failed(&mut self, e: &windows::core::Error) {
        self.env_creating = false;
        for t in &mut self.tabs {
            t.creating = false;
            t.loading = false;
        }
        self.modals.push(Modal::Msg(format!(
            "{}\n\n{e}",
            tr("Mesin web (WebView2 Runtime) tidak bisa dijalankan. Pastikan sudah terpasang dan disk tidak penuh.")
        )));
    }

    fn open_new(&mut self, url: &str) {
        self.open_with(url, None);
    }

    fn open_with(&mut self, url: &str, burn: Option<Instant>) {
        let mut clean = if self.set.strip_tracking { store::strip_tracking_url(url) } else { url.to_string() };
        if self.set.https_only {
            clean = store::upgrade_https(&clean);
        }
        let i = self.add_tab(&clean, "");
        self.tabs[i].burn = burn;
        let id = self.tabs[i].id;
        // Tab baru di kanan tab aktif, tetapi tidak pernah menyisip di antara tab pin.
        let t = self.tabs.remove(i);
        self.session_dirty = true;
        let at = insert_new_tab_at(self.active, self.tabs.iter().map(|tab| tab.pinned));
        self.tabs.insert(at.min(self.tabs.len()), t);
        self.reorder();
        self.activate(self.index(id).unwrap_or(0));
    }

    fn navigate(&mut self, url: &str) {
        self.typed = false;
        self.hide_suggest();
        self.scroll = 0;
        self.session_dirty = true;
        let mut url_owned = if self.set.strip_tracking { store::strip_tracking_url(url) } else { url.to_string() };
        if self.set.https_only {
            url_owned = store::upgrade_https(&url_owned);
        }
        let url = url_owned.as_str();
        if Page::is_internal(url) {
            self.cur().page = Page::from_url(url);
            self.entered_page();
        } else {
            let icon = self.icons.get(host_of(url)).cloned();
            let t = self.cur();
            t.page = Page::Web;
            t.url = url.into();
            t.title = host_of(url).into();
            t.icon = icon;
            t.loading = true;
            t.err = None;
            match &t.view {
                Some(v) => {
                    if !v.go(url) {
                        t.loading = false;
                        self.modals.push(Modal::Msg(format!("{}\n{url}", tr("Alamat tidak valid:"))));
                    }
                }
                None => self.ensure_view(self.active),
            }
        }
        self.focus_content();
    }

    fn open_page(&mut self, p: Page) {
        if p == Page::Settings {
            self.google_ready = crate::google::config(&self.dir).is_some();
        }
        let url = p.info().map_or("velora://home", |x| x.1);
        if let Some(i) = self.tabs.iter().position(|t| t.page == p) {
            self.activate(i);
        } else if self.cur().page == Page::Home && self.cur().view.is_none() && self.cur().burn.is_none() {
            self.navigate(url);
        } else {
            self.open_new(url);
        }
    }

    fn close(&mut self, i: usize, force: bool) {
        if !force && self.tabs[i].downloads > 0 {
            self.modals.push(Modal::ConfirmClose(self.tabs[i].id));
            return;
        }
        if self.tabs.len() == 1 {
            self.quit();
            return;
        }
        let cid = self.tabs[i].id;
        if self.split.is_some_and(|(l, r, _)| l == cid || r == cid) {
            self.split = None;
        }
        let t = self.tabs.remove(i);
        self.session_dirty = true;
        if t.page == Page::Web && t.burn.is_none() {
            self.closed.push((t.url.clone(), t.title.clone()));
            if self.closed.len() > 25 {
                self.closed.remove(0);
            }
        }
        drop(t);
        if i == self.active {
            self.active = i.min(self.tabs.len() - 1);
            self.activate(self.active);
        } else if i < self.active {
            self.active -= 1;
        }
    }

    fn maybe_auto_clean_cache(&self) {
        if !self.private && self.set.auto_clean_cache {
            if let Some(v) = self.tabs.iter().find_map(|t| t.view.as_ref()) {
                v.clear_cache_only();
            }
            store::clear_offline_cache(&self.dir);
        }
    }

    fn close_duplicate_tabs(&mut self) {
        let norm = |u: &str| u.trim().trim_end_matches('/').to_ascii_lowercase();
        let mut seen = std::collections::HashSet::new();
        // Prioritaskan tab aktif & tab Pin agar tidak pernah ikut tertutup.
        let active_id = self.tabs[self.active].id;
        for t in &self.tabs {
            if t.page == Page::Web && !t.url.is_empty() && (t.id == active_id || t.pinned || t.downloads > 0) {
                seen.insert(norm(&t.url));
            }
        }
        let before = self.tabs.len();
        self.tabs.retain(|t| {
            if t.page != Page::Web || t.url.is_empty() || t.id == active_id || t.pinned || t.downloads > 0 {
                return true;
            }
            seen.insert(norm(&t.url))
        });
        let removed = before.saturating_sub(self.tabs.len());
        self.active = self.index(active_id).unwrap_or(0);
        if self.split.is_some_and(|(l, r, _)| self.index(l).is_none() || self.index(r).is_none()) {
            self.split = None;
        }
        if removed > 0 {
            self.session_dirty = true;
            self.trim_due = Some(Instant::now() + Duration::from_secs(2));
            self.modals.push(Modal::Msg(trf("{} tab duplikat ditutup.", &[&removed])));
        } else {
            self.modals.push(Modal::Msg(tr("Tidak ada tab duplikat.").into()));
        }
    }

    fn quit(&mut self) {
        if self.tabs.iter().any(|t| t.downloads > 0) {
            self.modals.push(Modal::ConfirmQuit);
        } else {
            self.vpn.stop();
            self.maybe_auto_clean_cache();
            self.flush_history_sync();
            self.session_dirty = true;
            self.save_all();
            self.modals.push(Modal::Destroy);
        }
    }

    // ---- penyimpanan ----

    fn store<T: serde::Serialize + ?Sized>(dir: &std::path::Path, warned: &mut bool, modals: &mut Vec<Modal>, name: &str, v: &T) -> bool {
        let ok = store::save(dir, name, v);
        if !ok && !*warned {
            *warned = true;
            modals.push(Modal::Msg(tr("Data Velora gagal disimpan. Periksa ruang kosong di disk.").into()));
        }
        ok
    }
    fn save_settings(&mut self) {
        if !self.private {
            let mut sealed = self.set.clone();
            sealed.vpn_proxy = store::seal_proxy(&sealed.vpn_proxy);
            Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "pengaturan.json", &sealed);
        }
    }
    fn save_marks(&mut self) {
        if !self.private {
            Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "bookmark.json", &self.marks);
        }
        self.rebuild_list_rows();
    }
    fn save_allowlist(&mut self) {
        engine::set_allowlist(&self.allowlist);
        if !self.private {
            Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "allowlist.json", &self.allowlist);
        }
    }
    fn save_perms(&mut self) {
        engine::set_site_perms(&self.perms);
        if !self.private {
            Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "permissions.json", &self.perms);
        }
    }
    fn save_dark_sites(&mut self) {
        if !self.private {
            Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "dark_sites.json", &self.dark_sites);
        }
    }
    fn save_custom_block(&mut self) {
        engine::set_custom_block(&self.custom_block);
        if !self.private {
            Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "custom_block.json", &self.custom_block);
        }
    }
    pub(super) fn sync_privacy(&self) {
        engine::PRIVACY.set((self.set.tracking_level, self.set.autofill, self.set.save_pass, self.set.status_bar));
        for v in self.tabs.iter().filter_map(|t| t.view.as_ref()) {
            v.apply_privacy();
        }
    }
    fn export_bookmarks_file(&mut self, path: PathBuf) {
        let html = crate::shell::bookmarks_to_html(&self.marks);
        match std::fs::write(&path, html) {
            Ok(()) => {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("bookmarks.html");
                self.modals.push(Modal::Msg(trf("Bookmark diekspor ke {}", &[&name])));
            }
            Err(_) => self.modals.push(Modal::Msg(tr("Gagal mengekspor bookmark.").into())),
        }
    }
    fn backup_profile_file(&mut self, path: PathBuf) {
        let snap = self.snapshot_session();
        let mut ws_list = self.workspaces.clone();
        if let Some(cur) = ws_list.get_mut(self.ws_active) {
            cur.session = snap;
        }
        let mut settings = self.set.clone();
        settings.vpn_proxy = store::redact_proxy(&settings.vpn_proxy);
        let backup = store::ProfileBackup {
            version: 1,
            settings,
            bookmarks: self.marks.clone(),
            workspaces: store::Workspaces { active: self.ws_active, list: ws_list },
            allowlist: self.allowlist.clone(),
            custom_block: self.custom_block.clone(),
            perms: self.perms.clone(),
            dark_sites: self.dark_sites.clone(),
            zooms: self.zooms.clone(),
        };
        let ok = serde_json::to_vec_pretty(&backup).ok().is_some_and(|raw| std::fs::write(&path, raw).is_ok());
        if ok {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("velora-backup.json");
            self.modals.push(Modal::Msg(trf("Profil dicadangkan ke {}", &[&name])));
        } else {
            self.modals.push(Modal::Msg(tr("Gagal mencadangkan profil.").into()));
        }
    }
    fn restore_profile_file(&mut self, path: PathBuf) {
        let Some(b) = std::fs::read(&path).ok().and_then(|raw| serde_json::from_slice::<store::ProfileBackup>(&raw).ok()) else {
            self.modals.push(Modal::Msg(tr("Berkas cadangan tidak valid atau rusak.").into()));
            return;
        };
        self.set = b.settings;
        self.set.vpn_proxy = store::unseal_proxy(&self.set.vpn_proxy);
        self.set.sleep_secs = self.set.sleep_secs.clamp(5, 3600);
        self.set.burn_min = self.set.burn_min.clamp(1, 240);
        self.set.engine = self.set.engine.min(ENGINES.len() - 1);
        lang::set(self.set.lang);
        engine::ADBLOCK.set(self.set.adblock);
        engine::DL_CONNS.set(self.set.dl_conns);
        crate::idm::set_speed_limit_kb(self.set.dl_limit_kb);
        self.marks = b.bookmarks;
        self.allowlist = b.allowlist;
        self.custom_block = b.custom_block;
        self.perms = b.perms;
        self.dark_sites = b.dark_sites;
        self.zooms = b.zooms;
        if !b.workspaces.list.is_empty() {
            self.workspaces = b.workspaces.list;
            self.ws_active = b.workspaces.active.min(self.workspaces.len() - 1);
            // Lepas seluruh WebView2 ruang kerja lama agar sesi hasil restore tidak tertimpa tab lama.
            self.split = None;
            self.close_find();
            self.closed.clear();
            self.tabs.clear();
            self.groups.clear();
            let next = self.workspaces[self.ws_active].session.clone();
            for t in &next.tabs {
                let i = self.add_tab(&t.url, &t.title);
                self.tabs[i].pinned = t.pinned;
                self.tabs[i].group = t.group;
            }
            self.groups = next.groups;
            if self.tabs.is_empty() {
                self.add_tab("velora://home", "");
            }
            self.active = next.active.min(self.tabs.len() - 1);
            self.reorder();
            self.activate(self.active);
            engine::trim_process();
            self.trim_due = Some(Instant::now() + Duration::from_secs(1));
        }
        self.save_settings();
        self.save_marks();
        self.save_allowlist();
        self.save_custom_block();
        self.save_perms();
        self.save_dark_sites();
        self.save_zooms();
        self.apply_mode();
        self.sync_privacy();
        self.session_dirty = true;
        self.save_all();
        self.modals.push(Modal::Msg(tr("Profil berhasil dipulihkan.").into()));
    }
    pub(super) fn answer_perm(&mut self, allow: bool) {
        let Some(mut p) = self.pending_perm.take() else { return };
        p.complete(Some(allow));
        let host = p.host.to_ascii_lowercase();
        let kind = p.kind.clone();
        if let Some(ex) = self.perms.iter_mut().find(|x| x.host.eq_ignore_ascii_case(&host) && x.kind == kind) {
            ex.allow = allow;
        } else {
            self.perms.push(store::SitePerm { host, kind, allow });
        }
        self.save_perms();
    }
    fn toggle_dark_site(&mut self, host: String) {
        let host = host.trim().to_ascii_lowercase();
        if host.is_empty() {
            return;
        }
        let now_on = if let Some(pos) = self.dark_sites.iter().position(|h| h.eq_ignore_ascii_case(&host)) {
            self.dark_sites.remove(pos);
            false
        } else {
            self.dark_sites.push(host.clone());
            true
        };
        self.save_dark_sites();
        for t in &self.tabs {
            if t.page == Page::Web && host_of(&t.url).eq_ignore_ascii_case(&host) {
                if let Some(v) = &t.view {
                    v.set_force_dark(now_on);
                }
            }
        }
    }
    fn set_find_edit(&self, s: &str) {
        SETTING_TEXT.set(true);
        let _ = unsafe { SetWindowTextW(self.find_edit, &HSTRING::from(s)) };
        SETTING_TEXT.set(false);
    }
    fn focus_find_edit(&self) {
        unsafe {
            let _ = SetFocus(Some(self.find_edit));
            SendMessageW(self.find_edit, 0x00B1, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }
    pub(super) fn rebuild_list_rows(&mut self) {
        self.list_rows.clear();
        let q = self.list_filter.trim().to_lowercase();
        match self.tabs[self.active].page {
            Page::History => {
                let n = self.history.len();
                for i in 0..n {
                    let v = &self.history[n - 1 - i];
                    if q.is_empty() || v.title.to_lowercase().contains(&q) || v.url.to_lowercase().contains(&q) {
                        self.list_rows.push(i);
                    }
                }
            }
            Page::Bookmarks => {
                for (i, b) in self.marks.iter().enumerate() {
                    if q.is_empty() || b.title.to_lowercase().contains(&q) || b.url.to_lowercase().contains(&q) {
                        self.list_rows.push(i);
                    }
                }
            }
            _ => {}
        }
    }
    pub(super) fn list_index(&self, shown: usize) -> Option<usize> {
        match self.tabs[self.active].page {
            Page::History | Page::Bookmarks => self.list_rows.get(shown).copied(),
            Page::Memory => (shown < self.mem.len()).then_some(shown),
            _ => None,
        }
    }
    fn trigger_find(&mut self) {
        let term = self.find_term.clone();
        let case = self.find_case;
        let id = self.tabs[self.active].id;
        if let Some(v) = &self.tabs[self.active].view {
            v.find_start(id, &term, case);
        }
    }
    fn close_find(&mut self) {
        if self.find_bar_visible() {
            self.find_open = false;
            self.find_match = (0, 0);
            if let Some(v) = &self.tabs[self.active].view {
                v.find_stop();
            }
            self.focus_content();
        } else if self.list_filter_visible() && !self.list_filter.is_empty() {
            self.list_filter.clear();
            self.set_find_edit("");
            self.scroll = 0;
            self.rebuild_list_rows();
        }
    }
    fn toggle_allow_host(&mut self, host: String) {
        let host = host.trim().to_ascii_lowercase();
        if host.is_empty() {
            return;
        }
        if let Some(pos) = self.allowlist.iter().position(|h| h.eq_ignore_ascii_case(&host)) {
            self.allowlist.remove(pos);
        } else {
            self.allowlist.push(host.clone());
        }
        self.save_allowlist();
        let global = self.set.adblock;
        for t in &self.tabs {
            if t.page == Page::Web && host_of(&t.url).eq_ignore_ascii_case(&host) {
                if let Some(v) = &t.view {
                    v.set_adblock(global && !engine::is_host_allowed(&host));
                }
            }
        }
        if self.cur().page == Page::Web && host_of(&self.cur().url).eq_ignore_ascii_case(&host) {
            if let Some(v) = &self.cur().view {
                v.reload();
            }
        }
    }
    /// Tata ulang tab: yang disematkan ke kiri, lalu dikelompokkan per warna grup, sisanya mengikuti.
    /// Buang grup kosong dan beri nomor ulang id-nya sesuai urutan kemunculan.
    fn regroup(&mut self) {
        let mut map = [0u8; 256];
        let mut newg: Vec<store::Group> = Vec::new();
        for t in &self.tabs {
            let g = t.group as usize;
            if g != 0 && map[g] == 0 {
                if let Some(info) = self.groups.get(g - 1) {
                    newg.push(info.clone());
                    map[g] = newg.len() as u8;
                }
            }
        }
        for t in &mut self.tabs {
            if t.group != 0 {
                t.group = map[t.group as usize];
            }
        }
        self.groups = newg;
    }

    fn reorder(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        self.regroup();
        let Some(aid) = self.tabs.get(self.active).map(|t| t.id) else {
            return;
        };
        let mut order: Vec<usize> = (0..self.tabs.len()).collect();
        order.sort_by_key(|&i| (!self.tabs[i].pinned, self.tabs[i].group));
        if order.iter().enumerate().all(|(n, &i)| n == i) {
            return;
        }
        let mut old: Vec<Option<Tab>> = self.tabs.drain(..).map(Some).collect();
        self.tabs = order.into_iter().filter_map(|i| old.get_mut(i).and_then(Option::take)).collect();
        self.active = self.index(aid).unwrap_or(0);
    }

    fn snapshot_session(&self) -> Session {
        // Tab Bara tidak pernah ditulis ke disk.
        Session {
            tabs: self
                .tabs
                .iter()
                .filter(|t| t.burn.is_none())
                .map(|t| store::SavedTab {
                    url: t.page.info().map_or(t.url.clone(), |p| p.1.into()),
                    title: t.title.clone(),
                    pinned: t.pinned,
                    group: t.group,
                })
                .collect(),
            active: self.tabs[..self.active.min(self.tabs.len())].iter().filter(|t| t.burn.is_none()).count(),
            groups: self.groups.clone(),
        }
    }

    pub(super) fn switch_workspace(&mut self, target: usize) {
        if self.private || target == self.ws_active || target >= self.workspaces.len() {
            return;
        }
        let snap = self.snapshot_session();
        if let Some(cur) = self.workspaces.get_mut(self.ws_active) {
            cur.session = snap;
        }
        // Lepas seluruh WebView2 ruang kerja lama agar konsumsi RAM ruang kerja non-aktif = 0 MB.
        self.split = None;
        self.close_find();
        self.closed.clear();
        self.tabs.clear();
        self.groups.clear();
        self.ws_active = target;
        let next = self.workspaces[target].session.clone();
        for t in &next.tabs {
            let i = self.add_tab(&t.url, &t.title);
            self.tabs[i].pinned = t.pinned;
            self.tabs[i].group = t.group;
        }
        self.groups = next.groups;
        if self.tabs.is_empty() {
            self.add_tab("velora://home", "");
        }
        self.active = next.active.min(self.tabs.len() - 1);
        self.reorder();
        self.activate(self.active);
        engine::trim_process();
        self.trim_due = Some(Instant::now() + Duration::from_secs(1));
        self.session_dirty = true;
        self.save_all();
    }

    pub(super) fn add_workspace(&mut self, name: String) {
        let name = name.trim().to_string();
        if self.private || name.is_empty() {
            return;
        }
        let color = (self.workspaces.len() % 6) as u8;
        self.workspaces.push(store::Workspace { name, color, session: Session::default() });
        let idx = self.workspaces.len() - 1;
        self.switch_workspace(idx);
    }

    pub(super) fn rename_workspace(&mut self, idx: usize, name: String) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        if let Some(ws) = self.workspaces.get_mut(idx) {
            ws.name = name;
            self.session_dirty = true;
            self.save_all();
        }
    }

    fn delete_workspace(&mut self, idx: usize) {
        if self.private || self.workspaces.len() <= 1 || idx >= self.workspaces.len() {
            return;
        }
        if idx == self.ws_active {
            let next = if idx > 0 { idx - 1 } else { 1 };
            self.switch_workspace(next);
            self.workspaces.remove(idx);
            if self.ws_active > idx {
                self.ws_active -= 1;
            }
        } else {
            self.workspaces.remove(idx);
            if self.ws_active > idx {
                self.ws_active -= 1;
            }
        }
        self.session_dirty = true;
        self.save_all();
    }

    fn move_tab_to_workspace(&mut self, tab_id: u64, ws_idx: usize) {
        if self.private || ws_idx == self.ws_active || ws_idx >= self.workspaces.len() {
            return;
        }
        let Some(i) = self.index(tab_id) else { return };
        let t = &self.tabs[i];
        let saved = store::SavedTab {
            url: t.page.info().map_or(t.url.clone(), |p| p.1.into()),
            title: t.title.clone(),
            pinned: t.pinned,
            group: 0,
        };
        self.workspaces[ws_idx].session.tabs.push(saved);
        if self.tabs.len() == 1 {
            self.add_tab("velora://home", "");
        }
        self.close(i, true);
        self.session_dirty = true;
        self.save_all();
    }

    /// Simpan `riwayat.json` secara sinkron (hanya saat aplikasi benar-benar keluar).
    fn flush_history_sync(&mut self) {
        if !self.private && self.history_dirty {
            self.history_dirty =
                !Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "riwayat.json", &self.history);
            self.hist_saved_at = Some(Instant::now());
        }
    }

    fn save_all(&mut self) {
        if self.private {
            return;
        }
        self.save_place();
        // Debounce 30 detik & tulis `riwayat.json` (bisa 5.000 entri) di background thread agar UI thread tidak pernah tersendat.
        let hist_due = self.hist_saved_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(30));
        if self.history_dirty
            && hist_due
            && self
                .hist_saving
                .compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire)
                .is_ok()
        {
            self.history_dirty = false;
            self.hist_saved_at = Some(Instant::now());
            let dir = self.dir.clone();
            let hist = self.history.clone();
            let flag = self.hist_saving.clone();
            let hwnd = self.hwnd.0 as isize;
            std::thread::spawn(move || {
                if !store::save(&dir, "riwayat.json", &hist) {
                    let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_UPDATE, WPARAM(0), LPARAM(0)) };
                }
                flag.store(false, std::sync::atomic::Ordering::Release);
            });
        }
        if !self.session_dirty {
            return;
        }
        let mut ok = true;
        let s = self.snapshot_session();
        if let Some(ws) = self.workspaces.get_mut(self.ws_active) {
            ws.session = s.clone();
        }
        let raw = serde_json::to_string(&s).unwrap_or_default();
        if raw != self.saved_session {
            if Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "sesi.json", &s) {
                self.saved_session = raw;
            } else {
                ok = false;
            }
        }
        let ws_pack = store::Workspaces { active: self.ws_active, list: self.workspaces.clone() };
        let ws_raw = serde_json::to_string(&ws_pack).unwrap_or_default();
        if ws_raw != self.saved_ws {
            if Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "workspaces.json", &ws_pack) {
                self.saved_ws = ws_raw;
            } else {
                ok = false;
            }
        }
        self.session_dirty = !ok;
    }

    fn load_icons(&mut self, limit: usize) {
        if self.private {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        let mut loaded = 0usize;
        for b in &self.marks {
            if loaded >= limit {
                self.icons_all_loaded = false;
                return;
            }
            let h = host_of(&b.url);
            if h.is_empty() || !seen.insert(h.to_string()) {
                continue;
            }
            loaded += 1;
            if !self.icons.contains_key(h) {
                if let Some(img) = Image::from_file(&store::icon_file(&self.dir, h)) {
                    let key = h.to_string();
                    self.icons.insert(key.clone(), Rc::new(img));
                    self.icon_order.push_back(key);
                }
            }
        }
        self.icons_all_loaded = true;
    }

    fn visit(&mut self, i: usize) {
        let t = &self.tabs[i];
        if self.private || t.burn.is_some() || !t.url.starts_with("http") {
            return;
        }
        if self.history.last().is_some_and(|v| v.url == t.url) {
            return;
        }
        self.history.push(Visit { url: t.url.clone(), title: t.title.clone(), time: now() });
        if self.history.len() > HISTORY_MAX {
            let n = self.history.len() - HISTORY_MAX;
            self.history.drain(..n);
        }
        self.history_dirty = true;
    }

    // ---- kejadian ----

    fn handle(&mut self, ev: Ev) {
        let mut paint = true;
        let skip_sync = matches!(ev, Ev::Anim | Ev::PopMove(..) | Ev::DlTick);
        match ev {
            Ev::EnvReady(Ok(env)) => {
                self.env_creating = false;
                self.env = Some(env);
                for i in 0..self.tabs.len() {
                    if std::mem::take(&mut self.tabs[i].creating) {
                        self.ensure_view(i);
                    }
                }
            }
            Ev::EnvReady(Err(e)) => self.env_failed(&e),
            Ev::ViewReady(id, r) => self.view_ready(id, r),
            Ev::EngineDied => {
                if self.env.take().is_some() {
                    self.ext_pop = None;
                    self.ext_synced = false;
                    for t in &mut self.tabs {
                        t.view = None;
                        t.creating = false;
                        t.shown = false;
                        t.loading = false;
                        t.downloads = 0;
                        t.audio = false;
                    }
                    self.page_full = false;
                    let again = self.last_death.is_some_and(|d| d.elapsed() < Duration::from_secs(20));
                    self.last_death = Some(Instant::now());
                    if again {
                        self.cur().page = Page::Home;
                        self.modals.push(Modal::Msg(tr("Mesin web berhenti berulang kali. Tab dikembalikan ke home page.").into()));
                    } else {
                        self.entered_page();
                    }
                }
            }
            Ev::TabCrashed(id) => {
                if let Some(i) = self.index(id) {
                    let is_visible = i == self.active
                        || self.split_active().is_some_and(|(l, r, _)| i == l || i == r);
                    self.tabs[i].loading = false;
                    self.tabs[i].shown = false;
                    self.tabs[i].view = None;
                    self.tabs[i].creating = false;
                    if is_visible && self.tabs[i].page == Page::Web {
                        // Bangun ulang WebView2 baru untuk tab aktif yang renderer-nya crash agar tidak blank putih.
                        self.ensure_view(i);
                    }
                }
            }
            Ev::Title(id, t) => {
                if let Some(i) = self.index(id) {
                    let url = self.tabs[i].url.clone();
                    let burn = self.tabs[i].burn.is_some();
                    if let Some(v) = self.history.iter_mut().rev().take(20).find(|v| !burn && v.url == url) {
                        v.title = t.clone();
                        self.history_dirty = true;
                    }
                    if self.tabs[i].title != t {
                        self.tabs[i].title = t;
                        self.session_dirty = true;
                    }
                }
            }
            Ev::Source(id, url, new_doc) => {
                if let Some(i) = self.index(id) {
                    let host_changed = host_of(&url) != host_of(&self.tabs[i].url);
                    let url_changed = url != self.tabs[i].url;
                    if host_changed {
                        self.tabs[i].icon = self.icons.get(host_of(&url)).cloned();
                    }
                    if new_doc && url_changed {
                        self.tabs[i].media.clear();
                    }
                    if url_changed {
                        self.session_dirty = true;
                    }
                    self.tabs[i].url = url;
                    if host_changed {
                        self.apply_site_zoom(i);
                    }
                    if !new_doc {
                        self.visit(i);
                    }
                }
            }
            Ev::Loading(id) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].loading = true;
                    self.tabs[i].err = None;
                    self.tabs[i].pip = false;
                }
            }
            Ev::Loaded(engine::POP_ID, ..) => self.ext_loaded(),
            Ev::Loaded(id, ok, code) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].loading = false;
                    self.tabs[i].err = if ok { None } else { engine::why_failed(code).map(|(t, d)| (tr(t), tr(d))) };
                    if ok {
                        self.visit(i);
                        let host = host_of(&self.tabs[i].url).to_ascii_lowercase();
                        let dark_site = !host.is_empty() && store::is_allowed(&host, &self.dark_sites);
                        let is_yt = crate::idm::is_ytdlp_page(&self.tabs[i].url).is_some();
                        if let Some(v) = &self.tabs[i].view {
                            if dark_site {
                                v.set_force_dark(true);
                            }
                            if !is_yt {
                                v.scan_media(id);
                            }
                        }
                    }
                }
            }
            Ev::Nav(id, b, f) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].back = b;
                    self.tabs[i].fwd = f;
                }
            }
            Ev::Favicon(id, img, bytes) => {
                if let Some(i) = self.index(id) {
                    let host = host_of(&self.tabs[i].url).to_string();
                    let img = img.map(Rc::new);
                    if let Some(m) = &img {
                        if !self.icons.contains_key(&host) {
                            while self.icons.len() >= 96 {
                                if let Some(old) = self.icon_order.pop_front() {
                                    self.icons.remove(&old);
                                } else {
                                    break;
                                }
                            }
                            self.icon_order.push_back(host.clone());
                        }
                        self.icons.insert(host.clone(), m.clone());
                    }
                    // Simpan logo situs agar bookmark tetap berlogo setelah Velora dibuka ulang.
                    if !self.private && !bytes.is_empty() && bytes.len() <= 65_536 {
                        if self.marks.iter().any(|b| host_of(&b.url) == host) {
                            let _ = std::fs::write(store::icon_file(&self.dir, &host), &bytes);
                        }
                        if !self.fav_bytes.contains_key(&host) {
                            while self.fav_bytes.len() >= 24 {
                                if let Some(old) = self.fav_order.pop_front() {
                                    self.fav_bytes.remove(&old);
                                } else {
                                    break;
                                }
                            }
                            self.fav_order.push_back(host.clone());
                        }
                        self.fav_bytes.insert(host, bytes);
                    }
                    self.tabs[i].icon = img;
                }
            }
            Ev::Audio(id, on) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].audio = on;
                    self.tabs[i].seen = Instant::now();
                }
            }
            Ev::Download(id, d) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].downloads = (self.tabs[i].downloads + d).max(0);
                }
                self.dl_poll();
            }
            Ev::PageFullscreen(id, on) => {
                if self.tabs[self.active].id == id {
                    self.page_full = on;
                }
            }
            Ev::OpenTab(id, u) => {
                // Tolak skema internal/lokal bila berasal dari halaman web (`id != 0`).
                let low = u.trim().to_ascii_lowercase();
                let allowed = id == 0
                    || low.is_empty()
                    || low == "about:blank"
                    || low.starts_with("http://")
                    || low.starts_with("https://");
                if allowed {
                    // Tautan dari Tab Bara tetap di Tab Bara, dengan sisa waktu yang sama.
                    let burn = self.index(id).and_then(|i| self.tabs[i].burn);
                    self.open_with(&u, burn);
                }
            }
            Ev::CloseTab(engine::POP_ID) => self.ext_pop = None,
            Ev::CloseTab(id) => {
                if let Some(i) = self.index(id) {
                    self.close(i, false);
                }
            }
            Ev::ForceClose(id) => {
                if let Some(i) = self.index(id) {
                    self.close(i, true);
                }
            }
            Ev::CloseOthers(id) => {
                if let Some(i) = self.index(id) {
                    self.activate(i);
                    // Tab disematkan dan tab yang sedang mengunduh tidak ikut ditutup.
                    self.tabs.retain(|t| t.id == id || t.pinned || t.downloads > 0);
                    self.active = self.index(id).unwrap_or(0);
                    if self.split.is_some_and(|(l, r, _)| self.index(l).is_none() || self.index(r).is_none()) {
                        self.split = None;
                    }
                    self.session_dirty = true;
                }
            }
            Ev::Duplicate(id) => {
                if let Some(i) = self.index(id) {
                    let t = &self.tabs[i];
                    let u = t.page.info().map_or(t.url.clone(), |p| p.1.into());
                    let burn = t.burn;
                    self.open_with(&u, burn);
                }
            }
            Ev::Mute(id) => {
                if let Some(i) = self.index(id) {
                    let t = &mut self.tabs[i];
                    t.muted = !t.muted;
                    if let Some(v) = &t.view {
                        v.mute(t.muted);
                    }
                }
            }
            Ev::GroupMenu(id) => {
                if self.index(id).is_some() {
                    self.modals.push(Modal::GroupMenu(id));
                }
            }
            Ev::Pin(id) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].pinned = !self.tabs[i].pinned;
                    if self.tabs[i].pinned {
                        self.tabs[i].group = 0;
                    }
                    self.reorder();
                    self.session_dirty = true;
                    self.save_all();
                }
            }
            Ev::Group(id, g) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].group = if self.tabs[i].group == g { 0 } else { g };
                    if self.tabs[i].group != 0 {
                        self.tabs[i].pinned = false;
                    }
                    self.reorder();
                    self.session_dirty = true;
                    self.save_all();
                }
            }
            Ev::NewGroup(id) => {
                if let Some(i) = self.index(id) {
                    let color = (self.groups.len() % 6) as u8 + 1;
                    let name = trf("Grup {}", &[&(self.groups.len() + 1)]);
                    self.groups.push(store::Group { color, name, collapsed: false });
                    self.tabs[i].group = self.groups.len() as u8;
                    self.tabs[i].pinned = false;
                    self.reorder();
                    self.session_dirty = true;
                    self.save_all();
                }
            }
            Ev::Recolor(g, c) => {
                if let Some(info) = g.checked_sub(1).and_then(|idx| self.groups.get_mut(idx as usize)) {
                    info.color = c;
                    self.session_dirty = true;
                    self.save_all();
                }
            }
            Ev::Collapse(g) => {
                let Some(idx) = g.checked_sub(1).map(|i| i as usize) else { return };
                let collapsing = self.groups.get(idx).is_some_and(|i| !i.collapsed);
                if collapsing && self.tabs[self.active].group == g {
                    match (0..self.tabs.len()).find(|&j| self.tabs[j].group != g) {
                        Some(j) => self.activate(j),
                        None => return,
                    }
                }
                if let Some(info) = self.groups.get_mut(idx) {
                    info.collapsed = collapsing;
                    self.session_dirty = true;
                    self.save_all();
                }
            }
            Ev::RenameGroup(g) => self.open_rename(g),
            Ev::DelBookmark(i) => {
                if i < self.marks.len() {
                    self.marks.remove(i);
                    self.save_marks();
                    self.rebuild_list_rows();
                }
            }
            Ev::EditBookmark(i) => {
                if i < self.marks.len() {
                    self.modals.push(Modal::EditMark(i));
                }
            }
            Ev::DelHistory(i) => {
                let n = self.history.len();
                if i < n {
                    self.history.remove(n - 1 - i);
                    self.history_dirty = true;
                    self.rebuild_list_rows();
                    self.save_all();
                }
            }
            Ev::Wallpaper(w) => {
                self.set.wallpaper = w;
                self.wall_custom_ok = self.set.wallpaper.strip_prefix("file:").is_some_and(|n| store::wall_file(&self.dir, n).is_some());
                self.wall = None;
                self.save_settings();
            }
            Ev::PickedImage(p) => self.use_image(p),
            Ev::ClearHistory => {
                self.history.clear();
                self.history_dirty = true;
                self.closed.clear();
                self.scroll = 0;
                self.rebuild_list_rows();
                self.save_all();
            }
            Ev::OpenDl(i) => self.open_download(i),
            Ev::ClearData => match self.tabs.iter().filter(|t| t.burn.is_none()).find_map(|t| t.view.as_ref()) {
                Some(v) => {
                    v.clear_data();
                    self.modals.push(Modal::Msg(tr("Cookie, cache, dan data situs dihapus.").into()));
                }
                None => self.modals.push(Modal::Msg(tr("Buka satu situs dulu, lalu coba lagi. Mesin web sedang tidak menyala.").into())),
            },
            Ev::Cmd(c) => self.command(c),
            Ev::Go(t) => {
                let u = store::resolve(&t, self.set.engine);
                self.open_new(&u);
            }
            Ev::Size(min) => {
                let was_min = self.minimized;
                self.minimized = min;
                self.cur().seen = Instant::now();
                self.hide_suggest();
                if min && !was_min {
                    self.min_at = Some(Instant::now());
                    self.backbuf = None;
                    self.sidebuf = None;
                    self.partbuf = None;
                    *self.popbuf.borrow_mut() = None;
                    *self.suggbuf.borrow_mut() = None;
                    self.wall = None;
                    self.thumbs.clear();
                    self.own_thumb = None;
                    let mut any_av = false;
                    for t in &self.tabs {
                        if t.audio || t.pip {
                            any_av = true;
                        } else if let Some(v) = &t.view {
                            v.purge_memory(true);
                            v.set_low_memory(true);
                        }
                    }
                    engine::trim_process();
                    if let Some(pid) = self.vpn.child_pid() {
                        engine::trim_pid(pid);
                    }
                    self.trim_background_renderers(true, !any_av, self.set.gpu_mode == 0 && !any_av);
                    self.last_trim = Some(Instant::now());
                    self.trim_due = Some(Instant::now() + Duration::from_secs(2));
                } else if !min && was_min {
                    self.min_at = None;
                    if let Some(v) = &self.tabs[self.active].view {
                        v.set_low_memory(false);
                    }
                    if let Some((li, ri, _)) = self.split_active() {
                        for idx in [li, ri] {
                            if let Some(v) = &self.tabs[idx].view {
                                v.set_low_memory(false);
                            }
                        }
                    }
                    self.wake_visible_renderers();
                }
            }
            Ev::Moved => {
                self.hide_suggest();
                if let Some(v) = &self.cur().view {
                    v.moved();
                }
                paint = false;
            }
            Ev::Dpi(d) => {
                self.dpi = (d as i32).max(96);
                self.fonts = Fonts::new(self.dpi);
                self.set_edit_font();
            }
            Ev::Focus => {
                // Pengguna mungkin baru kembali dari pengaturan Windows.
                self.is_default = crate::shell::is_default();
                if self.cur().page == Page::Web && !self.minimized {
                    if let Some(v) = &self.cur().view {
                        v.focus();
                    }
                }
                paint = false;
            }
            Ev::Save => {
                self.session_dirty = true;
                self.save_all();
            }
            Ev::Tick => {
                self.ask_update();
                self.ask_shield_update();
                self.refresh_exts();
                paint = self.tick();
            }
            Ev::Update => {
                self.update_msg();
                self.poll_shield_update();
            }
            Ev::SceneReady => {
                if let Some((key, w, h, px)) = self.painting.take().and_then(|r| r.try_recv().ok()) {
                    let dc = unsafe { GetDC(Some(self.hwnd)) };
                    self.wall = Some((key, Surface::from_pixels(dc, &px, w, h)));
                    unsafe { ReleaseDC(Some(self.hwnd), dc) };
                }
            }
            Ev::MouseDown(x, y, b) => self.mouse_down(x, y, b),
            Ev::MouseUp(x, y) => self.mouse_up(x, y),
            Ev::MouseMove(x, y, left) => paint = self.mouse_move(x, y, left),
            Ev::MouseLeave => {
                paint = self.hover.take().is_some();
                self.hide_tab_tip();
            }
            Ev::Pip(id, on, off) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].pip = on;
                }
                if !on && !off {
                    self.modals.push(Modal::Msg(tr("Tidak ada video yang bisa dipindah di halaman ini. Putar videonya dulu, lalu coba lagi.").into()));
                }
            }
            Ev::Import(f) => self.import(&f),
            Ev::Ext(e) => self.ext_event(e),
            Ev::ExtMsg => self.ext_msg(),
            Ev::FindTyped => {
                let text = win_text(self.find_edit);
                if self.find_bar_visible() {
                    self.find_term = text;
                    self.trigger_find();
                } else if self.list_filter_visible() {
                    self.list_filter = text;
                    self.scroll = 0;
                    self.rebuild_list_rows();
                }
            }
            Ev::FindClose => self.close_find(),
            Ev::FindCase => {
                self.find_case = !self.find_case;
                if self.find_bar_visible() {
                    self.trigger_find();
                }
            }
            Ev::FindCount(id, active, count) => {
                if self.tabs[self.active].id == id {
                    self.find_match = (active, count);
                }
            }
            Ev::ToggleAllow(host) => self.toggle_allow_host(host),
            Ev::DelAllow(i) => {
                if i < self.allowlist.len() {
                    let host = self.allowlist.remove(i);
                    self.save_allowlist();
                    let global = self.set.adblock;
                    for t in &self.tabs {
                        if t.page == Page::Web && host_of(&t.url).eq_ignore_ascii_case(&host) {
                            if let Some(v) = &t.view {
                                v.set_adblock(global && !engine::is_host_allowed(&host));
                            }
                        }
                    }
                }
            }
            Ev::SplitWith(id) => {
                let cur_id = self.tabs[self.active].id;
                if id != cur_id && self.index(id).is_some() {
                    self.split = Some((cur_id, id, 0.5));
                    self.entered_page();
                }
            }
            Ev::SwapSplit => {
                if let Some((l, r, ratio)) = self.split {
                    self.split = Some((r, l, (1.0 - ratio).clamp(0.25, 0.75)));
                }
            }
            Ev::ExitSplit => {
                self.split = None;
            }
            Ev::PaneFocus(id) => {
                if self.pop.is_some() {
                    self.close_pop();
                }
                if let Some((li, ri, _)) = self.split_active() {
                    let target = if self.tabs[li].id == id { Some(li) } else if self.tabs[ri].id == id { Some(ri) } else { None };
                    if let Some(idx) = target.filter(|&idx| idx != self.active) {
                        self.tabs[self.active].seen = Instant::now();
                        self.active = idx;
                        self.tabs[idx].seen = Instant::now();
                        self.typed = false;
                        self.find_match = (0, 0);
                        self.hide_suggest();
                    } else {
                        paint = false;
                    }
                } else {
                    paint = false;
                }
            }
            Ev::PalTyped => {
                self.palette_refresh();
                paint = false;
            }
            Ev::SwitchTab(id) => {
                if let Some(i) = self.index(id) {
                    self.activate(i);
                }
            }
            Ev::WsSwitch(i) => self.switch_workspace(i),
            Ev::WsNew => self.modals.push(Modal::WsNew),
            Ev::WsRename(i) => self.modals.push(Modal::WsRename(i)),
            Ev::WsDelete(i) => self.delete_workspace(i),
            Ev::WsMoveMenu(id) => self.modals.push(Modal::WsMoveMenu(id)),
            Ev::WsMoveTab(id, ws) => self.move_tab_to_workspace(id, ws),
            Ev::PermReq(p) => {
                let host = p.host.clone();
                let kind = p.kind.clone();
                self.pending_perm = Some(*p);
                self.modals.push(Modal::AskPerm(host, kind));
            }
            Ev::PermDel(i) => {
                if i < self.perms.len() {
                    self.perms.remove(i);
                    self.save_perms();
                }
            }
            Ev::ToggleDarkSite(host) => self.toggle_dark_site(host),
            Ev::SearchText(q) => {
                let u = store::search_url(&q, self.set.engine);
                self.open_new(&u);
            }
            Ev::CopyCleanUrl(u) => {
                let clean = store::strip_tracking_url(&u);
                let _ = crate::shell::copy_text(self.hwnd, &clean);
                paint = false;
            }
            Ev::ClearSiteCookies => {
                let t = &self.tabs[self.active];
                if t.page == Page::Web {
                    if let Some(v) = &t.view {
                        v.clear_site_cookies(t.url.clone());
                    }
                }
            }
            Ev::SiteCookiesCleared(host, count) => {
                self.modals.push(Modal::Msg(trf("Cookie & data untuk {} dihapus ({} cookie).", &[&host, &count])));
            }
            Ev::AddCustomBlock(raw) => {
                if let Some(d) = store::clean_domain(&raw) {
                    if !self.custom_block.iter().any(|x| x.eq_ignore_ascii_case(&d)) {
                        self.custom_block.push(d.clone());
                        self.save_custom_block();
                        for v in self.tabs.iter().filter_map(|t| t.view.as_ref()) {
                            v.add_block_domain(&d);
                        }
                    }
                } else {
                    self.modals.push(Modal::Msg(tr("Masukkan nama domain yang valid, contohnya ads.example.com").into()));
                }
            }
            Ev::DelCustomBlock(i) => {
                if i < self.custom_block.len() {
                    self.custom_block.remove(i);
                    self.save_custom_block();
                }
            }
            Ev::ReopenClosed(rev_idx) => {
                let n = self.closed.len();
                if rev_idx < n {
                    let (u, _) = self.closed.remove(n - 1 - rev_idx);
                    self.open_new(&u);
                }
            }
            Ev::ClosedMenu => self.modals.push(Modal::ClosedMenu),
            Ev::ToolsMenu => self.modals.push(Modal::ToolsMenu),
            Ev::MainMenu => self.modals.push(Modal::MainMenu),
            Ev::MuteAllAudio => {
                let any_unmuted = self.tabs.iter().any(|t| t.audio && !t.muted);
                for t in &mut self.tabs {
                    if t.audio {
                        t.muted = any_unmuted;
                        if let Some(v) = &t.view {
                            v.mute(t.muted);
                        }
                    }
                }
            }
            Ev::ShotCopied(ok) => {
                self.modals.push(Modal::Msg(tr(if ok {
                    "Tangkapan layar disalin ke papan klip."
                } else {
                    "Gagal menyalin tangkapan layar."
                }).into()));
            }
            Ev::ExportBookmarks(p) => self.export_bookmarks_file(p),
            Ev::BackupProfile(p) => self.backup_profile_file(p),
            Ev::RestoreProfile(p) => self.restore_profile_file(p),
            Ev::Wheel(d) if self.over_tab_bar() && self.tab_scroll_max > 0 => {
                self.tab_scroll = (self.tab_scroll - d * self.s(84) / 120).clamp(0, self.tab_scroll_max);
            }
            Ev::Wheel(d) if self.over_side() => self.side_scroll -= d * self.s(74) / 120,
            Ev::Wheel(d) => self.scroll = (self.scroll - d * self.s(90) / 120).clamp(0, self.scroll_max),
            Ev::UrlTyped => {
                self.typed = true;
                self.hide_tab_tip();
                let q = self.edit_text();
                self.sugg = suggest(&q, &self.marks, &self.history, 6);
                if let Some(ans) = store::eval_math(&q) {
                    self.sugg.insert(0, Bookmark { url: format!("velora-copy:{ans}"), title: format!("= {ans}") });
                    self.sugg.truncate(7);
                } else if let Some((label, url)) = store::bang_resolve(&q) {
                    let term = q.trim().split_once(char::is_whitespace).map_or("", |x| x.1.trim());
                    self.sugg.insert(0, Bookmark { url, title: format!("{label}: {term}") });
                    self.sugg.truncate(7);
                }
                self.sugg_gen = self.sugg_gen.wrapping_add(1);
                self.sugg_gen_shared.store(self.sugg_gen, std::sync::atomic::Ordering::Release);
                let qt = q.trim();
                let low = qt.to_ascii_lowercase();
                let want_live = !self.private
                    && self.set.search_suggest
                    && qt.chars().count() >= 2
                    && !qt.contains("://")
                    && !qt.starts_with('=')
                    && !qt.starts_with('!')
                    && !low.starts_with("velora:")
                    && !low.starts_with("madify:")
                    && !qt.contains('.');
                if want_live {
                    let gen = self.sugg_gen;
                    let shared_gen = self.sugg_gen_shared.clone();
                    let q_owned = q.clone();
                    let eng = self.set.engine;
                    let hwnd = self.hwnd.0 as isize;
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.sugg_rx = Some(rx);
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(180));
                        // Batalkan segera sebelum membuka koneksi HTTPS bila pengguna masih mengetik.
                        if shared_gen.load(std::sync::atomic::Ordering::Acquire) != gen {
                            return;
                        }
                        let items = store::fetch_search_suggestions(&q_owned, eng);
                        if shared_gen.load(std::sync::atomic::Ordering::Acquire) != gen {
                            return;
                        }
                        if !items.is_empty() && tx.send((gen, q_owned, items)).is_ok() {
                            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_UPDATE, WPARAM(0), LPARAM(0)) };
                        }
                    });
                } else {
                    self.sugg_rx = None;
                }
                self.sugg_sel = -1;
                self.show_suggest();
                paint = false;
            }
            Ev::UrlEnter => {
                let t = self.edit_text();
                let picked_sugg = (self.sugg_sel >= 0).then(|| self.sugg.get(self.sugg_sel as usize)).flatten();
                let picked_copy = picked_sugg
                    .and_then(|b| b.url.strip_prefix("velora-copy:"))
                    .map(str::to_string)
                    .or_else(|| t.trim().starts_with('=').then(|| store::eval_math(&t)).flatten());
                let picked_search = picked_sugg
                    .and_then(|b| b.url.strip_prefix("velora-search:"))
                    .map(str::to_string);
                if let Some(ans) = picked_copy {
                    let _ = crate::shell::copy_text(self.hwnd, &ans);
                    self.set_edit(&ans);
                    self.hide_suggest();
                } else if let Some(term) = picked_search {
                    let u = store::search_url(&term, self.set.engine);
                    self.navigate(&u);
                } else if !t.trim().is_empty() && !self.typed_dns(&t) {
                    let u = store::resolve(&t, self.set.engine);
                    self.navigate(&u);
                }
            }
            Ev::UrlEsc => {
                if self.pop.is_some() {
                    self.close_pop();
                } else if self.sugg.is_empty() {
                    self.typed = false;
                    self.shown_url.1 = "\0".into();
                    self.sync();
                    if self.cur().page != Page::Home {
                        self.focus_content();
                    }
                }
                self.hide_suggest();
            }
            Ev::UrlArrow(d) => {
                if !self.sugg.is_empty() {
                    let n = self.sugg.len() as i32;
                    self.sugg_sel = if self.sugg_sel < 0 && d < 0 { n - 1 } else { (self.sugg_sel + d).rem_euclid(n) };
                    let raw = &self.sugg[self.sugg_sel as usize].url;
                    let u = raw
                        .strip_prefix("velora-copy:")
                        .or_else(|| raw.strip_prefix("velora-search:"))
                        .unwrap_or(raw)
                        .to_string();
                    self.set_edit(&u);
                    let pos = u.encode_utf16().count();
                    unsafe {
                        SendMessageW(self.edit, 0x00B1, Some(WPARAM(pos)), Some(LPARAM(pos as isize)));
                        let _ = InvalidateRect(Some(self.popup), None, false);
                    }
                }
                paint = false;
            }
            Ev::UrlBlur => self.hide_suggest(),
            Ev::SuggestClick(y) => {
                let i = (y / self.s(40).max(1)).max(0) as usize;
                if let Some(b) = self.sugg.get(i) {
                    let u = b.url.clone();
                    if let Some(ans) = u.strip_prefix("velora-copy:") {
                        let _ = crate::shell::copy_text(self.hwnd, ans);
                        self.set_edit(ans);
                        self.hide_suggest();
                    } else if let Some(term) = u.strip_prefix("velora-search:") {
                        let url = store::search_url(term, self.set.engine);
                        self.navigate(&url);
                    } else {
                        self.navigate(&u);
                    }
                }
            }
            Ev::DlNew(id, key, op) => {
                self.dl_new(id, key, op);
                // Tautan unduhan bukan halaman: alamat kembali ke halaman yang sedang tampil.
                if let Some(i) = self.index(id) {
                    let src = self.tabs[i].view.as_ref().map(|v| v.source()).unwrap_or_default();
                    if src.starts_with("http") || src.starts_with("file") {
                        self.tabs[i].url = src;
                    } else {
                        self.tabs[i].page = Page::Downloads;
                    }
                }
            }
            Ev::DlProbe { key, url, path, cookie, referer } => self.dl_probe(key, url, path, cookie, referer),
            Ev::DlProbeMsg => self.dl_probe_msg(),
            Ev::DlAddUrl(url, cookie, referer, suggested) => self.dl_add_url(url, cookie, referer, suggested),
            Ev::MediaFound(id, item) => {
                if let Some(i) = self.index(id) {
                    let list = &mut self.tabs[i].media;
                    if let Some(ex) = list.iter_mut().find(|m| m.url == item.url) {
                        if item.size > ex.size {
                            ex.size = item.size;
                        }
                    } else if list.len() < 12 {
                        list.push(item);
                    }
                    list.sort_by(|a, b| {
                        let rank = |m: &crate::idm::MediaItem| -> u8 {
                            if m.note.contains("+ Audio") {
                                3
                            } else if m.note.contains("tanpa audio") {
                                1
                            } else if matches!(m.kind, "MP4" | "WEBM" | "MKV" | "MOV" | "OGV") {
                                3
                            } else {
                                2
                            }
                        };
                        rank(b).cmp(&rank(a)).then_with(|| b.size.cmp(&a.size))
                    });
                }
            }
            Ev::MediaGrab(idx) => {
                let t = &self.tabs[self.active];
                if let (Some(item), Some(v)) = (t.media.get(idx).cloned(), t.view.as_ref()) {
                    let name = crate::idm::media_filename(&item, &t.title);
                    v.download_with_cookies(item.url, Some(name));
                }
            }
            Ev::MediaYtdlp(fmt) => {
                let t = &self.tabs[self.active];
                if t.page == Page::Web {
                    let (url, title) = (t.url.clone(), t.title.clone());
                    self.dl_ytdlp(url, title, fmt);
                }
            }
            Ev::ToggleYtSubs => {
                self.set.dl_yt_subs = !self.set.dl_yt_subs;
                self.save_settings();
                self.modals.push(Modal::MediaMenu);
            }
            Ev::MediaCopy(idx) => {
                if let Some(item) = self.tabs[self.active].media.get(idx) {
                    let _ = crate::shell::copy_text(self.hwnd, &item.url);
                }
            }
            Ev::MediaRescan => {
                let id = self.tabs[self.active].id;
                if let Some(v) = &self.tabs[self.active].view {
                    v.scan_media(id);
                }
            }
            Ev::DlTick => {
                self.dl_poll();
                paint = !self.minimized;
            }
            Ev::LoginDone => self.login_done(),
            Ev::Dom(id) => {
                if let Some(i) = self.index(id) {
                    let host = host_of(&self.tabs[i].url).to_ascii_lowercase();
                    let dark_site = !host.is_empty() && store::is_allowed(&host, &self.dark_sites);
                    if let Some(v) = &self.tabs[i].view {
                        v.paper(if dark_site { 0x111111 } else { 0xffffff });
                        if dark_site {
                            v.set_force_dark(true);
                        }
                    }
                }
                paint = false;
            }
            Ev::Peek => {
                let mut p = POINT::default();
                let mut r = RECT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                    let _ = ScreenToClient(self.hwnd, &mut p);
                    let _ = GetClientRect(self.hwnd, &mut r);
                }
                let typing = unsafe { GetFocus() } == self.edit;
                let inside = p.x >= 0 && p.x < r.right;
                let want = inside && p.y >= 0 && (p.y <= 1 || self.peek && p.y < self.chrome_h() + self.s(24))
                    || self.peek && (typing || self.pop.is_some());
                paint = want != self.peek;
                self.peek = want;
            }
            Ev::Key(k) => match VIRTUAL_KEY(k) {
                VK_ESCAPE if self.pop.is_some() => self.close_pop(),
                VK_RETURN | VK_RIGHT => self.intro_go(0),
                VK_LEFT => self.intro_go(1),
                _ => paint = false,
            },
            Ev::Anim => self.step(),
            Ev::Theme => {
                paint = self.set.mode == 0 && crate::system_dark() != self.dark;
                if paint {
                    self.apply_mode();
                }
            }
            Ev::Douse => {
                let sleep_pinned = self.set.sleep_pinned;
                let mut n = 0;
                for t in self.tabs.iter_mut() {
                    if t.can_sleep(sleep_pinned) {
                        if let Some(v) = &mut t.view {
                            v.suspend();
                            n += 1;
                        }
                    } else if t.pinned && !t.shown && !t.audio && !t.pip && !t.loading && t.downloads == 0 {
                        if let Some(v) = &t.view {
                            v.purge_memory(false);
                            v.set_low_memory(true);
                        }
                    }
                }
                engine::trim_process();
                let any_av = self.tabs.iter().any(|t| t.audio || t.pip);
                let trim_gpu = self.set.gpu_mode == 0 && !self.visible_needs_gpu();
                self.trim_background_renderers(false, !any_av, trim_gpu);
                self.trim_due = Some(Instant::now() + Duration::from_secs(2));
                self.doused = Some((self.mem_total(), if n == 0 { Some(0) } else { None }, Instant::now()));
            }
            Ev::Section(i) => {
                self.section = i;
                self.open_page(Page::Settings);
            }
            Ev::Refuel(id) => {
                let end = self.fuse();
                if let Some(i) = self.index(id) {
                    self.tabs[i].burn = Some(end);
                }
            }
            Ev::PickImage => self.modals.push(Modal::PickImage),
            Ev::PickImportBookmarks => self.modals.push(Modal::PickImportBookmarks),
            Ev::ForceQuit => {
                self.stop_dls_for_exit();
                self.vpn.stop();
                self.maybe_auto_clean_cache();
                self.flush_history_sync();
                self.session_dirty = true;
                self.save_all();
                self.modals.push(Modal::Destroy);
            }
            Ev::PopMove(x, y) => {
                self.pop_move(x, y);
                paint = false;
            }
            Ev::PopClick(x, y) => self.pop_click(x, y),
            Ev::PopKey(k) => {
                let was_open = self.pop.is_some();
                self.pop_key(k);
                // Jika dialog/menu baru saja mengeksekusi aksi dan menutup (mis. Enter di Ruang Kerja / Palette), gambar ulang jendela utama!
                paint = was_open && self.pop.is_none();
            }
            Ev::PopBlur => {
                // Abaikan kabar basi bila menu lain sudah terbuka lagi atau fokus masih di dalam menu.
                let fg = unsafe { GetForegroundWindow() };
                let act = unsafe { GetActiveWindow() };
                let foc = unsafe { GetFocus() };
                let in_menu = foc == self.menu || unsafe { GetParent(foc) } == Ok(self.menu);
                if !in_menu && fg != self.menu && act != self.menu {
                    self.close_pop();
                }
                paint = false;
            }
            Ev::OpenSplitUrl(url) => {
                let left_id = self.tabs[self.active].id;
                let idx = self.add_tab(&url, "");
                let right_id = self.tabs[idx].id;
                self.split = Some((left_id, right_id, 0.5));
                self.entered_page();
            }
            Ev::OpenBurnUrl(url) => {
                let idx = self.add_tab(&url, "");
                self.tabs[idx].burn = Some(self.fuse());
                self.activate(idx);
            }
            Ev::ShotSaved(path, ok) => {
                if ok {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("screenshot.png");
                    self.modals.push(Modal::Msg(trf("Tangkapan layar disimpan di {}", &[&name])));
                } else {
                    self.modals.push(Modal::Msg(tr("Gagal menyimpan tangkapan layar.").into()));
                }
            }
            Ev::MemSleep(i) => {
                let hosts = self.mem.get(i).map(|m| m.hosts.clone()).unwrap_or_default();
                let sleep_pinned = self.set.sleep_pinned;
                if !hosts.is_empty() {
                    let mut slept = false;
                    for t in &mut self.tabs {
                        if t.can_sleep(sleep_pinned) {
                            let h = host_of(&t.url).to_ascii_lowercase();
                            if hosts.iter().any(|rh| rh == &h) {
                                if let Some(v) = &mut t.view {
                                    v.suspend();
                                    slept = true;
                                }
                            }
                        }
                    }
                    if slept {
                        let trim_gpu = self.set.gpu_mode == 0 && !self.visible_needs_gpu();
                        self.trim_background_renderers(false, false, trim_gpu);
                        self.trim_due = Some(Instant::now() + Duration::from_secs(2));
                    }
                }
            }
            Ev::MemDiscard(i) => {
                let hosts = self.mem.get(i).map(|m| m.hosts.clone()).unwrap_or_default();
                let split_pair = self.split_active().map(|(l, r, _)| (l, r));
                if !hosts.is_empty() {
                    let mut dropped = false;
                    for (idx, t) in self.tabs.iter_mut().enumerate() {
                        if idx == self.active || split_pair.is_some_and(|(l, r)| idx == l || idx == r) || t.shown || t.downloads > 0 || t.view.is_none() {
                            continue;
                        }
                        let h = host_of(&t.url).to_ascii_lowercase();
                        if hosts.iter().any(|rh| rh == &h) {
                            t.view = None;
                            t.back = false;
                            t.fwd = false;
                            t.audio = false;
                            t.pip = false;
                            dropped = true;
                        }
                    }
                    if dropped {
                        let trim_gpu = self.set.gpu_mode == 0 && !self.visible_needs_gpu();
                        self.trim_background_renderers(false, false, trim_gpu);
                        self.trim_due = Some(Instant::now() + Duration::from_secs(1));
                        self.mem = engine::memory_report(self.env.as_ref(), self.vpn.child_pid());
                    }
                }
            }
            Ev::DiscardTab(id) => {
                let split_pair = self.split_active().map(|(l, r, _)| (l, r));
                if let Some(idx) = self.index(id) {
                    if idx != self.active
                        && !split_pair.is_some_and(|(l, r)| idx == l || idx == r)
                        && !self.tabs[idx].shown
                        && self.tabs[idx].downloads == 0
                        && self.tabs[idx].view.is_some()
                    {
                        self.tabs[idx].view = None;
                        self.tabs[idx].back = false;
                        self.tabs[idx].fwd = false;
                        self.tabs[idx].audio = false;
                        self.tabs[idx].pip = false;
                        let trim_gpu = self.set.gpu_mode == 0 && !self.visible_needs_gpu();
                        self.trim_background_renderers(false, false, trim_gpu);
                        self.trim_due = Some(Instant::now() + Duration::from_secs(1));
                    }
                }
            }
            Ev::VpnToggle => {
                if self.vpn.state().is_active() {
                    self.vpn.stop();
                } else {
                    let killed = self.disable_conflicting_proxy_exts();
                    if !self.set.vpn_proxy.trim().is_empty() {
                        let raw = self.set.vpn_proxy.clone();
                        if let Err(e) = self.vpn.start_custom(&raw, self.hwnd.0 as isize) {
                            self.modals.push(Modal::Msg(tr(e).into()));
                        }
                    } else {
                        let prof = crate::vpn::normalize_profile(&self.set.vpn_country);
                        self.vpn.start_profile(self.dir.clone(), prof, self.hwnd.0 as isize);
                    }
                    if !killed.is_empty() {
                        self.modals.push(Modal::Msg(trf("Ekstensi proxy ({}) dinonaktifkan otomatis agar tidak bentrok dengan Velora VPN.", &[&killed.join(", ")])));
                    }
                }
            }
            Ev::VpnOff => {
                self.vpn.stop();
            }
            Ev::VpnCountry(cc) => {
                let killed = self.disable_conflicting_proxy_exts();
                let prof = crate::vpn::normalize_profile(&cc);
                self.set.vpn_country = prof.clone();
                self.set.vpn_proxy.clear();
                self.save_settings();
                self.vpn.start_profile(self.dir.clone(), prof, self.hwnd.0 as isize);
                if !killed.is_empty() {
                    self.modals.push(Modal::Msg(trf("Ekstensi proxy ({}) dinonaktifkan otomatis agar tidak bentrok dengan Velora VPN.", &[&killed.join(", ")])));
                }
            }
            Ev::VpnRotate => {
                if !self.set.vpn_proxy.trim().is_empty() {
                    let raw = self.set.vpn_proxy.clone();
                    if let Err(e) = self.vpn.start_custom(&raw, self.hwnd.0 as isize) {
                        self.modals.push(Modal::Msg(tr(e).into()));
                    }
                } else {
                    let prof = crate::vpn::normalize_profile(&self.set.vpn_country);
                    self.vpn.start_profile(self.dir.clone(), prof, self.hwnd.0 as isize);
                }
            }
            Ev::VpnToggleBypass(host) => {
                let h = host.trim().to_ascii_lowercase();
                if !h.is_empty() {
                    if let Some(pos) = self.set.vpn_bypass.iter().position(|x| x.eq_ignore_ascii_case(&h)) {
                        self.set.vpn_bypass.remove(pos);
                    } else {
                        self.set.vpn_bypass.push(h);
                    }
                    self.save_settings();
                    self.vpn.set_bypass(&self.set.vpn_bypass);
                }
            }
            Ev::VpnCustom(raw) => {
                let cleaned = raw.trim().to_string();
                let killed = self.disable_conflicting_proxy_exts();
                match self.vpn.start_custom(&cleaned, self.hwnd.0 as isize) {
                    Ok(()) => {
                        self.set.vpn_proxy = cleaned;
                        self.save_settings();
                        if !killed.is_empty() {
                            self.modals.push(Modal::Msg(trf("Ekstensi proxy ({}) dinonaktifkan otomatis agar tidak bentrok dengan Velora VPN.", &[&killed.join(", ")])));
                        }
                    }
                    Err(e) => self.modals.push(Modal::Msg(tr(e).into())),
                }
            }
            Ev::VpnClearCustom => {
                self.set.vpn_proxy.clear();
                self.save_settings();
                self.vpn.stop();
            }
            Ev::VpnOpenProxy => self.modals.push(Modal::VpnProxy),
        }
        if !skip_sync {
            self.sync();
        }
        self.drive();
        if paint {
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    /// Nyalakan atau matikan timer animasi sesuai kebutuhan.
    fn drive(&mut self) {
        self.side_timers();
        let ms = match self.moving() {
            false => 0,
            true if self.easing() => 15,
            true => 33, // hanya lingkaran muat: cukup 30 gambar per detik
        };
        if ms != self.anim_ms {
            self.anim_ms = ms;
            unsafe {
                if ms == 0 {
                    let _ = KillTimer(Some(self.hwnd), 2);
                } else {
                    SetTimer(Some(self.hwnd), 2, ms, None);
                }
            }
        }
    }

    /// Timer yang hidup hanya bila perlu: unduhan (3) dan intipan layar penuh (4).
    fn side_timers(&mut self) {
        let want = (self.dl_running(), self.user_full);
        for (id, ms, on, was) in [(3, 250, want.0, self.timers.0), (4, 120, want.1, self.timers.1)] {
            unsafe {
                if on && !was {
                    SetTimer(Some(self.hwnd), id, ms, None);
                } else if was && !on {
                    let _ = KillTimer(Some(self.hwnd), id);
                }
            }
        }
        self.timers = want;
    }

    fn fuse(&self) -> Instant {
        Instant::now() + Duration::from_secs(self.set.burn_min * 60)
    }

    fn view_ready(&mut self, id: u64, r: windows::core::Result<ICoreWebView2Controller>) {
        let i = self.index(id);
        let ctl = match r {
            Ok(c) if id == engine::POP_ID => return self.ext_view(c),
            Ok(c) => c,
            Err(e) => {
                if let Some(i) = i {
                    self.view_failed(i, &e);
                }
                return;
            }
        };
        let (Some(i), Some(env)) = (i, &self.env) else {
            let _ = unsafe { ctl.Close() }; // tab sudah ditutup saat mesin masih disiapkan
            return;
        };
        match View::new(ctl, env, id) {
            Ok(mut v) => {
                v.bounds(self.content);
                v.show(false);
                let t = &mut self.tabs[i];
                v.mute(t.muted);
                let normal = t.burn.is_none();
                let url = t.url.clone();
                t.creating = false;
                t.shown = false;
                t.view = Some(v);
                // Ekstensi disiapkan sebelum halaman pertama dimuat.
                if normal && !std::mem::replace(&mut self.ext_synced, true) {
                    self.sync_exts();
                }
                let t = &mut self.tabs[i];
                if let Some(v) = &t.view {
                    v.go(&url);
                }
                self.apply_site_zoom(i);
                if i == self.active && self.tabs[i].page == Page::Web && unsafe { GetFocus() } != self.edit {
                    self.focus_content();
                }
            }
            Err(e) => self.view_failed(i, &e),
        }
    }

    fn command(&mut self, c: Cmd) {
        if c == Cmd::Reload && self.cur().err.is_some() {
            let u = self.cur().url.clone();
            self.navigate(&u);
            return;
        }
        if self.intro.is_some() && !matches!(c, Cmd::Quit | Cmd::Fullscreen | Cmd::Unfull) {
            return;
        }
        let n = self.tabs.len();
        match c {
            Cmd::NewTab => {
                let i = self.add_tab("velora://home", "");
                self.activate(i);
            }
            Cmd::Burn => {
                let i = self.add_tab("velora://home", "");
                self.tabs[i].burn = Some(self.fuse());
                self.activate(i);
            }
            Cmd::CloseTab => {
                if self.cur().pinned {
                    // Tab tersemat dilindungi dari Ctrl+W tak sengaja; pindah ke tab biasa bila ada.
                    if let Some(other) = (0..self.tabs.len()).find(|&j| !self.tabs[j].pinned) {
                        self.activate(other);
                    }
                } else {
                    self.close(self.active, false);
                }
            }
            Cmd::Reopen => {
                if let Some((u, _)) = self.closed.pop() {
                    self.open_new(&u);
                }
            }
            Cmd::NextTab => self.activate((self.active + 1) % n),
            Cmd::PrevTab => self.activate((self.active + n - 1) % n),
            Cmd::TabN(8) => self.activate(n - 1),
            Cmd::TabN(i) => {
                if i < n {
                    self.activate(i);
                }
            }
            Cmd::FocusUrl => {
                if self.user_full {
                    self.user_full = false;
                    self.sync();
                }
                self.focus_url();
            }
            Cmd::Reload => {
                let t = self.cur();
                match (t.page, &t.view) {
                    (Page::Web, Some(v)) if t.loading => v.stop(),
                    (Page::Web, Some(v)) => v.reload(),
                    _ => self.entered_page(),
                }
            }
            Cmd::Back => {
                let t = self.cur();
                if t.page == Page::Web {
                    match &t.view {
                        Some(v) if t.back => v.back(),
                        _ => {
                            t.page = Page::Home;
                            self.focus_content();
                        }
                    }
                } else if t.page != Page::Home {
                    t.page = Page::Home;
                    self.focus_content();
                }
            }
            Cmd::Forward => {
                let t = self.cur();
                if t.page != Page::Web && !t.url.is_empty() {
                    t.page = Page::Web;
                    self.entered_page();
                    self.focus_content();
                } else if let Some(v) = &t.view {
                    v.forward();
                }
            }
            Cmd::Home => {
                self.cur().page = Page::Home;
                self.typed = false;
                self.focus_content();
            }
            Cmd::Star => {
                let t = &self.tabs[self.active];
                if t.page == Page::Web && !self.private {
                    let b = Bookmark { url: t.url.clone(), title: t.label().into() };
                    match self.marks.iter().position(|m| m.url == b.url) {
                        Some(i) => {
                            self.marks.remove(i);
                        }
                        None => {
                            if let Some(bytes) = self.fav_bytes.get(host_of(&b.url)) {
                                let _ = std::fs::write(store::icon_file(&self.dir, host_of(&b.url)), bytes);
                            }
                            self.marks.push(b);
                        }
                    }
                    self.save_marks();
                }
            }
            Cmd::History => self.open_page(Page::History),
            Cmd::Bookmarks => self.open_page(Page::Bookmarks),
            Cmd::Settings => self.open_page(Page::Settings),
            Cmd::Memory => self.open_page(Page::Memory),
            Cmd::Downloads => self.open_page(Page::Downloads),
            Cmd::Extensions => self.open_page(Page::Extensions),
            Cmd::SideTabs => {
                self.set.side_tabs = !self.set.side_tabs;
                self.save_settings();
            }
            Cmd::PinTab => {
                let id = self.tabs[self.active].id;
                self.handle(Ev::Pin(id));
            }
            Cmd::Find => {
                if self.list_filter_visible() {
                    self.focus_find_edit();
                } else if self.cur().page == Page::Web {
                    if self.user_full {
                        self.user_full = false;
                    }
                    self.find_open = true;
                    self.set_find_edit(&self.find_term);
                    self.sync();
                    self.focus_find_edit();
                    if !self.find_term.is_empty() {
                        self.trigger_find();
                    }
                }
            }
            Cmd::FindNext | Cmd::FindPrev => {
                if self.find_bar_visible() {
                    let back = c == Cmd::FindPrev;
                    let term = self.find_term.clone();
                    let case = self.find_case;
                    let id = self.tabs[self.active].id;
                    if let Some(v) = &self.tabs[self.active].view {
                        v.find_next(id, &term, case, back);
                    }
                }
            }
            Cmd::Split => {
                if self.split_active().is_some() {
                    self.split = None;
                } else {
                    let cur_id = self.tabs[self.active].id;
                    let other_id = if self.tabs.len() > 1 {
                        let next = if self.active + 1 < self.tabs.len() { self.active + 1 } else { self.active - 1 };
                        self.tabs[next].id
                    } else {
                        let i = self.add_tab("velora://home", "");
                        self.tabs[i].id
                    };
                    self.split = Some((cur_id, other_id, 0.5));
                    self.entered_page();
                }
            }
            Cmd::Palette => self.modals.push(Modal::Palette),
            Cmd::CloseDupes => self.close_duplicate_tabs(),
            Cmd::Pip | Cmd::Reader | Cmd::Translate | Cmd::Print | Cmd::ZoomIn | Cmd::ZoomOut | Cmd::ZoomReset | Cmd::DevTools | Cmd::Screenshot | Cmd::ShotCopy | Cmd::ShotFull => {
                let dark = self.dark;
                let url = self.tabs[self.active].url.clone();
                let mut new_zoom = None;
                let t = &self.tabs[self.active];
                match (t.page, &t.view) {
                    (Page::Web, Some(v)) => match c {
                        Cmd::Pip => v.pip(t.id),
                        Cmd::Reader => v.reader(dark),
                        Cmd::Translate => {
                            let target = if lang::code() == "en" { "en" } else { "id" };
                            v.translate(target);
                        }
                        Cmd::Print => v.print(),
                        Cmd::DevTools => v.devtools(),
                        Cmd::Screenshot | Cmd::ShotFull => {
                            let st = unsafe { GetLocalTime() };
                            let dir = crate::shell::downloads_dir();
                            let _ = std::fs::create_dir_all(&dir);
                            let prefix = if c == Cmd::ShotFull { "velora-full" } else { "velora" };
                            let name = format!(
                                "{prefix}-{:04}{:02}{:02}-{:02}{:02}{:02}.png",
                                st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
                            );
                            if c == Cmd::ShotFull {
                                v.capture_full_page(dir.join(name));
                            } else {
                                v.capture_png(dir.join(name));
                            }
                        }
                        Cmd::ShotCopy => v.capture_clipboard(),
                        Cmd::ZoomIn => new_zoom = Some(v.zoom(0.1)),
                        Cmd::ZoomOut => new_zoom = Some(v.zoom(-0.1)),
                        _ => new_zoom = Some(v.zoom(0.0)),
                    },
                    _ => self.modals.push(Modal::Msg(tr("Buka halaman web dulu untuk memakai fitur ini.").into())),
                }
                if let Some(z) = new_zoom {
                    self.tabs[self.active].zoom = z;
                    let h = host_of(&url).to_ascii_lowercase();
                    if !h.is_empty() {
                        if (z - 1.0).abs() < 0.01 {
                            self.zooms.remove(&h);
                        } else {
                            self.zooms.insert(h, z);
                        }
                        self.save_zooms();
                    }
                }
            }
            Cmd::Private => self.modals.push(Modal::Private),
            Cmd::ToggleBar => {
                self.set.bookmark_bar = !self.set.bookmark_bar;
                self.save_settings();
            }
            Cmd::Fullscreen => {
                if self.page_full {
                    return;
                }
                self.set_full(!self.user_full);
            }
            Cmd::Unfull => self.set_full(false),
            Cmd::Quit => self.quit(),
        }
    }

    /// Masuk atau keluar layar penuh. Fokus dipindah dari kotak alamat yang ikut tersembunyi,
    /// supaya F11 dan Esc tetap terbaca.
    fn set_full(&mut self, on: bool) {
        self.user_full = on;
        self.peek = false;
        self.sync();
        match (&self.tabs[self.active].view, self.tabs[self.active].page) {
            (Some(v), Page::Web) => v.focus(),
            _ => {
                let _ = unsafe { SetFocus(Some(self.hwnd)) };
            }
        }
    }

    /// Kembalikan prioritas penuh (keluar dari EcoQoS) bagi renderer milik tab aktif/Split View.
    fn wake_visible_renderers(&self) {
        let Some(env) = &self.env else { return };
        let mut hosts = Vec::new();
        let mut add = |u: &str| {
            let h = host_of(u).to_ascii_lowercase();
            if !h.is_empty() && !hosts.contains(&h) {
                hosts.push(h);
            }
        };
        add(&self.tabs[self.active].url);
        if let Some((li, ri, _)) = self.split_active() {
            add(&self.tabs[li].url);
            add(&self.tabs[ri].url);
        }
        engine::wake_active_renderers(env, hosts);
    }

    /// Apakah tab aktif/terlihat saat ini membutuhkan akselerasi GPU penuh (video/audio/PiP atau situs grafis berat).
    fn visible_needs_gpu(&self) -> bool {
        if self.minimized {
            return false;
        }
        if self.tabs.iter().any(|t| t.audio || t.pip) {
            return true;
        }
        let check = |idx: usize| {
            self.tabs.get(idx).is_some_and(|t| t.page == Page::Web && engine::is_gpu_heavy_host(host_of(&t.url)))
        };
        if check(self.active) {
            return true;
        }
        if let Some((li, ri, _)) = self.split_active() {
            if check(li) || check(ri) {
                return true;
            }
        }
        false
    }

    /// Pangkas working set & pasang EcoQoS pada proses renderer WebView2 yang menganggur tanpa memuat ulang tab.
    fn trim_background_renderers(&self, minimized: bool, trim_aux: bool, trim_gpu: bool) {
        let Some(env) = &self.env else { return };
        let split_pair = self.split_active().map(|(l, r, _)| (l, r));
        let is_visible_idx = |idx: usize| idx == self.active || split_pair.is_some_and(|(l, r)| idx == l || idx == r);
        let sleep = Duration::from_secs(self.set.sleep_secs);
        let mut protected = Vec::new();
        for (i, t) in self.tabs.iter().enumerate() {
            let Some(v) = &t.view else { continue };
            let active_now = !minimized && is_visible_idx(i);
            let busy = t.audio || t.pip || t.downloads > 0 || t.loading;
            let warm = !minimized && !v.is_suspended() && t.seen.elapsed() < sleep;
            if active_now || busy || warm {
                let h = host_of(&t.url).to_ascii_lowercase();
                if !h.is_empty() && !protected.contains(&h) {
                    protected.push(h);
                }
            }
        }
        engine::trim_idle_renderers(env, protected, trim_aux, trim_gpu);
    }

    /// Penghemat memori: tidurkan tab yang tidak dilihat dan tidak bersuara.
    fn tick(&mut self) -> bool {
        if !self.set.ram_cache || self.save_tick.is_multiple_of(12) {
            self.save_all();
        }
        self.save_tick = self.save_tick.wrapping_add(1);
        let mut changed = self.burn_out();
        changed |= self.vpn.check_health(self.hwnd.0 as isize);
        if !self.minimized {
            self.mem_tick = self.mem_tick.wrapping_add(1);
            let on_mem_page = self.tabs[self.active].page == Page::Memory;
            let over_now = self.set.mem_limit > 0 && self.mem_total() > self.set.mem_limit;
            // Saat browsing normal, pindai tabel proses tiap 10 detik (hemat CPU); saat di halaman Memori / sedang padam / lewat batas, tiap 5 detik.
            if on_mem_page || self.doused.is_some() || over_now || self.mem.is_empty() || self.mem_tick.is_multiple_of(2) {
                if on_mem_page {
                    if let Some(env) = &self.env {
                        engine::refresh_process_hosts(env);
                    }
                }
                let before = self.mem_total();
                self.mem = engine::memory_report(self.env.as_ref(), self.vpn.child_pid());
                changed |= before != self.mem_total();
            }
        }
        // Lava berubah hanya bila bergeser jelas, supaya wallpaper tidak dilukis bolak-balik.
        let level = self.heat() * 4.0;
        if (level - self.lava as f32).abs() > 0.65 {
            self.lava = level.round() as i32;
        }
        let total = self.mem_total();
        if let Some((before, saved, at)) = &mut self.doused {
            if saved.is_none() && at.elapsed() > Duration::from_millis(2500) {
                *saved = Some(before.saturating_sub(total));
                changed = true;
            } else if at.elapsed() > Duration::from_secs(12) {
                self.doused = None;
                changed = true;
            }
        }
        let over = self.set.mem_limit > 0 && total > self.set.mem_limit;
        let sleep_secs = if over { self.set.sleep_secs.min(5) } else { self.set.sleep_secs };
        let (sleep, drop_after) = (Duration::from_secs(sleep_secs), Duration::from_secs(self.set.discard_min * 60));
        let split_pair = self.split_active().map(|(l, r, _)| (l, r));
        let is_visible_idx = |idx: usize| idx == self.active || split_pair.is_some_and(|(l, r)| idx == l || idx == r);
        let deep_min = self.minimized && self.min_at.is_some_and(|at| at.elapsed() >= Duration::from_secs(60));
        // Kumpulkan domain induk (mis. google.com) dari tab yang sedang aktif tampil:
        // dengan `--process-per-site`, memanggil TrySuspend() pada tab latar yang berbagi domain induk
        // bisa ikut membekukan tab aktif menjadi layar putih kosong!
        let root_domain = |url: &str| -> String {
            let h = host_of(url);
            let mut it = h.rsplit('.');
            match (it.next(), it.next()) {
                (Some(a), Some(b)) => format!("{b}.{a}").to_ascii_lowercase(),
                _ => h.to_ascii_lowercase(),
            }
        };
        let mut active_roots: Vec<String> = Vec::new();
        if !deep_min {
            for (i, t) in self.tabs.iter().enumerate() {
                if is_visible_idx(i) && t.page == Page::Web {
                    let r = root_domain(&t.url);
                    if !r.is_empty() && !active_roots.contains(&r) {
                        active_roots.push(r);
                    }
                }
            }
        }
        let mut newly_slept = false;
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if (!deep_min && t.shown) || t.audio || t.pip || t.downloads > 0 || t.loading {
                t.seen = Instant::now();
                continue;
            }
            let shares_visible_site = !deep_min && {
                let r = root_domain(&t.url);
                !r.is_empty() && active_roots.contains(&r)
            };
            let idle = t.seen.elapsed();
            let Some(v) = &mut t.view else { continue };
            if t.pinned {
                // Tab tersemat tidak pernah dilepas (discard) diam-diam; bila sleep_pinned aktif atau diminimize lama, boleh ditidurkan (TrySuspend, tanpa reload).
                if deep_min || idle >= sleep {
                    if !shares_visible_site && (deep_min || self.set.sleep_pinned) && !v.is_suspended() {
                        v.suspend();
                        newly_slept = true;
                        changed = true;
                    } else {
                        if over {
                            v.purge_memory(false);
                        }
                        v.set_low_memory(true);
                    }
                }
                continue;
            }
            if !shares_visible_site && !v.is_suspended() && (deep_min || idle >= sleep) {
                v.suspend();
                newly_slept = true;
                changed = true;
            }
            if self.set.discard_min > 0 && idle >= drop_after && !is_visible_idx(i) {
                t.view = None;
                t.back = false;
                t.fwd = false;
                changed = true;
            }
        }
        // Smart Discard: saat RAM masih lewat batas setelah tab latar tidur, lepas 1 tab biasa terlama yang sudah tidur (tab Pin aman).
        if over
            && self.set.smart_discard
            && !newly_slept
            && self.last_smart_discard.is_none_or(|t| t.elapsed() >= Duration::from_secs(20))
        {
            let candidate = self
                .tabs
                .iter()
                .enumerate()
                .filter(|&(i, t)| {
                    !t.pinned
                        && !t.shown
                        && !is_visible_idx(i)
                        && !t.audio
                        && !t.pip
                        && t.downloads == 0
                        && !t.loading
                        && t.seen.elapsed() >= Duration::from_secs(60)
                        && t.view.as_ref().is_some_and(|v| v.is_suspended())
                })
                .max_by_key(|(_, t)| t.seen.elapsed())
                .map(|(i, _)| i);
            if let Some(i) = candidate {
                self.tabs[i].view = None;
                self.tabs[i].back = false;
                self.tabs[i].fwd = false;
                self.last_smart_discard = Some(Instant::now());
                self.trim_due = Some(Instant::now() + Duration::from_secs(2));
                changed = true;
            }
        }
        // Pangkas working set renderer yang sedang tidur/menganggur tanpa melepas atau memuat ulang tab.
        if newly_slept && self.trim_due.is_none() && self.last_trim.is_none_or(|t| t.elapsed() >= Duration::from_secs(20)) {
            self.trim_due = Some(Instant::now() + Duration::from_secs(2));
        }
        let due_now = self.trim_due.is_some_and(|at| Instant::now() >= at);
        let pressure_trim = over && self.last_trim.is_none_or(|t| t.elapsed() >= Duration::from_secs(25));
        let auto_gpu_trim = self.set.gpu_mode == 0
            && !self.visible_needs_gpu()
            && self.last_trim.is_none_or(|t| t.elapsed() >= Duration::from_secs(45));
        if due_now || pressure_trim || auto_gpu_trim {
            self.trim_due = None;
            if over {
                engine::trim_process();
                // Saat RAM lewat batas, minta GC ringan (moderate) pada tab aktif juga agar SPA berat melepaskan sampah JS/Skia tanpa reload.
                if pressure_trim && !self.minimized {
                    if let Some(v) = &self.tabs[self.active].view {
                        v.purge_memory(false);
                    }
                    if let Some((li, ri, _)) = self.split_active() {
                        for idx in [li, ri] {
                            if idx != self.active {
                                if let Some(v) = &self.tabs[idx].view {
                                    v.purge_memory(false);
                                }
                            }
                        }
                    }
                }
            }
            let any_av = self.tabs.iter().any(|t| t.audio || t.pip);
            let trim_aux = !any_av && (self.minimized || over);
            let trim_gpu = self.set.gpu_mode == 0 && !self.visible_needs_gpu();
            self.trim_background_renderers(self.minimized, trim_aux, trim_gpu);
            self.last_trim = Some(Instant::now());
        }
        if self.intro.is_none() && self.tabs[self.active].page != Page::Home || self.minimized {
            self.wall = None; // bitmap wallpaper hanya disimpan selama home page dipakai
        }
        if self.intro.is_none() && self.tabs[self.active].page != Page::Settings || self.minimized {
            self.thumbs.clear();
            self.own_thumb = None;
        }
        let m = unsafe { GetLocalTime() }.wMinute;
        if m != std::mem::replace(&mut self.minute, m) && self.tabs[self.active].page == Page::Home {
            changed = true;
        }
        changed
    }

    /// Tutup Tab Bara yang waktunya habis. Tab yang sedang mengunduh menunggu unduhannya selesai.
    fn burn_out(&mut self) -> bool {
        while let Some(i) = self.tabs.iter().position(|t| t.downloads == 0 && t.burn.is_some_and(|b| b <= Instant::now())) {
            if self.tabs.len() == 1 {
                self.add_tab("velora://home", "");
            }
            self.close(i, true);
        }
        self.tabs.iter().any(|t| t.burn.is_some()) && !self.minimized
    }

    /// Kursor sedang di atas bar tab horizontal bagian atas.
    fn over_tab_bar(&self) -> bool {
        if self.set.side_tabs || self.bar_hidden() {
            return false;
        }
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(self.hwnd, &mut p);
        }
        p.y >= 0 && p.y < self.s(44)
    }

    /// Kursor sedang di atas bar tab samping.
    fn over_side(&self) -> bool {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(self.hwnd, &mut p);
        }
        p.x >= 0 && p.x < self.content.left && p.y >= self.content.top
    }

    fn import(&mut self, file: &std::path::Path) {
        let Some(new) = crate::shell::read_any(file) else {
            self.modals.push(Modal::Msg(tr("Bookmark di browser itu tidak bisa dibaca.").into()));
            return;
        };
        let mut have: std::collections::HashSet<String> = self.marks.iter().map(|m| m.url.clone()).collect();
        let before = self.marks.len();
        self.marks.extend(new.into_iter().filter(|b| have.insert(b.url.clone())));
        self.save_marks();
        self.modals.push(Modal::Msg(trf("{} bookmark ditambahkan. Yang sudah ada tidak digandakan.", &[&(self.marks.len() - before)])));
    }

    fn use_image(&mut self, src: PathBuf) {
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_ascii_lowercase();
        if Image::from_file(&src).is_none() {
            self.modals.push(Modal::Msg(tr("Gambar itu tidak bisa dibaca. Pakai berkas JPG, PNG, atau BMP.").into()));
            return;
        }
        // Disalin supaya wallpaper tetap ada walau gambar aslinya dipindah.
        let name = format!("wallpaper-{}.{ext}", now());
        match std::fs::copy(&src, self.dir.join(&name)) {
            Ok(_) => {
                let old = self.set.wallpaper.strip_prefix("file:").and_then(|n| store::wall_file(&self.dir, n));
                self.set.wallpaper = format!("file:{name}");
                self.wall_custom_ok = store::wall_file(&self.dir, &name).is_some();
                self.wall = None;
                self.save_settings();
                if let (Some(old), false) = (old, self.private) {
                    let _ = std::fs::remove_file(old);
                }
            }
            Err(e) => {
                let _ = std::fs::remove_file(self.dir.join(&name));
                self.modals.push(Modal::Msg(format!("{}\n\n{e}", tr("Wallpaper gagal disimpan."))));
            }
        }
    }

    // ---- tata letak ----

    /// Samakan jendela anak (kotak alamat, halaman web) dengan state.
    fn sync(&mut self) {
        self.apply_fullscreen();
        FULL.set(self.user_full);
        let mut r = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
        let top = self.chrome_h();
        let side = self.side_w(r.right);
        let content = rect(side, top, r.right - side, (r.bottom - top).max(0));
        let resized = content != self.content && !self.minimized;
        if resized {
            self.content = content;
        }
        let (active, min, intro) = (self.active, self.minimized, self.intro.is_some());
        let split_pair = self.split_active();
        let split_bounds = self.split_rects(self.content);
        let cur_split_key = match (split_pair, split_bounds) {
            (Some((li, ri, _)), Some((lr, _, rr))) => Some((self.tabs[li].id, lr, self.tabs[ri].id, rr)),
            _ => None,
        };
        let split_changed = cur_split_key != self.last_split_bounds;
        if split_changed {
            self.last_split_bounds = cur_split_key;
        }
        for (i, t) in self.tabs.iter_mut().enumerate() {
            let target_rect = match (split_pair, split_bounds) {
                (Some((li, _, _)), Some((lr, _, _))) if i == li => Some(lr),
                (Some((_, ri, _)), Some((_, _, rr))) if i == ri => Some(rr),
                (None, _) if i == active => Some(self.content),
                _ => None,
            };
            let on = target_rect.is_some() && t.page == Page::Web && !min && !intro && t.err.is_none();
            let Some(v) = &mut t.view else { continue };
            if let Some(b) = target_rect.filter(|_| on) {
                if resized || !t.shown || split_changed {
                    v.bounds(b);
                }
            }
            if on != t.shown {
                v.show(on);
                if !on && !t.audio && !t.pip && t.downloads == 0 {
                    // Segera beri sinyal target memori rendah saat tab pindah ke latar (tanpa suspend/reload).
                    v.set_low_memory(true);
                }
                t.shown = on;
                t.seen = Instant::now();
            }
        }
        let o = self.omni_rect(r.right);
        let h = self.s(19);
        let (x, w) = (o.left + self.s(34), (o.right - o.left - self.s(72) - self.offer_w).max(0));
        let edit_r = rect(x, o.top + (o.bottom - o.top - h) / 2, w, h);
        unsafe {
            if edit_r != self.last_edit_rect {
                let _ = SetWindowPos(self.edit, None, edit_r.left, edit_r.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                self.last_edit_rect = edit_r;
            }
            let want = !self.bar_hidden();
            if IsWindowVisible(self.edit).as_bool() != want && !min {
                let _ = ShowWindow(self.edit, if want { SW_SHOWNA } else { SW_HIDE });
            }
            // Kotak ketik bersama untuk Find Bar (Ctrl+F) dan filter Riwayat/Bookmark.
            let find_rect = if self.find_bar_visible() {
                let bar_top = self.chrome_h() - self.s(42);
                let fw = self.s(260).min((r.right - self.s(260)).max(self.s(100)));
                let fx = r.right - self.s(18) - self.s(196) - fw;
                Some(rect(fx + self.s(30), bar_top + self.s(12), (fw - self.s(38)).max(0), self.s(19)))
            } else if self.list_filter_visible() {
                let lw = self.s(860).min(self.content.right - self.content.left - self.s(40));
                let lx = self.content.left + (self.content.right - self.content.left - lw) / 2;
                let fy = self.content.top + self.s(14);
                Some(rect(lx + self.s(42), fy + self.s(10), (lw - self.s(64)).max(0), self.s(19)))
            } else {
                None
            };
            if let Some(fr) = find_rect {
                if fr != self.last_find_rect {
                    let _ = SetWindowPos(self.find_edit, None, fr.left, fr.top, (fr.right - fr.left).max(0), (fr.bottom - fr.top).max(0), SWP_NOZORDER | SWP_NOACTIVATE);
                    self.last_find_rect = fr;
                }
                if !IsWindowVisible(self.find_edit).as_bool() && !min {
                    let text = if self.find_bar_visible() { self.find_term.clone() } else { self.list_filter.clone() };
                    self.set_find_edit(&text);
                    let _ = ShowWindow(self.find_edit, SW_SHOWNA);
                }
            } else if IsWindowVisible(self.find_edit).as_bool() {
                let _ = ShowWindow(self.find_edit, SW_HIDE);
            }
        }
        let t = &self.tabs[active];
        let addr = t.address();
        if (t.id != self.shown_url.0 || addr != self.shown_url.1) && !(self.typed && t.id == self.shown_url.0) {
            let owned = addr.to_string();
            self.set_edit(&owned);
            self.shown_url = (t.id, owned);
        }
        let lbl = self.tabs[active].label();
        let suffix = if self.private { " - Velora (Privat)" } else { " - Velora" };
        if self.last_title.len() != lbl.len() + suffix.len()
            || !self.last_title.starts_with(lbl)
            || !self.last_title.ends_with(suffix)
        {
            self.last_title.clear();
            self.last_title.push_str(lbl);
            self.last_title.push_str(suffix);
            let mut wide = Vec::with_capacity(self.last_title.len().min(500));
            for ch in self.last_title.chars() {
                let len = ch.len_utf16();
                if wide.len() + len > 500 {
                    break;
                }
                let mut tmp = [0u16; 2];
                wide.extend_from_slice(ch.encode_utf16(&mut tmp));
            }
            unsafe {
                let _ = SetWindowTextW(self.hwnd, &HSTRING::from_wide(&wide));
            }
        }
    }

    fn apply_fullscreen(&mut self) {
        unsafe {
            if self.full() && self.windowed.is_none() {
                let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
                let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(self.hwnd, &mut wp);
                self.windowed = Some((style, wp));
                let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW.0 as isize));
                let m = mi.rcMonitor;
                let _ = SetWindowPos(self.hwnd, None, m.left, m.top, m.right - m.left, m.bottom - m.top, SWP_NOZORDER | SWP_FRAMECHANGED);
            } else if !self.full() {
                if let Some((style, wp)) = self.windowed.take() {
                    SetWindowLongPtrW(self.hwnd, GWL_STYLE, style);
                    let _ = SetWindowPlacement(self.hwnd, &wp);
                    let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
                }
            }
        }
    }

    fn edit_text(&self) -> String {
        unsafe {
            let n = GetWindowTextLengthW(self.edit).max(0) as usize;
            let mut b = vec![0u16; n + 1];
            let n = GetWindowTextW(self.edit, &mut b) as usize;
            String::from_utf16_lossy(&b[..n])
        }
    }

    fn set_edit(&self, s: &str) {
        SETTING_TEXT.set(true);
        let _ = unsafe { SetWindowTextW(self.edit, &HSTRING::from(s)) };
        SETTING_TEXT.set(false);
    }

    fn show_suggest(&mut self) {
        self.tab_tip = None;
        if self.sugg.is_empty() {
            self.hide_suggest();
            return;
        }
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
            let o = self.omni_rect(r.right);
            let mut p = POINT { x: o.left, y: o.bottom + self.s(2) };
            let _ = ClientToScreen(self.hwnd, &mut p);
            let h = self.s(40) * self.sugg.len() as i32;
            let _ = SetWindowPos(self.popup, Some(HWND_TOP), p.x, p.y, o.right - o.left, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(self.popup), None, false);
        }
    }

    fn hide_suggest(&mut self) {
        self.sugg.clear();
        self.sugg_sel = -1;
        self.tab_tip = None;
        *self.suggbuf.borrow_mut() = None;
        let _ = unsafe { ShowWindow(self.popup, SW_HIDE) };
    }

    fn show_tab_tip(&mut self, id: u64, r: RECT) {
        if !self.sugg.is_empty() || self.pop.is_some() || self.dragging_tab {
            return;
        }
        if self.tab_tip.is_some_and(|(cur, _)| cur == id) {
            return;
        }
        self.tab_tip = Some((id, r));
        let (tw, th) = (self.s(300), self.s(58));
        let mut pt = if self.set.side_tabs {
            POINT { x: r.right + self.s(6), y: r.top }
        } else {
            POINT { x: r.left, y: r.bottom + self.s(6) }
        };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
            let sw = GetSystemMetrics(SM_CXSCREEN);
            let x = pt.x.min(sw - tw - self.s(8)).max(self.s(8));
            let _ = SetWindowPos(self.popup, Some(HWND_TOP), x, pt.y, tw, th, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(self.popup), None, false);
        }
    }

    fn hide_tab_tip(&mut self) {
        if self.tab_tip.take().is_some() && self.sugg.is_empty() {
            *self.suggbuf.borrow_mut() = None;
            let _ = unsafe { ShowWindow(self.popup, SW_HIDE) };
        }
    }

    // ---- tetikus ----

    fn find(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| hit(r, x, y)).map(|h| h.1)
    }

    fn mouse_down(&mut self, x: i32, y: i32, button: u8) {
        self.hide_tab_tip();
        if self.pop.is_some() {
            self.close_pop();
        }
        let h = self.find(x, y);
        match (button, h) {
            (0, Some(Hit::Tab(id))) => {
                if let Some(i) = self.index(id) {
                    if i != self.active {
                        // Jangan pindahkan fokus ke WebView2 dulu agar SetCapture tetap aktif bila pengguna menyeret tab.
                        self.activate_keep_focus(i);
                    }
                }
            }
            (0, Some(Hit::Omni)) => self.focus_url(),
            (0, _) => {
                if self.cur().page != Page::Web {
                    let _ = unsafe { SetFocus(Some(self.hwnd)) };
                }
            }
            (1, Some(Hit::Tab(id) | Hit::TabClose(id) | Hit::TabAudio(id))) => {
                if let Some(i) = self.index(id) {
                    if !self.tabs[i].pinned {
                        self.close(i, false);
                    }
                }
            }
            (1, Some(Hit::Mark(i))) => {
                if let Some(b) = self.marks.get(i) {
                    let u = b.url.clone();
                    self.open_new(&u);
                }
            }
            (2, Some(Hit::Tab(id) | Hit::TabClose(id) | Hit::TabAudio(id))) => {
                let m = self.index(id).is_some_and(|i| self.tabs[i].muted);
                self.modals.push(Modal::TabMenu(id, m));
            }
            (2, Some(Hit::Mark(i))) => self.modals.push(Modal::MarkMenu(i)),
            (2, Some(Hit::Row(i) | Hit::RowDel(i) | Hit::RowEdit(i))) => self.modals.push(Modal::RowMenu(i)),
            (2, Some(Hit::Ext(i, ext::OPEN))) => self.modals.push(Modal::ExtOne(i)),
            _ => {}
        }
        if button == 0 {
            self.pressed = h;
            self.drag_start = Some((x, y));
            self.drag_delta = (0, 0);
            self.dragging_tab = false;
            self.dragging_mark = false;
        }
    }

    fn mouse_up(&mut self, x: i32, y: i32) {
        let p = self.pressed.take();
        let dragged = std::mem::take(&mut self.dragging_tab);
        let dragged_mark = std::mem::take(&mut self.dragging_mark);
        self.drag_start = None;
        self.drag_delta = (0, 0);
        if dragged {
            self.reorder();
            self.session_dirty = true;
            self.save_all();
            self.focus_content();
            return;
        }
        if dragged_mark {
            self.save_marks();
            return;
        }
        if matches!(p, Some(Hit::Tab(_))) {
            self.focus_content();
            return;
        }
        let h = self.find(x, y);
        if p != h {
            return;
        }
        let Some(h) = h else { return };
        match h {
            Hit::Tab(_) | Hit::Omni => {}
            Hit::TabClose(id) => {
                if let Some(i) = self.index(id) {
                    self.close(i, false);
                }
            }
            Hit::TabAudio(id) => self.handle(Ev::Mute(id)),
            Hit::NewTab => self.command(Cmd::NewTab),
            Hit::Back => self.command(Cmd::Back),
            Hit::Forward => self.command(Cmd::Forward),
            Hit::Reload => self.command(Cmd::Reload),
            Hit::Home => self.command(Cmd::Home),
            Hit::Star => self.command(Cmd::Star),
            Hit::Menu => self.modals.push(Modal::MainMenu),
            Hit::Wall => self.modals.push(Modal::WallMenu),
            Hit::ClearHistory => self.modals.push(Modal::ConfirmClearHistory),
            Hit::AddMark => self.open_add_mark(),
            Hit::Group(g) => self.handle(Ev::Collapse(g)),
            Hit::Close => self.command(Cmd::Quit),
            Hit::Max if self.user_full => self.set_full(false),
            Hit::Max | Hit::Min => unsafe {
                let how = match h {
                    Hit::Min => SW_MINIMIZE,
                    _ if IsZoomed(self.hwnd).as_bool() => SW_RESTORE,
                    _ => SW_MAXIMIZE,
                };
                let _ = ShowWindow(self.hwnd, how);
            },
            Hit::Meter => self.modals.push(Modal::Meter),
            Hit::Burn => self.command(Cmd::Burn),
            Hit::Shield => self.modals.push(Modal::ShieldMenu),
            Hit::FindBox => self.focus_find_edit(),
            Hit::FindPrev => self.command(Cmd::FindPrev),
            Hit::FindNext => self.command(Cmd::FindNext),
            Hit::FindCase => self.handle(Ev::FindCase),
            Hit::FindClose => self.close_find(),
            Hit::AllowDel(i) => self.handle(Ev::DelAllow(i)),
            Hit::PermDel(i) => self.handle(Ev::PermDel(i)),
            Hit::CustomBlockDel(i) => self.handle(Ev::DelCustomBlock(i)),
            Hit::AddCustomBlock => self.modals.push(Modal::AddBlockDomain),
            Hit::AudioCtl => self.modals.push(Modal::AudioMenu),
            Hit::Splitter => {}
            Hit::SplitSwap => self.handle(Ev::SwapSplit),
            Hit::SplitClose => self.handle(Ev::ExitSplit),
            Hit::Palette => self.modals.push(Modal::Palette),
            Hit::ZoomReset => self.command(Cmd::ZoomReset),
            Hit::MemSleep(i) => self.handle(Ev::MemSleep(i)),
            Hit::MemDiscard(i) => self.handle(Ev::MemDiscard(i)),
            Hit::AddDl => self.modals.push(Modal::AddDl),
            Hit::DlTurbo => self.cycle_dl_turbo(),
            Hit::DlLimit => self.cycle_dl_limit(),
            Hit::DlQueue => self.cycle_dl_queue(),
            Hit::DlSort => self.toggle_dl_auto_sort(),
            Hit::Media => self.modals.push(Modal::MediaMenu),
            Hit::Vpn => self.modals.push(Modal::VpnMenu),
            Hit::Workspace => self.modals.push(Modal::WsMenu),
            Hit::Nav(i) => {
                self.section = i;
                self.scroll = 0;
            }
            Hit::Set(key, v) => self.set_option(key, v),
            Hit::Downloads => self.open_page(Page::Downloads),
            Hit::Upgrade => self.upgrade(),
            Hit::NoNews => self.news = None,
            Hit::ShieldUpgrade => self.start_shield_update(),
            Hit::NoShieldNews => self.shield_news = false,
            Hit::PickDns => self.handle(Ev::Section(7)),
            Hit::Dl(i, what) => self.dl_act(i, what),
            Hit::Ext(i, what) => self.ext_act(i, what),
            Hit::Intro(how) => self.intro_go(how),
            Hit::Login => self.login(),
            Hit::Logout => {
                self.login = None;
                self.logout();
            }
            Hit::Mark(i) => {
                if let Some(b) = self.marks.get(i) {
                    let u = b.url.clone();
                    self.navigate(&u);
                }
            }
            Hit::Row(i) => self.row_click(i),
            Hit::RowEdit(i) => {
                if self.cur().page == Page::Bookmarks {
                    if let Some(real) = self.list_index(i) {
                        self.handle(Ev::EditBookmark(real));
                    }
                }
            }
            Hit::RowDel(i) => match self.cur().page {
                Page::History => {
                    if let Some(real) = self.list_index(i) {
                        self.handle(Ev::DelHistory(real));
                    }
                }
                Page::Bookmarks => {
                    if let Some(real) = self.list_index(i) {
                        self.handle(Ev::DelBookmark(real));
                    }
                }
                _ => {}
            },
        }
    }

    fn mouse_move(&mut self, x: i32, y: i32, left: bool) -> bool {
        if let (true, Some(Hit::Splitter)) = (left, self.pressed) {
            if let Some((l, r, _)) = self.split {
                let w = (self.content.right - self.content.left).max(1) as f32;
                let ratio = ((x - self.content.left) as f32 / w).clamp(0.25, 0.75);
                self.split = Some((l, r, ratio));
                return true;
            }
        }
        if let (true, Some(Hit::Tab(id))) = (left, self.pressed) {
            if !self.dragging_tab {
                if let Some((sx, sy)) = self.drag_start {
                    // Jangan geser tab sebelum kursor benar-benar diseret melewati ambang 6 px.
                    if (x - sx).abs().max((y - sy).abs()) < self.s(6) {
                        return false;
                    }
                    self.dragging_tab = true;
                }
            }
            if self.dragging_tab {
                if let Some((sx, sy)) = self.drag_start {
                    self.drag_delta = (x - sx, y - sy);
                }
                if let Some(from) = self.index(id) {
                    let from_pinned = self.tabs[from].pinned;
                    let pin_end = self.tabs.iter().filter(|tab| tab.pinned).count();
                    let target = self.hits.iter().rev().find_map(|(r, h)| match *h {
                        Hit::Tab(other_id) if other_id != id => {
                            let to = self.index(other_id)?;
                            if self.tabs[to].pinned != from_pinned {
                                return None;
                            }
                            // Tab biasa tidak boleh menempati slot tab pin di kiri.
                            if !from_pinned && to < pin_end {
                                return None;
                            }
                            let hit_ok = if self.set.side_tabs && !from_pinned {
                                y >= r.top && y < r.bottom
                            } else if self.set.side_tabs {
                                hit(r, x, y)
                            } else {
                                x >= r.left && x < r.right
                            };
                            if !hit_ok {
                                return None;
                            }
                            let crossed = if self.set.side_tabs && !from_pinned {
                                let mid = (r.top + r.bottom) / 2;
                                if to > from { y >= mid } else { y <= mid }
                            } else {
                                let mid = (r.left + r.right) / 2;
                                if to > from { x >= mid } else { x <= mid }
                            };
                            crossed.then_some((to, *r))
                        }
                        _ => None,
                    });
                    if let Some((to, tr)) = target {
                        let own_r = self.hits.iter().rev().find_map(|(r, h)| (*h == Hit::Tab(id)).then_some(*r));
                        let t = self.tabs.remove(from);
                        self.tabs.insert(to, t);
                        self.active = to;
                        if let (Some((sx, sy)), Some(or)) = (self.drag_start, own_r) {
                            let dx = tr.left - or.left;
                            let dy = tr.top - or.top;
                            self.drag_start = Some((sx + dx, sy + dy));
                            self.drag_delta = (x - (sx + dx), y - (sy + dy));
                        }
                    }
                }
                return true;
            }
        }
        // Geser urutan (drag-reorder) bookmark di Bookmark Bar.
        if let (true, Some(Hit::Mark(from))) = (left, self.pressed) {
            if from < self.marks.len() && y < self.chrome_h() + self.s(20) {
                if !self.dragging_mark {
                    if let Some((sx, _)) = self.drag_start {
                        if (x - sx).abs() < self.s(6) {
                            return false;
                        }
                        self.dragging_mark = true;
                    }
                }
                if self.dragging_mark {
                    if let Some((sx, _)) = self.drag_start {
                        self.drag_delta = (x - sx, 0);
                    }
                    let bar_y = self.chrome_h();
                    let target = self.hits.iter().rev().find_map(|(r, h)| match *h {
                        Hit::Mark(to) if to != from && to < self.marks.len() && r.bottom <= bar_y => {
                            if x >= r.left && x < r.right {
                                let mid = (r.left + r.right) / 2;
                                let crossed = if to > from { x >= mid } else { x <= mid };
                                crossed.then_some((to, *r))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    });
                    if let Some((to, tr)) = target {
                        let own_r = self.hits.iter().rev().find_map(|(r, h)| (*h == Hit::Mark(from) && r.bottom <= bar_y).then_some(*r));
                        let m = self.marks.remove(from);
                        self.marks.insert(to, m);
                        self.pressed = Some(Hit::Mark(to));
                        if let (Some((sx, sy)), Some(or)) = (self.drag_start, own_r) {
                            let dx = tr.left - or.left;
                            self.drag_start = Some((sx + dx, sy));
                            self.drag_delta = (x - (sx + dx), 0);
                        }
                    }
                    return true;
                }
            }
        }
        let h = self.find(x, y);
        let changed = h != self.hover;
        self.hover = h;
        if let Some(Hit::Tab(id) | Hit::TabClose(id) | Hit::TabAudio(id)) = h {
            if let Some((r, _)) = self.hits.iter().rev().find(|(_, hit)| *hit == Hit::Tab(id)).copied() {
                self.show_tab_tip(id, r);
            }
        } else {
            self.hide_tab_tip();
        }
        changed
    }

    // ---- halaman daftar ----

    fn row_count(&self) -> usize {
        match self.tabs[self.active].page {
            Page::History | Page::Bookmarks => self.list_rows.len(),
            Page::Memory => self.mem.len(),
            _ => 0,
        }
    }

    /// Judul, keterangan, teks kanan, bisa dihapus.
    fn row(&self, i: usize) -> (String, String, String, bool) {
        let Some(real) = self.list_index(i) else {
            return (String::new(), String::new(), String::new(), false);
        };
        match self.tabs[self.active].page {
            Page::History => {
                let Some(v) = self
                    .history
                    .len()
                    .checked_sub(1)
                    .and_then(|last| last.checked_sub(real))
                    .and_then(|idx| self.history.get(idx))
                else {
                    return (String::new(), String::new(), String::new(), false);
                };
                (v.title.clone(), v.url.clone(), when(v.time), true)
            }
            Page::Bookmarks => {
                let Some(b) = self.marks.get(real) else {
                    return (String::new(), String::new(), String::new(), false);
                };
                (b.title.clone(), b.url.clone(), String::new(), true)
            }
            _ => {
                let Some(m) = self.mem.get(i) else {
                    return (String::new(), String::new(), String::new(), false);
                };
                let title = if m.hosts.is_empty() { tr(&m.name).to_string() } else { m.name.clone() };
                let sub = if m.hosts.is_empty() { String::new() } else { tr("Proses halaman web").to_string() };
                (title, sub, format!("{:.1} MB", m.bytes as f64 / 1048576.0), false)
            }
        }
    }

    fn row_click(&mut self, i: usize) {
        let Some(real) = self.list_index(i) else { return };
        match self.cur().page {
            Page::History => {
                if real < self.history.len() {
                    let u = self.history[self.history.len() - 1 - real].url.clone();
                    self.open_new(&u);
                }
            }
            Page::Bookmarks => {
                if real < self.marks.len() {
                    let u = self.marks[real].url.clone();
                    self.open_new(&u);
                }
            }
            Page::Memory => self.entered_page(),
            _ => {}
        }
    }
}

/// Tanggal menurut bahasa yang dipilih. `short` memakai pola ringkas.
fn date(t: &SYSTEMTIME, short: bool) -> String {
    use windows::Win32::Globalization::{GetDateFormatEx, DATE_LONGDATE, ENUM_DATE_FORMATS_FLAGS};
    let mut b = [0u16; 128];
    let loc = HSTRING::from(lang::code());
    let n = unsafe {
        if short {
            GetDateFormatEx(&loc, ENUM_DATE_FORMATS_FLAGS(0), Some(t), w!("d MMM"), Some(&mut b), None)
        } else {
            GetDateFormatEx(&loc, DATE_LONGDATE, Some(t), None, Some(&mut b), None)
        }
    };
    String::from_utf16_lossy(&b[..(n - 1).max(0) as usize])
}

/// Teks sebuah kontrol jendela.
fn win_text(h: HWND) -> String {
    let mut buf = [0u16; 2048];
    let n = unsafe { GetWindowTextW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

impl Drop for App {
    fn drop(&mut self) {
        EDIT_COLORS.set((COLORREF(0), COLORREF(0), HBRUSH::default()));
        if !self.edit_brush.is_invalid() {
            let _ = unsafe { DeleteObject(self.edit_brush.into()) };
            self.edit_brush = HBRUSH::default();
        }
    }
}

fn when(unix: u64) -> String {
    let ticks = unix.saturating_add(11_644_473_600).saturating_mul(10_000_000);
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut loc) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc);
    }
    format!("{} {:02}:{:02}", date(&loc, true), loc.wHour, loc.wMinute)
}

/// Indeks tab baru: di kanan tab aktif, tanpa masuk ke blok tab pin di kiri.
fn insert_new_tab_at(active: usize, pinned: impl IntoIterator<Item = bool>) -> usize {
    let flags: Vec<bool> = pinned.into_iter().collect();
    if flags.is_empty() {
        return 0;
    }
    let pin_end = flags.iter().filter(|pinned| **pinned).count();
    let active = active.min(flags.len() - 1);
    if flags[active] {
        pin_end
    } else {
        (active + 1).max(pin_end).min(flags.len())
    }
}

/// Ambil `(unix_sekarang, detik_berjalan_hari_ini)` sekali sebelum loop agar halaman Riwayat tidak memanggil syscall waktu ribuan kali per frame.
fn history_time_anchor() -> (u64, u64) {
    let now_s = store::now();
    let today = unsafe { GetLocalTime() };
    let secs_today = today.wHour as u64 * 3600 + today.wMinute as u64 * 60 + today.wSecond as u64;
    (now_s, secs_today)
}

/// Kelompok hari untuk riwayat (`Hari ini`, `Kemarin`, `Minggu ini`, `Lebih lama`).
fn history_bucket_at(unix: u64, now_s: u64, secs_today: u64) -> &'static str {
    let diff = now_s.saturating_sub(unix);
    if diff <= secs_today {
        "Hari ini"
    } else if diff <= secs_today + 86_400 {
        "Kemarin"
    } else if diff <= secs_today + 7 * 86_400 {
        "Minggu ini"
    } else {
        "Lebih lama"
    }
}

/// Hanya yang butuh dialog Windows atau menutup jendela; sisanya digambar sendiri di `ui`.
fn run_modal(m: Modal) {
    match m {
        Modal::PickImage => {
            if let Some(p) = crate::pick_image(MAIN.get()) {
                dispatch(Ev::PickedImage(p));
            }
        }
        Modal::PickCrx => {
            if let Some(p) = crate::pick_crx(MAIN.get()) {
                dispatch(Ev::Ext(ExtEv::InstallCrxFile(p)));
            }
        }
        Modal::PickExtFolder => {
            if let Some(p) = crate::pick_folder(MAIN.get()) {
                dispatch(Ev::Ext(ExtEv::InstallFolder(p)));
            }
        }
        Modal::PickExportBookmarks => {
            if let Some(p) = crate::pick_export_bookmarks(MAIN.get()) {
                dispatch(Ev::ExportBookmarks(p));
            }
        }
        Modal::PickBackupSave => {
            if let Some(p) = crate::pick_backup_save(MAIN.get()) {
                dispatch(Ev::BackupProfile(p));
            }
        }
        Modal::PickBackupOpen => {
            if let Some(p) = crate::pick_backup_open(MAIN.get()) {
                dispatch(Ev::RestoreProfile(p));
            }
        }
        Modal::PickImportBookmarks => {
            if let Some(p) = pick_import_bookmarks(MAIN.get()) {
                dispatch(Ev::Import(p));
            }
        }
        Modal::Msg(t) => unsafe {
            MessageBoxW(Some(MAIN.get()), &HSTRING::from(t), w!("Velora Browser"), MB_OK | MB_ICONINFORMATION);
        },
        Modal::Private => {
            let r = std::env::current_exe().and_then(|e| std::process::Command::new(e).arg("--private").spawn());
            if let Err(e) = r {
                run_modal(Modal::Msg(format!("{}\n\n{e}", tr("Jendela privat gagal dibuka."))));
            }
        }
        Modal::Destroy => {
            let _ = unsafe { DestroyWindow(MAIN.get()) };
        }
        _ => {}
    }
}

/// Dialog pilih berkas bookmark HTML (Netscape) atau JSON Chromium untuk diimpor.
fn pick_import_bookmarks(owner: HWND) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let title = HSTRING::from(tr("Impor bookmark dari berkas"));
    let filter: Vec<u16> = "HTML Bookmarks (*.html;*.htm)\0*.html;*.htm\0Chromium Bookmarks (*.json;*)\0*.json;*\0Semua berkas (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let mut o = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_baru_tidak_masuk_blok_pin() {
        // [pin, pin, biasa] — tab aktif pin, tab baru harus setelah semua pin.
        assert_eq!(insert_new_tab_at(0, [true, true, false]), 2);
        assert_eq!(insert_new_tab_at(1, [true, true, false]), 2);
        // Tab aktif biasa tetap membuka tab baru di kanannya.
        assert_eq!(insert_new_tab_at(2, [true, true, false]), 3);
        assert_eq!(insert_new_tab_at(0, [false, false]), 1);
        assert_eq!(insert_new_tab_at(0, []), 0);
        // Semua tab pin: tab baru jatuh di ujung kanan blok pin.
        assert_eq!(insert_new_tab_at(0, [true, true]), 2);
    }

    #[test]
    fn pintasan() {
        assert_eq!(map_key(VK_T.0, true, false, false), Some(Cmd::NewTab));
        assert_eq!(map_key(VK_T.0, true, true, false), Some(Cmd::Reopen));
        assert_eq!(map_key(VK_T.0, false, false, true), Some(Cmd::Translate));
        assert_eq!(map_key(VK_E.0, true, true, false), Some(Cmd::Burn));
        assert_eq!(map_key(VK_F.0, true, false, false), Some(Cmd::Find));
        assert_eq!(map_key(VK_F3.0, false, false, false), Some(Cmd::FindNext));
        assert_eq!(map_key(VK_F3.0, false, true, false), Some(Cmd::FindPrev));
        assert_eq!(map_key(VK_S.0, true, true, false), Some(Cmd::Split));
        assert_eq!(map_key(VK_P.0, true, true, false), Some(Cmd::Palette));
        assert_eq!(map_key(VK_SPACE.0, true, false, false), Some(Cmd::Palette));
        assert_eq!(map_key(VK_P.0, false, true, true), Some(Cmd::PinTab));
        assert_eq!(map_key(VK_P.0, false, false, true), Some(Cmd::Pip));
        assert_eq!(map_key(VK_F12.0, false, false, false), Some(Cmd::DevTools));
        assert_eq!(map_key(VK_I.0, true, true, false), Some(Cmd::DevTools));
        assert_eq!(map_key(VK_X.0, true, true, false), Some(Cmd::Screenshot));
        assert_eq!(map_key(VK_OEM_PLUS.0, true, false, false), Some(Cmd::ZoomIn));
        assert_eq!(map_key(VK_OEM_MINUS.0, true, false, false), Some(Cmd::ZoomOut));
        assert_eq!(map_key(VK_0.0, true, false, false), Some(Cmd::ZoomReset));
        assert_eq!(map_key(0x39, true, false, false), Some(Cmd::TabN(8)));
        assert_eq!(map_key(VK_T.0, false, false, false), None);
        // AltGr (Ctrl+Alt) dipakai untuk mengetik, bukan pintasan.
        assert_eq!(map_key(VK_D.0, true, false, true), None);
    }

    #[test]
    fn halaman_internal() {
        assert!(Page::from_url("velora://HISTORY/") == Page::History);
        assert!(Page::from_url("velora://pengaturan") == Page::Settings);
        assert!(Page::from_url("madify://pengaturan") == Page::Settings);
        assert!(Page::from_url("velora://ngawur") == Page::Home);
        assert_eq!(cr(0x112233).0, 0x332211);
    }

    #[test]
    fn profil_memori_preset() {
        let d = Settings::default();
        assert_eq!(ui::mem_preset_index(d.mem_limit, d.sleep_secs, d.discard_min), Some(0));
        assert_eq!(ui::mem_preset_index(500, 15, 0), Some(1));
        assert_eq!(ui::mem_preset_index(350, 15, 15), Some(2));
        assert_eq!(ui::mem_preset_index(800, 60, 0), None);
    }
}
