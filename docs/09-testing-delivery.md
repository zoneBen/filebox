# 09 测试、交付与发布

## 1. 测试策略（目标覆盖率 ≥ 80%，核心加密与同步模块 ≥ 90%）

### 1.1 单元测试

| 模块 | 重点用例 |
|------|----------|
| crypto | Argon2 参数校验；主密钥包装/解封、AAD 篡改失败；HKDF 子密钥确定性；SIV 文件名往返/篡改/AD 不匹配；MAC 校验；恢复密钥序列化/导入各模式与校验失败 |
| format | 文件头 40B 编码/解析；MAC 校验；chunk 布局大小/明文大小计算（0、1、4095、4096、4097、多块、非法长度）；nonce 构造；超长名称 174/175 边界；非 UTF-8/非法 base64/版本错误 |
| repo | 创建/查找/重命名/删除/枚举；隐藏 `.filebox-dir`/`.filebox`；跨目录 dir_id 绑定；文件随机读写/跨块/截断/扩展/追加；空文件；错文损坏报错 |
| vault | create/unlock/lock 流程；错误密码；改密前后密文可读；import 各分支（新目录、空目录、已有 vault_id 匹配/不匹配、无 vault.json 但存在 dir_meta） |
| mount | VfsOps 语义（延迟删除、句柄共享、属性缓存失效、rename 语义、路径校验、错误映射）；平台错误码映射表 |
| sync | 三向决策表全组合；冲突副本命名（含重名与扩展名）；排除规则；半写远端保护；调度防抖/互斥/排队；状态库 CRUD 与迁移 |
| backends | WebDAV XML 解析与请求生成（axum 模拟）；FTP MLSD/LIST 解析；SFTP 路径校验；错误映射与重试分类 |
| ipc | 编解码、帧上限、未知方法、错误结构、客户端重连 |

### 1.2 属性测试（proptest）

- **格式随机读写**：随机生成操作序列（write/truncate/create/rename 等）对比 `Vec<u8>` 参考模型；任意偏移长度读取一致性。
- **篡改检测**：对任意密文文件随机翻转字节，打开/读取必返回错误（或对未修改块读取成功但不得静默返回错误明文——按 chunk 独立，翻转只影响对应 chunk）。
- **同步收敛**：随机生成本地/远端变更序列，混合同步调用；断言无冲突情形下最终两侧树一致且数据正确。
- **文件名编码**：随机合法 UTF-8 名称（≤174B）编码-解码往返；非法字符拒绝。

### 1.3 集成测试

- `filebox-testkit` 提供临时 vault fixture（固定密码、可控 KDF 参数降低测试耗时——测试专用低参数，生产默认强参数）。
- 同步集成：MemoryBackend + 故障注入（随机失败/网络中断/半写响应）后重跑收敛。
- 跨 crate：解锁 → 通过 `VfsOps` 写文件 → 直接用 core 读密文验证密文非明文 → 重开 vault 读回明文一致。
- 端到端挂载测试：
  - **Linux（CI）**：在带 `/dev/fuse` 权限的 runner（或 privileged 容器）上执行 `fuser` 挂载到临时目录，运行 `cargo test` 中的挂载用例：写入/读回/改名/删除/截断/大文件/多句柄；CI 不可用 fuse 时标记 `#[ignore]` 并在本地/WSL 运行。
  - **Windows**：Dokan 驱动需安装，无法在普通 hosted runner 稳定运行 → 放在 self-hosted runner 或本地脚本 `scripts/test-dokan.ps1`；无驱动环境运行单元与核心集成测试，挂载测试 `#[ignore]`。
- 手工验收清单（`docs` 或 `TESTING.md` 待实现阶段补充）：Explorer 复制大文件、Office 编辑保存、重命名目录、只读挂载、跨卷复制、卸载时有未关闭句柄等。

### 1.4 前端测试

- 组件/逻辑单测：Vitest + Testing Library（store、i18n、错误映射、表单校验）。
- 关键流程 E2E：Playwright（WebDriver 或 Tauri 驱动评估；v1 至少可在浏览器 mock IPC 下测试页面渲染与交互）。重点：创建向导、解锁错误提示、导出密钥二次确认、同步目标表单、连接断开横幅。
- 视觉/可访问性检查：手工对照与 axe（可选）；双主题截图人工审阅。

### 1.5 性能与基准

