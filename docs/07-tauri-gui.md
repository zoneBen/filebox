# 07 Web 界面与 Tauri 桌面外壳

## 1. 定位与发布形态

- **Linux（deb / rpm / tar.gz）**：不包含桌面 GUI。用户通过 **`fileboxctl` CLI + 浏览器访问 daemon 内置 Web UI** 操作。Web UI 由 `fileboxd` 内的 `filebox-web` 服务提供，静态前端资源编译进二进制。
- **Windows（exe，x86_64）**：安装包含 **Tauri 2 桌面外壳**（系统托盘、原生窗口、单实例、开机自启）+ `fileboxd` + `fileboxctl`。Tauri 窗口加载与 Linux 相同的 `apps/web` 前端产物，后端通过本地 IPC 访问 daemon。
- 同一套前端（`apps/web`）通过抽象传输层支持两种宿主：
  - 浏览器宿主：HTTP API + WebSocket 事件（默认，Linux/任意平台）。
  - Tauri 宿主：Tauri `invoke` + Tauri 事件（Windows 桌面外壳）。
- 两种宿主的能力、页面与交互完全一致；UI 文案与错误映射共用。

## 2. 技术栈与设计方向

- **技术栈**：React 18 + TypeScript + Vite；状态管理 Zustand；API 访问使用类型化客户端 + 轻量请求缓存；表单 React Hook Form + zod；样式自定义 CSS Design Tokens + 手写组件，不套用默认模板库外观。
- **视觉方向**：现代、克制的安全工具感（Light/Dark 双主题，跟随系统 + 手动切换）：
  - 中性暖灰底色 + 语义色：成功（解锁/已挂载）、信息蓝（同步中）、琥珀（冲突/警告）、红（错误）；主色用于主操作与焦点态。
  - 字体配对：中文无衬线正文 + 标题层级对比 + 等宽字体用于路径/指纹/状态数据。
  - 布局：窄左侧导航 + 主内容区；分区标题、留白节奏、状态徽标、主次按钮层级；挂载/同步使用真实进度反馈。
  - 动效仅 `transform/opacity`（150–250ms），尊重 `prefers-reduced-motion`。
- **国际化**：zh-CN（默认）/ en-US；文案集中 `apps/web/src/i18n/`。
- **可访问性**：键盘可操作、焦点陷阱与归还、语义化 HTML/ARIA、文本对比度 ≥ WCAG AA、状态不仅依赖颜色。

## 3. 浏览器 Web 服务设计（`filebox-web`）

### 3.1 监听与访问入口

- 仅监听回环地址 `127.0.0.1`（配置 `web.bind` 默认 `127.0.0.1`；非回环地址 v1 拒绝启动并报错，防止明文 HTTP 暴露）。
- 端口：默认 `24119`（`web.port`）；若为 0 则由系统分配并写入 `/opt/apps/filebox/run/web.port`。
- 启动后浏览器访问 `http://127.0.0.1:24119/`，进入 token 登录页。
- 获取 token/登录 URL：
  - `fileboxctl web-url`（有权限访问 daemon/config 的用户）输出 `http://127.0.0.1:24119/?token=<token>`；
  - 或安装脚本/管理员 `fileboxctl web-token` 显示 token；
  - 亦可在登录页粘贴 token。
- token：首次启动生成 32 字节 CSPRNG 随机值（base64url），保存 `config/web.token`（权限 0600，属主 `filebox`）；可在设置/CLI 中重置（重置后所有会话失效）。

### 3.2 认证与会话

