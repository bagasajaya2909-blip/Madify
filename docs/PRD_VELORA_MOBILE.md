# PRD — Velora Browser Mobile (Android)

> **Status:** Ready for Implementation (Agent-Executable Specification)  
> **Versi Dokumen:** 1.0  
> **Basis Referensi:** Velora Browser Desktop `v2.0.7` (berbasis Madify)  
> **Repositori:** `https://github.com/bagasajaya2909-blip/Madify`  
> **Target Platform Utama:** Android 8.0+ (`minSdk = 26`, `targetSdk = 35`) — iOS ditunda ke Fase 2 (di luar cakupan dokumen ini).

---

## 1. Ringkasan Eksekutif & Filosofi Produk

**Velora Browser Mobile** adalah peramban web Android yang **sangat ringan, hemat RAM, hemat baterai, bebas iklan membandel tanpa ekstensi, dan kaya fitur produktivitas** — membawa seluruh keunggulan **Velora Browser Desktop** (Aurora Glass UI, Velora Shield, Velora VPN, Turbo Downloader ala IDM, Tab Bara, Ruang Kerja 0 MB) ke pengalaman satu tangan di smartphone.

### Prinsip Inti (Non-Negotiable)
1. **Ringan & RAM Minimalis:** Tidak mem-fork Chromium (yang menghasilkan APK 150–250 MB). Velora Mobile memakai **Android System WebView** + **Shared Rust Core (`velora-core`)** agar APK tetap ramping (`≤ 12 MB`) dan overhead RAM di luar renderer tetap sangat kecil.
2. **Privasi & Anti-Iklan Bawaan (Zero Extension):** Pemblokiran iklan jaringan, anti-DGA (`wpadmngr`), anti-popunder, anti-In-Page Push, dan pembersih iklan YouTube langsung bekerja sejak hari pertama tanpa perlu ekstensi pihak ketiga.
3. **Ergonomi Satu Tangan (Bottom-First Aurora Glass):** Address bar, tombol tab, menu cepat, dan sheet interaktif diletakkan di bagian bawah layar dengan estetika **Aurora Glass** (Deep Obsidian-Indigo dark mode & Frosted Pearl light mode).
4. **Kompatibel Penuh dengan Velora Desktop:** Format `ProfileBackup` JSON dan Netscape `bookmarks.html` kompatibel 100% dengan Velora Windows sehingga pengguna bisa ekspor/impor bookmark, workspace, allowlist, dan pengaturan antar perangkat.
5. **Atribusi Terbuka:** Tetap mencantumkan label penghargaan `"Velora Browser · Based on Madify"` pada halaman Tentang & onboarding, sesuai komitmen proyek desktop.

---

## 2. Target Metrik Kinerja, Memori & Kualitas

Setiap milestone **wajib** memenuhi anggaran berikut sebelum dinyatakan selesai:

| Metrik | Target Wajib | Cara Ukur |
|---|---|---|
| **Ukuran APK Rilis (`arm64-v8a`)** | **≤ 12 MB** (tanpa biner opsional VPN yang diunduh on-demand) | `assembleRelease` + `apk-analyzer` |
| **Cold Start ke Home Screen** | **< 500 ms** (mid-range Android) | `adb shell am start -W` |
| **RAM Idle (Home, 0 tab web aktif)** | **≤ 45 MB PSS** | `adb shell dumpsys meminfo` |
| **RAM Overhead Native (Kotlin + Rust Core)** | **≤ 60 MB PSS** saat browsing aktif | `dumpsys meminfo` (di luar WebView sandboxed process) |
| **Latensi Cek Velora Shield (`shouldInterceptRequest`)** | **< 50 µs/request** (zero heap alloc di hot path) | Unit benchmark Rust (`velora-core`) |
| **Batas `WebView` Hidup Bersamaan** | **Maks 3 `WebView` aktif** (tab lain dibekukan via `saveState` → 0 MB WebView) | Unit & Instrumentation test `TabPoolManager` |
| **Crash-Free Session Rate** | **≥ 99.5%** (0 panic Rust / 0 unhandled Java/Kotlin exception) | StrictMode + Crash/ANR test |

---

## 3. Arsitektur Teknis & Strategi Code Sharing

### 3.1 Mengapa Android System WebView + Rust Core (`velora-core`)?
- **Android System WebView** memakai engine Chromium yang sudah terpasang & diperbarui otomatis oleh Google Play. Hasilnya: APK sangat kecil, keamanan engine selalu mutakhir, dan konsumsi RAM paling rendah.
- **Rust Core (`velora-core`)** menampung seluruh logika berat, keamanan, dan jaringan yang portabel lintas platform (Windows + Android), diekspos ke Kotlin melalui **UniFFI** (auto-generate Kotlin bindings + `libvelora_core.so` via `cargo-ndk` untuk `arm64-v8a`, `armeabi-v7a`, `x86_64`).
- **UI Layer (Kotlin + Jetpack Compose)** menangani seluruh antarmuka Aurora Glass, gestur sentuh, lifecycle Android, `ForegroundService` untuk Turbo Downloader, dan `androidx.webkit` bridge.

> **Catatan Keterbatasan Ekstensi Chrome (`.crx`):** Android System WebView tidak mendukung ekstensi `.crx` secara native. Oleh karena itu, seluruh fungsi ekstensi esensial (Adblock + Anti-Popunder + YouTube Ad-Skip + Force Dark + Reader Mode + Translate + Direct Media Downloader + Built-in VPN) **dibangun langsung di inti Velora Mobile**. (Dukungan ekstensi `.xpi` via GeckoView dicatat sebagai opsi riset terpisah di masa depan, bukan bagian dari MVP ini.)

### 3.2 Diagram Arsitektur

