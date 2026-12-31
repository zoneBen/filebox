# 12 用户手册：安装、使用、同步与故障排查

> 适用版本：FileBox 0.1.x。设计细节见 [README 索引](README.md)。

## 1. 运行环境与前置条件

| 平台 | 支持范围 | 挂载依赖 | 界面 |
|------|----------|----------|------|
| Windows 10+ x64 | NSIS 安装包 exe | Dokan2 驱动（可选，仅挂载需要；安装包已内置并在安装时提示安装） | Tauri 桌面应用（托盘）+ `fileboxctl` CLI |
| Ubuntu 18.04+ | `.deb` (amd64/arm64/armhf)、`.tar.gz` | `fuse3` / `fusermount3`（仅挂载需要） | 浏览器访问 daemon 内置 Web UI + `fileboxctl` |
| CentOS 7+ | `.rpm` (x86_64/aarch64)、`.tar.gz` | `fuse3` / `fusermount3`（仅挂载需要） | 同上 |

不需要挂载也可以使用加密保险箱与云同步功能。

## 2. 安装与卸载

### 2.1 Linux

所有默认运行、配置、日志、数据目录均在 `/opt/apps/filebox/` 下：

```text
/opt/apps/filebox/
├── bin/fileboxd, fileboxctl
├── config/config.toml, vaults.json, sync_targets.json, web.token
├── logs/
├── run/fileboxd.sock, web.port
└── data/sync/<vault_id>/<target_id>.db, credentials.json
```

**deb / rpm**：

```bash
sudo apt install ./filebox_<version>_amd64.deb     # 或 rpm -i / yum localinstall
```

安装脚本会创建专用系统用户/组 `filebox`（nologin）、初始化目录权限、在 `/etc/fuse.conf` 中启用 `user_allow_other`（如缺失）、安装并启动 `fileboxd.service`（systemd 开机自启）。

**tar.gz**：

```bash
tar -xzf filebox_<version>_linux_amd64.tar.gz
cd filebox_<version>_linux_amd64
sudo ./install.sh                    # 可选: --prefix /opt/apps/filebox --no-systemd --no-start --no-fuse-conf
```

安装脚本会把执行者加入 `filebox` 组（需要重新登录生效），也可以使用 `sudo -u filebox fileboxctl ...`。

**卸载**：

- deb/rpm 卸载默认保留 `/opt/apps/filebox/{config,data,logs}` 与 `filebox` 用户，避免误删密文与同步状态；
- 彻底清理请先确认已备份/不再需要数据，再手工删除 `/opt/apps/filebox` 与 `filebox` 用户，或使用 tar.gz 的 `sudo ./uninstall.sh --purge`。

### 2.2 Windows