1. 浏览器使用 URL 中的 `token`（或登录页输入）提交 `POST /api/auth/login`。
2. 服务端常量时间比较 token；成功后签发随机会话 ID，`Set-Cookie: filebox_session=<id>; HttpOnly; SameSite=Strict; Path=/`（HTTP 回环不设 Secure）。
3. 会话保存在内存（TTL 默认 12 小时，滑动续期，daemon 重启后全部失效）；登出删除会话。
4. 后续 API 请求校验 Cookie；WebSocket `/api/events?token=` 或 Cookie 校验后升级。
5. 防暴力破解：登录失败按来源（本机基本无意义但仍）限速（连续失败 5 次后退避 1s→2s…，最多 60s），锁定 5 分钟；记录警告日志（不记录 token 明文）。
6. CSRF：Cookie 使用 `SameSite=Strict`；所有修改类 API 仅接受 `Content-Type: application/json` 并要求自定义头 `X-FileBox-Request: 1`（防止简单跨站表单）。CSP 限制脚本来源为 `'self'`。

### 3.3 HTTP API 与事件

API 是 `filebox-daemon` 能力的 HTTP 映射（与 IPC 方法语义一一对应，复用同一 handler 层）：

- 基础路径 `/api/`，JSON 请求/响应；错误结构统一：
  ```json
  { "ok": false, "error": { "kind": "INVALID_PASSWORD", "message": "密码错误", "request_id": "..." } }
  ```
  成功：`{ "ok": true, "data": ... }`。
- 主要端点（与 06 文档 IPC 方法对应）：
  - `POST /api/auth/login`、`POST /api/auth/logout`、`GET /api/system/ping`
  - `GET/POST /api/vaults`、`POST /api/vaults/{id}/unlock|lock`、`DELETE /api/vaults/{id}`
  - `POST /api/vaults/{id}/import`、`POST /api/vaults/{id}/key/export`
  - `GET/POST /api/mounts`、`DELETE /api/mounts/{mount_id}`
  - `GET/POST /api/sync/targets`、`PATCH/DELETE /api/sync/targets/{id}`、`POST /api/sync/targets/{id}/test|run|pause|resume`、`GET /api/sync/targets/{id}/conflicts`
  - `GET/PATCH /api/config`
- **事件流**：WebSocket `/api/events`（鉴权后）推送与 IPC 相同的事件结构（`vault`、`mount`、`sync`、`conflict`、`toast`）。推送进度节流；断线由前端自动重连并 refetch 关键状态。
- 大载荷（密钥导出）不返回密钥内容：前端只传输出路径/口令；Linux 下若服务用户无法写入用户选择的路径，则导出到 `/opt/apps/filebox/data/exports/<name>.fbkey`（0600）并提示路径/权限，或通过 CLI `fileboxctl key export` 以有权限用户执行写文件。

### 3.4 静态资源与安全头

- 前端产物（`apps/web/dist`）通过 `rust-embed`/`include_dir` 编译进 `fileboxd`；`GET /` 返回 `index.html`，静态资源带内容哈希缓存头。
- 响应头：
  - `Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self' ws://127.0.0.1:*; frame-ancestors 'none'; base-uri 'self'; object-src 'none'`
  - `X-Content-Type-Options: nosniff`、`X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`。
- 路由回退：非 `/api/*` 的 GET 静态路径回退到 `index.html`（SPA）。
- 请求体上限（如 1 MiB，除导入密钥等小文件）；路径/参数在 daemon handler 内最终校验。

## 4. 页面与流程（Web UI 与 Tauri 外壳共用）

### 4.1 首次启动 / 空状态（Onboarding）

- 三个主操作：
  1. **创建新保险箱**：名称、存储目录（Linux 下提示需为 `filebox` 用户可读写路径，或由 CLI 指定）、密码 + 强度提示、确认密码、KDF 档位（标准/加强，高级可填 m/t/p）；成功后引导导出恢复密钥。
  2. **打开已有保险箱**：填写/扫描密文库目录 → 输入密码解锁。
  3. **导入恢复密钥**：选择 `.fbkey` 文件 → 输入恢复口令（若受保护）→ 指定存储目录（新建/已有）→ 设置新密码 → 解锁。
- 浏览器模式下文件选择器受 Web 沙箱限制：Linux 上路径输入框为主（远程/本机路径文本，提示服务器视角路径），文件选择通过 `<input type=file>` 上传 `.fbkey` 内容用于导入（v1 简化：导入接口支持上传密钥内容，导出由 daemon 写文件并返回路径）。

