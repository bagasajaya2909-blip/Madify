//! Installer dan uninstaller Velora Browser (berbasis Madify). Satu exe dengan tema bawaan Velora Aurora.
//! Pita aurora di latar mengikuti kemajuan: menyala saat memasang, meredup saat mencopot.
#![windows_subsystem = "windows"]
#![allow(dead_code)]

#[path = "../../src/gfx.rs"]
mod gfx;
#[path = "../../src/lang.rs"]
mod lang;
#[path = "../../src/scene.rs"]
mod scene;
mod work;

use gfx::*;
use lang::tr;
use std::cell::RefCell;
use std::cmp::Ordering::{Equal, Greater, Less};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const W: i32 = 820;
const H: i32 = 590;
const RED: u32 = 0xff22_d3ee;
const GOLD: u32 = 0xff7c_4dff;
const WHITE: u32 = 0xffffff;
const SOFT: u32 = 0xcfe2f5;
const LEVELS: usize = 9;

#[derive(Clone, Copy, PartialEq)]
enum Hit { Close, Lang(usize), Opt(usize), Go, Cancel, Open }

#[derive(Clone, Copy, PartialEq)]
enum Mode { Install, Update, Remove }

#[derive(PartialEq)]
enum Page { Ready, Working, Done, Failed(String) }

enum Note { Step(f32), Status(&'static str), End(Result<PathBuf, String>), Sky(usize, Vec<u32>) }

struct Setup {
    hwnd: HWND,
    dpi: i32,
    mode: Mode,
    page: Page,
    target: Option<PathBuf>,
    lang: usize,
    /// [0] Desktop / Hapus data, [1] Start Menu, [2] Pasang yt-dlp & FFmpeg (opsional).
    opts: [bool; 3],
    media_tools: (bool, bool),
    has_webview: bool,
    work_note: &'static str,
    born: Instant,
    since: Instant,
    /// Kemajuan nyata, dan nilai yang sedang ditampilkan (mengejar dengan halus).
    goal: f32,
    shown: f32,
    end: Option<Result<PathBuf, String>>,
    exe: Option<PathBuf>,
    /// Versi yang sudah terpasang, dan perbandingannya dengan versi di installer ini.
    old: Option<(String, std::cmp::Ordering)>,
    rx: Receiver<Note>,
    tx: std::sync::mpsc::Sender<Note>,
    sky: Vec<Option<Surface>>,
    backbuf: Option<Surface>,
    hits: Vec<(RECT, Hit)>,
    hover: Option<Hit>,
    glow: f32,
    big: Font,
    head: Font,
    bold: Font,
    ui: Font,
    icon: Font,
}

thread_local!(static S: RefCell<Option<Setup>> = const { RefCell::new(None) });

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}
fn bounce(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.7 * t * t * t + 1.7 * t * t
}
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let f = |s: u32| ((a >> s & 255) as f32 + ((b >> s & 255) as f32 - (a >> s & 255) as f32) * t) as u32;
    f(16) << 16 | f(8) << 8 | f(0)
}
fn grow(r: &RECT, d: i32) -> RECT {
    RECT { left: r.left - d, top: r.top - d, right: r.right + d, bottom: r.bottom + d }
}

impl Setup {
    fn s(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    fn start(&mut self) {
        self.page = Page::Working;
        self.since = Instant::now();
        self.work_note = "";
        (self.goal, self.shown) = (0.0, 0.0);
        let (tx, mode, o, lang, target) = (self.tx.clone(), self.mode, self.opts, self.lang, self.target.clone());
        std::thread::spawn(move || {
            let step = |v: f32| {
                let _ = tx.send(Note::Step(v));
            };
            let status = |s: &'static str| {
                let _ = tx.send(Note::Status(s));
            };
            let r = match (mode, target) {
                (Mode::Update, Some(exe)) => work::update(&exe, step),
                (Mode::Remove, _) => work::uninstall(o[0], step),
                _ => work::install(o[0], o[1], o[2], lang, status, step),
            };
            let _ = tx.send(Note::End(r));
        });
    }

