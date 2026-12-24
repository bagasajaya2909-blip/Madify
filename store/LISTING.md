# Microsoft Store listing

## Before uploading

1. Partner Center > Apps and games > New product > MSIX or PWA app. Reserve the name.
2. Open Product identity and copy these into `store/identity.json`:
   - Package/Identity/Name -> `Name`
   - Package/Identity/Publisher -> `Publisher`
   - Package/Properties/PublisherDisplayName -> `PublisherDisplayName`
   - the reserved name -> `DisplayName`
3. Run `.\build-msix.ps1` and upload `dist\Madify-<version>.msix`.

## Fields

- Category: Utilities & tools
- Privacy policy: https://getmadify.github.io/privacy.html
- Website: https://getmadify.github.io
- Support: https://github.com/bagasajaya2909-blip/Madify/issues
- Price: Free
- Screenshots: `store/screenshots`

## Reason for runFullTrust

Madify is a native Win32 desktop browser written in Rust. It draws its own window, uses WebView2 to display web pages, and saves downloads where the user chooses.

## Short description

A light, warm web browser for Windows, written in Rust.

## Description

Madify is a light web browser with its own fire. The app is under 1 MB, and the volcano on your home page glows with the memory you use.

- Living Crater: a home page volcano that follows memory use and the time of day
- Ember tab: a private tab that closes itself, with its history and cookies, after 5 to 60 minutes
- Fire meter: live memory use, and one click to put other tabs to sleep
- 12 themes, 6 wallpapers, dark mode, and a soft light mode
- Downloads with real speed, time left, pause, and resume
- Encrypted DNS: Google, Cloudflare, Quad9, AdGuard, OpenDNS, CleanBrowsing, or your own server
- Blocking for common third-party ad networks and trackers
- English, Indonesia, Español, and 中文

Web pages are displayed by Microsoft WebView2. Chrome extensions and sync are not available.

## Deskripsi (Indonesia)

Madify adalah browser ringan dengan apinya sendiri. Aplikasinya di bawah 1 MB, dan gunung api di beranda menyala sesuai memori yang kamu pakai.

- Kawah Hidup: gunung api di beranda yang mengikuti memori dan jam
- Tab Bara: tab privat yang menutup sendiri beserta riwayat dan cookie-nya setelah 5 sampai 60 menit
- Meter Api: pemakaian memori langsung, dan satu klik untuk menidurkan tab lain
- 12 tema, 6 wallpaper, mode gelap, dan mode terang yang lembut
- Unduhan dengan kecepatan asli, sisa waktu, jeda, dan lanjutkan
- DNS terenkripsi: Google, Cloudflare, Quad9, AdGuard, OpenDNS, CleanBrowsing, atau server sendiri
- Pemblokiran jaringan iklan dan pelacak pihak ketiga yang umum
- English, Indonesia, Español, dan 中文

Halaman web ditampilkan oleh Microsoft WebView2. Ekstensi Chrome dan sinkronisasi belum tersedia.

## Search terms

browser, web browser, lightweight browser, private browser, rust