### 4.2 保险箱列表（Vaults）

- 列表项：名称、密文库路径、状态徽标（已锁定 / 已解锁 / 已挂载 X: 或 /mnt/... / 同步中 / 有冲突）、最近活动时间。
- 状态操作：已锁定 → [解锁]（对话框输入密码，可选“记住密码”将密码保存到本机凭据库）；已解锁未挂载 → [挂载]；已挂载 → [打开位置]（桌面外壳本地支持；Web UI 显示路径/复制）、[卸载]。
- 更多菜单：详情、导出恢复密钥、修改密码、移除。
- 顶部：搜索/筛选、[添加保险箱]。

### 4.3 保险箱详情

Tab：

1. **概览**：状态、挂载点、存储路径、vault_id（可复制）、创建时间、密文库占用统计（扫描密文大小，仅按需触发）；快捷操作：挂载/卸载、立即同步。
2. **挂载**：
   - 挂载点：Windows 盘符下拉 + 目录；Linux 目录输入（挂载点需存在且 `filebox` 用户有权限，默认建议 `/mnt/filebox-<name>` 或用户主目录下目录，需在安装时提示权限）；
   - 选项：只读、（Linux）允许其他用户访问、暴露 uid/gid 提示；
   - 已挂载列表：mount_id、挂载点、只读、开始时间、[卸载]；
   - 驱动诊断：Dokan 驱动未安装（Windows）显示安装引导；FUSE 不可用（Linux）显示 `fileboxctl doctor` 提示。
3. **同步**：
   - 目标列表（名称、类型、远端地址、状态、上次同步摘要：上传/下载/删除/冲突/错误数）；
   - [添加同步目标] 向导：类型（WebDAV / FTP / SFTP）→ 名称与远端根路径 → 凭据（WebDAV URL/用户名/密码；FTP/SFTP 主机/端口/用户名/密码）→ 高级（自动同步、间隔、排除规则）→ [测试连接] → [保存并首次同步]；
   - 目标操作：[立即同步] [暂停/恢复] [编辑] [删除] [冲突列表]；
   - 同步进度：阶段（扫描本地/扫描远端/规划/执行 x/y）、最近完成项（仅密文相对路径或哈希前缀，可在设置关闭）。
4. **安全**：
   - 修改密码（旧/新/确认；说明只重新包装主密钥）；
   - 导出恢复密钥向导：风险说明 → 选择口令保护（推荐）或无口令（需风险确认）→ 输出路径（Web UI 默认导出到服务端受控目录或提示使用 CLI 导出到指定文件）→ 成功显示路径/checksum → 明确提示离线保存；
   - 锁定保险箱（有挂载先提示卸载）。

### 4.4 设置

- 通用：语言、主题、日志级别、日志目录（Web UI 仅显示路径；Tauri 可打开目录）；
- Web 服务：端口、重置 token/生成登录 URL、当前会话数（登录后可见；重置需确认）；
- 信任本机：开启后保存解锁密码到本机凭据库，daemon 开机自启动时自动解锁并挂载上次的盘符/挂载点；关闭会清除已保存密码；
- 挂载：属性缓存 TTL、默认只读、（Linux）默认 uid/gid；
- 同步：默认间隔、并发数、排除规则、冲突策略说明（v1 保留两者）；
- 后台服务（按权限）：daemon 状态/版本/PID、重启/退出 daemon（危险操作确认；Web UI 在 Linux 由 systemd 管理，提示 `systemctl restart fileboxd`）；
- 关于：版本、许可、数据目录、检查更新（可选）。

### 4.5 全局组件与状态

- Toast/通知中心：挂载结果、同步完成摘要、冲突发现（跳转）、导出完成。
- 危险操作确认对话框（删除目标、锁定并卸载、移除保险箱）。
- 连接状态横幅：Web 模式 WebSocket 断开/重连；Tauri 模式 daemon 断开与重连；连接恢复后 refetch 状态。
- 加载骨架、空状态、错误边界；表单校验错误就地显示。