- Criterion 基准：4KiB 随机读写吞吐（小文件/大文件）、顺序大文件读写、名称加解密、目录枚举 1000 项；同步 diff 1 万文件规模。
- 验收基线（参考，环境相关）：顺序读写解密吞吐 ≥ 100 MB/s（SSD 本地）；4KiB 随机读延迟 < 1ms（不含驱动开销）；冷解锁时间（默认 KDF）符合交互预期（约 0.1–0.5s，视硬件）。
- 大文件（≥ 4 GiB）测试（本地/CI 可选）：流式读写、无 32 位溢出。

## 2. 静态检查与 CI

### 2.1 本地钩子/检查命令

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`（平台条件代码分别检查）
- `cargo test --workspace`（Windows 与 Linux 分别；macOS 不要求）
- 前端：`pnpm tsc --noEmit`、`pnpm lint`、`pnpm test`

### 2.2 CI 概览（GitHub Actions）

- `ci.yml`：push / PR 触发。矩阵运行 Linux + Windows：fmt、clippy、test（含前端 tsc/lint/vitest）；audit 检查（cargo audit / cargo deny / pnpm audit）。
- `release.yml`：推送 `v*` tag 自动构建全部发布包并创建 GitHub Release；支持 `workflow_dispatch` 手动触发。**构建矩阵、打包规范、目录与服务约定详见 [11-packaging-ci.md](11-packaging-ci.md)**。
- 平台专属 crate 用 `cfg(target_os)` 门控：`filebox-mount-win` 仅 Windows 构建，`filebox-mount-fuse` 仅 Unix 构建；daemon 按平台选择依赖。
- Linux 构建环境见 11 文档（为兼容 Ubuntu 18.04 / CentOS 7 的 glibc，在旧 glibc 容器中编译）。

## 3. 打包与发布（摘要，详见 11 文档）

| 格式 | 架构 | 兼容范围 | 内容 |
|------|------|----------|------|
| deb | amd64、arm64、armhf(armv7) | Ubuntu 18.04+ | daemon + CLI + 内置 Web UI + systemd 单元 + 安装/卸载脚本 |
| rpm | x86_64、aarch64(arm64) | CentOS 7+ | 同上 |
| tar.gz | amd64、arm64、armv7 | glibc 兼容 Linux | 二进制 + `install.sh` / `uninstall.sh` + systemd 模板 |
| exe (NSIS) | x86_64 | Windows 10+ | Tauri 桌面外壳 + daemon + CLI |

- Linux 默认根目录 `/opt/apps/filebox/`（`bin/ config/ logs/ run/ data/`），服务用户 `filebox`，systemd 单元 `fileboxd.service` 默认 enable 并启动。
- 版本号语义化 `MAJOR.MINOR.PATCH`，取自 tag `v*`；密文格式版本独立于软件版本（升级策略见 03、08 文档）。

## 4. 文档与发布清单

- 用户文档：安装（含 Dokan/FUSE 前置条件）、创建/打开保险箱、挂载使用、同步配置（WebDAV/FTP/SFTP 示例）、密钥导出与恢复、常见问题（忘记密码、驱动缺失、冲突处理、只读挂载）。
- 发布前检查：版本号、CHANGELOG、许可与第三方声明（cargo deny 检查）、无硬编码凭据/调试日志、测试全绿、安装包冒烟测试（虚拟机 Linux/Windows）。
- 安全提示固定写入文档与 UI：密钥/密码遗失无法恢复；恢复密钥离线保存；WebDAV 建议 HTTPS。


## 5. M6 增补测试与检查

- `crates/filebox-core/tests/large_file_streaming.rs`：4 MiB+ 多块文件随机读写与密文开销断言（防 32 位溢出与整文件缓冲回归）。
- `crates/filebox-sync/tests/sync_stability.rs`：30 轮确定性随机本地/远端增删改后收敛一致性；注入首个上传 Retryable 失败验证自动重试收敛；恶意远端 `../` 路径不逃逸根目录；文件/目录类型冲突仅报错不覆盖数据。
- 安全审查与发布清单见 [13-security-review.md](13-security-review.md)、[14-release-checklist.md](14-release-checklist.md)；本地检查脚本 `scripts/security-audit.sh`。
- CI：`.github/workflows/ci.yml`（前端 + Linux/Windows clippy/test）；发布工作流见 [11-packaging-ci.md](11-packaging-ci.md) §8。
