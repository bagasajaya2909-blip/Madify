//! Wallpaper bawaan: dilukis per piksel dengan rumus, jadi tidak ada berkas gambar.
//! Semua fungsi menerima koordinat ternormalisasi: x dari 0 sampai rasio layar, y dari 0 (atas) sampai 1.

type Rgb = [f32; 3];

pub const NAMES: [&str; 9] = [
    "Velora",
    "Aurora",
    "Kawah",
    "Batik Api",
    "Samudra",
    "Nebula",
    "Prism Glass",
    "Obsidian Mesh",
    "Frosted Dawn",
];

fn hash(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

fn noise(x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (fx, fy) = (x - xi, y - yi);
    let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (i, j) = (xi as i32, yi as i32);
    let a = hash(i, j) + (hash(i + 1, j) - hash(i, j)) * ux;
    let b = hash(i, j + 1) + (hash(i + 1, j + 1) - hash(i, j + 1)) * ux;
    a + (b - a) * uy
}

fn fbm(mut x: f32, mut y: f32, octaves: u32) -> f32 {
    let (mut sum, mut amp) = (0.0, 0.5);
    for _ in 0..octaves {
        sum += noise(x, y) * amp;
        (x, y) = (x * 1.6 - y * 1.2 + 7.3, x * 1.2 + y * 1.6 + 3.1);
        amp *= 0.5;
    }
    sum
}

fn smooth(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hex(c: u32) -> Rgb {
    [(c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn add(a: Rgb, b: Rgb, k: f32) -> Rgb {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

/// Gradasi beberapa warna yang berjarak sama.
fn ramp(stops: &[u32], t: f32) -> Rgb {
    let p = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
    let i = (p as usize).min(stops.len() - 2);
    mix(hex(stops[i]), hex(stops[i + 1]), p - i as f32)
}

fn stars(x: f32, y: f32, density: f32) -> f32 {
    let (gx, gy) = (x * 90.0, y * 90.0);
    let (i, j) = (gx.floor() as i32, gy.floor() as i32);
    if hash(i, j) > density {
        return 0.0;
    }
    let (cx, cy) = (0.2 + 0.6 * hash(i + 91, j), 0.2 + 0.6 * hash(i, j + 57));
    let d = ((gx - i as f32 - cx).powi(2) + (gy - j as f32 - cy).powi(2)).sqrt();
    smooth(0.13, 0.0, d) * (0.35 + 0.65 * hash(i + 13, j + 29))
}

/// Tinggi punggung bukit pada x; makin besar `rough`, makin bergerigi.
fn ridge(x: f32, seed: f32, base: f32, amp: f32, scale: f32) -> f32 {
    base - amp * fbm(x * scale + seed, seed * 1.7, 5)
}

/// Waktu hari untuk langit Kawah: 0 pagi, 1 siang, 2 sore, 3 malam.
pub fn phase(hour: u16) -> usize {
    match hour {
        5..=9 => 0,
        10..=15 => 1,
        16..=18 => 2,
        _ => 3,
    }
}

const SKY: [[u32; 5]; 4] = [
    [0x26305e, 0x5b5290, 0xb8708f, 0xf09a78, 0xffd39a],
    [0x17447e, 0x2f6ea6, 0x6fa3c2, 0xc9b9ac, 0xf0a47a],
    [0x1b1240, 0x55215f, 0xad365c, 0xec643e, 0xffae52],
    [0x0a0716, 0x1c0f33, 0x4a1741, 0x9a2b3f, 0xe8643a],
];

/// Gunung berapi dengan kawah menyala, awan asap, dan sungai lava.
/// `heat` (0 sampai 1) mengatur besarnya letusan, `phase` warna langit.
fn kawah(x: f32, y: f32, ar: f32, heat: f32, phase: usize) -> Rgb {
    let power = 0.4 + heat * 1.2; // 1 pada panas sedang
    let cx = ar * 0.79; // di samping kotak pencarian, supaya lavanya terlihat
    let (dx, top) = (x - cx, 0.40);
    let mut c = ramp(&SKY[phase.min(3)], (y / 0.82).powf(1.35));
    c = add(c, [1.0, 0.95, 0.9], stars(x, y, 0.16) * smooth(0.55, 0.1, y) * [0.25, 0.0, 0.4, 1.0][phase.min(3)]);
    // asap yang diterangi dari bawah
    let rise = (top - y).max(0.0);
    let width = (0.05 + rise * 0.55) * (0.6 + 0.4 * power);
    let sway = (fbm(y * 3.0, 4.0, 3) - 0.45) * rise * 1.6;
    let s = fbm(x * 5.0 + 2.0, y * 5.0 + 9.0, 5);
    let plume = smooth(1.0, 0.1, ((dx - sway) / width).abs()) * smooth(0.28, 0.72, s + 0.12) * smooth(0.0, 0.03, rise);
    let lit = (-rise * 6.0 / power).exp();
    c = mix(c, mix(hex(0x2a1a38), hex(0xff8a3c), lit), plume * 0.85);
    let glow = (-((dx * 2.6).powi(2) + ((y - top) * 3.2).powi(2)).sqrt() * 4.2).exp();
    c = add(c, hex(0xff6a24), glow * 0.9 * power);
    // bukit jauh
    let far = ridge(x, 11.0, 0.80, 0.16, 2.6);
    if y > far {
        c = mix(hex(0x5a1f45), hex(0x7d2b45), smooth(far, 1.0, y));
    }
    // tubuh gunung
    let flank = 0.052 + ((y - top).max(0.0)).powf(1.45) * 1.55;
    let rough = (fbm(x * 14.0, y * 14.0, 4) - 0.47) * 0.05;
    let rim = top + 0.012 * (dx * 70.0).sin() + dx.abs() * 0.12;
    if y > rim && dx.abs() + rough < flank {
        let side = smooth(-0.35, 0.45, dx + rough * 4.0);
        c = mix(hex(0x2b1430), hex(0x120a1c), side);
        // aliran lava berkelok yang menipis ke bawah
        let down = y - top;
        for (seed, lean, len) in [(3.0, 0.02, 0.55), (8.0, -0.22, 0.34), (15.0, 0.27, 0.40)] {
            let path = lean * down + (fbm(down * 9.0, seed, 3) - 0.45) * 0.16 * smooth(0.0, 0.12, down);
            let d = (dx - path).abs();
            let fade = smooth(len * power, 0.0, down) * power.min(1.0);
            c = add(c, hex(0xff4a12), (-d * 55.0 / power).exp() * fade * 0.75);
            c = add(c, hex(0xffd060), smooth(0.0065 * power, 0.0, d) * fade);
        }
        c = add(c, hex(0xff7a2c), smooth(0.05, 0.0, down) * 0.8);
    }
    // hutan di depan
    let near = ridge(x, 31.0, 0.98, 0.17, 3.4) - 0.012 * noise(x * 90.0, 2.0);
    if y > near {
        c = mix(hex(0x0d0714), hex(0x050308), smooth(near, 1.0, y));
    }
    // percikan bara
    let e = stars(x * 0.8 + y * 0.25, y * 0.9 + 7.0, 0.05) * smooth(0.55, 0.1, dx.abs()) * smooth(0.02, 0.2, y);
    add(c, hex(0xffa040), e * 1.2 * power)
}

/// Tirai aurora di atas danau, lengkap dengan pantulannya.
fn aurora(x: f32, y: f32, _ar: f32) -> Rgb {
    let shore = 0.74;
    let water = y > shore;
    let ripple = if water { (noise(x * 14.0, (y - shore) * 160.0) - 0.5) * 0.035 } else { 0.0 };
    let (sx, sy) = if water { (x + ripple, shore - (y - shore) * 1.7) } else { (x, y) };
    let mut c = ramp(&[0x050a1f, 0x0a1a3a, 0x12385a, 0x1f5f6b], sy / shore);
    c = add(c, [0.9, 0.95, 1.0], stars(sx, sy, 0.22) * if water { 0.2 } else { 0.9 });
    for (k, seed, col_a, col_b) in [(0.30, 2.0, 0x2bf0a5, 0x7a3cff), (0.42, 9.0, 0x31d6ff, 0xff4fa0), (0.22, 17.0, 0x9dff6a, 0x2a7bff)] {
        let band = k + (fbm(sx * 1.3 + seed, seed, 4) - 0.47) * 0.55;
        let h = band - sy; // ke atas positif
        let rays = 0.45 + 0.55 * noise(sx * 26.0 + h * 2.0 + seed, seed);
        let body = smooth(-0.015, 0.02, h) * (-h.max(0.0) * 6.5).exp();
        c = add(c, mix(hex(col_a), hex(col_b), smooth(0.0, 0.26, h)), body * rays * 0.75);
    }
    let far = ridge(sx, 21.0, 0.76, 0.32, 2.1);
    if sy > far {
        let snow = smooth(0.07, 0.0, sy - far) * smooth(0.35, 0.6, fbm(sx * 16.0, sy * 16.0, 3) + 0.08);
        c = mix(hex(0x10243f), hex(0x5f9fb5), snow * 0.75);
    }
    let near = ridge(sx, 44.0, 0.80, 0.17, 4.0) - 0.022 * noise(sx * 120.0, 5.0);
    if sy > near {
        c = hex(0x04101a);
    }
    if water {
        c = mix(c, hex(0x03101d), 0.35 + 0.3 * smooth(shore, 1.0, y));
    }
    c
}

/// Batik kawung emas di atas kain merah tua, dengan cahaya yang menyapu diagonal.
fn batik(x: f32, y: f32, ar: f32) -> Rgb {
    const N: f32 = 6.0;
    let warp = (fbm(x * 1.4, y * 1.4, 3) - 0.45) * 0.10; // lipatan kain
    let (gx, gy) = ((x + warp) * N, (y + warp * 0.6) * N);
    let (fx, fy) = (gx.fract() - 0.5, gy.fract() - 0.5);
    let light = smooth(0.95, 0.0, ((x / ar - y * 0.55 - 0.18).abs()) * 1.3);
    let cloth = mix(hex(0x14060d), hex(0x5a1020), 0.15 + 0.85 * light);
    let gold = mix(hex(0x6e3414), hex(0xffc65a), 0.12 + 0.88 * light);
    let ember = mix(hex(0x4a0f1c), hex(0xff5a2a), 0.10 + 0.90 * light);
    let mut c = cloth;
    // empat kelopak lonjong ke arah diagonal
    let (a, b) = ((fx + fy) * std::f32::consts::FRAC_1_SQRT_2, (fx - fy) * std::f32::consts::FRAC_1_SQRT_2);
    let petal = |along: f32, across: f32| ((along.abs() - 0.36) / 0.29).powi(2) + (across / 0.165).powi(2);
    let p = petal(a, b).min(petal(b, a)).sqrt();
    c = mix(c, ember, smooth(1.0, 0.94, p) * 0.55);
    c = mix(c, gold, smooth(0.10, 0.04, (p - 0.93).abs()));
    c = mix(c, gold, smooth(0.34, 0.26, p) * 0.9);
    // isen: titik di antara kelopak
    let dots = ((fx * 8.0).fract() - 0.5).hypot((fy * 8.0).fract() - 0.5);
    c = mix(c, gold, smooth(0.16, 0.08, dots) * smooth(1.12, 1.3, p) * 0.7);
    let r = fx.hypot(fy);
    c = mix(c, gold, smooth(0.075, 0.06, r));
    let e = fbm(x * 40.0, y * 40.0, 2) - 0.4;
    add(c, [1.0, 0.8, 0.6], e * 0.05)
}

/// Gulungan ombak berlapis di bawah bulan besar.
fn samudra(x: f32, y: f32, ar: f32) -> Rgb {
    let mut c = ramp(&[0x0a1030, 0x23265c, 0x6b3f86, 0xf07f6a, 0xffd08a], y / 0.62);
    c = add(c, [1.0, 1.0, 1.0], stars(x, y, 0.14) * smooth(0.35, 0.0, y));
    let (mx, my) = (ar * 0.70, 0.30);
    let d = (x - mx).hypot(y - my);
    c = add(c, hex(0xffc48a), (-d * 5.0).exp() * 0.6);
    let crater = fbm((x - mx) * 11.0 + 3.0, (y - my) * 11.0 + 8.0, 4);
    c = mix(c, mix(hex(0xffe9c4), hex(0xf2b98a), smooth(0.4, 0.62, crater)), smooth(0.152, 0.148, d));
    let cloud = fbm(x * 1.8 + 3.0, y * 9.0, 5);
    c = mix(c, hex(0xffb59a), smooth(0.5, 0.75, cloud) * smooth(0.1, 0.4, y) * 0.45);
    const COL: [(u32, u32); 6] =
        [(0x3e5f9e, 0xffc9a0), (0x2f5296, 0xf6b8a8), (0x21468a, 0x9fd0e8), (0x17386f, 0x6fc2e0), (0x0f2a57, 0x46a5cf), (0x081a3c, 0x2f86b5)];
    for (i, (deep, crest)) in COL.iter().enumerate() {
        let k = i as f32;
        let size = 0.020 + k * 0.011;
        let f = 9.5 / (1.0 + k * 0.42);
        let ph = x * f + k * 2.1 + (fbm(x * 0.9, k * 5.0, 2) - 0.4) * 3.0;
        // puncak lancip seperti ukiran kayu
        let wave = 1.0 - (ph.sin() * 0.5 + 0.5).powf(0.6) * 2.0;
        let line = 0.585 + k * 0.073 + wave * size;
        if y > line {
            let t = y - line;
            c = mix(hex(*deep), hex(0x050f26), smooth(0.0, 0.30, t));
            let stripe = ((t - 0.012) * (75.0 - k * 6.0)).fract();
            let etch = smooth(0.16, 0.0, (stripe - 0.5).abs()) * smooth(0.085, 0.0, t);
            c = mix(c, hex(*crest), etch * 0.42);
            c = mix(c, hex(*crest), smooth(0.0065, 0.002, t) * 0.95);
        }
    }
    let shine = smooth(0.13, 0.0, (x - mx).abs() * (1.25 - y * 0.4)) * smooth(0.6, 0.64, y);
    add(c, hex(0xffc890), shine * smooth(0.55, 0.8, noise(x * 30.0, y * 130.0)) * 0.55)
}

/// Kabut kosmik dari noise yang dibengkokkan dua kali.
fn nebula(x: f32, y: f32, ar: f32) -> Rgb {
    let (px, py) = (x * 1.7, y * 1.7);
    let (qx, qy) = (fbm(px, py, 5), fbm(px + 5.2, py + 1.3, 5));
    let (rx, ry) = (fbm(px + 3.6 * qx + 1.7, py + 3.6 * qy + 9.2, 5), fbm(px + 3.6 * qx + 8.3, py + 3.6 * qy + 2.8, 5));
    let f = fbm(px + 3.4 * rx, py + 3.4 * ry, 5);
    let mut c = ramp(&[0x070512, 0x1b0d3f, 0x5b1470, 0xd12a6a, 0xff7a3c, 0xffd27a], smooth(0.22, 0.78, f));
    c = mix(c, hex(0x12b5c9), smooth(0.46, 0.68, ry) * 0.55 * smooth(0.65, 0.4, f));
    c = mix(c, hex(0x05030d), smooth(0.50, 0.32, qx) * 0.8);
    c = add(c, [1.0, 0.95, 1.0], stars(x, y, 0.26) * smooth(0.65, 0.35, f));
    let v = ((x / ar - 0.5).powi(2) + (y - 0.5).powi(2)) * 1.1;
    mix(c, [0.0, 0.0, 0.02], v.min(0.7))
}

const VSKY: [[u32; 5]; 4] = [
    [0x0c1436, 0x1b2a66, 0x3b3f8c, 0x6f5ea8, 0x8ad8f0], // pagi
    [0x091b3d, 0x11366a, 0x1d5b92, 0x3d89b5, 0x7dd4e8], // siang
    [0x120d36, 0x2c1b66, 0x5d2e8c, 0x8b42a6, 0x45b8e8], // sore
    [0x050817, 0x0b1230, 0x151e4a, 0x202b66, 0x173a5e], // malam
];

/// Wallpaper hidup khas Velora: aurora prismatik di atas puncak pegunungan & danau cermin.
/// `heat` (0 sampai 1) mengatur terangnya pita aurora, `phase` mengatur warna langit sesuai jam.
fn velora_sky(x: f32, y: f32, ar: f32, heat: f32, phase: usize) -> Rgb {
    let shore = 0.76;
    let water = y > shore;
    let ripple = if water { (noise(x * 16.0, (y - shore) * 180.0) - 0.5) * 0.032 } else { 0.0 };
    let (sx, sy) = if water { (x + ripple, shore - (y - shore) * 1.65) } else { (x, y) };
    let p = phase.min(3);
    let mut c = ramp(&VSKY[p], (sy / shore).powf(1.15));
    let star_k = [0.35, 0.08, 0.55, 1.0][p] * if water { 0.25 } else { 1.0 };
    c = add(c, [0.92, 0.96, 1.0], stars(sx, sy, 0.24) * smooth(0.62, 0.08, sy) * star_k);

    // Pita cahaya aurora yang membesar & makin hidup sesuai `heat`
    let intensity = 0.45 + heat * 0.95;
    for (k, seed, col_a, col_b) in [
        (0.32, 3.1, 0x38f9d7, 0x7c4dff),
        (0.46, 11.4, 0x22d3ee, 0xa855f7),
        (0.24, 21.7, 0x4cc9f0, 0x4338ca),
    ] {
        let wave = (fbm(sx * 1.25 + seed, seed * 0.7, 4) - 0.46) * (0.48 + heat * 0.14);
        let h = k + wave - sy;
        let rays = 0.42 + 0.58 * noise(sx * 28.0 + h * 2.4 + seed, seed);
        let body = smooth(-0.02, 0.025, h) * (-h.max(0.0) * (6.8 - heat * 1.8)).exp();
        c = add(c, mix(hex(col_a), hex(col_b), smooth(0.0, 0.28, h)), body * rays * 0.72 * intensity);
    }

    // Pendar halus di tengah horison
    let glow = (-(((sx / ar - 0.52) * 2.1).powi(2) + ((sy - 0.56) * 3.1).powi(2)).sqrt() * 2.6).exp();
    c = add(c, mix(hex(0x22d3ee), hex(0x8b5cf6), 0.45), glow * (0.22 + 0.30 * heat));

    // Pegunungan berlapis dengan kilau dingin di puncaknya
    let far = ridge(sx, 19.0, 0.76, 0.28, 2.2);
    if sy > far {
        let rim = smooth(0.045, 0.0, sy - far) * (0.45 + 0.35 * heat);
        c = mix(hex(0x0c1733), hex(0x1f3d68), smooth(far, shore, sy));
        c = add(c, hex(0x4be7ff), rim * 0.45);
    }
    let near = ridge(sx, 47.0, 0.81, 0.16, 3.8) - 0.018 * noise(sx * 110.0, 4.0);
    if sy > near {
        c = hex(0x050b1c);
    }
    if water {
        c = mix(c, hex(0x040917), 0.34 + 0.34 * smooth(shore, 1.0, y));
    }
    c
}

/// Prism Glass: bidang kaca berlapis dengan bias cyan-violet-magenta di atas obsidian gelap.
fn prism_glass(x: f32, y: f32, ar: f32) -> Rgb {
    let u = x / ar.max(0.01);
    let mut c = mix(hex(0x070912), hex(0x101528), y);
    // Tiga pita prisma diagonal berbias lembut
    for (angle, shift, col, width) in [
        (0.58f32, 0.28f32, 0x22d3eeu32, 0.26f32),
        (-0.42, 0.56, 0x7c4dff, 0.30),
        (0.32, 0.78, 0xe84393, 0.22),
    ] {
        let d = (u * angle.cos() + y * angle.sin() - shift + 0.08 * fbm(u * 2.4, y * 2.4, 2)).abs();
        let band = (-(d / width).powi(2) * 3.2).exp();
        let edge = smooth(0.06, 0.0, (d - width * 0.42).abs()) * 0.28;
        c = add(c, hex(col), band * 0.34 + edge);
    }
    // Pendar kaca halus di tepi atas
    let sheen = smooth(0.45, 0.0, y) * (0.14 + 0.08 * (u * std::f32::consts::PI).sin().abs());
    add(c, hex(0xa5f3fc), sheen)
}

/// Obsidian Mesh: gradasi mesh modern ala Arc/Zen dengan bola cahaya aurora halus & kedalaman obsidian.
fn obsidian_mesh(x: f32, y: f32, ar: f32) -> Rgb {
    let u = x / ar.max(0.01);
    let warp = 0.12 * fbm(u * 2.2, y * 2.2, 3);
    let mut c = mix(hex(0x080a12), hex(0x0e1324), smooth(0.0, 1.0, y + warp));
    let orbs = [
        (0.20f32, 0.24f32, 0.52f32, 0x22d3eeu32, 0.46f32),
        (0.78, 0.28, 0.58, 0x7c4dff, 0.52),
        (0.54, 0.78, 0.62, 0x3b82f6, 0.36),
        (0.18, 0.82, 0.45, 0xc026d3, 0.26),
    ];
    for (ox, oy, rad, col, strn) in orbs {
        let dx = (u - ox + warp * 0.5) * 1.15;
        let dy = y - oy - warp * 0.4;
        let g = (-(dx * dx + dy * dy) / (rad * rad * 0.45)).exp();
        c = add(c, hex(col), g * strn);
    }
    let ridge = smooth(0.62, 0.92, fbm(u * 3.6, y * 3.6, 3));
    add(c, hex(0xe0f2fe), ridge * 0.06)
}

/// Frosted Dawn: kabut fajar mutiara lembut (teal, lavender, rose) yang tenang & jernih.
fn frosted_dawn(x: f32, y: f32, ar: f32) -> Rgb {
    let u = x / ar.max(0.01);
    let flow = fbm(u * 1.9, y * 1.9, 3);
    let top = mix(hex(0x16243d), hex(0x2d244d), smooth(0.0, 1.0, u + (flow - 0.5) * 0.4));
    let mid = mix(hex(0x1b4d63), hex(0x6b3f73), smooth(0.0, 1.0, u * 0.9 + y * 0.2));
    let low = mix(hex(0x0f1a2d), hex(0x281e38), u);
    let mut c = mix(top, mid, smooth(0.08, 0.62, y));
    c = mix(c, low, smooth(0.62, 1.0, y));
    let glow1 = (-(((u - 0.28) * 1.6).powi(2) + ((y - 0.34) * 2.0).powi(2))).exp();
    let glow2 = (-(((u - 0.74) * 1.5).powi(2) + ((y - 0.58) * 1.9).powi(2))).exp();
    c = add(c, hex(0x67e8f9), glow1 * 0.38);
    c = add(c, hex(0xf472b6), glow2 * 0.30);
    add(c, hex(0xffffff), smooth(0.55, 0.95, flow) * 0.08)
}

/// Lukis adegan ke piksel 0x00RRGGBB, dibagi ke beberapa thread.
/// `heat` dan `phase` dipakai oleh adegan hidup Velora dan Kawah.
pub fn render(scene: usize, heat: f32, phase: usize, w: usize, h: usize) -> Vec<u32> {
    let (w, h) = (w.max(1), h.max(1));
    let Some(len) = w.checked_mul(h) else {
        return Vec::new();
    };
    let f = move |x: f32, y: f32, ar: f32| match scene.min(NAMES.len() - 1) {
        0 => velora_sky(x, y, ar, heat, phase),
        1 => aurora(x, y, ar),
        2 => kawah(x, y, ar, heat, phase),
        3 => batik(x, y, ar),
        4 => samudra(x, y, ar),
        5 => nebula(x, y, ar),
        6 => prism_glass(x, y, ar),
        7 => obsidian_mesh(x, y, ar),
        _ => frosted_dawn(x, y, ar),
    };
    let mut px = vec![0u32; len];
    let (k, ar) = (1.0 / h as f32, w as f32 / h as f32);
    // Untuk thumbnail/area kecil (<= 65k piksel), render langsung di thread saat ini tanpa overhead spawn banyak OS thread.
    if len <= 65_536 {
        for (i, p) in px.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            let c = f(x as f32 * k, y as f32 * k, ar);
            let d = hash(x as i32, y as i32) - 0.5;
            let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5 + d).clamp(0.0, 255.0) as u32;
            *p = b(c[0]) << 16 | b(c[1]) << 8 | b(c[2]);
        }
        return px;
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
    let rows = h.div_ceil(threads);
    std::thread::scope(|s| {
        for (n, part) in px.chunks_mut(rows * w).enumerate() {
            s.spawn(move || {
                for (i, p) in part.iter_mut().enumerate() {
                    let (x, y) = (i % w, n * rows + i / w);
                    let c = f(x as f32 * k, y as f32 * k, ar);
                    let d = hash(x as i32, y as i32) - 0.5; // dither: gradasi tidak bergaris
                    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5 + d).clamp(0.0, 255.0) as u32;
                    *p = b(c[0]) << 16 | b(c[1]) << 8 | b(c[2]);
                }
            });
        }
    });
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semua_adegan_bisa_dilukis() {
        for (i, name) in NAMES.iter().enumerate() {
            for (w, h) in [(1, 1), (64, 40), (7, 300)] {
                let p = render(i, 0.5, 3, w, h);
                assert_eq!(p.len(), w * h);
            }
            let p = render(i, 0.5, 3, 160, 90);
            assert!(p.iter().any(|c| *c != p[0]), "{name} polos");
        }
        assert_eq!(render(0, 0.5, 3, 0, 0).len(), 1);
        assert!(render(0, 0.5, 3, usize::MAX, 2).is_empty());
        // Kawah Hidup: panas dan jam benar-benar mengubah gambar.
        let k = render(0, 0.0, 3, 160, 90);
        assert!(k != render(0, 1.0, 3, 160, 90) && k != render(0, 0.0, phase(12), 160, 90));
    }

    /// Jalankan dengan VELORA_PRATINJAU=folder untuk menyimpan pratinjau BMP.
    #[test]
    fn pratinjau() {
        let Some(dir) = std::env::var_os("VELORA_PRATINJAU") else { return };
        let (w, h) = (960usize, 540usize);
        for (i, name) in NAMES.iter().enumerate() {
            let t = std::time::Instant::now();
            let px = render(i, 0.5, 3, w, h);
            println!("{name}: {:?}", t.elapsed());
            let mut b = b"BM".to_vec();
            b.extend(((54 + w * h * 4) as u32).to_le_bytes());
            b.extend([0; 4]);
            b.extend(54u32.to_le_bytes());
            b.extend(40u32.to_le_bytes());
            b.extend((w as i32).to_le_bytes());
            b.extend((-(h as i32)).to_le_bytes());
            b.extend([1, 0, 32, 0]);
            b.extend([0; 24]);
            px.iter().for_each(|p| b.extend(p.to_le_bytes()));
            std::fs::write(std::path::Path::new(&dir).join(format!("tema{i}.bmp")), b).unwrap();
        }
    }
}