1. 运行 `FileBox_<version>_x64-setup.exe`，按当前用户安装到 `%LOCALAPPDATA%\Programs\FileBox\`；
2. 安装包内置官方 Dokan2 驱动安装程序（Dokany v2.3.1）。安装时会检测驱动，如未安装则询问是否现在安装（弹出 UAC 管理员确认，可跳过）；安装完成后如提示需重启，请重启 Windows 再挂载；
3. 也可跳过驱动安装先使用保险箱与云同步；之后在桌面应用的「挂载」页或挂载对话框中点击 **安装 Dokan2 驱动** 一键安装；
4. 安装器会写入当前用户登录自启动项（`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`），启动 `FileBox.exe` 托盘；卸载时自动移除（不卸载已安装的 Dokan2 驱动）；覆盖安装/卸载前安装器会自动结束正在运行的 `FileBox.exe` 并请求 `fileboxd` 优雅退出（先卸载挂载，失败时强制结束），避免 `fileboxd.exe` 被占用而无法替换或删除；
5. 数据目录：`%LOCALAPPDATA%\FileBox\`（`config\`、`logs\`、`data\`、`run\`）。卸载默认保留用户数据；
6. 安装包不内嵌 WebView2 运行时以保持体积小巧：Windows 10/11 通常已随 Edge 自带，缺失时安装器会联网下载并运行 WebView2 Bootstrapper（离线环境请预先安装 WebView2 Runtime）；MSVC 运行库 DLL 会随程序目录一并安装，无需单独安装 VC++ Redistributable。

Windows 桌面外壳会在连接不到 daemon 时自动拉起同目录的 `fileboxd.exe`（由安装器作为 sidecar 一并安装），并维护本地命名管道连接。

## 3. 首次使用：创建保险箱与恢复密钥

1. 打开 Web UI（Linux：运行 `fileboxctl web-url` 打开输出链接；Windows：启动 FileBox 托盘应用）：
   - 浏览器模式首次打开需要输入 Web Token；`fileboxctl web-token` 可查看当前 token；带 `?token=` 的链接会自动登录一次并从地址栏清除 token；
2. 在引导页选择 **创建新保险箱**：输入名称、存储目录（Linux 下通常是 `filebox` 用户可读写的目录，如 `/opt/apps/filebox/data/vaults/<name>` 或管理员预先 chown 的目录）、密码与 KDF 强度；
3. 创建成功后立即使用 **导出恢复密钥** 向导：推荐使用独立恢复口令保护，保存为 `.fbkey` 文件并离线备份；
4. 之后在保险箱详情页可执行：解锁/锁定、挂载/卸载、修改密码、再次导出恢复密钥、移除注册（可选删除磁盘数据）。

### 打开已有保险箱 / 导入恢复密钥

- **打开已有保险箱**：填写已有密文库根目录路径并输入原密码（`vault.register` + `vault.unlock`）；
- **导入恢复密钥**：浏览器模式上传本机 `.fbkey` 文件（不会上传到云端），Tauri 模式选择本地文件；填写恢复口令与新密码，会在目标目录重建本地 `vault.json` 配置（不覆盖已有密文与新目录的初始目录元数据）；新设备可先导入密钥再配置同步拉取密文库。

## 4. 挂载使用（虚拟磁盘）

### Linux（FUSE3）

前提：安装 `fuse3`（提供 `fusermount3`），`/etc/fuse.conf` 含 `user_allow_other`（安装包脚本已处理），挂载点目录存在且运行 `fileboxd` 的 `filebox` 用户有读写权限：

```bash
sudo -u filebox fileboxctl mount <vault_id> /mnt/filebox-docs
# 可选只读: --read-only；允许其他本地用户访问: --allow-other
fileboxctl unmount <mount_id>
fileboxctl status            # 查看保险箱与挂载状态
```

默认文件属主由配置 `mount.default_uid/default_gid`（默认 1000/1000）决定，可在设置页或 `config.toml` 中调整。

### Windows（Dokan2）

1. 在详情页点击 **挂载**，从下拉列表选择可用盘符（如 `Z:`）或目录（也可选择“自定义路径”手动输入），可选只读；上次成功挂载的位置会保存在保险箱记录中，下次打开挂载对话框默认选中；若提示挂载点已被占用，重新选择其他盘符/目录即可；
2. 挂载页与挂载对话框会显示 Dokan2 驱动状态：未安装时点击 **安装 Dokan2 驱动**（将弹出 UAC 管理员确认，使用随安装包内置的官方 MSI 静默安装；需要重启时请按提示重启）。若跳过，仍可正常使用保险箱、Web UI 与云同步；
3. 若提示缺少驱动（`MOUNT_DRIVER_MISSING`），按上一步安装驱动后重试；也可手动安装 [Dokan2](https://dokan-dev.github.io/)；
4. 资源管理器中像普通磁盘一样读写，所有操作实时以密文回写；卸载前请关闭占用文件。

挂载点上的明文仅通过驱动在内存中呈现，磁盘上始终是密文；`vault.json` 位于 `.filebox/` 下且不参与同步。

## 5. 云同步（WebDAV / FTP / SFTP）

同步以整个保险箱密文库根目录为单元，**远端只保存密文文件与 `.filebox-dir` 目录元数据**，不包含 `.filebox/vault.json`，也不上传任何明文或密钥。

### 5.1 同步账户与添加 WebDAV 目标

同步连接地址与凭据抽象为可复用的 **同步账户**（同步 Tab 顶部“同步账户”面板）：一个账户可以被多个同步目标共用，目标之间仍各自保存远端根目录、同步方向、间隔、排除规则、删除策略和每日上传流量上限。在面板中可新增、编辑（密码留空保持不变）、测试连接或删除账户；仍被目标使用的账户不能删除。也可在添加目标的向导里选择“新建同步账户…”一次性创建。

在保险箱详情页 **同步** Tab 点击 **添加同步目标**：

| 字段 | 说明 |
|------|------|
| 名称 | 目标显示名称（也用于冲突副本文件名） |
| 同步账户 | 选择已有共享账户，或向导内新建（WebDAV 地址、用户名/密码等连接信息保存在账户中） |
| 远端根目录 | 例如 `/filebox/backup`，会自动逐级创建；不同目标可指向同一账户下不同目录 |
| 自动同步间隔 | 默认 300 秒；填 0 关闭定时同步（仍可手动立即同步） |
| 每日上传流量上限 | 单位可选 MB/GB，填 0 表示不限；只统计上传到云端的密文字节，达到上限后当天剩余上传自动延后，次日 UTC 0 点继续 |
| 排除规则 | 每行/逗号分隔，支持 `*`、`?` 与 `**/` 前缀，如 `**/Thumbs.db` |

WebDAV 地址例如 `https://nas.example.com/dav`（远端需 HTTPS；明文 HTTP 仅允许回环地址，或输入 `http://` 地址时勾选“允许 HTTP 明文连接”用于可信内网）。