    fn open_app(&mut self) {
        if let Some(e) = &self.exe {
            let _ = std::process::Command::new(e).spawn();
        }
        self.quit();
    }

    fn quit(&self) {
        let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }

    /// Satu langkah: terima kabar dari pekerja, geser angka yang tampil.
    fn tick(&mut self) {
        while let Ok(n) = self.rx.try_recv() {
            match n {
                Note::Step(v) => self.goal = v,
                Note::Status(s) => self.work_note = s,
                Note::End(r) => self.end = Some(r),
                Note::Sky(i, px) => {
                    let dc = unsafe { GetDC(Some(self.hwnd)) };
                    self.sky[i] = Some(Surface::from_pixels(dc, &px, self.s(W), self.s(H)));
                    unsafe { ReleaseDC(Some(self.hwnd), dc) };
                }
            }
        }
        if self.page == Page::Working {
            self.shown = (self.shown + 0.022).min(self.goal);
            let failed = matches!(self.end, Some(Err(_)));
            if failed || self.shown >= 1.0 && self.end.is_some() {
                match self.end.take() {
                    Some(Ok(p)) => {
                        self.exe = Some(p);
                        self.media_tools = work::has_media_tools();
                        self.has_webview = work::has_webview();
                        self.page = Page::Done;
                        if self.mode == Mode::Update {
                            self.open_app();
                        }
                    }
                    Some(Err(e)) => self.page = Page::Failed(e),
                    None => {}
                }
                self.since = Instant::now();
            }
        }
        self.glow = if self.hover.is_some() { (self.glow + 0.14).min(1.0) } else { 0.0 };
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn click(&mut self, h: Hit) {
        match h {
            Hit::Close | Hit::Cancel if self.page != Page::Working => self.quit(),
            Hit::Open => self.open_app(),
            Hit::Lang(i) => {
                self.lang = i;
                lang::set(i);
            }
            Hit::Opt(i) => self.opts[i] = !self.opts[i],
            Hit::Go => match (&self.page, self.mode) {
                (Page::Ready | Page::Failed(_), _) => self.start(),
                (Page::Done, Mode::Remove) => self.quit(),
                (Page::Done, _) => self.open_app(),
                _ => {}
            },
            _ => {}
        }
    }

    fn pill(&mut self, c: &Canvas, r: RECT, text: &str, hit: Hit, main: bool) {
        let g = if self.hover == Some(hit) { self.glow } else { 0.0 };
        let half = (r.bottom - r.top) / 2;
        if main {
            c.round2(&grow(&r, self.s(6)), half + self.s(6), ((0x26 as f32 + g * 60.0) as u32) << 24 | RED & WHITE, ((0x26 as f32 + g * 60.0) as u32) << 24 | GOLD & WHITE);
            c.round2(&grow(&r, (g * self.s(2) as f32) as i32), half + self.s(2), RED, GOLD);
        } else {
            c.round(&r, half, 0x70ff_ffff);
            c.round(&grow(&r, -self.s(1)), half - self.s(1), 0xff00_0000 | mix(0x2a1d38, 0x5a4470, g));
        }
        c.text(text, &r, &self.bold, WHITE, CENTER);
        self.hits.push((r, hit));
    }

    /// Pilihan centang dalam pil gelap, terpusat di `cx`.
    fn check(&mut self, c: &Canvas, x: i32, y: i32, w: i32, text: &str, i: usize) {
        let s = |v: i32| v * self.dpi / 96;
        let r = rect(x, y, w, s(40));
        let g = if self.hover == Some(Hit::Opt(i)) { self.glow } else { 0.0 };
        c.round(&r, s(20), 0xb0 << 24 | mix(0x160e20, 0x4a3560, g));
        let b = rect(x + s(10), y + s(10), s(20), s(20));
        if self.opts[i] {
            c.round2(&b, s(7), RED, GOLD);
            c.text("\u{E73E}", &b, &self.icon, WHITE, CENTER);
        } else {
            c.round(&b, s(7), 0x55ff_ffff);
            c.round(&grow(&b, -s(2)), s(5), 0xff1c_1326);
        }
        c.text(text, &RECT { left: b.right + s(10), right: r.right - s(8), ..r }, &self.ui, WHITE, LEFT);
        self.hits.push((r, Hit::Opt(i)));
    }

    fn paint(&mut self, dc: HDC) {
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let (w, h) = (s(W), s(H));
        let buf = match self.backbuf.take() {
            Some(b) if b.w == w && b.h == h => b,
            _ => Surface::new(dc, w, h),
        };
        {
            let c = Canvas::new(buf.dc);
        let all = rect(0, 0, w, h);
        c.fill(&all, 0x080d1e);
        self.hits.clear();
        let t = self.born.elapsed().as_secs_f32();

        // latar: gunung dengan tinggi lava sesuai kemajuan
        let heat = match (self.mode, &self.page) {
            (Mode::Remove, Page::Ready | Page::Failed(_)) => 0.7,
            (Mode::Remove, Page::Working) => 0.7 * (1.0 - self.shown),
            (Mode::Remove, Page::Done) => 0.0,
            (_, Page::Ready | Page::Failed(_)) => 0.15,
            (_, Page::Working) => 0.15 + 0.85 * self.shown,
            (_, Page::Done) => 1.0,
        };
        let want = (heat * (LEVELS - 1) as f32).round() as usize;
        let near = (0..LEVELS).filter(|i| self.sky[*i].is_some()).min_by_key(|i| i.abs_diff(want));
        if let Some(sf) = near.and_then(|i| self.sky[i].as_ref()) {
            sf.copy_to(buf.dc, 0, 0);
        }
        c.shade(&all, ((230.0 - 120.0 * ease(t / 0.9)) as u32) << 24 | 0x060b18);

        // percikan bara; makin panas makin banyak
        let sparks = 14 + (heat * 46.0) as u32;
        for n in 0..sparks {
            let r = |k: u32| ((n * 7919 + k * 104_729) % 1000) as f32 / 1000.0;
            let life = (t * (0.08 + r(1) * 0.14) + r(2)).fract();
            let x = w as f32 * r(3) + (t * (0.6 + r(4)) + r(5) * 6.3).sin() * s(22) as f32;
            let d = s(2) + (r(6) * s(4) as f32) as i32;
            let a = ((life * std::f32::consts::PI).sin() * 200.0) as u32;
            c.round(&rect(x as i32, (h as f32 * (1.05 - life * 1.1)) as i32, d, d), d / 2, a << 24 | mix(RED, GOLD, r(7)));
        }

        // logo dengan cincin kemajuan
        let (cx, cy) = (w / 2, s(168));
        let grow_in = bounce((t - 0.1) / 0.7);
        if t > 0.1 {
            let pulse = 1.0 + (t * 2.2).sin() * 0.03;
            for q in 1..=5 {
                let r = (s(30 + q * 18) as f32 * grow_in * pulse) as i32;
                let col = if self.mode == Mode::Remove && self.page == Page::Done { 0x8a7a9a } else { RED & WHITE };
                c.round(&rect(cx - r, cy - r, r * 2, r * 2), r, 0x14 << 24 | col);
            }
            let d = (s(108) as f32 * grow_in).max(2.0) as i32;
            c.logo(cx - d / 2, cy - d / 2, d);
        }
        if self.page == Page::Working || self.page == Page::Done {
            let r = s(94);
            let ring = rect(cx - r, cy - r, r * 2, r * 2);
            c.arc(&ring, s(6), 0x40ff_ffff, 0.0, 360.0);
            let part = if self.page == Page::Done { 1.0 } else { self.shown };
            if part > 0.0 {
                c.arc(&ring, s(6), GOLD, -90.0, 360.0 * part);
            }
            if self.page == Page::Done {
                // gelombang cahaya saat selesai
                let p = self.since.elapsed().as_secs_f32() / 1.1;
                if p < 1.0 {
                    let r = r + (s(260) as f32 * ease(p)) as i32;
                    c.arc(&rect(cx - r, cy - r, r * 2, r * 2), s(4), (((1.0 - p) * 180.0) as u32) << 24 | GOLD & WHITE, 0.0, 360.0);
                }
            }
        }

        // tulisan
        let gone = self.mode == Mode::Remove;
        let (title, sub): (&str, String) = match (&self.page, self.mode) {
            (Page::Ready, Mode::Remove) => (tr("Copot Velora"), tr("Aplikasi dan pintasannya akan dihapus dari komputer ini").into()),
            (Page::Ready, _) => match &self.old {
                None => (tr("Pasang Velora"), tr("Browser ringan yang ditulis dengan Rust").into()),
                Some((v, o)) => {
                    let new = env!("CARGO_PKG_VERSION");
                    let v: &str = if v.is_empty() { "?" } else { v };
                    match o {
                        Less => (tr("Perbarui Velora"), lang::trf("Versi {} terpasang, versi {} siap dipasang", &[&v, &new])),
                        Equal => (tr("Velora sudah terpasang"), lang::trf("Versi {}, sama dengan installer ini", &[&v])),
                        Greater => (tr("Velora sudah terpasang"), lang::trf("Versi {} lebih baru dari installer ini ({})", &[&v, &new])),
                    }
                }
            },
            (Page::Working, Mode::Remove) => (tr("Mencopot Velora…"), format!("{:.0}%", self.shown * 100.0)),
            (Page::Working, Mode::Update) => (tr("Memperbarui Velora…"), format!("{:.0}%", self.shown * 100.0)),
            (Page::Working, _) if !self.work_note.is_empty() => (tr(self.work_note), format!("{:.0}%", self.shown * 100.0)),
            (Page::Working, _) if self.old.is_some() => (tr("Memperbarui Velora…"), format!("{:.0}%", self.shown * 100.0)),
            (Page::Working, _) => (tr("Menyiapkan Velora…"), format!("{:.0}%", self.shown * 100.0)),
            (Page::Done, Mode::Remove) => (
                tr("Velora sudah dicopot"),
                if self.opts[0] { tr("Terima kasih sudah memakai Velora") } else { tr("Data kamu tetap disimpan di komputer ini") }.into(),
            ),
            (Page::Done, _) => {
                let (yt, ff) = self.media_tools;
                let msg = if !self.has_webview {
                    tr("Perlu WebView2 Runtime dari Microsoft untuk membuka situs")
                } else if yt && ff {
                    tr("Velora, yt-dlp & FFmpeg siap dipakai")
                } else {
                    tr("Velora siap! Pasang yt-dlp & FFmpeg nanti untuk unduh YouTube HD/MP3")
                };
                (tr("Velora siap dipakai"), msg.into())
            }
            (Page::Failed(e), _) => (if gone { tr("Pencopotan gagal") } else { tr("Pemasangan gagal") }, tr(e).into()),
        };
        let p = ease((t - 0.35) / 0.6);
        let dy = (s(22) as f32 * (1.0 - p)) as i32;
        if p > 0.0 {
            c.text(title, &rect(0, s(282) + dy, w, s(48)), &self.big, mix(0x1a1020, WHITE, p), CENTER);
            let f = if self.page == Page::Working { &self.head } else { &self.ui };
            c.text(&sub, &rect(s(20), s(330) + dy, w - s(40), s(28)), f, mix(0x1a1020, SOFT, p), CENTER);
        }

        // pilihan dan tombol
        if p > 0.4 {
            match (&self.page, self.mode) {
                (Page::Ready, Mode::Remove) => {
                    let text = tr("Hapus juga bookmark, riwayat, dan pengaturan");
                    let ow = c.text_width(text, &self.ui) + s(60);
                    self.check(&c, cx - ow / 2, s(374), ow, text, 0);
                    self.pill(&c, rect(cx - s(206), s(440), s(200), s(48)), tr("Copot"), Hit::Go, true);
                    self.pill(&c, rect(cx + s(6), s(440), s(200), s(48)), tr("Tidak jadi"), Hit::Cancel, false);
                }
                (Page::Ready, _) if self.old.is_some() => {
                    // Sudah terpasang: perbarui bila lebih lama, selain itu cukup dibuka.
                    let (yt, ff) = self.media_tools;
                    let dep_y = s(370);
                    if yt && ff {
                        c.text(tr("✓ yt-dlp & FFmpeg sudah terpasang (Unduh Media siap)"), &rect(s(20), dep_y + s(8), w - s(40), s(24)), &self.ui, 0x8ee6b0, CENTER);
                    } else {
                        let dep_lbl = match (yt, ff) {
                            (false, false) => tr("Pasang yt-dlp & FFmpeg (untuk unduh YouTube HD/MP3)"),
                            (false, true) => tr("Pasang yt-dlp (untuk unduh YouTube/Sosmed)"),
                            _ => tr("Pasang FFmpeg (untuk gabung video HD & MP3)"),
                        };
                        let dw = (c.text_width(dep_lbl, &self.ui) + s(60)).min(w - s(40));
                        self.check(&c, cx - dw / 2, dep_y, dw, dep_lbl, 2);
                    }
                    let less = matches!(self.old, Some((_, Less)));
                    let newer = matches!(self.old, Some((_, Greater)));
                    let (go, open) = (rect(cx - s(206), s(434), s(200), s(48)), rect(cx + s(6), s(434), s(200), s(48)));
                    if newer {
                        self.pill(&c, rect(cx - s(110), s(434), s(220), s(48)), tr("Buka Velora"), Hit::Open, true);
                    } else if less {
                        self.pill(&c, go, tr("Perbarui"), Hit::Go, true);
                        self.pill(&c, open, tr("Buka Velora"), Hit::Open, false);
                    } else {
                        self.pill(&c, go, tr("Buka Velora"), Hit::Open, true);
                        self.pill(&c, open, tr("Pasang ulang"), Hit::Go, false);
                    }
                }
                (Page::Ready, _) => {
                    let (a, b) = (tr("Pintasan di desktop"), tr("Pintasan di menu Start"));
                    let (aw, bw) = (c.text_width(a, &self.ui) + s(60), c.text_width(b, &self.ui) + s(60));
                    let x = cx - (aw + bw + s(12)) / 2;
                    self.check(&c, x, s(368), aw, a, 0);
                    self.check(&c, x + aw + s(12), s(368), bw, b, 1);
                    let (yt, ff) = self.media_tools;
                    if yt && ff {
                        c.text(tr("✓ yt-dlp & FFmpeg sudah terpasang (Unduh Media siap)"), &rect(s(20), s(418), w - s(40), s(24)), &self.ui, 0x8ee6b0, CENTER);
                    } else {
                        let dep_lbl = match (yt, ff) {
                            (false, false) => tr("Pasang yt-dlp & FFmpeg (untuk unduh YouTube HD/MP3)"),
                            (false, true) => tr("Pasang yt-dlp (untuk unduh YouTube/Sosmed)"),
                            _ => tr("Pasang FFmpeg (untuk gabung video HD & MP3)"),
                        };
                        let dw = (c.text_width(dep_lbl, &self.ui) + s(60)).min(w - s(40));
                        self.check(&c, cx - dw / 2, s(416), dw, dep_lbl, 2);
                    }
                    self.pill(&c, rect(cx - s(110), s(476), s(220), s(48)), tr("Pasang sekarang"), Hit::Go, true);
                }
                (Page::Done, Mode::Remove) => self.pill(&c, rect(cx - s(100), s(420), s(200), s(48)), tr("Tutup"), Hit::Go, true),
                (Page::Done, _) => self.pill(&c, rect(cx - s(110), s(420), s(220), s(48)), tr("Buka Velora"), Hit::Go, true),
                (Page::Failed(_), _) => self.pill(&c, rect(cx - s(100), s(420), s(200), s(48)), tr("Coba lagi"), Hit::Go, true),
                _ => {}
            }
        }

        // pilihan bahasa di kiri atas, tombol tutup di kanan atas
        if self.page == Page::Ready {
            let mut x = s(20);
            for (i, (name, _)) in lang::LANGS.iter().enumerate() {
                let lw = c.text_width(name, &self.ui) + s(24);
                let r = rect(x, s(18), lw, s(30));
                if self.lang == i {
                    c.round2(&r, s(15), RED, GOLD);
                } else {
                    let g = if self.hover == Some(Hit::Lang(i)) { self.glow } else { 0.0 };
                    c.round(&r, s(15), ((90.0 + g * 90.0) as u32) << 24 | 0x1c1326);
                }
                c.text(name, &r, &self.ui, WHITE, CENTER);
                self.hits.push((r, Hit::Lang(i)));
                x += lw + s(6);
            }
        }
        if self.page != Page::Working {
            let r = rect(w - s(50), s(16), s(34), s(34));
            let g = if self.hover == Some(Hit::Close) { self.glow } else { 0.0 };
            c.round(&r, s(17), ((90.0 + g * 140.0) as u32) << 24 | mix(0x1c1326, 0xe0263c, g));
            c.text("\u{E8BB}", &r, &self.icon, WHITE, CENTER);
            self.hits.push((r, Hit::Close));
        }
        c.text(concat!("Velora Browser ", env!("CARGO_PKG_VERSION"), "  ·  Based on Madify"), &rect(0, h - s(34), w, s(24)), &self.ui, 0x8ea4be, CENTER);
        drop(c);
        }
        buf.copy_to(dc, 0, 0);
        self.backbuf = Some(buf);
    }

    fn at(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| hit(r, x, y)).map(|(_, h)| *h)
    }
}

