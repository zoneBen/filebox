# 10 开发路线图与任务拆分

> 按“核心可验证 → 挂载可用 → 界面完整 → 同步闭环 → 交付打磨”的顺序推进。每个里程碑结束需通过对应测试与演示。

## M0 工作区骨架与核心加密（基础）

**目标**：`filebox-core` 可独立完成保险箱创建/解锁与文件加解密，有测试守护格式。

任务：

1. 初始化 Cargo workspace、rust-toolchain、workspace 依赖、fmt/clippy 配置；`apps/desktop` 占位。
2. `filebox-core`：`constants`、`error`、`crypto`（kdf/master_key/wrap/aead/siv/mac）、`format`（header/chunk/name/dir_meta）。
3. `vault`：`config`（vault.json schema）、`session`、`manager`（create/unlock/lock）。
4. 测试向量 fixtures；单元 + 属性测试（格式随机读写、篡改检测、名称边界）。
5. `filebox-core/src/config/app_paths.rs` 目录解析。

验收：`cargo test -p filebox-core` 全绿；create → unlock → 加解密文件测试通过；格式文档与代码一致。

## M1 密文仓库与 CLI 离线能力

**目标**：明文路径树映射与随机读写完整，不依赖挂载即可用 CLI 操作测试。

任务：

1. `repo`：`path`（路径规范化/校验/映射）、`tree`（lookup/readdir/mkdir/rename/delete）、`file`（随机访问读写/截断/扩展/块缓存）、`dir_io`。
2. `filebox-cli` 离线命令雏形（或用 `filebox-testkit` 驱动测试）：创建、列出、写入、读取、删除。
3. 并发与锁：路径/文件级锁基础（`filebox-mount` 的 `locking` 可先抽到 core 共用或先简化，M2 正式化）。
4. 延迟删除与句柄语义测试（先用内存操作模拟）。

验收：属性测试随机操作对比参考模型通过；空文件、跨块、非对齐截断、重命名、超长名用例全覆盖。

## M2 VFS 抽象与 Linux FUSE 挂载

**目标**：Linux 上通过 FUSE 挂载真实读写。

任务：

1. `filebox-mount`：`VfsOps`、`id`、`attrs`、`handle`、`cache`、`locking`、`events`；错误模型与映射。
2. `filebox-mount-fuse`：`fuser` 实现与挂载生命周期；挂载脚本 `scripts/dev-mount-linux.sh`。
3. 集成测试：创建/写/读/改名/删除/截断/多句柄/只读挂载；大文件冒烟。
4. 性能基准初测与明显瓶颈修复（必要时调整块缓存）。

验收：Linux 环境（本地或 WSL2，具备 `/dev/fuse`）能挂载、资源管理器/命令行完整操作；`cargo test` 通过。

## M3 守护进程、IPC 与 Windows Dokan 挂载

**目标**：`fileboxd` + `fileboxctl` 可管理会话与双平台挂载。

任务：

1. `filebox-ipc`：协议类型、NDJSON 编解码、UDS/Named Pipe 传输、客户端；单元测试。
2. `filebox-daemon`：`AppState`、配置/注册表、vault 会话管理、mount manager、事件总线、优雅关闭。
3. `filebox-mount-win`：Dokan 回调映射（create/read/write/find/delete/move/get/set info/volume/disk space/cleanup/close）、错误码、挂载/卸载。
4. `filebox-cli`：子命令实现与 daemon 客户端；`daemon`/`doctor`。
5. 集成：daemon 启动 → unlock → mount → 文件操作 → unmount；Windows 真机/VM 测试。

验收：Windows 10+ 安装 Dokan 后挂载盘符读写正常；Linux FUSE 通过 daemon 正常；重复启动/崩溃后状态恢复（重新解锁）明确。

## M4 Tauri 桌面应用

**目标**：GUI 覆盖保险箱、解锁、挂载、密钥导出核心流程。

任务：

1. `apps/web` 共享前端工程初始化（React + TS + Vite）与 `apps/desktop` Tauri 2 外壳初始化；设计 tokens 与基础组件、双主题、i18n。
2. Rust 侧：daemon 连接管理/自动拉起、`rpc_call`、事件转发；托盘与单实例。
3. 页面：Onboarding（创建/打开/导入恢复密钥）、Vault 列表与解锁、详情（概览/挂载/安全）、恢复密钥导出向导。
4. 错误映射与 toast/连接横幅；前端单测与基础 E2E。
5. 用户走查：按 07 文档交互逐条验证；修正文案与无障碍问题。

验收：仅用 GUI 完成“创建 → 导出密钥 → 挂载 → 文件操作 → 卸载”；daemon 断开重连提示正确；双主题可读性通过检查。

