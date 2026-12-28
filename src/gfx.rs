//! Pembungkus tipis GDI/GDI+ untuk menggambar antarmuka tanpa HTML.
use std::ptr::null_mut;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::*;
use windows::Win32::System::Com::IStream;

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

pub fn hit(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// 0xRRGGBB menjadi COLORREF (0xBBGGRR).
pub fn cr(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16 & 0xff)
}

pub fn startup() {
    let mut token = 0usize;
    let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
    unsafe { GdiplusStartup(&mut token, &input, null_mut()) };
}

pub struct Image(*mut GpBitmap);

impl Image {
    pub fn from_stream(s: &IStream) -> Option<Self> {
        let mut b = null_mut();
        unsafe { GdipCreateBitmapFromStream(s, &mut b) };
        (!b.is_null()).then_some(Self(b))
    }
    pub fn from_file(path: &std::path::Path) -> Option<Self> {
        let mut b = null_mut();
        unsafe { GdipCreateBitmapFromFile(&HSTRING::from(path), &mut b) };
        (!b.is_null()).then_some(Self(b))
    }
    /// Konversi gambar menjadi `HBITMAP` Win32 untuk disalin ke papan klip (`CF_BITMAP`).
    pub fn to_hbitmap(&self) -> Option<HBITMAP> {
        let mut h = HBITMAP::default();
        let st = unsafe { GdipCreateHBITMAPFromBitmap(self.0, &mut h, 0xffff_ffff) };
        (st == Ok && !h.is_invalid()).then_some(h)
    }
    fn size(&self) -> (i32, i32) {
        let (mut w, mut h) = (0, 0);
        unsafe {
            GdipGetImageWidth(self.0 as _, &mut w);
            GdipGetImageHeight(self.0 as _, &mut h);
        }
        (w.max(1) as i32, h.max(1) as i32)
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        unsafe { GdipDisposeImage(self.0 as _) };
    }
}

/// Bitmap layar di memori, dipakai untuk double-buffer dan cache wallpaper.
pub struct Surface {
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pub w: i32,
    pub h: i32,
}

impl Surface {
    pub fn new(reference: HDC, w: i32, h: i32) -> Self {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let dc = CreateCompatibleDC(Some(reference));
            let bmp = CreateCompatibleBitmap(reference, w, h);
            let old = if !dc.is_invalid() && !bmp.is_invalid() {
                SelectObject(dc, bmp.into())
            } else {
                HGDIOBJ::default()
            };
            Self { dc, bmp, old, w, h }
        }
    }
    pub fn from_pixels(reference: HDC, px: &[u32], w: i32, h: i32) -> Self {
        let s = Self::new(reference, w, h);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        if w > 0 && h > 0 && (w as usize).checked_mul(h as usize) == Some(px.len()) {
            unsafe {
                SetDIBitsToDevice(s.dc, 0, 0, w as u32, h as u32, 0, 0, 0, h as u32, px.as_ptr() as *const _, &info, DIB_RGB_COLORS);
            }
        }
        s
    }
    /// Tampilkan memenuhi ukuran lain (dipakai sebentar saat jendela diubah ukurannya).
    pub fn stretch_to(&self, dc: HDC, x: i32, y: i32, w: i32, h: i32) {
        unsafe {
            SetStretchBltMode(dc, HALFTONE);
            let _ = StretchBlt(dc, x, y, w, h, Some(self.dc), 0, 0, self.w, self.h, SRCCOPY);
        }
    }
    pub fn copy_to(&self, dc: HDC, x: i32, y: i32) {
        unsafe {
            let _ = BitBlt(dc, x, y, self.w, self.h, Some(self.dc), 0, 0, SRCCOPY);
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.dc.is_invalid() && !self.old.is_invalid() {
                SelectObject(self.dc, self.old);
            }
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp.into());
            }
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
        }
    }
}

pub struct Font(pub HFONT);

