# 11 打包规范与 GitHub Actions 持续交付

本文档定义发布构件的目录/服务约定、各安装包格式与 GitHub Actions 发布流程。

## 1. 总体约定

### 1.1 触发规则（`.github/workflows/release.yml`）

| 触发方式 | 行为 |
|----------|------|
| `push` tag 匹配 `v*`（如 `v1.2.3`） | 自动构建全部平台/架构安装包；生成校验和；创建 GitHub Release（tag 对应版本）并上传全部构件 |
| `workflow_dispatch`（手动） | 手动启动构建；输入可选 `version`（默认由 `Cargo.toml` 读取，形如 `0.0.0-dev.<run_number>`）、`publish_release`（默认 `false`；为 `true` 时创建 Release） |

- 版本号：`v1.2.3` → `1.2.3`；校验格式 `^\d+\.\d+\.\d+([-.][0-9A-Za-z.-]+)?$`，否则失败并提示。
- 工作流权限：`contents: write`（仅创建 Release 的 job 需要）；其余 job 最小权限 `contents: read`。
- 并发：`concurrency: group: release-${{ github.ref }}, cancel-in-progress: false`（避免重复发布，允许排队）。
- 构建矩阵配置集中在 workflow `strategy.matrix`，所有作业读取 `prepare` job 输出的统一版本号与文件名。
- 所有构件均生成 `SHA256SUMS` 并随 Release 上传。

### 1.2 软件名与路径

| 项 | 值 |
|----|----|
| 软件名（包名/服务/用户） | `filebox`（展示名 `FileBox`） |
| Linux 安装/运行根目录 | `/opt/apps/filebox/`（**所有默认运行、日志、配置、数据目录均在其下**） |
| 环境变量覆盖（开发/测试） | `FILEBOX_HOME`（默认 `/opt/apps/filebox`）；CLI `--home` 优先 |
| systemd 单元 | `/etc/systemd/system/fileboxd.service` |
| 服务用户/组 | 系统用户 `filebox` / 组 `filebox`（nologin，安装时创建） |
| 二进制 | `/opt/apps/filebox/bin/fileboxd`、`/opt/apps/filebox/bin/fileboxctl` |
| 配置 | `/opt/apps/filebox/config/`（`config.toml`、`vaults.json`、`sync_targets.json`、`web.token`） |
| 日志 | `/opt/apps/filebox/logs/` |
| 运行时 | `/opt/apps/filebox/run/`（`fileboxd.sock`、`fileboxd.pid`、`web.port`） |
| 数据 | `/opt/apps/filebox/data/`（同步状态库 `sync/<vault_id>/<target_id>.db`、凭据回退、导出缓存） |

- Linux 包**不包含 Tauri 桌面 GUI**；Web UI 静态资源编译进 `fileboxd`，通过浏览器访问 `http://127.0.0.1:24119/`（`fileboxctl web-url` 获取带 token 登录链接）。
- Windows 包包含 Tauri 桌面外壳 + `fileboxd.exe` + `fileboxctl.exe`；默认根目录为 `%LOCALAPPDATA%\FileBox\`（`config\ logs\ data\ run\`），程序安装到 `%LOCALAPPDATA%\Programs\FileBox\`。

### 1.3 目录布局（Linux 安装后）

```text
/opt/apps/filebox/
├── bin/
│   ├── fileboxd
│   └── fileboxctl
├── config/
│   ├── config.toml              # 首次启动生成默认配置（若不存在）
│   ├── vaults.json
│   └── web.token                # 首次启动生成（0600）
├── logs/
├── run/
└── data/
    └── sync/
```

权限：目录归属 `filebox:filebox`；`config/`、`data/` 0700，`logs/`、`run/` 0750（或 0700，按需）；`run/fileboxd.sock` 0660；二进制 0755（root:root）。

## 2. systemd 服务（默认开机自启）

安装位置：`/etc/systemd/system/fileboxd.service`。模板（`packaging/systemd/fileboxd.service`）：

```ini
[Unit]
Description=FileBox Encrypted Vault Daemon
Documentation=https://github.com/OWNER/filebox
After=network-online.target local-fs.target
Wants=network-online.target

