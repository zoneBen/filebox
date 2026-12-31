# 02 目录结构

## 1. Workspace 总览

```text
filebox/
├── Cargo.toml                     # [workspace] members / 统一依赖版本
├── Cargo.lock
├── rust-toolchain.toml            # stable, 指定 components (rustfmt, clippy)
├── .cargo/config.toml             # 平台特定链接/构建参数（如有）
├── docs/                          # 本设计文档
├── scripts/
│   ├── dev-mount-linux.sh         # WSL/Linux 开发挂载脚本
│   ├── setup-dokan.ps1            # Windows 安装 Dokan 驱动提示脚本
│   ├── package-linux.sh           # 本地复现 Linux 打包（调用 packaging/linux/build-packages.sh）
│   └── package-windows.ps1        # Windows NSIS 打包
├── crates/
│   ├── filebox-core/
│   ├── filebox-mount/
│   ├── filebox-mount-win/
│   ├── filebox-mount-fuse/
│   ├── filebox-sync/
│   ├── filebox-ipc/
│   ├── filebox-web/               # 内置 HTTP/WebSocket 服务 + 静态前端嵌入
│   ├── filebox-daemon/
│   ├── filebox-cli/
│   └── filebox-testkit/
├── apps/
│   ├── web/                       # 共享 Web 前端（React + TS + Vite），构建产物供 filebox-web / Tauri 使用
│   └── desktop/                   # Tauri 2 桌面外壳（Windows 发布包；加载 apps/web 产物）
├── packaging/
│   ├── nfpm/                      # nfpm 配置模板（deb / rpm）
│   ├── systemd/fileboxd.service   # systemd 单元模板
│   ├── linux/                     # install.sh / uninstall.sh / postinstall / preremove
│   ├── docker/                    # 各目标 glibc 构建环境 Dockerfile
│   └── windows/                   # NSIS/Tauri 安装配置与说明
├── fixtures/                      # 测试用固定样本（vault、密文文件、WebDAV 响应）
└── .github/workflows/
    ├── ci.yml                     # push/PR：fmt、clippy、test、前端检查
    └── release.yml                # push tag v* / workflow_dispatch：构建并发布各平台包
```

## 2. Cargo Workspace 配置

根 `Cargo.toml`：

```toml
[workspace]
resolver = "2"
members = [
  "crates/filebox-core",
  "crates/filebox-mount",
  "crates/filebox-sync",
  "crates/filebox-ipc",
  "crates/filebox-web",
  "crates/filebox-daemon",
  "crates/filebox-cli",
  "crates/filebox-testkit",
]
# 平台专属 crate 用 target 条件引入 workspace：
# filebox-mount-win 仅在 windows 编译，filebox-mount-fuse 仅在 unix 编译
# （仍作为 workspace member，但由各自 crate 的 target 门控依赖）
```

推荐共享依赖（workspace.dependencies 统一版本）：

| 用途 | crate |
|------|-------|
| 异步运行时 | `tokio`（rt-multi-thread, fs, net, sync, time, io-util） |
| 密码学 | `argon2`、`aes-gcm`、`aes-siv`、`hkdf`、`sha2`、`hmac`、`rand`、`zeroize`、`secrecy` |
| 编码 | `base64`、`serde` / `serde_json`、`uuid`、`hex` |
| 时间 | `time` 或 `chrono` |
| 错误 | `thiserror`（库）/ `anyhow`（二进制边界） |
| 日志 | `tracing`、`tracing-subscriber`、`tracing-appender` |
| 目录 | `directories` |
| 同步数据库 | `rusqlite`（bundled） |
| HTTP/WebDAV | `reqwest`（rustls-tls, stream）、`quick-xml`（WebDAV XML） |
| FUSE | `fuser`（Linux target） |
| Dokan | `dokan`（windows target，Dokan2 API） |
| 挂载公共 | `libc`（unix）、`windows-sys`（windows） |
| GUI | Tauri 2 + 前端 React/TypeScript/Vite |
| 测试 | `tempfile`、`proptest`、`wiremock` 或 `httpmock`、`insta`（快照） |