fn with(f: impl FnOnce(&mut Setup)) {
    S.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            if let Some(s) = s.as_mut() {
                f(s);
            }
        }
    });
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                with(|s| s.paint(dc));
                let _ = EndPaint(hwnd, &ps);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_TIMER => with(|s| s.tick()),
            WM_MOUSEMOVE => with(|s| {
                let h = s.at(x, y);
                if h != s.hover {
                    (s.hover, s.glow) = (h, 0.0);
                }
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }),
            WM_MOUSELEAVE => with(|s| s.hover = None),
            WM_LBUTTONDOWN => {
                // Area kosong menggeser jendela.
                let mut empty = false;
                with(|s| empty = s.at(x, y).is_none());
                if empty {
                    let _ = ReleaseCapture();
                    SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
                }
            }
            WM_LBUTTONUP => with(|s| {
                if let Some(h) = s.at(x, y) {
                    s.click(h);
                }
            }),
            WM_KEYDOWN => with(|s| match VIRTUAL_KEY(wp.0 as u16) {
                VK_RETURN if s.mode != Mode::Remove || s.page == Page::Done => {
                    let open = s.page == Page::Ready && matches!(s.old, Some((_, Equal | Greater)));
                    s.click(if open { Hit::Open } else { Hit::Go });
                }
                VK_ESCAPE => s.click(Hit::Cancel),
                _ => {}
            }),
            WM_CLOSE => {
                // Pekerjaan yang sedang berjalan tidak dipotong di tengah.
                let mut busy = false;
                with(|s| busy = s.page == Page::Working);
                if !busy {
                    let _ = DestroyWindow(hwnd);
                }
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    LRESULT(0)
}

