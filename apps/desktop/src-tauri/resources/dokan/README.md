# Bundled Dokan2 driver

The Windows installer bundles the official Dokany driver installer so users can
enable virtual drive mounting without a separate download:

- Package: `Dokan_x64.msi`
- Version: Dokany `v2.3.1.1000`
- Source: <https://github.com/dokan-dev/dokany/releases/tag/v2.3.1.1000>
- SHA-256: `69ff8cb37bfec3a75921c85ffd1c6370b50a9ec4ecef2cf3a009d488dcbf5465`
- License: LGPL-3.0 (`license.lgpl.txt`, MIT parts in `license.mit.txt`)

`Dokan_x64.msi` is **not committed** to git (see root `.gitignore`). Fetch and
verify it before building the Windows installer:

```powershell
pwsh scripts/prepare-dokan.ps1
```

When bumping the Dokan version, update this file's version/SHA-256, the
constants in `scripts/prepare-dokan.ps1` and
`apps/desktop/src-tauri/src/dokan.rs`, plus the documentation, then re-run the
Windows mount smoke test.