```
┌─────────────────────────────────────────────────────────────────────────┐
│                     ANDROID APP (Kotlin + Jetpack Compose)              │
│  ┌────────────────────┐  ┌─────────────────────┐  ┌──────────────────┐ │
│  │ Aurora Glass UI    │  │ TabPool & Lifecycle │  │ ForegroundService│ │
│  │ - Bottom Omnibox   │  │ - Max 3 live WebView│  │ - Turbo Download │ │
│  │ - Home Dashboard   │  │ - saveState Freeze  │  │ - Live Notif     │ │
│  │ - Tab Grid & WS    │  │ - Tab Bara Timer    │  │ - VPN Keep-Alive │ │
│  │ - Downloads & VPN  │  │ - Private Mode      │  │                  │ │
│  └─────────┬──────────┘  └──────────┬──────────┘  └────────┬─────────┘ │
│            │                        │                      │           │
│  ┌─────────▼────────────────────────▼──────────────────────▼─────────┐ │
│  │              AndroidX WebKit + WebView Bridge                     │ │
│  │ - shouldInterceptRequest() -> velora_core::shield_should_block()  │ │
│  │ - addDocumentStartJavaScript() -> ADCLEAN + Anti-Popunder JS      │ │
│  │ - ProxyController.setProxyOverride() -> 127.0.0.1:<vpn_port>      │ │
│  │ - onCreateWindow() -> Strict Scheme & Ad-Popup Guard              │ │
│  └──────────────────────────────────┬────────────────────────────────┘ │
└─────────────────────────────────────┼──────────────────────────────────┘
                                      │ UniFFI (JNI / libvelora_core.so)
┌─────────────────────────────────────▼──────────────────────────────────┐
│                  SHARED RUST CORE (`crates/velora-core`)               │
│  ┌───────────────────┐  ┌────────────────────┐  ┌────────────────────┐ │
│  │ shield.rs         │  │ turbo_dl.rs        │  │ vpn_proxy.rs       │ │
│  │ - BLOCKED (bsearch│  │ - Multi-segment    │  │ - Single-thread    │ │
│  │ - Community list  │  │   Range (4/8/16x)  │  │   non-blocking poll│ │
│  │ - DGA wpadmngr    │  │ - Work-stealing    │  │ - HTTP/CONNECT/    │ │
│  │ - Cross-origin ad │  │ - .part + sidecar  │  │   SOCKS5 router    │ │
│  │ - URL tracker     │  │ - Refresh URL      │  │ - Kill-Switch      │ │
│  │   stripper & DoH  │  │ - Speed limiter    │  │ - Split Tunneling  │ │
│  └───────────────────┘  └────────────────────┘  └────────────────────┘ │
│  ┌───────────────────┐  ┌────────────────────┐  ┌────────────────────┐ │
│  │ models.rs         │  │ media.rs           │  │ adclean_js.rs      │ │
│  │ - Settings JSON   │  │ - Direct media     │  │ - Shared ADCLEAN   │ │
│  │ - ProfileBackup   │  │   classifier       │  │   JS payload       │ │
│  │ - Bookmarks HTML  │  │ - Filename/BiDi    │  │ - Reader/Translate │ │
│  │ - Workspaces JSON │  │   sanitizer        │  │   JS scripts       │ │
│  └───────────────────┘  └────────────────────┘  └────────────────────┘ │
└────────────────────────────────────────────────────────────────────────┘
```

### 3.3 Struktur Folder Target (Monorepo)

Agent pelaksana **wajib** menjaga agar build Windows (`cargo build -p velora -p velora-setup`) tetap hijau 100% tanpa regresi saat menambahkan `crates/velora-core` dan `mobile/android/`:

```text
Madify-Source/
├── Cargo.toml                       # Workspace root: ["setup", "crates/velora-core"]
├── src/                             # Velora Desktop (Windows) — bertahap pakai velora-core
├── setup/                           # Velora Desktop Installer
├── docs/
│   └── PRD_VELORA_MOBILE.md         # Dokumen PRD ini
├── crates/
│   └── velora-core/                 # Portable Rust library (Windows + Android via UniFFI)
│       ├── Cargo.toml               # crate-type = ["cdylib", "staticlib", "rlib"]
│       ├── src/
│       │   ├── lib.rs               # UniFFI exports (`uniffi::setup_scaffolding!()`)
│       │   ├── models.rs            # Settings, Bookmark, Visit, Workspace, ProfileBackup
│       │   ├── shield.rs            # Zero-alloc adblock, DGA, rotating script, URL cleaner
│       │   ├── shield_data.rs       # Static sorted BLOCKED & SHIELD_SAFE arrays
│       │   ├── adclean_js.rs        # ADCLEAN, READER_JS, TRANSLATE_JS, MEDIA_SCAN_JS
│       │   ├── media.rs             # classify_media, sanitize_filename, pct_decode
│       │   ├── turbo_dl.rs          # Portable multi-segment HTTP downloader (rustls/ureq/hyper)
│       │   ├── vpn_proxy.rs         # Portable local proxy reactor (mio/poll + Kill-Switch)
│       │   ├── geoip.rs             # Binary-search GeoIP file lookup
│       │   └── bookmark_io.rs       # Netscape HTML & Chromium JSON parser/exporter
│       └── tests/                   # Comprehensive unit & integration tests
└── mobile/
    └── android/                     # Proyek Android Gradle (Kotlin + Jetpack Compose)
        ├── build.gradle.kts
        ├── settings.gradle.kts
        ├── gradle/libs.versions.toml
        └── app/
            ├── build.gradle.kts     # ABI splits, R8/ProGuard, cargo-ndk task
            ├── proguard-rules.pro
            └── src/
                ├── main/
                │   ├── AndroidManifest.xml
                │   ├── java/com/velora/browser/
                │   │   ├── VeloraApp.kt
                │   │   ├── MainActivity.kt
                │   │   ├── core/            # UniFFI generated bindings + RustBridge.kt
                │   │   ├── data/            # AtomicFileStore, KeystorePrefs, Repositories
                │   │   ├── engine/          # VeloraWebView, TabPoolManager, ShieldInterceptor,
                │   │   │                    # PopupGuard, MediaBridge, CustomTabs/IntentHandler
                │   │   ├── download/        # TurboDownloadService (ForegroundService), NotificationMgr
                │   │   ├── vpn/             # VpnController, ProxyOverrideManager, BinaryManager
                │   │   └── ui/
                │   │       ├── theme/       # AuroraGlassTheme (12 accents, Dark/Light tokens)
                │   │       ├── browser/     # BrowserScreen, BottomOmnibox, ProgressBar, FindBar
                │   │       ├── home/        # HomeDashboardScreen (Clock, Speed Dial, Stats Pill)
                │   │       ├── tabs/        # TabGridSheet, WorkspaceBar, TabBaraBadge
                │   │       ├── downloads/   # DownloadsScreen (Segments, Speed, Refresh URL)
                │   │       ├── vpn/         # VpnSheet (Fast/WARP/Tor/Custom, Bypass, Rotate IP)
                │   │       ├── library/     # BookmarksScreen, HistoryScreen (date buckets)
                │   │       └── settings/    # SettingsScreen (Appearance, Privacy, Perf, Backup)
                │   └── res/
                └── test/ & androidTest/
```

