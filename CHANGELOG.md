# Changelog

All notable changes to FileBox are documented here. Format follows Keep a Changelog; versions use semantic versioning.

## [0.3.0] - 2026-12-31

### Added

- **Trust this machine** setting (Settings → 信任本机): when enabled, vault unlock passwords are stored in the local credential store (Windows Credential Manager service `filebox.vault`; fallback `<data>/vault_secrets.json`, 0600, on Unix/test homes) whenever a vault is created, imported or unlocked — including the unlock dialog's "remember password" checkbox, which now persists. On daemon startup (Windows login autostart via the tray shell, Linux systemd) matching vaults are unlocked automatically and remounted at their last successful mount point; startup work runs in the background and failures are logged per vault. Turning the setting off clears all stored vault passwords, removing a vault deletes its secret, and changing a password updates or drops the stored secret. Added `trust_this_machine` to `config.get`/`config.update` (and `/api/config`), Settings UI toggle with bilingual hint text, daemon restart/auto-unlock tests and frontend coverage.

### Changed

- Local VFS change events now use a 20-second debounce (was 3 seconds) before triggering an automatic sync run; continued edits restart the window so files are uploaded after changes settle instead of on every modification.

## [0.2.0] - 2026-12-23

### Added

- **Security (0.2.0)**: file ciphertext format **v2** (`FBX2`) binds `chunk_index` into the AES-256-GCM nonce (`file_id[0..4] || chunk_index || fresh random u32 seq`), eliminating cross-chunk nonce collisions for large files; legacy `FBX1` files remain readable and are transparently re-encrypted/upgraded to v2 under a fresh `file_id` on their first write. New golden vectors in `fixtures/format_vectors/v2.json` plus v1 compatibility tests.
- **Security (0.2.0)**: new vault passwords and recovery passphrases require 8–1024 characters (legacy short passwords still unlock existing vaults); Argon2id KDF limits tightened to `m <= 1 GiB, t <= 16, p <= 16` in core and advanced UI; sync account credentials on Windows now use the OS Credential Manager (`filebox.sync`) with automatic migration from `credentials.json` (fallback file retained for Unix/test homes); stronger high-risk warning/double confirmation for unprotected `.fbkey` exports.
- Sync reliability and quota controls: reusable **sync accounts** shared by multiple targets (per-target root/direction/interval/quota/exclude/delete options remain independent; legacy inline target configs and credentials migrate automatically); stronger exponential retry for transfers plus automatic worker backoff retry of failed rounds with persisted failed/deferred operations in `pending_ops`; configurable daily upload quota per target (MB/GB, 0 unlimited) persisted per UTC day with deferred uploads resumed after midnight and shown in the Sync tab.
- Sync targets now support **WebDAV, FTP and SFTP** (OpenList backend removed) with per-target **sync direction**: bidirectional, upload-only (local → cloud) or download-only (cloud → local). One-way modes include opt-in deletion flags (`delete_remote_missing_local`, `delete_local_missing_remote`), both off by default to preserve unmatched files.
- Vault usage: `vault.usage` / `GET /api/vaults/{id}/usage` reports encrypted storage bytes and file count; shown on the vault list and overview tab.
- Tray menu follows the UI language (default Chinese, updates immediately when language changes in Settings); tray Quit now unmounts all active mounts and shuts down the daemon before exiting.
- `vault.usage` fake/HTTP/RPC test coverage and sync direction planning tests.
- Mount point selection defaults to a dropdown of available drive letters (Windows) / managed mount directory (Unix) via `mount.candidates`; the last successfully mounted path is saved per vault (`vaults.json` `last_mount_point`) and preselected next time. Busy mount points still report `MOUNT_POINT_BUSY` for the user to choose another option.
- Windows installer now bundles the official Dokan2 driver (Dokany v2.3.1.1000 x64 MSI + LGPL/MIT license texts, pinned and SHA256-verified at build time via `scripts/prepare-dokan.ps1`); setup offers to install it with a UAC prompt, and the Mount tab / mount dialog provide an in-app "Install Dokan2 driver" button with integrity verification and reboot hints.
- `fileboxd.exe` now delay-loads `dokan2.dll` (`/DELAYLOAD`), so the daemon starts and vaults/Web UI/sync work on machines where Dokan2 is not installed yet.

### Changed

- Windows installer explicitly uses WebView2 `downloadBootstrapper` (runtime is not embedded; installer stays small, Windows 10/11 usually already has WebView2) and bundles the MSVC runtime DLLs (`bundleVCRuntime`) so a clean Windows install does not need the VC++ Redistributable.
- Security tab redesigned into a single compact action list (change password, export recovery key, lock, remove) with dialogs instead of stacked inline forms.
- Mount buttons are hidden on vault cards/header/overview/mount tab when the vault already has an active mount.
- Recovery key export default filename and server-side default export path now use `<vault_id>.fbkey`.

### Fixed

