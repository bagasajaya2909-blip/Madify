//! Semua yang terlihat: toolbar, home page, pengaturan, daftar, menu, dan dialog.
//! Tidak ada widget bawaan Windows di sini kecuali kotak ketik alamat.
use super::*;

/// Tema: nama, dua ujung gradasi, dan warna khas untuk bar, kartu, serta latar.
pub const THEMES: [(&str, u32, u32, u32); 12] = [
    ("Velora", 0x22d3ee, 0x7c4dff, 0x4f6bff),
    ("Api", 0xe02a55, 0xffa63a, 0x7a55b0),
    ("Ungu", 0x7b3cff, 0xff6ac8, 0x7b3cff),
    ("Laut", 0x2468ff, 0x2ee6d0, 0x2468d0),
    ("Hutan", 0x12996a, 0xb6e34a, 0x1a9a62),
    ("Emas", 0xb4631a, 0xffdc80, 0xb88020),
    ("Mawar", 0xff2f74, 0xffa9a0, 0xe03a78),
    ("Es", 0x1c8fd6, 0x9be8ff, 0x4aa8d8),
    ("Neon", 0xff2bd6, 0x22e0ff, 0x9a2be8),
    ("Senja", 0xf0562a, 0x9a4dff, 0xc84a60),
    ("Matcha", 0x5a8f3c, 0xd9e8a0, 0x7a9a4a),
    ("Grafit", 0x5a6472, 0xb9c2cf, 0x78828f),
];

/// Server DNS terenkripsi (DoH): nama, keterangan, alamat. Yang pertama bawaan sistem, terakhir alamat sendiri.
pub const DNS: [(&str, &str, &str); 8] = [
    ("Sistem", "Ikut pengaturan Windows", ""),
    ("Google", "8.8.8.8", "https://dns.google/dns-query"),
    ("Cloudflare", "1.1.1.1", "https://cloudflare-dns.com/dns-query"),
    ("Quad9", "Blokir situs berbahaya", "https://dns.quad9.net/dns-query"),
    ("AdGuard", "Blokir iklan", "https://dns.adguard-dns.com/dns-query"),
    ("OpenDNS", "208.67.222.222", "https://doh.opendns.com/dns-query"),
    ("CleanBrowsing", "Aman untuk keluarga", "https://doh.cleanbrowsing.org/doh/family-filter/"),
    ("Alamat sendiri", "", ""),
];

const SECTIONS: [(&str, &str, &str); 9] = [
    ("Tampilan", "Wallpaper, warna, dan tema", "\u{E790}"),
    ("Khas Velora", "Fitur unggulan di Velora", "\u{ECAD}"),
    ("Performa", "Memori dan tab yang tidur", "\u{EC4A}"),
    ("Privasi", "Iklan, pelacak, dan jejak", "\u{EA18}"),
    ("Umum", "Bahasa, pencarian, dan penyimpanan", "\u{E713}"),
    ("Pintasan", "Semua tombol cepat", "\u{E765}"),
    ("Akun", "Profil kamu di Velora", "\u{E77B}"),
    ("DNS", "Server alamat yang dipakai Velora", "\u{E774}"),
    ("Tentang", "Versi dan mesin", "\u{E946}"),
];

// Kunci pengaturan yang dibawa Hit::Set.
const WALL: u8 = 0;
const ACCENT: u8 = 1;
const MODE: u8 = 2;
const SLEEP: u8 = 3;
const DISCARD: u8 = 4;
pub(super) const ENGINE: u8 = 5;
const TOGGLE: u8 = 6;
const BUTTON: u8 = 7;
const LIMIT: u8 = 8;
const BURN: u8 = 9;
pub(super) const LANG: u8 = 10;
const DNSKEY: u8 = 11;
const PRESET: u8 = 12;
const TRACK: u8 = 13;
const PROCLIM: u8 = 14;
const GPUMODE: u8 = 15;

const SLEEPS: [u64; 4] = [15, 30, 60, 300];
const DISCARDS: [u64; 4] = [0, 5, 15, 30];
const LIMITS: [u64; 5] = [0, 350, 500, 800, 1500];
const BURNS: [u64; 4] = [5, 10, 30, 60];
const PROC_LIMITS: [u8; 4] = [0, 2, 3, 5];
/// Preset memori sekali klik: (batas MB, tidur detik, lepas menit).
const MEM_PRESETS: [(u64, u64, u64); 3] = [
    (800, 30, 0),  // Seimbang (tanpa reload)
    (500, 15, 0),  // Hemat RAM (tanpa reload)
    (350, 15, 15), // Super Hemat (lepas 15 mnt)
];

pub(crate) fn mem_preset_index(mem_limit: u64, sleep_secs: u64, discard_min: u64) -> Option<usize> {
    MEM_PRESETS.iter().position(|&p| p == (mem_limit, sleep_secs, discard_min))
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Row,
    /// Pita bergradasi di puncak menu utama.
    Banner,
    /// Ubin cepat; yang berurutan berbagi satu baris.
    Tile,
    /// Tombol zoom; yang berurutan berbagi satu baris dan tidak menutup menu.
    Zoom,
}

pub struct Item {
    look: Look,
    glyph: &'static str,
    text: String,
    key: &'static str,
    on: bool,
    ev: Option<Ev>,
}

enum Kind {
    Menu(Vec<Item>),
    /// Teks, label tombol utama, aksi, dan apakah ada tombol Batal.
    Ask(String, &'static str, Option<Ev>, bool),
    /// Dialog permintaan izin situs (kamera, mikrofon, lokasi, notifikasi, papan klip).
    AskPerm(String),
    /// Dialog tambah atau edit bookmark manual, dengan dua kotak isian.
    AddMark { title: HWND, url: HWND, edit_idx: Option<usize> },
    /// Dialog ganti nama grup tab, dengan satu kotak isian.
    Rename { edit: HWND, group: u8 },
    /// Dialog buat atau ganti nama ruang kerja (Workspace).
    WsEdit { edit: HWND, target: Option<usize> },
    /// Dialog tambah atau ganti tautan unduhan Turbo ala IDM.
    AddDl { edit: HWND, refresh_idx: Option<usize> },
    /// Dialog tambah domain ke daftar blokir iklan kustom.
    AddBlock { edit: HWND },
    /// Dialog atur proxy kustom (HTTP / SOCKS5) untuk Velora VPN.
    VpnProxy { edit: HWND },
    /// Command Palette / Quick Tab Switcher.
    Palette { edit: HWND, items: Vec<Item> },
}

pub struct Pop {
    kind: Kind,
    sel: i32,
    tag: u8,
    w: i32,
    h: i32,
}

pub fn lerp(a: u32, b: u32, t: f32) -> u32 {
    let f = |s: u32| {
        let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32);
        ((x + (y - x) * t.clamp(0.0, 1.0)) as u32) << s
    };
    f(16) | f(8) | f(0)
}

pub(super) const fn op(c: u32) -> u32 {
    0xff00_0000 | c
}

pub(super) fn inset(r: &RECT, d: i32) -> RECT {
    RECT { left: r.left + d, top: r.top + d, right: r.right - d, bottom: r.bottom - d }
}

impl App {
    pub(super) fn grad(&self) -> (u32, u32) {
        let a = THEMES[self.set.accent.min(THEMES.len() - 1)];
        (op(a.1), op(a.2))
    }
    /// Warna aksen polos untuk teks dan ikon.
    pub(super) fn ac(&self) -> u32 {
        let (a, b) = self.grad();
        lerp(a & 0xffffff, b & 0xffffff, if self.dark { 0.7 } else { 0.15 })
    }
    pub(super) fn glow(&self, h: Hit) -> f32 {
        self.anim.get(&h).copied().unwrap_or(0.0)
    }

    // ---- animasi ----

    fn toggles(&self) -> [bool; 17] {
        [
            self.set.adblock,
            self.set.bookmark_bar,
            self.set.restore,
            self.set.live_wall,
            self.set.updates,
            self.set.side_tabs,
            self.set.https_only,
            self.set.strip_tracking,
            self.set.autofill,
            self.set.save_pass,
            self.set.status_bar,
            self.set.ram_cache,
            self.set.sleep_pinned,
            self.set.smart_discard,
            self.set.search_suggest,
            self.set.auto_clean_cache,
            self.set.auto_prune_history,
        ]
    }

    pub(super) fn moving(&self) -> bool {
        !self.minimized && (self.easing() || (!self.bar_hidden() && self.tabs.iter().any(|t| t.loading)))
    }
    /// Ada tombol atau sakelar yang sedang berubah.
    pub(super) fn easing(&self) -> bool {
        self.intro_moving()
            || self.hover.is_some_and(|h| self.glow(h) < 1.0)
            || self.anim.keys().any(|h| Some(*h) != self.hover)
            || self.toggles().iter().zip(self.tog).any(|(t, v)| v != *t as u8 as f32)
    }

    /// Satu langkah animasi. Timer hanya hidup selama ada yang bergerak.
    pub(super) fn step(&mut self) {
        if let Some(h) = self.hover {
            self.anim.entry(h).or_insert(0.0);
        }
        let hover = self.hover;
        self.anim.retain(|h, v| {
            let to = if Some(*h) == hover { 1.0 } else { 0.0 };
            *v += (to - *v) * 0.34;
            if (to - *v).abs() < 0.03 {
                *v = to;
            }
            *v > 0.0
        });
        let on = self.toggles();
        for (v, t) in self.tog.iter_mut().zip(on) {
            let to = t as u8 as f32;
            *v += (to - *v) * 0.30;
            if (to - *v).abs() < 0.03 {
                *v = to;
            }
        }
        self.spin = (self.spin + if self.anim_ms > 20 { 14.0 } else { 7.0 }) % 360.0;
    }

    // ---- komponen ----

    /// Lebar toolbar. Dengan tab vertikal, tombol jendela dan celah untuk menggeser ikut di baris ini.
    fn bar_w(&self, w: i32) -> i32 {
        if self.set.side_tabs { w - self.s(138 + 32) } else { w }
    }

    fn audio_w(&self) -> i32 {
        if self.tabs.iter().any(|t| t.audio) { self.s(38) } else { 0 }
    }

    fn vpn_w(&self) -> i32 {
        self.s(90)
    }

    pub(super) fn omni_rect(&self, w: i32) -> RECT {
        let x = self.s(166);
        let w = self.bar_w(w);
        rect(x, self.s(47) - self.lift(), (w - x - self.s(162) - self.dl_pill_w(w) - self.vpn_w() - self.ext_w() - self.audio_w()).max(self.s(60)), self.s(34))
    }

    pub(super) fn button(&mut self, c: &Canvas, r: RECT, glyph: &str, h: Hit, enabled: bool, color: Option<u32>) {
        let k = self.col();
        if enabled {
            let g = self.glow(h);
            if g > 0.0 {
                let press = if self.pressed == Some(h) { self.s(2) } else { 0 };
                c.round(&inset(&r, press), self.s(11), ((g * 255.0) as u32) << 24 | k.hover);
            }
            self.hits.push((r, h));
        }
        let fg = if enabled { lerp(color.unwrap_or(k.text), self.ac(), self.glow(h) * 0.55) } else { lerp(k.bar, k.dim, 0.45) };
        c.text(glyph, &r, &self.fonts.icon, fg, CENTER);
    }

    /// Ikon satu ekstensi tersemat di toolbar: latar saat disorot, lalu ikon aslinya.
    pub(super) fn paint_ext_pin(&mut self, c: &Canvas, r: RECT, i: usize, on: bool) {
        let k = self.col();
        let hit = Hit::Ext(i, super::ext::OPEN);
        let g = self.glow(hit);
        if g > 0.0 {
            let press = if self.pressed == Some(hit) { self.s(2) } else { 0 };
            c.round(&inset(&r, press), self.s(11), ((g * 255.0) as u32) << 24 | k.hover);
        }
        self.hits.push((r, hit));
        let cy = (r.top + r.bottom) / 2;
        let d = self.s(20);
        let ir = rect(r.left + (r.right - r.left - d) / 2, cy - d / 2, d, d);
        match self.ext_icon(i) {
            Some(m) => c.image_round(m, &ir, self.s(5)),
            None => c.text("\u{EA86}", &r, &self.fonts.icon, if on { k.text } else { k.dim }, CENTER),
        }
        // Ekstensi yang dimatikan tampil redup.
        if !on {
            c.round(&ir, self.s(5), 0x9e << 24 | (k.bar & 0xffffff));
        }
    }

    /// Tombol pil. `main` memakai gradasi aksen.
    pub(super) fn pill(&mut self, c: &Canvas, r: RECT, glyph: &str, text: &str, h: Hit, main: bool) {
        let text = tr(text);
        let k = self.col();
        let g = self.glow(h);
        let (a, b) = self.grad();
        let rad = (r.bottom - r.top) / 2;
        let r = if self.pressed == Some(h) { inset(&r, self.s(1)) } else { r };
        if main {
            if g > 0.0 {
                let e = self.s(3);
                c.round2(&inset(&r, -e), rad + e, ((g * 78.0) as u32) << 24 | a & 0xffffff, ((g * 78.0) as u32) << 24 | b & 0xffffff);
            }
            c.round2(&r, rad, a, b);
            c.ring(&r, rad, 1, 0x38ffffff, 0x22ffffff);
        } else {
            let fill = op(lerp(k.field, k.hover, 0.35 + g * 0.65));
            let rim = if g > 0.0 { op(lerp(k.hover, self.ac(), g * 0.55)) } else { k.border };
            c.glass_card(&r, rad, fill, rim);
        }
        let fg = if main { 0xffffff } else { k.text };
        let tw = c.text_width(text, &self.fonts.semi);
        let gw = if glyph.is_empty() { 0 } else { self.s(24) };
        let x = (r.left + r.right - tw - gw) / 2;
        if gw > 0 {
            c.text(glyph, &rect(x, r.top, self.s(16), r.bottom - r.top), &self.fonts.icon, fg, CENTER);
        }
        c.text(text, &rect(x + gw, r.top, tw + self.s(4), r.bottom - r.top), &self.fonts.semi, fg, LEFT);
        self.hits.push((r, h));
    }

    pub(super) fn toggle(&self, c: &Canvas, right: i32, cy: i32, i: usize) {
        let k = self.col();
        let (s, v) = (|n: i32| self.s(n), self.tog[i]);
        let r = rect(right - s(46), cy - s(13), s(46), s(26));
        c.round(&r, s(13), op(lerp(k.hover, k.dim, 0.35)));
        let (a, b) = self.grad();
        let al = ((v * 255.0) as u32) << 24;
        c.round2(&r, s(13), al | a & 0xffffff, al | b & 0xffffff);
        let x = r.left + s(3) + (s(20) as f32 * v) as i32;
        c.round(&rect(x, r.top + s(4), s(20), s(20)), s(10), 0x33000000);
        c.round(&rect(x, r.top + s(3), s(20), s(20)), s(10), 0xffff_ffff);
    }

    /// Pilihan bersegmen. Mengembalikan tepi kirinya.
    pub(super) fn segments(&mut self, c: &Canvas, right: i32, cy: i32, labels: &[&str], sel: usize, key: u8) -> i32 {
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let ws: Vec<i32> = labels.iter().map(|l| c.text_width(tr(l), &self.fonts.semi) + s(26)).collect();
        let total: i32 = ws.iter().sum::<i32>() + s(8);
        let r = rect(right - total, cy - s(18), total, s(36));
        c.glass_card(&r, s(18), op(k.page), k.border);
        let mut x = r.left + s(4);
        let (a, b) = self.grad();
        for (i, l) in labels.iter().enumerate() {
            let h = Hit::Set(key, i as u8);
            let p = rect(x, r.top + s(4), ws[i], s(28));
            let g = self.glow(h);
            if i == sel {
                c.round2(&p, s(14), a, b);
                c.ring(&p, s(14), 1, 0x36ffffff, 0x1effffff);
            } else if g > 0.0 {
                c.round(&p, s(14), ((g * 220.0) as u32) << 24 | k.hover);
            }
            c.text(tr(l), &p, &self.fonts.semi, if i == sel { 0xffffff } else { lerp(k.dim, k.text, g) }, CENTER);
            self.hits.push((p, h));
            x += ws[i];
        }
        r.left
    }

    pub(super) fn card(&self, c: &Canvas, r: &RECT, g: f32) {
        let k = self.col();
        let fill = op(lerp(k.field, k.hover, g * 0.35));
        let rim = if g > 0.0 {
            let al = (0x24u32 + (g * 90.0) as u32).min(0xff);
            al << 24 | (lerp(k.hover, self.ac(), 0.7) & 0xffffff)
        } else {
            k.border
        };
        c.glass_card(r, self.s(16), fill, rim);
    }

    /// Ikon dalam kotak bulat berwarna aksen transparan.
    pub(super) fn chip(&self, c: &Canvas, x: i32, cy: i32, d: i32, glyph: &str) {
        let (a, b) = self.grad();
        let r = rect(x, cy - d / 2, d, d);
        c.round2(&r, d / 3, 0x38 << 24 | a & 0xffffff, 0x38 << 24 | b & 0xffffff);
        c.text(glyph, &r, &self.fonts.icon, self.ac(), CENTER);
    }

    /// Kartu baris pengaturan: ikon, judul, keterangan. `end` = batas kanan teks.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn row_card(&self, c: &Canvas, r: RECT, glyph: &str, title: &str, sub: &str, end: i32, g: f32) {
        let k = self.col();
        let s = |v: i32| self.s(v);
        self.card(c, &r, g);
        let cy = (r.top + r.bottom) / 2;
        self.chip(c, r.left + s(16), cy, s(38), glyph);
        let l = r.left + s(68);
        c.text(tr(title), &RECT { left: l, top: cy - s(21), right: end - s(12), bottom: cy + s(1) }, &self.fonts.bold, k.text, LEFT);
        c.text(tr(sub), &RECT { left: l, top: cy, right: end - s(12), bottom: cy + s(20) }, &self.fonts.small, k.dim, LEFT);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn badge(&self, c: &Canvas, url: &str, title: &str, x: i32, y: i32, d: i32, icon: Option<&Rc<Image>>) {
        let r = rect(x, y, d, d);
        if let Some(i) = icon {
            c.image(i, &r);
            return;
        }
        let sum: usize = host_of(url).bytes().map(usize::from).sum();
        let (_, a, b, _) = THEMES[sum % THEMES.len()];
        c.round2(&r, d / 3, op(a), op(lerp(a, b, 0.6)));
        let ch: String = title.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().collect();
        c.text(&ch, &r, if d > self.s(24) { &self.fonts.bold } else { &self.fonts.small }, 0xffffff, CENTER);
    }

    // ---- gambar utama ----

    pub fn paint(&mut self, dc: HDC) {
        let mut r = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
        if r.right <= 0 || r.bottom <= 0 {
            return;
        }
        if self.intro.is_some() {
            let buf = match self.backbuf.take() {
                Some(b) if b.w == r.right && b.h == r.bottom => b,
                _ => Surface::new(dc, r.right, r.bottom),
            };
            self.hits.clear();
            self.paint_intro(&buf);
            buf.copy_to(dc, 0, 0);
            self.backbuf = Some(buf);
            return;
        }
        let split_pair = self.split_active();
        let split_bounds = self.split_rects(self.content);
        let split_both_web = split_pair.is_some_and(|(li, ri, _)| self.tabs[li].shown && self.tabs[ri].shown);
        let web = if split_pair.is_some() { split_both_web } else { self.tabs[self.active].shown };
        let top = self.chrome_h();
        let h = if web && split_pair.is_none() {
            self.partbuf = None;
            top
        } else {
            r.bottom
        };
        if h == 0 {
            return;
        }
        let buf = match self.backbuf.take() {
            Some(b) if b.w == r.right && b.h == h => b,
            _ => Surface::new(dc, r.right, h),
        };
        self.hits.clear();
        let side = self.content.left;
        if let (Some((li, ri, _)), Some((lr, div, rr))) = (split_pair, split_bounds) {
            let c = Canvas::new(buf.dc);
            let k = self.col();
            let (ga, gb) = self.grad();
            // Gambar pembatas geser Split View dan panel non-web bila ada.
            c.fill(&div, k.bar);
            let dg = self.glow(Hit::Splitter);
            let handle = rect(div.left + self.s(1), (div.top + div.bottom) / 2 - self.s(26), (div.right - div.left - self.s(2)).max(2), self.s(52));
            c.round(&handle, self.s(2), op(lerp(k.hover, self.ac(), 0.25 + dg * 0.75)));
            self.hits.push((div, Hit::Splitter));
            for (idx, pr) in [(li, lr), (ri, rr)] {
                if !self.tabs[idx].shown {
                    c.fill(&pr, k.page);
                    let label = self.tabs[idx].label().to_string();
                    c.text(&label, &pr, &self.fonts.title, k.dim, CENTER);
                    self.hits.push((pr, Hit::Tab(self.tabs[idx].id)));
                }
            }
            // Garis aksen tipis 2px di tepi atas panel aktif.
            let active_r = if self.active == li { lr } else { rr };
            c.round2(&rect(active_r.left, active_r.top, active_r.right - active_r.left, self.s(2)), 1, ga, gb);
        } else if !web {
            self.scroll_max = 0;
            // Halaman selalu digambar mulai dari kiri nol, lalu digeser ke kanan bar tab samping.
            let real = self.content;
            let part = if side > 0 {
                let pw = (real.right - side).max(1);
                Some(match self.partbuf.take() {
                    Some(b) if b.w == pw && b.h == h => b,
                    _ => Surface::new(dc, pw, h),
                })
            } else {
                None
            };
            let whole = &buf;
            let target = part.as_ref().unwrap_or(whole);
            self.content = RECT { left: 0, right: real.right - side, ..real };
            match self.tabs[self.active].page {
                Page::Home => self.paint_home(target),
                Page::Settings => self.paint_settings(target),
                Page::Downloads => self.paint_downloads(target),
                Page::Extensions => self.paint_exts(target),
                Page::Web if self.tabs[self.active].err.is_some() => {
                    let (t, u) = self.tabs[self.active].err.unwrap_or_default();
                    self.paint_error(&Canvas::new(target.dc), t, u);
                }
                Page::Web => {
                    let c = Canvas::new(target.dc);
                    let a = self.content;
                    c.fill(&a, self.col().page);
                    let (cx, cy, d) = (a.right / 2, (a.top + a.bottom) / 2, self.s(76));
                    c.logo(cx - self.s(19), cy - self.s(20), self.s(38));
                    c.arc(&rect(cx - d / 2, cy - d / 2, d, d), self.s(3), op(self.ac()), self.spin, 100.0);
                }
                _ => self.paint_list(target),
            }
            self.content = real;
            if let Some(p) = part {
                self.hits.iter_mut().for_each(|(r, _)| (r.left, r.right) = (r.left + side, r.right + side));
                p.copy_to(whole.dc, side, 0);
                self.partbuf = Some(p);
            }
        }
        if top > 0 {
            // Bagian halaman yang tergulir ke bawah toolbar tidak boleh menangkap klik.
            self.hits.iter_mut().for_each(|(r, _)| r.top = r.top.max(top));
            self.paint_chrome(&buf, r.right);
        }
        if side > 0 {
            let sh = (r.bottom - top).max(1);
            let bar = match self.sidebuf.take() {
                Some(b) if b.w == side && b.h == sh => b,
                _ => Surface::new(dc, side, sh),
            };
            self.paint_side(&bar, top);
            bar.copy_to(if web && split_pair.is_none() { dc } else { buf.dc }, 0, top);
            self.sidebuf = Some(bar);
        }
        buf.copy_to(dc, 0, 0);
        self.backbuf = Some(buf);
        if self.scroll > self.scroll_max {
            // Isi halaman memendek (baris dihapus, jendela membesar): gambar ulang pada posisi yang sah.
            self.scroll = self.scroll_max;
            post(Ev::Anim);
        }
    }