impl Font {
    pub fn new(px: i32, weight: i32, icon: bool) -> Self {
        // Ikon Windows 11 bila ada; di Windows 10 pakai pendahulunya.
        static HAS_FLUENT_ICONS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let has_fluent = || {
            *HAS_FLUENT_ICONS.get_or_init(|| {
                let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
                std::path::Path::new(&root).join("Fonts").join("SegoeIcons.ttf").exists()
            })
        };
        let face = match icon {
            true if has_fluent() => w!("Segoe Fluent Icons"),
            true => w!("Segoe MDL2 Assets"),
            _ => w!("Segoe UI"),
        };
        Self(unsafe {
            CreateFontW(
                -px, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, face,
            )
        })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

fn add_round(path: *mut GpPath, r: &RECT, radius: i32) {
    let d = (radius * 2).min(r.right - r.left).min(r.bottom - r.top);
    if d <= 0 {
        return;
    }
    unsafe {
        GdipStartPathFigure(path);
        GdipAddPathArcI(path, r.left, r.top, d, d, 180.0, 90.0);
        GdipAddPathArcI(path, r.right - d, r.top, d, d, 270.0, 90.0);
        GdipAddPathArcI(path, r.right - d, r.bottom - d, d, d, 0.0, 90.0);
        GdipAddPathArcI(path, r.left, r.bottom - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
    }
}

pub const LEFT: DRAW_TEXT_FORMAT = DT_LEFT;
pub const CENTER: DRAW_TEXT_FORMAT = DT_CENTER;
pub const RIGHT: DRAW_TEXT_FORMAT = DT_RIGHT;

pub struct Canvas {
    pub dc: HDC,
    g: *mut GpGraphics,
}

impl Canvas {
    pub fn new(dc: HDC) -> Self {
        let mut g = null_mut();
        unsafe {
            GdipCreateFromHDC(dc, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetInterpolationMode(g, InterpolationModeBilinear);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        }
        Self { dc, g }
    }

    pub fn fill(&self, r: &RECT, rgb: u32) {
        unsafe {
            SetBkColor(self.dc, cr(rgb));
            let _ = ExtTextOutW(self.dc, 0, 0, ETO_OPAQUE, Some(r), PCWSTR::null(), 0, None);
        }
    }

    /// Lapisan warna tembus pandang di atas satu area.
    pub fn shade(&self, r: &RECT, argb: u32) {
        unsafe {
            let mut b = null_mut();
            GdipCreateSolidFill(argb, &mut b);
            GdipFillRectangleI(self.g, b as _, r.left, r.top, r.right - r.left, r.bottom - r.top);
            GdipDeleteBrush(b as _);
        }
    }

    /// Kotak bersudut bulat; warna 0xAARRGGBB.
    pub fn round(&self, r: &RECT, radius: i32, argb: u32) {
        self.round2(r, radius, argb, argb);
    }

    /// Kotak bersudut bulat dengan gradasi warna dari kiri ke kanan.
    pub fn round2(&self, r: &RECT, radius: i32, argb: u32, argb2: u32) {
        self.shape(r, argb, argb2, |p| add_round(p, r, radius));
    }

    /// Kartu kaca berlapis Aurora Glass: isi tembus pandang/solid + border 1px halus di tepi.
    pub fn glass_card(&self, r: &RECT, radius: i32, fill_argb: u32, border_argb: u32) {
        self.round(r, radius, fill_argb);
        self.ring(r, radius, 1, border_argb, border_argb);
    }

    /// Garis tipis 1px dengan alpha (hairline border antara chrome dan konten web).
    pub fn hairline(&self, r: &RECT, argb: u32) {
        self.shade(r, argb);
    }

    /// Bingkai bersudut bulat setebal `t`, digambar di dalam `r`.
    pub fn ring(&self, r: &RECT, radius: i32, t: i32, argb: u32, argb2: u32) {
        let inner = RECT { left: r.left + t, top: r.top + t, right: r.right - t, bottom: r.bottom - t };
        self.shape(r, argb, argb2, |p| {
            add_round(p, r, radius);
            add_round(p, &inner, (radius - t).max(0));
        });
    }

    /// Tutup keempat sudut `r` dengan warna latar, supaya gambar di dalamnya tampak bersudut bulat.
    pub fn corners(&self, r: &RECT, radius: i32, argb: u32) {
        self.shape(r, argb, argb, |p| {
            unsafe { GdipAddPathRectangleI(p, r.left - 1, r.top - 1, r.right - r.left + 2, r.bottom - r.top + 2) };
            add_round(p, r, radius);
        });
    }

    fn shape(&self, r: &RECT, argb: u32, argb2: u32, build: impl FnOnce(*mut GpPath)) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            let (mut brush, mut path): (*mut GpSolidFill, _) = (null_mut(), null_mut());
            if argb == argb2 {
                GdipCreateSolidFill(argb, &mut brush);
            } else {
                let gr = Rect { X: r.left - 1, Y: r.top - 1, Width: w + 2, Height: h + 2 };
                let mut grad = null_mut();
                GdipCreateLineBrushFromRectI(&gr, argb, argb2, LinearGradientModeHorizontal, WrapModeTileFlipXY, &mut grad);
                brush = grad as _;
            }
            GdipCreatePath(FillModeAlternate, &mut path);
            build(path);
            GdipFillPath(self.g, brush as _, path);
            GdipDeletePath(path);
            GdipDeleteBrush(brush as _);
        }
    }

    /// Busur setebal `t` di dalam `r`; sudut dalam derajat, 0 = kanan.
    pub fn arc(&self, r: &RECT, t: i32, argb: u32, start: f32, sweep: f32) {
        let (w, h) = (r.right - r.left - t, r.bottom - r.top - t);
        if w <= 0 || h <= 0 {
            return;
        }
        let i = t / 2;
        unsafe {
            let mut pen = null_mut();
            GdipCreatePen1(argb, t.max(1) as f32, UnitPixel, &mut pen);
            if sweep < 360.0 {
                GdipSetPenStartCap(pen, LineCapRound);
                GdipSetPenEndCap(pen, LineCapRound);
            }
            GdipDrawArcI(self.g, pen, r.left + i, r.top + i, w, h, start, sweep);
            GdipDeletePen(pen);
        }
    }

    /// Logo Velora Browser: sayap huruf V berlipat dengan gradasi violet-aurora, digambar sebagai vektor.
    pub fn logo(&self, x: i32, y: i32, size: i32) {
        const L: [f32; 26] = [
            7., 15., 15., 47., 29., 73., 44., 88., 47., 91., 51., 90., 52., 84.,
            46., 66., 39., 43., 33., 21., 25., 14., 15., 12., 7., 15.,
        ];
        const R: [f32; 26] = [
            48., 93., 66., 73., 83., 44., 94., 11., 85., 9., 75., 12., 68., 21.,
            59., 42., 51., 61., 45., 74., 42., 82., 43., 89., 48., 93.,
        ];
        const GLEAM: [f32; 20] = [
            70., 22., 77., 14., 86., 11., 93., 12., 86., 28., 77., 45., 67., 58.,
            73., 43., 75., 30., 70., 22.,
        ];
        let k = size as f32 / 100.0;
        let fill_poly = |pts: &[f32], (x0, y0): (f32, f32), (x1, y1): (f32, f32), a: u32, b: u32| {
            let mut p = [PointF { X: 0.0, Y: 0.0 }; 13];
            let n = pts.len() / 2;
            for i in 0..n {
                p[i] = PointF { X: x as f32 + pts[i * 2] * k, Y: y as f32 + pts[i * 2 + 1] * k };
            }
            let p1 = PointF { X: x as f32 + x0 * k, Y: y as f32 + y0 * k };
            let p2 = PointF { X: x as f32 + x1 * k, Y: y as f32 + y1 * k };
            unsafe {
                let (mut path, mut brush) = (null_mut(), null_mut());
                GdipCreatePath(FillModeAlternate, &mut path);
                GdipAddPathBeziers(path, p.as_ptr(), n as i32);
                GdipClosePathFigure(path);
                GdipCreateLineBrush(&p1, &p2, a, b, WrapModeTileFlipXY, &mut brush);
                GdipFillPath(self.g, brush as _, path);
                GdipDeleteBrush(brush as _);
                GdipDeletePath(path);
            }
        };
        fill_poly(&L, (7., 14.), (55., 94.), 0xffa8_55f7, 0xff37_30a3);
        fill_poly(&R, (94., 10.), (43., 93.), 0xff43_f9d8, 0xff25_63eb);
        fill_poly(&GLEAM, (93., 12.), (66., 58.), 0x6eff_ffff, 0x0022_d3ee);
    }

    pub fn image(&self, img: &Image, r: &RECT) {
        unsafe {
            GdipDrawImageRectI(self.g, img.0 as _, r.left, r.top, r.right - r.left, r.bottom - r.top);
        }
    }

    /// Gambar yang dipotong menjadi bersudut bulat.
    pub fn image_round(&self, img: &Image, r: &RECT, radius: i32) {
        unsafe {
            let mut p = null_mut();
            GdipCreatePath(FillModeAlternate, &mut p);
            add_round(p, r, radius);
            GdipSetClipPath(self.g, p, CombineModeReplace);
            self.image(img, r);
            GdipResetClip(self.g);
            GdipDeletePath(p);
        }
    }

    /// Gambar memenuhi area tanpa mengubah rasio (seperti "cover").
    pub fn cover(&self, img: &Image, w: i32, h: i32) {
        let (iw, ih) = img.size();
        let k = (w as f64 / iw as f64).max(h as f64 / ih as f64);
        let (dw, dh) = ((iw as f64 * k).ceil() as i32, (ih as f64 * k).ceil() as i32);
        unsafe { GdipSetInterpolationMode(self.g, InterpolationModeHighQualityBicubic) };
        self.image(img, &rect((w - dw) / 2, (h - dh) / 2, dw, dh));
        unsafe { GdipSetInterpolationMode(self.g, InterpolationModeBilinear) };
    }
}

/// Encode `s` ke UTF-16 di dalam `buf` tanpa membelah surrogate pair; `None` bila melebihi kapasitas.
fn encode_utf16_fit(s: &str, buf: &mut [u16]) -> Option<usize> {
    let mut n = 0usize;
    for ch in s.chars() {
        let len = ch.len_utf16();
        if len > buf.len() - n {
            return None;
        }
        let enc = ch.encode_utf16(&mut buf[n..n + len]);
        n += enc.len();
    }
    Some(n)
}

/// Encode `s` ke UTF-16 hingga maksimal `max_units` code units tanpa membelah surrogate pair.
fn encode_utf16_trunc(s: &str, max_units: usize) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len().min(max_units));
    for ch in s.chars() {
        let len = ch.len_utf16();
        if out.len() + len > max_units {
            break;
        }
        let mut tmp = [0u16; 2];
        out.extend_from_slice(ch.encode_utf16(&mut tmp));
    }
    out
}

