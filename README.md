<p align="center"><img src="assets/icon.png" width="112" alt="Velora Browser icon"></p>

<h1 align="center">Velora Browser</h1>

<p align="center"><b>Fast, ultra-lightweight web browser for Windows 10 and 11, written in Rust.</b></p>

<p align="center">
  <i>Based on the open-source <a href="https://github.com/madriztra/Madify-Source">Madify</a> browser by <a href="https://github.com/madriztra">madriztra</a> (MIT License).</i>
</p>

**Velora Browser** is a free, ultra-lightweight native Windows web browser (~1.7 MB). The entire shell — window, tabs, vertical tabs, workspaces, split view, command palette, menus, settings, live aurora home page, Turbo IDM-style downloader, and Chrome extension manager — is written in native Rust + Win32/GDI+, paired with Microsoft WebView2 (Chromium) tuned for minimal RAM usage.

## Highlights

- **Ultra RAM Saver**: Renderer process limiter (`--renderer-process-limit`), Adaptive Auto-GPU trimming (full GPU for video/3D/Canva/Figma, automatic GPU RAM trimming on text pages), zero-reload Tab Sleep (`TrySuspend` + EcoQoS) including Pinned Tabs, Smart Heavy-Tab Discard, RAM cache SSD-saver mode, and 0 MB inactive Workspaces.
- **Built-in Turbo Downloader (IDM-style)**: Multi-segment parallel downloads, live speed limiter, download queue, auto-sort folders, direct media sniffing, and 1-click YouTube/social HD/MP3 downloads via `yt-dlp` + `FFmpeg`.
- **Privacy & Control**: Built-in ad/tracker blocker + custom domain blocklist, automatic URL tracker stripper, HTTPS-Only mode, encrypted DNS (DoH), per-site permissions & Force Dark mode, Ember auto-burning private tabs.
- **Chrome Web Store Extensions**: Install `.crx` extensions directly with verified signatures and isolated extension popups.
- **Velora Aurora Identity**: Custom winged-V vector mark, Aurora Cyan–Violet theme, and live procedural Aurora wallpaper that reacts to memory usage and time of day.

## Build

You need [Rust](https://rustup.rs/) with the MSVC toolchain on 64-bit Windows.

```powershell
.\build.ps1 -Test
```

This runs the unit tests and writes `Velora.exe` and `Velora-Setup.exe` to `dist\`. Drop `-Test` to skip tests. To Authenticode-sign the release, set `VELORA_SIGN_PFX` (and `VELORA_SIGN_PASSWORD` if needed) or `VELORA_SIGN_THUMBPRINT` before running the script. To build only the browser binary:

```powershell
cargo build --release -p velora
```

## Project layout

| Path | What it is |
| --- | --- |
| `src/` | Browser shell: window, tabs, workspaces, UI, settings, home page, Turbo downloader, extensions |
| `src/engine.rs` | WebView2 integration, RAM/GPU tuning, adblock, media sniffer, page translation |
| `src/crx.rs`, `src/ext.rs` | Chrome Web Store extensions (CRX3 download, verification, management) |
| `src/idm.rs` | Multi-segment Turbo downloader & `yt-dlp` / `FFmpeg` integration |
| `src/google.rs` | Optional Google sign-in (OAuth) |
| `setup/` | Self-drawn native installer & uninstaller (`Velora-Setup.exe`) |
| `assets/` | Icon generator (`make-icon.ps1`), icons, and `lang.txt` (ID / EN / ES / ZH) |
| `build.ps1` | Builds `Velora.exe` and `Velora-Setup.exe` into `dist\` |

Interface strings are keyed in Indonesian in the code and translated in `assets/lang.txt` as `id|en|es|zh`.

## Credits & Attribution

Velora Browser is built upon and respectfully credits the original **[Madify](https://github.com/madriztra/Madify-Source)** project created by **[madriztra](https://github.com/madriztra)**, released under the MIT License. All original copyright notices and MIT license terms are preserved in [LICENSE](LICENSE).

## License

[MIT](LICENSE) — Original work © 2026 madriztra (Madify); Velora Browser modifications & branding © 2026 Velora Browser contributors.

Velora Browser renders web pages using Microsoft WebView2, which is provided by Microsoft under its own terms.
