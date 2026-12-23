# 04 虚拟磁盘与 VFS 挂载

## 1. 目标

- 将已解锁的 `VaultSession` 以普通文件系统形态挂载到系统：
  - Windows：Dokan2（盘符如 `X:` 或空目录挂载点）。
  - Linux：FUSE3（挂载点目录，`fuser` crate）。
- 两个平台共享同一套路径解析、缓存、句柄、并发与错误映射（`filebox-mount`），平台 crate 只做回调翻译与挂载生命周期。

## 2. 分层

```
Dokan callback / FUSE callback
        │  (平台错误码)
        ▼
filebox-mount-fuse / filebox-mount-win      # 翻译层
        │  (VfsOps trait, 同步接口)
        ▼
filebox-mount::VfsOps
  ├── id.rs      Inode 映射表（ino ↔ 明文相对路径）
  ├── cache.rs   属性缓存 / 目录项缓存
  ├── handle.rs  句柄表 + 每文件互斥
  ├── locking.rs 路径级锁（rename/delete/create 与读写互斥）
  └── ops.rs     业务编排
        │
        ▼
filebox-core::repo （路径加密、目录树、chunk 文件 IO）
        │
        ▼
磁盘上的密文目录
```

## 3. 核心数据结构

```rust
/// 平台无关文件属性
pub struct FileAttr {
    pub ino: u64,
    pub size: u64,           // 明文大小（由密文头与长度推算）
    pub blocks: u64,         // 512B 块数，按明文大小计算
    pub atime: SystemTime,
    pub mtime: SystemTime,
    pub ctime: SystemTime,
    pub crtime: SystemTime,
    pub kind: FileKind,      // File | Directory | Symlink(不支持)
    pub perm: u16,           // 默认 0o644 / 0o755，受 umask 影响有限
    pub nlink: u32,          // 目录 2，文件 1
    pub uid: u32,
    pub gid: u32,
}

pub enum FileKind { File, Directory }

/// 句柄：由 open/create 创建
pub struct OpenHandle {
    pub ino: u64,
    pub path: PlainRelPath,       // 明文相对路径
    pub file: FileSession,        // core 的随机读写句柄（含脏块、读写位置由平台维护）
    pub flags: OpenFlags,         // read/write/append/truncate
    pub dirty: bool,
}
```

- ino 分配：`IdMap` 维护 `ino <-> PlainRelPath` 双向映射；根 ino 固定为 1。路径与 ino 在句柄打开期间稳定；rename 后更新映射（同一 ino 换路径）；delete 后 ino 进入延迟回收（引用计数归零后释放）。
- 句柄表 `DashMap<u64 /*fh*/, Arc<Mutex<OpenHandle>>>`，`fh` 由平台分配或自增。
- 每文件一把锁（`Mutex<OpenHandle>`），保证同文件并发读写串行；不同文件可并行。
- 目录操作（create/rename/unlink/mkdir/rmdir）获取路径父目录锁，避免与同目录查找/枚举竞争；锁顺序固定为“父目录锁 → 文件锁”，防死锁。

## 4. VfsOps 接口设计

同步方法（FUSE/Dokan 驱动线程池调用；内部 core IO 可能阻塞，适配层线程池大小可配）：

```rust
pub trait VfsOps {
    fn lookup(&self, parent: u64, name: &str) -> Result<FileAttr>;
    fn getattr(&self, ino: u64) -> Result<FileAttr>;
    fn readdir(&self, ino: u64) -> Result<Vec<DirEntry>>;
    fn open(&self, ino: u64, flags: OpenFlags) -> Result<u64 /*fh*/>;
    fn read(&self, fh: u64, offset: i64, size: u32) -> Result<Vec<u8>>;
    fn write(&self, fh: u64, offset: i64, data: &[u8]) -> Result<u32>;
    fn flush(&self, fh: u64) -> Result<()>;
    fn fsync(&self, fh: u64) -> Result<()>;
    fn release(&self, fh: u64) -> Result<()>;
    fn create(&self, parent: u64, name: &str, flags: OpenFlags, mode: u16) -> Result<(FileAttr, u64)>;
    fn mkdir(&self, parent: u64, name: &str, mode: u16) -> Result<FileAttr>;
    fn unlink(&self, parent: u64, name: &str) -> Result<()>;
    fn rmdir(&self, parent: u64, name: &str) -> Result<()>;
    fn rename(&self, parent: u64, name: &str, new_parent: u64, new_name: &str, flags: RenameFlags) -> Result<()>;
    fn truncate(&self, fh_or_ino: Target, size: u64) -> Result<()>;
    fn setattr(&self, ino: u64, changes: SetAttr) -> Result<FileAttr>;
    fn statfs(&self) -> StatFs;
}
```