## 3. crates/filebox-core

核心库，**不依赖 UI、不依赖 tokio 网络、不依赖平台挂载**。提供同步/异步均可调用的阻塞 IO 核心（由上层用 `spawn_blocking` 或线程池包装）。

```text
crates/filebox-core/src/
├── lib.rs
├── error.rs               # CoreError 枚举与 OS 错误映射
├── constants.rs           # MAGIC、版本、默认 chunk 大小、最大文件名长度
├── crypto/
│   ├── mod.rs
│   ├── kdf.rs             # Argon2id 参数结构、派生 KEK
│   ├── master_key.rs      # MasterKey、Subkeys、HKDF 派生、Zeroize
│   ├── wrap.rs            # AES-256-GCM 包装/解封主密钥
│   ├── aead.rs            # 内容 chunk 加解密（AES-256-GCM）
│   ├── siv.rs             # 文件名加解密（AES-256-SIV）
│   ├── mac.rs             # HMAC-SHA256 截断 MAC（header / dir meta）
│   └── key_export.rs      # 恢复密钥文件序列化/反序列化/校验
├── format/
│   ├── mod.rs
│   ├── header.rs          # 文件头编码/解析/校验、明文大小计算
│   ├── chunk.rs           # chunk 密文布局、nonce/AAD 构造
│   ├── name.rs            # 加密文件名编码、base64url、长度校验
│   └── dir_meta.rs        # .filebox-dir 编解码/校验
├── vault/
│   ├── mod.rs
│   ├── config.rs          # vault.json schema、读写、版本迁移
│   ├── session.rs         # VaultSession：已解锁保险箱（密钥 + 根路径）
│   └── manager.rs         # 创建/解锁/改密/导入导出密钥
├── repo/
│   ├── mod.rs
│   ├── path.rs            # 明文相对路径 ↔ 密文相对路径解析/规范化
│   ├── tree.rs            # lookup/readdir/stat/mkdir/create/rename/delete
│   ├── file.rs            # 随机访问文件读写器（按 chunk 解密/加密/截断）
│   ├── dir_io.rs          # 目录元数据读写与缓存
│   └── temp.rs            # 临时文件命名与原子替换辅助
└── config/
    ├── mod.rs
    └── app_paths.rs       # 应用配置/数据/日志/缓存目录解析
```

依赖方向：`format` 依赖 `crypto`；`vault` 依赖 `crypto`+`format`；`repo` 依赖前两者。全部单向无环。

## 4. crates/filebox-mount

平台无关的 VFS 操作层，供两个挂载适配 crate 共用。

```text
crates/filebox-mount/src/
├── lib.rs
├── id.rs                  # Inode 号分配表（u64 ↔ 明文路径/句柄）
├── attrs.rs               # FileAttr 结构（ino、大小、时间、类型、权限）
├── handle.rs              # OpenHandle 表、读写句柄、flush/fsync/释放
├── ops.rs                 # VfsOps 门面：lookup/getattr/readdir/open/read/write/
│                          #   create/unlink/mkdir/rmdir/rename/truncate/setattr/
│                          #   statfs/flush/release
├── cache.rs               # 属性缓存（TTL），readdir 每次真实扫描
├── locking.rs             # 目录树级 RwLock（文件数据由 core 共享 FileState 互斥）
├── events.rs              # 变更事件回调 trait（通知 daemon 同步调度）
├── config.rs              # VfsConfig（uid/gid、只读、attr TTL、默认权限、事件 sink）
├── error.rs               # VfsError 及 core Error → VfsError 映射
└── statfs.rs              # 底层卷统计（Unix rustix statvfs；其他平台回退值）
```

`VfsOps` 为同步接口（驱动回调通常在工作线程中），内部调用 `filebox-core::repo`。

## 5. crates/filebox-mount-fuse（unix）

```text
crates/filebox-mount-fuse/src/
├── lib.rs
├── fs.rs                  # impl fuser::Filesystem，转发到 VfsOps
├── mount.rs               # 挂载/自动卸载/信号处理、MountHandle
└── errno.rs               # CoreError → libc errno 映射
```