## 5. 前端目录与传输抽象

```text
apps/web/src/
├── main.tsx
├── App.tsx
├── routes/
│   ├── Onboarding.tsx
│   ├── VaultList.tsx
│   ├── VaultDetail.tsx          # Tab 容器
│   │   ├── tabs/OverviewTab.tsx
│   │   ├── tabs/MountTab.tsx
│   │   ├── tabs/SyncTab.tsx
│   │   └── tabs/SecurityTab.tsx
│   ├── Login.tsx                # 浏览器模式 token 登录
│   └── Settings.tsx
├── components/
│   ├── layout/                  # AppShell、Sidebar、ConnectionBanner、Toaster
│   ├── ui/                      # Button/Input/Dialog/Badge/Progress/Switch/Tabs/Select
│   ├── vault/                   # VaultCard、UnlockDialog、CreateVaultWizard、ExportKeyWizard
│   ├── mount/                   # MountDialog、MountList
│   └── sync/                    # SyncTargetWizard、SyncProgress、ConflictList
├── stores/                      # connection/vaults/mounts/sync/ui
├── api/
│   ├── transport.ts             # 宿主检测（Tauri vs 浏览器）与统一 Client 接口
│   ├── http.ts                  # fetch + WebSocket（浏览器模式）
│   ├── ipc.ts                   # Tauri invoke/events（桌面模式）
│   └── types.ts
├── hooks/
├── i18n/                        # zh-CN / en-US
└── styles/                      # tokens.css / global.css / components.css
```

`Transport` 抽象：

```ts
interface Transport {
  call<T>(method: string, params?: unknown): Promise<T>; // 映射到 IPC method 或 HTTP 端点
  subscribe(handler: (event: DaemonEvent) => void): () => void;
  kind: "http" | "tauri";
}
```

- 浏览器模式 `call` 将方法名映射到 `/api/*` 路由（表驱动，集中在 `http.ts`）；错误统一转换为 `{ kind, message }`。
- Tauri 模式直接 `invoke("rpc_call", { method, params })`。
- 业务组件与 stores 只依赖 `Transport`，不感知宿主差异。

## 6. Tauri 桌面外壳（仅 Windows 发布）

### 6.1 职责

- 启动/探测 `fileboxd.exe`（安装目录 sidecar），若未运行则拉起（`--home <root> --socket <endpoint> --foreground`）。
- 维持与 daemon 的命名管道 IPC 连接（底层复用 `filebox-ipc` 的传输与编解码），实现 `rpc_call` 命令并转发 daemon 事件到前端（`emit("filebox://event", ...)`）。
- 原生能力：系统托盘、窗口管理、单实例、文件选择对话框（导入密钥、导出路径）、打开挂载点、开机自启（安装器/设置）。
- **不**在 Tauri 进程持有密钥或直接读写密文。

### 6.2 托盘与窗口

- 托盘菜单：显示主窗口；保险箱快捷子菜单（解锁状态/挂载/卸载/立即同步）；暂停/恢复同步；退出（提示是否同时停止 daemon；有挂载时说明影响）。
- 关闭主窗口默认最小化到托盘（首次提示可关闭）；单实例：再次启动唤起已有窗口。
- 安装器默认创建登录自启动项（Tauri 应用托盘启动，可关闭）；daemon 由托盘应用管理或作为同一启动项/计划任务运行，避免重复实例（单实例锁）。

### 6.3 前端与安全

- `frontendDist` 指向 `apps/web/dist` 打包产物；CSP 严格（`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src ipc: http://ipc.localhost; img-src 'self' asset: data:`）。
- 仅声明必要 capabilities（dialog、opener 限定挂载点路径、shell 不开放任意命令执行）。
- 前端不存储主密钥/密码到 WebView 存储；解锁对话框提交后立即清空输入。

## 7. 与 daemon 的契约