---

## 4. Kontrak API `velora-core` (UniFFI Surface)

Agent pelaksana **harus** mendefinisikan kontrak Rust → Kotlin yang bersih, thread-safe, dan bebas panic (`Result<T, VeloraError>`).

```rust
// Ringkasan antarmuka publik UniFFI di crates/velora-core/src/lib.rs

#[derive(uniffi::Enum)]
pub enum ResourceKind {
    Document,
    Script,
    Xhr,
    Fetch,
    Ping,
    Image,
    Stylesheet,
    Media,
    Other,
}

#[derive(uniffi::Record)]
pub struct ShieldDecision {
    pub block: bool,
    pub reason: String, // "builtin" | "community" | "pattern" | "dga" | "rotating_script" | "custom" | ""
}

#[derive(uniffi::Record)]
pub struct MediaCandidate {
    pub url: String,
    pub kind: String,       // "MP4", "WEBM", "MP3", "M4A", dll.
    pub size_bytes: u64,
    pub note: String,
}

#[derive(uniffi::Record)]
pub struct DlSnapshot {
    pub id: String,
    pub url: String,
    pub file_path: String,
    pub status: String,     // "probing" | "running" | "paused" | "done" | "error"
    pub error_msg: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
    pub active_conns: u8,
    pub can_resume: bool,
    pub segment_progress: Vec<f32>, // 0.0..=1.0 per segmen untuk visual bar ala IDM
}

// --- Shield & URL Engine ---
#[uniffi::Object]
pub struct ShieldEngine { /* RwLock<HashSet<Box<str>>> community, custom_block, allowlist */ }
// methods:
// - new(data_dir: String) -> Arc<Self>
// - reload_community_list() -> u32
// - update_community_list() -> Result<u32, VeloraError>   // Peter Lowe + HaGeZi Light, atomic write
// - check_shield_update_available() -> bool
// - set_allowlist(hosts: Vec<String>)
// - set_custom_block(hosts: Vec<String>)
// - should_block(url: String, page_host: String, kind: ResourceKind, adblock_on: bool) -> ShieldDecision
// - is_ad_popup_target(url: String, page_host: String) -> bool
// - adclean_script() -> String
// - reader_script(dark: bool) -> String
// - translate_script(target_lang: String) -> String
// - media_scan_script() -> String

// --- URL & Omnibox Utilities ---
// - resolve_input(raw: String, engine_idx: u8, https_only: bool, strip_tracking: bool) -> String
// - clean_url(url: String, https_only: bool, strip_tracking: bool) -> String
// - eval_math_expr(query: String) -> Option<String>
// - resolve_bang(query: String) -> Option<BangResult>
// - classify_media_response(url: String, content_type: String, content_range: String, content_length: String) -> Option<MediaCandidate>
// - sanitize_download_filename(raw: String) -> String

// --- Turbo Downloader ---
#[uniffi::Object]
pub struct TurboDownloadManager { /* multi-segment Range engine, rustls */ }
// methods:
// - new(data_dir: String) -> Arc<Self>
// - set_speed_limit_kb(kb_per_sec: u64)
// - set_max_active(max_active: u8)
// - start_download(url: String, dest_dir: String, filename_hint: Option<String>, cookie: String, referer: String, conns: u8) -> Result<String, VeloraError>
// - restore_paused(id: String, url: String, file_path: String, total_bytes: u64, conns: u8) -> Result<(), VeloraError>
// - pause(id: String)
// - resume(id: String)
// - cancel(id: String)
// - refresh_url(id: String, new_url: String) -> Result<(), VeloraError>
// - pause_all_and_flush()
// - list_snapshots() -> Vec<DlSnapshot>

// --- Local VPN Proxy Router ---
#[uniffi::Object]
pub struct VpnProxyRouter { /* portable mio/poll single-thread reactor, Kill-Switch, Split Tunnel */ }
// methods:
// - new() -> Result<Arc<Self>, VeloraError>
// - local_port() -> u16
// - set_direct()
// - set_blocked()                                        // Fail-Closed Kill-Switch (HTTP 503)
// - set_upstream_http(host: String, port: u16, auth_b64: Option<String>)
// - set_upstream_socks5(host: String, port: u16, user: Option<String>, pass: Option<String>)
// - set_custom_proxy_uri(raw: String) -> Result<(), VeloraError>
// - set_bypass_hosts(hosts: Vec<String>)
// - close_all_tunnels()
// - probe_exit_ip() -> Option<ExitIpInfo>                // ip, country_code

// --- Profile Backup & Bookmark Interop ---
// - export_bookmarks_html(bookmarks_json: String) -> Result<String, VeloraError>
// - import_bookmarks_any(raw_bytes: Vec<u8>) -> Result<String, VeloraError> // returns JSON Vec<Bookmark>
// - validate_profile_backup(json: String) -> Result<String, VeloraError>
```

