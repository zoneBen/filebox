# 01 总体架构

## 1. 设计目标

1. **安全**：磁盘上只存在密文；密码学实现复用成熟 RustCrypto 组件；密钥零化；密文完整性可验证。
2. **透明**：用户通过虚拟磁盘以普通文件方式读写，加密/解密对应用透明。
3. **跨平台**：Windows（Dokan2）与 Linux（FUSE3）共用核心逻辑，平台差异隔离在两个挂载适配 crate。
4. **可同步**：密文目录是自包含的树形结构，可直接作为同步单元；同步引擎不在乎内容含义，仅同步密文。
5. **可恢复**：支持密钥导出/导入，即使丢失密码也可恢复数据。
6. **现代体验**：Tauri 桌面 GUI 管理保险箱、挂载、同步、密钥；同时提供 CLI 以便脚本化。

## 2. 总体架构图

```
┌─────────────────────────────────────────────────────────────────────┐
│                        表现层 (Clients)                             │
│  ┌───────────────────────┐  ┌──────────────────┐  ┌──────────────┐ │
│  │ apps/desktop (Tauri)  │  │ apps/web (浏览器) │  │ fileboxctl   │ │
│  │ Windows 桌面外壳       │  │ Linux/任意平台    │  │ CLI          │ │
│  └───────────┬───────────┘  └────────┬─────────┘  └──────┬───────┘ │
│              │ IPC (UDS/NamedPipe)   │ HTTP/WS (loopback)│         │
│              └───────────────────────┴───────────────────┘         │
│                                 ▼                                   │
│  ┌─────────────────────────────────────────────────────────────┐    │
│  │                crates/filebox-daemon (fileboxd)              │   │
│  │  会话/挂载/同步/配置/事件 + 内置 Web 服务(filebox-web)        │   │
│  └───────┬─────────────────────┬──────────────────────┬────────┤    │
│          │                     │                      │         │
│          ▼                     ▼                      ▼         │
│  ┌───────────────┐    ┌─────────────────┐    ┌────────────────┐ │
│  │ filebox-core  │    │ filebox-mount   │    │ filebox-sync   │ │
│  │ 加密格式/仓库  │◄──►│ VFS 抽象/操作层   │    │ 同步引擎/后端   │ │
│  │ 密钥/配置      │    │  ┌────────────┐ │    │ WebDAV/FTP/SFTP│ │
│  └──────┬────────┘    │  │win: Dokan  │ │    └───────┬────────┘ │
│         │             │  │unix: FUSE  │ │            │          │
│         ▼             │  └────────────┘ │            ▼          │
│   ┌───────────┐       └────────┬────────┘      ┌────────────┐   │
│   │ 磁盘密文库 │◄───────────────┘               │ 远端云存储(密文)│ │
│   └───────────┘                                └────────────┘   │
└─────────────────────────────────────────────────────────────────────┘
```

### 组件职责

| 组件 | 职责 | 不负责 |
|------|------|--------|
| `filebox-core` | 密钥派生与封装、密文格式、目录树映射、文件随机读写、保险箱配置、密钥导出 | 挂载、网络、UI |
| `filebox-mount` | 平台无关 VFS 操作层（路径解析、句柄、缓存、属性、并发锁），定义 `VfsOps` | 驱动回调细节 |
| `filebox-mount-win` | Dokan2 回调 → `VfsOps`；盘符挂载/卸载 | 核心逻辑 |
| `filebox-mount-fuse` | fuser 回调 → `VfsOps`；挂载点/卸载 | 核心逻辑 |
| `filebox-sync` | 扫描差异、三向决策、冲突处理、传输、状态库；`RemoteBackend` + WebDAV/FTP/SFTP | 加解密 |
| `filebox-ipc` | IPC 消息类型（请求/响应/事件）、传输层（UDS / Named Pipe） | 业务逻辑 |
| `filebox-web` | 内置本机 Web 服务：静态前端资源、HTTP API（映射到 daemon 能力）、WebSocket/SSE 事件、token 会话认证 | 加密算法细节 |
| `filebox-daemon` | 生命周期编排：加载配置、打开保险箱、启动挂载、调度同步、向客户端推事件、托管 Web 服务 | 加密算法细节 |
| `filebox-cli` | 命令行入口，可作为 IPC 客户端或离线直接调用 core | UI |
| `apps/web` | 共享 Web 前端（React + TS），供 daemon 内置 Web UI 与 Tauri 外壳复用 | 直接访问核心/密钥 |
| `apps/desktop` | Tauri 2 桌面外壳（Windows）：托盘、原生窗口、加载 `apps/web` 产物、连接 daemon | 直接做密文 IO（统一走 daemon） |

## 3. 进程模型

采用 **界面 + 后台守护进程（daemon）分离**：

- `fileboxd` 是唯一的业务执行者，持有密钥材料、文件句柄、挂载与同步任务，并内置 Web 服务（仅监听回环地址）。
- **Linux 发布包无桌面 GUI**：通过 `fileboxctl` 与浏览器访问 `http://127.0.0.1:<port>`（daemon 内置 Web UI）操作；`fileboxd` 由 systemd 服务托管（专用用户 `filebox`，默认开机自启）。
- **Windows 发布包**：Tauri 2 桌面应用作为托盘外壳，启动时若检测不到 daemon 则自动拉起（带 `--autostart`）；退出 GUI 时默认 daemon 继续驻留运行挂载/同步，提供托盘“退出后台”选项。
- `fileboxctl` 也通过 IPC 操作 daemon；离线诊断命令（如密钥导出校验）可直接调用 core。
- IPC 为仅本机可访问：
  - Linux：`/opt/apps/filebox/run/fileboxd.sock`（开发/测试可用 `FILEBOX_HOME` 覆盖）；目录与 socket 受权限保护（socket 归属 `filebox:filebox`，0660）。
  - Windows：命名管道 `\\.\pipe\filebox-daemon-<user-sid-hash>`，限制当前用户访问。
