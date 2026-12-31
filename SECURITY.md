# Security Policy & Security Model

FileBox encrypts files locally and treats remote storage (WebDAV / FTP / SFTP) as untrusted ciphertext storage.

## Reporting a Vulnerability

Please do **not** open a public GitHub issue for security vulnerabilities. Report privately to the repository maintainers (e.g. GitHub Security Advisory) with:

- affected version / commit, platform, and component (`filebox-core`, daemon, Web UI, sync, packaging);
- reproduction steps or proof-of-concept;
- impact assessment.

We aim to acknowledge reports within 72 hours. Please avoid accessing data that is not yours and do not run destructive tests against third-party servers.

## Supported Versions

Only the latest 0.2.x release receives security fixes during the initial release phase.

## Security Design Summary

### Cryptography & Key Handling

- Master key: 256-bit OS CSPRNG; stored only encrypted by an Argon2id-derived KEK in `vault.json` (or imported from a `.fbkey` recovery key).
- Subkeys derived with HKDF-SHA256 domain-separated per purpose; file content uses AES-256-GCM with format-v2 per-chunk nonces (`file_id prefix || chunk_index || fresh random seq`) and header/index AAD; legacy v1 files remain readable and are upgraded in place on first write; file names use AES-256-SIV with directory-id AD; headers and directory metadata authenticated with HMAC-SHA256 (truncated tag).
- Secret key types (`MasterKey`, `Subkeys`, key derivation outputs, plaintext chunk buffers) are wrapped in `zeroize::Zeroizing` and never implement `Clone` / redacted `Debug`.
- Memory limitation: passwords typed into the browser/CLI/daemon and serialized JSON-RPC frames exist in process memory as ordinary strings during a request. By default the daemon does not persist plaintext passwords; with the opt-in "Trust this machine" setting (or the per-unlock "remember password" checkbox) the unlock password — never the master key — is stored in the local credential store (Windows Credential Manager service `filebox.vault`; a 0600 `<data>/vault_secrets.json` fallback on Unix/test homes). Turning the setting off deletes all stored vault passwords; vault removal and password changes update or delete the stored secret.

### Local Storage & Permissions

- No plaintext is ever written to the ciphertext vault directory; internal metadata lives in `.filebox/` and `.filebox-dir`.
- Plaintext names reject `.`/`..`, `/`, NUL, `.filebox`, `.filebox-dir`, empty components and >174 UTF-8 bytes; the sync layer rejects absolute/`..`/backslash/NUL relative paths and skips symlinks.
- Unix directories: `config/` and `data/` are `0700`, `logs/` and `run/` `0750`; `web.token`, `credentials.json` and `vault_secrets.json` are written atomically with `0600`; IPC socket is `0660` owned by the `filebox` group.
- Windows named pipe access relies on the per-user pipe name derived from user/domain and the process's default pipe security descriptor.

### IPC & Web UI

- IPC supports only local transports: Unix domain socket (peer UID/group verified via `SO_PEERCRED`; only daemon user/root/members of the daemon primary group accepted) and Windows named pipes. No TCP IPC.
- Built-in Web UI binds to loopback only; non-loopback `web.bind` values are rejected on update and startup.
- Login: 32-byte CSPRNG token (constant-time compare), HttpOnly + SameSite=Strict session cookie (12h sliding TTL, memory only, invalidated on daemon restart/logout), failure backoff and 5-minute lockout after 5 failures.
- Mutating HTTP APIs require `Content-Type: application/json` and `X-FileBox-Request: 1`; error envelopes include a random `request_id` without stack traces or internal paths; request body limit 1 MiB.
- Strict CSP, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `Permissions-Policy`; static assets are embedded at compile time (no arbitrary file serving).
- Tauri desktop shell uses a strict CSP, allows only `dialog` + `core` capabilities, does not hold keys or access ciphertext directly, and validates `open_path` targets as existing absolute paths.

### Sync

- Remote storage contains ciphertext files and encrypted directory metadata only; `.filebox/` (including `vault.json`) is excluded.
- Canonical remote paths are normalized and validated; local writes go through a safe-join helper (no traversal) with temporary files in the destination directory and atomic replacement.
- Conflict handling preserves both ciphertext versions; truncated remote files cannot overwrite an unchanged local file (healed by re-upload).

## Known Limitations & Hardening Notes

- **System keyring**: sync account credentials use Windows Credential Manager (`filebox.sync`) on Windows installs; Unix/non-keyring environments fall back to `<data>/credentials.json` (0600). Vault unlock passwords saved via "Trust this machine" (or the "remember password" unlock option) use Windows Credential Manager service `filebox.vault` on Windows installs and fall back to `<data>/vault_secrets.json` (0600) on Unix/test homes; anyone who can read that fallback file or run as the same OS user can unlock the vaults, so prefer the Windows keyring and restrict permissions. Protect any fallback file and prefer dedicated low-privilege accounts. Legacy `credentials.json` entries migrate into the keyring and are cleared from the file on Windows.
- **New password policy**: new vault passwords/recovery passphrases require at least 8 characters and at most 1024 bytes (legacy short passwords still unlock existing vaults); Argon2id parameters are capped at m=1 GiB, t=16, p=16 (default 64 MiB, t=3, p=1).
- **Metadata / truncation**: ciphertext lengths leak approximate plaintext size and mtimes are not hidden; whole-file truncation at chunk boundaries is not fully detectable in the self-contained file format (documented boundary; sync baselines help detect divergence).
- **Plaintext memory**: Rust `String` values for passwords in request parameters are not guaranteed to be wiped immediately; master keys and cryptographic buffers are zeroized.
- **Token file recovery**: anyone who can read `config/web.token` (or run `fileboxctl web-token` as an authorized user) can log in to the local Web UI; keep the `filebox` account and group membership restricted.
- **HTTP sync**: plain HTTP is refused for non-loopback hosts unless `allow_insecure_http` is explicitly set; use HTTPS with valid certificates in production.
- **Unprotected recovery key**: exporting `.fbkey` with protection `none` stores raw master key material in the file; the UI shows a high-risk warning and requires explicit risk acknowledgement (`confirm_insecure` on the daemon API), and users must protect it offline.
- **Untrusted remote server**: a malicious WebDAV/FTP/SFTP server can delete/corrupt/rollback ciphertext causing availability loss or conflicts; content confidentiality and integrity remain protected by authenticated encryption, but no remote consistency guarantees are assumed.
- **Mount driver**: FUSE/Dokan run with their normal kernel/user-mode trust assumptions; a compromised local process running as the same user can access mounted plaintext.

## Dependency & Release Security

- Run `scripts/security-audit.sh` (fmt, clippy, `cargo deny check` / `cargo audit` when installed) before releases.
- Release artifacts include `SHA256SUMS`; package scripts install with least privilege (`filebox` user, systemd sandboxing options where compatible with FUSE).