    fn paint_chrome(&mut self, buf: &Surface, w: i32) {
        let c = Canvas::new(buf.dc);
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let h = self.chrome_h();
        let (ga, gb) = self.grad();
        let ac = self.ac();
        let base = if self.private { lerp(k.bar, 0x4a2a86, 0.45) } else { k.bar };
        c.fill(&rect(0, 0, w, h), base);

        // kartu pemberitahuan versi baru atau pembaruan filter Velora Shield
        if let Some(v) = self.news.as_ref().map(|n| n.version.clone()) {
            let r = rect(s(10), h - s(NOTICE) + s(4), w - s(20), s(NOTICE - 12));
            c.round2(&r, s(16), ga, gb);
            c.round(&inset(&r, s(1)), s(15), op(lerp(k.field, ga & 0xffffff, 0.10)));
            c.logo(r.left + s(16), r.top + s(11), s(32));
            let close = rect(r.right - s(42), r.top + s(11), s(32), s(32));
            self.button(&c, close, "\u{E8BB}", Hit::NoNews, true, Some(k.dim));
            let label = if self.fetching { "Mengunduh…" } else { "Perbarui" };
            let bw = c.text_width(tr(label), &self.fonts.semi) + s(62);
            let b = rect(close.left - s(8) - bw, r.top + s(9), bw, s(36));
            self.pill(&c, b, "\u{E896}", label, Hit::Upgrade, !self.fetching);
            let l = r.left + s(62);
            c.text(&trf("Velora {} sudah tersedia", &[&v]), &RECT { left: l, top: r.top + s(8), right: b.left - s(10), bottom: r.top + s(29) }, &self.fonts.bold, k.text, LEFT);
            let sub = tr("Velora dibuka ulang setelah diperbarui, tab kamu tetap ada");
            c.text(sub, &RECT { left: l, top: r.top + s(28), right: b.left - s(10), bottom: r.top + s(47) }, &self.fonts.small, k.dim, LEFT);
        } else if self.shield_news {
            let r = rect(s(10), h - s(NOTICE) + s(4), w - s(20), s(NOTICE - 12));
            c.round2(&r, s(16), ga, gb);
            c.round(&inset(&r, s(1)), s(15), op(lerp(k.field, ga & 0xffffff, 0.10)));
            let ic = rect(r.left + s(16), r.top + s(11), s(32), s(32));
            c.round2(&ic, s(16), 0x48 << 24 | ga & 0xffffff, 0x48 << 24 | gb & 0xffffff);
            c.text("\u{EA18}", &ic, &self.fonts.icon, ac, CENTER);
            let close = rect(r.right - s(42), r.top + s(11), s(32), s(32));
            self.button(&c, close, "\u{E8BB}", Hit::NoShieldNews, true, Some(k.dim));
            let busy = self.shield_rx.is_some();
            let label = if busy { "Mengunduh…" } else { "Perbarui" };
            let bw = c.text_width(tr(label), &self.fonts.semi) + s(62);
            let b = rect(close.left - s(8) - bw, r.top + s(9), bw, s(36));
            self.pill(&c, b, "\u{E896}", label, Hit::ShieldUpgrade, !busy);
            let l = r.left + s(62);
            let title = if engine::community_block_len() == 0 {
                tr("Daftar filter Velora Shield siap diunduh")
            } else {
                tr("Pembaruan filter Velora Shield tersedia")
            };
            c.text(title, &RECT { left: l, top: r.top + s(8), right: b.left - s(10), bottom: r.top + s(29) }, &self.fonts.bold, k.text, LEFT);
            let sub = tr("Perbarui daftar blokir iklan & YouTube (~1–2 MB, langsung aktif tanpa restart)");
            c.text(sub, &RECT { left: l, top: r.top + s(28), right: b.left - s(10), bottom: r.top + s(47) }, &self.fonts.small, k.dim, LEFT);
        }

        // tombol jendela
        let zoomed = unsafe { IsZoomed(self.hwnd) }.as_bool();
        for (i, (g, hit)) in [("\u{E8BB}", Hit::Close), (if zoomed || self.full() { "\u{E923}" } else { "\u{E922}" }, Hit::Max), ("\u{E921}", Hit::Min)].into_iter().enumerate() {
            let r = rect(w - s(46) * (i as i32 + 1), 0, s(46), s(36));
            let v = self.glow(hit);
            if v > 0.0 {
                c.fill(&r, lerp(base, if hit == Hit::Close { 0xe0263c } else { k.hover }, v));
            }
            c.text(g, &r, &self.fonts.tiny, k.text, CENTER);
            self.hits.push((r, hit));
        }

        if !self.set.side_tabs {
            let mut x = s(10);
            let mut ws_w = 0;
            if !self.private && !self.workspaces.is_empty() {
                let ws = &self.workspaces[self.ws_active];
                let ws_name = tr(&ws.name);
                let bw = (c.text_width(ws_name, &self.fonts.semi) + s(50)).clamp(s(76), s(140));
                let wr = rect(x, s(7), bw, s(31));
                let wg = self.glow(Hit::Workspace);
                let col = Self::GROUP_COLS[ws.color as usize % 6];
                c.glass_card(&wr, s(11), op(lerp(k.field, k.hover, wg * 0.75)), if wg > 0.0 { op(lerp(k.hover, ac, wg * 0.5)) } else { k.border });
                c.round(&rect(wr.left + s(8), wr.top + s(10), s(11), s(11)), s(5), 0x4400_0000 | col);
                c.round(&rect(wr.left + s(10), wr.top + s(12), s(7), s(7)), s(3), 0xff00_0000 | col);
                c.text(ws_name, &RECT { left: wr.left + s(23), top: wr.top, right: wr.right - s(18), bottom: wr.bottom }, &self.fonts.semi, k.text, LEFT);
                c.text("\u{E70D}", &rect(wr.right - s(18), wr.top, s(14), s(31)), &self.fonts.tiny, k.dim, CENTER);
                self.hits.push((wr, Hit::Workspace));
                ws_w = bw + s(8);
                x += ws_w;
            }
            let strip_left = x;
            let avail = (w - s(10 + 44 + 36 + 138 + 24) - ws_w).max(s(60));
            let strip_right = strip_left + avail;
            let pin_w = s(44);
            enum Slot { Head(u8), Tab(usize) }
            let mut slots: Vec<Slot> = Vec::new();
            let (mut headw, mut vis, mut prev) = (0, 0, 0u8);
            for i in 0..self.tabs.len() {
                let g = self.tabs[i].group;
                if g != 0 && g != prev {
                    headw += self.head_w(&c, g);
                    slots.push(Slot::Head(g));
                }
                prev = g;
                if g != 0 && self.groups.get(g as usize - 1).is_some_and(|gr| gr.collapsed) {
                    continue;
                }
                if !self.tabs[i].pinned {
                    vis += 1;
                }
                slots.push(Slot::Tab(i));
            }
            let pins = slots.iter().filter(|sl| matches!(sl, Slot::Tab(i) if self.tabs[*i].pinned)).count() as i32;
            let min_tab_w = s(92).min(avail);
            self.tab_w = ((avail - pins * pin_w - headw) / vis.max(1)).clamp(min_tab_w, s(224));
            let content_w = headw + pins * pin_w + vis * self.tab_w;
            self.tab_scroll_max = (content_w - avail).max(0);
            if self.tab_scroll_max == 0 {
                self.tab_scroll = 0;
            } else {
                let active_id = self.tabs[self.active].id;
                if self.tab_seen != active_id {
                    self.tab_seen = active_id;
                    let mut cur_x = 0;
                    for sl in &slots {
                        match *sl {
                            Slot::Head(g) => cur_x += self.head_w(&c, g),
                            Slot::Tab(i) => {
                                let tw = if self.tabs[i].pinned { pin_w } else { self.tab_w };
                                if i == self.active {
                                    if cur_x < self.tab_scroll {
                                        self.tab_scroll = cur_x;
                                    } else if cur_x + tw > self.tab_scroll + avail {
                                        self.tab_scroll = cur_x + tw - avail;
                                    }
                                    break;
                                }
                                cur_x += tw;
                            }
                        }
                    }
                }
                self.tab_scroll = self.tab_scroll.clamp(0, self.tab_scroll_max);
            }
            let drag_id = if self.dragging_tab { match self.pressed { Some(Hit::Tab(id)) => Some(id), _ => None } } else { None };
            let mut dragged_slot: Option<(usize, RECT, i32)> = None;
            let hits_before = self.hits.len();
            let saved_dc = unsafe { SaveDC(buf.dc) };
            unsafe {
                let _ = IntersectClipRect(buf.dc, strip_left, 0, strip_right, s(44));
            }
            {
                let sc = Canvas::new(buf.dc);
                let mut tx = strip_left - self.tab_scroll;
                for sl in &slots {
                    match *sl {
                        Slot::Head(g) => {
                            let hw = self.head_w(&sc, g);
                            if tx + hw > strip_left && tx < strip_right {
                                self.paint_group_head(&sc, g, rect(tx, s(6), hw - s(4), s(33)), 0);
                            }
                            tx += hw;
                        }
                        Slot::Tab(i) => {
                            let tw = if self.tabs[i].pinned { pin_w } else { self.tab_w };
                            let r = rect(tx, s(6), (tw - s(4)).max(1), s(33));
                            if tx + tw > strip_left && tx < strip_right {
                                if drag_id == Some(self.tabs[i].id) {
                                    self.hits.push((r, Hit::Tab(self.tabs[i].id)));
                                    dragged_slot = Some((i, r, tw));
                                } else {
                                    self.paint_tab(&sc, i, r, tw, 0);
                                }
                            }
                            tx += tw;
                        }
                    }
                }
                if let Some((i, r, tw)) = dragged_slot {
                    let shifted = RECT { left: r.left + self.drag_delta.0, right: r.right + self.drag_delta.0, ..r };
                    sc.round(&inset(&shifted, -s(1)), s(12), 0x5500_0000);
                    self.paint_tab(&sc, i, shifted, tw, 0);
                    sc.ring(&shifted, s(11), s(1), op(ac), op(ac));
                }
            }
            unsafe {
                let _ = RestoreDC(buf.dc, saved_dc);
            }
            // Pangkas area klik tab agar ujung tab yang tergulir tidak menimpa tombol Workspace atau "+".
            for (hr, _) in &mut self.hits[hits_before..] {
                hr.left = hr.left.max(strip_left);
                hr.right = hr.right.min(strip_right);
            }
            let btn_x = strip_left + content_w.min(avail);
            self.button(&c, rect(btn_x + s(2), s(7), s(32), s(31)), "\u{E710}", Hit::NewTab, true, None);
            self.button(&c, rect(btn_x + s(36), s(7), s(32), s(31)), "\u{E721}", Hit::Palette, true, Some(k.dim));
        }

        let t = &self.tabs[self.active];
        let (page, loading, burn) = (t.page, t.loading, t.burn.is_some());
        let back = page != Page::Home;
        let fwd = if page == Page::Web { t.fwd } else { !t.url.is_empty() };
        let url = t.url.clone();
        // Dengan tab vertikal toolbar menempati baris paling atas, di kiri tombol jendela.
        let (full_w, w, y) = (w, self.bar_w(w), s(47) - self.lift());
        self.button(&c, rect(s(10), y, s(34), s(34)), "\u{E72B}", Hit::Back, back, None);
        self.button(&c, rect(s(47), y, s(34), s(34)), "\u{E72A}", Hit::Forward, fwd, None);
        let g = if loading && page == Page::Web { "\u{E711}" } else { "\u{E72C}" };
        self.button(&c, rect(s(84), y, s(34), s(34)), g, Hit::Reload, true, None);
        self.button(&c, rect(s(121), y, s(34), s(34)), "\u{E80F}", Hit::Home, true, None);

        let o = self.omni_rect(full_w);
        let focused = unsafe { GetFocus() } == self.edit;
        if focused {
            c.round2(&inset(&o, -s(4)), s(21), 0x36 << 24 | ga & 0xffffff, 0x36 << 24 | gb & 0xffffff);
            c.round(&o, s(17), op(k.field));
            c.ring(&inset(&o, -s(1)), s(18), s(2), ga, gb);
        } else {
            let g = self.glow(Hit::Omni);
            let rim = if g > 0.0 { op(lerp(k.hover, ac, g * 0.55)) } else { k.border };
            c.glass_card(&o, s(17), op(k.field), rim);
        }
        self.hits.push((o, Hit::Omni));
        let (g, fg) = match page {
            Page::Web if burn => ("\u{ECAD}", 0xffa63a),
            Page::Web if url.starts_with("https://") => ("\u{E72E}", ac),
            Page::Web => ("\u{E7BA}", 0xffb03a),
            _ => ("\u{E721}", k.dim),
        };
        c.text(g, &rect(o.left + s(9), o.top, s(22), s(34)), &self.fonts.icon, fg, CENTER);
        if page == Page::Web && !self.private {
            let marked = self.marks.iter().any(|m| m.url == url);
            let (g, col) = if marked { ("\u{E735}", ac) } else { ("\u{E734}", k.dim) };
            self.button(&c, rect(o.right - s(34), o.top + s(3), s(28), s(28)), g, Hit::Star, true, Some(col));
        }

        let prev_offer = self.offer_w;
        self.offer_w = 0;
        let mut right_edge = o.right - s(38);
        if page == Page::Web {
            let host = host_of(&url);
            let active_shield = self.set.adblock && !engine::is_host_allowed(host);
            let scol = if active_shield { ac } else { k.dim };
            self.button(&c, rect(right_edge - s(26), o.top + s(3), s(28), s(28)), "\u{EA18}", Hit::Shield, true, Some(scol));
            right_edge -= s(30);
            self.offer_w += s(30);
            let z = self.tabs[self.active].zoom;
            if (z - 1.0).abs() > 0.01 && o.right - o.left > s(220) {
                let zt = format!("{:.0}%", z * 100.0);
                let zw = c.text_width(&zt, &self.fonts.small) + s(16);
                let zr = rect(right_edge - zw, o.top + s(5), zw, s(24));
                let g = self.glow(Hit::ZoomReset);
                c.round(&zr, s(12), op(lerp(k.hover, ac, g * 0.25)));
                c.text(&zt, &zr, &self.fonts.small, if g > 0.0 { k.text } else { ac }, CENTER);
                self.hits.push((zr, Hit::ZoomReset));
                right_edge -= zw + s(4);
                self.offer_w += zw + s(4);
            }
        }
        if self.split_active().is_some() && o.right - o.left > s(220) {
            self.button(&c, rect(right_edge - s(26), o.top + s(3), s(28), s(28)), "\u{E711}", Hit::SplitClose, true, Some(k.dim));
            right_edge -= s(28);
            self.button(&c, rect(right_edge - s(26), o.top + s(3), s(28), s(28)), "\u{E8AB}", Hit::SplitSwap, true, Some(ac));
            right_edge -= s(30);
            self.offer_w += s(58);
        }
        if let Some(label) = self.ext_offer() {
            let bw = c.text_width(tr(label), &self.fonts.semi) + s(28);
            // Di jendela sempit alamatnya lebih penting daripada tombolnya.
            if right_edge - o.left > bw + s(110) {
                let r = rect(right_edge - bw, o.top + s(4), bw, s(26));
                let hit = Hit::Ext(0, super::ext::INSTALL);
                let main = label != "Terpasang";
                if main {
                    c.round2(&inset(&r, -(s(2) as f32 * self.glow(hit)) as i32), s(14), ga, gb);
                } else {
                    c.round(&r, s(13), op(k.hover));
                }
                c.text(tr(label), &r, &self.fonts.semi, if main { 0xffffff } else { k.text }, CENTER);
                self.hits.push((r, hit));
                right_edge -= bw + s(8);
                self.offer_w += bw + s(8);
            }
        }
        let yt_site = if page == Page::Web { crate::idm::is_ytdlp_page(&url) } else { None };
        if page == Page::Web && (!self.tabs[self.active].media.is_empty() || yt_site.is_some()) {
            let n = self.tabs[self.active].media.len();
            let label = if yt_site.is_some() || n <= 1 {
                tr("Unduh media").to_string()
            } else {
                trf("Unduh media ({})", &[&n])
            };
            let bw = c.text_width(&label, &self.fonts.semi) + s(40);
            if right_edge - o.left > bw + s(110) {
                let r = rect(right_edge - bw, o.top + s(4), bw, s(26));
                let g = self.glow(Hit::Media);
                c.round2(&inset(&r, -(s(2) as f32 * g) as i32), s(14), ga, gb);
                c.text("\u{E896}", &rect(r.left + s(8), r.top, s(18), s(26)), &self.fonts.tiny, 0xffffff, CENTER);
                c.text(&label, &RECT { left: r.left + s(26), top: r.top, right: r.right - s(8), bottom: r.bottom }, &self.fonts.semi, 0xffffff, LEFT);
                self.hits.push((r, Hit::Media));
                self.offer_w += bw + s(8);
            }
        }
        if self.offer_w != prev_offer {
            let h = s(19);
            let (ex, ew) = (o.left + s(34), o.right - o.left - s(72) - self.offer_w);
            unsafe {
                let _ = SetWindowPos(self.edit, None, ex, o.top + (o.bottom - o.top - h) / 2, ew.max(0), h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }

        // Meter Api: isi pil mengikuti pemakaian memori
        let pw = self.dl_pill_w(w);
        let vw = self.vpn_w();
        let ew = self.ext_w();
        let aw = self.audio_w();
        if aw > 0 {
            let ax = w - s(152) - pw - vw - ew - aw;
            let all_muted = self.tabs.iter().filter(|t| t.audio).all(|t| t.muted);
            self.button(
                &c,
                rect(ax, y, s(34), s(34)),
                if all_muted { "\u{E74F}" } else { "\u{E767}" },
                Hit::AudioCtl,
                true,
                Some(if all_muted { k.dim } else { ac }),
            );
        }
        if ew > 0 {
            let px = w - s(152) - pw - vw - s(40);
            let bar = self.ext_bar();
            let n = bar.len() as i32;
            for (idx, (i, on)) in bar.into_iter().enumerate() {
                let bx = px - (n - idx as i32) * s(34);
                self.paint_ext_pin(&c, rect(bx, y, s(34), s(34)), i, on);
            }
            self.button(&c, rect(px, y, s(34), s(34)), "\u{EA86}", Hit::Ext(0, super::ext::PUZZLE), true, None);
        }
        // Pil Velora VPN (kapsul kaca ramping seragam dengan pil DL & RAM)
        {
            use crate::vpn::VpnState;
            let vr = rect(w - s(152) - pw - vw, y + s(2), vw - s(8), s(30));
            let g = self.glow(Hit::Vpn);
            let st = self.vpn.state();
            match st {
                VpnState::Connected { ref loc, .. } => {
                    if g > 0.0 {
                        c.round2(&inset(&vr, -s(2)), s(17), ((g * 70.0) as u32) << 24 | ga & 0xffffff, ((g * 70.0) as u32) << 24 | gb & 0xffffff);
                    }
                    c.round2(&vr, s(15), ga, gb);
                    c.ring(&vr, s(15), 1, 0x40ffffff, 0x24ffffff);
                    let tag = if loc.is_empty() { "VPN".to_string() } else { format!("VPN · {loc}") };
                    c.text("\u{E774}", &rect(vr.left + s(7), vr.top, s(18), s(30)), &self.fonts.tiny, 0xffffff, CENTER);
                    c.text(&tag, &RECT { left: vr.left + s(25), top: vr.top, right: vr.right - s(6), bottom: vr.bottom }, &self.fonts.small, 0xffffff, LEFT);
                }
                VpnState::Downloading | VpnState::Connecting(_) => {
                    c.glass_card(&vr, s(15), op(lerp(k.field, k.hover, g)), op(ac));
                    let tag = match st {
                        VpnState::Downloading => "VPN…".to_string(),
                        VpnState::Connecting(p) => format!("VPN {p}%"),
                        _ => "VPN…".to_string(),
                    };
                    c.text("\u{E774}", &rect(vr.left + s(7), vr.top, s(18), s(30)), &self.fonts.tiny, ac, CENTER);
                    c.text(&tag, &RECT { left: vr.left + s(25), top: vr.top, right: vr.right - s(6), bottom: vr.bottom }, &self.fonts.small, ac, LEFT);
                }
                VpnState::Error(_) => {
                    c.glass_card(&vr, s(15), op(lerp(k.field, k.hover, g)), op(lerp(k.hover, 0xff6b6b, 0.55 + g * 0.35)));
                    c.text("\u{E7BA}", &rect(vr.left + s(7), vr.top, s(18), s(30)), &self.fonts.tiny, 0xffa63a, CENTER);
                    c.text("VPN !", &RECT { left: vr.left + s(26), top: vr.top, right: vr.right - s(6), bottom: vr.bottom }, &self.fonts.small, 0xffa63a, LEFT);
                }
                VpnState::Off => {
                    let rim = if g > 0.0 { op(lerp(k.hover, ac, g * 0.6)) } else { k.border };
                    c.glass_card(&vr, s(15), op(lerp(k.field, k.hover, g * 0.7)), rim);
                    c.text("\u{E774}", &rect(vr.left + s(11), vr.top, s(18), s(30)), &self.fonts.tiny, if g > 0.0 { ac } else { k.dim }, CENTER);
                    c.text("VPN", &RECT { left: vr.left + s(32), top: vr.top, right: vr.right - s(6), bottom: vr.bottom }, &self.fonts.small, if g > 0.0 { k.text } else { k.dim }, LEFT);
                }
            }
            self.hits.push((vr, Hit::Vpn));
        }
        if pw > 0 {
            self.paint_dl_pill(&c, rect(w - s(152) - pw, y + s(2), pw - s(8), s(30)));
        }
        let m = rect(w - s(152), y + s(2), s(98), s(30));
        let g = self.glow(Hit::Meter);
        let m_rim = if g > 0.0 { op(lerp(k.hover, ac, g * 0.6)) } else { k.border };
        c.glass_card(&m, s(15), op(lerp(k.field, k.hover, g * 0.7)), m_rim);
        let heat = self.heat();
        let hot = lerp(0x3cc98a, 0xffa63a, heat * 2.0);
        let hot = if heat > 0.5 { lerp(0xffa63a, 0xff3b4e, heat * 2.0 - 1.0) } else { hot };
        let d = rect(m.left + s(6), m.top + s(5), s(20), s(20));
        c.arc(&d, s(2), op(k.hover), 0.0, 360.0);
        c.arc(&d, s(2), op(hot), -90.0, (360.0 * heat).max(8.0));
        c.text("\u{ECAD}", &d, &self.fonts.tiny, hot, CENTER);
        let label = match &self.doused {
            Some((_, Some(mb), _)) if *mb > 0 => format!("−{mb} MB"),
            Some((_, Some(_), _)) => tr("Sudah hemat").into(),
            Some(_) => tr("Padam…").into(),
            None => format!("{} MB", self.mem_total()),
        };
        c.text(&label, &rect(m.left + s(31), m.top, s(64), s(30)), &self.fonts.small, k.text, LEFT);
        self.hits.push((m, Hit::Meter));
        self.button(&c, rect(w - s(44), y, s(34), s(34)), "\u{E712}", Hit::Menu, true, None);

        let w = full_w;
        if self.set.bookmark_bar {
            let mut x = s(10);
            let drag_m = if self.dragging_mark { match self.pressed { Some(Hit::Mark(idx)) => Some(idx), _ => None } } else { None };
            let mut dragged_mark: Option<(usize, RECT)> = None;
            for i in 0..self.marks.len() {
                let m = &self.marks[i];
                let bw = (c.text_width(&m.title, &self.fonts.small) + s(40)).min(s(180));
                if x + bw > w - s(8) {
                    break;
                }
                let r = rect(x, s(88) - self.lift(), bw, s(27));
                if drag_m == Some(i) {
                    self.hits.push((r, Hit::Mark(i)));
                    dragged_mark = Some((i, r));
                } else {
                    let g = self.glow(Hit::Mark(i));
                    if g > 0.0 {
                        c.round(&r, s(9), ((g * 255.0) as u32) << 24 | k.hover);
                    }
                    self.badge(&c, &m.url, &m.title, x + s(8), r.top + s(5), s(16), self.icons.get(host_of(&m.url)));
                    c.text(&m.title, &rect(x + s(30), r.top, bw - s(36), s(27)), &self.fonts.small, lerp(k.dim, k.text, 0.5 + g * 0.5), LEFT);
                    self.hits.push((r, Hit::Mark(i)));
                }
                x += bw + s(4);
            }
            if let Some((i, r)) = dragged_mark {
                let m = &self.marks[i];
                let shifted = RECT { left: r.left + self.drag_delta.0, right: r.right + self.drag_delta.0, ..r };
                c.round(&inset(&shifted, -s(1)), s(10), 0x4400_0000);
                c.round(&shifted, s(9), op(k.hover));
                c.ring(&shifted, s(9), s(1), op(ac), op(ac));
                self.badge(&c, &m.url, &m.title, shifted.left + s(8), shifted.top + s(5), s(16), self.icons.get(host_of(&m.url)));
                c.text(&m.title, &rect(shifted.left + s(30), shifted.top, shifted.right - shifted.left - s(36), s(27)), &self.fonts.small, k.text, LEFT);
            }
        }
        if self.find_bar_visible() {
            let bar_top = h - s(42);
            c.fill(&rect(0, bar_top, w, s(42)), lerp(base, k.field, 0.25));
            let fw = s(260).min((w - s(260)).max(s(100)));
            let fx = w - s(18) - s(196) - fw;
            let fbox = rect(fx, bar_top + s(5), fw, s(32));
            c.round(&fbox, s(12), op(k.field));
            c.text("\u{E721}", &rect(fbox.left + s(6), fbox.top, s(22), s(32)), &self.fonts.icon, k.dim, CENTER);
            self.hits.push((fbox, Hit::FindBox));
            let (ai, cnt) = self.find_match;
            let count_txt = if self.find_term.is_empty() {
                String::new()
            } else {
                format!("{ai} / {cnt}")
            };
            let cx = fbox.right + s(8);
            c.text(&count_txt, &rect(cx, bar_top + s(5), s(58), s(32)), &self.fonts.small, if cnt == 0 && !self.find_term.is_empty() { 0xe0263c } else { k.dim }, CENTER);
            let bx = cx + s(62);
            let case_r = rect(bx, bar_top + s(6), s(30), s(30));
            if self.find_case {
                c.round(&case_r, s(9), op(lerp(k.hover, ac, 0.35)));
            }
            c.text("Aa", &case_r, &self.fonts.semi, if self.find_case { ac } else { k.dim }, CENTER);
            self.hits.push((case_r, Hit::FindCase));
            self.button(&c, rect(bx + s(34), bar_top + s(6), s(30), s(30)), "\u{E70E}", Hit::FindPrev, true, Some(k.text));
            self.button(&c, rect(bx + s(66), bar_top + s(6), s(30), s(30)), "\u{E70D}", Hit::FindNext, true, Some(k.text));
            self.button(&c, rect(bx + s(98), bar_top + s(6), s(30), s(30)), "\u{E711}", Hit::FindClose, true, Some(k.dim));
            if fx > s(160) {
                c.text(tr("Cari di halaman"), &rect(s(16), bar_top + s(5), fx - s(24), s(32)), &self.fonts.small, k.dim, LEFT);
            }
        }
        if loading && page == Page::Web {
            // garis muat aurora yang berjalan halus
            let seg = w / 3;
            let x = ((self.spin / 360.0) * (w + seg) as f32) as i32 - seg;
            c.hairline(&rect(0, h - s(2), w, s(2)), k.border);
            c.round2(&rect(x, h - s(2), seg, s(2)), s(1), ga, gb);
        } else if page != Page::Home {
            // Hairline 1px aurora border halus memisahkan chrome dari konten web full-width
            c.hairline(&rect(0, h - 1, w, 1), k.border);
        }
    }

    fn group_label(&self, g: u8) -> String {
        match g.checked_sub(1).and_then(|i| self.groups.get(i as usize)) {
            Some(info) if info.collapsed => {
                let n = self.tabs.iter().filter(|t| t.group == g).count();
                format!("{} {}", info.name, n)
            }
            Some(info) => info.name.clone(),
            None => String::new(),
        }
    }

    fn head_w(&self, c: &Canvas, g: u8) -> i32 {
        self.s(34) + c.text_width(&self.group_label(g), &self.fonts.ui)
    }

    /// Kepala grup di bar tab: titik warna + nama, klik untuk lipat/buka.
    fn paint_group_head(&mut self, c: &Canvas, g: u8, r: RECT, dy: i32) {
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let k = self.col();
        let Some(col) = g
            .checked_sub(1)
            .and_then(|i| self.groups.get(i as usize))
            .map(|g| Self::GROUP_COLS[g.color.saturating_sub(1) as usize % Self::GROUP_COLS.len()])
        else {
            return;
        };
        let label = self.group_label(g);
        c.round(&r, s(9), 0x3300_0000 | (col & 0xff_ffff));
        c.round(&rect(r.left + s(9), r.top + s(12), s(9), s(9)), s(4), 0xff00_0000 | col);
        c.text(&label, &RECT { left: r.left + s(24), top: r.top, right: r.right - s(6), bottom: r.bottom }, &self.fonts.ui, k.text, LEFT);
        self.hits.push((RECT { top: r.top + dy, bottom: r.bottom + dy, ..r }, Hit::Group(g)));
    }

    /// Warna strip untuk grup tab 1..=6.
    const GROUP_COLS: [u32; 6] = [0x00e0_263c, 0x00ff_8a2a, 0x00f2_c230, 0x003e_c46d, 0x003a_88ff, 0x009b_6bff];

    /// Satu tab di `r`. `tw` = lebar jatahnya; `dy` = jarak kanvas dari atas jendela (nol untuk bar tab atas).
    fn paint_tab(&mut self, c: &Canvas, i: usize, r: RECT, tw: i32, dy: i32) {
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let (ga, gb) = self.grad();
        let ac = self.ac();
        let down = |r: RECT| RECT { top: r.top + dy, bottom: r.bottom + dy, ..r };
        let t = &self.tabs[i];
        let (id, on) = (t.id, i == self.active);
        let v = self.glow(Hit::Tab(id)).max(self.glow(Hit::TabClose(id))).max(self.glow(Hit::TabAudio(id)));
        if on {
            // Tab aktif: floating glass pill terangkat dengan border kaca 1px + kilau aurora halus
            let fill = op(lerp(k.field, k.hover, 0.58));
            c.glass_card(&r, s(12), fill, k.border);
            c.ring(&r, s(12), 1, 0x30 << 24 | ga & 0xffffff, 0x30 << 24 | gb & 0xffffff);
        } else if v > 0.0 {
            c.round(&r, s(12), ((v * 200.0) as u32) << 24 | k.field);
            c.ring(&r, s(12), 1, ((v * 40.0) as u32) << 24 | (if self.dark { 0xffffff } else { 0x141824 }), ((v * 40.0) as u32) << 24 | (if self.dark { 0xffffff } else { 0x141824 }));
        } else if dy == 0 && i + 1 < self.tabs.len() && i + 1 != self.active {
            c.hairline(&rect(r.right + s(1), r.top + s(10), 1, s(13)), k.border);
        }
        if let Some(end) = t.burn {
            // sumbu Tab Bara: memendek sampai tab hangus
            let total = (self.set.burn_min * 60).max(1) as f32;
            let left = (end.saturating_duration_since(Instant::now()).as_secs_f32() / total).clamp(0.0, 1.0);
            let full = r.right - r.left - s(20);
            let len = ((full as f32 * left) as i32).max(s(4));
            c.round(&rect(r.left + s(10), r.bottom - s(3), full, s(2)), s(1), op(k.field));
            c.round2(&rect(r.left + s(10), r.bottom - s(3), len, s(2)), s(1), 0xffe0_2a55, 0xffff_a63a);
            c.round(&rect(r.left + s(8) + len, r.bottom - s(5), s(6), s(6)), s(3), 0xffff_d070);
        } else if on {
            let (m, half) = ((r.left + r.right) / 2, s(18).min(tw / 3));
            c.round2(&rect(m - half, r.bottom - s(3), half * 2, s(2)), s(1), ga, gb);
        }
        if let Some(col) = t.group.checked_sub(1).and_then(|idx| self.groups.get(idx as usize)).map(|g| g.color) {
            let gc = 0xff00_0000 | Self::GROUP_COLS[col.saturating_sub(1) as usize % 6];
            c.round(&rect(r.left + s(7), r.top + s(2), (r.right - r.left - s(14)).max(s(4)), s(3)), s(2), gc);
        }
        self.hits.push((down(r), Hit::Tab(id)));
        let mut x = r.left + s(11);
        let mut right = r.right - s(6);
        if tw >= s(40) {
            let iy = r.top + s(8);
            let ir = rect(x, iy, s(16), s(16));
            if t.loading {
                c.arc(&ir, s(2), op(ac), self.spin, 260.0);
            } else if t.burn.is_some() && t.page != Page::Web {
                c.text("\u{ECAD}", &ir, &self.fonts.icon, 0xffa63a, CENTER);
            } else if t.page == Page::Web {
                self.badge(c, &t.url, t.label(), x, iy, s(16), t.icon.as_ref());
            } else {
                let g = match t.page {
                    Page::History => "\u{E81C}",
                    Page::Bookmarks => "\u{E734}",
                    Page::Settings => "\u{E713}",
                    Page::Memory => "\u{E950}",
                    Page::Downloads => "\u{E896}",
                    Page::Extensions => "\u{EA86}",
                    _ => "",
                };
                if g.is_empty() {
                    c.logo(x - s(1), iy - s(1), s(18));
                } else {
                    c.text(g, &ir, &self.fonts.icon, ac, CENTER);
                }
            }
            x += s(25);
        }
        let close = !t.pinned && (tw >= s(90) || (on && tw >= s(64)));
        let sleeping = t.page == Page::Web && t.view.as_ref().is_none_or(|v| v.is_suspended()) && !t.creating;
        let audio = (t.audio || t.muted).then_some(t.muted);
        if t.pinned {
            // Indikator pin kecil di sudut kanan atas tab tersemat.
            c.round(&rect(r.right - s(9), r.top + s(5), s(5), s(5)), s(2), op(ac));
        }
        if self.split_active().is_some_and(|(li, ri, _)| i == li || i == ri) {
            c.round(&rect(r.left + s(4), r.top + s(5), s(4), s(4)), s(2), op(gb & 0xffffff));
        }
        if close {
            let cr = rect(right - s(21), r.top + s(6), s(21), s(21));
            if on || v > 0.0 {
                let g = self.glow(Hit::TabClose(id));
                if g > 0.0 {
                    c.round(&cr, s(7), ((g * 255.0) as u32) << 24 | 0xe0263c);
                }
                c.text("\u{E8BB}", &cr, &self.fonts.tiny, lerp(k.dim, 0xffffff, g), CENTER);
            }
            self.hits.push((down(cr), Hit::TabClose(id)));
            right -= s(25);
        }
        if let (Some(m), true) = (audio, tw >= s(110)) {
            let ar = rect(right - s(20), r.top + s(6), s(20), s(21));
            c.text(if m { "\u{E74F}" } else { "\u{E767}" }, &ar, &self.fonts.icon, ac, CENTER);
            self.hits.push((down(ar), Hit::TabAudio(id)));
            right -= s(24);
        }
        if right > x + s(12) {
            let fg = if on { k.text } else if sleeping { lerp(k.bar, k.dim, 0.6) } else { lerp(k.dim, k.text, v) };
            c.text(t.label(), &RECT { left: x, top: r.top, right, bottom: r.bottom - s(1) }, &self.fonts.ui, fg, LEFT);
        }
    }

    /// Bar tab samping, digambar di kanvasnya sendiri yang mulai di `dy`.
    fn paint_side(&mut self, buf: &Surface, dy: i32) {
        let c = Canvas::new(buf.dc);
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let base = if self.private { lerp(k.bar, 0x4a2a86, 0.45) } else { k.bar };
        c.fill(&rect(0, 0, buf.w, buf.h), base);
        let show_ws = !self.private && !self.workspaces.is_empty();
        let (w, step, head_top) = (buf.w - s(16), s(37), if show_ws { s(84) } else { s(46) });
        let pinned_idx: Vec<usize> = self.tabs.iter().enumerate().filter(|(_, t)| t.pinned).map(|(i, _)| i).collect();
        let pin_cols = ((w + s(4)) / s(40)).max(1);
        let pin_rows = if pinned_idx.is_empty() { 0 } else { (pinned_idx.len() as i32 + pin_cols - 1) / pin_cols };
        let top = head_top + if pin_rows > 0 { pin_rows * s(40) + s(10) } else { 0 };
        enum Slot { Head(u8), Tab(usize) }
        let mut slots: Vec<Slot> = Vec::new();
        let mut prev = 0u8;
        for i in 0..self.tabs.len() {
            if self.tabs[i].pinned {
                continue;
            }
            let g = self.tabs[i].group;
            if g != 0 && g != prev {
                slots.push(Slot::Head(g));
            }
            prev = g;
            if g != 0 && self.groups.get(g as usize - 1).is_some_and(|gr| gr.collapsed) {
                continue;
            }
            slots.push(Slot::Tab(i));
        }
        let n = slots.len() as i32;
        let act = slots.iter().position(|sl| matches!(sl, Slot::Tab(i) if *i == self.active)).unwrap_or(0) as i32;
        let view = (buf.h - top - s(6)).max(step);
        let id = self.tabs[self.active].id;
        if id != self.side_seen {
            self.side_seen = id;
            let y = act * step;
            self.side_scroll = self.side_scroll.min(y).max(y + step - view);
        }
        self.side_scroll = self.side_scroll.clamp(0, (n * step - view).max(0));
        let drag_id = if self.dragging_tab { match self.pressed { Some(Hit::Tab(id)) => Some(id), _ => None } } else { None };
        let mut dragged_side: Option<(usize, RECT, i32)> = None;
        for (si, sl) in slots.iter().enumerate() {
            let y = top + si as i32 * step - self.side_scroll;
            if y + step > top && y < buf.h {
                match *sl {
                    Slot::Head(g) => self.paint_group_head(&c, g, rect(s(8), y, w, s(33)), dy),
                    Slot::Tab(i) => {
                        let r = rect(s(8), y, w, s(33));
                        if drag_id == Some(self.tabs[i].id) {
                            self.hits.push((RECT { top: r.top + dy, bottom: r.bottom + dy, ..r }, Hit::Tab(self.tabs[i].id)));
                            dragged_side = Some((i, r, w + s(4)));
                        } else {
                            self.paint_tab(&c, i, r, w + s(4), dy);
                        }
                    }
                }
            }
        }
        if let Some((i, r, tw)) = dragged_side {
            let shifted = RECT { top: r.top + self.drag_delta.1, bottom: r.bottom + self.drag_delta.1, ..r };
            c.round(&inset(&shifted, -s(1)), s(12), 0x5500_0000);
            self.paint_tab(&c, i, shifted, tw, dy);
            c.ring(&shifted, s(11), s(1), op(self.ac()), op(self.ac()));
        }
        // Kepala + strip tab tersemat digambar terakhir supaya daftar reguler yang tergulir tidak menembusnya.
        c.fill(&rect(0, 0, buf.w, top), base);
        self.hits.iter_mut().filter(|(_, h)| matches!(h, Hit::Tab(_) | Hit::TabClose(_) | Hit::TabAudio(_) | Hit::Group(_))).for_each(|(r, _)| r.top = r.top.max(dy + top));
        if !pinned_idx.is_empty() {
            let tile_w = ((w - (pin_cols - 1) * s(4)) / pin_cols).clamp(s(32), s(44));
            for (k_idx, i) in pinned_idx.into_iter().enumerate() {
                let col = k_idx as i32 % pin_cols;
                let row = k_idx as i32 / pin_cols;
                let pr = rect(s(8) + col * (tile_w + s(4)), head_top + row * s(40), tile_w, s(34));
                self.paint_tab(&c, i, pr, tile_w, dy);
            }
            c.hairline(&rect(s(10), top - s(5), w - s(4), 1), k.border);
        }
        let wide = w > s(100);
        let mut hy = s(6);
        if show_ws {
            let ws = &self.workspaces[self.ws_active];
            let wr = rect(s(8), hy, w, s(34));
            let wreal = RECT { top: wr.top + dy, bottom: wr.bottom + dy, ..wr };
            let wg = self.glow(Hit::Workspace);
            let col = Self::GROUP_COLS[ws.color as usize % 6];
            c.glass_card(&wr, s(11), op(lerp(k.field, k.hover, wg * 0.7)), if wg > 0.0 { op(lerp(k.hover, self.ac(), wg * 0.5)) } else { k.border });
            let dot_x = wr.left + if wide { s(10) } else { (w - s(10)) / 2 };
            c.round(&rect(dot_x - s(1), wr.top + s(11), s(12), s(12)), s(6), 0x4000_0000 | col);
            c.round(&rect(dot_x + s(1), wr.top + s(13), s(8), s(8)), s(4), 0xff00_0000 | col);
            if wide {
                c.text(tr(&ws.name), &RECT { left: wr.left + s(28), right: wr.right - s(22), ..wr }, &self.fonts.semi, k.text, LEFT);
                c.text("\u{E70D}", &rect(wr.right - s(20), wr.top, s(16), s(34)), &self.fonts.tiny, k.dim, CENTER);
            }
            self.hits.push((wreal, Hit::Workspace));
            hy += s(40);
        }
        let r = rect(s(8), hy, w, s(33));
        let real = RECT { top: r.top + dy, bottom: r.bottom + dy, ..r };
        let g = self.glow(Hit::NewTab);
        c.glass_card(&r, s(11), op(lerp(k.field, k.hover, g * 0.75)), if g > 0.0 { op(lerp(k.hover, self.ac(), g * 0.55)) } else { k.border });
        c.text("\u{E710}", &rect(r.left + if wide { s(9) } else { (w - s(20)) / 2 }, r.top, s(20), s(33)), &self.fonts.icon, self.ac(), CENTER);
        if wide {
            c.text(tr("Tab baru"), &RECT { left: r.left + s(36), right: r.right - s(8), ..r }, &self.fonts.semi, k.text, LEFT);
        }
        self.hits.push((real, Hit::NewTab));
        c.hairline(&rect(buf.w - 1, 0, 1, buf.h), k.border);
    }

    // ---- home ----

    /// Kunci wallpaper; Kawah Hidup ikut berubah bersama memori dan jam.
    fn wall_key(&self) -> String {
        if self.set.wallpaper == "tema:0" && self.set.live_wall {
            let hour = unsafe { GetLocalTime() }.wHour;
            return format!("tema:0|{}|{}", self.lava, scene::phase(hour));
        }
        self.set.wallpaper.clone()
    }

    /// Siapkan bitmap wallpaper. Tema bawaan dilukis di thread lain supaya antarmuka tidak tersendat.
    pub(super) fn prepare_wall(&mut self, dc: HDC, w: i32, h: i32) {
        let key = self.wall_key();
        if self.wall.as_ref().is_some_and(|(k, s)| *k == key && s.w == w && s.h == h) {
            return;
        }
        if let Some(i) = key.strip_prefix("file:").and_then(|n| store::wall_file(&self.dir, n)).and_then(|p| Image::from_file(&p)) {
            let sf = Surface::new(dc, w, h);
            let c = Canvas::new(sf.dc);
            c.cover(&i, w, h);
            c.round(&rect(-9, -9, w + 18, h + 18), 1, 0x4d000000); // gelapkan supaya teks terbaca
            drop(c);
            self.wall = Some((key, sf));
        } else if self.painting.is_none() {
            let mut p = key.strip_prefix("tema:").unwrap_or("0").split('|').map(|n| n.parse::<usize>().unwrap_or(0));
            let (n, heat, phase) = (p.next().unwrap_or(0), p.next().unwrap_or(2), p.next().unwrap_or(3));
            if self.wall.is_none() {
                // Versi seperdelapan ukuran, siap dalam sekejap, supaya tidak ada layar kosong.
                let (sw, sh) = ((w / 8).max(1), (h / 8).max(1));
                let px = scene::render(n, heat as f32 / 4.0, phase, sw as usize, sh as usize);
                self.wall = Some(("kecil".into(), Surface::from_pixels(dc, &px, sw, sh)));
            }
            let (tx, rx) = std::sync::mpsc::channel();
            self.painting = Some(rx);
            let hwnd = self.hwnd.0 as isize;
            std::thread::spawn(move || {
                let px = scene::render(n, heat as f32 / 4.0, phase, w as usize, h as usize);
                let _ = tx.send((key, w, h, px));
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_SCENE, WPARAM(0), LPARAM(0)) };
            });
        }
    }

