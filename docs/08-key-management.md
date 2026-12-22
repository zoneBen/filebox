# 08 密钥管理与恢复密钥导出

## 1. 密钥生命周期

```text
创建保险箱（vault.create）
  password ─Argon2id→ KEK ─AES-GCM→ 包装随机 master_key → vault.json
  生成根 .filebox-dir（MAC with mac_key）
        │
        ├─► 日常解锁：password → KEK → 解封 master_key → 校验根 dir_meta MAC
        ├─► 修改密码：解封旧 master_key → 用新密码重新封装（原子替换 vault.json；不重加密文件）
        └─► 导出恢复密钥：master_key → .fbkey 文件（口令保护或明文）
                │
                └─► 导入恢复密钥（新设备/丢失密码）：.fbkey → master_key → 用户设置新密码 → 生成/更新 vault.json
```

- 主密钥一经创建永不变更（v1 不做密钥轮换/重加密）；恢复密钥始终有效，直到用户主动销毁/删除保险箱数据。
- 密码只用于保护主密钥的包装，不直接参与文件加解密；因此改密码代价低。

## 2. 导出恢复密钥 `.fbkey`

### 2.1 文件格式

UTF-8 JSON，扩展名 `.fbkey`：

```json
{
  "format": "filebox-key",
  "version": 1,
  "vault_id": "9f1c2d3e4b5a4c6d8e7f0a1b2c3d4e5f",
  "protection": "passphrase",
  "master_key": null,
  "wrap": {
    "algorithm": "aes-256-gcm",
    "kdf": {
      "algorithm": "argon2id",
      "m_cost_kib": 65536,
      "t_cost": 3,
      "p_cost": 1,
      "salt": "<base64url 16B>"
    },
    "nonce": "<base64url 12B>",
    "ciphertext": "<base64url 32B || 16B tag>"
  },
  "created_at": "2026-12-22T08:00:00Z",
  "checksum": "<base64url 16B>"
}
```

明文保护模式（`protection: "none"`）：

```json
{
  "format": "filebox-key",
  "version": 1,
  "vault_id": "9f...",
  "protection": "none",
  "master_key": "<base64url 32B>",
  "wrap": null,
  "created_at": "...",
  "checksum": "<base64url 16B>"
}
```

字段规则：

- `protection = "passphrase"`：`master_key` 必须 `null`；`wrap` 必须存在。`wrap` 的包装密钥 = `Argon2id(passphrase, wrap.kdf)`，AAD = `"filebox-key" || vault_id_bytes`（ASCII 前缀 + 16 字节 vault_id），明文为主密钥 32 字节。
- `protection = "none"`：`master_key` 必须存在；`wrap` 必须 `null`。
- `checksum`：对**解密后的主密钥**计算：`base64url(SHA-256(b"filebox-key\0" || version_u8 || vault_id_bytes || master_key_bytes)[0..16])`。
  - 对 `passphrase` 模式，导入时先解密得到主密钥再校验 checksum；口令错误/文件损坏均体现为解密失败或校验失败，统一报 `KEY_FILE_INVALID_OR_WRONG_PASSPHRASE`。
- 校验 `format == "filebox-key"`、`version == 1`、`vault_id` 为 32 位 hex、`vault_id` 与目标存储目录现有 `.filebox/vault.json`（若存在）一致，不一致拒绝导入并提示。
- 导入时拒绝额外执行：不执行任何脚本、不做路径拼接；所有字段严格长度校验（主密钥 32B、salt 16B、nonce 12B、密文 48B）。

### 2.2 导出流程

1. 仅允许对**已解锁**的 vault 导出？——**设计决策**：允许已解锁 vault 导出（内存有主密钥）；锁定状态需先解锁。也允许 `protection=passphrase` 但已知主密钥即可，统一走会话。
2. 调用 `key.export { vault_id, out_path, protection, passphrase? }`：
   - `protection = "passphrase"` 时校验口令强度（长度 ≥ 8 且不明显弱；或调用 zxcvbn 风格启发式，失败返回可读提示，G 未强制阻断但警告）。
   - `protection = "none"` 时必须带 `confirm_insecure: true`（GUI 已二次确认）。
   - 写入：先写同目录临时文件 `.tmp` 并按需设置权限（Unix 0600），`fsync` 后原子重命名；Windows 设置 ACL 仅当前用户（可简化依赖用户目录权限）。
   - 响应不含主密钥本身；日志不记录。
