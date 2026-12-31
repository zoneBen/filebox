# 06 守护进程、IPC 与配置

## 1. 守护进程 `fileboxd`

`fileboxd` 是常驻后台进程，负责所有业务状态：

```text
┌───────────────────────────── AppState ─────────────────────────────┐
│ Config（全局配置 + vault 注册表 + sync 目标 + 偏好）                 │
│ VaultRegistry: vault_id → VaultEntry { metadata, session: Option<VaultSession> } │
│ MountManager: mount_id → MountHandle（已挂载/停止中）                 │
│ SyncManager: (vault_id, target_id) → SyncTaskHandle + Scheduler     │
│ EventBus: broadcast::Sender<DaemonEvent>                            │
│ IpcServer: 监听本机 UDS / Named Pipe                                │
└─────────────────────────────────────────────────────────────────────┘
```

### 1.1 生命周期

1. 解析 CLI 参数（`--config-dir`、`--foreground`、`--log-level`、`--socket` 覆盖用于开发）。
2. 初始化 tracing 日志（滚动文件 + stderr 控制台，格式带时间/模块/级别；敏感字段脱敏）。
3. 加载全局配置 `config.toml`（不存在则创建默认）；加载 vault 注册表。
4. 启动 IPC 监听（单实例锁：锁文件/命名互斥量，重复启动检测并退出）；按配置启动内置 Web 服务（`filebox-web`，默认 `127.0.0.1:24119`），若未生成 Web token 则首次启动生成并写入 `config/web.token`（0600）。
5. 可选自动解锁：默认**不**持久化密码；开启 `general.trust_this_machine`（设置页“信任本机”）或在解锁时勾选“记住密码”后，解锁密码保存在本机凭据库，daemon 启动时在后台自动解锁这些保险箱并挂载其 `last_mount_point`（上次成功挂载的盘符/挂载点）；挂载失败仅记录告警，不阻断启动与其它保险箱。
6. 订阅系统信号（SIGINT/SIGTERM、Windows Ctrl+C/服务停止）→ 优雅关闭流程：
   - 停止接收新 RPC；
   - 取消并等待同步任务（中断安全，见 05）；
   - 卸载所有挂载（flush 句柄）；
   - 关闭数据库、写日志刷新、退出码 0。

### 1.2 主循环与线程模型

- Tokio 多线程运行时：RPC 处理、同步网络 IO、事件分发异步执行。
- FUSE 会话运行在独立 OS 线程（`fuser::spawn_mount2` / 专用线程）；Dokan 回调由 Dokan 内部线程池驱动。
- VFS 回调中的 core 文件 IO 为阻塞操作：直接在驱动回调线程执行（FUSE 自身多线程 / Dokan 线程池），避免额外上下文切换；core 层不使用异步。
- `AppState` 内部：配置与注册表使用 `RwLock`（`tokio::sync` 或 `parking_lot`），会话使用 `Arc<VaultSession>`；避免在持有全局锁时做 IO。

## 2. 配置与数据目录

### 2.1 Linux（包安装默认：全部在 `/opt/apps/filebox/` 下）

> 强制约定：**默认运行目录、日志目录、配置目录（以及数据目录）均位于 `/opt/apps/filebox/` 下**，不依赖 XDG 目录。开发/测试可通过 `--home <dir>` 或环境变量 `FILEBOX_HOME` 覆盖（优先级：`--home` > `FILEBOX_HOME` > 默认 `/opt/apps/filebox`）。

| 类别 | 默认路径 | 权限/归属 |
|------|----------|-----------|
| 根目录 `FILEBOX_HOME` | `/opt/apps/filebox/` | `filebox:filebox`, 0750 |
| 程序 | `/opt/apps/filebox/bin/fileboxd`、`fileboxctl` | root:root, 0755 |
| 配置 | `/opt/apps/filebox/config/`（`config.toml`、`vaults.json`、`sync_targets.json`、`web.token`） | `filebox:filebox`, 0700（`web.token` 0600） |
| 日志 | `/opt/apps/filebox/logs/`（按天滚动） | `filebox:filebox`, 0750 |
| 运行时 | `/opt/apps/filebox/run/`（`fileboxd.sock`、`fileboxd.pid`、`web.port`） | `filebox:filebox`, 0750；socket 0660 |
| 数据 | `/opt/apps/filebox/data/`（同步状态库 `sync/<vault_id>/<target_id>.db`、凭据回退文件、缓存） | `filebox:filebox`, 0700 |

