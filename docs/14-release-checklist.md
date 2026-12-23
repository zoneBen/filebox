# 14 发布检查清单

发布版本由 GitHub Actions `release.yml` 构建：推送 `v*` tag 自动触发，或 `workflow_dispatch` 手动触发（可填版本号与是否创建 Release）。发布前逐项确认：

## 1. 版本与元数据

- [ ] 版本号符合 `MAJOR.MINOR.PATCH`；root `Cargo.toml` 与 `apps/desktop/src-tauri/tauri.conf.json` 版本一致；
- [ ] `CHANGELOG.md` 更新；`README.md` 与 `docs/12-user-manual.md` 中命令/路径与实现一致；
- [ ] 许可证文件 `LICENSE-MIT`/`LICENSE-APACHE`/`LICENSE` 存在并与 `Cargo.toml` 声明一致。

## 2. 质量与安全门禁

- [ ] `pnpm --dir apps/web install --frozen-lockfile && pnpm --dir apps/web build && pnpm --dir apps/web test` 通过；
- [ ] `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 通过；
- [ ] `cargo test --workspace` 在 Linux 与 Windows 通过（Windows 无 Dokan 时挂载测试应自动跳过；有 Dokan 机器上额外运行真实挂载测试）；
- [ ] `scripts/security-audit.sh` 执行：`cargo deny check` 或 `cargo audit` 无未处置高危漏洞；已复核 `docs/13-security-review.md` 残余风险；
- [ ] 无硬编码凭据、调试输出与敏感日志；`Cargo.lock` 与 pnpm lock 文件已提交；
- [ ] 前端构建产物未入库（`apps/web/dist` 忽略），Tauri sidecar 二进制未入库（`src-tauri/binaries` 忽略）。

## 3. 安装包构建产物（人工核对 Release 附件）

- [ ] `.deb`：`filebox_<version>_amd64.deb`、`filebox_<version>_arm64.deb`、`filebox_<version>_armhf.deb`
- [ ] `.rpm`：`filebox-<version>-1.x86_64.rpm`、`filebox-<version>-1.aarch64.rpm`
- [ ] `.tar.gz`：`filebox_<version>_linux_amd64.tar.gz`、`..._arm64.tar.gz`、`..._armv7.tar.gz`，包内含 `install.sh`、`uninstall.sh`、systemd 模板、`config.toml.example`、README/LICENSE 与 USER-GUIDE
- [ ] `FileBox_<version>_x64-setup.exe`（NSIS，含 `FileBox.exe`、`fileboxd.exe`、`fileboxctl.exe` sidecar）
- [ ] `SHA256SUMS` 包含以上全部构建产物且校验通过

## 4. 安装冒烟（虚拟机/干净环境）

### Linux（Ubuntu 22.04/20.04 + 至少一个旧版本如 18.04 容器；CentOS 7 容器可选）

- [ ] `apt install ./filebox_*_amd64.deb` 或 `rpm -i` 成功；服务 `fileboxd` active 且 `systemctl is-enabled fileboxd` 为 enabled；
- [ ] `/opt/apps/filebox/{bin,config,logs,run,data}` 存在，属主 `filebox:filebox`，`config`/`data` 为 0700；
- [ ] `fileboxctl doctor` 正常；`sudo -u filebox fileboxctl web-url` 输出 URL；
- [ ] 浏览器打开 Web UI 完成：创建保险箱 → 导出恢复密钥 → 解锁 → （若有 FUSE）挂载读写 → 卸载 → 修改密码；
- [ ] 以加入 `filebox` 组的普通用户执行 `fileboxctl vault list` 成功（重新登录后）；非授权用户连接 socket 被拒绝；
- [ ] tar.gz `install.sh --no-systemd` 与 `uninstall.sh` 在容器中验证幂等；`--purge` 清理数据与用户；
- [ ] `systemctl stop fileboxd` 优雅退出（卸载所有挂载、停止同步 worker）。

### Windows 10/11 x64

- [ ] 构建前 `pwsh -File scripts/prepare-dokan.ps1` 校验通过，安装包不含 WebView2 运行时（使用 `downloadBootstrapper`），体积增大约仅含官方 Dokan MSI；
- [ ] 干净 Windows 10/11 x64 虚拟机（未安装 Dokan2）：安装 `FileBox_<version>_x64-setup.exe`（当前用户，无需管理员）；开始菜单/桌面快捷方式与卸载项存在；`HKCU\...\Run` 写入 FileBox；安装目录含 `FileBox.exe`、`fileboxd.exe`、`fileboxctl.exe`、`dokan\Dokan_x64.msi`、`dokan\license.*.txt`；安装时弹出现有驱动的安装询问（可跳过，UAC 取消后安装仍应继续完成）；
- [ ] 跳过 Dokan 驱动后启动应用：`fileboxd` 能正常拉起（延迟加载不要求 `dokan2.dll`），创建/解锁保险箱、Web UI、同步可用；挂载给出驱动缺失指引；在「挂载」页点击「安装 Dokan2 驱动」完成 UAC 安装后可挂载盘符；
- [ ] 已安装 Dokan2 的机器：安装器不再提示安装驱动；可挂载盘符、读写/重命名/删除/只读挂载/卸载；重启提示仅在 msiexec 返回 3010/1641 或检测到未就绪时出现；
- [ ] 创建保险箱 → 导出 `.fbkey` → 导入恢复密钥到第二目录 → 解锁；Web UI 模式可通过 `fileboxctl web-url` 打开；
- [ ] 添加 WebDAV / FTP / SFTP 目标（或本地模拟服务），验证双向及仅向上/向下方向与删除选项→ 保存并同步 → 远端只出现密文字节（不含明文、不含 `.filebox/vault.json`）→ 第二设备导入密钥并同步看到明文；
- [ ] 卸载后 HKCU Run 项移除，`%LOCALAPPDATA%\FileBox\` 默认保留并提示。

## 5. 发布

- [ ] tag 推送后确认所有 job 通过，Release 附件齐全且 `SHA256SUMS` 正确；
- [ ] 如配置代码签名密钥，确认 exe 已签名；未签名时在 Release Notes 注明；
- [ ] 归档 `cargo deny`/`cargo audit` 结果与冒烟测试记录。
