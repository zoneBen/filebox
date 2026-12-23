# FileBox

FileBox 是一个跨平台（Windows / Linux）的**加密文件保险箱 + 虚拟磁盘挂载 + 密文云同步**工具：

- 所有文件在本地以自定义加密格式（AES-256-GCM 内容、AES-256-SIV 文件名、Argon2id 派生）落盘为密文；
- 通过虚拟磁盘以明文形式透明读写：Windows 使用 **Dokan2** 盘符，Linux 使用 **FUSE3** 挂载目录；
- 通过挂载点进行的新增、修改、重命名、删除会自动回写为密文；
- 支持与 **WebDAV / FTP / SFTP** 同步（双向 / 仅向上 / 仅向下），**远端只存储密文**，云端零知识；
- 提供共享 Web UI（Linux 通过浏览器访问守护进程内置 Web 服务；Windows 通过 Tauri 2 桌面应用访问）；
- 支持恢复密钥（`.fbkey`）导出、导入与改密。

详细设计文档见 [docs/README.md](docs/README.md)，用户手册见 [docs/12-user-manual.md](docs/12-user-manual.md)。

## 架构概览

```text
fileboxctl (CLI)   Browser Web UI (filebox-web)   Tauri 桌面外壳 (Windows)
        \                  |                          /
         \------ 本地 IPC (UDS / Named Pipe) 或 HTTP/WS ------/
                              |
                         fileboxd
              ┌──────────────┼──────────────┐
        filebox-core   filebox-mount   filebox-sync
       (加密/仓库/密钥)  (VFS/Dokan/FUSE) (WebDAV/FTP/SFTP)
```

- `crates/filebox-core`：加密格式、密钥派生/导出、密文仓库与随机读写。
- `crates/filebox-mount` + `filebox-mount-win` / `filebox-mount-fuse`：VFS 与平台挂载适配。
- `crates/filebox-ipc`：JSON-RPC 2.0 风格 NDJSON 本地协议与传输（UDS / 命名管道）。
- `crates/filebox-sync`：密文三向比对、冲突保留、WebDAV/FTP/SFTP 后端、SQLite 基线状态库。
- `crates/filebox-daemon` (`fileboxd`)：会话、挂载、同步调度、配置、事件与内置 Web 服务宿主。
- `crates/filebox-web`：回环 HTTP API、token 登录/会话 Cookie、WebSocket 事件、静态前端嵌入。
- `crates/filebox-cli` (`fileboxctl`)：命令行管理客户端。
- `apps/web`：React 18 + TypeScript + Vite 共享前端。
- `apps/desktop`：Tauri 2 桌面外壳（Windows 安装包）。

## 快速开始（从源码构建）

前置条件：

- Rust stable（workspace 使用 `rust-version = 1.99` 以对齐所用标准库特性；建议最新 stable 工具链）
- Node.js 20+ 与 pnpm 12（前端与 Tauri CLI）

```bash
# 1) 构建共享前端并跑前端测试
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
pnpm --dir apps/web test

# 2) 构建并测试 Rust workspace
cargo build --release --locked -p filebox-daemon -p filebox-cli
cargo test --workspace
```

Windows 桌面安装包（需要 MSVC 工具链；Tauri sidecar 需先复制到 `apps/desktop/src-tauri/binaries/`，并下载校验后的 Dokan2 驱动 MSI 到 `apps/desktop/src-tauri/resources/dokan/`）：

```powershell
cargo build --release --locked -p filebox-daemon -p filebox-cli
pwsh scripts/prepare-desktop-sidecars.ps1 -Profile release -Target x86_64-pc-windows-msvc
pwsh scripts/prepare-dokan.ps1
pnpm --dir apps/desktop install --frozen-lockfile
pnpm --dir apps/desktop tauri build --bundles nsis
# 产物：apps/desktop/src-tauri/target/release/bundle/nsis/*-setup.exe
```

Linux 打包（deb / rpm / tar.gz）与 GitHub Actions 发布流程见 [docs/11-packaging-ci.md](docs/11-packaging-ci.md)：

