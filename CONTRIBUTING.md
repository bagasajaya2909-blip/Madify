# Contributing to Velora Browser

Thanks for wanting to help. Bug fixes, features, translations, and documentation are all welcome. Velora is licensed under the [MIT license](LICENSE), and by contributing you agree your work is licensed the same way.

Velora is based on the open-source [Madify](https://github.com/madriztra/Madify-Source) browser by madriztra.

## Before you start

For anything larger than a small fix, open an [issue](https://github.com/bagasajaya2909-blip/Madify/issues) first so we can agree on the approach before you spend time on it.

## Making a change

1. Fork this repository and create a branch for your change.
2. Build and test on 64-bit Windows with the MSVC Rust toolchain:
   ```powershell
   .\build.ps1 -Test
   ```
   The tests must pass. See the [README](README.md#build) for build details and the project layout.
3. Keep the change focused, and match the style of the surrounding code.
4. Open a pull request that says what changed and why.

## Translations

Interface text lives in `assets/lang.txt`, one line per string as `id|en|es|zh` (Indonesian, English, Spanish, Chinese). Keep the number of `{}` placeholders the same across all four columns — the tests check this.

## Security

Please do not open a public issue for a security problem. Use [private vulnerability reporting](https://github.com/bagasajaya2909-blip/Madify/security/advisories/new) instead.
