# 05 云同步设计（WebDAV / FTP / SFTP 自动双向同步）

> **核心约束：远端（WebDAV / FTP / SFTP）上存储的始终是加密后的密文文件**。加密在本地完成，同步引擎只搬运密文目录树；远端服务/云端看不到任何文件名与内容的明文，也无需理解加密格式。本地 ↔ 远端双向同步的两个方向均以密文为单位。

## 1. 目标与原则

1. 将**本地密文库根目录**（仅密文文件与 `.filebox-dir`）与远端目录（WebDAV、FTP 或 SFTP）自动双向同步；**上传的是密文，下载的也是密文**，解密只发生在本地挂载层。
2. 同步层只处理密文文件与 metadata 文件，**不接触密钥与明文**：云端零知识。
3. 冲突不丢数据：双方修改时保留本地版本，远端版本另存为冲突副本并产生通知。
4. 幂等、可重试、崩溃可恢复：以远端/本地实际状态 + 本地同步基线库为准，任何中断后重新扫描即可收敛。
5. 排除内部目录，避免把同步状态/临时文件同步上去。

## 2. 术语与模型

| 术语 | 说明 |
|------|------|
| Vault Root | 本地密文库根目录（被同步的根） |
| Remote | 远端同步目标，表示为 `RemoteBackend` 实例 + 根前缀 |
| Base | 上次成功同步记录的指纹（路径 → local hash / remote etag / kind） |
| 扫描 | 分别列出本地与远端完整文件树（相对路径、大小、mtime、etag/hash、类型） |
| 计划 | 基于 local/remote/base 三方的操作集合：Upload / Download / DeleteLocal / DeleteRemote / MkDirLocal / MkDirRemote / Move* / Conflict |

同步方向总是 **本地 ↔ 远端双向**，以 vault root 为根。

## 3. 同步触发

1. **手动**：GUI 点击“立即同步”或 `fileboxctl sync run`。
2. **定时**：默认每 5 分钟（可配 `interval_secs`，0 表示关闭）。
3. **本地变更事件**：VFS 写入/删除/重命名后 daemon 发出 `PathChanged`；同步调度器 20 秒防抖后触发增量扫描（持续修改会重置计时，v1 可退化为全量扫描 + hash 缓存优化，见 §6）。
4. **网络恢复**：daemon 检测网络变化/上次失败后按指数退避重试（5s → 10s → … → 5min 上限）。
5. **启动时**：daemon 启动且 vault 解锁后执行一次同步（可配置）。

同一 `(vault_id, remote_id)` 同步任务全局互斥（`Mutex`/队列），不允许并发执行；正在同步时的新触发合并为“完成后立即再跑一次”。

## 4. RemoteBackend 抽象

```rust
#[async_trait]
pub trait RemoteBackend: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn capabilities(&self) -> Capabilities;  // atomic_move, etag, mtime, md5, directories...
    async fn list_all(&self, root: &str) -> Result<Vec<RemoteEntry>, SyncError>;
    // 或提供 list_dir 递归由 scanner_remote 完成
    async fn stat(&self, path: &str) -> Result<Option<RemoteEntry>, SyncError>;
    async fn download(&self, path: &str, dest: &Path) -> Result<(), SyncError>;
    async fn upload(&self, path: &str, src: &Path, size: u64) -> Result<RemoteEntry, SyncError>;
    async fn mkdir(&self, path: &str) -> Result<(), SyncError>;
    async fn delete(&self, path: &str, is_dir: bool) -> Result<(), SyncError>;
    async fn r#move(&self, from: &str, to: &str, overwrite: bool) -> Result<(), SyncError>;
    async fn ping(&self) -> Result<(), SyncError>;
}

pub struct RemoteEntry {
    pub path: String,         // 相对根路径，'/' 分隔
    pub kind: EntryKind,      // File | Dir
    pub size: u64,
    pub mtime: Option<SystemTime>,
    pub etag: Option<String>, // 优先使用 etag/content hash
    pub hash: Option<String>, // 可选内容哈希（如 sha256/md5，后端支持时）
}

pub struct Capabilities {
    pub move_supported: bool,
    pub etag: bool,
    pub md5: bool,
    pub conditional_requests: bool, // If-Match/If-None-Match 等
}
```

### 4.1 WebDAV 后端