### 5.2 添加 FTP / SFTP 目标

- **FTP**：新建账户时选择 `FTP`，填写服务器地址（如 `ftp.example.com`）、端口（默认 21）、用户名（可留空使用 `anonymous`）与密码；支持主动服务器拒绝时自动回退 MLSD/LIST 解析。FTP 为明文协议，仅建议在内网或搭配加密隧道使用，公网优先选择 SFTP。
- **SFTP**：选择 `SFTP`，填写服务器地址、端口（默认 22）、用户名与密码；首次连接信任服务器主机密钥（v1 不做 known_hosts 校验，请确认网络环境可信）。
- 远端根目录与 WebDAV 相同（默认 `/filebox/backup`，自动逐级创建）；凭据只在保存账户时提交，编辑账户时密码留空表示保持原凭据。

### 5.3 同步方向与删除策略

向导中可选择三种同步方向：

| 方向 | 行为 | 缺失文件删除选项（默认不删除） |
|------|------|-------------------------------|
| 双向同步（默认） | 三向合并：本地/远端单边修改同步到另一端；双方同时修改产生冲突副本，修改与删除冲突保留有数据的一方 | 沿用双向删除传播；冲突不会丢数据 |
| 仅向上同步（本地为准 → 云端） | 本地文件覆盖远端；本地新增/修改上传，不下载远端修改 | 可勾选“本地不存在的文件同时在云端删除”（默认关闭：保留云端独有文件） |
| 仅向下同步（云端为准 → 本地） | 远端文件覆盖本地；远端新增/修改下载，不上传本地修改 | 可勾选“云端不存在的文件同时在本地删除”（默认关闭：保留本地独有文件） |

一对方向模式不产生冲突副本；如远端/本地存在同名但类型不同（文件 vs 目录）时本轮报错且不覆盖数据，需要人工处理后重试。

### 5.4 触发、状态与冲突

- **手动同步**：目标卡片上的“立即同步”；保存目标时默认勾选“保存后立即同步”；
- **定时同步**：按 `interval_secs` 自动运行；挂载点发生变更后防抖 20 秒自动触发（持续修改会重置计时，`auto_sync` 开启时）；
- **暂停/恢复**：暂停后不自动同步（手动仍可执行）；恢复会立即触发一次；
- **状态**：卡片显示阶段（扫描本地/远端、规划、执行）、进度条、当前相对路径、最近结果（上传/下载/删除/冲突/错误/延后上传计数）以及今日上传流量/上限；
- **失败重试与续传**：传输操作自动指数退避重试（默认 5 次）；整轮或部分操作仍失败时记录到目标状态库 `pending_ops`（保存失败原因与次数）、不推进基线，worker 按 15 秒起、最长 15 分钟的指数退避自动续传；网络恢复后会自动把剩余文件补齐，也可手动“立即同步”；
- **每日上传配额**：目标可设置每日上传流量上限（例如 2 GB）；达到上限后，超出的上传操作记为延后（`deferred`）并保留在待办中，下载/删除不受影响，次日 UTC 0 点配额清零后自动继续上传；目标卡片会显示“今日上传：已用 / 上限”和延后提示。
- **冲突**：双方修改同一文件时保留本地原文件，并把远端版本另存为 `<name>.conflict-<target>-<YYYYMMDD-HHMMSS>[-n][.ext]`（本地与远端各一份，均为密文）；修改 vs 删除时优先保留有数据的一方并记录冲突。在“查看冲突”中可看到冲突路径与保留方向。冲突副本不会自动清理，请人工核对后删除多余版本。

