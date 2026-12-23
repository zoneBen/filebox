# 13 M6 安全审查记录

审查范围：本仓库 0.2.0 里程碑代码（核心加密、挂载、IPC、daemon、Web 服务、同步、桌面外壳、打包脚本）。本记录为静态审查与自动化回归检查结果，不构成第三方密码学审计。

## 1. 密钥与敏感数据零化

| 项 | 结果 | 说明 |
|----|------|------|
| 主密钥/子密钥 | 通过 | `MasterKey`/`Subkeys` 使用 `Zeroizing`，未实现 `Clone`，`Debug` 脱敏；会话 Drop 自动清零。 |
| KDF 输出/解封密钥 | 通过 | `derive_kek`、`unwrap_master_key` 返回 `Zeroizing<[u8; 32]>`。 |
| 文件块明文缓存/内容密钥 | 通过 | `repo/file.rs` 的块缓存与 `content_key` 使用 `Zeroizing`。 |
| 恢复密钥导出/导入缓冲 | 通过 | `key_export` 内的解封密钥与明文 JSON 缓冲使用 `Zeroizing`；导出文件权限 0600（Unix）。 |
| 密码/口令请求字符串 | 部分 | IPC/Web 请求参数中的 String 在请求释放时正常释放，但 Rust 不保证普通 String 零化；已避免日志/磁盘持久化。后续可引入 `secrecy`/`Zeroize` 请求包装。 |
| 同步凭据 | 通过（Windows；回退保留） | 结果对象永不回传凭据；Windows 生产安装使用系统 Credential Manager（`filebox.sync`），`data/credentials.json` 仅作无 keyring/测试环境的 0600 回退，keyring 迁移后清空文件内容。 |

## 2. 日志与错误脱敏

- IPC `dispatch` 仅记录方法名与错误 kind；不记录请求 params。
- Web 错误信封仅含 `kind`/`message`/`request_id`，不返回内部路径或堆栈；内部错误固定为通用文案。
- 同步日志仅记录目标 id、操作类型、密文相对路径与错误文本；不记录 URL 中的凭据或密码/token。
- CLI 不通过命令行参数接收密码（环境变量或隐藏输入），避免 shell history/进程列表泄漏。
- 检查未发现硬编码密钥/凭据；`scripts/security-audit.sh` 包含生产库代码 debug 输出检查。

## 3. 路径遍历、保留名与符号链接

- 核心 `PlainRelPath::parse` / `validate_plaintext_name`：拒绝 `.`、`..`、`/`、NUL、空组件、`.filebox`、`.filebox-dir`、超长（>174 字节）；已有单元/属性测试。
- 本地扫描 `scanner_local`：跳过符号链接并告警；安全相对路径校验；临时文件只写目标同目录并随机命名。
- 同步引擎 `safe_join`：拒绝绝对路径、`..`、空组件、反斜杠与 NUL；对远端恶意路径忽略（测试 `sync_stability::malicious_remote_paths_are_ignored_without_touching_outside_root`）。
- WebDAV/FTP/SFTP 后端拒绝 `..`/`.`/空段；SFTP 初始信任服务器主机密钥（无 known_hosts 校验，列为后续加固）；FTP 明文传输密码，仅建议内网或优先 SFTP；URL 使用标准编码；WebDAV href 解码后剥离配置前缀，不信任服务器路径。
- 冲突副本文件名清洗标签字符并限制总字节数（160），避免编码后超长。
- Linux 挂载点规范化与重复检测；Windows 保留设备名由 Windows 文件系统/VFS 平台层限制（核心允许合法的 POSIX 名称；建议用户避免 Windows 保留名）。

## 4. 本地 IPC 与 Web 服务

- Unix UDS socket 权限 0660，目录 0750/0700；`accept()` 通过 `SO_PEERCRED` 校验对端为 daemon 用户、root 或 daemon 主组/附加组成员（Linux 读取 `/proc/<pid>/status` Groups），其余拒绝；修复了此前 0600 与文档“加入 filebox 组使用 CLI”不一致的问题。
- Windows 命名管道：按用户/域哈希生成端点名，不允许网络远程；管道第一实例锁防止重复 daemon。
- Web 服务仅回环绑定（配置更新与启动双重校验）；token 32 字节 CSPRNG、常量时间比较、0600 文件；会话 Cookie HttpOnly+SameSite=Strict、12h 滑动过期、登出/重启失效；登录失败退避与 5 次锁定 5 分钟。
- 所有修改类 API 要求 JSON Content-Type 与 `X-FileBox-Request: 1`（CSRF）。
- 安全响应头：CSP（无 unsafe-eval；仅 style unsafe-inline）、nosniff、DENY、no-referrer、Permissions-Policy；请求体 1 MiB；静态资源编译内嵌，无任意文件读取。
- 测试覆盖：静态资源/安全头、CSRF 拒绝、401 会话、错误 token、WebSocket 鉴权、上传导入、非回环配置拒绝。

## 5. Tauri 桌面外壳

- capabilities 仅 `core:default` + `dialog:default`；无 shell/fs/宽泛 opener 权限。
- CSP 限制脚本/连接源并添加 `form-action 'none'; base-uri 'none'; object-src 'none'`。
- `open_path` 仅接受已存在的绝对路径并用固定程序（explorer/xdg-open）启动，无 shell 拼接。
- Rust 层不接触密钥/密文；RPC 错误仅以 kind/message 返回前端。
- 打包新增 `externalBin` sidecars（`fileboxd.exe`/`fileboxctl.exe`）及 NSIS 当前用户安装 hook：仅写入/删除 HKCU Run 项，不需要管理员权限。

## 6. 依赖与供应链

- TLS 使用 rustls + webpki roots（不依赖系统 OpenSSL）；SQLite 使用 rusqlite bundled；无动态加载外部脚本。
- 新增 `deny.toml` 用于 `cargo deny check`（advisories/yanked/licenses/sources）；`scripts/security-audit.sh` 提供本地审查入口。由于构建环境未预装 `cargo-deny`/`cargo-audit`，发布前需在 CI 或维护者环境实际执行并保存结果。
- 依赖锁文件（`Cargo.lock`、`pnpm-lock.yaml`）已入库；CI 使用 `--locked`/`--frozen-lockfile`。

## 7. 结论与后续

- 未发现 CRITICAL 级问题；密码学 HIGH 项“大文件 GCM nonce 跨块复用”已在 0.2.0 修复（文件格式 v2：nonce 绑定 chunk_index 并保留 v1 读取/升级）。同步凭据已接入 Windows Credential Manager；普通 IPC 密码 String 的即时零化仍作为已披露的低优先级边界。
- 发布前需完成：真实 Linux/Windows 环境安装包冒烟、`cargo deny check` 执行、代码签名（可选）、浏览器/桌面手工走查。