- 所有业务校验以 daemon 为准；前端校验仅改善体验。
- 错误 `kind` 到本地化文案映射集中维护（未识别 kind 显示通用错误并附 request_id 便于查日志）。
- 事件乱序/丢失容错：前端收到关键事件（mount/sync/vault 状态变更）后按需 refetch；重连/重登录后全量刷新可见状态。
- daemon 重启后：浏览器会话失效需重新 token 登录；vault 解锁状态丢失需重新解锁；Tauri 前端显示连接中断横幅并自动重连。


## 8. 当前实现说明（M4）

### 8.1 前端（`apps/web`）

- 已完成页面：空状态/Onboarding（创建保险箱、打开已有密文库并解锁、导入 `.fbkey` 恢复密钥）、保险箱列表与解锁、保险箱详情（概览 / 挂载 / 安全 / 同步占位）、设置（语言、主题、默认挂载只读、日志目录展示）。
- 已完成组件：解锁对话框、挂载对话框、导出恢复密钥向导（口令保护/无口令需风险确认、显示路径与 checksum）、修改密码表单、连接横幅、toast、错误边界。
- 传输层：`Transport` 接口 + Tauri 实现（`invoke("rpc_call")`、`listen("filebox://event")`、`listen("filebox://connection")`）；HTTP 实现按方法表映射到 `/api/*` 并解包 `{ok,data,error}` 信封，供 M4.5 `filebox-web` 直接复用。
- `apps/desktop` 的 `beforeBuildCommand` 执行 `pnpm --dir ../web build`，`frontendDist` 指向 `../../web/dist`（相对 `src-tauri/tauri.conf.json`）。
- 测试：`pnpm test`（Vitest + Testing Library + fake transport）覆盖传输映射、i18n 字典一致性、vault store 状态迁移、创建→导出密钥、解锁→挂载→卸载→锁定流程；当前 5 个测试文件、14 个用例通过。

### 8.2 Tauri 外壳（`apps/desktop/src-tauri`）

- `bridge.rs::DaemonBridge`：后台任务负责连接循环；读任务解析 NDJSON 帧，将通知转发为 `filebox://event`，响应按 `id` 完成对应 oneshot；写任务通过无界 channel 串行化请求。连接建立/断开时发送 `filebox://connection`（`{connected, endpoint, error}`），断开时以 `DAEMON_DISCONNECTED` 失败所有挂起请求；`rpc_call` 最多等待 30s。
- 自动拉起 `fileboxd`：查找顺序为环境变量 `FILEBOX_DAEMON_PATH` → 可执行文件同目录 `fileboxd(.exe)` → 开发目录 `../../../target/{debug,release}/fileboxd(.exe)`；参数与 daemon 默认路径、端点一致（Windows 命名管道名称由 `IpcEndpoint::default_for_paths` 生成）。重连退避 0.4s → 3s。
- 命令：`rpc_call(method, params)`、`bridge_status()`、`open_path(path)`（仅允许已存在的绝对路径；Windows 调用 `explorer`，Linux 调用 `xdg-open`）。
- 单实例插件聚焦已有主窗口；关闭主窗口仅隐藏到托盘（`Show FileBox` / `Quit FileBox`）；托盘使用应用默认图标。完整保险箱快捷子菜单与暂停同步将在同步能力（M5）落地后补齐。
- 安全：CSP 见 `tauri.conf.json`；capabilities 仅 `core:default` + `dialog:default`；Rust 侧不接触密码/主密钥；前端解锁成功或对话框切换时清空密码字段。
- 构建验证：`cargo check/clippy --all-targets -- -D warnings` 与 debug 链接构建通过；真实 GUI 走查（含 Dokan 驱动安装、文件管理器操作、托盘/单实例手工验证）仍需在 Windows 桌面环境执行。

## 9. Web 服务与浏览器模式实现说明（M4.5）

### 9.1 `crates/filebox-web`