- 依赖：`reqwest` + `quick-xml` 手动实现（或评估 `reqwest_dav`，但为保证可控性建议自实现薄封装）。
- 认证：Basic Auth（用户名/密码），HTTPS 强制默认（允许用户显式关闭用于自签/内网）；支持自定义根路径。
- 操作映射：
  - `list_all`：递归 `PROPFIND Depth: 1`（不依赖服务器支持 infinity）；解析 `D:multistatus`，提取 `href`、`getcontentlength`、`getlastmodified`、`getetag`、`resourcetype/collection`。路径 URL 编码/解码需严格处理。
  - `stat`：`HEAD` 或 `PROPFIND Depth: 0`。
  - `download`：`GET` 流式写临时文件；校验长度。
  - `upload`：`PUT` 流式请求体；上传前写 `<tmp-name>.filebox-part` 再 `MOVE` 到最终名（若服务器不支持 MOVE，可退化为直接 PUT；用 `Capabilities` 声明）。临时名加入排除规则，避免被扫描。
  - `mkdir`：`MKCOL`（中间目录逐级创建；已存在（405/301）视为成功）。
  - `delete`：`DELETE`；404 视为已删除。
  - `move`：`MOVE` + `Destination` header，`Overwrite: T/F`。
- 错误：HTTP 401/403 → `Auth`；404 → `NotFound`；409/423 → 可重试；5xx/超时 → 可重试（指数退避 + 抖动，最大重试次数可配）。
- TLS：`rustls`，校验证书；私有 CA 可通过系统证书库或后续配置。

### 4.2 FTP / SFTP 后端

- **FTP（`backend/ftp.rs`，suppaftp/tokio）**：登录后强制二进制传输；递归 `MLSD`（不支持时回退 `LIST` 解析），`SIZE`/`MDTM` 或列目录获取大小与修改时间；`MKD` 逐级建目录（已存在视为成功）、`STOR` 上传、`RETR` 流式下载、`DELE`/`RMD` 删除、`RNFR/RNTO` 重命名（覆盖模式先删除目标）、`NOOP` 探测。元数据无 etag/hash 时按 size+mtime 比对。
- **SFTP（`backend/sftp.rs`，russh + russh-sftp）**：SSH 密码认证 + `sftp` 子系统；认证/通道错误分类为 `Auth`/`Retryable`；`read_dir` 递归列举（跳过符号链接）、`metadata` 检查、`open`/`create` 流式读写、`create_dir` 逐级建目录、`remove_dir`/`remove_file`、`rename`（覆盖模式先删除目标）、`metadata` 探测。v1 首次连接接受所配置主机密钥（建议配置可信网络/服务器）。
- 两者都只传输密文文件与加密目录名；相对路径经统一规范化校验（拒绝 `..`、空段、反斜杠、NUL）。FTP 为明文传输（仅建议内网），公网优先 SFTP。

### 4.3 内存后端

`backend/memory.rs` / `filebox-testkit::mock_remote`：用于单元测试冲突、故障注入（随机失败、丢更新、只读等）。

## 5. 同步状态库（SQLite）

位置：应用数据目录，例如 `<data_dir>/sync/<vault_id>/<remote_id>.db`（**不在 vault-root 内**）。

```sql
PRAGMA journal_mode = WAL;

CREATE TABLE meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
); -- schema_version, remote_root, last_sync_at, vault_id, remote_id

CREATE TABLE base (
  rel_path TEXT PRIMARY KEY,      -- 相对 vault root，'/' 分隔
  is_dir   INTEGER NOT NULL,      -- 0/1
  local_hash  TEXT,               -- 基线内容指纹（sha256 of ciphertext）
  local_size  INTEGER,
  local_mtime INTEGER,            -- ms since epoch（仅参考）
  remote_etag TEXT,
  remote_size INTEGER,
  remote_mtime INTEGER,
  synced_at    INTEGER NOT NULL
);

CREATE TABLE pending_ops (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  op TEXT NOT NULL,           -- upload/download/delete_local/delete_remote/mkdir_local/mkdir_remote/move...
  rel_path TEXT NOT NULL,
  aux TEXT,                   -- JSON：new_path, conflict_name 等
  state TEXT NOT NULL,        -- planned | running | done | failed
  attempts INTEGER NOT NULL DEFAULT 0,
  last_error TEXT,
  created_at INTEGER NOT NULL
);

CREATE TABLE conflicts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  rel_path TEXT NOT NULL,
  conflict_path TEXT NOT NULL,
  detected_at INTEGER NOT NULL,
  resolved_at INTEGER,
  local_kept INTEGER NOT NULL DEFAULT 1
);
```