## 6. crates/filebox-mount-win（windows）

```text
crates/filebox-mount-win/src/
├── lib.rs
├── fs.rs                  # Dokan2 FileSystemHandler 实现（Create/Read/Write/
│                          #   GetFileInfo/FindFiles/Delete/Move/SetEndOfFile/
│                          #   SetFileTime/GetDiskFreeSpace/Volume/Cleanup/Close）
├── mount.rs               # Dokan 初始化、盘符/挂载点管理、卸载、驱动检测
├── path.rs                # Windows 路径规范化与 VFS 路径/父目录解析
└── winerr.rs              # VfsError / CoreError → NTSTATUS 映射
```

## 7. crates/filebox-sync

```text
crates/filebox-sync/
├── Cargo.toml
├── src/
│   ├── lib.rs
│   ├── engine.rs          # 同步引擎：扫描→diff→计划→执行→提交基线；阶段/冲突事件回调
│   ├── scanner_local.rs   # 本地密文目录扫描（排除规则 + 流式 SHA-256）
│   ├── diff.rs            # 三向比对（local / remote / base）与决策、目录排序、半写保护
│   ├── conflict.rs        # 冲突副本命名（含唯一序号与文件名长度限制）
│   ├── exclude.rs         # 排除规则（内置 + glob：*、?、**/）
│   ├── transfer.rs        # 远程临时路径、本地临时文件+原子替换、重试与时间工具
│   ├── state.rs           # SQLite sync 状态库（meta/base/pending_ops/conflicts，WAL）
│   ├── scheduler.rs       # Backoff 指数退避辅助（目标调度由 daemon sync_manager 实现）
│   ├── backend/
│   │   ├── mod.rs         # RemoteBackend trait、RemoteEntry、Capabilities
│   │   ├── webdav.rs      # WebDAV 客户端（PROPFIND/GET/PUT/MOVE/MKCOL/DELETE，XML 解析）
│   │   ├── ftp.rs         # FTP 客户端（suppaftp/tokio：MLSD/LIST/RETR/STOR/MKD/RMD/RNFR/RNTO）
│   │   ├── sftp.rs        # SFTP 客户端（russh + russh-sftp）
│   │   └── memory.rs      # 内存后端（测试与本地模拟）
│   └── error.rs           # SyncError（Auth/NotFound/Conflict/Retryable/...）
└── tests/
    ├── engine_memory.rs   # 内存后端引擎集成测试
    └── backends_http.rs   # axum 模拟 WebDAV/FTP/SFTP 测试
```

## 7.5 crates/filebox-web

```text
crates/filebox-web/
├── Cargo.toml
├── build.rs               # 扫描 apps/web/dist，生成 OUT_DIR/assets.rs（include_bytes! 嵌入，支持 FILEBOX_WEB_DIST 覆盖；dist 缺失时回退 503）
├── src/
│   ├── lib.rs             # 公共导出（WebServer/WebBackend/配置/认证辅助）
│   ├── server.rs          # axum 路由、CSRF/安全响应头中间件、回环校验、静态资源与 SPA 回退
│   ├── auth.rs            # token 文件生成（0600）、常量时间比较、会话 Cookie、登录退避与锁定
│   ├── api.rs             # /api/* 处理器与 RPC 方法映射、信封与错误状态映射、默认导出路径
│   ├── ws.rs              # /api/events WebSocket 事件转发（Cookie 或 ?token= 鉴权）
│   └── error.rs           # {ok:false,error:{kind,message,request_id}} 错误模型
└── tests/
    └── web_api.rs         # 真实监听集成测试：静态资源、CSRF、登录会话、上传导入与 WebSocket
```

- `filebox-web` 不直接依赖 `filebox-daemon`；通过 `WebBackend` trait 接收 `dispatch(RpcRequest)` 与事件订阅。daemon 在 `web_backend.rs` 用 `DaemonWebBackend` 适配 `AppState` 与 `handlers::dispatch`，在进程内直接调用，不绕回 IPC。
- 仅监听回环地址；默认端口 `24119`（`web.port = 0` 时由系统分配并写入 `run/web.port`；当前实现无论端口值均写入实际端口）。`web.bind` 非回环在配置更新与启动时都会被拒绝。
- 详见 07 文档的认证与安全设计及 M4.5 实现说明。