- `WebServer::bind` 校验 `web.bind` 只允许回环地址（`127.0.0.0/8`、`::1`、`localhost`），否则拒绝启动；默认 `127.0.0.1:24119`。绑定成功后 daemon 将实际端口写入 `<home>/run/web.port`（`port = 0` 支持随机端口）。
- Web token：首次启动生成 32 字节 CSPRNG 随机值（base64url 无填充，43 字符），通过原子写以 0600 写入 `config/web.token`（`web.token_file` 可配置，相对路径基于数据根目录）；已有非空 token 复用。
- 认证与会话：
  - `POST /api/auth/login {token}`：常量时间比较；成功后签发 32 字节随机会话 ID，`Set-Cookie: filebox_session=<id>; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200`，会话保存于内存，12 小时滑动过期，daemon 重启全部失效。
  - 登录限速：连续失败返回逐步退避（0s、1s、2s、4s…上限 60s），第 5 次失败锁定 5 分钟并返回 `429 RATE_LIMITED`；成功后清零。
  - `POST /api/auth/logout` 删除会话并返回 `Max-Age=0` 的 Cookie；所有业务 API 与 `/api/events` 均要求有效会话（WebSocket 额外支持 `?token=` 常量时间校验）。
  - 修改类请求（非 GET/HEAD/OPTIONS 的 `/api/*`）必须同时携带 `Content-Type: application/json` 与 `X-FileBox-Request: 1`，否则返回 `403 CSRF_REJECTED`。
- 响应信封：成功 `{ok:true,data}`；失败 `{ok:false,error:{kind,message,request_id}}`（`request_id` 每次错误随机生成 16 位 hex，便于查日志，不泄漏内部路径/堆栈）。请求体上限 1 MiB。
- 安全响应头由中间件统一添加：CSP（`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self' ws://127.0.0.1:* ws://localhost:* ws://[::1]:*; frame-ancestors 'none'; base-uri 'self'; object-src 'none'`）、`X-Content-Type-Options: nosniff`、`X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`。
- API 路由映射（`api.rs`）：`auth.login/logout`、`system.ping/app-info/shutdown`、`vaults`（GET/POST、`/register`、`/import`、`{id}` GET/DELETE、`{id}/unlock|lock`、`{id}/key/export`、`{id}/key/change-password`）、`mounts`（GET/POST、`{id}` DELETE）、`config`（GET/PATCH）、`events/subscribe`。处理器在 `spawn_blocking` 中调用 daemon `handlers::dispatch`，将 RPC 错误 `kind` 映射为 HTTP 状态（400/401/403/404/409/501/500）并复用前端 `ApiError`。
- 大载荷/浏览器限制：
  - `vault.import` 支持 `key_content`（原始 `.fbkey` JSON，≤1 MiB，与 `key_file_path` 二选一）；daemon 写入 `<data>/tmp/import-*.fbkey`（0600），导入后立即删除。
  - `key.export` 的 `out_path` 为空时由服务端选择 `<data>/exports/recovery-<vault_id>.fbkey`（0600 原子写）；已填写路径但权限不足时返回错误，不静默降级。
- 静态资源：`build.rs` 生成嵌入表，`GET /`、`/assets/*` 与 SPA 回退（无扩展名路径）返回前端产物；带 `index.html` 的响应 `Cache-Control: no-cache`，`/assets/*` 使用 `public, max-age=31536000, immutable`；缺失的带扩展名资源返回 404。
- WebSocket `/api/events`：鉴权后订阅事件总线，将 `RpcNotification` 序列化为 JSON 文本推送；客户端断开或服务器关闭时结束任务。
- 集成测试：`crates/filebox-web/tests/web_api.rs` 覆盖静态资源与安全头、CSRF 拒绝、错误 token/会话校验、登录 Cookie、API 映射、退出登录失效与 WebSocket 事件转发；`crates/filebox-daemon/tests/web_api.rs` 通过真实 daemon handler 完成创建 → 导出恢复密钥（默认路径）→ 上传 `key_content` 导入、列表查询与拒绝非回环 `web.bind`。

### 9.2 前端浏览器适配