- Sync skips and prunes orphan empty ciphertext directories lacking `.filebox-dir` on both local and remote sides (warning logged), so a stray/undecodable folder is never uploaded, indexed, or recreated on another host; stale entries are removed when rewriting the remote index. Combined with mount-side entry validation, a corrupt folder no longer blocks the virtual disk or keeps coming back after sync.
- Corrupt/undecryptable files or directories no longer break the whole virtual disk or directory listing: repository `read_dir` skips entries with invalid/undecryptable ciphertext names, non-UTF-8 names, symlinks or unreadable metadata (logging a warning); VFS `readdir` validates each child's header/directory metadata and skips/logs corrupt entries; Dokan `find_files` defensively skips per-entry lookup failures. Other valid files remain accessible in the mounted volume.
- Windows virtual disk capacity/free space now reports the real underlying volume statistics through `GetDiskFreeSpaceEx` instead of a hard-coded 4 GiB fallback (which showed only 2 GiB free and made Explorer block copying larger files). Files larger than 4 GiB are supported up to the format limit (16 TiB per file) subject to real disk free space; added 64-bit offset regression test.
- Added a small remote sync index (`.filebox-index.json` in the remote sync root, excluded from masked vault files, never containing plaintext). Upload-only and download-only rounds read this one file instead of recursively listing the remote tree; missing/corrupt indexes fall back to a full remote listing, and uploads/mutations refresh the index best-effort. The local per-device SQLite state remains authoritative for baseline, failed and quota-deferred operations and is not uploaded.
- One-way sync directions (`upload` / `download`) now consult the persisted SQLite baseline when the remote backend does not provide content hashes (WebDAV/FTP/SFTP), instead of re-uploading/re-downloading every file on every sync round. Unchanged files update the baseline only; uploads/deferred-quota/failed states remain persisted in the per-target SQLite state database for retry on later rounds.
- Windows installer/updater now stops the running FileBox tray process and gracefully shuts down `fileboxd` (falling back to `taskkill`) before copying or deleting files in both pre-install and pre-uninstall hooks, so `fileboxd.exe` is no longer left locked and updates/uninstalls can remove and replace it cleanly.
- WebDAV uploads now `PUT` directly to the final remote path with size verification instead of uploading to a temporary `.fb-*.filebox-part` file and renaming via `MOVE`. Servers with broken/unimplemented `MOVE` or `DELETE` (e.g. some cloud-drive WebDAV gateways returning 502) no longer accumulate one stray temp file per retry; sync uploads succeed on them.
- Remote sync temp artifacts (`.filebox-part` / `.filebox-tmp`) older than 24 hours are now cleaned up best-effort on the next sync round (per-item delete failures are logged and retried next round).
- "Open location" for mounted Windows drive letters (`Z:`) now normalizes to `Z:\` before validating/opening in Explorer; open-location failures show a localized error and browser mode copies the host path.
- Preserved timestamps and Linux atime fixes from earlier patches.

## [0.1.0] - 2026-12-22

### Added

- **Core encryption (M0)**: custom FileBox format v1 (`.filebox-dir`, `.filebox/vault.json`, `FBX1` ciphertext headers/chunks), Argon2id KDF, AES-256-GCM content encryption, AES-256-SIV file name encryption, HMAC header/dir-meta authentication, recovery key `.fbkey` export/import and password change.
- **Repository layer (M1)**: ciphertext tree operations, file random access/truncation/append, atomic config writes and concurrency locking.
- **VFS & mounts (M2/M3)**: platform-neutral VFS with attribute cache/handles/events; Linux FUSE3 (`fuser`) and Windows Dokan2 adapters; mount/unmount/read-only support.
- **Daemon, IPC & CLI (M3)**: `fileboxd` JSON-RPC over Unix socket / Windows named pipe, vault sessions, mount manager, event bus, single-instance lock, `fileboxctl` CLI, graceful shutdown; Windows pipe peer access for current user and Unix socket group authorization (0660).
- **Desktop & Web UI (M4/M4.5)**: shared React 18 + TypeScript + Vite frontend, Tauri 2 Windows tray shell with automatic daemon launch/RPC bridge, built-in loopback HTTP/WebSocket server (`filebox-web`) with token login, HttpOnly session cookies, CSRF header enforcement, CSP/security headers, embedded frontend assets, browser-mode upload of recovery keys and default export paths, `fileboxctl web-url` / `web-token`.
- **Sync (M5)**: `filebox-sync` ciphertext bidirectional sync engine with three-way SQLite baseline, conflict copies (keep both), modified-vs-deleted preservation, truncated-remote healing, WebDAV and OpenList REST backends, memory backend; daemon sync target registry/workers/timers/VFS event debounce and sync RPC/HTTP APIs; Sync tab with target wizard, progress, controls, connection test and conflict list.
- **Packaging & CI (M6)**: Linux deb/rpm/tar.gz packaging with systemd unit, `/opt/apps/filebox/` layout, FUSE setup and unprivileged `filebox` service user; Windows NSIS installer with Tauri sidecars (`fileboxd.exe`, `fileboxctl.exe`), HKCU login autostart hook and Dokan2 guidance; GitHub Actions CI (`ci.yml`) and release workflow (`release.yml`) for `v*` tags and manual dispatch with SHA256SUMS; user manual, security policy, security review, release checklist, dual MIT/Apache-2.0 license texts.
- **Tests**: format vectors and property tests, repository and concurrency tests, VFS/mount integration (Windows Dokan + Linux FUSE gated), daemon IPC and web API integration, WebDAV/FTP/SFTP mock HTTP tests, randomized sync convergence/retry/malicious-path tests, multi-megabyte streaming test, frontend Vitest suites.

### Known Limitations

- System keyring integration for sync credentials not yet implemented (uses 0600 fallback credentials file).
- Remote stale `.filebox-part` cleanup is best-effort (attempted on each sync round for files older than 24h); servers that reject `DELETE` will keep the files until removed manually.
- Desktop GUI manual walkthrough and physical/VM Linux/Windows installer smoke tests require release-environment verification (see `docs/14-release-checklist.md`).