## 8. crates/filebox-ipc

```text
crates/filebox-ipc/src/
├── lib.rs
├── protocol.rs            # JSON-RPC 2.0 消息结构、请求/响应/通知
├── methods.rs             # 方法名常量 + 参数/结果强类型定义（serde）
├── events.rs              # 事件载荷类型（mount/sync/error/...）
├── codec.rs               # 行分隔 JSON 编解码、大小上限
├── transport/
│   ├── mod.rs             # Listener / Connection 抽象
│   ├── uds.rs             # Unix Domain Socket
│   └── pipe.rs            # Windows Named Pipe（tokio named pipe）
└── client.rs              # 供 CLI/Tauri 使用的类型化客户端
```

## 9. crates/filebox-daemon

```text
crates/filebox-daemon/src/
├── main.rs                # clap 参数解析、日志初始化/滚动日志、信号处理
├── lib.rs
├── daemon.rs              # 单实例锁、IPC 监听循环、连接任务、事件转发、优雅退出
├── state.rs               # AppState：配置、vaults、mounts、事件总线、shutdown 清理
├── config.rs              # config.toml、vaults.json 模型与原子读写
├── vault_registry.rs      # 已注册保险箱与解锁会话管理
├── mount_manager.rs       # 平台挂载/卸载调度、挂载点去重、状态记录
├── handlers.rs            # RPC 方法分发与实现（vault/mount/key/config/system）
├── events.rs              # EventBus（tokio broadcast）
└── error.rs               # DaemonError → JSON-RPC 错误码/kind 映射
```

> M3 已实现：vault/mount/key/config/system/events 方法；`sync.*` 同步方法与本机凭据库持久化（同步账户凭据与“信任本机”保险箱密码）均已接入（`auto_start.rs` 负责启动时自动解锁并挂载上次的盘符/挂载点）。

## 10. crates/filebox-cli

```text
crates/filebox-cli/src/
├── main.rs                # clap derive 子命令
├── commands/
│   ├── vault.rs           # init / unlock / list / remove
│   ├── mount.rs           # mount / unmount / status
│   ├── sync.rs            # add-remote / sync / status / logs
│   ├── key.rs             # export-key / import-key / change-password
│   └── daemon.rs          # start / stop / ping / doctor
└── client.rs              # 自动发现 socket/pipe、连接 daemon；启动/拉起提示
```

二进制名：`fileboxctl`（与 `fileboxd` 区分）。

## 11. crates/filebox-testkit

仅供测试与开发使用：

```text
crates/filebox-testkit/src/
├── lib.rs
├── vault_fixture.rs       # 快速创建临时保险箱（已知密码/主密钥）
├── temp_dir.rs            # 临时目录/文件树辅助
└── mock_remote.rs         # 可注入故障的 RemoteBackend 测试实现
```

## 11.5 apps/web（共享 Web 前端）

```text
apps/web/
├── package.json
├── pnpm-lock.yaml
├── pnpm-workspace.yaml
├── vite.config.ts
├── vitest.config.ts
├── tsconfig.json
├── index.html
├── src/
│   ├── main.tsx
│   ├── App.tsx
│   ├── routes/                    # Login/Onboarding/VaultList/VaultDetail/Settings + tabs/{Overview,Mount,Security,Sync}
│   ├── components/                # ui/（Button/Dialog/Field/Badge/Spinner/Icons）、layout/、vault/、mount/
│   ├── stores/                    # Zustand：ui/connection/errors/auth/vaults/config/bootstrap
│   ├── api/
│   │   ├── http.ts                # HTTP/WS 客户端与路由映射（浏览器模式，接入 filebox-web）
│   │   ├── ipc.ts                 # Tauri invoke/listen 封装（桌面外壳模式）
│   │   ├── native.ts              # 文件/目录选择、打开路径、复制文本（按宿主降级）
│   │   ├── transport.ts           # Transport 接口与宿主选择
│   │   └── types.ts               # RPC 参数/结果类型
│   ├── i18n/                      # zh-CN / en-US 文案与错误 kind 本地化
│   ├── utils/                     # 日期/密码强度/文件名工具
│   ├── test/                      # Vitest setup 与 fakeTransport
│   └── styles/                    # tokens.css（明暗主题变量）、global.css
└── dist/                          # 构建产物（由 filebox-web 嵌入；不提交仓库）
```

