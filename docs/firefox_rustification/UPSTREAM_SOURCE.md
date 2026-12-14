# Upstream Source Provenance

> Canonical port tree: applications repository (`applications/firefox/`, docs mirror there). Gecko build frozen at the FreeType wall (patch 0031 applied, unverified); see `AI_RESUME.md`. Paths below predate the repository separation.

- **Product Version:** Firefox `162.0` (`browser/config/version.txt`, `browser/config/version_display.txt`)
- **Official Source Archive:** `https://archive.mozilla.org/pub/firefox/releases/162.0/source/firefox-162.0.source.tar.xz`
- **Archive Size:** `822,339,352` bytes
- **Archive SHA-512:** `e4bc89859a07531fedfd84ce627656fc37fd3ad919d4344fd6770afcfb0303e9533a6ae986f4b8b8bc6954a0ce7a326a8638bee6fb2f8e026559ac967cea4e1d` (matches `https://archive.mozilla.org/pub/firefox/releases/162.0/SHA512SUMS`)
- **Archive SHA-256:** `a153aa09209517df35a7adf2c74a2b91d10f0a7f39603387e6cd926c3074d635`
- **Archive Published:** `2026-12-08` (per `Last-Modified` on `archive.mozilla.org`)
- **Working Tree:** `gecko-src/firefox/` (git-ignored, ~4.9 GiB extracted)
- **Compatibility Path:** `To be Ported Natively/firefox` is a symlink to `gecko-src/firefox`; the real directory has no spaces because `mach` rejects space-containing checkout paths.
- **Verified Subsystems Present:** `browser/`, `dom/`, `gfx/`, `js/`, `layout/`, `netwerk/`, `parser/`, `security/`, `servo/`, `third_party/rust/`, `toolkit/`.

## Verification Commands

```sh
curl -sL https://archive.mozilla.org/pub/firefox/releases/162.0/SHA512SUMS \
  | grep 'source/firefox-162.0.source.tar.xz'
sha512sum firefox-162.0.source.tar.xz
sha256sum firefox-162.0.source.tar.xz
```

The Firefox 135.0 archive and extraction were deleted when the target was raised to 162.0.