- 系统部署：`fileboxd` 以专用系统用户 `filebox`（安装时创建，nologin）运行，由 systemd 托管并默认开机自启；unit 文件位置 `/etc/systemd/system/fileboxd.service`。
- 普通用户操作：
  - CLI：`sudo -u filebox` 或把管理员用户加入 `filebox` 组（安装脚本可选执行并提示重新登录）后直接运行 `fileboxctl`；
  - Web UI：浏览器访问本机回环地址（见 07 文档）；`fileboxctl web-url`（有权限时）打印带 token 的登录 URL。
- 挂载：服务进程为 `filebox` 用户，FUSE 挂载需要 `fusermount3` 与 `/etc/fuse.conf` 中的 `user_allow_other`（安装脚本检测/提示配置）；挂载文件的所有者可通过挂载选项 `uid/gid` 指定（默认由配置 `mount.default_uid/default_gid` 提供）。

### 2.2 Windows（开发/桌面默认）

| 类别 | 默认路径 |
|------|----------|
| 程序 | `%LOCALAPPDATA%\Programs\FileBox\`（安装器默认，per-user） |
| 配置/日志/数据/运行 | `%LOCALAPPDATA%\FileBox\` 下 `config\`、`logs\`、`data\`、`run\`（命名管道，无 socket 文件） |

- Windows 发布包（exe）包含 Tauri 桌面外壳 + `fileboxd.exe` + `fileboxctl.exe`；桌面外壳随用户登录自启动（可关闭），并负责拉起 daemon。
- 支持 `--home` / `FILEBOX_HOME` 覆盖，便于便携/测试。

### 2.3 全局配置 `config.toml`

```toml
version = 1

[general]
language = "zh-CN"          # 可选 auto
start_on_login = false      # 由安装器/服务管理；Linux 由 systemd enable 控制
minimize_to_tray = true     # Windows Tauri
log_level = "info"
attr_ttl_ms = 1000
trust_this_machine = false  # 信任本机：保存解锁密码，开机自启动时自动解锁并挂载上次的盘符/挂载点

[web]
enabled = true
bind = "127.0.0.1"          # 仅允许回环地址
port = 24119                # 0 表示随机分配，实际端口写入 run/web.port
token_file = "config/web.token"