impl Canvas {
    pub fn text(&self, s: &str, r: &RECT, font: &Font, rgb: u32, align: DRAW_TEXT_FORMAT) {
        if s.is_empty() {
            return;
        }
        let mut stack = [0u16; 256];
        let mut heap: Vec<u16>;
        let buf: &mut [u16] = match encode_utf16_fit(s, &mut stack) {
            Some(n) => &mut stack[..n],
            None => {
                heap = s.encode_utf16().collect();
                &mut heap[..]
            }
        };
        let mut r = *r;
        unsafe {
            let old = SelectObject(self.dc, font.0.into());
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, cr(rgb));
            DrawTextW(self.dc, buf, &mut r, align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
            SelectObject(self.dc, old);
        }
    }

    /// Teks beberapa baris.
    pub fn para(&self, s: &str, r: &RECT, font: &Font, rgb: u32) {
        let mut buf = encode_utf16_trunc(s, 1000);
        let mut r = *r;
        unsafe {
            let old = SelectObject(self.dc, font.0.into());
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, cr(rgb));
            DrawTextW(self.dc, &mut buf, &mut r, DT_WORDBREAK | DT_NOPREFIX);
            SelectObject(self.dc, old);
        }
    }

    pub fn para_height(&self, s: &str, w: i32, font: &Font) -> i32 {
        let mut buf = encode_utf16_trunc(s, 1000);
        let mut r = rect(0, 0, w, 0);
        unsafe {
            let old = SelectObject(self.dc, font.0.into());
            DrawTextW(self.dc, &mut buf, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
            SelectObject(self.dc, old);
        }
        r.bottom
    }

    pub fn text_width(&self, s: &str, font: &Font) -> i32 {
        if s.is_empty() {
            return 0;
        }
        let mut stack = [0u16; 256];
        let mut heap: Vec<u16>;
        let buf: &mut [u16] = match encode_utf16_fit(s, &mut stack) {
            Some(n) => &mut stack[..n],
            None => {
                heap = s.encode_utf16().collect();
                &mut heap[..]
            }
        };
        let mut r = RECT::default();
        unsafe {
            let old = SelectObject(self.dc, font.0.into());
            DrawTextW(self.dc, buf, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(self.dc, old);
        }
        r.right
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        if !self.g.is_null() {
            unsafe { GdipDeleteGraphics(self.g) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_utf16_fit_emoji_boundary() {
        let mut buf = [0u16; 256];
        // Tepat 256 ASCII code units -> muat.
        let exact_ascii = "a".repeat(256);
        assert_eq!(encode_utf16_fit(&exact_ascii, &mut buf), Some(256));

        // 255 ASCII + 1 emoji (2 UTF-16 code units = 257 total) -> harus None, tidak membelah surrogate pair.
        let mut split_emoji = "a".repeat(255);
        split_emoji.push('\u{1F600}');
        assert_eq!(encode_utf16_fit(&split_emoji, &mut buf), None);

        // 254 ASCII + 1 emoji (2 UTF-16 code units = 256 total) -> muat utuh.
        let mut exact_emoji = "a".repeat(254);
        exact_emoji.push('\u{1F600}');
        assert_eq!(encode_utf16_fit(&exact_emoji, &mut buf), Some(256));
        let expected: Vec<u16> = exact_emoji.encode_utf16().collect();
        assert_eq!(&buf[..256], expected.as_slice());

        // 128 emoji (256 UTF-16 code units) -> muat; 129 emoji (258) -> None.
        let emojis_128 = "\u{1F525}".repeat(128);
        assert_eq!(encode_utf16_fit(&emojis_128, &mut buf), Some(256));
        let emojis_129 = "\u{1F525}".repeat(129);
        assert_eq!(encode_utf16_fit(&emojis_129, &mut buf), None);
    }
}