## M4.5 Web UI（浏览器）与共享前端

**目标**：Linux 无桌面环境通过 CLI + 浏览器 Web UI 完成全部核心操作。

任务：

1. 拆分/实现 `apps/web`（原 Tauri 前端共用）与 `crates/filebox-web`（axum 服务、token 登录、静态资源嵌入、WebSocket 事件）。
2. 实现 `/api/*` 路由映射（与 IPC 能力对齐）及 `Transport` 双宿主抽象。
3. 测试：API 单元/集成测试、token 会话与 CSRF 测试、前端组件测试。

验收：Linux 仅安装包（daemon + CLI）后，浏览器可完成创建/解锁/挂载/同步/密钥导出；Windows Tauri 仍复用同一前端工作。

## M5 自动双向同步（WebDAV / FTP / SFTP）

**目标**：密文目录自动双向同步闭环。

任务：

1. `filebox-sync`：`state` SQLite schema、`scanner_local`/`scanner_remote`、`diff` 决策、`conflict`、`transfer`（临时文件 + 原子移动/大小保护）、`engine`。
2. 后端：`webdav.rs`（PROPFIND/PUT/MOVE/GET/DELETE/MKCOL）、`ftp.rs`、`sftp.rs`、`memory.rs`。（OpenList 已移除，使用 WebDAV/FTP/SFTP）
3. `scheduler`：触发源（事件防抖、定时、手动、退避）、互斥与排队、全局并发限制。
4. daemon：sync manager + RPC 方法 + 事件；凭据入 keyring。
5. GUI：同步 Tab、添加目标向导、连接测试、进度、冲突列表与通知。
6. 测试：决策表单测、同步收敛属性测试、故障注入收敛、httpmock 后端测试。

验收：本地挂载后写入 → 自动上传密文 → 第二台设备（导入同一密钥）挂载看到明文；双向修改产生冲突副本且不丢数据；远端仅存在密文（人工验证远端目录内容不可读）。

## M6 安全加固、打包与发布准备

**目标**：可交付安装包与文档。

任务：

1. 安全审查：密钥零化检查、日志脱敏审计、路径遍历/保留名/符号链接检查、IPC 权限、Tauri capabilities/CSP、依赖审计（cargo deny/audit）。
2. 打包与发布：按 [11-packaging-ci.md](11-packaging-ci.md) 实现 GitHub Actions `release.yml`（tag `v*` 自动 + 手动触发），产出 deb（amd64/arm64/armhf）、rpm（x86_64/aarch64）、tar.gz（amd64/arm64/armv7）与 Windows x64 exe；systemd 服务与 `/opt/apps/filebox/` 目录约定、Dokan 检测与引导、图标与元数据。
3. 文档：用户手册、安装说明、故障排查、隐私与安全说明。
4. 性能与长稳测试（大文件、海量小文件挂载、长时间同步）。
5. 发布清单执行与冒烟测试。

验收：干净 Linux/Windows 虚拟机按文档安装并完成全部核心流程；无高危已知问题。

## 后续版本（v1 之后，预留）

- 密钥轮换（重加密）与多恢复密钥。
- 目录/文件元数据加密（隐藏大小、mtime、权限）。
- macOS 挂载（FSKit / macFUSE 适配，复用 `VfsOps`）。
- 稀疏文件与写日志/更强崩溃一致性。
- rename 识别优化（同步减少大文件重传）、分片/断点续传。
- 同步选择性子目录、多远端历史版本/回收站。
- 自动更新与系统服务化（Windows Service / systemd user unit 一键安装）。

## 风险与应对

| 风险 | 影响 | 应对 |
|------|------|------|
| Dokan crate 维护状态/API 变动 | Windows 挂载延误 | 先做薄封装 `mount-win`，按需直调 Dokan2 C API；M3 前做原型验证 |
| FUSE/Dokan 并发与缓存语义差异 | 数据不一致/性能差 | `VfsOps` 共享层 + 完整集成测试；错误映射表集中维护 |
| 自定义加密格式设计缺陷 | 安全/兼容问题 | 复用成熟原语、明确 nonce 策略与 AAD、属性测试 + 格式固定测试向量、M0 结束前进行一次独立密码学审查 |
| 同步冲突/半写导致数据损坏 | 用户数据风险 | 临时文件+原子替换、半写保护规则、保守冲突策略、故障注入测试 |
| 性能（每块加解密/同步全量扫描） | 体验差 | 块级 LRU、哈希缓存、并发上传限制、M2/M5 基准驱动优化 |
| Tauri 与 daemon 连接/生命周期复杂度 | 体验问题 | 连接状态机 + 事件补偿 refetch + 明确自动拉起/退出策略 |