说明：

- `base` 仅存最近一次成功同步的基线（三方比较用），不需要完整历史。
- 基线内容指纹 `local_hash`：本地密文文件的 SHA-256（流式计算，大文件分块读取）；若远端提供可用 etag/md5 则同时存 `remote_etag` 作为快速路径，否则远端指纹用“大小 + mtime”近似或下载流式 sha256（可配置）。
- 所有 DB 访问用 `tokio::task::spawn_blocking` 或独立线程池封装 `rusqlite::Connection`；单写者。
- Schema 迁移：`meta.schema_version` + 顺序迁移脚本。

## 6. 扫描与变更检测

### 6.1 本地扫描

- 遍历 vault root，应用内置排除规则：
  - **跳过 `.filebox/` 整个目录**：`vault.json` 默认不同步（不同设备可使用不同 KDF 参数/密码包装，且主密钥相同；每台设备本地生成/导入自己的 `vault.json`）。远端根下不存在 `.filebox/`。
  - **包含每目录的 `.filebox-dir`**：目录结构解密必需（`dir_id`），必须随目录同步。
  - 跳过临时后缀 `*.filebox-part`、`*.filebox-tmp`；冲突副本按正式文件同步。
  - 系统垃圾文件（`Thumbs.db`、`.DS_Store`、`desktop.ini`、`~$*`）可配置排除（默认排除）。
- 新设备接入流程：空目录 + 导入恢复密钥（设置本地密码）→ 配置同步目标并拉取密文库 → 使用同一主密钥解密（详见 08 文档）。
- 输出 `LocalEntry { rel_path, is_dir, size, mtime, hash }`。
- 指纹策略：
  - 小/中文件（≤ 可配阈值，默认 4 MiB）：计算 SHA-256。
  - 大文件：仍计算 SHA-256（流式，性能可接受），同时维护 hash 缓存（路径+size+mtime_ns → hash，存 sync DB 或内存 LRU）避免每次全量重算。
- 写入中的文件：VFS 层在句柄 close 后产生变更事件；同步扫描若发现文件 mtime 很新（< 2 秒）可延迟本轮处理或依赖事件防抖。仍允许同步进行中读取（密文 chunk 写入非原子极端情况下可能读到半写损坏文件；v1 通过 close 后触发 + 扫描前静默期缓解）。

### 6.2 远端扫描

- 根前缀（用户配置的远端目录，如 `/filebox/backup`）下列举全部条目用于算法（v1 全量列举，减少复杂状态；大型云盘可后续按目录分片/缓存 etag）。
- 统一相对路径（去掉远端根前缀）。
- 远端排除同样跳过 `.filebox/`（若存在旧数据）与 `*.filebox-part` 临时文件；**但远端不应有 `*.filebox-part` 残留会清理**（清理规则：超过 24h 的临时文件删除）。
- 远端指纹：优先 etag（WebDAV 的弱/强 etag 直接比较字符串）；否则 `size:mtime` 近似（可能漏检远端内容变更但 mtime 变了；若 mtime 缺失则退化为逐次下载 hash——通过配置 `remote_hash_policy` 控制）。

## 7. 三向比对与决策

对每个相对路径 `p`（并集所有路径），设：
- `L`：本地当前条目（存在/类型/指纹/hash）
- `R`：远端当前条目
- `B`：基线条目（`base` 表）

判定局部变化：
- `local_changed = B 存在 ? (L 与 B 不同：尺寸/哈希/类型/存在性) : L 存在`
- `remote_changed = B 存在 ? (R 与 B 不同：尺寸/etag/类型/存在性) : R 存在`

（若 `local_hash == remote` 近似等价可直接视为一致；目录不比较内容。）

决策表（文件）：

| local_changed | remote_changed | 动作 |
|---|---|---|
| 否 | 否 | 无（若路径仅本地存在且已同步，不应发生） |
| 是（L 存在） | 否 | **Upload**：本地 → 远端 |
| 否 | 是（R 存在） | **Download**：远端 → 本地 |
| 是（L 存在） | 是（R 存在） | 内容是否相同？相同（哈希/大小相等）→ 仅更新基线；否则 → **Conflict** |
| 是（L 删除） | 否 | **DeleteRemote** |
| 否 | 是（R 删除） | **DeleteLocal** |
| 是（L 删除） | 是（R 删除） | 无，清除基线 |
| 是（L 删除） | 是（R 修改） | 冲突（编辑 vs 删除）：保留 R，下载到本地，标记冲突通知/或删本地意图冲突；策略：**远端修改优先恢复为本地**（不丢数据），并记录冲突提示用户已恢复。 |
| 是（L 修改） | 是（R 删除） | 冲突（修改 vs 删除）：**本地修改保留**并重新上传（不丢本地新数据）。 |

