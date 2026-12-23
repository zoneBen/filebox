# FileBox 详细设计文档

FileBox 是一个跨平台（Windows / Linux）的**加密文件保险箱 + 虚拟磁盘挂载 + 云同步**工具：
将普通文件加密落盘为密文文件，通过虚拟磁盘以明文形式读写；挂载后的所有变更自动回写为密文；支持与 WebDAV / FTP / SFTP 自动双向同步；提供现代桌面界面与密钥导出恢复能力。

> 参考产品：cppcryptfs（加密卷 + 虚拟磁盘），但采用**自定义加密格式**与 **Tauri 现代界面**。

## 已确认的关键决策

| 决策项 | 结论 |
|--------|------|
| 加密格式 | 自定义新格式（不兼容 gocryptfs / cppcryptfs） |
| 界面形态 | 共享 Web 前端（React + TS）：**Linux 包不含桌面 GUI，使用 CLI + 浏览器访问 daemon 内置 Web UI**；**Windows exe 包含 Tauri 2 桌面外壳 + daemon + CLI** |
| 虚拟磁盘 | Windows: Dokan2；Linux: FUSE3；统一 VFS 抽象 |
| 同步 | 本地密文目录 ↔ 远端（WebDAV / FTP / SFTP）自动双向同步；**远端只存密文** |
| Linux 目录 | 所有默认运行/日志/配置/数据目录集中在 `/opt/apps/filebox/` 下；systemd 服务以专用用户 `filebox` 运行并默认开机自启 |
| 目标平台 | Windows 10+（x86_64）；Linux Ubuntu 18.04+ / CentOS 7+（deb、rpm、tar.gz） |
| 构建发布 | GitHub Actions：推送 `v*` tag 自动触发并发布 Release；支持 `workflow_dispatch` 手动触发 |

## 文档索引

| 文档 | 内容 |
|------|------|
| [01-architecture.md](01-architecture.md) | 总体架构、组件划分、进程模型、数据流 |
| [02-directory-structure.md](02-directory-structure.md) | Cargo workspace 与各 crate 目录结构、模块职责 |
| [03-crypto-format.md](03-crypto-format.md) | 自定义加密格式规范（密钥、文件名、文件内容、目录元数据） |
| [04-vfs-mount.md](04-vfs-mount.md) | VFS 抽象层、读写语义、缓存并发、Dokan / FUSE 适配 |
| [05-sync.md](05-sync.md) | 双向同步算法、冲突处理、WebDAV / FTP / SFTP 适配、状态库 |
| [06-daemon-ipc.md](06-daemon-ipc.md) | 守护进程职责、IPC 协议、配置与数据目录、日志 |
| [07-tauri-gui.md](07-tauri-gui.md) | Web UI 与 Tauri 桌面外壳（页面、交互、Web 服务与认证、前后端契约） |
| [08-key-management.md](08-key-management.md) | 密码、密钥层级、密钥导出/导入/恢复、改密 |
| [09-testing-delivery.md](09-testing-delivery.md) | 测试策略、CI 概览、发布检查 |
| [10-roadmap.md](10-roadmap.md) | 里程碑与任务拆分 |
| [11-packaging-ci.md](11-packaging-ci.md) | 各平台安装包规范、目录/服务约定、GitHub Actions 发布流程 |
| [12-user-manual.md](12-user-manual.md) | 用户手册：安装、首次使用、挂载、同步、密钥恢复、故障排查、隐私 |
| [13-security-review.md](13-security-review.md) | M6 安全审查记录与残余风险 |
| [14-release-checklist.md](14-release-checklist.md) | 发布前检查清单与安装包冒烟步骤 |

## 非目标（v1 明确不做）

- 不兼容 gocryptfs / cppcryptfs 密文格式。
- 不做 macOS 挂载驱动（核心层保持可移植，留扩展点）。
- 不做多用户共享同一保险箱的并发写协调。
- 不做明文目录树/缩略图云端预览。
- 不做文件版本历史（仅保留本地冲突副本与可选回收站）。