共享账户存储在 `config/sync_accounts.json`，目标配置在 `config/sync_targets.json`，同步基线/冲突记录/每日配额计数在 `data/sync/<vault_id>/<target_id>.db`（仅本机保存，不同步到云端）；账户凭据当前保存在 `data/credentials.json`（0600，见安全限制）。旧版本中内联在目标里的配置和凭据会在首次启动时自动迁移为共享账户。远端同步根目录会额外保存一个隐藏的 `.filebox-index.json` 索引文件（仅密文相对路径与文件元数据，用于单向同步加速，下载同步优先读取它，损坏/缺失自动回退完整扫描），请勿手动编辑或删除。

### 5.5 多设备使用建议

1. 设备 A 创建保险箱并导出恢复密钥；
2. 设备 A 同步到远端；
3. 设备 B 新建空目录 → 导入恢复密钥（设置本机密码）→ 添加同一远端目标并同步，即可看到明文文件；
4. 各设备修改后定时或手动同步；避免两台设备同时离线修改同一文件（会产生冲突副本，但不会丢数据）。

## 6. 密钥、密码与恢复

- **密码策略**：新建保险箱、导入恢复密钥设置的新密码、修改密码与恢复密钥口令至少 8 个字符、最多 1024 字节，避免仅空白；Argon2id 默认 64 MiB / 3 次 / 并行度 1，普通与高级模式上限为内存 1 GiB、迭代 16、并行度 16（且内存 ≥ 8×并行度）；旧版本创建的短密码保险箱仍可正常解锁；
- **修改密码**：仅用新密码重新包装主密钥，不重新加密已有文件；所有设备各自修改本地密码即可（`vault.json` 不同步）；
- **恢复密钥 `.fbkey`**：包含被密码/口令包装的主密钥与 vault_id；导出需要解锁保险箱；默认文件名为 `<vault_id>.fbkey`；可带恢复口令或显式确认无口令导出；
- **忘记密码**：用 `.fbkey` + 恢复口令在新目录导入恢复密钥，然后重新配置同步拉取密文；若既无密码又无恢复密钥，数据不可恢复；
- **多设备改密**：在其他设备导入旧恢复密钥或使用原密码解锁；改密不会影响同步；
- **信任本机（开机自动解锁并挂载）**：在设置页勾选“信任本机（开机自动解锁并挂载上次的盘符）”并保存后，之后每次创建、导入或解锁保险箱（包括解锁对话框勾选“记住密码”）都会把解锁密码保存到本机凭据库（Windows 凭据管理器 `filebox.vault`；Linux/测试环境为 0600 的 `data/vault_secrets.json`）。守护进程开机自启动时（Windows 由托盘应用登录自启拉起，Linux 由 systemd 托管）会自动解锁这些保险箱并挂载上次成功使用的盘符/挂载点；未找到已保存密码或挂载失败的保险箱仅记录告警，不影响其它保险箱与启动。关闭该设置会清除全部已保存密码；启用前已解锁的保险箱需重新解锁一次；修改密码会同步更新已保存密码；移除保险箱会删除其保存的密码。

## 7. 故障排查