- 推送 `v*` tag 自动构建并发布 GitHub Release；
- `workflow_dispatch` 手动触发，可选版本号与是否创建 Release；
- 产出 `.deb`（amd64/arm64/armhf）、`.rpm`（x86_64/aarch64）、`.tar.gz`（amd64/arm64/armv7）与 Windows x64 安装 exe，并生成 `SHA256SUMS`。

## 安装后快速使用

### Linux（deb / rpm / tar.gz）

所有默认目录都在 `/opt/apps/filebox/` 下，systemd 服务 `fileboxd.service` 以专用用户 `filebox` 运行并默认开机自启：

```bash
# 将当前用户加入 filebox 组（之后重新登录以使用 fileboxctl）
sudo usermod -aG filebox "$USER"

# 查看日志与服务状态
systemctl status fileboxd
journalctl -u fileboxd

# 获取浏览器登录地址（含 token）
fileboxctl web-url
```

也可以直接使用 `sudo -u filebox fileboxctl ...`。浏览器打开 `fileboxctl web-url` 输出的本地地址即可使用 Web UI（仅监听 `127.0.0.1`）。

### Windows

运行 `FileBox_<version>_x64-setup.exe` 安装（当前用户安装，默认写入登录自启动项与开始菜单快捷方式）。安装包内置官方的 Dokan2 驱动安装程序（Dokany v2.3.1，随包附带 LGPL/MIT 许可文本）：安装向导会提示是否安装驱动（需要管理员权限/UAC，可跳过）；未安装时可稍后在 FileBox 的「挂载」页点击「安装 Dokan2 驱动」一键安装。未安装驱动时仍可使用保险箱与 WebDAV/FTP/SFTP 同步。安装包不内嵌 WebView2 运行时：Windows 10/11 通常已自带，缺失时由安装器联网下载引导安装。程序默认数据目录为 `%LOCALAPPDATA%\FileBox\`，安装目录为 `%LOCALAPPDATA%\Programs\FileBox\`。

### CLI 常用命令

```text
fileboxctl vault create <name> <storage_path>
fileboxctl vault list
fileboxctl vault unlock <vault_id>
fileboxctl vault lock <vault_id>
fileboxctl vault status <vault_id>
fileboxctl vault remove <vault_id> [--delete-data]
fileboxctl mount <vault_id> <mount_point> [--read-only] [--allow-other]
fileboxctl unmount <mount_id>
fileboxctl key export <vault_id> <out.fbkey> [--no-passphrase]
fileboxctl key change-password <vault_id>
fileboxctl status
fileboxctl daemon start|stop|ping|doctor
fileboxctl web-url | web-token
```

非交互环境可通过环境变量 `FILEBOX_PASSWORD`、`FILEBOX_NEW_PASSWORD`、`FILEBOX_RECOVERY_PASSWORD`、`FILEBOX_KEY_PASSPHRASE` 提供密码/口令（避免出现在命令历史中）。

## 安全提示

- 忘记密码且没有导出恢复密钥时，**数据无法恢复**；请在创建保险箱后立即导出 `.fbkey` 并离线保存。
- 恢复密钥本身等同于主密钥访问凭据，推荐使用独立恢复口令保护；不要放进网盘或聊天记录。
- 同步到 WebDAV / FTP / SFTP 的内容只有密文与加密文件名；仍建议使用 HTTPS 与强凭据。
- Web UI 仅监听回环地址，使用 `config/web.token`（0600）登录并换取 HttpOnly 会话 Cookie；不要把端口转发暴露到公网。
- 详细安全模型、已知限制与漏洞报告方式见 [SECURITY.md](SECURITY.md)。

## 文档与许可

- 用户手册与故障排查：[docs/12-user-manual.md](docs/12-user-manual.md)
- 安全审查记录：[docs/13-security-review.md](docs/13-security-review.md)
- 发布检查清单：[docs/14-release-checklist.md](docs/14-release-checklist.md)
- 架构与设计：[docs/README.md](docs/README.md)

许可：MIT OR Apache-2.0（见 `LICENSE-MIT`、`LICENSE-APACHE`）。