- Web 服务：仅绑定 `127.0.0.1`（默认端口 24119 可配），通过本地 token 登录换取会话 Cookie；详见 07 文档。

### 为什么不把挂载放进 Tauri 进程

1. 挂载生命周期长于 GUI 窗口，关闭 GUI 不应卸载磁盘。
2. 支持纯 CLI / 无桌面环境服务器运行 FUSE 挂载与同步。
3. 便于后续把 daemon 注册为 systemd 用户服务 / Windows 计划任务或服务。

## 4. 核心数据流

### 4.1 读取流程（虚拟磁盘读文件）

```
App/Explorer Read(path, offset, len)
  → Dokan/FUSE 回调
  → mount adapter 转换为 VfsOps::read(ino/handle)
  → OpenFile 解密定位：offset → chunk_index
  → core: 读取密文 chunk（磁盘预读）→ AES-256-GCM 解密（校验 tag/AAD）
  → 返回明文（并填充页缓存）
```

### 4.2 写入流程

```
App Write(path, offset, data)
  → mount adapter → VfsOps::write
  → 找到/创建 OpenFile；明文 chunk 缓冲修改 → 标记 dirty
  → 立即或 flush/close 时重新加密该 chunk 并 pwrite 到密文文件
  → 文件长度变化时截断密文文件尾
  → core 发出 "Dirty path" 事件（防抖）→ daemon 通知同步调度器
```

### 4.3 打开加密保险箱

```
用户输入密码 → daemon 读取 <storage>/.filebox/vault.json
  → Argon2id(password, salt) → KEK
  → AES-256-GCM 解封 master_key
  → HKDF 派生 content_key / name_key / mac_key
  → 校验根目录 .filebox-dir 的 MAC 确认密钥正确
  → 创建 VaultSession（可挂在内存中，支持多挂载/多同步）
```

### 4.4 同步流程

```
触发（定时/文件变更防抖/手动/网络恢复）
  → 拿到 VaultSession 引用的密文根目录路径
  → local scan + remote scan
  → 与 sync.db 基线比对 → 生成操作计划
  → 执行上传/下载/删除/建目录（临时文件 + 原子重命名）
  → 更新 sync.db，推送进度事件；冲突生成冲突副本并通知 GUI
```

## 5. 存储布局（密文侧）

```
<vault-root>/                       # 用户指定的加密存储目录（同步/云盘目标）
├── .filebox/
│   └── vault.json                  # 保险箱配置（KDF 参数 + 包装后的主密钥）
├── .filebox-dir                    # 根目录元数据（dir_id + MAC），明文视图中隐藏
├── <enc("docs")>/                  # 加密目录名（base64url）
│   ├── .filebox-dir
│   └── <enc("report.pdf")>         # 加密文件内容
└── <enc("todo.txt")>               # 加密文件内容
```

- **明文视图**中只暴露用户目录项；`.filebox/` 与 `.filebox-dir` 被 VFS 隐藏并拒绝用户读写。
- 密文目录树与明文树一一对应，因此同步引擎只需按密文相对路径同步，不需要密钥。
- **远端（WebDAV / FTP / SFTP）上存储的始终是加密后的密文文件与 `.filebox-dir`**，不包含明文；`.filebox/vault.json` 默认不参与同步（每台设备本地生成/导入）。
- 同步状态库、缓存等**不放在 vault-root 内**，位于应用数据目录，避免被同步（见 06 文档）。

## 6. 关键设计取舍

| 取舍点 | 方案 | 理由 |
|--------|------|------|
| 密文文件自包含 | 文件头 + 分块 AEAD，无侧车文件 | 便于同步/移动/重命名；随机访问性能好 |
| 目录名/文件名加密 | AES-256-SIV 确定性加密 + 目录 dir_id 绑定 | 支持按名查找；绑定父目录防跨目录替换 |
| 元数据文件 | 每目录 `.filebox-dir`，MAC 保护 | 防止 dir_id 被替换导致名字混淆 |
| 不加密属性元数据 | 密文侧 mtime/size 沿用文件系统 | v1 简化；限制已在格式文档说明 |
| 同步以密文为单位 | 同步层不接触密钥 | 职责清晰、可独立测试；云端零知识 |
| 单一 daemon | 所有挂载/同步汇于一个进程 | 状态一致，便于管理；段错误隔离后续可再拆 |
| 分块 4 KiB | 与页大小匹配 | 随机小 IO 性能与密文膨胀平衡 |

## 7. 错误处理与安全基线

- 所有外部输入（路径、文件名、IPC 消息、远端响应、vault.json）在边界处校验；解析失败返回明确错误码。
- 密码学错误统一映射为 `CryptoError`，对外消息不泄露密钥材料；认证失败（tag/MAC 错误）必须拒绝返回数据。
- 密钥材料使用 `Zeroizing<[u8; 32]>` / `secrecy`，Drop 时清零；不写入日志、不 `Debug` 输出。
- 密钥派生与解封在 daemon 内存中完成；IPC 不传输主密钥（除显式导出命令要求输出到用户指定文件外）。
- 解密失败不得自动降级为明文；密文损坏返回 `EIO` 并记录路径与原因。