    fn paint_home(&mut self, buf: &Surface) {
        let (w, h) = (self.content.right.max(1), (self.content.bottom - self.content.top).max(1));
        let top = self.content.top;
        self.prepare_wall(buf.dc, w.max(1), h.max(1));
        let c = Canvas::new(buf.dc);
        match &self.wall {
            Some((_, sf)) if sf.w == w && sf.h == h => sf.copy_to(buf.dc, 0, top),
            Some((_, sf)) => sf.stretch_to(buf.dc, 0, top, w, h),
            None => c.fill(&self.content, 0x120a1c),
        }
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let (ga, gb) = self.grad();
        // Teks dengan bayangan supaya terbaca di atas wallpaper apa pun.
        let shadow = |t: &str, r: RECT, f: &Font| {
            let d = s(1);
            c.text(t, &RECT { top: r.top + d, bottom: r.bottom + d, ..r }, f, 0x140a18, CENTER);
            c.text(t, &r, f, 0xffffff, CENTER);
        };
        let t = unsafe { GetLocalTime() };
        let y = top + (h / 2 - s(232)).max(s(4));
        let burn = self.tabs[self.active].burn;
        let line = match burn {
            Some(end) => {
                let left = end.saturating_duration_since(Instant::now()).as_secs();
                trf("Tab Bara  ·  hangus dalam {} menit  ·  tanpa riwayat", &[&left.div_ceil(60)])
            }
            None => {
                let hello = match t.wHour {
                    4..=10 => tr("Selamat pagi"),
                    11..=14 => tr("Selamat siang"),
                    15..=17 => tr("Selamat sore"),
                    _ => tr("Selamat malam"),
                };
                match self.first_name() {
                    Some(n) => format!("{hello}, {n}  ·  {}", date(&t, false)),
                    None => format!("{hello}  ·  {}", date(&t, false)),
                }
            }
        };
        shadow(&format!("{:02}:{:02}", t.wHour, t.wMinute), rect(0, y, w, s(112)), &self.fonts.clock);
        shadow(&line, rect(0, y + s(112), w, s(26)), &self.fonts.bold);

        let bw = s(620).min(w - s(40));
        let b = rect((w - bw) / 2, y + s(160), bw, s(56));
        let v = self.glow(Hit::Omni);
        let al = |lo: f32, hi: f32| ((lo + (hi - lo) * v) as u32) << 24;
        c.round2(&inset(&b, -s(6)), s(34), al(18.0, 82.0) | ga & 0xffffff, al(18.0, 82.0) | gb & 0xffffff);
        c.round(&rect(b.left - s(2), b.top + s(4), bw + s(4), s(58)), s(30), 0x38000000);
        c.glass_card(&b, s(28), 0xe8111524, 0x3cffffff);
        if v > 0.0 {
            let ra = ((v * 210.0) as u32) << 24;
            c.ring(&b, s(28), s(2), ra | ga & 0xffffff, ra | gb & 0xffffff);
        }
        c.logo(b.left + s(17), b.top + s(14), s(27));
        c.text(tr("Cari di web atau ketik alamat"), &rect(b.left + s(58), b.top, bw - s(120), s(56)), &self.fonts.bold, lerp(0xb4bdd4, 0xffffff, v), LEFT);
        let go = rect(b.right - s(48), b.top + s(8), s(40), s(40));
        c.round2(&go, s(20), ga, gb);
        c.ring(&go, s(20), 1, 0x44ffffff, 0x22ffffff);
        c.text("\u{E721}", &go, &self.fonts.icon, 0xffffff, CENTER);
        self.hits.push((b, Hit::Omni));

        let n = self.marks.len().min(12);
        let per = ((w - s(20)) / s(108)).clamp(1, 6) as usize;
        for i in 0..n {
            let row = i / per;
            let cols = per.min(n - row * per) as i32;
            let x = (w - cols * s(108)) / 2 + (i % per) as i32 * s(108);
            let r = rect(x + s(4), b.bottom + s(30) + row as i32 * s(108), s(100), s(100));
            if r.bottom > top + h - s(60) {
                break;
            }
            let v = self.glow(Hit::Mark(i));
            let lift = (s(4) as f32 * v) as i32;
            let tile = rect(x + s(22), r.top + s(6) - lift, s(64), s(64));
            c.round(&rect(tile.left, tile.top + s(5) + lift, s(64), s(64)), s(20), 0x3a000000);
            c.glass_card(&tile, s(18), 0xde111524, 0x36ffffff);
            if v > 0.0 {
                let a = ((v * 230.0) as u32) << 24;
                c.ring(&tile, s(18), s(2), a | ga & 0xffffff, a | gb & 0xffffff);
            }
            let m = &self.marks[i];
            self.badge(&c, &m.url, &m.title, tile.left + s(17), tile.top + s(17), s(30), self.icons.get(host_of(&m.url)));
            shadow(&m.title, rect(x + s(4), r.top + s(74), s(100), s(22)), &self.fonts.small);
            self.hits.push((r, Hit::Mark(i)));
        }

        // Clean Glass Status Dock di bagian bawah (Tab Bara, Shield, VPN, RAM, Wallpaper)
        let by = top + h - s(52);
        let wall_txt = tr("Wallpaper");
        let wall_tw = c.text_width(wall_txt, &self.fonts.semi);
        let wall_cw = wall_tw + s(52);
        let wall_r = rect(w - wall_cw - s(16), by, wall_cw, s(36));
        {
            let v = self.glow(Hit::Wall);
            c.glass_card(&wall_r, s(18), 0xd8101422, 0x34ffffff);
            if v > 0.0 {
                let a = ((v * 220.0) as u32) << 24;
                c.ring(&wall_r, s(18), s(2), a | ga & 0xffffff, a | gb & 0xffffff);
            }
            c.text("\u{E790}", &rect(wall_r.left + s(13), wall_r.top, s(20), s(36)), &self.fonts.icon, gb & 0xffffff, CENTER);
            c.text(wall_txt, &rect(wall_r.left + s(38), wall_r.top, wall_tw + s(6), s(36)), &self.fonts.semi, 0xffffff, LEFT);
            self.hits.push((wall_r, Hit::Wall));
        }

        let mut x = s(16);
        let count = engine::BLOCK_COUNT.get();
        let vpn_st = self.vpn.state();
        let vpn_on = vpn_st.is_active();
        let vpn_txt = match &vpn_st {
            crate::vpn::VpnState::Connected { loc, .. } if !loc.is_empty() => format!("VPN · {loc}"),
            crate::vpn::VpnState::Connected { .. } => tr("VPN Aktif").into(),
            crate::vpn::VpnState::Connecting(p) => format!("VPN {p}%"),
            crate::vpn::VpnState::Downloading => "VPN…".into(),
            _ => tr("VPN Nonaktif").into(),
        };
        let mut chips: Vec<(&str, String, Hit, bool)> = vec![
            ("\u{ECAD}", tr("Tab Bara").into(), Hit::Burn, false),
            ("\u{E774}", vpn_txt, Hit::Vpn, vpn_on),
            ("\u{E950}", format!("{} MB", self.mem_total()), Hit::Meter, false),
        ];
        if count > 0 {
            chips.insert(1, ("\u{EA18}", trf("{} iklan dan pelacak diblokir", &[&count]), Hit::Shield, false));
        }
        for (g, text, hit, active_chip) in chips {
            let tw = c.text_width(&text, &self.fonts.semi);
            let cw = tw + s(50);
            if x + cw > wall_r.left - s(12) {
                break;
            }
            let r = rect(x, by, cw, s(36));
            let v = self.glow(hit);
            if active_chip {
                c.round2(&r, s(18), 0xe6 << 24 | ga & 0xffffff, 0xe6 << 24 | gb & 0xffffff);
                c.ring(&r, s(18), 1, 0x48ffffff, 0x26ffffff);
            } else {
                c.glass_card(&r, s(18), 0xd8101422, 0x34ffffff);
                if v > 0.0 {
                    let a = ((v * 220.0) as u32) << 24;
                    c.ring(&r, s(18), s(2), a | ga & 0xffffff, a | gb & 0xffffff);
                }
            }
            let ig = if active_chip { 0xffffff } else { gb & 0xffffff };
            c.text(g, &rect(r.left + s(13), r.top, s(20), s(36)), &self.fonts.icon, ig, CENTER);
            c.text(&text, &rect(r.left + s(38), r.top, tw + s(6), s(36)), &self.fonts.semi, 0xffffff, LEFT);
            self.hits.push((r, hit));
            x += cw + s(8);
        }
    }

    // ---- pengaturan ----