- `rename` flags：处理 `RENAME_NOREPLACE` / `RENAME_EXCHANGE`（v1 支持 NOREPLACE；EXCHANGE 返回 `ENOSYS`/不支持，Dokan 语义映射见下）。
- `setattr`：支持 size、mtime/atime（文件属性写入底层密文文件，v1 无法隐藏 mtime，见 03 限制）、perm（仅保存到内存/背板扩展，v1 不持久化权限则忽略并记录 debug 日志；建议至少合法接受）。
- `statfs`：返回总空间（底层卷）与已用/可用（底层卷），块大小 4096。

### 特殊路径规则

- 根目录 `ino=1`，名称为空。
- 明文视图隐藏 `.filebox/` 和 `.filebox-dir`；lookup/readdir/create/unlink 对这些名字返回 `ENOENT` 或 `EINVAL`（create 返回 `EACCES`）。
- 文件大小基于密文头校验后的计算（打开文件时校验，缓存 attr）。

## 5. 读写与缓存策略

### 5.1 读取

1. `open` 时 `core::repo::file::FileReader` 读取并校验 40B 文件头（校验 `header_mac` 与 chunk_exp），按需缓存文件头与少量热点块（LRU，默认 64 块/文件，可配）。
2. `read(offset, size)`：跨 chunk 拼接；若读超出 EOF，截断至 EOF 返回短读；返回空表示 EOF。
3. 读路径直接调用 `pread` 密文 chunk 并解密；遇到解密错误 → 整次 read 返回 `EIO`（已返回的部分数据不返回，避免半包错误——实现时先组装到缓冲，失败整体报错）。

### 5.2 写入

1. `write(offset, data)`：
   - 校验 offset ≥ 0、无溢出；允许在 EOF 之后写（中间补零块）。
   - 对每个目标 chunk：从 `FileSession` 的脏块表或磁盘读取旧明文 → 应用修改（可只改部分字节，但 v1 总是重加密整块）→ 生成新 `nonce_seq` → 加密 → 写入密文文件对应偏移（`pwrite`）。
   - 文件扩展时写入新 chunk；文件缩小由 truncate 处理。
2. **write 立即落密文文件**（不做延迟写，保证进程崩溃前尽量一致），但更新 file size 与 attr 缓存；`flush/fsync` 调 `sync_data`/`sync_all`。
3. 写入后通过 `event_cb` 发出 `PathChanged { rel_path, kind }`（防抖在 daemon 同步调度器处理）。
4. 打开方式含 `O_APPEND` 时，由适配层保证每次 write 前定位到 EOF（串行化于文件锁内）。

### 5.3 属性/目录缓存

- 属性缓存 TTL 默认 1s（可通过配置 `attr_ttl_ms` 调整）；任何本进程写/改名/删除立即失效对应条目。
- 目录项缓存：`readdir` 每次真实扫描（保证外部同步写入可见），或短 TTL 缓存 + 变更事件失效；v1 采用 **readdir 直接扫描 + attr 短缓存**，避免外部同步导致视图陈旧。
- 对于外部（同步引擎）修改密文目录：同步完成后 daemon 调用 `VfsOps::invalidate_all()`（若已挂载且关联该 vault），清空属性缓存与 ino 路径映射中不存在的条目。

### 5.4 句柄与打开文件

- `open` 不立即加载全部内容，仅持有 `FileSession`（内含 `File` 句柄、文件头缓存、chunk LRU、dirty 标记）。
- 多句柄打开同一文件：共享同一个底层 `Arc<Mutex<FileState>>`，保证块缓存与文件头一致；引用计数归零时丢弃。
- 删除已打开文件：Unix 语义允许继续读写（密文文件保持打开）；v1 简化：Windows 上因共享锁拒绝删除/重命名会由 Dokan 处理；Unix 上 unlink 后底层密文文件删除，已打开句柄继续操作会导致数据丢失——因此 v1 采用**延迟删除**：句柄引用计数 > 0 时标记 `PendingDelete`，最后一个句柄 release 时执行 `remove_file`；期间 readdir 隐藏该条目。
- Windows 说明：目录内存在已打开文件时重命名该目录受 Windows 文件共享语义限制，可能返回 `PermissionDenied`（拒绝访问）；核心层按原样映射，Linux 上同一操作可正常完成并同步重映射打开句柄与延迟删除记录。

### 5.5 崩溃一致性