目录决策：

- 目录仅一方存在且另一方不存在：若该目录下存在需同步条目则创建；若基线显示目录被删除且对方无变更（且目录下所有内容也按规则删除/不存在）则删除空目录。
- 删除操作自底向上（先文件后目录）；创建自顶向下（先目录后文件）。
- 目录本身不参与内容冲突；rename 检测：v1 不做显式 rename 识别，按 `Delete + Create` 处理（内容哈希相同但路径变化时，若检测到相同 hash 的已删除+新路径，可作为优化直接远端 move；明确标记为可选优化，不影响正确性）。
- `remote` 的 `.filebox-dir` 与普通文件一样参与同步（其变化通常伴随目录创建）。

### 冲突处理

1. 冲突路径 `p` 的远端版本下载为 `<dir>/<stem>.conflict-<remote_name>-<YYYYMMDD-HHMMSS><ext>`（同目录；保留扩展名便于使用；若重名追加序号）。本地版本保持原名。
2. 将冲突副本纳入常规同步（上传到远端，使各端可见）；在 `conflicts` 表记录并推送 `sync.conflict` 事件（含路径与副本路径）。
3. 冲突副本是**加密文件**，只有解锁该 vault 的客户端能看明文；同步层仅按密文搬移/复制，无需解密。
4. 提供 GUI 冲突列表与“仅保留某一版本 / 保留两者”后续操作（v1：保留两者 + 通知，用户手动处理；后续可加一键清理）。

## 8. 执行计划

阶段划分（每阶段结束更新 `pending_ops` / `base`）：

1. **生成计划**：基于扫描与决策表得到有序操作列表：
   - 顺序：`MkDir`（按深度升序）→ `Download/Upload/ConflictDownload` → `Delete`（按深度降序）→ 记录基线。
   - 写 `pending_ops`（状态 `planned`）保证崩溃恢复可见。
2. **执行**：并发度限制（默认 2，可配）：
   - Upload：`TempFile`：将本地密文文件复制/直接流式上传为远端 `<name>.filebox-part` → 成功后 `MOVE` 到目标名（不支持 move 的后端直接 PUT 到最终名，并接受中断可能留下半文件——通过大小/哈希校验发现后重传）。
   - Download：下载到本地同目录 `<name>.filebox-part` → 校验大小（若远端有哈希则流式校验）→ `fs::rename` 原子替换目标。下载到已存在文件时覆盖前旧文件直接替换（本地未变更才下载，安全）。
   - Delete：执行并校验不存在。
   - MkDir：本地 `create_dir_all`；远端 `mkdir`（幂等）。
   - 每步完成后更新 `pending_ops.state = done`；失败记录 `last_error` 并按策略重试（可重试错误退避重试最多 N 次；认证/权限错误直接中止本轮并上报）。
3. **提交基线**：全部成功或部分失败时，对每个成功操作更新 `base`（路径级事务）；失败项保留不一致状态，下一轮扫描重新计算（幂等）。
4. **清理**：完成事件推送 `sync.progress` / `sync.completed { uploaded, downloaded, deleted, conflicts, errors }`。

### 幂等与崩溃恢复

- 同步过程任意中断后：重新执行扫描与三方比对即可正确收敛，因为远端与本地状态均无“隐藏提交”概念；临时文件被排除并清理。
- 若上传到最终名（无 move 能力）在中断后留下截断文件：下一轮扫描发现远端大小/hash 与 base 不同 → 判定 remote_changed，而本地未变 → 若本地有对应 base 且本地存在 → 实际上应为上传覆盖：需决策：本地未变、远端变化通常视为远端修改而下载，导致用截断文件覆盖本地！**防护**：对本地未变而远端变化且远端文件大小与 base 不一致时，若 `remote.size < base.size` 或哈希不匹配且本地内容仍等于 base（本地未改），按“远端损坏/半写”判断：优先用本地重新上传覆盖远端，而不是下载损坏文件。更严谨：所有上传使用临时文件 + 原子移动；对不支持 MOVE 的后端，上传前检查能力并启用“上传后回读大小校验，不匹配则删除远端并重试”；同时决策表补充：`L 未变、R 变化且 R 大小 < base 记录大小` → 视为 R 损坏（除非 base 标记为删除）。文档中明确此保护规则。
- 下载到临时文件再 rename，避免本地半文件。
- 状态库自身损坏：删除 DB 后重新建立基线需要“保守初始化”：当无基线时，若两侧都有同一路径且指纹不同，视为冲突（不静默覆盖）；仅一方存在则复制到另一方（可配置首次同步策略：保守/合并）。

