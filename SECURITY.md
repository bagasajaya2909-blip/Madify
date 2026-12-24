# Security

Velora Browser is a Windows desktop browser based on Madify.

## Reporting

Please do not open a public issue for a security problem. Use [private vulnerability reporting](https://github.com/bagasajaya2909-blip/Madify/security/advisories/new).

## Release integrity

Production `Velora.exe` and `Velora-Setup.exe` should be Authenticode-signed. Auto-update requires a matching SHA-256 digest from the GitHub release, and if the running browser is signed, the installer must also pass WinVerifyTrust.

VPN helper binaries (opera-proxy, usque, Tor Expert Bundle) are pinned by URL and SHA-256 in `src/vpn.rs`. Bump those pins when upgrading the helpers.

## Local overrides

- `google.json` beside `Velora.exe` is used only when no client ID is embedded at build time. A `google.json` in the profile folder is ignored.
- `VELORA_DATA` or a portable `data\` folder changes the profile directory; Velora shows a warning when that happens.