- chunk 重写包含“新 nonce_seq + 新密文 + 新 tag”一次性写入（4116 字节以内，单次 pwrite）；若在写入中途崩溃，可能得到半写 chunk → 读取时 GCM 校验失败报错并提示文件损坏（不静默返回错误数据）。
- 可选的写时重命名整文件方案代价高，v1 不采用；通过定期备份/同步远端 + 冲突副本降低风险。后续版本可引入 `sync_all` 策略与写日志。
- 元数据操作（create/mkdir/rename）顺序：
  - create 文件：写完整 40B 头后 flush → 创建条目即完成（无索引需更新）。
  - rename：仅 `fs::rename` 密文路径（同一父目录或跨目录均直接移动密文文件，无需重加密），必要时先创建目标父目录（跨目录 rename 已由平台保证目标父存在）；覆盖已存在目标按平台语义先删除/替换（Unix `rename` 原子覆盖；Windows 先确保目标可删再 move）。
  - unlink：`remove_file` 密文文件。
  - rmdir：仅当目录为空（除 `.filebox-dir`）→ 删除 `.filebox-dir` 后删目录；非空返回 `ENOTEMPTY`。

## 6. FUSE 适配（Linux）

- 实现采用 `fuser 0.23`（纯 Rust 实现，不链接 libfuse；运行时通过系统 `fusermount3` 挂载/卸载，安装包依赖 `fuse3`）。
- `fuser` 多线程会话（默认 4 个工作线程）；`fuser::Filesystem` 回调经 `filebox-mount-fuse` 转换为 `VfsOps` 调用。
- 本地开发/挂载调试：`scripts/dev-mount-linux.sh <vault-root> <mount-point>`（驱动 `examples/mount_dev.rs`，密码通过 `FILEBOX_PASSWORD` 或终端无回显输入）。
- 支持的 FUSE 操作：`lookup, getattr, setattr, readlink(ENOSYS), mkdir, unlink, rmdir, rename, open, read, write, flush, release, fsync, opendir, readdir, releasedir, statfs, create, access, init, destroy`。
- `access`：根据只读挂载/读写挂载与权限位简化处理（读写挂载全部允许，只读挂载拒绝 W_OK）。
- 挂载参数：`FSName=filebox`、`Subtype=filebox`、`DefaultPermissions=false`、`AutoUnmount=true`、可选 `AllowOther`（受 `/etc/fuse.conf` 限制，默认关闭）与只读 `RO`。
- 卸载：`fuser::Session::unmount()` 或调用 `fusermount3 -u`；daemon 收到卸载请求时触发 destroy → flush 所有句柄 → 释放会话。
- 权限/UID：默认使用当前用户 uid/gid；v1 不持久化文件权限属主。

## 7. Dokan 适配（Windows）

- 实现采用 `dokan 0.3.1`（Dokan2 0.3.1+dokan206 封装，链接系统 `dokan2.dll`，运行时依赖已安装的 Dokan2 驱动）。驱动检测检查 `System32\drivers\dokan2.sys` 与 `System32\dokan2.dll`，缺失时返回 `MOUNT_DRIVER_MISSING`。
- 挂载后由 `filebox-mount-win` 将 Create/Read/Write/Find/Delete/Move/GetInfo/SetInfo/SetEndOfFile/SetAllocationSize/SetFileTime/DiskFreeSpace/Volume/Cleanup/Close 回调转换为 `VfsOps`；挂载参数设置 `CASE_SENSITIVE` 与只读 `WRITE_PROTECT`，文件索引使用 VFS inode，卷标默认 `FileBox`、序列号由 `vault_id` 前 4 字节派生。
- Windows 真机 Dokan 挂载读写/重命名/删除/只读/卸载由 `crates/filebox-daemon/tests/mount_integration.rs` 覆盖。
- 挂载参数：`MountPoint = "X:\"` 或空目录；`Options = FILEBOX`（自定义文件系统名 `FileBox`）；`Timeout` 默认 60s；分配单元大小 4096；`WriteProtection` 对应只读挂载。
- 需要实现的核心回调：
  - `create_file`：路径归一化（`CreateOptions` 区分目录/文件、打开/创建/覆盖/追加、读写访问），返回句柄与上下文。
  - `read_file` / `write_file`：offset、length、buffer；映射到 `read/write`。
  - `get_file_information` / `set_file_information`：属性大小时间；`set_file_information` 处理 truncate（AllocationSize/EndOfFile）、basic info（时间）。
  - `find_files`：readdir 模式匹配（支持 `*` 与 `?` 简单通配，Windows Explorer 依赖）。
  - `delete_file`：unlink/rmdir（按 `FILE_ATTRIBUTE_DIRECTORY` 区分）。
  - `move_file`：rename（含 replace flag）。
  - `cleanup` / `close_file`：flush、release（注意 Windows 语义：cleanup 在最后一个句柄关闭时发，close 在对象释放时发；两者都要释放句柄，避免泄漏，需按 Dokan 文档实现）。
  - `lock_file`/`unlock_file`：v1 返回 `STATUS_NOT_SUPPORTED` 或空实现。
  - `get_disk_free_space`：statfs。
  - `get_volume_information`：卷标 `FileBox`、序列号由 vault_id 派生。
  - `mounted` / `unmounted`：状态回调，更新 daemon 挂载状态。