## 9. 调度与并发

```rust
pub struct SyncScheduler {
    tasks: HashMap<SyncKey /*vault_id, remote_id*/, SyncTaskState>,
    event_rx: broadcast::Receiver<PathChanged>,
}
```

- 每个任务状态机：`Idle → Scanning → Planning → Executing → Idle`（含 `Error` 附带下次重试时间）。
- 触发合并：运行中收到触发 → 置 `rerun_requested = true`，当前轮结束后立即再跑。
- 全局网络并发限制（所有远端共享一个 semaphore，默认 4 个请求并发）。
- 进度事件节流：每完成文件或每 ≥ 500ms 推送一次汇总进度（避免事件风暴）。
- 同步暂停/恢复：设置 `paused` 标志（GUI 可切换），恢复后触发一次。
- 文件锁：同步引擎对本地文件路径加共享锁（与 VFS 写入协调）：同步读取本地密文时与 VFS 对同一路径的写入互斥（通过 `VaultSession` 的 path lock 表）；v1 通过事件防抖 + 扫描前检查 mtime 稳定（连续两次扫描大小/mtime 未变才处理）避免读取正在写入的大文件。

## 10. 配置模型

```toml
# 应用配置中每个同步目标
[[sync_targets]]
id = "uuid"
vault_id = "..."
name = "我的 NAS"
backend = "webdav"        # webdav | ftp | sftp
root = "/filebox/backup"  # 远端根前缀
enabled = true
auto_sync = true
interval_secs = 300
conflict_policy = "keep_both"   # v1 固定 keep_both
exclude = ["**/Thumbs.db", "**/.DS_Store"]
[backend.webdav]
url = "https://nas.example.com/dav"
username = "user"
# 密码不写明文配置文件：使用 OS keyring（keyring crate）或加密配置存储，见 06 文档
[backend.sftp]
host = "sftp.example.com"
port = 22
username = "backup"
# 密码存凭据文件/keyring
```

凭据存储：Windows 上同步账户密码保存在系统 Credential Manager（`filebox.sync`），可在 `config/credentials.json`（0600）仅保留空占位；其余平台/无 keyring 环境回退到 0600 的 `credentials.json`。GUI 表单仅显示“已保存/未保存”。

## 11. 测试要点

- 决策表单测覆盖上表所有组合（含删除/修改冲突及半写保护）。
- 集成测试用 `memory` 后端：随机操作序列（本地/远端增删改）+ 随机同步 → 最终两侧一致（无冲突时）；冲突时本地保留且副本出现。
- WebDAV 后端对 `wiremock`/`httpmock` 模拟服务器测试请求格式、XML 解析、错误重试。
- FTP 解析（MLSD/LIST）与 SFTP 路径校验单元测试；WebDAV 通过 axum 模拟服务器测试。
- 断点/崩溃模拟：执行到某步骤中断后重跑结果收敛；半写远端文件保护规则生效。


## 12. M5 实现说明

### 12.1 `crates/filebox-sync` 模块