- `Transport` 增加 `disconnect?()`；HTTP 实现新增 `auth.login`/`auth.logout` 路由映射，并在退出/会话失效时关闭 WebSocket、取消重连定时器。
- `stores/auth.ts` 管理 `unknown/authenticated/unauthenticated` 状态：HTTP 宿主启动时用 `system.ping` 探测，401 触发登录页；任意 API 返回 `UNAUTHENTICATED` 时清空会话并把界面切回登录页，同时清空 vault/config/connection 内存状态。
- `routes/Login.tsx`：读取并自动清除 URL 中的 `?token=`（自动提交一次），支持手动粘贴 token、错误提示与加载态；登录表单不使用 `localStorage` 保存 token。
- `AppShell` 在 HTTP 宿主显示“退出登录”按钮；Tauri 宿主保持原有单实例/托盘行为。
- Onboarding：
  - 浏览器模式下存储目录/挂载点仅输入路径并显示“守护进程主机路径”提示，隐藏无效的系统文件选择按钮；
  - 导入恢复密钥改为 `<input type="file" accept=".fbkey,application/json">` 读取文件内容并随 `vault.import` 上传 `key_content`（不落浏览器持久存储）；Tauri 模式仍使用原生文件对话框传路径。
- 导出恢复密钥向导在浏览器模式下允许路径留空（服务端默认写到 `data/exports/`）并显示路径提示；Tauri 模式保持必填与原生保存对话框。
- 测试：新增 `src/__tests__/BrowserApp.test.tsx`（登录/错误 token/退出登录、`?token=` 自动登录、上传 `.fbkey` 导入、留空导出路径），当前前端共 6 个测试文件、17 个用例通过；`pnpm build` 通过。

### 9.3 CLI 与运行验证

- `fileboxctl web-url`：读取 `config.toml` 的 `[web]` 与 `<home>/run/web.port` 计算实际端口，输出 `http://<bind>:<port>/?token=<token>`（IPv6 自动加方括号；`web.enabled = false` 报错）。
- `fileboxctl web-token`：输出当前 token（文件不存在或为空时提示 daemon 是否已启动）。
- 本地冒烟验证（Windows debug 构建）：启动 `fileboxd --home <tmp> --socket <pipe>` 后，`web-url` 输出含 43 字符 token 的地址；`GET /` 返回 200 且嵌入最新前端并带 CSP；未登录 `GET /api/vaults` 返回 401；`POST /api/auth/login` 200 后带会话 Cookie 访问 `/api/vaults` 返回 `{"ok":true,"data":[]}`；`fileboxctl daemon stop` 优雅关闭。
- 仍需在 Linux 安装包环境（systemd `filebox` 用户 + 浏览器）进行人工走查，确认 `/opt/apps/filebox/` 权限、挂载点目录与 systemd 自动启动协同。

## 10. 同步 Tab 实现说明（M5）

- `stores/sync.ts`：按 vault 缓存目标/状态与冲突；提供 add/update/remove/test/run/pause/resume/loadConflicts，并监听 `event.sync` / `event.conflict` 自动刷新与 toast。
- `routes/tabs/SyncTab.tsx`：目标卡片展示后端、状态徽标、远端地址/根目录、上次同步时间、结果摘要（上传/下载/删除/冲突/错误）、运行中阶段与进度条；支持测试连接、立即同步、暂停/恢复、编辑、删除确认（可选删状态库）、冲突列表展开。
- 添加/编辑向导：WebDAV/FTP/SFTP 切换、URL 或主机/端口、根路径、用户名、密码（编辑留空保持原凭据）、同步方向（双向/仅向上/仅向下）及缺失文件删除选项、启用/自动同步/间隔/排除规则/保存后立即同步。
- HTTP 映射：`sync.targets.list/add/update/remove/test/run/pause/resume/status/conflicts.list` 对应 `/api/sync/targets*`（PATCH 请求体为 patch 对象）。
- 测试：`SyncTab.test.tsx` 覆盖添加目标并触发首次同步、测试连接、暂停、立即同步与冲突列表；`http.test.ts` 覆盖同步路由映射；前端共 7 个测试文件、19 个用例通过。