3. 导出后 UI 显示文件路径、创建时间、校验指纹（`checksum`）以便用户记录。

## 3. 导入恢复密钥

入口：GUI 引导页/CLI `vault import`，`vault.import { name, storage_path, key_file_path, key_passphrase?, new_password }`。

流程：

1. 读取并解析 `.fbkey`，校验格式与 checksum（必要时解包口令），得到 `master_key`、`vault_id`。
2. 检查 `storage_path`：
   - **新目录/空目录**：创建 `.filebox/`，用新密码（Argon2id 新 salt）包装 `master_key` 写 `vault.json`（保留 vault_id）；同时生成根 `.filebox-dir`？—— 若目标目录已有密文数据（从云端/旧备份同步而来），根 `.filebox-dir` 已存在，**不得覆盖**；只有空目录才创建初始 `.filebox-dir` 与可选初始内容。
   - **已有密文库**：读取其 `.filebox/vault.json`：
     - 若存在且 `vault_id` 一致：用新密码重新包装 `master_key` 并原子替换 `vault.json`（等价于“重置密码”）。
     - 若 vault_id 不一致：拒绝，提示密钥与保险箱不匹配。
     - 若 `.filebox/vault.json` 不存在但有 `.filebox-dir`：用主密钥校验根 dir_meta MAC（MAC 通过才说明密钥匹配），通过则生成新的 `vault.json`（新 salt、包装主密钥、vault_id 取密钥文件中的值）。MAC 失败 → 拒绝（密钥不匹配或数据损坏）。
3. 写入后立即校验：用新密码走一遍解锁流程 + 根 `.filebox-dir` MAC 校验，失败则回滚/不保留写入（临时文件方案）。
4. 注册到 vaults 注册表并可自动解锁/锁定状态由 UI 决定。

> 跨设备使用建议：在新设备上创建空目录 → 使用恢复密钥导入（设置该设备自己的密码）→ 配置同步目标并拉取密文库（同步仅传输密文）。`vault.json` 不参与同步，因此每台设备的密码可独立。

## 4. 修改密码

`key.change_password { vault_id, old_password, new_password }`（或对已解锁会话校验 old 后设置 new）：

1. 现有 `vault.json` 用 `old_password` 解封主密钥（必须成功，即便会话已解锁也要验证旧密码）。
2. 生成新 salt（16B 新随机）与新 wrap nonce；新 KEK = Argon2id(new_password, new_salt)；包装主密钥。
3. 原子替换 `vault.json`（写临时文件 → fsync → rename）；保留原 KDF 参数档位（或允许高级选项调整）。
4. 失败不改动原文件。若开启“记住密码”，更新 keyring 中的密码为新密码；否则移除旧记录。
5. 返回成功；无需重加密文件、无需卸载挂载（会话主密钥不变）。

## 5. 密钥内存与安全规范

- 主密钥与子密钥类型：
  ```rust
  pub struct MasterKey(Zeroizing<[u8; 32]>);
  pub struct Subkeys {
      pub content: Zeroizing<[u8; 32]>,
      pub name: Zeroizing<[u8; 64]>,
      pub mac: Zeroizing<[u8; 32]>,
      pub meta: Zeroizing<[u8; 32]>,
  }
  ```
  不实现 `Clone`（或手动实现时保持安全）；`Debug` 输出固定 `"<redacted>"`。
- `VaultSession` 持有 `Subkeys`，使用 `Arc<VaultSession>` 共享；锁定 vault 时 drop 所有引用，`Zeroizing` 清零。任何缓存（块 LRU 等）随会话释放；可能含明文的块缓存不得写入磁盘/日志。
- 不将密钥/密码经 IPC 返回给客户端（除导出命令在 daemon 内直接写文件，不返回密钥内容）；`key.export` 返回路径与 checksum 公共部分。
- 子进程/内存转储不在 v1 防护模型内；文档如实说明（不宣称抗内存取证）。
- 剪贴板不用于密钥传递。

## 6. 密钥丢失与灾难恢复说明

- 忘记密码且无恢复密钥：数据不可恢复（设计如此，无后门）。
- 恢复密钥文件损坏：checksum 校验失败提示重新选择备份。
- 同步远端只有密文，无法在无密钥情况下恢复明文。
- 可选的后续增强（不在 v1）：密钥轮换（重加密）、多恢复密钥（不同口令保护同一主密钥的多份导出）。