```text
crates/filebox-sync/
├── Cargo.toml             # reqwest(rustls-tls+stream)、rusqlite(bundled)、quick-xml、async-trait、tokio-util 等
├── src/
│   ├── lib.rs
│   ├── error.rs           # SyncError：Auth/NotFound/Conflict/Retryable/Protocol/Config/InvalidPath/Io/Http/Database
│   ├── backend/
│   │   ├── mod.rs         # RemoteBackend trait、RemoteEntry、EntryKind、Capabilities
│   │   ├── webdav.rs      # WebDAV：PROPFIND/GET/PUT/MOVE/MKCOL/DELETE + XML 解析
│   │   ├── ftp.rs         # FTP：MLSD/LIST、RETR/STOR/MKD/RMD/RNFR/RNTO
│   │   ├── sftp.rs        # SFTP：russh 连接、目录递归、读写/删除/重命名
│   │   └── memory.rs      # 内存后端与测试辅助
│   ├── exclude.rs         # 内置排除（.filebox/、*.filebox-part/tmp、Thumbs.db、.DS_Store、desktop.ini、~$*）+ glob
│   ├── scanner_local.rs   # 本地密文树扫描、流式 SHA-256 指纹
│   ├── diff.rs            # 三向比对与决策表、目录计划、冲突命名、半写保护
│   ├── conflict.rs        # 冲突副本命名（<stem>.conflict-<label>-<YYYYMMDD-HHMMSS>[-n][.ext]）
│   ├── state.rs           # SQLite 状态库（meta/base/pending_ops/conflicts，WAL）
│   ├── transfer.rs        # 临时文件名（.filebox-tmp）、原子替换、重试与时间格式化
│   ├── scheduler.rs       # Backoff 指数退避辅助
│   └── engine.rs          # 扫描→规划→执行→提交基线；阶段/冲突事件回调
└── tests/
    ├── engine_memory.rs   # 内存后端集成测试（初始同步、双向变更、冲突、半写保护、删除、忽略内部文件）
    └── backends_http.rs   # axum 模拟 WebDAV/FTP/SFTP 服务端 CRUD 与认证测试
```

### 12.2 后端与传输要点

- **WebDAV**：仅 `https://` 或回环地址/显式 `allow_insecure_http` 的 `http://`；`PROPFIND Depth: 1` 递归列举，`Depth: 0` stat；解析任意前缀命名空间的 `multistatus`（href/collection/getcontentlength/getlastmodified/getetag）。路径段通过 `url::Url::path_segments_mut` 编码并拒绝 `..`；href 解码后剥离 base + remote root。上传先 `PUT` 到同目录短临时名 `.fb-<hex>.filebox-part` 再 `MOVE`（`Destination` + `Overwrite: T`），完成后 `stat` 回读真实 etag/mtime；`MKCOL` 从 base 起逐级创建 root 与子目录（405 视为已存在）。错误映射 401/403→Auth、404→NotFound、408/409/412/423/425/429/5xx→Retryable。
- **FTP（`backend/ftp.rs`）**：`suppaftp` tokio 客户端；连接超时 30s，`USER/PASS`、`TYPE I`；递归 `MLSD`（回退 `LIST` 解析 Unix/Windows 格式），`MKD` 逐级创建、`STOR`/`RETR` 流式传输、`DELE`/`RMD`、`RNFR/RNTO`、`NOOP`；传输字节数与预期不符按 `Retryable` 处理；无 etag/hash 使用 size+mtime。
- **SFTP（`backend/sftp.rs`）**：`russh 0.45` + `russh-sftp 2.4`；密码认证、`sftp` 子系统；`read_dir` 递归（跳过符号链接）、`metadata`、`open`/`create` 流式读写、`create_dir` 逐级创建、`remove_file`/`remove_dir`、`rename`；状态码 `NoSuchFile`→NotFound、`PermissionDenied`→Auth、`ConnectionLost/NoConnection`→Retryable。初始信任服务器主机密钥（后续可加 known_hosts 校验）。
- **同步方向与删除控制**：`SyncDirection::{Bidirectional, UploadOnly, DownloadOnly}`；单向模式跳过冲突生成，`delete_remote_missing_local`（向上）与 `delete_local_missing_remote`（向下）默认 false，勾选后对缺失一侧执行删除（文件与目录按深度顺序）。OpenList 后端已移除。单向模式在远端无内容哈希（WebDAV/FTP/SFTP）时以每个目标 SQLite 基线判断：本地与远端相对基线均未变化则只刷新基线、不重复传输；本地变化按源端覆盖，目标端变化按源端重新上传/下载。上传成功、受限配额延后（`deferred`）与失败操作均记录在目标状态库（`base` / `pending_ops`）中供后续轮次续传。
- 流式传输：下载流式写入临时文件并校验 Content-Length；上传使用 `ReaderStream` + `Content-Length`。所有操作不接触密钥/明文。

### 12.3 状态库与引擎