- Windows 错误码映射：`ENOENT→STATUS_OBJECT_NAME_NOT_FOUND`、`EACCES→STATUS_ACCESS_DENIED`、`EEXIST→STATUS_OBJECT_NAME_COLLISION`、`ENOTEMPTY→STATUS_DIRECTORY_NOT_EMPTY`、`ENAMETOOLONG→STATUS_NAME_TOO_LONG`、`EIO/解密失败→STATUS_IO_DEVICE_ERROR` 等。
- 特殊考虑：
  - 文件名中的 `:` `*` `?` `"` `<` `>` `|` 由 Windows 层先行拒绝；加密核心不额外限制。
  - 隐藏系统文件（`.filebox-dir` 等）不暴露给 Explorer。
  - 盘符分配建议由用户选择（未占用盘符如 `X:`）；避免与已挂载盘符冲突。
  - 只读挂载通过 `WriteProtection` 实现。
  - Windows 上打开文件删除/改名语义由 Dokan 层结合 `FILE_SHARE_*` 处理，v1 简化：允许删除打开中的文件（延迟删除）或按平台默认拒绝，需在实现中明确并测试。

## 8. 挂载管理器与 daemon 交互

```rust
pub struct MountConfig {
    pub vault_id: String,
    pub mount_point: MountPoint,     // DriveLetter('X') | Directory(PathBuf)
    pub read_only: bool,
    pub allow_other: bool,           // Unix 可选
}

pub struct MountHandle {
    pub mount_id: String,
    pub vault_id: String,
    pub mount_point: String,
    pub started_at: SystemTime,
    pub status: MountStatus,          // Starting | Mounted | Unmounting | Stopped | Error(String)
    pub stop: Box<dyn FnOnce() -> Result<()> + Send>, // 或通过 channel/原子标志通知驱动循环退出
}
```

- 同一 vault 支持多个挂载点（v1 允许但文档建议 1 个），共享 `VaultSession` 与同一 `VfsOps` 实例（或每挂载独立实例，建议**每挂载独立 `VfsOps`** 共享 `Arc<VaultSession>`，避免句柄/inode 跨挂载点冲突；文件级锁需跨挂载点共享 → 在 `VaultSession` 内维护全局 path→file lock 表）。
- mount 操作流程：daemon 检查 vault 已解锁 → 校验挂载点可用 → 启动挂载适配（FUSE 会话线程 / Dokan 挂载回调）→ 注册 MountHandle → 推送 `mount.status` 事件。
- unmount：向适配层发停止信号 → 等待会话退出（超时强制）→ flush/释放全部句柄 → 移除注册 → 事件通知。
- daemon 优雅退出时逐一 unmount，确保密文写回完成。

## 9. 错误模型（VfsError）

```rust
pub enum VfsError {
    NotFound,          // ENOENT
    AlreadyExists,     // EEXIST
    NotADirectory,     // ENOTDIR
    IsADirectory,      // EISDIR
    DirectoryNotEmpty, // ENOTEMPTY
    PermissionDenied,  // EACCES/EPERM
    NameTooLong,       // ENAMETOOLONG
    InvalidName,       // EINVAL
    NoSpace,           // ENOSPC
    ReadOnly,          // EROFS
    Io(std::io::Error),// EIO
    Corrupt,           // 密文损坏 → EIO
    InvalidPassword,   // 主要发生在 unlock 阶段
    Unsupported,       // ENOSYS
}
```

平台适配 crate 负责 VfsError → errno / NTSTATUS 的完整映射表，并记录非预期错误日志（路径脱敏，仅 debug 记录密文相对路径）。

### 容量与大于 4 GiB 文件

- Windows 虚拟磁盘通过 `GetDiskFreeSpaceEx`（`fs2`）报告密文所在磁盘卷的真实总容量/可用空间；不再使用旧的固定 4 GiB 回退值（该值曾导致资源管理器仅显示 2 GiB 可用空间并阻止复制大文件）。
- 单个明文文件格式上限为 2^32 个 4096 字节 chunk = 16 TiB，实际可用大小取决于密文文件所在卷的剩余空间；VFS/ Dokan / FUSE / 同步传输均使用 `u64`/`i64` 偏移与分块流式读写，支持超过 4 GiB 的文件。
- 复制超大文件时请确保底层磁盘（例如 D:）有足够可用空间，同步时注意远端/每日上传流量配额。

### 忽略损坏条目

- 目录枚举时遇到无法解密文件名、非法明文名、非 UTF-8 密文名、符号链接、元数据读取失败，或子文件的密文头/子目录 `.filebox-dir` 校验失败时，会记录 warning 日志并跳过该条目，不使整个虚拟磁盘或父目录枚举失败；其它正常文件仍可访问。