[Service]
Type=simple
User=filebox
Group=filebox
Environment=FILEBOX_HOME=/opt/apps/filebox
Environment=RUST_LOG=info
ExecStart=/opt/apps/filebox/bin/fileboxd --foreground
WorkingDirectory=/opt/apps/filebox
Restart=on-failure
RestartSec=2
LimitNOFILE=65536
TimeoutStopSec=30
# FUSE 挂载依赖 setuid 的 fusermount3，不启用 NoNewPrivileges=true
ProtectSystem=full
ReadWritePaths=/opt/apps/filebox
# 允许挂载到任意用户指定目录（如需严格限制可在配置中限制挂载点白名单）

[Install]
WantedBy=multi-user.target
```

- 安装脚本（deb/rpm postinstall、tar.gz `install.sh`）执行：
  `systemctl daemon-reload && systemctl enable --now fileboxd.service`
- 卸载/升级脚本在移除前 `systemctl disable --now fileboxd.service`（升级时 `try-restart` 或保持运行由包管理脚本处理，v1：postinstall `systemctl try-restart fileboxd || systemctl start fileboxd`）。
- 服务运行用户 `filebox` 的 FUSE 前提：
  - 运行时依赖 `fusermount3`（`fuse3` 包）；
  - `/etc/fuse.conf` 需开启 `user_allow_other` 以允许挂载选项 `allow_other`（安装脚本检测，若不存在注释行则追加并提示；若文件不存在则创建）；
  - 挂载点需对 `filebox` 用户可写，或由管理员预先创建并 chown；Web UI/CLI 在挂载前校验并给出明确错误；
  - 文件属主默认由配置 `mount.default_uid/default_gid` 控制（默认 1000/1000），可在挂载时指定。
- 日志同时写 journald 与 `/opt/apps/filebox/logs/`（按天滚动）；`journalctl -u fileboxd` 可查看。

## 3. Linux 安装包规范

### 3.1 构件清单

| 包格式 | 架构标识 | 覆盖系统 | 内容 |
|--------|----------|----------|------|
| `.deb` | `amd64`、`arm64`、`armhf`（armv7） | Ubuntu 18.04+（及其衍生版） | `fileboxd`、`fileboxctl`、systemd 单元、默认配置、许可证、postinst/prerm/postrm |
| `.rpm` | `x86_64`、`aarch64`（arm64） | CentOS 7+（RHEL 7+ 及其他兼容发行版） | 同上 |
| `.tar.gz` | `amd64`、`arm64`、`armv7` | 通用 Linux（glibc 2.17+ / 2.27+ 见 §3.2） | `bin/`、`package/systemd/fileboxd.service.in`、`config/config.toml.example`、`install.sh`、`uninstall.sh`、`README.md`、`LICENSE` |

命名规范（上传到 Release 的文件名）：

```text
filebox_<version>_amd64.deb
filebox_<version>_arm64.deb
filebox_<version>_armhf.deb
filebox-<version>-1.x86_64.rpm
filebox-<version>-1.aarch64.rpm
filebox_<version>_linux_amd64.tar.gz
filebox_<version>_linux_arm64.tar.gz
filebox_<version>_linux_armv7.tar.gz
FileBox_<version>_x64-setup.exe
SHA256SUMS
```

### 3.2 glibc / 依赖兼容策略

- **deb（Ubuntu 18.04+，glibc ≥ 2.27）**：在 Ubuntu 18.04 目标架构环境（容器/QEMU）中编译和打包，确保不引入高于 2.27 的 glibc 符号。依赖：`libc6 (>= 2.27)`、`fuse3`（或运行时校验 `fusermount3`）、`systemd`。armhf 使用 `armv7-unknown-linux-gnueabihf` 目标、`armhf` 包架构。
- **rpm（CentOS 7+，glibc ≥ 2.17）**：在 glibc 2.17 环境（CentOS 7 容器或 manylinux2014 兼容 sysroot）中编译，要求不引入高于 2.17 的符号。依赖声明：`glibc >= 2.17`、`systemd`；FUSE 运行时依赖：若目标发行版仓库提供 `fuse3`（如 EPEL）则声明，缺少时 `fileboxd` 启动检查 `fusermount3` 并在 `fileboxctl doctor` 给出安装指引（实现阶段需针对 CentOS 7 验证 `fuse3` 可获取性；必要时在包内附带静态/独立 `fusermount3` 方案，详见 §7 风险）。
- **tar.gz**：amd64/arm64 二进制使用 glibc 2.17 基线（同时兼容 Ubuntu 18+ 与 CentOS 7+）；armv7 二进制使用 Ubuntu 18.04 armhf 基线（glibc 2.27）。`install.sh` 启动前运行 `fileboxctl doctor` 校验 glibc 与 fusermount3。
- 构建 RPC/HTTP/TLS 依赖使用 `rustls`（不依赖系统 OpenSSL），减少发行版库差异。
- 注意 `fuser` 若链接系统 `libfuse3`，需在各构建容器安装目标架构 `libfuse3-dev` 并在包依赖中声明；优先验证 `fuser` 不链接 libfuse 的纯 Rust 模式（仅运行时调用 `fusermount3`），以消除该依赖（M0/M2 验证）。

### 3.3 打包工具与描述文件

- 使用 **nfpm** 生成 deb 与 rpm（无需在 arm 环境运行 rpmbuild/debhelper，适合交叉打包）；配置文件（模板）位于 `packaging/nfpm/`：
  - 公共字段：`name: filebox`、`version`（来自 tag）、`maintainer`、`description`、`vendor: FileBox`、`license`、`homepage`。
  - `contents`：
    - `bin/fileboxd` → `/opt/apps/filebox/bin/fileboxd`（0755）
    - `bin/fileboxctl` → `/opt/apps/filebox/bin/fileboxctl`（0755）
    - `package/systemd/fileboxd.service` → `/etc/systemd/system/fileboxd.service`（0644）
    - `config/config.toml.example` → `/opt/apps/filebox/config/config.toml.example`（0640）
  - `scripts`：`postinstall`、`preremove`（见 §5）。
  - `deb.depends` / `rpm.requires` 按 §3.2 填写；`deb.architecture` 映射 `amd64/arm64/armhf`；`rpm.arch` 映射 `x86_64/aarch64`。
  - `rpm.release: "1"`，rpm 文件名 `<name>-<version>-<release>.<arch>.rpm`。
- 也可用原生 `dpkg-deb`/`rpmbuild` 手工构建作为备选；规范以 nfpm 配置为准。
- `.deb` 架构映射注意：armv7 → `armhf`；nfpm 的 `deb` arch 直接填 `armhf`，`rpm` arch 填 `aarch64` / `x86_64`。

### 3.4 包脚本职责（deb: postinst/prerm/postrm；rpm: post/preun/postun）

**postinstall**（升级时也执行）：

1. 若不存在则创建系统用户/组：`groupadd -r filebox`、`useradd -r -g filebox -d /opt/apps/filebox -s /usr/sbin/nologin filebox`（幂等）。
2. 创建目录：`/opt/apps/filebox/{bin,config,logs,run,data}`，`chown -R filebox:filebox`，并对 `config`/`data` 设 0700，`logs`/`run` 0750；`config.toml` 若不存在则由首次启动生成，不覆盖已有配置。
3. 检查/确保 `/etc/fuse.conf` 含 `user_allow_other`（仅追加缺失项，不删除其他内容，日志提示）。
4. `systemctl daemon-reload`；`systemctl enable fileboxd.service`；升级时 `systemctl try-restart fileboxd.service`，全新安装 `systemctl start fileboxd.service`（非 systemd 环境（如容器）则跳过并提示）。
5. 输出使用提示：`fileboxctl web-url`、将用户加入 `filebox` 组（`usermod -aG filebox <user>`）后重新登录以便 CLI 访问 socket。

**preremove**（deb prerm remove / rpm %preun）：

1. 停止并禁用服务：`systemctl disable --now fileboxd.service`（若存在）；
2. `systemctl daemon-reload`。

**postremove**（可选）：

- 保留 `/opt/apps/filebox/config`、`logs`、`data`（用户数据）；仅在 `purge`（deb `postrm purge`）或 `--purge` 时由显式操作删除。v1 包卸载默认保留数据与 `filebox` 用户，避免误删加密库配置/同步状态；文档说明彻底清理步骤。

### 3.5 tar.gz 内容与 `install.sh` / `uninstall.sh`

tar.gz 解包后目录结构：

```text
filebox_<version>_linux_<arch>/
├── bin/fileboxd
├── bin/fileboxctl
├── package/systemd/fileboxd.service.in
├── config/config.toml.example
├── install.sh
├── uninstall.sh
├── README.md
└── LICENSE
```

**install.sh**（POSIX sh，`set -eu`；需 root/sudo）：

- 选项：
  - `--prefix <dir>`：安装根目录，默认 `/opt/apps/filebox`（对齐规范；覆盖时替换 service 中所有路径）。
  - `--no-systemd`：只安装文件与目录，不安装/启动服务（容器或无 systemd 环境）。
  - `--no-start`：安装并 enable 服务但不启动。
  - `--no-fuse-conf`：不修改 `/etc/fuse.conf`。
- 流程：
  1. 校验 root、架构（`uname -m` 提示与包不匹配）、源文件完整性（可选校验 `SHA256SUMS`）；
  2. 创建 `filebox` 用户/组（幂等）；
  3. 复制 `bin/*` 到 `<prefix>/bin/`（0755）；创建 `<prefix>/{config,logs,run,data}` 并设置属主权限；若配置不存在复制 `config.toml.example` 为 `config/config.toml`（不覆盖已有）；
  4. 若非 `--no-systemd`：检测 systemd（`[ -d /run/systemd/system ]`），以 `@PREFIX@` 替换模板生成 `/etc/systemd/system/fileboxd.service`，`daemon-reload`，`enable`（默认启动，除非 `--no-start`）；
  5. 检测 `fusermount3` 与 `/etc/fuse.conf`（非 `--no-fuse-conf` 时确保 `user_allow_other`），缺失时打印警告与安装建议（Ubuntu: `apt install fuse3`; CentOS: `yum install fuse3` 或 EPEL）；
  6. 若存在 `$SUDO_USER` 且非 root，将 `$SUDO_USER` 加入 `filebox` 组（可选，幂等），提示需重新登录以生效；
  7. 打印：服务状态、Web UI 访问方式（`fileboxctl web-url`）、日志位置 `<prefix>/logs`、卸载方式 `uninstall.sh`。
- 非 systemd 环境提示手动启动：`sudo -u filebox FILEBOX_HOME=<prefix> <prefix>/bin/fileboxd --foreground`。

**uninstall.sh**（POSIX sh；需 root/sudo）：

- 选项：`--prefix <dir>`（默认 `/opt/apps/filebox`）、`--purge`（同时删除 config/logs/data 与 `filebox` 用户/组；默认保留数据并明确打印保留路径）、`--yes`（跳过交互确认）。
- 流程：
  1. 若非 `--purge` 且交互终端，确认卸载；
  2. 停止并禁用 `fileboxd.service`，删除 `/etc/systemd/system/fileboxd.service`，`daemon-reload`；
  3. 删除 `<prefix>/bin` 与模板安装文件；默认保留 `<prefix>/config`、`logs`、`data`（打印）；若 `--purge` 则全部删除；
  4. 仅 `--purge` 时删除 `filebox` 用户/组（确保无进程占用）；
  5. 打印结果与保留文件路径。
- 脚本幂等：服务/文件不存在不报错。

## 4. Windows 安装包（x86_64 exe）

- 产物：`FileBox_<version>_x64-setup.exe`（Tauri 2 NSIS 安装器；可选同时产出 MSI）。
- 目标：`x86_64-pc-windows-msvc`，Windows 10 及以上（x64）。
- 安装内容：
  - `FileBox.exe`（Tauri 桌面外壳，托盘）；
  - `fileboxd.exe`、`fileboxctl.exe`（Tauri `externalBin` sidecar，放在安装目录）；
  - `dokan\Dokan_x64.msi`（官方 Dokany v2.3.1.1000 x64 安装包，固定版本与 SHA256，构建前由 `scripts/prepare-dokan.ps1` 下载校验）及 `dokan\license.lgpl.txt`、`dokan\license.mit.txt`；
  - MSVC 运行库 DLL（`bundleVCRuntime: true`，如 `vcruntime140.dll`、`msvcp140.dll`，随应用目录安装，干净系统无需另装 VC++ Redistributable）；
  - WebView2：使用 `downloadBootstrapper` 模式，**不内嵌**运行时（保持安装包小巧）；Windows 10/11 通常已内置，缺失时安装器联网下载 bootstrapper 引导安装；
  - 许可证、README；开始菜单快捷方式；可选桌面快捷方式。
- 默认目录：程序 `%LOCALAPPDATA%\Programs\FileBox\`（per-user，无需管理员）；数据根 `%LOCALAPPDATA%\FileBox\`（`config\ logs\ data\ run\`）。
- 自启动：安装器默认创建当前用户登录自启动项（启动 `FileBox.exe` 托盘，其负责启动 daemon）；可在设置中关闭；安装器/设置提供“仅启动 daemon”说明。
- Dokan 驱动：安装器内置官方 Dokan2 MSI，安装时检测 `%SystemRoot%\System32\drivers\dokan2.sys` 与 `System32\dokan2.dll`；缺失时在 `NSIS_HOOK_POSTINSTALL` 中询问是否安装（可跳过；仅此步骤通过 PowerShell `Start-Process -Verb RunAs` 提权，安装器本身仍为当前用户安装无需管理员），静默安装参数 `msiexec /i ... /qn /norestart`；驱动安装完成可能要求重启。应用内「挂载」页与挂载对话框同样提供“安装 Dokan2 驱动”按钮（`mount_driver_status` / `install_mount_driver` Tauri 命令，安装前校验 MSI SHA256 并等待 msiexec 退出码）。卸载 FileBox 不卸载 Dokan 驱动。
- `fileboxd.exe` 通过 MSVC delay-load 延迟加载 `dokan2.dll`（`/DELAYLOAD:dokan2.dll` + `delayimp.lib`），未安装 Dokan2 时守护进程仍可启动，保险箱、Web UI 与云同步正常工作，仅挂载在缺少驱动文件时返回 `MOUNT_DRIVER_MISSING`。
- 代码签名：正式发布对 `FileBox.exe` 与安装包签名（可选，密钥通过 GitHub Secrets 提供给 CI）；未配置签名时跳过并记录警告，不影响构建产物。
- 卸载：NSIS 注销自启动、停止 daemon（若由安装器启动为独立进程则提示）、可选保留/删除 `%LOCALAPPDATA%\FileBox\` 数据（默认保留并提示）。

## 5. GitHub Actions 工作流设计（`.github/workflows/release.yml`）

### 5.1 触发器与权限

```yaml
on:
  push:
    tags: ["v*"]
  workflow_dispatch:
    inputs:
      version:
        description: "版本号（留空自动：tag 或 0.0.0-dev.<run_number>）"
        required: false
        type: string
      publish_release:
        description: "手动触发时是否创建 GitHub Release"
        required: false
        type: boolean
        default: false
permissions:
  contents: read
concurrency:
  group: release-${{ github.ref }}
  cancel-in-progress: false
```

### 5.2 作业图

```text
prepare (版本/元数据)
   ├── build-linux-binaries (amd64 / arm64 / armv7)   # 产出 fileboxd, fileboxctl
   │       └── package-linux (deb×3, rpm×2, tar.gz×3)
   ├── build-windows-exe (x86_64)                      # Tauri NSIS 安装包
   └── release (仅 tag push 或手动 publish_release=true)
           ├── 下载全部 artifacts
           ├── 生成 SHA256SUMS
           └── 创建 GitHub Release 并上传
```

### 5.3 `prepare`

- `actions/checkout@v4`。
- 计算版本：
  - tag push：`${GITHUB_REF_NAME#v}`；
  - 手动：`inputs.version` 或 `Cargo.toml` 中 workspace version + `-dev.${GITHUB_RUN_NUMBER}`（若无 Cargo.toml 则 `0.0.0-dev.${GITHUB_RUN_NUMBER}`）。
- 校验版本正则；输出 `version`、`is_release`（tag push 或手动 publish_release）。
- 上传版本信息为 artifact 或通过 job outputs 传递。

### 5.4 `build-linux-binaries`

策略（容器内编译以控制 glibc 下限；交叉/多架构通过 QEMU）：

| 目标 | Rust target / 环境 | 构建环境 | glibc 基线 | 产物用于 |
|------|--------------------|----------|------------|----------|
| `amd64` | `x86_64-unknown-linux-gnu` | 容器（CentOS 7 vault 或 manylinux2014 x86_64，glibc 2.17） | 2.17 | deb amd64 / rpm x86_64 / tar amd64 |
| `arm64` | `aarch64-unknown-linux-gnu` | QEMU + 同架构 glibc 2.17 容器（或 `ubuntu-22.04-arm` 原生 runner） | 2.17 | deb arm64 / rpm aarch64 / tar arm64 |
| `armv7` | `armv7-unknown-linux-gnueabihf` | QEMU + Ubuntu 18.04 armhf 容器 | 2.27 | deb armhf / tar armv7 |

- 需要 `docker/setup-qemu-action@v3`（arm 架构）；Rust 安装于容器内（rustup，稳定版本），设置 `CARGO_TARGET_DIR` 复用缓存；`Swatinem/rust-cache` 或 actions/cache 缓存 cargo registry/target（按 target + 容器基线区分 key）。
- 在构建容器内先运行前端构建（`pnpm install && pnpm build` → `apps/web/dist`），再 `cargo build --release --locked -p filebox-daemon -p filebox-cli`（嵌入 Web 静态资源的构建特性）；产出 `fileboxd`、`fileboxctl`。
- 构建后检查：`fileboxd --version`（同架构容器内运行或 `qemu-*` 执行）、检查二进制不依赖高于基线的 glibc（`objdump -T` 取 `GLIBC_` 最大版本 ≤ 基线；或使用兼容性检查脚本），上传二进制 artifact。
- `packaging/docker/` 提供各构建环境 Dockerfile（见 §5.9）。

### 5.5 `package-linux`

在 `ubuntu-22.04` runner 上运行（只做打包，不执行目标二进制）：

1. 下载各架构二进制 artifact。
2. 使用 **nfpm**（固定版本，如 v2.x，从 release 下载二进制并校验）按 `packaging/nfpm/filebox-deb.yaml.tmpl` / `filebox-rpm.yaml.tmpl` 渲染：
   - `VERSION`、`ARCH` 通过环境变量/生成临时配置注入；
   - 生成 3 个 deb（amd64/arm64/armhf）和 2 个 rpm（x86_64/aarch64）；
3. 生成 tar.gz（3 个架构）：按 §3.5 目录结构组装，`chmod +x` 脚本与二进制，`tar -czf`（保持可执行权限与顶层目录名），命名按 §3.1；
4. 可选包校验：`dpkg-deb -I` / `rpm -qpi` 检查元数据（x86_64 runner 上可直接查看包信息）；
5. 上传全部 Linux 构件 artifact。

### 5.6 `build-windows-exe`

- `runs-on: windows-latest`。
- 安装 Rust MSVC、Node/pnpm；前端 `pnpm build`；运行 `pwsh -File scripts/prepare-dokan.ps1` 下载并校验 Dokan2 MSI 到 `apps/desktop/src-tauri/resources/dokan/`；`cargo build --release` 构建 `fileboxd.exe`、`fileboxctl.exe`；Tauri CLI 构建 NSIS 安装包（`pnpm tauri build` 或 `cargo tauri build`，配置 `externalBin` 打包 sidecar、`resources` 打包 Dokan2 MSI 与许可文本）。
- 代码签名（可选，有 Secrets 时执行）：对 exe 与安装包签名（`signtool`）；未配置跳过。
- 产物重命名 `FileBox_<version>_x64-setup.exe`，上传 artifact；Windows 版本资源（文件版本/产品版本）使用 tag 版本。

### 5.7 `release`

- 条件：`is_release == true`（tag push 或手动勾选 `publish_release`）。
- 下载全部 artifacts，合并到一个目录，生成 `SHA256SUMS`（`sha256sum` 输出按文件名排序）。
- 使用 `gh release create`（或 `softprops/action-gh-release`）：
  - tag push：`tag_name = ${GITHUB_REF_NAME}`，按 tag 创建 Release，附自动生成变更说明；已存在 Release 则上传/覆盖资产（`--clobber`）；
  - 手动 publish：tag_name 使用 `v<version>`（若不存在则创建）；说明标注手动发布。
  - 上传全部构件 + `SHA256SUMS`。

### 5.8 手动触发与本地复现

- 手动触发示例：GitHub → Actions → Release Packages → Run workflow，填写可选版本号/是否发布。
- 本地复现：`scripts/package-linux.sh <arch> <kind>` 调用同一 nfpm 模板与 tar 组装脚本，保证 CI 与本地一致（依赖 Docker 与 nfpm）。

### 5.9 构建环境镜像（`packaging/docker/`）

| 镜像 | 基础镜像 | 说明 |
|------|----------|------|
| `glibc217`（x86_64/aarch64） | `centos:7`（配置 vault.centos.org 源）或 `quay.io/pypa/manylinux2014_*` | glibc 2.17；安装 gcc/make/pkg-config、pkg-config 依赖、Rust（rustup）、Node/pnpm；若 fuser 需 libfuse3 则源码构建静态库或改用纯 Rust 模式 |
| `ubuntu1804`（amd64/arm64/armv7） | `ubuntu:18.04`（多架构） | glibc 2.27；安装 build-essential、pkg-config、libfuse3-dev、fuse3、Rust、Node/pnpm |
| 打包工具 | runner 原生 | nfpm 固定版本（校验 SHA256） |

> 实现阶段（M0/M2）先验证构建环境与 `fuser` 链接方式；如 CentOS 7 软件源不可用，改用 `manylinux2014` / 自建 sysroot 方案，保持 glibc 2.17 基线不变。

## 6. 版本、校验与发布资产

- Release 资产列表（tag `vX.Y.Z`）：
  - 3 × deb、2 × rpm、3 × tar.gz、1 × exe、`SHA256SUMS`；
  - 上传后校验文件存在且非空（release job 内断言）。
- 版本资源：`fileboxd --version` / `fileboxctl --version` / Windows EXE 版本信息均为 `X.Y.Z`；Tauri 配置版本由构建脚本注入。
- 失败策略：任一平台构建失败则整个发布工作流失败（不创建不完整 Release）；构建 matrix 使用 `fail-fast: false` 允许同时看到全部错误，但 `release` job 依赖全部成功。

## 7. 风险与验收

| 风险 | 应对 |
|------|------|
| `fuser` 对 libfuse3 的链接依赖 | M0 验证纯 Rust 模式；否则在构建镜像内静态/随包处理并准确声明运行时依赖 |
| CentOS 7 仓库 EOL、`fuse3` 可用性 | 固定 vault 源或 manylinux2014 镜像；包内提供 `fileboxctl doctor` 明确缺失依赖；必要时随包提供独立 `fusermount3` |
| QEMU 构建 arm 速度慢 | 缓存 cargo registry/target；arm64 可优先用 GitHub arm64 runner（若仓库可用） |
| glibc 符号漂移 | 每次 release 在 Ubuntu 18.04 / CentOS 7 容器中执行冒烟启动测试并检查 `GLIBC_` 最高符号版本 |
| Web UI 在纯服务模式下无法写用户选择的路径 | 导出/导入接口支持服务端路径与上传内容两种模式，文档明确服务用户权限 |

**验收清单**：

1. `v*` tag 推送后自动产出上表全部 10 个构件 + `SHA256SUMS` 并创建 Release；手动 `workflow_dispatch` 可只构建 artifacts 或手动发布。
2. Ubuntu 18.04 / 20.04 / 22.04（amd64、arm64、armhf 可用的环境）与 CentOS 7（x86_64、aarch64）干净环境安装 deb/rpm 成功；`fileboxd.service` 已 enable 且 `systemctl is-active fileboxd` 为 active；默认目录位于 `/opt/apps/filebox/`；`fileboxctl` 与 Web UI 可正常解锁/挂载（FUSE 环境具备）。
3. tar.gz 解包后 `install.sh` 安装成功、`uninstall.sh` 卸载干净（默认保留数据、`--purge` 彻底清理）。
4. Windows 10/11 x64 安装 exe 成功，托盘 GUI 启动并拉起 daemon，能完成创建/解锁/挂载/同步基本流程（Dokan 驱动安装后）。


## 8. M6 打包实现补充

- 根目录包含 `README.md`、`USER-GUIDE` 来源 `docs/12-user-manual.md`、`SECURITY.md`、`LICENSE`、`LICENSE-MIT`、`LICENSE-APACHE` 与 `CHANGELOG.md`；tar.gz 打包脚本会复制 README/许可证/USER-GUIDE/SECURITY。
- Windows Tauri 配置 `bundle.externalBin = ["binaries/fileboxd", "binaries/fileboxctl"]`，构建前由 `scripts/prepare-desktop-sidecars.ps1`（或 `.sh`）把根 workspace 的 release 二进制复制为带目标三元组后缀的 sidecar；安装后与 `FileBox.exe` 同目录，桌面外壳可直接通过兄弟路径拉起 `fileboxd.exe`。
- NSIS 当前用户安装通过 `apps/desktop/src-tauri/nsis/hooks.nsh` 的 `NSIS_HOOK_POSTINSTALL` / `NSIS_HOOK_PREUNINSTALL` 写入/删除 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `FileBox` 项；安装器本身不需要管理员权限（仅内置 Dokan2 驱动安装步骤按需弹出 UAC），卸载时清理。
- CI 工作流 `.github/workflows/ci.yml`：前端构建/测试 + Linux/Windows 的 clippy 与 `cargo test --workspace`；release 工作流改用 pnpm 12 以匹配锁文件与构建脚本策略。
- `deny.toml` 与 `scripts/security-audit.sh` 提供依赖/许可证/广告审查与生产代码调试输出检查；发布前需执行并归档结果（见 [13-security-review.md](13-security-review.md)、[14-release-checklist.md](14-release-checklist.md)）。
- Windows 挂载驱动打包与延迟加载：`apps/desktop/src-tauri/resources/dokan/` 存放官方 `Dokan_x64.msi`（v2.3.1.1000，gitignore，由 `scripts/prepare-dokan.ps1` 下载并按 SHA256 `69ff8cb3...dcbf5465` 校验）与 `license.lgpl.txt`/`license.mit.txt`；Tauri `bundle.resources` 将其安装到 `$INSTDIR\dokan\`。`hooks.nsh` 在安装后提示提权安装驱动，应用内 `dokan.rs` 提供 `mount_driver_status`/`install_mount_driver` 命令；`crates/filebox-mount-win/build.rs` 与 `crates/filebox-daemon/build.rs` 为各自链接目标启用 `/DELAYLOAD:dokan2.dll`，确保未安装驱动时守护进程可启动。Dokany 2.3.1 与 `dokan` crate 使用的 2.0.6 头文件 ABI 兼容（结构体布局未变，新增导出不影响）；若升级 MSI 版本需同步更新脚本、`dokan.rs` 中的 SHA256 与文档并回归挂载冒烟测试。
- 已知需要发布环境人工验证的项：旧 glibc 容器（CentOS 7 glibc 2.17 / Ubuntu 18.04 armhf）中 `rusqlite` bundled 与 `ring`（rustls）的交叉编译；GitHub 托管 Windows runner 无法替代真实 Dokan 挂载冒烟；NSIS 安装器签名与 WebView2 行为需在干净 VM 验证。