/// Tanpa jendela, untuk WinGet dan skrip. 0 berhasil, 1 gagal, 2 Madify sedang terbuka, 3 yang terpasang lebih baru.
fn run_silent(mode: Mode, target: Option<PathBuf>) -> i32 {
    let done = match mode {
        Mode::Remove => work::uninstall(false, |_| ()),
        Mode::Update => work::update(&target.unwrap_or_default(), |_| ()),
        Mode::Install => {
            let old = work::installed();
            if old.as_ref().is_some_and(|(_, v)| work::order(v) > work::order(env!("CARGO_PKG_VERSION"))) {
                return 3;
            }
            // Seperti di jendela: pemasangan ulang tidak membuat pintasan yang mungkin sengaja dihapus.
            work::install(old.is_none(), old.is_none(), false, 0, |_| (), |_| ())
        }
    };
    match done {
        Ok(_) => 0,
        Err(e) if e == work::BUSY => 2,
        Err(_) => 1,
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let has = |n: &str| args.iter().position(|a| a == n);
    let mode = if has("--uninstall").is_some() { Mode::Remove } else if has("--update").is_some() { Mode::Update } else { Mode::Install };
    let silent = args.iter().any(|a| a.eq_ignore_ascii_case("--silent") || a.eq_ignore_ascii_case("/S"));
    if silent {
        std::process::exit(run_silent(mode, has("--update").and_then(|i| args.get(i + 1)).map(PathBuf::from)));
    }
    if mode == Mode::Remove && work::move_to_temp() {
        return;
    }
    let target = has("--update").and_then(|i| args.get(i + 1)).map(PathBuf::from);
    // Uninstaller dan pembaruan memakai bahasa yang dipilih di Madify.
    let lang = [target.as_ref().and_then(|t| Some(t.parent()?.join("data"))), Some(work::data())]
        .into_iter()
        .flatten()
        .find_map(|d| std::fs::read_to_string(d.join("pengaturan.json")).ok())
        .and_then(|t| {
            let digits: String = t.split("\"lang\":").nth(1)?.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<usize>().ok()
        })
        .map(|n| n.min(lang::LANGS.len().saturating_sub(1)))
        .unwrap_or(0);
    lang::set(lang);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        startup();
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = w!("VeloraSetup");
        RegisterClassW(&WNDCLASSW {
            hInstance: inst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(inst), PCWSTR(1 as _)).unwrap_or_default(),
            lpszClassName: class,
            lpfnWndProc: Some(proc),
            style: CS_DROPSHADOW,
            ..Default::default()
        });
        let dpi = (GetDpiForSystem() as i32).max(96);
        let (w, h) = (W * dpi / 96, H * dpi / 96);
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let title = HSTRING::from(tr(if mode == Mode::Remove { "Copot Velora" } else { "Pasang Velora" }));
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_APPWINDOW, class, &title, WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
            (sw - w) / 2, (sh - h) / 2, w, h, None, None, Some(inst), None,
        ) else { return };
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, 4);
        let (tx, rx) = channel();
        // Latar dilukis di thread lain, mulai dari yang pertama tampil.
        let sky = tx.clone();
        let first = if mode == Mode::Remove { 6 } else { 1 };
        std::thread::spawn(move || {
            let mut order: Vec<usize> = (0..LEVELS).collect();
            order.sort_by_key(|i| i.abs_diff(first));
            for i in order {
                let px = scene::render(0, i as f32 / (LEVELS - 1) as f32, 3, w as usize, h as usize);
                if sky.send(Note::Sky(i, px)).is_err() {
                    return;
                }
            }
        });
        let found = if mode == Mode::Install { work::installed() } else { None };
        let old = found.as_ref().map(|(_, v)| (v.clone(), work::order(v).cmp(&work::order(env!("CARGO_PKG_VERSION")))));
        let exe = found.map(|f| f.0);
        // Pemasangan ulang tidak membuat pintasan baru yang mungkin sengaja sudah dihapus.
        let shortcuts = mode == Mode::Install && old.is_none();
        let media_tools = work::has_media_tools();
        let want_media = mode == Mode::Install && (!media_tools.0 || !media_tools.1);
        let f = |px: i32, weight: i32, icon: bool| Font::new(px * dpi / 96, weight, icon);
        S.set(Some(Setup {
            hwnd, dpi, mode, page: Page::Ready, target, lang,
            opts: [shortcuts, shortcuts, want_media],
            media_tools,
            has_webview: work::has_webview(),
            work_note: "",
            born: Instant::now(), since: Instant::now(), goal: 0.0, shown: 0.0, end: None, exe, old, rx, tx,
            sky: (0..LEVELS).map(|_| None).collect(), backbuf: None, hits: vec![], hover: None, glow: 0.0,
            big: f(32, 300, false), head: f(18, 400, false), bold: f(14, 400, false), ui: f(13, 400, false), icon: f(11, 400, true),
        }));
        if mode == Mode::Update {
            with(|s| s.start());
        }
        SetTimer(Some(hwnd), 1, 16, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        S.set(None);
    }
    if mode == Mode::Remove {
        work::forget_self();
    }
}