- 状态库路径 `<home>/data/sync/<vault_id>/<target_id>.db`，`PRAGMA journal_mode=WAL`、`busy_timeout=5s`；表结构按 §5 实现（`meta` 存 schema_version/vault_id/remote_id/remote_root/last_sync_at）。
- 本地扫描：按 `/` 归一化相对路径，跳过符号链接，流式 SHA-256 密文内容；排除 `.filebox/` 整目录、`*.filebox-part`/`*.filebox-tmp`、系统垃圾文件与用户 glob（`*`、`?`、`**/`）。
- 决策表：覆盖初始上传/下载、单边修改、双方修改（内容相同更新基线，否则冲突副本）、单边删除、修改 vs 删除（本地保留并重传 / 远端保留并恢复本地，均记录冲突）、目录创建/删除（目录操作按深度排序，删除先文件后目录）、文件/目录类型冲突（本轮记为错误，不覆盖数据）。远端半写保护：本地未变、远端大小小于基线大小 → 用本地重新上传修复；若远端提供可比较 sha256 指纹且与本地一致 → 只刷新基线。
- 冲突副本：`<dir>/<stem>.conflict-<sanitized_target>-<YYYYMMDD-HHMMSS>[-n][.ext]`（总字节上限 160），下载远端版本到副本并上传副本到远端，再上传本地版本覆盖远端原路径，使两侧都保留两份密文；`conflicts` 表记录 `local_kept`，并发出 `event.conflict`。
- 执行顺序：MkDirLocal/MkDirRemote（深度升序）→ 传输/冲突（按路径）→ 删除（深度降序）。每个操作写入 `pending_ops`（planned→running→done/failed，失败累计 attempts 并保存 last_error）；单操作失败计入 `errors` 并继续，认证失败提前结束本轮；未完成路径下轮按实际状态重新比对收敛。下载写同目录 `.filebox-tmp` 临时文件（含大小校验与哈希计算）后原子替换；永久文件不经过临时名。
- `SyncSummary` 字段：`uploaded/downloaded/deleted/conflicts/errors/scanned_local/scanned_remote/started_at/finished_at`；引擎通过 `SyncObserver` 发出阶段（scanning_local/scanning_remote/planning/executing）与冲突事件。

### 12.4 Daemon 集成（`sync_manager.rs`）

- 目标注册表 `<home>/config/sync_targets.json`；凭据当前实现写入 `<home>/data/credentials.json`（原子写，Unix 0600；**系统 keyring 接入留待 M6 安全加固**，接口层已隔离在 `CredentialsFile`）。RPC 结果仅返回 `has_secret` 与非敏感 `config`（url/username 等），永不回传密码/token。
- RPC：`sync.targets.list`（按 `vault_id` 过滤，返回记录+运行状态）、`sync.target.add/update/remove`、`sync.target.test`（实时 ping 返回 `{ok,latency_ms,message?}`）、`sync.run`（排队/运行中合并）、`sync.pause`/`sync.resume`、`sync.status`、`sync.conflicts.list`（读状态库，Unix 时间转 RFC3339）。HTTP API（`filebox-web`）对应 `/api/sync/targets...` 路由。
- 每个目标一个后台 worker（`Weak<AppState>`，随 daemon 启动）：手动 Run 立即执行；定时按 `interval_secs`（0 关闭）；挂载 VFS 的 `VfsEventSink` 将本地路径变更防抖 20 秒后触发（持续变更会重置计时）；`auto_sync=false`/`paused=true` 时不自动触发（手动 Run 仍可执行）；Resume 立即触发一次；运行期间新触发在轮次结束后合并为一次重跑。状态机 `idle/queued/running/error` + `phase/progress/result/error/paused`，阶段与完成/失败发布 `event.sync`，冲突发布 `event.conflict`；错误日志仅记录目标 id/路径/错误文本，不记录凭据。
- 删除保险箱前若仍有同步目标会被拒绝（`VAULT_HAS_SYNC_TARGETS`）；删除目标可选择同时删除状态库（含 -wal/-shm）。
- 当前限制：启动后首次定时同步按 `interval_secs` 计时（不额外立即全量同步；GUI 保存时默认“保存后立即同步”）；远端残留的过期 `.filebox-part` 会扫描时忽略但尚未自动清理超过 24h 的旧临时文件。

### 12.6 账户共享、失败重试与每日上传配额