    fn paint_settings(&mut self, buf: &Surface) {
        let c = Canvas::new(buf.dc);
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let area = self.content;
        let (ga, gb) = self.grad();
        let ac = self.ac();
        c.fill(&area, k.page);

        let wide = area.right >= s(820);
        let nw = if wide { s(226) } else { s(64) };
        let x = s(16) + nw + s(26);
        let w = (area.right - x - s(26)).clamp(s(200), s(860));
        let sec = self.section.min(SECTIONS.len() - 1);
        let (title, sub, glyph) = SECTIONS[sec];
        let y0 = area.top + s(20) - self.scroll;

        // pita judul bergradasi
        self.hero(&c, rect(x, y0, w, s(104)), tr(title), tr(sub), glyph);
        let mut y = y0 + s(120);
        let rh = s(68);
        let gap = s(10);
        let right = x + w - s(18);
        let row = move |y: i32| rect(x, y, w, rh);

        match sec {
            0 => {
                y += self.theme_card(&c, x, y, w) + gap;
                // galeri wallpaper
                let cols = if w >= s(560) { 3 } else { 2 };
                let tw = (w - s(36) - (cols - 1) * s(14)) / cols;
                let th = tw * 9 / 16;
                let count = scene::NAMES.len() as i32 + 1;
                let rows = (count + cols - 1) / cols;
                let card = rect(x, y, w, s(60) + rows * (th + s(38)));
                self.card(&c, &card, 0.0);
                self.chip(&c, x + s(16), y + s(30), s(34), "\u{E790}");
                c.text(tr("Wallpaper home page"), &rect(x + s(62), y + s(8), w - s(80), s(44)), &self.fonts.bold, k.text, LEFT);
                self.make_thumbs(buf.dc, tw, th);
                let own = self.set.wallpaper.strip_prefix("file:").filter(|_| self.wall_custom_ok).map(str::to_string);
                if own.is_some() && self.own_thumb.as_ref().is_none_or(|(n, t)| Some(n) != own.as_ref() || t.w != tw) {
                    let sf = Surface::new(buf.dc, tw, th);
                    let name = own.clone().unwrap_or_default();
                    if let Some(i) = store::wall_file(&self.dir, &name).and_then(|p| Image::from_file(&p)) {
                        Canvas::new(sf.dc).cover(&i, tw, th);
                    }
                    self.own_thumb = Some((name, sf));
                }
                for i in 0..count {
                    let tx = x + s(18) + (i % cols) * (tw + s(14));
                    let ty = y + s(56) + (i / cols) * (th + s(38));
                    self.wall_tile(&c, buf, rect(tx, ty, tw, th), i as usize, k.field);
                }
                y = card.bottom + gap;

                self.mode_row(&c, row(y));
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E734}", "Bar bookmark", "Deretan bookmark di bawah kotak alamat", 1);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E8FD}", "Tab vertikal", "Tab berjajar ke bawah di sisi kiri. Ctrl+Shift+,", 5);
                y += rh + gap;
            }
            1 => {
                self.toggle_row(&c, row(y), "\u{ECAD}", "Aurora Hidup", "Aurora di wallpaper Velora menyala mengikuti memori dan waktu", 3);
                y += rh + gap;
                let labels = ["5 menit", "10 menit", "30 menit", "1 jam"];
                let l = self.probe(&c, right, &labels);
                self.row_card(&c, row(y), "\u{E916}", "Tab Bara: waktu hangus", "Tab privat yang menutup dirinya sendiri", l, 0.0);
                let sel = BURNS.iter().position(|v| *v == self.set.burn_min).unwrap_or(1);
                self.segments(&c, right, y + rh / 2, &labels, sel, BURN);
                y += rh + gap;
                self.button_row(&c, row(y), "\u{E710}", "Buka Tab Bara", "Riwayat dan cookie-nya ikut hangus. Ctrl+Shift+E", "Nyalakan", 4, true);
                y += rh + gap;
                self.button_row(&c, row(y), "\u{E708}", "Padamkan", "Tidurkan semua tab lain sekarang, tanpa menutupnya", "Padamkan", 5, true);
                y += rh + gap;
            }
            2 => {
                let total = self.mem_total();
                let card = rect(x, y, w, s(132));
                self.card(&c, &card, 0.0);
                let ring = rect(x + s(24), y + s(20), s(92), s(92));
                c.arc(&ring, s(9), op(k.hover), 0.0, 360.0);
                c.arc(&ring, s(9), ga, -90.0, (360.0 * self.heat()).max(4.0));
                c.text(&format!("{:.0}%", self.heat() * 100.0), &ring, &self.fonts.bold, k.text, CENTER);
                c.text(&format!("{total} MB"), &rect(x + s(140), y + s(24), w - s(320), s(40)), &self.fonts.head, k.text, LEFT);
                let asleep = self.tabs.iter().filter(|t| t.view.as_ref().is_some_and(|v| v.is_suspended())).count();
                let unloaded = self.tabs.iter().filter(|t| t.page == Page::Web && t.view.is_none()).count();
                let own = self.mem.first().map_or(0.0, |m| m.bytes as f64 / 1048576.0);
                c.text(&trf("Aplikasi Velora {} MB, sisanya mesin web", &[&format!("{own:.1}")]), &rect(x + s(140), y + s(64), w - s(320), s(22)), &self.fonts.ui, k.dim, LEFT);
                c.text(&trf("{} tab tidur  ·  {} tab belum dimuat", &[&asleep, &unloaded]), &rect(x + s(140), y + s(86), w - s(320), s(22)), &self.fonts.ui, k.dim, LEFT);
                self.pill(&c, rect(right - s(132), y + s(48), s(132), s(38)), "\u{E950}", "Rincian", Hit::Set(BUTTON, 2), false);
                y = card.bottom + gap;
                {
                    let labels = ["Seimbang", "Hemat RAM", "Super Hemat"];
                    let cur = mem_preset_index(self.set.mem_limit, self.set.sleep_secs, self.set.discard_min);
                    let sub = match cur {
                        Some(0) => "Tanpa reload, seimbang untuk harian",
                        Some(1) => "Tanpa reload, tidur & pangkas RAM lebih cepat",
                        Some(2) => "Paling ringan, tab lama dilepas setelah 15 menit",
                        _ => "Pengaturan kustom",
                    };
                    self.pick_row(&c, row(y), "\u{E945}", "Profil memori", sub, &labels, cur.unwrap_or(usize::MAX), PRESET);
                    y += rh + gap;
                }
                self.limit_row(&c, row(y));
                y += rh + gap;
                let labels = ["15 dtk", "30 dtk", "1 mnt", "5 mnt"];
                let l = self.probe(&c, right, &labels);
                self.row_card(&c, row(y), "\u{E708}", "Tidurkan tab", "Kecuali yang bersuara atau mengunduh", l, 0.0);
                let sel = SLEEPS.iter().position(|v| *v == self.set.sleep_secs).unwrap_or(1);
                self.segments(&c, right, y + rh / 2, &labels, sel, SLEEP);
                y += rh + gap;
                let labels = ["Tidak", "5 mnt", "15 mnt", "30 mnt"];
                let l = self.probe(&c, right, &labels);
                self.row_card(&c, row(y), "\u{E74D}", "Lepas dari memori", "Paling hemat, tapi isian formulir hilang", l, 0.0);
                let sel = DISCARDS.iter().position(|v| *v == self.set.discard_min).unwrap_or(0);
                self.segments(&c, right, y + rh / 2, &labels, sel, DISCARD);
                y += rh + gap;
                {
                    let labels = ["Otomatis", "2", "3", "5"];
                    let sel = PROC_LIMITS.iter().position(|v| *v == self.set.proc_limit).unwrap_or(2);
                    self.pick_row(&c, row(y), "\u{E9F5}", "Batas proses mesin", "Batasi proses renderer Chromium agar hemat 100–250 MB RAM", &labels, sel, PROCLIM);
                    y += rh + gap;
                }
                {
                    let labels = ["Otomatis", "Mati"];
                    let sel = self.set.gpu_mode.min(1) as usize;
                    self.pick_row(&c, row(y), "\u{E7F4}", "Mode GPU", "Otomatis: pakai GPU saat perlu & pangkas saat teks; Mati: hemat ~100 MB RAM", &labels, sel, GPUMODE);
                    y += rh + gap;
                }
                self.toggle_row(&c, row(y), "\u{E718}", "Tidurkan tab tersemat", "Tidurkan juga tab Pin saat menganggur (tetap tanpa reload)", 12);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E945}", "Lepas tab terlama saat lewat batas", "Saat RAM lewat batas, lepas 1 tab biasa terlama yang tidur (tab Pin aman)", 13);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E950}", "Hemat tulis SSD (cache di RAM)", "Simpan cache di RAM untuk kurangi penulisan SSD (berlaku setelah mulai ulang)", 11);
                y += rh + gap;
                self.button_row(&c, row(y), "\u{E74D}", "Bersihkan cache (tetap login)", "Hapus cache web & GPU tanpa keluar dari akun yang sedang login", "Bersihkan", 15, false);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E74D}", "Bersihkan cache otomatis saat keluar", "Hapus cache web & GPU tiap Velora ditutup (semua akun tetap login)", 15);
                y += rh + gap;
                if self.env.is_some() && self.ram_cache_changed {
                    self.button_row(&c, row(y), "\u{E72C}", "Mulai ulang mesin untuk menerapkan perubahan performa", "Semua halaman yang terbuka akan dimuat ulang", "Terapkan", 7, true);
                    y += rh + gap;
                }
            }
            3 => {
                let n = engine::BLOCK_COUNT.get();
                self.toggle_row(&c, row(y), "\u{EA18}", "Blokir iklan dan pelacak", &trf("{} permintaan diblokir sejak Velora dibuka", &[&n]), 0);
                y += rh + gap;
                {
                    let shield_n = engine::community_block_len();
                    let shield_sub = if self.shield_rx.is_some() {
                        tr("Sedang mengunduh daftar filter komunitas…").to_string()
                    } else if shield_n > 0 && self.shield_news {
                        trf("{} domain aktif · Pembaruan filter tersedia", &[&shield_n])
                    } else if shield_n > 0 {
                        trf("{} domain filter komunitas aktif (~1–2 MB)", &[&shield_n])
                    } else {
                        tr("Unduh daftar filter ringan (~1–2 MB) untuk blokir iklan membandel tanpa ekstensi").to_string()
                    };
                    let btn_lbl = if self.shield_rx.is_some() { "Mengunduh…" } else { "Perbarui" };
                    self.button_row(&c, row(y), "\u{E83D}", "Daftar filter Velora Shield", &shield_sub, btn_lbl, 14, shield_n == 0 || self.shield_news);
                    y += rh + gap;
                }
                self.toggle_row(&c, row(y), "\u{E72E}", "Selalu gunakan HTTPS", "Otomatis tingkatkan tautan http:// ke https:// kecuali alamat lokal", 6);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E71B}", "Bersihkan pelacak URL", "Hapus parameter pelacak seperti utm_*, fbclid, gclid, dan si otomatis", 7);
                y += rh + gap;
                self.pick_row(
                    &c,
                    row(y),
                    "\u{E83D}",
                    "Pencegahan pelacakan mesin",
                    "Perlindungan pelacak bawaan WebView2",
                    &["Mati", "Dasar", "Seimbang", "Ketat"],
                    (self.set.tracking_level as usize).min(3),
                    TRACK,
                );
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E70F}", "Isi otomatis formulir", "Izinkan mesin menyarankan isian formulir yang tersimpan", 8);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E8D7}", "Simpan kata sandi bawaan", "Tawarkan penyimpanan kata sandi di mesin WebView2", 9);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E774}", "Pratinjau tautan aman", "Tampilkan alamat tujuan di pojok kiri bawah saat kursor di atas tautan", 10);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E721}", "Saran pencarian otomatis", "Tampilkan saran kata kunci saat mengetik di kotak alamat", 14);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E81C}", "Bersihkan riwayat lama (> 30 hari)", "Hapus otomatis riwayat kunjungan yang lebih lama dari 30 hari", 16);
                y += rh + gap;
                {
                    let len = self.custom_block.len();
                    let ch = s(58) + len as i32 * s(36) + if len == 0 { s(26) } else { s(8) };
                    let card = rect(x, y, w, ch);
                    self.card(&c, &card, 0.0);
                    c.text(tr("Filter blokir kustom"), &rect(x + s(18), y + s(14), w - s(160), s(26)), &self.fonts.bold, k.text, LEFT);
                    let bw = c.text_width(tr("Tambah domain"), &self.fonts.semi) + s(48);
                    self.pill(&c, rect(x + w - s(16) - bw, y + s(11), bw, s(32)), "\u{E710}", "Tambah domain", Hit::AddCustomBlock, false);
                    if len == 0 {
                        c.text(tr("Belum ada domain kustom. Tambahkan domain iklan/pengganggu sendiri."), &rect(x + s(18), y + s(46), w - s(36), s(24)), &self.fonts.small, k.dim, LEFT);
                    } else {
                        for ci in 0..len {
                            let ry = y + s(52) + ci as i32 * s(36);
                            c.text(&self.custom_block[ci], &rect(x + s(18), ry, w - s(76), s(30)), &self.fonts.ui, k.text, LEFT);
                            self.button(&c, rect(x + w - s(46), ry, s(30), s(30)), "\u{E711}", Hit::CustomBlockDel(ci), true, Some(k.dim));
                        }
                    }
                    y = card.bottom + gap;
                }
                if !self.allowlist.is_empty() {
                    let len = self.allowlist.len();
                    let ch = s(48) + len as i32 * s(36);
                    let card = rect(x, y, w, ch);
                    self.card(&c, &card, 0.0);
                    c.text(tr("Situs dikecualikan"), &rect(x + s(18), y + s(12), w - s(36), s(24)), &self.fonts.bold, k.text, LEFT);
                    for ai in 0..len {
                        let ry = y + s(42) + ai as i32 * s(36);
                        c.text(&self.allowlist[ai], &rect(x + s(18), ry, w - s(76), s(30)), &self.fonts.ui, k.text, LEFT);
                        self.button(&c, rect(x + w - s(46), ry, s(30), s(30)), "\u{E711}", Hit::AllowDel(ai), true, Some(k.dim));
                    }
                    y = card.bottom + gap;
                }
                if !self.perms.is_empty() {
                    let len = self.perms.len();
                    let ch = s(48) + len as i32 * s(36);
                    let card = rect(x, y, w, ch);
                    self.card(&c, &card, 0.0);
                    c.text(tr("Izin situs tersimpan"), &rect(x + s(18), y + s(12), w - s(36), s(24)), &self.fonts.bold, k.text, LEFT);
                    for pi in 0..len {
                        let ry = y + s(42) + pi as i32 * s(36);
                        let allow = self.perms[pi].allow;
                        let lbl = format!("{}  ·  {}", self.perms[pi].host, tr(engine::perm_label(&self.perms[pi].kind)));
                        let state = tr(if allow { "Diizinkan" } else { "Ditolak" });
                        let sw = c.text_width(state, &self.fonts.small) + s(18);
                        c.text(&lbl, &rect(x + s(18), ry, w - s(76) - sw, s(30)), &self.fonts.ui, k.text, LEFT);
                        c.text(state, &rect(x + w - s(54) - sw, ry, sw, s(30)), &self.fonts.small, if allow { self.ac() } else { k.dim }, RIGHT);
                        self.button(&c, rect(x + w - s(46), ry, s(30), s(30)), "\u{E711}", Hit::PermDel(pi), true, Some(k.dim));
                    }
                    y = card.bottom + gap;
                }
                self.button_row(&c, row(y), "\u{E81C}", "Riwayat", &trf("{} halaman tersimpan di komputer ini", &[&self.history.len()]), "Hapus riwayat", 0, false);
                y += rh + gap;
                self.button_row(&c, row(y), "\u{E894}", "Cookie, cache, dan data situs", "Kamu akan keluar dari semua akun di Velora", "Hapus data", 1, false);
                y += rh + gap;
            }
            4 => {
                self.pick_row(&c, row(y), "\u{F2B7}", "Bahasa", "Bahasa halaman web ikut berubah setelah Velora dibuka ulang", &lang::LANGS.map(|l| l.0), self.set.lang, LANG);
                y += rh + gap;
                self.pick_row(&c, row(y), "\u{E721}", "Mesin pencari", "Dipakai saat ketikan bukan alamat", &ENGINES.map(|e| e.0), self.set.engine, ENGINE);
                y += rh + gap;
                self.toggle_row(&c, row(y), "\u{E81C}", "Pulihkan tab saat Velora dibuka", "Halaman baru dimuat ketika tabnya diklik", 2);
                y += rh + gap;
                if crate::store::package().is_none() {
                    if self.is_default {
                        self.row_card(&c, row(y), "\u{E73E}", "Browser default", "Tautan dari aplikasi lain dibuka di Velora", right, 0.0);
                    } else {
                        self.button_row(&c, row(y), "\u{E774}", "Browser default", "Buka pengaturan Windows, lalu pilih Velora", "Jadikan default", 8, false);
                    }
                    y += rh + gap;
                }
                self.button_row(&c, row(y), "\u{E8B5}", "Impor dari Chrome & browser lain", "Bookmark & halaman awal dari Chrome, Edge, Brave, Vivaldi, Opera, atau berkas HTML", "Impor", 9, false);
                y += rh + gap;
                self.button_row(&c, row(y), "\u{EDE1}", "Ekspor bookmark (HTML)", "Simpan semua bookmark ke berkas standar browser lain", "Ekspor", 10, false);
                y += rh + gap;
                self.button_row(&c, row(y), "\u{E74E}", "Backup profil Velora", "Simpan pengaturan, bookmark, ruang kerja, izin, dan filter ke satu berkas", "Backup", 11, false);
                y += rh + gap;
                self.button_row(&c, row(y), "\u{E777}", "Pulihkan profil Velora", "Muat ulang data profil dari berkas cadangan (.json)", "Pulihkan", 12, false);
                y += rh + gap;
                let dir = self.dir.display().to_string();
                self.button_row(&c, row(y), "\u{E8B7}", "Folder data", &dir, "Buka folder", 3, false);
                y += rh + gap;
            }
            5 => {
                const KEYS: [(&str, &str); 24] = [
                    ("Tab baru", "Ctrl+T"), ("Tab Bara", "Ctrl+Shift+E"), ("Tutup tab", "Ctrl+W"),
                    ("Buka lagi tab tertutup", "Ctrl+Shift+T"), ("Pindah tab", "Ctrl+Tab"), ("Kotak alamat", "Ctrl+L"),
                    ("Bookmark halaman", "Ctrl+D"), ("Riwayat", "Ctrl+H"), ("Unduhan", "Ctrl+J"), ("Cari di halaman", "Ctrl+F"),
                    ("Command Palette", "Ctrl+Shift+P"), ("Split View", "Ctrl+Shift+S"), ("Sematkan tab", "Alt+Shift+P"),
                    ("Terjemahkan halaman", "Alt+T"),
                    ("Tangkapan layar", "Ctrl+Shift+X"), ("Salin tangkapan layar", "Ctrl+Shift+C"), ("Alat pengembang", "F12"),
                    ("Perbesar / perkecil", "Ctrl+±"), ("Jendela privat", "Ctrl+Shift+N"), ("Muat ulang", "F5"),
                    ("Layar penuh", "F11"), ("Home page", "Alt+Home"), ("Video di jendela kecil", "Alt+P"), ("Tab vertikal", "Ctrl+Shift+,"),
                ];
                let cols = if w >= s(620) { 2 } else { 1 };
                let cw = (w - (cols - 1) * gap) / cols;
                for (i, (name, keys)) in KEYS.iter().enumerate() {
                    let r = rect(x + (i as i32 % cols) * (cw + gap), y + (i as i32 / cols) * s(58), cw, s(50));
                    self.card(&c, &r, 0.0);
                    let mut kx = r.right - s(12);
                    for key in keys.split('+').rev() {
                        let kw = (c.text_width(key, &self.fonts.semi) + s(18)).max(s(30));
                        let kr = rect(kx - kw, r.top + s(11), kw, s(27));
                        c.round(&RECT { bottom: kr.bottom + s(2), ..kr }, s(7), op(lerp(k.hover, ac, 0.35)));
                        c.round(&kr, s(7), op(k.hover));
                        c.text(key, &kr, &self.fonts.semi, k.text, CENTER);
                        kx -= kw + s(6);
                    }
                    c.text(tr(name), &RECT { left: r.left + s(18), top: r.top, right: kx, bottom: r.bottom }, &self.fonts.bold, k.text, LEFT);
                }
                y += (KEYS.len() as i32 + cols - 1) / cols * s(58);
            }
            6 => {
                self.account_card(&c, rect(x, y, w, s(104)));
                y += s(104) + gap;
                self.row_card(&c, row(y), "\u{EA18}", "Privasi akun", "Hanya nama, email, dan foto yang disimpan, di komputer ini saja", right, 0.0);
                y += rh + gap;
            }
            7 => y = self.paint_dns(&c, x, y, w),
            _ => {
                let card = rect(x, y, w, s(278));
                self.card(&c, &card, 0.0);
                let cx = x + w / 2;
                c.logo(cx - s(46), y + s(24), s(92));
                c.text("Velora Browser", &rect(x, y + s(126), w, s(40)), &self.fonts.head, k.text, CENTER);
                c.text(&trf("Versi {}", &[&env!("CARGO_PKG_VERSION")]), &rect(x, y + s(166), w, s(24)), &self.fonts.bold, ac, CENTER);
                let e = trf("Aplikasi ditulis dengan Rust  ·  Mesin web: WebView2 {}", &[&engine::version()]);
                c.text(&e, &rect(x + s(16), y + s(196), w - s(32), s(24)), &self.fonts.ui, k.dim, CENTER);
                c.text(tr("Berbasis Madify oleh madriztra (Lisensi MIT)"), &rect(x + s(16), y + s(226), w - s(32), s(24)), &self.fonts.small, k.dim, CENTER);
                y = card.bottom + gap;
                self.button_row(&c, row(y), "\u{E943}", "Sumber asli: Madify", "Dibangun di atas kode sumber terbuka Madify oleh madriztra (MIT)", "Buka GitHub", 13, false);
                y += rh + gap;
                if crate::store::package().is_none() {
                    self.toggle_row(&c, row(y), "\u{E895}", "Beri tahu versi baru", "Velora menanyakan rilis terbaru ke GitHub", 4);
                    y += rh + gap;
                }
                self.button_row(&c, row(y), "\u{E768}", "Putar ulang sambutan", "Animasi pembuka dan pilihan awal", "Putar", 6, false);
                y += rh + gap;
            }
        }
        let max = (y + self.scroll + s(14) - area.bottom).max(0);
        self.scroll_max = max;

        // sidebar, digambar terakhir supaya selalu di atas
        let nav = rect(s(16), area.top + s(20), nw, area.bottom - area.top - s(40));
        self.card(&c, &nav, 0.0);
        c.logo(nav.left + s(15), nav.top + s(16), s(34));
        if wide {
            c.text("Velora", &rect(nav.left + s(60), nav.top + s(14), nw - s(70), s(38)), &self.fonts.title, k.text, LEFT);
        }
        // Di jendela pendek jaraknya dirapatkan supaya semua menu tetap terlihat.
        let step = ((nav.bottom - nav.top - s(76)) / SECTIONS.len() as i32).clamp(s(20), s(46));
        for (i, (name, _, g)) in SECTIONS.iter().enumerate() {
            let hit = Hit::Nav(i);
            let r = rect(nav.left + s(9), nav.top + s(66) + i as i32 * step, nw - s(18), step - s(4).min(step / 8));
            if r.bottom > nav.bottom {
                break;
            }
            let v = self.glow(hit);
            let on = i == sec;
            if on {
                c.round2(&r, s(12), 0x40 << 24 | ga & 0xffffff, 0x1c << 24 | gb & 0xffffff);
                c.round2(&rect(r.left, (r.top + r.bottom) / 2 - step / 4, s(4), step / 2), s(2), ga, gb);
            } else if v > 0.0 {
                c.round(&r, s(12), ((v * 255.0) as u32) << 24 | k.hover);
            }
            let slide = if on { 0 } else { (v * s(3) as f32) as i32 };
            let fg = if on { k.text } else { lerp(k.dim, k.text, v) };
            c.text(g, &rect(r.left + s(12) + slide, r.top, s(22), r.bottom - r.top), &self.fonts.icon, if on { ac } else { fg }, CENTER);
            if wide {
                c.text(tr(name), &rect(r.left + s(46) + slide, r.top, nw - s(74), r.bottom - r.top), &self.fonts.bold, fg, LEFT);
            }
            self.hits.push((r, hit));
        }
    }

    /// Frosted Glass Hero: kartu kaca lembut dengan bias aurora di sudut + border 1px, nyaman dipandang lama.
    pub(super) fn hero(&self, c: &Canvas, r: RECT, title: &str, sub: &str, glyph: &str) {
        let s = |v: i32| self.s(v);
        let k = self.col();
        let (ga, gb) = self.grad();
        let base = lerp(k.field, k.bar, 0.22);
        c.glass_card(&r, s(20), op(base), k.border);
        // Bias aurora halus di permukaan & sudut kanan
        let wash = if self.dark { 0x22 } else { 0x1a };
        c.round2(&inset(&r, 1), s(19), wash << 24 | ga & 0xffffff, (wash / 2) << 24 | gb & 0xffffff);
        c.round(&rect(r.right - s(146), r.top + s(4), s(96), s(96)), s(48), 0x1c << 24 | ga & 0xffffff);
        let badge = rect(r.right - s(88), r.top + s(20), s(64), s(64));
        c.round2(&badge, s(20), 0x3a << 24 | ga & 0xffffff, 0x3a << 24 | gb & 0xffffff);
        c.ring(&badge, s(20), 1, k.border, k.border);
        c.text(glyph, &badge, &self.fonts.big, self.ac(), CENTER);
        // Pita aksen vertikal aurora tipis di sisi kiri kartu
        c.round2(&rect(r.left + s(12), r.top + s(22), s(4), (r.bottom - r.top - s(44)).max(s(12))), s(2), ga, gb);
        let w = r.right - r.left - s(140);
        c.text(title, &rect(r.left + s(28), r.top + s(18), w, s(40)), &self.fonts.head, k.text, LEFT);
        c.text(sub, &rect(r.left + s(28), r.top + s(58), w, s(24)), &self.fonts.semi, k.dim, LEFT);
    }

    /// Kartu untuk daftar yang masih kosong.
    pub(super) fn empty(&self, c: &Canvas, r: RECT, glyph: &str, text: &str) {
        let s = |v: i32| self.s(v);
        self.card(c, &r, 0.0);
        self.chip(c, (r.left + r.right) / 2 - s(26), r.top + s(56), s(52), glyph);
        c.text(text, &rect(r.left + s(16), r.top + s(94), r.right - r.left - s(32), s(32)), &self.fonts.bold, self.col().dim, CENTER);
    }

    /// Gambar kecil semua tema, dirender sekali di ukuran ringkas tetap (240x135) agar resize jendela tidak macet.
    pub(super) fn make_thumbs(&mut self, dc: HDC, _w: i32, _h: i32) {
        if self.thumbs.len() != scene::NAMES.len() {
            const TW: i32 = 240;
            const TH: i32 = 135;
            self.thumbs = (0..scene::NAMES.len())
                .map(|i| Surface::from_pixels(dc, &scene::render(i, 0.5, 3, TW as usize, TH as usize), TW, TH))
                .collect();
        }
    }

    /// Satu kotak wallpaper; indeks setelah tema terakhir berarti gambar sendiri. `bg` = warna di belakangnya.
    pub(super) fn wall_tile(&mut self, c: &Canvas, buf: &Surface, r: RECT, i: usize, bg: u32) {
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let (ga, gb) = self.grad();
        let ac = self.ac();
        let hit = Hit::Set(WALL, i as u8);
        let last = i == scene::NAMES.len();
        let own = self.set.wallpaper.starts_with("file:");
        let on = if last { own } else { self.set.wallpaper == format!("tema:{i}") };
        let g = self.glow(hit);
        if last && !own {
            c.fill(&r, k.page);
            c.text("\u{E710}", &r, &self.fonts.big, lerp(k.dim, ac, g), CENTER);
        } else if last {
            if let Some((_, t)) = &self.own_thumb {
                t.stretch_to(buf.dc, r.left, r.top, r.right - r.left, r.bottom - r.top);
            }
        } else {
            self.thumbs[i].stretch_to(buf.dc, r.left, r.top, r.right - r.left, r.bottom - r.top);
        }
        c.corners(&r, s(14), op(bg));
        if on {
            c.ring(&inset(&r, -s(3)), s(17), s(3), ga, gb);
            let b = rect(r.right - s(32), r.top + s(8), s(24), s(24));
            c.round2(&b, s(12), ga, gb);
            c.text("\u{E73E}", &b, &self.fonts.tiny, 0xffffff, CENTER);
        } else if g > 0.0 {
            let a = ((g * 255.0) as u32) << 24;
            c.ring(&inset(&r, -s(2)), s(16), s(2), a | ga & 0xffffff, a | gb & 0xffffff);
        }
        let name = if last { "Gambar sendiri" } else { scene::NAMES[i] };
        c.text(tr(name), &rect(r.left + s(4), r.bottom + s(5), r.right - r.left - s(8), s(24)), &self.fonts.semi, if on { ac } else { lerp(k.dim, k.text, g) }, LEFT);
        self.hits.push((RECT { bottom: r.bottom + s(28), ..r }, hit));
    }

    pub(super) fn accent_row(&mut self, c: &Canvas, r: RECT) {
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let left = r.right - s(14) - THEMES.len() as i32 * s(37);
        self.row_card(c, r, "\u{E771}", "Tema", THEMES[self.set.accent.min(THEMES.len() - 1)].0, left, 0.0);
        for (i, a) in THEMES.iter().enumerate() {
            let hit = Hit::Set(ACCENT, i as u8);
            let d = rect(left + i as i32 * s(37) + s(5), r.top + s(20), s(28), s(28));
            let g = self.glow(hit);
            if self.set.accent == i {
                c.ring(&inset(&d, -s(4)), s(18), s(2), op(a.1), op(a.2));
            }
            let p = inset(&d, s(2) - (g * s(2) as f32) as i32);
            c.round2(&p, (p.right - p.left) / 2, op(a.1), op(a.2));
            if self.set.accent == i {
                c.text("\u{E73E}", &d, &self.fonts.icon, 0xffffff, CENTER);
            }
            self.hits.push((d, hit));
        }
    }

    /// Pilihan tema sebagai jendela mini. Mengembalikan tinggi kartunya.
    fn theme_card(&mut self, c: &Canvas, x: i32, y: i32, w: i32) -> i32 {
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let n = THEMES.len() as i32;
        let cols = if w >= s(700) { 6 } else if w >= s(460) { 4 } else { 3 };
        let tw = (w - s(36) - (cols - 1) * s(12)) / cols;
        let th = s(72);
        let h = s(60) + (n + cols - 1) / cols * (th + s(32)) + s(4);
        self.card(c, &rect(x, y, w, h), 0.0);
        self.chip(c, x + s(16), y + s(30), s(34), "\u{E771}");
        c.text(tr("Tema"), &rect(x + s(62), y + s(8), w - s(80), s(44)), &self.fonts.bold, k.text, LEFT);
        for (i, t) in THEMES.iter().enumerate() {
            let r = rect(x + s(18) + (i as i32 % cols) * (tw + s(12)), y + s(56) + (i as i32 / cols) * (th + s(32)), tw, th);
            let hit = Hit::Set(ACCENT, i as u8);
            let on = self.set.accent == i;
            let m = colors(i, self.dark);
            let (a, b) = (op(t.1), op(t.2));
            let g = self.glow(hit);
            if on {
                c.round2(&inset(&r, -s(3)), s(15), a, b);
            } else {
                c.round(&inset(&r, -s(2)), s(14), op(lerp(k.hover, t.1, g)));
            }
            // jendela mini: bar, kotak alamat, kartu
            c.round(&r, s(12), op(m.page));
            c.round(&rect(r.left, r.top, tw, s(26)), s(12), op(m.bar));
            c.round2(&rect(r.left + s(8), r.top + s(9), s(8), s(8)), s(4), a, b);
            c.round(&rect(r.left + s(22), r.top + s(7), tw - s(32), s(12)), s(6), op(m.field));
            c.round2(&rect(r.left + s(8), r.top + s(34), tw - s(16), s(14)), s(6), a, b);
            c.round(&rect(r.left + s(8), r.top + s(54), (tw - s(22)) / 2, s(11)), s(5), op(m.field));
            c.round(&rect(r.left + s(14) + (tw - s(22)) / 2, r.top + s(54), (tw - s(22)) / 2, s(11)), s(5), op(m.hover));
            c.text(tr(t.0), &rect(r.left, r.bottom + s(5), tw, s(20)), &self.fonts.semi, if on { self.ac() } else { k.text }, CENTER);
            self.hits.push((r, hit));
        }
        h
    }

    // ---- DNS ----

    /// Alamat DoH yang dipilih; kosong berarti ikut sistem.
    pub(super) fn dns_url(&self) -> String {
        match self.set.dns {
            0 => String::new(),
            i if i < DNS.len() - 1 => DNS[i].2.into(),
            _ => self.set.dns_own.clone(),
        }
    }

    fn pick_dns(&mut self, i: usize) {
        let own = DNS.len() - 1;
        if i >= own && (self.set.dns_own.is_empty() || self.set.dns == own) {
            // Alamatnya diketik di kotak alamat, satu-satunya kotak ketik di Madify.
            self.set_edit("dns:https://");
            self.typed = true;
            unsafe {
                let _ = SetFocus(Some(self.edit));
                SendMessageW(self.edit, 0x00B1, Some(WPARAM(99)), Some(LPARAM(99))); // EM_SETSEL: kursor di ujung
            }
            return;
        }
        self.set.dns = i.min(own);
    }

    /// Tangani ketikan "dns:https://…". Benar bila itu memang perintah DNS.
    pub(super) fn typed_dns(&mut self, t: &str) -> bool {
        let Some(v) = t.trim().strip_prefix("dns:") else { return false };
        match store::doh_url(v) {
            Some(u) => {
                self.set.dns_own = u;
                self.set.dns = DNS.len() - 1;
                self.save_settings();
            }
            None => self.modals.push(Modal::Msg(tr("Alamat DNS harus berupa server DoH, contohnya dns:https://dns.google/dns-query").into())),
        }
        self.typed = false;
        self.shown_url.1 = "\0".into();
        self.section = 7;
        self.open_page(Page::Settings);
        true
    }

    fn paint_dns(&mut self, c: &Canvas, x: i32, mut y: i32, w: i32) -> i32 {
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let gap = s(12);
        let (ga, gb) = self.grad();
        let cols = if w >= s(640) { 4 } else { 2 };
        let tw = (w - (cols - 1) * gap) / cols;
        for (i, d) in DNS.iter().enumerate() {
            let r = rect(x + (i as i32 % cols) * (tw + gap), y + (i as i32 / cols) * (s(100) + gap), tw, s(100));
            let hit = Hit::Set(DNSKEY, i as u8);
            let on = self.set.dns == i;
            let g = self.glow(hit);
            if on {
                c.round2(&inset(&r, -s(2)), s(18), ga, gb);
                c.round(&r, s(16), op(lerp(k.field, k.hover, g * 0.35)));
            } else {
                self.card(c, &r, g);
            }
            let glyph = match i { 0 => "\u{E7F8}", 3 => "\u{EA18}", 4 => "\u{E733}", 6 => "\u{E716}", 7 => "\u{E70F}", _ => "\u{E774}" };
            self.chip(c, r.left + s(14), r.top + s(30), s(34), glyph);
            if on {
                c.text("\u{E73E}", &rect(r.right - s(38), r.top + s(16), s(28), s(28)), &self.fonts.icon, self.ac(), CENTER);
            }
            let sub = if i + 1 < DNS.len() { tr(d.1) } else if self.set.dns_own.is_empty() { tr("Server DoH pilihanmu") } else { host_of(&self.set.dns_own) };
            c.text(tr(d.0), &rect(r.left + s(16), r.top + s(50), tw - s(28), s(24)), &self.fonts.bold, k.text, LEFT);
            c.text(sub, &rect(r.left + s(16), r.top + s(72), tw - s(28), s(20)), &self.fonts.small, k.dim, LEFT);
            self.hits.push((r, hit));
        }
        y += (DNS.len() as i32 + cols - 1) / cols * (s(100) + gap);
        let r = rect(x, y, w, s(68));
        if self.env.is_some() && engine::dns_active() != self.dns_url() {
            self.button_row(c, r, "\u{E72C}", "Terapkan sekarang", "Semua halaman yang terbuka akan dimuat ulang", "Terapkan", 7, true);
        } else {
            let safe = if self.set.dns == 0 { "DNS Windows kamu tidak diubah" } else { "Terenkripsi, dan hanya berlaku di Velora" };
            let t = if self.set.dns == 0 { "DNS bawaan sistem dipakai" } else { "DNS pilihanmu dipakai" };
            self.row_card(c, r, "\u{E72E}", t, safe, r.right - s(18), 0.0);
        }
        y + s(68) + s(10)
    }

    // ---- halaman galat ----

    fn paint_error(&mut self, c: &Canvas, title: &str, sub: &str) {
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let a = self.content;
        c.fill(&a, k.page);
        let w = s(620).min(a.right - s(40));
        let x = (a.right - w) / 2;
        let y = ((a.top + a.bottom) / 2 - s(170)).max(a.top + s(16));
        self.card(c, &rect(x, y, w, s(320)), 0.0);
        let (ga, gb) = self.grad();
        c.round2(&rect(a.right / 2 - s(40), y + s(30), s(80), s(80)), s(26), 0x38 << 24 | ga & 0xffffff, 0x38 << 24 | gb & 0xffffff);
        c.logo(a.right / 2 - s(24), y + s(46), s(48));
        c.text(tr(title), &rect(x + s(16), y + s(126), w - s(32), s(40)), &self.fonts.head, k.text, CENTER);
        let host = host_of(&self.tabs[self.active].url).to_string();
        c.text(&host, &rect(x + s(16), y + s(166), w - s(32), s(24)), &self.fonts.semi, self.ac(), CENTER);
        c.text(tr(sub), &rect(x + s(16), y + s(192), w - s(32), s(24)), &self.fonts.ui, k.dim, CENTER);
        let bw = c.text_width(tr("Coba lagi"), &self.fonts.semi) + s(70);
        let dw = c.text_width(tr("Pilih DNS"), &self.fonts.semi) + s(70);
        let l = a.right / 2 - (bw + dw + s(10)) / 2;
        self.pill(c, rect(l, y + s(242), bw, s(42)), "\u{E72C}", "Coba lagi", Hit::Reload, true);
        self.pill(c, rect(l + bw + s(10), y + s(242), dw, s(42)), "\u{E774}", "Pilih DNS", Hit::PickDns, false);
    }

    pub(super) fn mode_row(&mut self, c: &Canvas, r: RECT) {
        let sel = self.set.mode.min(2) as usize;
        self.pick_row(c, r, "\u{E706}", "Mode warna", "Otomatis mengikuti Windows", &["Otomatis", "Gelap", "Terang"], sel, MODE);
    }

    pub(super) fn limit_row(&mut self, c: &Canvas, r: RECT) {
        let sel = LIMITS.iter().position(|v| *v == self.set.mem_limit).unwrap_or(3);
        self.pick_row(c, r, "\u{EC4A}", "Batas memori", "Lewat batas, tab lain langsung ditidurkan", &["Mati", "350 MB", "500 MB", "800 MB", "1.5 GB"], sel, LIMIT);
    }

    /// Baris dengan pilihan bersegmen di kanan.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pick_row(&mut self, c: &Canvas, r: RECT, glyph: &str, title: &str, sub: &str, labels: &[&str], sel: usize, key: u8) {
        let right = r.right - self.s(18);
        let l = self.probe(c, right, labels);
        self.row_card(c, r, glyph, title, sub, l, 0.0);
        self.segments(c, right, (r.top + r.bottom) / 2, labels, sel, key);
    }

    /// Tepi kiri pilihan bersegmen tanpa menggambarnya.
    pub(super) fn probe(&self, c: &Canvas, right: i32, labels: &[&str]) -> i32 {
        right - self.s(8) - labels.iter().map(|l| c.text_width(tr(l), &self.fonts.semi) + self.s(26)).sum::<i32>()
    }

    pub(super) fn toggle_row(&mut self, c: &Canvas, r: RECT, glyph: &str, title: &str, sub: &str, i: usize) {
        let hit = Hit::Set(TOGGLE, i as u8);
        let right = r.right - self.s(18);
        self.row_card(c, r, glyph, title, sub, right - self.s(50), self.glow(hit));
        self.toggle(c, right, (r.top + r.bottom) / 2, i);
        self.hits.push((r, hit));
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn button_row(&mut self, c: &Canvas, r: RECT, glyph: &str, title: &str, sub: &str, label: &str, id: u8, main: bool) {
        let bw = c.text_width(tr(label), &self.fonts.semi) + self.s(40);
        let right = r.right - self.s(18);
        self.row_card(c, r, glyph, title, sub, right - bw, 0.0);
        let cy = (r.top + r.bottom) / 2;
        self.pill(c, rect(right - bw, cy - self.s(18), bw, self.s(36)), "", label, Hit::Set(BUTTON, id), main);
    }

    pub(super) fn set_option(&mut self, key: u8, v: u8) {
        let i = v as usize;
        match key {
            WALL if i < scene::NAMES.len() => self.handle(Ev::Wallpaper(format!("tema:{i}"))),
            WALL => self.modals.push(Modal::PickImage),
            ACCENT => {
                self.set.accent = i.min(THEMES.len() - 1);
                self.apply_mode();
            }
            DNSKEY => self.pick_dns(i),
            MODE => {
                self.set.mode = v;
                self.apply_mode();
            }
            SLEEP => self.set.sleep_secs = SLEEPS[i.min(3)],
            DISCARD => self.set.discard_min = DISCARDS[i.min(3)],
            LIMIT => self.set.mem_limit = LIMITS[i.min(4)],
            PRESET => {
                let idx = i.min(MEM_PRESETS.len() - 1);
                let (lim, slp, dsc) = MEM_PRESETS[idx];
                self.set.mem_limit = lim;
                self.set.sleep_secs = slp;
                self.set.discard_min = dsc;
                let (pl, gm, sp, sd) = match idx {
                    0 => (5, 0, true, false), // Seimbang
                    1 => (3, 0, true, true),  // Hemat RAM
                    _ => (2, 1, true, true),  // Super Hemat
                };
                if self.set.proc_limit != pl || self.set.gpu_mode != gm {
                    self.set.proc_limit = pl;
                    self.set.gpu_mode = gm;
                    self.ram_cache_changed = true;
                }
                self.set.sleep_pinned = sp;
                self.set.smart_discard = sd;
            }
            PROCLIM => {
                let next = PROC_LIMITS[i.min(3)];
                if self.set.proc_limit != next {
                    self.set.proc_limit = next;
                    self.ram_cache_changed = true;
                }
            }
            GPUMODE => {
                let next = v.min(1);
                if self.set.gpu_mode != next {
                    self.set.gpu_mode = next;
                    self.ram_cache_changed = true;
                }
            }
            BURN => self.set.burn_min = BURNS[i.min(3)],
            LANG => {
                self.set.lang = i.min(lang::LANGS.len() - 1);
                lang::set(self.set.lang);
            }
            ENGINE => self.set.engine = i.min(ENGINES.len() - 1),
            TRACK => {
                self.set.tracking_level = v.min(3);
                self.sync_privacy();
            }
            TOGGLE => match i {
                0 => {
                    self.set.adblock = !self.set.adblock;
                    engine::ADBLOCK.set(self.set.adblock);
                    for t in &self.tabs {
                        if let Some(v) = &t.view {
                            let is_ext = t.url.starts_with("chrome-extension://");
                            let host = host_of(&t.url);
                            let on = self.set.adblock && !is_ext && !store::is_allowed(host, &self.allowlist);
                            v.set_adblock(on);
                        }
                    }
                }
                1 => self.set.bookmark_bar = !self.set.bookmark_bar,
                2 => self.set.restore = !self.set.restore,
                3 => self.set.live_wall = !self.set.live_wall,
                5 => self.set.side_tabs = !self.set.side_tabs,
                6 => self.set.https_only = !self.set.https_only,
                7 => self.set.strip_tracking = !self.set.strip_tracking,
                8 => {
                    self.set.autofill = !self.set.autofill;
                    self.sync_privacy();
                }
                9 => {
                    self.set.save_pass = !self.set.save_pass;
                    self.sync_privacy();
                }
                10 => {
                    self.set.status_bar = !self.set.status_bar;
                    self.sync_privacy();
                }
                11 => {
                    self.set.ram_cache = !self.set.ram_cache;
                    self.ram_cache_changed = true;
                }
                12 => self.set.sleep_pinned = !self.set.sleep_pinned,
                13 => self.set.smart_discard = !self.set.smart_discard,
                14 => self.set.search_suggest = !self.set.search_suggest,
                15 => self.set.auto_clean_cache = !self.set.auto_clean_cache,
                16 => {
                    self.set.auto_prune_history = !self.set.auto_prune_history;
                    if self.set.auto_prune_history && !self.private && store::prune_old_history(&mut self.history, 30) {
                        self.history_dirty = true;
                    }
                }
                _ => self.set.updates = !self.set.updates,
            },
            _ => match i {
                0 => self.modals.push(Modal::ConfirmClearHistory),
                1 => self.modals.push(Modal::ConfirmClearData),
                2 => self.open_page(Page::Memory),
                3 => {
                    let root = std::env::var_os("SystemRoot").filter(|s| !s.is_empty()).unwrap_or_else(|| "C:\\Windows".into());
                    let explorer = std::path::Path::new(&root).join("explorer.exe");
                    let _ = std::process::Command::new(explorer).arg(&self.dir).spawn();
                }
                4 => self.command(Cmd::Burn),
                6 => self.intro_start(),
                7 => self.restart_engine(),
                8 => {
                    if let Err(e) = crate::shell::ask_default() {
                        self.modals.push(Modal::Msg(format!("{}\n\n{e}", tr("Pengaturan Windows tidak bisa dibuka."))));
                    }
                }
                9 => self.modals.push(Modal::ImportMenu),
                10 => self.modals.push(Modal::PickExportBookmarks),
                11 => self.modals.push(Modal::PickBackupSave),
                12 => self.modals.push(Modal::PickBackupOpen),
                13 => self.open_new("https://github.com/madriztra/Madify-Source"),
                14 => self.start_shield_update(),
                15 => self.clear_cache(),
                _ => self.handle(Ev::Douse),
            },
        }
        if key != BUTTON {
            self.save_settings();
        }
    }

    // ---- riwayat, bookmark, memori ----

    fn paint_list(&mut self, buf: &Surface) {
        let c = Canvas::new(buf.dc);
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let area = self.content;
        let (ga, gb) = self.grad();
        c.fill(&area, k.page);
        let page = self.tabs[self.active].page;
        let w = s(860).min(area.right - s(40));
        let x = (area.right - w) / 2;
        let rh = s(64);
        let n = self.row_count();
        let filter_h = if self.list_filter_visible() { s(54) } else { 0 };
        self.scroll_max = (filter_h + s(150) + n as i32 * rh + s(20) - (area.bottom - area.top)).max(0);
        let y0 = area.top + filter_h + s(20) - self.scroll;
        let hero = rect(x, y0, w, s(104));
        let (glyph, sub) = match page {
            Page::History => ("\u{E81C}", trf("{} kunjungan tersimpan di komputer ini", &[&n])),
            Page::Bookmarks => ("\u{E735}", trf("{} situs tersimpan", &[&n])),
            _ => ("\u{E950}", trf("Total {} MB  ·  diperbarui otomatis", &[&self.mem_total()])),
        };
        self.hero(&c, hero, tr(page.info().map_or("", |p| p.2)), &sub, glyph);
        if page == Page::History && !self.history.is_empty() {
            let bw = c.text_width(tr("Hapus semua"), &self.fonts.semi) + s(62);
            self.pill(&c, rect(hero.right - s(168) - bw, y0 + s(33), bw, s(38)), "\u{E74D}", "Hapus semua", Hit::ClearHistory, false);
        } else if page == Page::Bookmarks {
            let bw = c.text_width(tr("Tambah"), &self.fonts.semi) + s(62);
            self.pill(&c, rect(hero.right - s(28) - bw, y0 + s(33), bw, s(38)), "\u{E710}", "Tambah", Hit::AddMark, true);
        }
        let y1 = y0 + s(120);
        if n == 0 {
            let m = if !self.list_filter.is_empty() {
                tr("Tidak ada hasil yang cocok.")
            } else if page == Page::History {
                tr("Belum ada riwayat")
            } else {
                tr("Belum ada bookmark. Klik bintang di kotak alamat untuk menambah.")
            };
            self.empty(&c, rect(x, y1, w, s(160)), glyph, m);
        }
        let mut cursor_y = y1;
        let mut prev_bucket: Option<&'static str> = None;
        let mut extra_h = 0i32;
        let (now_s, secs_today) = if page == Page::History { history_time_anchor() } else { (0, 0) };
        let start_i = if page == Page::History { 0 } else { ((area.top - y1) / rh).max(0) as usize };
        if start_i > 0 {
            cursor_y = y1 + start_i as i32 * rh;
        }
        for i in start_i..n {
            if page == Page::History {
                let real = self.list_index(i).unwrap_or(i);
                if let Some(v) = self.history.get(self.history.len().saturating_sub(1 + real)) {
                    let b = history_bucket_at(v.time, now_s, secs_today);
                    if prev_bucket != Some(b) {
                        prev_bucket = Some(b);
                        let hh = s(32);
                        extra_h += hh;
                        if cursor_y + hh >= area.top && cursor_y <= area.bottom {
                            c.text(tr(b), &rect(x + s(6), cursor_y + s(4), w - s(12), s(24)), &self.fonts.semi, self.ac(), LEFT);
                        }
                        cursor_y += hh;
                    }
                }
            }
            let y = cursor_y;
            cursor_y += rh;
            if y > area.bottom {
                if page == Page::History {
                    // Hitung sisa header grup di bawah layar agar scroll_max akurat.
                    continue;
                }
                break;
            }
            if y + rh < area.top {
                continue;
            }
            let (title, sub, right, del) = self.row(i);
            let r = rect(x, y, w, rh - s(8));
            let g = self.glow(Hit::Row(i)).max(self.glow(Hit::RowDel(i))).max(self.glow(Hit::RowEdit(i)));
            self.card(&c, &r, if page == Page::Memory { 0.0 } else { g });
            if page != Page::Memory {
                self.hits.push((r, Hit::Row(i)));
            }
            let cy = (r.top + r.bottom) / 2;
            let mut end = r.right - s(16);
            let mut l = x + s(18);
            if page == Page::Memory {
                self.chip(&c, l, cy, s(34), if i == 0 { "\u{ECAD}" } else if !self.mem[i].hosts.is_empty() { "\u{E774}" } else { "\u{E950}" });
                l += s(48);
                if self.mem_row_can_discard(i) {
                    let bw = c.text_width(tr("Lepas"), &self.fonts.semi) + s(44);
                    self.pill(&c, rect(end - bw, cy - s(16), bw, s(32)), "\u{E74D}", "Lepas", Hit::MemDiscard(i), false);
                    end -= bw + s(8);
                }
                if self.mem_row_can_sleep(i) {
                    let bw = c.text_width(tr("Tidurkan"), &self.fonts.semi) + s(46);
                    self.pill(&c, rect(end - bw, cy - s(16), bw, s(32)), "\u{E708}", "Tidurkan", Hit::MemSleep(i), false);
                    end -= bw + s(10);
                }
                let max = self.mem.iter().map(|m| m.bytes).max().unwrap_or(1).max(1);
                let full = s(200).min(w / 4);
                let bar = rect(end - s(84) - full, cy - s(4), full, s(8));
                c.round(&bar, s(4), op(k.hover));
                let bw = (full as u64 * self.mem[i].bytes / max) as i32;
                c.round2(&rect(bar.left, bar.top, bw.max(s(8)), s(8)), s(4), ga, gb);
                c.text(&right, &rect(end - s(78), r.top, s(78), r.bottom - r.top), &self.fonts.semi, k.text, RIGHT);
                end = bar.left - s(12);
            } else {
                self.badge(&c, &sub, &title, l, cy - s(13), s(26), self.icons.get(host_of(&sub)));
                l += s(42);
                if del {
                    let d = rect(end - s(32), cy - s(16), s(32), s(32));
                    let v = self.glow(Hit::RowDel(i));
                    if v > 0.0 {
                        c.round(&d, s(10), ((v * 255.0) as u32) << 24 | 0xe0263c);
                    }
                    if g > 0.0 {
                        c.text("\u{E74D}", &d, &self.fonts.icon, lerp(k.dim, 0xffffff, v), CENTER);
                    }
                    self.hits.push((d, Hit::RowDel(i)));
                    end -= s(38);
                    if page == Page::Bookmarks {
                        let e = rect(end - s(32), cy - s(16), s(32), s(32));
                        let ev = self.glow(Hit::RowEdit(i));
                        if ev > 0.0 {
                            c.round(&e, s(10), ((ev * 255.0) as u32) << 24 | k.hover);
                        }
                        if g > 0.0 {
                            c.text("\u{E70F}", &e, &self.fonts.icon, lerp(k.dim, k.text, ev), CENTER);
                        }
                        self.hits.push((e, Hit::RowEdit(i)));
                        end -= s(38);
                    }
                }
                if !right.is_empty() {
                    let tw = c.text_width(&right, &self.fonts.small) + s(4);
                    c.text(&right, &rect(end - tw, r.top, tw, r.bottom - r.top), &self.fonts.small, k.dim, RIGHT);
                    end -= tw + s(12);
                }
            }
            let title = if title.is_empty() { &sub } else { &title };
            if sub.is_empty() {
                c.text(title, &RECT { left: l, top: r.top, right: end, bottom: r.bottom }, &self.fonts.bold, k.text, LEFT);
            } else {
                c.text(title, &RECT { left: l, top: cy - s(21), right: end, bottom: cy + s(1) }, &self.fonts.bold, k.text, LEFT);
                c.text(&sub, &RECT { left: l, top: cy, right: end, bottom: cy + s(20) }, &self.fonts.small, k.dim, LEFT);
            }
        }
        if page == Page::History && extra_h > 0 {
            self.scroll_max = (filter_h + s(150) + n as i32 * rh + extra_h + s(20) - (area.bottom - area.top)).max(0);
        }
        // Bilah filter Riwayat/Bookmark tetap di puncak halaman daftar.
        if self.list_filter_visible() {
            c.fill(&rect(area.left, area.top, area.right - area.left, filter_h + s(4)), k.page);
            let fbox = rect(x, area.top + s(10), w, s(38));
            c.round(&fbox, s(13), op(k.field));
            c.text("\u{E721}", &rect(fbox.left + s(10), fbox.top, s(24), s(38)), &self.fonts.icon, k.dim, CENTER);
            self.hits.push((fbox, Hit::FindBox));
            if !self.list_filter.is_empty() {
                self.button(&c, rect(fbox.right - s(34), fbox.top + s(4), s(30), s(30)), "\u{E711}", Hit::FindClose, true, Some(k.dim));
            }
        }
    }

    pub fn paint_suggest(&self, dc: HDC) {
        let mut r = RECT::default();
        let _ = unsafe { GetClientRect(self.popup, &mut r) };
        if r.right <= 0 || r.bottom <= 0 {
            return;
        }
        let mut slot = self.suggbuf.try_borrow_mut().ok();
        let temp;
        let buf = match slot.as_deref_mut() {
            Some(Some(b)) if b.w == r.right && b.h == r.bottom => &*b,
            Some(opt) => opt.insert(Surface::new(dc, r.right, r.bottom)),
            None => {
                temp = Surface::new(dc, r.right, r.bottom);
                &temp
            }
        };
        let k = self.col();
        let c = Canvas::new(buf.dc);
        c.fill(&r, k.field);
        if self.sugg.is_empty() {
            if let Some((id, _)) = self.tab_tip {
                if let Some(i) = self.index(id) {
                    let t = &self.tabs[i];
                    let (ga, gb) = self.grad();
                    c.round2(&r, self.s(10), 0x70 << 24 | ga & 0xffffff, 0x70 << 24 | gb & 0xffffff);
                    c.round(&inset(&r, self.s(1)), self.s(9), op(k.field));
                    let pad = self.s(12);
                    let w = r.right - pad * 2;
                    c.text(t.label(), &rect(pad, self.s(8), w, self.s(22)), &self.fonts.bold, k.text, LEFT);
                    let mut tags: Vec<&str> = Vec::new();
                    if t.pinned {
                        tags.push("Pin");
                    }
                    if t.page == Page::Web && t.view.as_ref().is_none_or(|v| v.is_suspended()) && !t.creating {
                        tags.push(tr("Tidur"));
                    }
                    if t.muted {
                        tags.push(tr("Dibisukan"));
                    } else if t.audio {
                        tags.push("Audio");
                    }
                    let host = if t.page == Page::Web {
                        let h = host_of(&t.url);
                        if h.is_empty() { t.address() } else { h }
                    } else {
                        t.address()
                    };
                    let sub = if tags.is_empty() {
                        host.to_string()
                    } else if host.is_empty() {
                        tags.join(" · ")
                    } else {
                        format!("{host}  ·  {}", tags.join(" · "))
                    };
                    c.text(&sub, &rect(pad, self.s(31), w, self.s(18)), &self.fonts.small, k.dim, LEFT);
                }
            }
            buf.copy_to(dc, 0, 0);
            return;
        }
        let h = self.s(40);
        let (ga, gb) = self.grad();
        let eng_name = ENGINES[self.set.engine.min(ENGINES.len() - 1)].0;
        for (i, b) in self.sugg.iter().enumerate() {
            let y = i as i32 * h;
            if i as i32 == self.sugg_sel {
                let sr = rect(self.s(5), y + self.s(2), r.right - self.s(10), h - self.s(4));
                c.round2(&sr, self.s(9), 0x38 << 24 | ga & 0xffffff, 0x1e << 24 | gb & 0xffffff);
                c.ring(&sr, self.s(9), 1, k.border, k.border);
            }
            let is_copy = b.url.starts_with("velora-copy:");
            let is_search = b.url.starts_with("velora-search:");
            if is_copy {
                c.text("\u{E8EF}", &rect(self.s(10), y + self.s(10), self.s(20), self.s(20)), &self.fonts.icon, self.ac(), CENTER);
            } else if is_search {
                c.text("\u{E721}", &rect(self.s(10), y + self.s(10), self.s(20), self.s(20)), &self.fonts.icon, self.ac(), CENTER);
            } else {
                self.badge(&c, &b.url, &b.title, self.s(12), y + self.s(12), self.s(16), self.icons.get(host_of(&b.url)));
            }
            let x = self.s(38);
            let w = r.right - x - self.s(10);
            c.text(&b.title, &rect(x, y + self.s(3), w, self.s(18)), &self.fonts.ui, k.text, LEFT);
            let search_sub;
            let sub = if is_copy {
                tr("Salin hasil")
            } else if is_search {
                search_sub = trf("Cari di {}", &[&eng_name]);
                &search_sub
            } else {
                &b.url
            };
            c.text(sub, &rect(x, y + self.s(20), w, self.s(16)), &self.fonts.small, k.dim, LEFT);
        }
        // Border luar kaca 1px agar dropdown saran tegas di atas situs gelap maupun terang
        c.hairline(&rect(0, 0, r.right, 1), k.border);
        c.hairline(&rect(0, r.bottom - 1, r.right, 1), k.border);
        c.hairline(&rect(0, 0, 1, r.bottom), k.border);
        c.hairline(&rect(r.right - 1, 0, 1, r.bottom), k.border);
        buf.copy_to(dc, 0, 0);
    }

    // ---- menu dan dialog ----

    /// Ubah permintaan menu/dialog menjadi jendela buatan sendiri; sisanya dikembalikan ke antrean.
    pub(super) fn flush_modals(&mut self) {
        for m in std::mem::take(&mut self.modals) {
            let item = |glyph, text: &str, key, ev| Item { look: Look::Row, glyph, text: tr(text).into(), key, on: false, ev };
            let cmd = |glyph, text: &str, key, c| Item { look: Look::Row, glyph, text: tr(text).into(), key, on: false, ev: Some(Ev::Cmd(c)) };
            let sep = || Item { look: Look::Row, glyph: "", text: String::new(), key: "", on: false, ev: None };
            match m {
                Modal::MainMenu => {
                    let asleep = self.tabs.iter().filter(|t| t.view.as_ref().is_some_and(|v| v.is_suspended())).count();
                    let info = trf("{} MB terpakai  ·  {} tab, {} tidur", &[&self.mem_total(), &self.tabs.len(), &asleep]);
                    let t = &self.tabs[self.active];
                    let zoom = t.view.as_ref().filter(|_| t.page == Page::Web).map(|v| v.zoom_now());
                    let tile = |glyph, text: &str, c| Item { look: Look::Tile, ..cmd(glyph, text, "", c) };
                    let step = |glyph, text: &str, c| Item { look: Look::Zoom, ev: zoom.map(|_| Ev::Cmd(c)), ..item(glyph, text, "", None) };
                    let v = vec![
                        Item { look: Look::Banner, ..item("", &info, "", None) },
                        tile("\u{E710}", "Tab baru", Cmd::NewTab),
                        tile("\u{ECAD}", "Tab Bara", Cmd::Burn),
                        tile("\u{E727}", "Privat", Cmd::Private),
                        tile("\u{E740}", "Layar penuh", Cmd::Fullscreen),
                        step("\u{E738}", "", Cmd::ZoomOut),
                        step("", &format!("{:.0}%", zoom.unwrap_or(1.0) * 100.0), Cmd::ZoomReset),
                        step("\u{E710}", "", Cmd::ZoomIn),
                        cmd("\u{E81C}", "Riwayat", "Ctrl+H", Cmd::History),
                        cmd("\u{E734}", "Bookmark", "Ctrl+Shift+O", Cmd::Bookmarks),
                        cmd("\u{E896}", "Unduhan", "Ctrl+J", Cmd::Downloads),
                        cmd("\u{EA86}", "Ekstensi", "", Cmd::Extensions),
                        cmd("\u{E721}", "Cari di halaman", "Ctrl+F", Cmd::Find),
                        item("\u{E712}", "Alat lainnya", "›", Some(Ev::ToolsMenu)),
                        sep(),
                        cmd("\u{E950}", "Pemakaian memori", "", Cmd::Memory),
                        item("\u{E771}", "Tema", "", Some(Ev::Section(0))),
                        cmd("\u{E713}", "Pengaturan", "", Cmd::Settings),
                        cmd("\u{E7E8}", "Keluar", "", Cmd::Quit),
                    ];
                    self.open_menu(v, 324, 1, Some(Hit::Menu));
                }
                Modal::ToolsMenu => {
                    let mut v = vec![
                        item("\u{E72B}", "Kembali", "", Some(Ev::MainMenu)),
                        sep(),
                        cmd("\u{F246}", "Split View", "Ctrl+Shift+S", Cmd::Split),
                        cmd("\u{E756}", "Command Palette", "Ctrl+Shift+P", Cmd::Palette),
                        cmd("\u{E7A7}", "Buka lagi tab tertutup", "Ctrl+Shift+T", Cmd::Reopen),
                    ];
                    if !self.closed.is_empty() {
                        v.push(Item {
                            look: Look::Row,
                            glyph: "\u{E81C}",
                            text: trf("Tab baru ditutup ({})", &[&self.closed.len().min(10)]),
                            key: "›",
                            on: false,
                            ev: Some(Ev::ClosedMenu),
                        });
                    }
                    v.extend([
                        sep(),
                        cmd("\u{E8C1}", "Terjemahkan halaman", "Alt+T", Cmd::Translate),
                        cmd("\u{E736}", "Mode Baca", "", Cmd::Reader),
                        cmd("\u{E8A7}", "Video di jendela kecil", "Alt+P", Cmd::Pip),
                        sep(),
                        cmd("\u{E722}", "Tangkapan layar", "Ctrl+Shift+X", Cmd::Screenshot),
                        cmd("\u{E8C8}", "Salin tangkapan layar", "Ctrl+Shift+C", Cmd::ShotCopy),
                        cmd("\u{E9A6}", "Tangkapan layar penuh", "", Cmd::ShotFull),
                        sep(),
                        cmd("\u{E749}", "Cetak", "Ctrl+P", Cmd::Print),
                        cmd("\u{EC7A}", "Alat pengembang", "F12", Cmd::DevTools),
                    ]);
                    self.open_menu(v, 324, 18, Some(Hit::Menu));
                }
                Modal::Meter => {
                    let n = self.sleepable();
                    let limit = if self.set.mem_limit == 0 { tr("tanpa batas").to_string() } else { trf("batas {} MB", &[&self.set.mem_limit]) };
                    let v = vec![
                        item("", &trf("{} MB terpakai, {}", &[&self.mem_total(), &limit]), "", None),
                        sep(),
                        item("\u{E708}", &if n > 0 { trf("Padamkan {} tab lain", &[&n]) } else { "Padamkan tab lain".into() }, "", Some(Ev::Douse)),
                        cmd("\u{E950}", "Rincian memori", "", Cmd::Memory),
                        item("\u{E713}", "Atur batas memori", "", Some(Ev::Section(2))),
                    ];
                    self.open_menu(v, 280, 2, Some(Hit::Meter));
                }
                Modal::TabMenu(id, muted) => {
                    let mut v = vec![
                        item("\u{E8C8}", "Duplikat tab", "", Some(Ev::Duplicate(id))),
                        item(if muted { "\u{E767}" } else { "\u{E74F}" }, if muted { "Bunyikan tab" } else { "Bisukan tab" }, "", Some(Ev::Mute(id))),
                    ];
                    if self.index(id).is_some_and(|i| self.tabs[i].burn.is_some()) {
                        v.push(item("\u{ECAD}", "Isi ulang waktu hangus", "", Some(Ev::Refuel(id))));
                    }
                    let side = if self.set.side_tabs { "Tab mendatar" } else { "Tab vertikal" };
                    v.push(cmd("\u{E8FD}", side, "", Cmd::SideTabs));
                    let pinned = self.index(id).is_some_and(|i| self.tabs[i].pinned);
                    v.push(item(if pinned { "\u{E77A}" } else { "\u{E718}" }, if pinned { "Lepas sematan" } else { "Sematkan tab" }, "Alt+Shift+P", Some(Ev::Pin(id))));
                    let split_pair = self.split_active().map(|(l, r, _)| (l, r));
                    let can_discard = self.index(id).is_some_and(|i| {
                        i != self.active
                            && !split_pair.is_some_and(|(l, r)| i == l || i == r)
                            && self.tabs[i].page == Page::Web
                            && self.tabs[i].view.is_some()
                            && self.tabs[i].downloads == 0
                    });
                    if can_discard {
                        v.push(item("\u{E74D}", "Lepas memori tab", "", Some(Ev::DiscardTab(id))));
                    }
                    if self.split_active().is_some() {
                        v.push(item("\u{E8AB}", "Tukar kiri–kanan", "", Some(Ev::SwapSplit)));
                        v.push(item("\u{E711}", "Tutup Split View", "", Some(Ev::ExitSplit)));
                    } else if id != self.tabs[self.active].id {
                        v.push(item("\u{F246}", "Buka di Split View", "", Some(Ev::SplitWith(id))));
                    }
                    v.push(item("\u{E790}", "Grup warna", "", Some(Ev::GroupMenu(id))));
                    if !self.private && self.workspaces.len() > 1 {
                        v.push(item("\u{E7C4}", "Pindah ke ruang kerja", "", Some(Ev::WsMoveMenu(id))));
                    }
                    v.push(sep());
                    v.push(item("\u{E711}", "Tutup tab", "Ctrl+W", Some(Ev::ForceClose(id))));
                    v.push(cmd("\u{E8BB}", "Tutup tab duplikat", "", Cmd::CloseDupes));
                    v.push(item("\u{E8BB}", "Tutup tab lainnya", "", Some(Ev::CloseOthers(id))));
                    self.open_menu(v, 260, 3, None);
                }
                Modal::GroupMenu(id) => {
                    let cur = self.index(id).map_or(0, |i| self.tabs[i].group);
                    let mut v = vec![item("\u{E710}", "Grup baru", "", Some(Ev::NewGroup(id)))];
                    for (gi, grp) in self.groups.iter().enumerate() {
                        let gid = gi as u8 + 1;
                        v.push(Item { look: Look::Row, glyph: "\u{EA3B}", text: grp.name.clone(), key: "", on: cur == gid, ev: Some(Ev::Group(id, gid)) });
                    }
                    if cur != 0 {
                        let collapsed = self.groups.get(cur as usize - 1).is_some_and(|g| g.collapsed);
                        let color = self.groups.get(cur as usize - 1).map_or(0, |g| g.color);
                        v.push(sep());
                        v.push(item("\u{E8AC}", "Ganti nama grup", "", Some(Ev::RenameGroup(cur))));
                        v.push(item(if collapsed { "\u{E710}" } else { "\u{E738}" }, if collapsed { "Buka grup" } else { "Lipat grup" }, "", Some(Ev::Collapse(cur))));
                        for (n, name) in ["Merah", "Oranye", "Kuning", "Hijau", "Biru", "Ungu"].iter().enumerate() {
                            let c = n as u8 + 1;
                            v.push(Item { look: Look::Row, glyph: "\u{EA3B}", text: tr(name).to_string(), key: "", on: color == c, ev: Some(Ev::Recolor(cur, c)) });
                        }
                        v.push(sep());
                        v.push(item("\u{E711}", "Keluarkan dari grup", "", Some(Ev::Group(id, 0))));
                    }
                    self.open_menu(v, 240, 3, None);
                }
                Modal::MarkMenu(i) => {
                    let Some(b) = self.marks.get(i) else { continue };
                    let u = b.url.clone();
                    let v = vec![
                        item("\u{E8A7}", "Buka di tab baru", "", Some(Ev::Go(u.clone()))),
                        item("\u{F246}", "Buka di Split View", "", Some(Ev::OpenSplitUrl(u.clone()))),
                        item("\u{ECAD}", "Buka di Tab Bara", "", Some(Ev::OpenBurnUrl(u))),
                        sep(),
                        item("\u{E70F}", "Edit bookmark", "", Some(Ev::EditBookmark(i))),
                        item("\u{E74D}", "Hapus bookmark", "", Some(Ev::DelBookmark(i))),
                    ];
                    self.open_menu(v, 240, 4, None);
                }
                Modal::EditMark(i) => self.open_edit_mark(i),
                Modal::WsMenu => {
                    let mut v: Vec<Item> = Vec::new();
                    for (wi, ws) in self.workspaces.iter().enumerate() {
                        let cnt = if wi == self.ws_active {
                            self.tabs.len()
                        } else {
                            ws.session.tabs.len().max(1)
                        };
                        let label = format!("{}  ·  {}", tr(&ws.name), trf("{} tab", &[&cnt]));
                        v.push(Item {
                            look: Look::Row,
                            glyph: "\u{E7C4}",
                            text: label,
                            key: if wi == self.ws_active { "" } else { "0 MB" },
                            on: wi == self.ws_active,
                            ev: Some(Ev::WsSwitch(wi)),
                        });
                    }
                    v.push(sep());
                    v.push(item("\u{E710}", "Ruang kerja baru", "", Some(Ev::WsNew)));
                    v.push(item("\u{E8AC}", "Ganti nama ruang kerja", "", Some(Ev::WsRename(self.ws_active))));
                    if self.workspaces.len() > 1 {
                        v.push(item("\u{E74D}", "Hapus ruang kerja ini", "", Some(Ev::WsDelete(self.ws_active))));
                    }
                    self.open_menu(v, 280, 12, Some(Hit::Workspace));
                }
                Modal::WsNew => self.open_ws_edit(None),
                Modal::WsRename(i) => self.open_ws_edit(Some(i)),
                Modal::WsMoveMenu(id) => {
                    let mut v: Vec<Item> = Vec::new();
                    for (wi, ws) in self.workspaces.iter().enumerate() {
                        if wi != self.ws_active {
                            v.push(Item {
                                look: Look::Row,
                                glyph: "\u{E7C4}",
                                text: tr(&ws.name).to_string(),
                                key: "",
                                on: false,
                                ev: Some(Ev::WsMoveTab(id, wi)),
                            });
                        }
                    }
                    if !v.is_empty() {
                        self.open_menu(v, 230, 13, None);
                    }
                }
                Modal::WallMenu => {
                    let cur = self.set.wallpaper.clone();
                    let mut v: Vec<Item> = scene::NAMES
                        .iter()
                        .enumerate()
                        .map(|(i, n)| {
                            let w = format!("tema:{i}");
                            Item { look: Look::Row, glyph: "\u{E91B}", text: tr(n).to_string(), key: "", on: cur == w, ev: Some(Ev::Wallpaper(w)) }
                        })
                        .collect();
                    v.push(sep());
                    v.push(Item { look: Look::Row, glyph: "\u{E8B9}", text: tr("Pilih gambar sendiri").into(), key: "", on: cur.starts_with("file:"), ev: Some(Ev::PickImage) });
                    v.push(item("\u{E713}", "Pengaturan tampilan", "", Some(Ev::Section(0))));
                    self.open_menu(v, 250, 5, Some(Hit::Wall));
                }
                Modal::ImportMenu => {
                    let mut v: Vec<Item> = crate::shell::sources().into_iter().map(|(n, f)| item("\u{E734}", &n, "", Some(Ev::Import(f)))).collect();
                    v.push(item("\u{E8B5}", "Pilih berkas bookmarks.html...", "", Some(Ev::PickImportBookmarks)));
                    self.open_menu(v, 280, 16, Some(Hit::Set(BUTTON, 9)));
                }
                Modal::RowMenu(i) => {
                    let Some(real) = self.list_index(i) else { continue };
                    let page = self.tabs[self.active].page;
                    let url = match page {
                        Page::Bookmarks => self.marks.get(real).map(|b| b.url.clone()),
                        Page::History => {
                            let n = self.history.len();
                            n.checked_sub(1 + real).and_then(|k| self.history.get(k)).map(|v| v.url.clone())
                        }
                        _ => None,
                    };
                    let Some(url) = url else { continue };
                    let del = if page == Page::Bookmarks { Ev::DelBookmark(real) } else { Ev::DelHistory(real) };
                    let name = if page == Page::Bookmarks { "Hapus bookmark" } else { "Hapus dari riwayat" };
                    let mut v = vec![
                        item("\u{E8A7}", "Buka di tab baru", "", Some(Ev::Go(url.clone()))),
                        item("\u{F246}", "Buka di Split View", "", Some(Ev::OpenSplitUrl(url.clone()))),
                        item("\u{ECAD}", "Buka di Tab Bara", "", Some(Ev::OpenBurnUrl(url))),
                        sep(),
                    ];
                    if page == Page::Bookmarks {
                        v.push(item("\u{E70F}", "Edit bookmark", "", Some(Ev::EditBookmark(real))));
                    }
                    v.push(item("\u{E74D}", name, "", Some(del)));
                    self.open_menu(v, 240, 8, None);
                }
                Modal::ShieldMenu => {
                    let t = &self.tabs[self.active];
                    let host = if t.page == Page::Web { host_of(&t.url).to_ascii_lowercase() } else { String::new() };
                    let count = engine::BLOCK_COUNT.get();
                    let allowed = !host.is_empty() && engine::is_host_allowed(&host);
                    let mut v = vec![
                        item("\u{EA18}", &trf("{} permintaan diblokir", &[&count]), "", None),
                    ];
                    if !host.is_empty() {
                        let status = if !self.set.adblock {
                            tr("Pemblokir iklan sedang mati").to_string()
                        } else if allowed {
                            trf("Dimatikan untuk {}", &[&host])
                        } else {
                            trf("Aktif untuk {}", &[&host])
                        };
                        v.push(item("", &status, "", None));
                        v.push(sep());
                        if self.set.adblock {
                            let label = if allowed { "Aktifkan di situs ini" } else { "Matikan di situs ini" };
                            v.push(item(if allowed { "\u{EA18}" } else { "\u{E711}" }, label, "", Some(Ev::ToggleAllow(host.clone()))));
                        }
                        let dark_on = store::is_allowed(&host, &self.dark_sites);
                        v.push(Item {
                            look: Look::Row,
                            glyph: "\u{E708}",
                            text: tr("Mode gelap paksa").to_string(),
                            key: "",
                            on: dark_on,
                            ev: Some(Ev::ToggleDarkSite(host)),
                        });
                        v.push(item("\u{E74D}", "Hapus cookie situs ini", "", Some(Ev::ClearSiteCookies)));
                    } else {
                        v.push(sep());
                    }
                    v.push(item("\u{E713}", "Pengaturan pemblokir iklan", "", Some(Ev::Section(3))));
                    self.open_menu(v, 300, 9, Some(Hit::Shield));
                }
                Modal::MediaMenu => {
                    use crate::idm::YtdlpFmt;
                    let media = self.tabs[self.active].media.clone();
                    let title = self.tabs[self.active].title.clone();
                    let url = self.tabs[self.active].url.clone();
                    let yt_site = crate::idm::is_ytdlp_page(&url);
                    let mut v: Vec<Item> = Vec::new();
                    if let Some(site) = yt_site {
                        v.push(item("\u{E896}", &trf("Unduh dari {} (yt-dlp)", &[&site]), "", None));
                        v.push(sep());
                        for (glyph, lbl, key, fmt) in [
                            ("\u{E714}", "Video Terbaik (MP4 + Audio)", "HD", YtdlpFmt::BestMp4),
                            ("\u{E714}", "Video 720p (MP4 + Audio)", "720p", YtdlpFmt::Mp4720),
                            ("\u{E714}", "Video 480p (MP4 + Audio)", "480p", YtdlpFmt::Mp4480),
                            ("\u{E8D6}", "Audio MP3 (320k)", "MP3", YtdlpFmt::AudioMp3),
                            ("\u{E8D6}", "Audio M4A (Asli)", "M4A", YtdlpFmt::AudioM4a),
                        ] {
                            v.push(Item {
                                look: Look::Row,
                                glyph,
                                text: tr(lbl).to_string(),
                                key,
                                on: false,
                                ev: Some(Ev::MediaYtdlp(fmt)),
                            });
                        }
                        v.push(sep());
                        v.push(Item {
                            look: Look::Row,
                            glyph: "\u{ED1E}",
                            text: tr("Sertakan subtitle (ID/EN)").to_string(),
                            key: "",
                            on: self.set.dl_yt_subs,
                            ev: Some(Ev::ToggleYtSubs),
                        });
                        if !media.is_empty() {
                            v.push(sep());
                        }
                    } else {
                        v.push(item("\u{E896}", "Media terdeteksi di halaman ini", "", None));
                        v.push(sep());
                    }
                    for (idx, m) in media.iter().enumerate() {
                        let is_vid = matches!(m.kind, "MP4" | "WEBM" | "MKV" | "MOV" | "OGV");
                        let fname = crate::idm::media_filename(m, &title);
                        let sz = if m.size > 0 { dl::size(m.size as f64) } else { String::new() };
                        let label = if m.note.contains('(') {
                            if sz.is_empty() { m.note.clone() } else { format!("{}  ·  {}", m.note, sz) }
                        } else {
                            let short: String = fname.chars().take(24).collect();
                            if sz.is_empty() {
                                format!("{}  ·  {}", m.note, short)
                            } else {
                                format!("{}  ·  {}  ·  {}", m.note, sz, short)
                            }
                        };
                        v.push(Item {
                            look: Look::Row,
                            glyph: if is_vid { "\u{E714}" } else { "\u{E8D6}" },
                            text: label,
                            key: "Turbo",
                            on: false,
                            ev: Some(Ev::MediaGrab(idx)),
                        });
                    }
                    if media.len() == 1 && yt_site.is_none() {
                        v.push(item("\u{E8C8}", "Salin tautan media", "", Some(Ev::MediaCopy(0))));
                    }
                    if yt_site.is_none() {
                        v.push(sep());
                        v.push(item("\u{E72C}", "Pindai ulang media", "", Some(Ev::MediaRescan)));
                    }
                    self.open_menu(v, 420, 11, Some(Hit::Media));
                }
                Modal::ClosedMenu => {
                    let mut v: Vec<Item> = Vec::new();
                    for (idx, (u, title)) in self.closed.iter().rev().take(10).enumerate() {
                        let lbl = if title.trim().is_empty() { host_of(u).to_string() } else { title.clone() };
                        v.push(Item {
                            look: Look::Row,
                            glyph: "\u{E7A7}",
                            text: lbl,
                            key: "",
                            on: false,
                            ev: Some(Ev::ReopenClosed(idx)),
                        });
                    }
                    if !v.is_empty() {
                        self.open_menu(v, 360, 14, Some(Hit::Menu));
                    }
                }
                Modal::AudioMenu => {
                    let mut v: Vec<Item> = Vec::new();
                    let any_unmuted = self.tabs.iter().any(|t| t.audio && !t.muted);
                    for t in &self.tabs {
                        if t.audio {
                            v.push(Item {
                                look: Look::Row,
                                glyph: if t.muted { "\u{E74F}" } else { "\u{E767}" },
                                text: t.label().to_string(),
                                key: if t.muted { "Bisu" } else { "Aktif" },
                                on: t.id == self.tabs[self.active].id,
                                ev: Some(Ev::SwitchTab(t.id)),
                            });
                        }
                    }
                    if !v.is_empty() {
                        v.push(sep());
                        v.push(item(
                            if any_unmuted { "\u{E74F}" } else { "\u{E767}" },
                            if any_unmuted { "Bisukan semua tab" } else { "Bunyikan semua tab" },
                            "",
                            Some(Ev::MuteAllAudio),
                        ));
                        self.open_menu(v, 340, 15, Some(Hit::AudioCtl));
                    }
                }
                Modal::VpnMenu => {
                    use crate::vpn::VpnState;
                    let st = self.vpn.state();
                    let header = match &st {
                        VpnState::Connected { ip, loc } if !loc.is_empty() => trf("VPN Aktif · {} ({})", &[ip, loc]),
                        VpnState::Connected { ip, .. } => trf("VPN Aktif · {}", &[ip]),
                        VpnState::Connecting(p) => trf("Menghubungkan VPN… {}%", &[p]),
                        VpnState::Downloading => tr("Mengunduh mesin VPN…").into(),
                        VpnState::Error(e) => trf("Galat VPN: {}", &[e]),
                        VpnState::Off => tr("Velora VPN Nonaktif").into(),
                    };
                    let mut v = vec![
                        Item { look: Look::Row, glyph: "\u{E774}", text: header, key: "", on: false, ev: None },
                        item(
                            if st.is_active() { "\u{E7E8}" } else { "\u{E774}" },
                            if st.is_active() { "Matikan VPN" } else { "Nyalakan Velora VPN" },
                            if st.is_active() { "ON" } else { "OFF" },
                            Some(Ev::VpnToggle),
                        ),
                    ];
                    if st.is_active() {
                        v.push(item("\u{E72C}", "Ganti IP baru", "", Some(Ev::VpnRotate)));
                    } else if self.vpn.is_kill_switched() {
                        v.push(item("\u{E7E8}", "Matikan Kill-Switch (Koneksi langsung)", "", Some(Ev::VpnOff)));
                    }
                    let tab = &self.tabs[self.active];
                    if tab.page == Page::Web {
                        let host = host_of(&tab.url).to_ascii_lowercase();
                        if !host.is_empty() {
                            let bypassed = crate::vpn::is_host_bypassed(&host, &self.set.vpn_bypass);
                            v.push(Item {
                                look: Look::Row,
                                glyph: "\u{E8AB}",
                                text: trf("Lewati VPN untuk {}", &[&host]),
                                key: "",
                                on: bypassed,
                                ev: Some(Ev::VpnToggleBypass(host)),
                            });
                        }
                    }
                    v.push(sep());
                    let has_custom = !self.set.vpn_proxy.trim().is_empty();
                    let cur = crate::vpn::normalize_profile(&self.set.vpn_country);
                    for (idx, (id, name, badge)) in crate::vpn::PROFILES.iter().enumerate() {
                        if idx == 4 {
                            v.push(sep());
                        }
                        let chosen = !has_custom && cur == *id;
                        v.push(Item {
                            look: Look::Row,
                            glyph: if id.starts_with("tor:") { "\u{EA18}" } else { "\u{E945}" },
                            text: tr(name).into(),
                            key: if chosen { "" } else { badge },
                            on: chosen,
                            ev: Some(Ev::VpnCountry((*id).into())),
                        });
                    }
                    v.push(sep());
                    v.push(Item {
                        look: Look::Row,
                        glyph: "\u{E703}",
                        text: tr("Proxy kustom (HTTP / SOCKS5)…").into(),
                        key: "",
                        on: has_custom,
                        ev: Some(Ev::VpnOpenProxy),
                    });
                    if has_custom {
                        v.push(item("\u{E74D}", "Hapus proxy kustom", "", Some(Ev::VpnClearCustom)));
                    }
                    v.push(item("\u{E721}", "Cek IP saya", "", Some(Ev::OpenTab(0, "https://www.cloudflare.com/cdn-cgi/trace".into()))));
                    self.open_menu(v, 360, 16, Some(Hit::Vpn));
                }
                Modal::VpnProxy => self.open_vpn_proxy(),
                Modal::AddBlockDomain => self.open_add_block(),
                Modal::Palette => self.open_palette(),
                Modal::ExtMenu => {
                    let mut v: Vec<Item> = self.ext_items().into_iter().map(|(id, name, on)| Item { look: Look::Row, glyph: "\u{EA86}", text: name, key: if on { "" } else { "Off" }, on: false, ev: Some(Ev::Ext(ExtEv::Open(id))) }).collect();
                    v.push(sep());
                    v.push(cmd("\u{E713}", "Kelola ekstensi", "", Cmd::Extensions));
                    self.open_menu(v, 280, 7, Some(Hit::Ext(0, super::ext::PUZZLE)));
                }
                Modal::ExtOne(i) => {
                    if let Some((id, name, on, pinned)) = self.ext_at(i) {
                        let mut v = vec![Item { look: Look::Row, glyph: "\u{EA86}", text: name, key: "", on: false, ev: None }];
                        v.push(sep());
                        if on {
                            v.push(item("\u{E8A7}", "Buka", "", Some(Ev::Ext(ExtEv::Open(id.clone())))));
                        }
                        v.push(item("\u{E7E8}", if on { "Matikan" } else { "Nyalakan" }, "", Some(Ev::Ext(ExtEv::Switch(id.clone())))));
                        v.push(item("\u{E718}", if pinned { "Lepas dari toolbar" } else { "Sematkan ke toolbar" }, "", Some(Ev::Ext(ExtEv::Pin(id.clone())))));
                        v.push(sep());
                        v.push(item("\u{E74D}", "Hapus", "", Some(Ev::Ext(ExtEv::Confirm(id)))));
                        self.open_menu(v, 240, 8, Some(Hit::Ext(i, super::ext::OPEN)));
                    }
                }
                Modal::AskExt(id, i, from_file) => {
                    let mut t = format!("{}\n\n", trf("Pasang {}?", &[&i.name]));
                    if let Some(warn) = i.risk_warning() {
                        t.push_str(&format!("⚠  {}\n\n", tr(warn)));
                    }
                    if i.access.is_empty() {
                        t.push_str(tr("Ekstensi ini tidak meminta izin khusus."));
                    } else {
                        t.push_str(tr("Ekstensi ini bisa:"));
                        i.access.iter().for_each(|a| t.push_str(&format!("\n·  {a}")));
                    }
                    self.open_ask(t, "Pasang", Some(Ev::Ext(ExtEv::Install(id, from_file))), true)
                }
                Modal::AskExtGone(id) => {
                    let name = self.ext_items().into_iter().find(|e| e.0 == id).map(|e| e.1).unwrap_or_default();
                    self.open_ask(trf("Hapus {}? Pengaturan ekstensi ini ikut terhapus.", &[&name]), "Hapus", Some(Ev::Ext(ExtEv::Remove(id))), true)
                }
                Modal::AskPerm(host, kind) => self.open_ask_perm(&host, &kind),
                Modal::Msg(t) => self.open_ask(t, "Oke", None, false),
                Modal::AddDl => self.open_add_dl(None),
                Modal::RefreshDl(i) => self.open_add_dl(Some(i)),
                Modal::ConfirmClose(id) => {
                    self.open_ask("Tab ini masih mengunduh berkas. Tutup dan batalkan unduhannya?".into(), "Tutup tab", Some(Ev::ForceClose(id)), true)
                }
                Modal::ConfirmQuit => {
                    self.open_ask("Masih ada unduhan yang berjalan. Keluar dan batalkan unduhannya?".into(), "Keluar", Some(Ev::ForceQuit), true)
                }
                Modal::ConfirmClearHistory => {
                    self.open_ask("Hapus semua riwayat? Tindakan ini tidak bisa dibatalkan.".into(), "Hapus", Some(Ev::ClearHistory), true)
                }
                Modal::ConfirmClearData => self.open_ask(
                    "Hapus semua cookie, cache, dan data situs? Kamu akan keluar dari semua akun di Velora.".into(),
                    "Hapus",
                    Some(Ev::ClearData),
                    true,
                ),
                Modal::ConfirmOpenDl(i) => self.open_ask(
                    tr("Berkas ini bisa menjalankan program di komputer. Buka hanya jika kamu mempercayai sumbernya.").into(),
                    "Buka",
                    Some(Ev::OpenDl(i)),
                    true,
                ),
                other => self.modals.push(other),
            }
        }
    }

    fn open_menu(&mut self, v: Vec<Item>, width: i32, tag: u8, anchor: Option<Hit>) {
        // Klik kedua pada tombol yang sama menutup menu, bukan membukanya lagi.
        if self.pop_closed.is_some_and(|(t, at)| t == tag && at.elapsed() < Duration::from_millis(250)) {
            self.pop_closed = None;
            return;
        }
        let w = self.s(width);
        let h = self.menu_rects(&v, w).last().map_or(0, |r| r.bottom) + self.s(6);
        let mut p = POINT::default();
        let a = anchor.and_then(|a| self.hits.iter().rev().find(|x| x.1 == a).map(|x| x.0));
        unsafe {
            match a {
                Some(r) => {
                    // Tombol di sisi kiri (mis. pil Workspace) rata kiri dengan tombolnya; tombol di kanan rata kanan.
                    let x = if r.left < self.s(260) { r.left } else { r.right - w };
                    p = POINT { x, y: r.bottom + self.s(6) };
                    let _ = ClientToScreen(self.hwnd, &mut p);
                }
                None => {
                    let _ = GetCursorPos(&mut p);
                }
            }
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            let m = mi.rcWork;
            if p.y + h > m.bottom {
                p.y = match a {
                    Some(r) => p.y - (r.bottom - r.top) - self.s(12) - h,
                    None => p.y - h,
                };
            }
            p.x = p.x.min(m.right - w).max(m.left);
            p.y = p.y.min(m.bottom - h).max(m.top);
        }
        self.show_pop(Pop { kind: Kind::Menu(v), sel: -1, tag, w, h }, p);
    }

    /// Letak setiap butir menu.
    fn menu_rects(&self, v: &[Item], w: i32) -> Vec<RECT> {
        let s = |n: i32| self.s(n);
        let mut y = s(6);
        let mut out: Vec<RECT> = Vec::with_capacity(v.len());
        for (i, it) in v.iter().enumerate() {
            let same = |j: usize| v[j].look == it.look;
            let first = (0..=i).rev().take_while(|j| same(*j)).last().unwrap_or(i);
            let n = (first..v.len()).take_while(|j| same(*j)).count() as i32;
            let at = (i - first) as i32;
            let (r, h) = match it.look {
                Look::Row if it.text.is_empty() => (rect(s(6), y, w - s(12), s(11)), s(11)),
                Look::Row => (rect(s(6), y, w - s(12), s(38)), s(38)),
                Look::Banner => (rect(s(6), y, w - s(12), s(66)), s(74)),
                Look::Tile => {
                    let cw = (w - s(12) - (n - 1) * s(6)) / n;
                    (rect(s(6) + at * (cw + s(6)), y, cw, s(70)), s(78))
                }
                // tulisan "Zoom" di kiri, tombol-tombol di kanan
                Look::Zoom => (rect(w - s(18) - (n - at) * s(54), y + s(7), s(52), s(30)), s(50)),
            };
            out.push(r);
            if at == n - 1 || it.look == Look::Row {
                y += h;
            }
        }
        out
    }

    /// Dialog tambah atau edit bookmark manual: dua kotak EDIT asli di atas jendela menu.
    pub(super) fn open_add_mark(&mut self) {
        self.open_mark_dialog(None);
    }

    pub(super) fn open_edit_mark(&mut self, i: usize) {
        if i < self.marks.len() {
            self.open_mark_dialog(Some(i));
        }
    }

    fn open_mark_dialog(&mut self, edit_idx: Option<usize>) {
        let (w, h) = (self.s(430), self.s(226));
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let p = POINT { x: (r.left + r.right - w) / 2, y: (r.top + r.bottom - h) / 2 };
        let inst = HINSTANCE(unsafe { GetWindowLongPtrW(self.menu, GWLP_HINSTANCE) } as *mut _);
        let mk = |y: i32| -> HWND {
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0), w!("EDIT"), None,
                    WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                    self.s(26), y, w - self.s(52), self.s(24),
                    Some(self.menu), None, Some(inst), None,
                ).unwrap_or_default()
            }
        };
        let (title, url) = (mk(self.s(58)), mk(self.s(128)));
        if title.0.is_null() || url.0.is_null() {
            for e in [title, url] {
                if !e.0.is_null() {
                    let _ = unsafe { DestroyWindow(e) };
                }
            }
            return;
        }
        let theme = if self.dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
        for e in [title, url] {
            unsafe {
                let _ = SendMessageW(e, WM_SETFONT, Some(WPARAM(self.fonts.ui.0 .0 as usize)), Some(LPARAM(1)));
                let _ = SetWindowTheme(e, theme, None);
            }
        }
        if let Some(i) = edit_idx {
            if let Some(m) = self.marks.get(i) {
                let ht = HSTRING::from(m.title.as_str());
                let hu = HSTRING::from(m.url.as_str());
                unsafe {
                    let _ = SendMessageW(title, WM_SETTEXT, None, Some(LPARAM(ht.as_ptr() as isize)));
                    let _ = SendMessageW(url, WM_SETTEXT, None, Some(LPARAM(hu.as_ptr() as isize)));
                    let _ = SendMessageW(title, 0x00B1, Some(WPARAM(0)), Some(LPARAM(-1)));
                }
            }
        }
        self.show_pop(Pop { kind: Kind::AddMark { title, url, edit_idx }, sel: 1, tag: 0, w, h }, p);
        let _ = unsafe { SetFocus(Some(title)) };
    }

    /// Dialog buat atau ganti nama ruang kerja (Workspace).
    pub(super) fn open_ws_edit(&mut self, target: Option<usize>) {
        let initial = match target {
            Some(i) => self.workspaces.get(i).map(|w| tr(&w.name).to_string()).unwrap_or_default(),
            None => trf("Ruang {}", &[&(self.workspaces.len() + 1)]),
        };
        let (w, h) = (self.s(430), self.s(164));
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let p = POINT { x: (r.left + r.right - w) / 2, y: (r.top + r.bottom - h) / 2 };
        let inst = HINSTANCE(unsafe { GetWindowLongPtrW(self.menu, GWLP_HINSTANCE) } as *mut _);
        let edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("EDIT"), None,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                self.s(26), self.s(62), w - self.s(52), self.s(24),
                Some(self.menu), None, Some(inst), None,
            ).unwrap_or_default()
        };
        if edit.0.is_null() {
            return;
        }
        let hs = HSTRING::from(initial);
        let theme = if self.dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
        SETTING_TEXT.set(true);
        unsafe {
            let _ = SendMessageW(edit, WM_SETFONT, Some(WPARAM(self.fonts.ui.0 .0 as usize)), Some(LPARAM(1)));
            let _ = SetWindowTheme(edit, theme, None);
            let _ = SendMessageW(edit, WM_SETTEXT, None, Some(LPARAM(hs.as_ptr() as isize)));
            let _ = SendMessageW(edit, 0x00B1, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
        SETTING_TEXT.set(false);
        self.show_pop(Pop { kind: Kind::WsEdit { edit, target }, sel: 1, tag: 0, w, h }, p);
        let _ = unsafe { SetFocus(Some(edit)) };
    }

    /// Dialog ganti nama grup tab.
    pub(super) fn open_rename(&mut self, group: u8) {
        let Some(name) = group.checked_sub(1).and_then(|idx| self.groups.get(idx as usize)).map(|g| g.name.clone()) else { return };
        let (w, h) = (self.s(430), self.s(156));
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let p = POINT { x: (r.left + r.right - w) / 2, y: (r.top + r.bottom - h) / 2 };
        let inst = HINSTANCE(unsafe { GetWindowLongPtrW(self.menu, GWLP_HINSTANCE) } as *mut _);
        let edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("EDIT"), None,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                self.s(26), self.s(58), w - self.s(52), self.s(24),
                Some(self.menu), None, Some(inst), None,
            ).unwrap_or_default()
        };
        if edit.0.is_null() {
            return;
        }
        let hs = HSTRING::from(name);
        let theme = if self.dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
        unsafe {
            let _ = SendMessageW(edit, WM_SETFONT, Some(WPARAM(self.fonts.ui.0 .0 as usize)), Some(LPARAM(1)));
            let _ = SetWindowTheme(edit, theme, None);
            let _ = SendMessageW(edit, WM_SETTEXT, None, Some(LPARAM(hs.as_ptr() as isize)));
            let _ = SendMessageW(edit, 0x00B1, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
        self.show_pop(Pop { kind: Kind::Rename { edit, group }, sel: 1, tag: 0, w, h }, p);
        let _ = unsafe { SetFocus(Some(edit)) };
    }

    /// Dialog tambah atau ganti tautan unduhan cepat (Turbo) ala IDM.
    pub(super) fn open_add_dl(&mut self, refresh_idx: Option<usize>) {
        let (w, h) = (self.s(460), self.s(156));
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let p = POINT { x: (r.left + r.right - w) / 2, y: (r.top + r.bottom - h) / 2 };
        let inst = HINSTANCE(unsafe { GetWindowLongPtrW(self.menu, GWLP_HINSTANCE) } as *mut _);
        let edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("EDIT"), None,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                self.s(26), self.s(58), w - self.s(52), self.s(24),
                Some(self.menu), None, Some(inst), None,
            ).unwrap_or_default()
        };
        if edit.0.is_null() {
            return;
        }
        unsafe {
            let _ = SendMessageW(edit, WM_SETFONT, Some(WPARAM(self.fonts.ui.0 .0 as usize)), Some(LPARAM(1)));
            let theme = if self.dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
            let _ = SetWindowTheme(edit, theme, None);
        }
        self.show_pop(Pop { kind: Kind::AddDl { edit, refresh_idx }, sel: 1, tag: 0, w, h }, p);
        let _ = unsafe { SetFocus(Some(edit)) };
    }

    /// Dialog tambah domain kustom untuk pemblokir iklan.
    pub(super) fn open_add_block(&mut self) {
        let (w, h) = (self.s(440), self.s(156));
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let p = POINT { x: (r.left + r.right - w) / 2, y: (r.top + r.bottom - h) / 2 };
        let inst = HINSTANCE(unsafe { GetWindowLongPtrW(self.menu, GWLP_HINSTANCE) } as *mut _);
        let edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("EDIT"), None,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                self.s(26), self.s(58), w - self.s(52), self.s(24),
                Some(self.menu), None, Some(inst), None,
            ).unwrap_or_default()
        };
        if edit.0.is_null() {
            return;
        }
        unsafe {
            let _ = SendMessageW(edit, WM_SETFONT, Some(WPARAM(self.fonts.ui.0 .0 as usize)), Some(LPARAM(1)));
            let theme = if self.dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
            let _ = SetWindowTheme(edit, theme, None);
        }
        self.show_pop(Pop { kind: Kind::AddBlock { edit }, sel: 1, tag: 0, w, h }, p);
        let _ = unsafe { SetFocus(Some(edit)) };
    }

    /// Dialog atur proxy kustom (HTTP / SOCKS5) untuk Velora VPN.
    pub(super) fn open_vpn_proxy(&mut self) {
        let (w, h) = (self.s(460), self.s(156));
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let p = POINT { x: (r.left + r.right - w) / 2, y: (r.top + r.bottom - h) / 2 };
        let inst = HINSTANCE(unsafe { GetWindowLongPtrW(self.menu, GWLP_HINSTANCE) } as *mut _);
        let edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("EDIT"), None,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                self.s(26), self.s(58), w - self.s(52), self.s(24),
                Some(self.menu), None, Some(inst), None,
            ).unwrap_or_default()
        };
        if edit.0.is_null() {
            return;
        }
        unsafe {
            let _ = SendMessageW(edit, WM_SETFONT, Some(WPARAM(self.fonts.ui.0 .0 as usize)), Some(LPARAM(1)));
            let theme = if self.dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
            let _ = SetWindowTheme(edit, theme, None);
            if !self.set.vpn_proxy.is_empty() {
                let _ = SetWindowTextW(edit, &HSTRING::from(self.set.vpn_proxy.as_str()));
            }
        }
        self.show_pop(Pop { kind: Kind::VpnProxy { edit }, sel: 1, tag: 0, w, h }, p);
        let _ = unsafe { SetFocus(Some(edit)) };
    }

    fn open_ask(&mut self, text: String, ok: &'static str, ev: Option<Ev>, cancel: bool) {
        let text = tr(&text).to_string();
        let w = self.s(430);
        let body = unsafe {
            let dc = GetDC(Some(self.hwnd));
            let h = Canvas::new(dc).para_height(&text, w - self.s(108), &self.fonts.bold);
            ReleaseDC(Some(self.hwnd), dc);
            h
        };
        let h = self.s(112) + body.max(self.s(44));
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let p = POINT { x: (r.left + r.right - w) / 2, y: (r.top + r.bottom - h) / 2 };
        // Tindakan yang menghapus sesuatu: fokus awal ada di Batal.
        let sel = if cancel { 0 } else { 1 };
        self.show_pop(Pop { kind: Kind::Ask(text, ok, ev, cancel), sel, tag: 0, w, h }, p);
    }

    fn open_ask_perm(&mut self, host: &str, kind: &str) {
        let text = trf("{} meminta izin mengakses {}.", &[&host, &tr(engine::perm_label(kind))]);
        let w = self.s(430);
        let body = unsafe {
            let dc = GetDC(Some(self.hwnd));
            let h = Canvas::new(dc).para_height(&text, w - self.s(108), &self.fonts.bold);
            ReleaseDC(Some(self.hwnd), dc);
            h
        };
        let h = self.s(112) + body.max(self.s(44));
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let p = POINT { x: (r.left + r.right - w) / 2, y: (r.top + r.bottom - h) / 2 };
        self.show_pop(Pop { kind: Kind::AskPerm(text), sel: 0, tag: 0, w, h }, p);
    }

    /// Dialog Command Palette & Quick Tab Switcher.
    pub(super) fn open_palette(&mut self) {
        if self.pop_closed.is_some_and(|(t, at)| t == 10 && at.elapsed() < Duration::from_millis(250)) {
            self.pop_closed = None;
            return;
        }
        if matches!(self.pop.as_ref().map(|p| &p.kind), Some(Kind::Palette { .. })) {
            self.close_pop();
            return;
        }
        let items = self.palette_items("");
        let (w, h) = (self.s(540), self.s(58) + items.len().max(1) as i32 * self.s(40) + self.s(12));
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let p = POINT { x: (r.left + r.right - w) / 2, y: r.top + self.s(76) };
        let inst = HINSTANCE(unsafe { GetWindowLongPtrW(self.menu, GWLP_HINSTANCE) } as *mut _);
        let edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("EDIT"), None,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                self.s(44), self.s(18), w - self.s(64), self.s(22),
                Some(self.menu), None, Some(inst), None,
            ).unwrap_or_default()
        };
        if edit.0.is_null() {
            return;
        }
        unsafe {
            let _ = SendMessageW(edit, WM_SETFONT, Some(WPARAM(self.fonts.bold.0 .0 as usize)), Some(LPARAM(1)));
            let theme = if self.dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
            let _ = SetWindowTheme(edit, theme, None);
        }
        let sel = if items.is_empty() { -1 } else { 0 };
        self.show_pop(Pop { kind: Kind::Palette { edit, items }, sel, tag: 10, w, h }, p);
        let _ = unsafe { SetFocus(Some(edit)) };
    }

    pub(super) fn palette_refresh(&mut self) {
        let Some(edit) = self.pop.as_ref().and_then(|p| match p.kind {
            Kind::Palette { edit, .. } => Some(edit),
            _ => None,
        }) else {
            return;
        };
        let q = win_text(edit);
        let items = self.palette_items(&q);
        let h = self.s(58) + items.len().max(1) as i32 * self.s(40) + self.s(12);
        if let Some(p) = &mut self.pop {
            p.h = h;
            p.sel = if items.is_empty() { -1 } else { 0 };
            if let Kind::Palette { items: slot, .. } = &mut p.kind {
                *slot = items;
            }
            let w = p.w;
            unsafe {
                let _ = SetWindowPos(self.menu, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                let _ = InvalidateRect(Some(self.menu), None, false);
            }
        }
    }

    fn palette_items(&self, raw: &str) -> Vec<Item> {
        let q = raw.trim().to_lowercase();
        let mut out: Vec<Item> = Vec::new();
        let split_pair = self.split_active();
        // 1. Tab terbuka
        for (i, t) in self.tabs.iter().enumerate() {
            let label = t.label();
            let hit = q.is_empty() || label.to_lowercase().contains(&q) || t.url.to_lowercase().contains(&q);
            if !hit {
                continue;
            }
            let tag = if split_pair.is_some_and(|(l, r, _)| i == l || i == r) {
                "Split"
            } else if t.pinned {
                "Pin"
            } else if t.audio {
                "Audio"
            } else if t.page == Page::Web && t.view.as_ref().is_none_or(|v| v.is_suspended()) {
                "Tidur"
            } else {
                ""
            };
            out.push(Item {
                look: Look::Row,
                glyph: if t.pinned { "\u{E718}" } else { "\u{E7C3}" },
                text: label.to_string(),
                key: tag,
                on: i == self.active,
                ev: Some(Ev::SwitchTab(t.id)),
            });
            if out.len() >= 8 {
                return out;
            }
        }
        // 1b. Ruang kerja (Workspace) lain
        if !self.private && self.workspaces.len() > 1 {
            for (wi, ws) in self.workspaces.iter().enumerate() {
                if wi == self.ws_active {
                    continue;
                }
                let name = tr(&ws.name);
                let hit = q.is_empty() || name.to_lowercase().contains(&q) || "workspace".contains(&q) || "ruang kerja".contains(&q);
                if hit {
                    let cnt = ws.session.tabs.len().max(1);
                    out.push(Item {
                        look: Look::Row,
                        glyph: "\u{E7C4}",
                        text: format!("{}: {}  ·  {}", tr("Ruang kerja"), name, trf("{} tab", &[&cnt])),
                        key: "WS",
                        on: false,
                        ev: Some(Ev::WsSwitch(wi)),
                    });
                    if out.len() >= 8 {
                        return out;
                    }
                }
            }
        }
        // 2. Perintah cepat
        let cmds: [(&str, &str, &str, Ev); 18] = [
            ("\u{E774}", "Velora VPN", "", Ev::VpnToggle),
            ("\u{F246}", "Split View", "Ctrl+Shift+S", Ev::Cmd(Cmd::Split)),
            ("\u{E718}", "Sematkan / lepas tab", "Alt+Shift+P", Ev::Cmd(Cmd::PinTab)),
            ("\u{E8BB}", "Tutup tab duplikat", "", Ev::Cmd(Cmd::CloseDupes)),
            ("\u{E721}", "Cari di halaman", "Ctrl+F", Ev::Cmd(Cmd::Find)),
            ("\u{E736}", "Mode Baca", "", Ev::Cmd(Cmd::Reader)),
            ("\u{E8C1}", "Terjemahkan halaman", "Alt+T", Ev::Cmd(Cmd::Translate)),
            ("\u{E8A7}", "Video di jendela kecil", "Alt+P", Ev::Cmd(Cmd::Pip)),
            ("\u{E8C8}", "Salin tangkapan layar", "Ctrl+Shift+C", Ev::Cmd(Cmd::ShotCopy)),
            ("\u{E9A6}", "Tangkapan layar penuh", "", Ev::Cmd(Cmd::ShotFull)),
            ("\u{E74F}", "Bisukan semua tab", "", Ev::MuteAllAudio),
            ("\u{E708}", "Padamkan tab lain", "", Ev::Douse),
            ("\u{ECAD}", "Tab Bara", "Ctrl+Shift+E", Ev::Cmd(Cmd::Burn)),
            ("\u{E8FD}", "Tab vertikal", "Ctrl+Shift+,", Ev::Cmd(Cmd::SideTabs)),
            ("\u{EA86}", "Ekstensi", "", Ev::Cmd(Cmd::Extensions)),
            ("\u{E81C}", "Riwayat", "Ctrl+H", Ev::Cmd(Cmd::History)),
            ("\u{E734}", "Bookmark", "Ctrl+Shift+O", Ev::Cmd(Cmd::Bookmarks)),
            ("\u{E713}", "Pengaturan", "", Ev::Cmd(Cmd::Settings)),
        ];
        for (glyph, title, key, ev) in cmds {
            let t = tr(title);
            if q.is_empty() || t.to_lowercase().contains(&q) || title.to_lowercase().contains(&q) {
                out.push(Item { look: Look::Row, glyph, text: t.to_string(), key, on: false, ev: Some(ev) });
                if out.len() >= 8 {
                    return out;
                }
            }
        }
        // 3. Bookmark & riwayat terbaru saat ketikan >= 2 huruf
        if q.len() >= 2 {
            for b in suggest(&q, &self.marks, &self.history, 8) {
                out.push(Item {
                    look: Look::Row,
                    glyph: "\u{E734}",
                    text: if b.title.is_empty() { b.url.clone() } else { b.title },
                    key: "",
                    on: false,
                    ev: Some(Ev::Go(b.url)),
                });
                if out.len() >= 8 {
                    break;
                }
            }
        }
        out
    }

    fn show_pop(&mut self, pop: Pop, p: POINT) {
        // Tutup popup/dialog sebelumnya lebih dulu agar kontrol EDIT & pending_perm tidak bocor.
        if self.pop.is_some() {
            self.close_pop();
            self.pop_closed = None;
        }
        let (w, h) = (pop.w, pop.h);
        // Dialog dengan kotak EDIT jangan ditangkap tetikusnya, supaya kotaknya bisa diklik.
        let grab = !matches!(pop.kind, Kind::AddMark { .. } | Kind::Rename { .. } | Kind::WsEdit { .. } | Kind::AddDl { .. } | Kind::AddBlock { .. } | Kind::VpnProxy { .. } | Kind::Palette { .. });
        self.hide_suggest();
        self.pop = Some(pop);
        unsafe {
            let _ = SetWindowPos(self.menu, Some(HWND_TOP), p.x, p.y, w, h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(self.menu);
            let _ = SetFocus(Some(self.menu));
            if grab {
                SetCapture(self.menu);
            }
            let _ = InvalidateRect(Some(self.menu), None, false);
        }
    }

    pub(super) fn close_pop(&mut self) {
        if self.pop.is_some() {
            let _ = unsafe { ReleaseCapture() };
        }
        *self.popbuf.borrow_mut() = None;
        if let Some(p) = self.pop.take() {
            match &p.kind {
                Kind::AddMark { title, url, .. } => unsafe {
                    let _ = DestroyWindow(*title);
                    let _ = DestroyWindow(*url);
                },
                Kind::Rename { edit, .. } | Kind::WsEdit { edit, .. } | Kind::AddDl { edit, .. } | Kind::AddBlock { edit } | Kind::VpnProxy { edit } | Kind::Palette { edit, .. } => unsafe {
                    let _ = DestroyWindow(*edit);
                },
                Kind::AskPerm(_) => {
                    // Jika ditutup lewat Esc / klik di luar tanpa memilih, selesaikan deferral sekali tolak tanpa menyimpan permanen.
                    self.pending_perm = None;
                }
                _ => {}
            }
            self.pop_closed = Some((p.tag, Instant::now()));
            let _ = unsafe { ShowWindow(self.menu, SW_HIDE) };
        }
    }

    fn ask_buttons(&self, p: &Pop) -> [RECT; 2] {
        let s = |v: i32| self.s(v);
        let y = p.h - s(56);
        [rect(p.w - s(20) - s(120) - s(10) - s(110), y, s(110), s(38)), rect(p.w - s(20) - s(120), y, s(120), s(38))]
    }

    fn pop_at(&self, x: i32, y: i32) -> i32 {
        let Some(p) = &self.pop else { return -1 };
        match &p.kind {
            Kind::Menu(v) => {
                let rs = self.menu_rects(v, p.w);
                (0..v.len()).find(|i| v[*i].ev.is_some() && hit(&rs[*i], x, y)).map_or(-1, |i| i as i32)
            }
            Kind::Ask(.., cancel) => {
                let b = self.ask_buttons(p);
                (0..2).find(|i| (*i == 1 || *cancel) && hit(&b[*i as usize], x, y)).unwrap_or(-1)
            }
            Kind::AskPerm(_) | Kind::AddMark { .. } | Kind::Rename { .. } | Kind::WsEdit { .. } | Kind::AddDl { .. } | Kind::AddBlock { .. } | Kind::VpnProxy { .. } => {
                let b = self.ask_buttons(p);
                (0..2).find(|i| hit(&b[*i as usize], x, y)).unwrap_or(-1)
            }
            Kind::Palette { items, .. } => {
                let top = self.s(58);
                let row = self.s(40);
                if y < top {
                    -1
                } else {
                    let i = (y - top) / row;
                    if i >= 0 && (i as usize) < items.len() { i } else { -1 }
                }
            }
        }
    }

    pub(super) fn pop_move(&mut self, x: i32, y: i32) {
        let at = self.pop_at(x, y);
        if let Some(p) = &mut self.pop {
            if p.sel != at && (at >= 0 || matches!(p.kind, Kind::Menu(_) | Kind::Palette { .. })) {
                p.sel = at;
                let _ = unsafe { InvalidateRect(Some(self.menu), None, false) };
            }
        }
    }

    pub(super) fn pop_click(&mut self, x: i32, y: i32) {
        let at = self.pop_at(x, y);
        if at >= 0 {
            self.pop_choose(at);
        }
    }

    fn pop_choose(&mut self, at: i32) {
        // Tombol zoom boleh diklik berkali-kali: menunya tetap terbuka.
        if let Some(Kind::Menu(v)) = self.pop.as_ref().map(|p| &p.kind) {
            if let Some(Item { look: Look::Zoom, ev: Some(Ev::Cmd(c)), .. }) = v.get(at as usize) {
                let c = *c;
                self.command(c);
                let t = &self.tabs[self.active];
                let z = t.view.as_ref().map_or(1.0, |v| v.zoom_now());
                if let Some(Kind::Menu(v)) = self.pop.as_mut().map(|p| &mut p.kind) {
                    if let Some(i) = v.iter_mut().find(|i| i.look == Look::Zoom && !i.text.is_empty()) {
                        i.text = format!("{:.0}%", z * 100.0);
                    }
                }
                let _ = unsafe { InvalidateRect(Some(self.menu), None, false) };
                return;
            }
        }
        if let Some(Kind::AddMark { title, url, edit_idx }) = self.pop.as_ref().map(|p| &p.kind) {
            let (te, ue, eidx) = (*title, *url, *edit_idx);
            if at == 1 {
                let (name, addr) = (win_text(te), win_text(ue));
                if !addr.trim().is_empty() {
                    let u = store::resolve(addr.trim(), self.set.engine);
                    let title = if name.trim().is_empty() { host_of(&u).to_string() } else { name.trim().to_string() };
                    if let Some(idx) = eidx {
                        if let Some(m) = self.marks.get_mut(idx) {
                            m.title = title;
                            m.url = u;
                            self.save_marks();
                            self.rebuild_list_rows();
                        }
                    } else if !self.marks.iter().any(|m| m.url == u) {
                        if let Some(bytes) = self.fav_bytes.get(host_of(&u)) {
                            let _ = std::fs::write(store::icon_file(&self.dir, host_of(&u)), bytes);
                        }
                        self.marks.push(Bookmark { url: u, title });
                        self.save_marks();
                        self.rebuild_list_rows();
                    }
                }
            }
            self.close_pop();
            self.pop_closed = None;
            return;
        }
        if let Some(Kind::WsEdit { edit, target }) = self.pop.as_ref().map(|p| &p.kind) {
            let (ed, tgt) = (*edit, *target);
            if at == 1 {
                let name = win_text(ed);
                self.close_pop();
                self.pop_closed = None;
                match tgt {
                    Some(idx) => self.rename_workspace(idx, name),
                    None => self.add_workspace(name),
                }
            } else {
                self.close_pop();
                self.pop_closed = None;
            }
            return;
        }
        if let Some(Kind::AddDl { edit, refresh_idx }) = self.pop.as_ref().map(|p| &p.kind) {
            let (ed, ridx) = (*edit, *refresh_idx);
            if at == 1 {
                let url = win_text(ed);
                self.close_pop();
                if !url.trim().is_empty() {
                    if let Some(idx) = ridx {
                        self.dl_refresh_url(idx, url);
                    } else {
                        self.dl_add_url(url, String::new(), String::new(), None);
                    }
                }
            } else {
                self.close_pop();
            }
            return;
        }
        if let Some(Kind::AddBlock { edit }) = self.pop.as_ref().map(|p| &p.kind) {
            let ed = *edit;
            if at == 1 {
                let dom = win_text(ed);
                self.close_pop();
                if !dom.trim().is_empty() {
                    post(Ev::AddCustomBlock(dom));
                }
            } else {
                self.close_pop();
            }
            return;
        }
        if let Some(Kind::VpnProxy { edit }) = self.pop.as_ref().map(|p| &p.kind) {
            let ed = *edit;
            if at == 1 {
                let raw = win_text(ed);
                self.close_pop();
                if !raw.trim().is_empty() {
                    post(Ev::VpnCustom(raw));
                }
            } else {
                self.close_pop();
            }
            return;
        }
        if let Some(Kind::Rename { edit, group }) = self.pop.as_ref().map(|p| &p.kind) {
            let (ed, g) = (*edit, *group);
            if at == 1 {
                let name = win_text(ed);
                if !name.trim().is_empty() {
                    if let Some(info) = g.checked_sub(1).and_then(|i| self.groups.get_mut(i as usize)) {
                        info.name = name.trim().to_string();
                        self.session_dirty = true;
                        self.save_all();
                    }
                }
            }
            self.close_pop();
            self.pop_closed = None;
            return;
        }
        if matches!(self.pop.as_ref().map(|p| &p.kind), Some(Kind::AskPerm(_))) {
            self.answer_perm(at == 1);
            self.close_pop();
            self.pop_closed = None;
            return;
        }
        let ev = match self.pop.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Menu(v)) => v.get_mut(at as usize).and_then(|i| i.ev.take()),
            Some(Kind::Palette { items, .. }) => items.get_mut(at as usize).and_then(|i| i.ev.take()),
            Some(Kind::Ask(_, _, ev, _)) if at == 1 => ev.take(),
            _ => None,
        };
        self.close_pop();
        self.pop_closed = None;
        if let Some(ev) = ev {
            post(ev);
        }
    }

    pub(super) fn pop_key(&mut self, vk: u16) {
        let Some(p) = &mut self.pop else { return };
        match VIRTUAL_KEY(vk) {
            VK_ESCAPE => return self.close_pop(),
            VK_RETURN => {
                // Saat mengetik di dialog input, Enter selalu mengonfirmasi tombol utama (1) meski panah sempat tersentuh.
                let sel = if matches!(p.kind, Kind::WsEdit { .. } | Kind::AddMark { .. } | Kind::Rename { .. } | Kind::AddDl { .. } | Kind::AddBlock { .. } | Kind::VpnProxy { .. }) {
                    1
                } else {
                    p.sel
                };
                if sel >= 0 {
                    self.pop_choose(sel);
                }
                return;
            }
            VK_SPACE => {
                if matches!(p.kind, Kind::WsEdit { .. } | Kind::AddMark { .. } | Kind::Rename { .. } | Kind::AddDl { .. } | Kind::AddBlock { .. } | Kind::VpnProxy { .. } | Kind::Palette { .. }) {
                    return;
                }
                let sel = p.sel;
                if sel >= 0 {
                    self.pop_choose(sel);
                }
                return;
            }
            VK_DOWN | VK_UP | VK_LEFT | VK_RIGHT | VK_TAB => match &p.kind {
                Kind::Menu(v) => {
                    let n = v.len() as i32;
                    let d = if VIRTUAL_KEY(vk) == VK_UP { -1 } else { 1 };
                    let mut i = if p.sel < 0 && d < 0 { n } else { p.sel };
                    for _ in 0..n {
                        i = (i + d).rem_euclid(n);
                        if v[i as usize].ev.is_some() {
                            break;
                        }
                    }
                    p.sel = i;
                }
                Kind::Ask(.., cancel) => p.sel = if *cancel { 1 - p.sel.clamp(0, 1) } else { 1 },
                Kind::AskPerm(_) | Kind::AddMark { .. } | Kind::Rename { .. } | Kind::WsEdit { .. } | Kind::AddDl { .. } | Kind::AddBlock { .. } | Kind::VpnProxy { .. } => p.sel = 1 - p.sel.clamp(0, 1),
                Kind::Palette { items, .. } => {
                    let n = items.len() as i32;
                    if n > 0 {
                        let d = if VIRTUAL_KEY(vk) == VK_UP { -1 } else { 1 };
                        p.sel = if p.sel < 0 { 0 } else { (p.sel + d).rem_euclid(n) };
                    }
                }
            },
            _ => return,
        }
        let _ = unsafe { InvalidateRect(Some(self.menu), None, false) };
    }

    pub fn paint_pop(&self, dc: HDC) {
        let Some(p) = &self.pop else { return };
        if p.w <= 0 || p.h <= 0 {
            return;
        }
        let mut slot = self.popbuf.try_borrow_mut().ok();
        let temp;
        let buf = match slot.as_deref_mut() {
            Some(Some(b)) if b.w == p.w && b.h == p.h => &*b,
            Some(opt) => opt.insert(Surface::new(dc, p.w, p.h)),
            None => {
                temp = Surface::new(dc, p.w, p.h);
                &temp
            }
        };
        let c = Canvas::new(buf.dc);
        let k = self.col();
        let s = |v: i32| self.s(v);
        let (ga, gb) = self.grad();
        c.fill(&rect(0, 0, p.w, p.h), lerp(k.field, k.bar, 0.18));
        match &p.kind {
            Kind::Menu(v) => {
                let rs = self.menu_rects(v, p.w);
                let main = p.tag == 1;
                for (i, it) in v.iter().enumerate() {
                    let r = rs[i];
                    let on = p.sel == i as i32;
                    // Menu utama: tiap ikon punya warnanya sendiri.
                    let (_, ta, tb, _) = THEMES[(i + 5) % THEMES.len()];
                    match it.look {
                        Look::Banner => {
                            let bg = lerp(k.bar, k.field, 0.45);
                            c.glass_card(&r, s(14), op(bg), k.border);
                            let wash = if self.dark { 0x36 } else { 0x28 };
                            c.round2(&inset(&r, 1), s(13), wash << 24 | ga & 0xffffff, (wash / 2) << 24 | gb & 0xffffff);
                            c.round(&rect(r.right - s(60), r.top + s(2), s(58), s(58)), s(29), 0x1a << 24 | gb & 0xffffff);
                            if self.account.is_some() {
                                self.avatar(&c, &rect(r.left + s(12), r.top + s(11), s(44), s(44)));
                            } else {
                                c.glass_card(&rect(r.left + s(12), r.top + s(11), s(44), s(44)), s(13), 0xe60e1220, 0x38ffffff);
                                c.logo(r.left + s(19), r.top + s(18), s(30));
                            }
                            let who = self.account.as_ref().map_or("Velora", |a| &a.name);
                            c.text(who, &rect(r.left + s(68), r.top + s(10), s(200), s(26)), &self.fonts.title, k.text, LEFT);
                            c.text(&it.text, &RECT { left: r.left + s(68), top: r.top + s(35), right: r.right - s(8), bottom: r.top + s(55) }, &self.fonts.small, k.dim, LEFT);
                            continue;
                        }
                        Look::Tile => {
                            c.round(&r, s(13), op(if on { k.hover } else { lerp(k.field, k.hover, 0.45) }));
                            if on {
                                c.ring(&r, s(13), s(2), ga, gb);
                            }
                            let m = (r.left + r.right) / 2;
                            let d = rect(m - s(16), r.top + s(9), s(32), s(32));
                            c.round2(&d, s(11), op(ta), op(tb));
                            c.text(it.glyph, &d, &self.fonts.icon, 0xffffff, CENTER);
                            c.text(&it.text, &rect(r.left, r.top + s(45), r.right - r.left, s(20)), &self.fonts.small, k.text, CENTER);
                            continue;
                        }
                        Look::Zoom => {
                            if !it.text.is_empty() {
                                c.text(tr("Zoom"), &rect(s(18), r.top, s(100), s(30)), &self.fonts.semi, k.text, LEFT);
                            }
                            let live = it.ev.is_some();
                            if it.text.is_empty() || on {
                                c.round(&r, s(15), op(if on { k.hover } else { lerp(k.field, k.hover, 0.45) }));
                            }
                            let fg = if !live { lerp(k.bar, k.dim, 0.5) } else if on { self.ac() } else { k.text };
                            if it.text.is_empty() {
                                c.text(it.glyph, &r, &self.fonts.icon, fg, CENTER);
                            } else {
                                c.text(&it.text, &r, &self.fonts.semi, fg, CENTER);
                            }
                            continue;
                        }
                        Look::Row => {}
                    }
                    if it.text.is_empty() {
                        c.fill(&rect(s(14), r.top + s(5), p.w - s(28), 1), k.hover);
                        continue;
                    }
                    if it.ev.is_none() {
                        // kepala menu: teks dan batang memori
                        c.text(&it.text, &rect(r.left + s(12), r.top, r.right - s(24), s(24)), &self.fonts.semi, k.text, LEFT);
                        let b = rect(r.left + s(12), r.top + s(27), r.right - r.left - s(24), s(5));
                        c.round(&b, s(2), op(k.hover));
                        let w = ((b.right - b.left) as f32 * self.heat()) as i32;
                        c.round2(&RECT { right: b.left + w.max(s(5)), ..b }, s(2), ga, gb);
                        continue;
                    }
                    if on {
                        c.round2(&r, s(10), 0x4c << 24 | ga & 0xffffff, 0x24 << 24 | gb & 0xffffff);
                    }
                    let g = rect(r.left + s(7), r.top + s(5), s(28), s(28));
                    if main {
                        let al = if on { 0xff } else { 0x38 } << 24;
                        c.round2(&g, s(9), al | ta, al | tb);
                    }
                    let tint = lerp(ta, tb, if self.dark { 0.7 } else { 0.15 });
                    let fg = if main { if on { 0xffffff } else { tint } } else if on || it.on { self.ac() } else { k.dim };
                    c.text(it.glyph, &g, &self.fonts.icon, fg, CENTER);
                    let kw = if it.key.is_empty() { s(12) } else { c.text_width(it.key, &self.fonts.small) + s(18) };
                    c.text(&it.text, &RECT { left: r.left + s(44), top: r.top, right: r.right - kw, bottom: r.bottom }, &self.fonts.ui, k.text, LEFT);
                    c.text(it.key, &RECT { right: r.right - s(12), ..r }, &self.fonts.small, k.dim, RIGHT);
                    if it.on {
                        c.text("\u{E73E}", &rect(r.right - s(34), r.top, s(22), s(38)), &self.fonts.icon, self.ac(), CENTER);
                    }
                }
            }
            Kind::WsEdit { target, .. } => {
                c.round2(&rect(-s(4), -s(6), p.w + s(8), s(10)), s(2), ga, gb);
                let head = if target.is_some() { "Ganti nama ruang kerja" } else { "Ruang kerja baru" };
                let ok_lbl = if target.is_some() { "Simpan" } else { "Buat" };
                c.text(tr(head), &rect(s(20), s(14), p.w - s(40), s(26)), &self.fonts.title, k.text, LEFT);
                c.text(tr("Nama ruang kerja"), &rect(s(22), s(38), p.w - s(40), s(16)), &self.fonts.small, k.dim, LEFT);
                let box_r = rect(s(20), s(56), p.w - s(40), s(36));
                c.round(&inset(&box_r, -1), s(11), op(lerp(k.hover, self.ac(), 0.55)));
                c.round(&box_r, s(10), op(k.field));
                let b = self.ask_buttons(p);
                for (i, rect_b) in b.iter().enumerate() {
                    let on = p.sel == i as i32;
                    if on {
                        c.round2(&inset(rect_b, -s(3)), s(22), 0x60 << 24 | ga & 0xffffff, 0x60 << 24 | gb & 0xffffff);
                    }
                    if i == 1 {
                        c.round2(rect_b, s(19), ga, gb);
                    } else {
                        c.round(rect_b, s(19), op(k.hover));
                    }
                    c.text(tr(if i == 1 { ok_lbl } else { "Batal" }), rect_b, &self.fonts.semi, if i == 1 { 0xffffff } else { k.text }, CENTER);
                }
            }
            Kind::AddBlock { .. } => {
                c.round2(&rect(-s(4), -s(6), p.w + s(8), s(10)), s(2), ga, gb);
                c.text(tr("Tambah domain blokir"), &rect(s(20), s(14), p.w - s(40), s(26)), &self.fonts.title, k.text, LEFT);
                c.text(tr("Domain (contoh: ads.example.com)"), &rect(s(22), s(36), p.w - s(40), s(16)), &self.fonts.small, k.dim, LEFT);
                let box_r = rect(s(20), s(52), p.w - s(40), s(36));
                c.round(&inset(&box_r, -1), s(11), op(lerp(k.hover, self.ac(), 0.55)));
                c.round(&box_r, s(10), op(k.field));
                let b = self.ask_buttons(p);
                for (i, rect_b) in b.iter().enumerate() {
                    let on = p.sel == i as i32;
                    if on {
                        c.round2(&inset(rect_b, -s(3)), s(22), 0x60 << 24 | ga & 0xffffff, 0x60 << 24 | gb & 0xffffff);
                    }
                    if i == 1 {
                        c.round2(rect_b, s(19), ga, gb);
                    } else {
                        c.round(rect_b, s(19), op(k.hover));
                    }
                    c.text(tr(if i == 1 { "Tambah" } else { "Batal" }), rect_b, &self.fonts.semi, if i == 1 { 0xffffff } else { k.text }, CENTER);
                }
            }
            Kind::VpnProxy { .. } => {
                c.round2(&rect(-s(4), -s(6), p.w + s(8), s(10)), s(2), ga, gb);
                c.text(tr("Proxy kustom VPN"), &rect(s(20), s(14), p.w - s(40), s(26)), &self.fonts.title, k.text, LEFT);
                c.text(tr("Contoh: socks5://127.0.0.1:1080 atau http://host:8080"), &rect(s(22), s(36), p.w - s(40), s(16)), &self.fonts.small, k.dim, LEFT);
                let box_r = rect(s(20), s(52), p.w - s(40), s(36));
                c.round(&inset(&box_r, -1), s(11), op(lerp(k.hover, self.ac(), 0.55)));
                c.round(&box_r, s(10), op(k.field));
                let b = self.ask_buttons(p);
                for (i, rect_b) in b.iter().enumerate() {
                    let on = p.sel == i as i32;
                    if on {
                        c.round2(&inset(rect_b, -s(3)), s(22), 0x60 << 24 | ga & 0xffffff, 0x60 << 24 | gb & 0xffffff);
                    }
                    if i == 1 {
                        c.round2(rect_b, s(19), ga, gb);
                    } else {
                        c.round(rect_b, s(19), op(k.hover));
                    }
                    c.text(tr(if i == 1 { "Hubungkan" } else { "Batal" }), rect_b, &self.fonts.semi, if i == 1 { 0xffffff } else { k.text }, CENTER);
                }
            }
            Kind::AddDl { refresh_idx, .. } => {
                let is_refresh = refresh_idx.is_some();
                c.round2(&rect(-s(4), -s(6), p.w + s(8), s(10)), s(2), ga, gb);
                let title = if is_refresh { "Ganti tautan unduhan" } else { "Tambah unduhan Turbo" };
                let sub = if is_refresh { "Tempel tautan baru untuk lanjut dari progres terakhir" } else { "Tautan berkas (HTTP/HTTPS)" };
                c.text(tr(title), &rect(s(20), s(14), p.w - s(40), s(26)), &self.fonts.title, k.text, LEFT);
                c.text(tr(sub), &rect(s(22), s(36), p.w - s(40), s(16)), &self.fonts.small, k.dim, LEFT);
                let box_r = rect(s(20), s(52), p.w - s(40), s(36));
                c.round(&inset(&box_r, -1), s(11), op(lerp(k.hover, self.ac(), 0.55)));
                c.round(&box_r, s(10), op(k.field));
                let b = self.ask_buttons(p);
                for (i, rect_b) in b.iter().enumerate() {
                    let on = p.sel == i as i32;
                    if on {
                        c.round2(&inset(rect_b, -s(3)), s(22), 0x60 << 24 | ga & 0xffffff, 0x60 << 24 | gb & 0xffffff);
                    }
                    if i == 1 {
                        c.round2(rect_b, s(19), ga, gb);
                    } else {
                        c.round(rect_b, s(19), op(k.hover));
                    }
                    let ok = if is_refresh { "Lanjutkan" } else { "Unduh" };
                    c.text(tr(if i == 1 { ok } else { "Batal" }), rect_b, &self.fonts.semi, if i == 1 { 0xffffff } else { k.text }, CENTER);
                }
            }
            Kind::Rename { .. } => {
                c.round2(&rect(-s(4), -s(6), p.w + s(8), s(10)), s(2), ga, gb);
                c.text(tr("Ganti nama grup"), &rect(s(20), s(16), p.w - s(40), s(26)), &self.fonts.title, k.text, LEFT);
                c.text(tr("Nama grup"), &rect(s(22), s(34), p.w - s(40), s(16)), &self.fonts.small, k.dim, LEFT);
                let box_r = rect(s(20), s(52), p.w - s(40), s(36));
                c.round(&inset(&box_r, -1), s(11), op(lerp(k.hover, self.ac(), 0.55)));
                c.round(&box_r, s(10), op(k.field));
                let b = self.ask_buttons(p);
                for (i, rect_b) in b.iter().enumerate() {
                    let on = p.sel == i as i32;
                    if on {
                        c.round2(&inset(rect_b, -s(3)), s(22), 0x60 << 24 | ga & 0xffffff, 0x60 << 24 | gb & 0xffffff);
                    }
                    if i == 1 {
                        c.round2(rect_b, s(19), ga, gb);
                    } else {
                        c.round(rect_b, s(19), op(k.hover));
                    }
                    c.text(tr(if i == 1 { "Simpan" } else { "Batal" }), rect_b, &self.fonts.semi, if i == 1 { 0xffffff } else { k.text }, CENTER);
                }
            }
            Kind::AddMark { edit_idx, .. } => {
                c.round2(&rect(-s(4), -s(6), p.w + s(8), s(10)), s(2), ga, gb);
                let head = if edit_idx.is_some() { "Edit bookmark" } else { "Tambah bookmark" };
                c.text(tr(head), &rect(s(20), s(16), p.w - s(40), s(26)), &self.fonts.title, k.text, LEFT);
                c.text(tr("Nama"), &rect(s(22), s(34), p.w - s(40), s(16)), &self.fonts.small, k.dim, LEFT);
                let box1 = rect(s(20), s(52), p.w - s(40), s(36));
                c.round(&inset(&box1, -1), s(11), op(lerp(k.hover, self.ac(), 0.55)));
                c.round(&box1, s(10), op(k.field));
                c.text(tr("Alamat"), &rect(s(22), s(104), p.w - s(40), s(16)), &self.fonts.small, k.dim, LEFT);
                let box2 = rect(s(20), s(122), p.w - s(40), s(36));
                c.round(&inset(&box2, -1), s(11), op(lerp(k.hover, self.ac(), 0.55)));
                c.round(&box2, s(10), op(k.field));
                let b = self.ask_buttons(p);
                for (i, rect_b) in b.iter().enumerate() {
                    let on = p.sel == i as i32;
                    if on {
                        c.round2(&inset(rect_b, -s(3)), s(22), 0x60 << 24 | ga & 0xffffff, 0x60 << 24 | gb & 0xffffff);
                    }
                    if i == 1 {
                        c.round2(rect_b, s(19), ga, gb);
                    } else {
                        c.round(rect_b, s(19), op(k.hover));
                    }
                    c.text(tr(if i == 1 { "Simpan" } else { "Batal" }), rect_b, &self.fonts.semi, if i == 1 { 0xffffff } else { k.text }, CENTER);
                }
            }
            Kind::AskPerm(text) => {
                c.round2(&rect(-s(4), -s(6), p.w + s(8), s(10)), s(2), ga, gb);
                self.chip(&c, s(22), s(24) + s(22), s(44), "\u{EA18}");
                c.para(text, &RECT { left: s(84), top: s(30), right: p.w - s(24), bottom: p.h - s(66) }, &self.fonts.bold, k.text);
                let b = self.ask_buttons(p);
                for (i, rect_b) in b.iter().enumerate() {
                    let on = p.sel == i as i32;
                    if on {
                        c.round2(&inset(rect_b, -s(3)), s(22), 0x60 << 24 | ga & 0xffffff, 0x60 << 24 | gb & 0xffffff);
                    }
                    if i == 1 {
                        c.round2(rect_b, s(19), ga, gb);
                    } else {
                        c.round(rect_b, s(19), op(k.hover));
                    }
                    c.text(tr(if i == 1 { "Izinkan" } else { "Tolak" }), rect_b, &self.fonts.semi, if i == 1 { 0xffffff } else { k.text }, CENTER);
                }
            }
            Kind::Ask(text, ok, ev, cancel) => {
                c.round2(&rect(-s(4), -s(6), p.w + s(8), s(10)), s(2), ga, gb);
                self.chip(&c, s(22), s(24) + s(22), s(44), if ev.is_some() { "\u{E7BA}" } else { "\u{E946}" });
                c.para(text, &RECT { left: s(84), top: s(30), right: p.w - s(24), bottom: p.h - s(66) }, &self.fonts.bold, k.text);
                let b = self.ask_buttons(p);
                for (i, rect_b) in b.iter().enumerate() {
                    if i == 0 && !cancel {
                        continue;
                    }
                    let on = p.sel == i as i32;
                    if on {
                        c.round2(&inset(rect_b, -s(3)), s(22), 0x60 << 24 | ga & 0xffffff, 0x60 << 24 | gb & 0xffffff);
                    }
                    if i == 1 {
                        c.round2(rect_b, s(19), ga, gb);
                    } else {
                        c.round(rect_b, s(19), op(k.hover));
                    }
                    c.text(tr(if i == 1 { ok } else { "Batal" }), rect_b, &self.fonts.semi, if i == 1 { 0xffffff } else { k.text }, CENTER);
                }
            }
            Kind::Palette { items, .. } => {
                c.round2(&rect(-s(4), -s(6), p.w + s(8), s(10)), s(2), ga, gb);
                c.round(&rect(s(12), s(12), p.w - s(24), s(34)), s(11), op(k.field));
                c.text("\u{E721}", &rect(s(16), s(12), s(26), s(34)), &self.fonts.icon, self.ac(), CENTER);
                c.fill(&rect(s(12), s(52), p.w - s(24), 1), k.hover);
                let top = s(58);
                let row = s(40);
                if items.is_empty() {
                    c.text(tr("Tidak ada hasil yang cocok."), &rect(s(18), top, p.w - s(36), row), &self.fonts.ui, k.dim, CENTER);
                }
                for (i, it) in items.iter().enumerate() {
                    let r = rect(s(10), top + i as i32 * row, p.w - s(20), row - s(4));
                    let on = p.sel == i as i32;
                    if on {
                        c.round(&r, s(10), op(k.hover));
                    }
                    c.text(it.glyph, &rect(r.left + s(10), r.top, s(24), r.bottom - r.top), &self.fonts.icon, if on || it.on { self.ac() } else { k.dim }, CENTER);
                    let mut right = r.right - s(12);
                    if !it.key.is_empty() {
                        let badge = tr(it.key);
                        let kw = c.text_width(badge, &self.fonts.small) + s(12);
                        c.text(badge, &rect(right - kw, r.top, kw, r.bottom - r.top), &self.fonts.small, k.dim, RIGHT);
                        right -= kw + s(8);
                    }
                    c.text(&it.text, &RECT { left: r.left + s(40), top: r.top, right, bottom: r.bottom }, &self.fonts.ui, k.text, LEFT);
                }
            }
        }
        // Border kaca 1px di semua sisi popup/menu/dialog agar selalu kontras di atas web gelap/terang
        c.hairline(&rect(0, 0, p.w, 1), k.border);
        c.hairline(&rect(0, p.h - 1, p.w, 1), k.border);
        c.hairline(&rect(0, 0, 1, p.h), k.border);
        c.hairline(&rect(p.w - 1, 0, 1, p.h), k.border);
        if matches!(p.kind, Kind::Menu(_)) {
            c.round2(&rect(s(14), 0, (p.w - s(28)).max(s(20)), s(2)), s(1), ga, gb);
        }
        buf.copy_to(dc, 0, 0);
    }
}