[mount]
default_uid = 1000          # Linux 挂载暴露的文件属主
default_gid = 1000
```

**vault 注册表**（`vaults.json`，记录已知保险箱；密码永不在此）：

```json
{
  "version": 1,
  "vaults": [
    {
      "id": "uuid",
      "name": "工作资料",
      "storage_path": "D:/Vaults/work",
      "created_at": "2026-12-22T08:00:00Z",
      "last_mounted_at": null,
      "remember_in_keyring": false
    }
  ]
}
```

- `storage_path` 是密文库根目录；vault 的 `vault_id` 以 `vault.json` 为准，注册表 `id` 即 `vault_id`（扫描/打开时校验一致）。
- 删除 vault 注册仅移除记录，不删除磁盘数据（GUI 需二次确认并明示）。

**sync 目标配置**：存 `sync_targets.json`（结构见 05 §10），凭据存系统 keyring。

### 2.4 关键：凭据与密钥存储

- 系统 keyring 键：`filebox.vault` 服务下的 `<vault_id>`（仅开启“信任本机”或用户显式“记住密码”时写入；Windows 凭据管理器，Unix/测试环境回退到 0600 的 `data/vault_secrets.json`）与 `filebox.sync` 服务下的同步账户凭据。
- 未勾选记住密码：解锁密码只存在 daemon 内存会话中，daemon 退出即失；GUI 每次启动需输入（若 daemon 仍在运行且已解锁则可直接使用）。
- 主密钥永不写入 keyring；仅保存解锁密码（可选）或由密码派生实时解封。

## 3. IPC 协议

### 3.1 传输与帧格式

- 本机流式连接（Unix Domain Socket / Windows Named Pipe）。
- 帧格式：**一行一个 UTF-8 JSON 对象**（NDJSON），`\n` 结束；单帧上限 1 MiB（超出断开并记录）。
- 协议：JSON-RPC 2.0 风格：
  - 请求：`{"jsonrpc":"2.0","id":1,"method":"vault.unlock","params":{...}}`
  - 响应：`{"jsonrpc":"2.0","id":1,"result":{...}}` 或 `{"jsonrpc":"2.0","id":1,"error":{"code":-32001,"message":"...","data":{...}}}`
  - 通知（服务端 → 客户端事件）：`{"jsonrpc":"2.0","method":"event.mount","params":{...}}`（无 id）
- 订阅事件：连接建立后默认接收所有事件，或发 `events.subscribe { topics: [...] }` 过滤；断线重连后客户端主动调用状态查询方法重新同步状态。
- IPC 序列化仅使用 `filebox-ipc` 中的强类型结构（`serde`），未知方法返回 `-32601`；参数校验失败 `-32602`。
- 安全：连接端点仅本机可访问（UDS 位于 0750 的 `run/` 目录、socket 0660 归属 `filebox:filebox`；Windows 管道使用按用户/域哈希的端点名并限制当前用户）。daemon 通过 `SO_PEERCRED` 校验对端为 daemon 用户、root 或 `filebox` 组成员（Linux 同时检查 `/proc/<pid>/status` 附加组），其余拒绝。**不接受网络 TCP**。

### 3.2 方法清单（v1）

命名空间：`system.*`、`vault.*`、`mount.*`、`sync.*`、`key.*`、`config.*`。

| 方法 | 参数 | 返回 | 说明 |
|------|------|------|------|
| `system.ping` | — | `{version, pid, uptime_secs}` | 健康检查 |
| `system.shutdown` | `{force?: bool}` | `{}` | 优雅退出（force 跳过等待） |
| `system.app_info` | — | `{version, os, paths}` | 版本与目录信息 |
| `vault.list` | — | `VaultSummary[]` | 注册保险箱 + 解锁/挂载状态 |
| `vault.create` | `{name, storage_path, password, kdf?: KdfParams}` | `VaultSummary` | 创建密文库（初始化 `.filebox/` 与 `.filebox-dir`） |
| `vault.import` | `{name, storage_path, key_file_path, key_passphrase?, new_password}` | `VaultSummary` | 从 `.fbkey` 导入并生成/更新 vault.json |
| `vault.unlock` | `{vault_id, password, remember?: bool}` | `{mountable: true}` | 解锁会话（错误密码 → 错误码 `INVALID_PASSWORD`） |
| `vault.lock` | `{vault_id}` | `{}` | 锁定（需先卸载所有挂载） |
| `vault.remove` | `{vault_id, delete_data?: false}` | `{}` | 移除注册（不删数据，除非显式） |
| `vault.status` | `{vault_id}` | `{locked, mounts[], syncs[]}` | 详情 |
| `mount.mount` | `{vault_id, mount_point, read_only?, allow_other?}` | `MountInfo` | 启动挂载 |
| `mount.unmount` | `{mount_id}` | `{}` | 卸载 |
| `mount.list` | — | `MountInfo[]` | 全部挂载 |
| `sync.targets.list` | `{vault_id?}` | `SyncTargetInfo[]` | 同步目标列表（含最近一次结果摘要） |
| `sync.target.add` | `{vault_id, name, backend, config, secrets, options}` | `SyncTargetInfo` | 新增远端（凭据入 keyring） |
| `sync.target.update` | `{target_id, patch}` | `SyncTargetInfo` | 更新（凭据可选更新） |
| `sync.target.remove` | `{target_id, delete_state_db?}` | `{}` | 删除目标 |
| `sync.target.test` | `{target_id}` | `{ok, latency_ms, message?}` | 连通性/认证测试 |
| `sync.run` | `{target_id}` | `{started: true}` | 立即同步（运行中则排队一次） |
| `sync.pause` / `sync.resume` | `{target_id}` | `{}` | 暂停/恢复自动同步 |
| `sync.status` | `{target_id}` | `SyncStatus` | 当前阶段、进度、最近结果、错误、下次计划时间 |
| `sync.conflicts.list` | `{target_id}` | `ConflictRecord[]` | 冲突列表 |
| `key.export` | `{vault_id, out_path, protection, passphrase?, confirm_insecure?}` | `{path, checksum}` | 导出恢复密钥到指定路径（写到 daemon 指定的本地文件，不返回密钥） |
| `key.change_password` | `{vault_id, old_password, new_password}` | `{}` | 仅重包装主密钥 |
| `config.get` / `config.update` | 部分配置 | 完整配置 | 应用偏好 |
| `events.subscribe` | `{topics?: string[]}` | `{}` | 过滤事件（可选） |

**事件通知（服务端推送）**：

| 事件 method | 载荷 | 触发 |
|-------------|------|------|
| `event.vault` | `{vault_id, state, error?}` | 解锁/锁定/状态变化 |
| `event.mount` | `{mount_id, vault_id, status, mount_point, error?}` | 挂载状态变化 |
| `event.sync` | `{target_id, phase, progress?, result?, error?}` | 同步进度/完成/失败 |
| `event.conflict` | `{target_id, rel_path, conflict_path}` | 检测到冲突 |
| `event.toast` | `{level, title, message}` | 需要提示用户的系统/后台事件 |

### 3.3 错误码规范

`error.data` 含 `kind`（机器可读字符串）与可选上下文：

| JSON-RPC code | kind 示例 |
|---------------|-----------|
| -32001 | `INVALID_PASSWORD`、`VAULT_LOCKED`、`VAULT_ALREADY_EXISTS`、`NOT_FOUND`、`MOUNT_POINT_BUSY`、`MOUNT_DRIVER_MISSING`、`SYNC_AUTH_FAILED`、`KEY_FILE_INVALID`、`NAME_TOO_LONG` … |
| -32601 | 方法不存在 |
| -32602 | 参数无效 |
| -32603 | `INTERNAL`（日志记录详细错误，响应仅返回概要） |

UI 将 `kind` 映射为本地化文案；未知错误显示通用文案与错误 ID（便于查日志）。

## 4. `fileboxctl` CLI 设计

```
fileboxctl [--socket PATH] <command>