- **共享同步账户**：连接信息与凭据抽象为 `SyncAccountRecord`（`config/sync_accounts.json`，不含密码）与 `credentials.json`（按 account id 存储，0600）。`SyncTargetRecord.account_id` 引用账户；远端根目录、同步方向、间隔、排除规则、删除策略、启用开关与每日上传配额保留在每个目标上。多个目标的 `.filebox` 状态库与挂载同步互不影响。旧版把 `backend/config/secrets` 内联在目标中的 `sync_targets.json` 会在首次加载时自动迁移（相同后端+配置+凭据合并为一个账户）并清理旧目标凭据键。账户 API：`sync.accounts.list` / `sync.account.add` / `sync.account.update` / `sync.account.remove` / `sync.account.test`（HTTP `/api/sync/accounts...`）；仍被目标引用的账户拒绝删除（`SYNC_ACCOUNT_IN_USE`）。
- **传输重试与失败续传**：单操作使用指数退避（默认 5 次重试，500ms 起，仅 `Retryable` 错误），失败写入 `pending_ops`（`state='failed'` + `last_error` + `attempts`）且不推进基线，下轮按实际状态重新比对自动续传。worker 在整轮失败（含部分操作失败 `errors>0`）后按 15s、30s…上限 15min 的指数退避自动重试并更新 `next_planned_at`；认证/配置错误同样退避重试，成功后清零失败计数。部分失败时状态置为 `error` 并保留最近结果，界面可在修复网络后看到错误并在下次重试自动恢复。
- **每日上传配额**：目标选项 `daily_upload_limit_bytes`（0 表示不限，界面支持 MB/GB 输入）按 UTC 日统计**成功上传的密文字节**（含冲突副本上传），计数持久化在目标状态库 `meta`（`quota_day` / `quota_used_bytes`）。执行上传前按操作所需总字节预检；超出剩余配额的操作记为 `pending_ops.state='deferred'` 并写入原因，不计错误、不推进基线，其它下载/删除操作照常执行；次日 UTC 0 点计数自动归零后重新同步。worker 遇到 `deferred>0` 时把下次运行安排在 UTC 午夜后（+5s）。`SyncSummary` 新增 `deferred`/`uploaded_bytes`/`quota_used_bytes`，界面显示今日上传量、延后上传数量与提示。
- **前端**：Sync Tab 新增共享账户面板（新增/编辑/删除/测试连接，显示被多少目标使用）；添加/编辑目标向导先选择已有账户（或内联新建账户），其余字段为挂载级参数，并新增每日上传配额输入（MB/GB，0 为不限）；目标卡片显示账户名、今日上传量与延后提示。
- **远端索引（`.filebox-index.json`）**：远端同步根目录下维护一个保留的索引快照（JSON，`version=1`，条目为远端密文相对路径/类型/大小/mtime/etag，不含明文或凭据；扫描与上传均排除该文件，不会作为保险箱文件同步）。单向同步（UploadOnly / DownloadOnly）优先读取该单文件构建远端视图，避免每轮递归 `PROPFIND`/`LIST`；索引缺失、损坏、版本不识别或超大（>64 MiB）时自动回退完整远端扫描。上传/删除/冲突/建目录成功后，单向或双向轮次会尽量刷新索引（失败仅告警，不使同步轮次失败）；DownloadOnly 不写远端。为防止陈旧索引误删本地，DownloadOnly 且开启 `delete_local_missing_remote` 时，对基线中缺失于索引的路径先用 `stat` 向远端确认后再决定删除。本地 SQLite 状态库仍按设备独立，不随文件同步，保存基线、失败 `pending_ops` 与配额延后记录。

### 12.5 前端 Sync Tab

- `stores/sync.ts` 缓存各 vault 的同步目标/状态/冲突；`SyncTab` 展示目标卡片（后端/Mode 徽标、状态、上次同步、最近结果统计、运行进度条与当前路径、错误）、操作（立即同步、暂停/恢复、测试连接、编辑、删除确认、冲突列表）。
- 添加/编辑向导：名称、后端（WebDAV / FTP / SFTP）、远端 URL 或服务器地址+端口、远端根目录、用户名、密码（编辑留空保持原凭据）、同步方向（双向 / 仅向上 / 仅向下）与对应删除选项、自动同步开关、启用开关、间隔秒数、排除规则、保存后立即同步。
- `bootstrap` 监听 `event.sync`（失败 toast + 刷新）与 `event.conflict`（警告 toast + 刷新）；`SyncTab` 以 1.5s 间隔刷新状态以显示进度/结果。

- **损坏/孤立条目容错**：本地/远端扫描会跳过并告警没有 `.filebox-dir` 的孤立空密文目录（避免被上传、写入 `.filebox-index.json` 或在其它设备重建）；单文件损坏/无法解密的目录条目不会中断父目录枚举或导致虚拟磁盘整体无法打开。