| 现象 | 排查与处理 |
|------|-----------|
| `fileboxctl` 报连接失败/权限拒绝 | 确认 `systemctl status fileboxd`；当前用户是否在 `filebox` 组并已重新登录；或使用 `sudo -u filebox fileboxctl ...`；同一时间只允许一个 `fileboxd` 实例（`run/fileboxd.lock`） |
| 浏览器访问 Web UI 401 | 运行 `fileboxctl web-url`（读取 `config/web.token` 与 `run/web.port`）重新获取链接；确认端口仅监听 `127.0.0.1`；多次输错 token 会触发 5 分钟锁定，稍后再试 |
| 挂载提示 `MOUNT_DRIVER_MISSING` | Linux 安装 `fuse3` 并确认 `fusermount3` 在 PATH；Windows 安装 Dokan2；`fileboxctl doctor` 可诊断服务/驱动 |
| 挂载点提示 `MOUNT_POINT_BUSY` / `VAULT_MOUNTED` | 先卸载已有挂载点；锁定或移除保险箱前必须卸载全部挂载 |
| 挂载点无法创建/权限错误 | 运行服务的 `filebox` 用户需对目录可写；`chown filebox:filebox <dir>` 或使用其子目录 |
| 挂载时有程序占用无法卸载 | 关闭打开该文件的程序后重试；Linux 可检查 `lsof`/`fuser`；仍失败可重启 `fileboxd`（会自动尝试卸载并清理挂载） |
| 目录中存在损坏/无法解密的文件或文件夹 | 挂载与目录列表会自动忽略并跳过这些条目（其它正常文件仍可访问），同时在 `logs/fileboxd.log` 中记录 warning；可搜索 `skipping` / `corrupt` / `undecryptable` 定位后手动处理损坏的密文条目 |
| 同步认证失败 `SYNC_AUTH_FAILED` | 检查 WebDAV/FTP/SFTP 的用户名/密码、服务器地址/端口与权限；编辑目标重新填入凭据 |
| 同步卡在错误或超时 | 检查网络与远端可用性；查看 `logs/` 或 `journalctl -u fileboxd`（不记录凭据）；修复后点击立即同步 |
| 仅向上/向下同步未按预期删除文件 | 两个删除选项默认关闭以保护数据；需要镜像删除时在目标向导中勾选对应选项后重新保存并同步 |\n| 同步出现大量冲突 | 确认多设备时钟正常，避免同时离线修改同一文件；冲突副本可人工比对后删除；可在同步目标中设置排除规则减少无关文件 |
| 创建文件提示名称过长/非法 | 明文名称上限 174 UTF-8 字节；禁止 `.filebox`、`.filebox-dir`、`.`、`..`、含 `/` 或 NUL |
| Windows 资源管理器无法打开某些名字 | 平台保留设备名（如 CON/NUL/COM1）由 Windows 自身限制，请改名使用 |
| 磁盘空间不足 | 检查 `df -h`；同步/密文临时文件（`.filebox-tmp`、`.filebox-part`）会在失败时清理或可安全删除 |
| 忘记 Web token | 管理员可删除 `config/web.token` 后重启 `fileboxd` 重新生成（会使旧 token 失效） |
| 需要重置全部服务状态 | 备份 `/opt/apps/filebox/config` 与 `data` 后，删除 `run/` 与 `logs/` 重启；不要随意删除 `vault.json` 或密文库 |

## 8. 隐私与数据位置

- 本地磁盘上只有密文、加密文件名、`.filebox/vault.json` 与 `.filebox-dir`；密码仅在解锁/创建时提交给本地 daemon，不写入磁盘或日志；
- Web UI 只通过 `127.0.0.1` 提供，登录后使用 HttpOnly + SameSite=Strict 会话 Cookie；token 保存在权限 0600 的 `config/web.token`；
- 同步远端仅包含保险箱根目录下的密文与目录元数据，不含 `.filebox/`；
- 日志不记录密码、密钥、token 或明文内容（相对路径仅指密文存储路径）；
- 本地状态：`config/sync_targets.json`、`config/vaults.json`、`data/sync/*.db`、`data/credentials.json`（0600）等位置见上文章节；
- 卸载前如需彻底移除数据，请确认备份后删除 `/opt/apps/filebox/`（或 Windows 的 `%LOCALAPPDATA%\FileBox\`）。

## 9. 升级与备份

- 升级：替换包/运行新安装器，配置与数据保留；首次启动若发现配置格式不兼容会报错而非静默覆盖；
- 备份：停止写入后复制整个密文库与 `/opt/apps/filebox/config`（或至少保存恢复密钥 + 密文库密文快照）；恢复时保持密文库目录结构与 `.filebox-dir` 完整；
- 同步状态库丢失时可删除目标状态库（删除目标时勾选删除状态库，或手工删除 `data/sync/<vault>/<target>.db`）后重新同步；存在基线缺失时会按保守策略将双方均有且内容不同的文件视为冲突，不会静默覆盖。