vault   create <name> <path>
        import <name> <path> --key <file>
        list | remove <vault_id>
mount   <vault_id> <mount_point> [--read-only]
unmount <mount_id>
status
sync    run <target_id>
        targets list | add | remove
key     export <vault_id> <out.fbkey> [--passphrase] [--no-passphrase]
        import-key <file> ...   # 或与 vault import 合并
        change-password <vault_id>
daemon  start [--foreground] | stop | ping | doctor
```

- 密码输入：交互终端隐藏输入；非交互可通过环境变量 `FILEBOX_PASSWORD` 或 `--password-stdin` 提供（不鼓励命令行明文参数，避免 shell history/进程列表泄漏）。
- `daemon start`：前台或后台拉起 detach；若 daemon 未运行，其他命令可选择提示并自动拉起（`--auto-start` 默认开启）。
- `doctor`：检查 daemon、Dokan/FUSE 驱动、挂载点、密钥导出文件完整性、同步目标连通性。

## 5. 日志

- 级别：error/warn/info/debug/trace；默认 info，GUI 设置页可调（重启生效或动态 reload）。
- 滚动：按天 + 保留 N 天/最大总大小（默认 7 天，50MB）；路径见目录表。
- 格式：`2026-12-22T08:00:00.123Z INFO filebox_daemon::mount: mounted vault=... at=X:`；支持可选 JSON 日志。
- 脱敏：绝不记录密码、主密钥、文件名明文（debug 级别仅记录密文相对路径或哈希前缀）；IPC 参数记录仅记录 method 名称与耗时，不记录密码字段。