---

## 5. Spesifikasi Design System — Aurora Glass Mobile

Velora Mobile mewarisi bahasa visual **Aurora Glass v2.0** persis dari Velora Desktop ([src/app.rs](file:///d:/Coding/RAE/Madify-Source/src/app.rs), [src/ui.rs](file:///d:/Coding/RAE/Madify-Source/src/ui.rs)):

### 5.1 Palet Warna Utama
Semua warna permukaan dicampur ringan (`tint`) dengan warna tema aktif agar konsisten dan tidak pernah kusam abu-abu:

| Token | Mode Gelap (**Deep Obsidian-Indigo**) | Mode Terang (**Frosted Pearl**) |
|---|---|---|
| `page` (Latar belakang utama) | `#090B11` (+5% tint) | `#EDF1F8` (+6% tint) |
| `bar` (Bottom bar / Header) | `#0B0D14` (+8% tint) | `#E8ECF4` (+8% tint) |
| `field` (Kartu / Omnibox pill) | `#131724` (+11% tint) | `#F7F9FD` (+4% tint) |
| `hover` / `pressed` | `#1E2438` (+19% tint) | `#DBE2EF` (+14% tint) |
| `text` (Teks primer) | `#F4F6FB` | `#141824` |
| `dim` (Teks sekunder) | `#959EB4` (+10% tint) | `#59637A` (+10% tint) |
| `border` (1dp specular hairline) | `#24FFFFFF` (14% putih) | `#1F141824` (12% gelap) |

### 5.2 12 Tema Gradasi Aksen (Identik dengan Desktop)
1. **Velora (Default):** `#22D3EE` → `#7C4DFF` (tint `#4F6BFF`)
2. **Api:** `#E02A55` → `#FFA63A` (tint `#7A55B0`)
3. **Ungu:** `#7B3CFF` → `#FF6AC8` (tint `#7B3CFF`)
4. **Laut:** `#2468FF` → `#2EE6D0` (tint `#2468D0`)
5. **Hutan:** `#12996A` → `#B6E34A` (tint `#1A9A62`)
6. **Emas:** `#B4631A` → `#FFDC80` (tint `#B88020`)
7. **Mawar:** `#FF2F74` → `#FFA9A0` (tint `#E03A78`)
8. **Es:** `#1C8FD6` → `#9BE8FF` (tint `#4AA8D8`)
9. **Neon:** `#FF2BD6` → `#22E0FF` (tint `#9A2BE8`)
10. **Senja:** `#F0562A` → `#9A4DFF` (tint `#C84A60`)
11. **Matcha:** `#5A8F3C` → `#D9E8A0` (tint `#7A9A4A`)
12. **Grafit:** `#5A6472` → `#B9C2CF` (tint `#78828F`)

### 5.3 Layout Ergonomis Satu Tangan
- **Bottom Chrome Bar** (default di bawah, opsi pindah ke atas di Pengaturan):
  - Baris kompak `56dp` dengan sudut membulat (`RoundedCornerShape(22.dp)`) + border `1.dp` specular.
  - Isi: `[Ikon Shield/HTTPS]` `[Domain / Omnibox Tap-to-Edit]` `[Pill Media/Download bila ada]` `[Tombol Tab Counter (N)]` `[Menu ⋮]`.
  - **Auto-Hide on Scroll:** Saat halaman web di-scroll ke bawah, bottom bar menyusut mulus (atau berubah menjadi strip tipis) agar viewport konten maksimal; muncul lagi saat scroll ke atas.
  - **Gestur Cepat:**
    - Geser kiri/kanan pada Omnibox = pindah tab sebelumnya/berikutnya.
    - Geser ke atas dari Omnibox = buka Tab Grid + Workspace Switcher.
    - Pull-to-refresh di puncak halaman web.
- **Home Dashboard (`velora://home`):**
  - Latar belakang Aurora Mesh/Prism Glass lembut (opsi gambar sendiri dari galeri).
  - Jam ringkas + sapaan.
  - Kotak pencarian kaca + kalkulator instan (`= 150000 * 1.11`) + Bang shortcuts (`!yt`, `!g`, `!gh`, `!w`).
  - **Speed Dial Grid** (4 kolom bookmark favorit, tahan lama untuk Edit/Hapus/Urutkan).
  - **Live Status Dock** di bagian bawah Home: `[Shield: N iklan diblokir]` · `[VPN: Off / SG]` · `[RAM: XX MB]`.

---

## 6. Spesifikasi Fitur Rinci (Functional Requirements)

### F1 — Core Browser, Tab Pool & Hemat RAM (P0)
- **WebView Pool (Wajib untuk RAM minimalis):**
  - Maksimal **3 instance `WebView`** aktif di memori secara bersamaan (1 tab aktif + hingga 2 tab terakhir yang baru dipakai, atau tab yang sedang memutar audio/media/download).
  - Ketika membuka tab ke-4+, tab latar tertua yang tidak sedang memutar audio/video otomatis:
    1. Mengambil thumbnail kecil (`360px` wide RGB_565, ~200 KB) untuk Tab Grid.
    2. Menyimpan history/scroll via `webView.saveState(bundle)` ke penyimpanan ringan.
    3. Memanggil `webView.stopLoading(); webView.onPause(); webView.destroy()` → **0 MB RAM WebView**.
  - Saat pengguna memilih tab beku tersebut, `WebView` dibuat ulang dan memulihkan state via `restoreState(bundle)` + memuat URL terakhir.
  - Saat aplikasi masuk background (`onStop`), semua `WebView` non-audio dipanggil `onPause()` & `pauseTimers()` (kecuali jika audio latar diizinkan pengguna).
- **Tab Management:**
  - Tab biasa, **Pin Tab** (terkunci di kiri/atas grid, tidak ikut terhapus saat "Tutup semua tab"), **Tab Privat** (tanpa riwayat, cookie terpisah/dihapus saat ditutup), dan **Tab Bara (Burn Tab)** dengan timer hitung mundur (`5 / 10 / 30 / 60 menit`) yang otomatis menutup & menghapus jejak saat habis.
  - **Ruang Kerja (Workspaces):** Pemisah kumpulan tab (`Utama`, `Kerja`, `Belajar`, `Hiburan`, kustom) di bagian atas/bawah Tab Grid. Workspace yang sedang tidak aktif disimpan 100% sebagai JSON (`workspaces.json`, **0 MB RAM**). Memindahkan tab terakhir dari sebuah workspace otomatis membuat tab `velora://home` di workspace asal (tidak pernah menutup aplikasi).
  - **Pull-to-Refresh, Find in Page, Mode Situs Desktop, Mode Baca (Reader Mode), Terjemahkan Halaman (ID/EN), Bagikan Tautan Bersih** (hapus parameter `utm_*`, `fbclid`, `gclid`, `si`).
- **Default Browser & Deep Link Android:**
  - Daftarkan `IntentFilter` untuk `http` dan `https` (`CATEGORY_BROWSABLE`, `CATEGORY_DEFAULT`) agar Velora bisa dijadikan **Browser Default Android**.
  - Tangani skema eksternal (`intent://`, `tel:`, `mailto:`, `whatsapp://`, `tg://`, `gojek://`) dengan konfirmasi aman sebelum meluncurkan aplikasi luar (tolak `intent://` dengan `file://` atau target tidak aman).

### F2 — Velora Shield: Adblock, Anti-Popunder & Privasi (P0)
- **Layer 1 — Network Blocking (`shouldInterceptRequest`):**
  - Panggil `shieldEngine.shouldBlock(url, pageHost, resourceKind, settings.adblock)` pada setiap subresource (`Script`, `Xhr`, `Fetch`, `Ping`, `Image`, `Stylesheet`, `Other`; jangan blokir `Document` utama).
  - Jika `block == true`: kembalikan `WebResourceResponse("text/plain", "utf-8", 403, "Blocked", emptyMap(), ByteArrayInputStream(ByteArray(0)))` dan naikkan counter `blockedCount`.
  - Mendukung:
    - Daftar bawaan `BLOCKED` (binary search, zero-alloc).
    - Daftar komunitas **Velora Shield** (~55.000 domain dari Peter Lowe + HaGeZi Light, diunduh atomik di background, cek update revisi GitHub 1×/12 jam + notifikasi halus bila ada update).
    - Deteksi struktural **DGA `wpadmngr`** (`https://<10-hex>.<10-hex>.<tld>/<32-hex>.js`).
    - Deteksi struktural **skrip iklan domain berputar lintas-origin** (`/<12..24 alfanumerik campuran>/<4..8 digit>`).
    - Daftar `SHIELD_SAFE` (melindungi `t.co`, `x.com`, `youtube.com`, `googlevideo.com`, `accounts.google.com`, `l.facebook.com`, `l.instagram.com`, `bit.ly`, `s.id`, dll. agar tidak pernah terblokir).
    - Per-site Allowlist ("Matikan Shield di situs ini") dan Filter Blokir Kustom.
- **Layer 2 — Popup & Redirect Guard (`onCreateWindow` & `shouldOverrideUrlLoading`):**
  - Aktifkan `settings.setSupportMultipleWindows(true)` agar semua `window.open` / `target="_blank"` melewati `onCreateWindow`.
  - Blokir otomatis jika `!isUserGesture`, atau URL mengarah ke domain iklan (`is_ad_popup_target`), atau pop-tab `about:blank` tak wajar.
  - **Validasi Skema Wajib:** Tolak pembukaan skema internal `velora://`, `file://`, `content://`, `javascript:` dari halaman web tak tepercaya.
- **Layer 3 — DOM & Script Cleaner (`ADCLEAN`):**
  - Injeksi `shieldEngine.adcleanScript()` sejak awal dokumen melalui `WebViewCompat.addDocumentStartJavaScript` (fallback `onPageStarted` untuk WebView lama).
  - Fitur penuh dari desktop v2.0.7:
    - YouTube & Spotify ad scrub (`ytInitialPlayerResponse`, `JSON.parse`, `Response.prototype.json`, `fetch`, skip otomatis, hapus modal anti-adblock).
    - Capture-phase Anti-Popunder Click Guard (`pointerdown` + `click`, blokir jebakan `<a style="position:fixed;inset:0">` transparan, blokir `window.open` / detached `<a>.click()` / `<form target="_blank">.submit()` pembajak klik).
    - Blokir penyisipan dinamis `<script data-admpid>` & DGA di `Node.prototype.appendChild` / `insertBefore`.
    - Sapu bersih In-Page Push (`Messages / Reply | Like | View`), Fake Alert (`CANCEL / OK` termasuk backdrop layar penuh), kotak video iklan outstream pojok (`Advertisement / View more`), dan Shadow DOM iklan.
    - Fungsi `__mad_ad_stop()` merestorasi seluruh prototype & listener saat pengguna mematikan Shield.
- **Privasi Tambahan:**
  - **HTTPS-Only** (otomatis upgrade `http://` → `https://` kecuali `localhost`/LAN).
  - **Strip URL Trackers** (`utm_*`, `fbclid`, `gclid`, `igshid`, `si`, dll.).
  - **Force Dark Per Situs** (`WebSettingsCompat.setAlgorithmicDarkeningAllowed` + CSS dark fallback).
  - **Kelola Izin Situs** (Kamera, Mikrofon, Lokasi, Media DRM) per host dengan dialog persetujuan Aurora Glass.
  - **Hapus Data Situs Ini** (hapus cookie & WebStorage hanya untuk domain aktif).

### F3 — Turbo Downloader ala IDM & Deteksi Media Langsung (P1)
- **Mesin Unduhan Multi-Segmen (`velora-core::turbo_dl`):**
  - Mendukung `4 / 8 / 16` koneksi paralel via HTTP `Range: bytes=start-end` dengan *work-stealing* (segmen yang selesai otomatis membelah sisa segmen aktif terbesar).
  - Fallback mulus ke single-stream jika server tidak mendukung `206 Partial Content`, dengan validasi panjang akhir (`offset >= expected_total`) dan `set_len(0)` pada retry agar **tidak pernah menghasilkan berkas korup berisi nol byte**.
  - **Resume Lintas Restart & Refresh Download Address:** Menyimpan `.part` dan sidecar JSON `.part.tmp` secara atomik; jika tautan unduhan kedaluwarsa (403/410), pengguna bisa menempel **Tautan Baru** dan melanjutkan tepat dari byte terakhir setelah verifikasi ukuran & Range cocok.
  - **Batas Kecepatan & Antrean:** Limit bandwidth (`Tanpa batas`, `512 KB/s`, `1 MB/s`, `2 MB/s`, `5 MB/s`) + batas unduhan simultan (`1..=4`, sisanya otomatis antre).
  - **Auto-Sort Folder:** Opsi merapikan hasil unduhan ke `Downloads/Velora/{Video, Audio, Dokumen, Arsip, Aplikasi, Gambar}` melalui Android `MediaStore` API (Android 10+ scoped storage tanpa butuh izin `MANAGE_EXTERNAL_STORAGE`).
- **Layanan Latar (`TurboDownloadService`):**
  - Berjalan sebagai Android `ForegroundService` (`foregroundServiceType="dataSync"`) selama ada unduhan aktif, berhenti otomatis (`stopSelf()`) begitu semua unduhan selesai/dijeda (**0 MB RAM saat menganggur**).
  - Notifikasi progres real-time: nama berkas, persentase, kecepatan (`MB/s`), sisa waktu (ETA), tombol **Jeda / Lanjut / Batal**.
  - Halaman Unduhan menampilkan **visual progress bar per segmen** ala IDM.
- **Deteksi Media Langsung (Direct Media Sniffer):**
  - Deteksi file video/audio langsung (`.mp4`, `.webm`, `.mkv`, `.mp3`, `.m4a`, non-DRM) dari respons jaringan + pemindaian DOM `<video>`/`<audio>`.
  - Menampilkan pil mengambang **"Unduh Media (N)"** di atas bottom bar; 1 ketuk untuk melihat daftar media & mengunduh via Turbo Downloader lengkap dengan `Cookie` (`CookieManager.getInstance().getCookie(url)`) dan `Referer` asli.

### F4 — Velora VPN Bawaan (Dalam Browser, Tanpa Akun) (P1/P2)
- **Mekanisme Routing Android:**
  - `velora-core::vpn_proxy` menjalankan **router proxy lokal Rust** di `127.0.0.1:<port>` (single-thread non-blocking `mio`/`poll`, 24 handshake worker, antrean 128, maks 1024 tunnel, pemadatan buffer backpressure, IPv4-first connect deadline, `Connection: close` untuk plain-HTTP, blokir self-proxy loop).
  - Android menyambungkan WebView ke router lokal via `ProxyController.getInstance().setProxyOverride(ProxyConfig.Builder().addProxyRule("http://127.0.0.1:$port").addBypassRule("localhost").addBypassRule("127.0.0.1").build(), ...)` — **tanpa memerlukan izin sistem Android VPN** dan dapat ON/OFF atau ganti negara secara live tanpa restart browser!
- **Profil VPN:**
  - **Custom Proxy (`http://` / `socks5://` dengan opsional `user:pass`):** Wajib langsung tersedia di P1. Kredensial disimpan terenkripsi menggunakan **Android Keystore (`EncryptedSharedPreferences`)** — dilarang keras menulis kredensial teks polos. Tolak skema `https://` sampai TLS-to-proxy didukung.
  - **Mode Cepat (`fast:AS` SG / `fast:EU` NL / `fast:AM` US), Cloudflare WARP (`warp`), dan Privasi Tor (`tor:<cc>`):** Di P2, biner/library ARM64 diunduh on-demand dengan **pinning SHA-256 wajib** (seperti desktop `vpn.rs`) atau dikemas sebagai dynamic feature module, disertai **Watchdog + Fail-Closed Kill-Switch (`Route::Blocked` → HTTP 503)** bila proses helper mati mendadak.
  - **Split Tunneling (Bypass per situs):** Pengguna bisa mengecualikan domain tertentu (mis. m-banking lokal `bca.co.id`, `mandiri.co.id`) agar langsung keluar tanpa VPN.
  - **Cek IP & Putar IP:** Menampilkan IP keluar & kode negara (`cloudflare.com/cdn-cgi/trace` + binary-search GeoIP).

### F5 — Interop Profil & Sinkronisasi Manual dengan Velora Desktop (P1)
- **Ekspor/Impor Profil JSON (`ProfileBackup` v1):**
  - Menggunakan skema persis sama dengan [src/store.rs](file:///d:/Coding/RAE/Madify-Source/src/store.rs) (`version`, `settings`, `bookmarks`, `workspaces`, `allowlist`, `custom_block`, `perms`, `dark_sites`, `zooms`) menggunakan Android SAF (`ACTION_CREATE_DOCUMENT` / `ACTION_OPEN_DOCUMENT`).
  - Field khusus Windows yang tidak relevan di Android (mis. `side_tabs`, `gpu_mode`, `proc_limit`) tetap dipertahankan lewat `#[serde(default)]` agar round-trip Desktop ↔ Mobile tidak menghilangkan data.
- **Ekspor/Impor Bookmark HTML:** Mendukung format standar Netscape `bookmarks.html` (bisa impor dari Chrome/Brave/Edge/Firefox/Velora Desktop).

---

## 7. Invarian Keamanan & Reliabilitas (Wajib Dipenuhi)

Semua pelajaran dari audit keamanan Velora Desktop v2.0.7 **wajib** diterapkan sejak baris kode pertama di Velora Mobile:

1. **Zero Panic di Rust FFI:** Tidak boleh ada `unwrap()`, `expect()`, atau slicing `&str[a..b]` pada input eksternal (URL, header HTTP, nama berkas, JSON). Semua batas byte UTF-8 (termasuk `pct_decode`) wajib aman; `panic = "abort"` hanya untuk bug fatal yang mustahil.
2. **Validasi Skema & Intent:**
   - `onCreateWindow`, `shouldOverrideUrlLoading`, dan `MainActivity` `Intent` hanya mengizinkan `http://` dan `https://` untuk dimuat ke WebView (tolak `file://`, `content://`, `velora://`, `javascript:` dari sumber luar).
   - Nonaktifkan `allowFileAccess`, `allowFileAccessFromFileURLs`, `allowUniversalAccessFromFileURLs`, dan `allowContentAccess` pada WebView.
3. **Anti-Spoofing & Sanitasi Berkas Unduhan:**
   - Buang karakter kontrol (`< 0x20`, `0x7F`), separator path (`/`, `\`), karakter terlarang, serta Unicode BiDi/RTLO (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E`, `U+200F`).
   - Tolak karakter kontrol (`\r`, `\n`, `\0`) pada URL path/query dan HTTP header.
   - Hapus `Cookie` dan `Referer` saat redirect lintas host di Turbo Downloader; tolak downgrade `HTTPS → HTTP`.
4. **Penyimpanan Atomik & Terenkripsi:**
   - Semua penulisan JSON (`settings`, `bookmarks`, `history`, `workspaces`, `shield_hosts.txt`) wajib memakai file temp unik (`<name>.<pid>.<seq>.tmp`) + `fsync` + atomic rename.
   - Semua kredensial proxy & data sensitif disimpan dengan Android Keystore (`AES-256-GCM`).
5. **Privasi Tab Privat & Tab Bara:**
   - Aktifkan `FLAG_SECURE` saat berada di Tab Privat / Tab Bara (opsional toggle, default ON) agar tidak bocor ke Android Recents thumbnail.
   - Jangan pernah menulis riwayat, saran omnibox, atau cache favicon dari Tab Privat / Tab Bara ke disk.
   - Screenshot/berbagi gambar diproses di memori (`Bitmap`), tidak meninggalkan file sementara di storage publik.
6. **Keamanan Unduhan Eksternal & Supply Chain:**
   - Semua unduhan filter/engine wajib HTTPS-only dengan batas ukuran maksimal (`max_bytes`) dan verifikasi SHA-256 streaming (buffer 64 KB, tidak memuat file besar ke RAM).

---

## 8. Rencana Eksekusi Bertahap (Roadmap untuk Agent Pelaksana)

Agent pelaksana harus mengerjakan secara berurutan dari Fase 0 ke Fase 4, memastikan setiap fase lulus build & test sebelum lanjut ke fase berikutnya:

### Fase 0 — Ekstraksi `velora-core` & Pondasi Build (Estimasi: 1–2 sesi)
- [ ] Tambahkan crate `crates/velora-core` ke workspace [Cargo.toml](file:///d:/Coding/RAE/Madify-Source/Cargo.toml) tanpa merusak build Windows (`velora` & `velora-setup`).
- [ ] Pindahkan logika portabel (`models`, `shield`, `shield_data`, `adclean_js`, `media`, `geoip`, `bookmark_io`) ke `velora-core` dan buat unit test komprehensif (termasuk semua regression test dari v2.0.6–v2.0.7).
- [ ] Siapkan UniFFI scaffolding (`uniffi = "0.28"` atau versi stabil terbaru) + skrip generate Kotlin bindings.
- [ ] Siapkan proyek Gradle `mobile/android/` (Kotlin 2.x, Compose BOM, AndroidX WebKit, Navigation, Coroutines, Security-Crypto).
- **Gate Lulus Fase 0:** `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, dan `./gradlew :app:assembleDebug` berhasil.

### Fase 1 — MVP Velora Mobile (Core Browser + Aurora Glass + Velora Shield)
- [ ] Implementasikan `AuroraGlassTheme` (Dark Obsidian-Indigo, Light Frosted Pearl, 12 tema aksen, komponen GlassCard / SpecularBorder / PillButton).
- [ ] Bangun `TabPoolManager` (maks 3 `WebView` hidup, `saveState` freeze/restore, thumbnail capture `RGB_565`, Pin Tab, Private Tab, Tab Bara timer).
- [ ] Bangun `BrowserScreen` (Bottom Omnibox, swipe switch tab, auto-hide scroll, progress bar gradasi, Pull-to-Refresh, Find in Page, Desktop Site, Reader Mode, Translate).
- [ ] Bangun `HomeDashboardScreen` (Aurora background, Jam, Omnibox + kalkulator/bang, Speed Dial bookmarks, Live Stats Dock).
- [ ] Bangun `TabGridSheet` + **Workspaces** (simpan JSON 0 MB saat non-aktif, pindah tab antar workspace aman).
- [ ] Integrasikan **Velora Shield penuh**: `shouldInterceptRequest` → `velora-core::ShieldEngine`, `addDocumentStartJavaScript(ADCLEAN)`, `onCreateWindow` popup guard, per-site allowlist, custom block, auto-update filter komunitas + notifikasi.
- [ ] Bangun halaman **Bookmarks**, **History** (dikelompokkan per tanggal `Hari ini / Kemarin / Minggu ini / Lebih lama`), dan **Settings**.
- **Gate Lulus Fase 1:** Buka `youtube.com`, `twgd.online`, `x.com`, dan `console.cloud.google.com` di emulator/HP → iklan & popunder terblokir, tautan `t.co` lancar, pindah 10 tab tidak blank putih dan RAM tetap di bawah target.

### Fase 2 — Turbo Downloader ala IDM, Direct Media & Desktop Interop
- [ ] Implementasikan `velora-core::turbo_dl` menggunakan HTTP client portabel (`ureq` / `reqwest` + `rustls`, tanpa dependensi WinHTTP) dengan multi-segment Range (4/8/16x), work-stealing, `.part` + `.part.tmp` sidecar, `refresh_url`, speed limiter, dan queue manager.
- [ ] Bangun `TurboDownloadService` (Android `ForegroundService` + live notification Jeda/Lanjut/Batal + MediaStore export ke `Downloads/Velora/`).
- [ ] Bangun `DownloadsScreen` dengan bar progres per-segmen ala IDM & dialog **Ganti Tautan (Refresh URL)**.
- [ ] Implementasikan **Deteksi Media Langsung** (response sniffing + DOM `<video>`/`<audio>` scan → pil "Unduh Media (N)" → kirim ke Turbo Downloader beserta cookie & referer).
- [ ] Implementasikan Ekspor/Impor `ProfileBackup` JSON (kompatibel 100% dengan Velora Windows) & Netscape `bookmarks.html`.
- **Gate Lulus Fase 2:** Unit test Rust multi-segment download + pause/resume + refresh URL lulus; unduh berkas >50 MB di Android dengan layar mati tetap selesai utuh (SHA-256 cocok).

### Fase 3 — Velora VPN Bawaan (Local Proxy Reactor)
- [ ] Implementasikan `velora-core::vpn_proxy` portabel (non-blocking `mio` / `poll` reactor lintas OS, pemadatan buffer backpressure, IPv4-first connect deadline, 24 handshake workers, Kill-Switch `Route::Blocked`, Split Tunneling bypass, `Connection: close` plain-HTTP rewrite, anti self-proxy loop).
- [ ] Integrasikan `ProxyController.setProxyOverride()` di Android WebView untuk mode Custom Proxy (`http://` / `socks5://`) dengan penyimpanan terenkripsi Android Keystore.
- [ ] Tambahkan profil **Fast VPN / WARP / Tor** untuk Android ARM64 dengan verifikasi SHA-256, Watchdog Kill-Switch, Cek IP keluar, dan tombol Putar IP.
- [ ] Bangun `VpnSheet` Aurora Glass (ON/OFF 1 ketuk, pilih server/negara, daftar Bypass situs, status Kill-Switch).
- **Gate Lulus Fase 3:** Test lokal proxy live-switch + Kill-Switch 503 lulus di Rust; uji di HP lewat `ip8.com` / `cloudflare.com/cdn-cgi/trace` menunjukkan IP keluar berubah sesuai profil VPN dan situs di daftar bypass tetap memakai IP asli.

### Fase 4 — Audit Performa, Keamanan, CI & Rilis APK
- [ ] Audit ukuran APK (`arm64-v8a` release dengan R8 minify + shrinkResources) → wajib `≤ 12 MB`.
- [ ] Audit RAM (`dumpsys meminfo`) pada skenario: idle Home, 1 tab YouTube, 10 tab campuran (3 live + 7 frozen).
- [ ] Audit keamanan penuh terhadap seluruh checklist Bagian 7 (StrictMode, Intent fuzzing, BiDi filename, scheme injection, Keystore).
- [ ] Tambahkan workflow GitHub Actions (`.github/workflows/android-ci.yml`) untuk `cargo test`, `cargo ndk`, dan `./gradlew testDebugUnitTest assembleRelease`.

---

## 9. Daftar Perintah Verifikasi Standar (Definition of Done)

Agent pelaksana **wajib** menjalankan dan melaporkan hasil nyata dari seluruh pemeriksaan berikut sebelum menyelesaikan pekerjaan:

```bash
# 1. Rust workspace (Windows Desktop + velora-core)
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 2. Cross-compile native library Android (butuh Android NDK + cargo-ndk)
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -o mobile/android/app/src/main/jniLibs build --release -p velora-core

# 3. Android unit test, lint, dan build APK
cd mobile/android
./gradlew testDebugUnitTest lintDebug assembleRelease
```

### Matriks Pengujian Manual Wajib (Emulator / Perangkat Fisik)
1. **Navigasi & Tab Pool:** Buka 8 tab berbeda, cek hanya ≤3 WebView aktif, pindah kembali ke tab ke-1 → halaman pulih normal (tidak blank putih).
2. **Adblock & Anti-Popunder:** Buka situs streaming penuh iklan popunder (seperti `twgd.online`) & `youtube.com` → iklan video, pop-under klik, fake alert `CANCEL/OK`, dan In-Page Push terblokir.
3. **Link Eksternal:** Klik tautan `t.co` di X.com dan klik tautan dari WhatsApp/Telegram → terbuka langsung di Velora tanpa diblokir atau macet.
4. **Turbo Downloader:** Unduh file besar → Pause → tutup paksa aplikasi → buka lagi → Resume → berkas selesai dan checksum valid; uji juga fitur **Refresh URL** saat tautan kedaluwarsa.
5. **Velora VPN:** Aktifkan VPN → cek `cloudflare.com/cdn-cgi/trace` → IP berubah; tambahkan domain ke Bypass → domain tersebut keluar langsung; simulasikan putus → Kill-Switch menahan trafik dengan 503.
6. **Desktop Interop:** Ekspor `ProfileBackup` dari Velora Windows → impor di Velora Android → seluruh bookmark, workspace, dan allowlist muncul utuh.