- 同一套前端同时支持两种宿主：
  - **浏览器模式（Linux/无界面部署）**：通过 `fileboxd` 内置 Web 服务（`/api/*` + WebSocket `/api/events`）工作，token 登录换取 HttpOnly 会话 Cookie。
  - **Tauri 模式（Windows 桌面）**：通过 Tauri `invoke` 与事件工作，底层仍转发到 daemon IPC。
- 前端不持有密钥/密码（除表单瞬时输入），不将敏感数据写入 localStorage。
- 构建：`pnpm build` 输出静态资源；CI 中在构建 `fileboxd` 前生成。`crates/filebox-web/build.rs` 扫描 `apps/web/dist` 并生成 `OUT_DIR/assets.rs`，以 `include_bytes!` 编译进 `fileboxd`（不依赖额外嵌入 crate）；`FILEBOX_WEB_DIST` 可覆盖资源目录。`dist` 不存在时仍可编译，浏览器访问返回 503 提示。

## 12. apps/desktop（Tauri 2 桌面外壳，仅 Windows 发布）

```text
apps/desktop/
├── package.json                   # @tauri-apps/cli；beforeBuildCommand 构建 apps/web/dist
├── pnpm-lock.yaml
└── src-tauri/                     # 独立 Cargo workspace（[workspace]），不加入根 workspace
    ├── Cargo.toml
    ├── Cargo.lock
    ├── build.rs
    ├── tauri.conf.json            # frontendDist 指向 ../../web/dist；CSP；NSIS 打包配置
    ├── capabilities/
    │   └── default.json           # 仅 core:default + dialog:default
    ├── icons/                     # 32x32/128x128/128x128@2x/icon.png/icon.ico
    └── src/
        ├── main.rs                # windows_subsystem = "windows"（release）
        ├── lib.rs                 # 初始化、单实例、托盘、窗口关闭隐藏、RPC 命令、open_path
        └── bridge.rs              # 连接守护循环、自动拉起 fileboxd、请求多路复用、事件/连接状态转发
```

说明：

- Tauri Rust 层**不直接操作 core 加密逻辑**，只做 daemon IPC 代理与事件转发，降低耦合；`filebox-core` 仅用于解析 `AppPaths` 默认目录。
- 前端只通过 `invoke("rpc_call")` / `invoke("bridge_status")` / `invoke("open_path")` 与事件 `filebox://event`、`filebox://connection` 通信；不在 WebView 中持有任何密钥。
- `src-tauri` 通过空 `[workspace]` 独立于根 workspace，内部依赖 path 引用 `crates/filebox-core` 与 `crates/filebox-ipc`。
- 当前 `bridge.rs` 在首次连接失败时自动拉起同目录或开发构建目录下的 `fileboxd --home <root> --socket <endpoint> --foreground`（Windows 使用 `CREATE_NO_WINDOW`），以 0.4s–3s 退避重连并排空挂起请求。
- 仅 Windows 发布包构建 Tauri（Tauri 2 在 Ubuntu 18.04 / CentOS 7 上的 WebKitGTK 与 glibc 兼容性无法保证）；Linux 包使用 CLI + 浏览器 Web UI。

## 13. 文件规模与代码风格约束

- 单文件目标 200–400 行，不超过 800 行；超限即拆分模块。
- 函数聚焦、短小（< 50 行）；错误显式传播，不 `unwrap()` 处理外部输入。
- 配置/常量集中：魔数、版本、默认参数放 `constants.rs` / `config`。
- 公共 API 带文档注释；密码学相关函数必须注明参数来源与安全假设。
- 禁止在日志中输出密钥、密码、明文敏感路径内容（调试级别也避免输出完整路径）。
