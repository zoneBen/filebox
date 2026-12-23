# 03 加密格式规范（自定义格式 v2，兼容读取 v1）

本文档定义 FileBox 密文格式，是实现的唯一权威规范。所有多字节整数均为**大端序**（网络字节序），除非特别注明。

## 1. 密码学原语

| 用途 | 算法 | 说明 |
|------|------|------|
| 密码 KDF | Argon2id | 默认 m=64 MiB, t=3, p=1；参数写入 vault.json 可调（上限 m=1 GiB, t=16, p=16） |
| 主密钥包装 | AES-256-GCM | 12B 随机 nonce，16B tag，AAD = vault_id 原始 16 字节 |
| 子密钥派生 | HKDF-SHA256 | salt = vault_id 字节，expand info 区分用途 |
| 文件内容加密 | AES-256-GCM | 每 chunk 独立 nonce + AAD；16B tag |
| 文件名加密 | AES-256-SIV (RFC 5297) | 确定性，AD = 所在目录 dir_id (16B) |
| 结构 MAC | HMAC-SHA256 截断 16B | 文件头 / 目录元数据 / 导出密钥校验 |
| 随机数 | `rand::rngs::OsRng`（CSPRNG） | 所有 nonce、salt、密钥、ID |

Rust 实现建议：`aes-gcm`（Aes256Gcm）、`aes-siv`（Aes256SivAead，64B key）、`argon2`、`hkdf` + `sha2`、`hmac`。

## 2. 密钥层级

```
password ──Argon2id(salt, params)──► KEK (32B)
                                      │ AES-256-GCM 解封
                                      ▼
master_key (32B random) ──HKDF-Expand-SHA256(master, salt=vault_id, info=...)──┬─► content_key (32B)  "filebox/v1/content"
                                                                               ├─► name_key    (64B)  "filebox/v1/name"
                                                                               ├─► mac_key     (32B)  "filebox/v1/mac"
                                                                               └─► reserved    (32B)  "filebox/v1/meta"
```

- `KEK = Argon2id(password, salt: 16B random, params)` 输出 32 字节。
- 主密钥为 32 字节 CSPRNG 随机数；改密时**只重新包装主密钥**，不重加密文件。
- 子密钥通过 HKDF-Expand 按上述 info 派生；`reserved` 预留用于未来元数据加密。
- 所有密钥材料在内存中使用 `Zeroizing`/`Secret` 包装，Drop 清零。

## 3. 保险箱配置文件 `.filebox/vault.json`

位于 `<vault-root>/.filebox/vault.json`，UTF-8 JSON（字段 Base64URL 无填充）：

```json
{
  "format": "filebox-vault",
  "version": 1,
  "vault_id": "9f1c2d3e4b5a4c6d8e7f0a1b2c3d4e5f",
  "created_at": "2026-12-22T08:00:00Z",
  "chunk_size": 4096,
  "kdf": {
    "algorithm": "argon2id",
    "m_cost_kib": 65536,
    "t_cost": 3,
    "p_cost": 1,
    "salt": "<base64url 16B>"
  },
  "master_key_wrap": {
    "algorithm": "aes-256-gcm",
    "nonce": "<base64url 12B>",
    "ciphertext": "<base64url 32B key || 16B tag>"
  }
}
```

约束与校验：

- `vault_id`：16 字节随机数，十六进制 32 字符存储（内存中为 `[u8;16]`）。也作为子密钥 HKDF salt 与解封 AAD。
- `chunk_size`：v1 仅允许 `4096`（未来可扩展 16384 等，打开时校验）。
- `version != 1` 必须拒绝打开并提示升级。
- 解封失败（GCM 校验失败）统一映射为 `Error::InvalidPasswordOrCorruptConfig`，不区分原因。
- 每个保险箱根目录必须存在有效 `.filebox-dir`；解锁后用 `mac_key` 校验其 MAC，失败说明密钥与目录不匹配或配置被替换。

## 4. 目录与文件名加密

### 4.1 目录元数据 `.filebox-dir`

每个密文目录（含根目录）下存在一个名为 `.filebox-dir` 的普通文件，40 字节：

| 偏移 | 长度 | 字段 | 说明 |
|-----|------|------|------|
| 0 | 4 | magic | ASCII `"FBD1"` |
| 4 | 1 | version | `0x01` |
| 5 | 1 | flags | 保留，0 |
| 6 | 2 | reserved | 0 |
| 8 | 16 | dir_id | 随机目录 ID（CSPRNG） |
| 24 | 16 | mac | `HMAC-SHA256(mac_key, bytes[0..24])[0..16]` |

### 4.2 文件名编码

```
plaintext_component : UTF-8 字符串（不含 '/' 与 NUL；在 Windows 上禁止保留名与结尾 '.'/' '）
name_key            : 64 字节 AES-256-SIV 密钥
ad                  : 父目录 dir_id（16 字节）
raw_cipher          : AES-256-SIV-Encrypt(name_key, ad, plaintext_bytes)  // 长度 = len + 16
encoded_name        : base64url_nopad( 0x01 || raw_cipher )
```

解码：

```
bytes = base64url_decode(encoded_name)        // 失败 → 名称非法
bytes[0] 必须 == 0x01
raw_cipher = &bytes[1..]
plaintext  = AES-256-SIV-Decrypt(name_key, ad=dir_id, raw_cipher)  // 认证失败 → 条目损坏
```

约束：

- **确定性加密**：同一目录下相同文件名总是得到相同密文名，支持 O(1) 按名查找，无需索引。
- **跨目录防替换**：AD 绑定父目录 `dir_id`，把密文条目移动到其他目录将无法解密。
- **名称长度上限**：编码后文件名长度 ≤ 255 字节（ext4/NTFS 限制）。
  `base64url(1 + plen + 16) ≤ 255` → 原始字节 ≤ 191 → `plen ≤ 174` 字节（UTF-8）。
  超长返回 `Error::NameTooLong`（挂载层映射 `ENAMETOOLONG`）。建议 UI/CLI 创建前校验。
- 保留名：`".filebox"`、`".filebox-dir"` 在明文视图中禁止创建/查找，VFS 层直接拒绝。
- 路径分隔统一为 `/`；Windows 挂载层将 `\` 归一化为 `/`；大小写敏感语义与底层存储一致（不额外做大小写折叠）。
- 非 UTF-8 文件名（Linux 可能出现）v1 不支持，返回 `EILSEQ`/`EINVAL`。

### 4.3 明文路径 → 密文路径

解析 `/a/b/c.txt`：

1. 读取根 `.filebox-dir` 得 `root_dir_id`。
2. `a` → `enc("a", ad=root_dir_id)`，进入该密文目录，读取其 `.filebox-dir` 得 `id_a`。
3. `b` → `enc("b", ad=id_a)`，读取 `id_ab`。
4. `c.txt` → `enc("c.txt", ad=id_ab)`，得到密文文件。

所有路径在进入核心层前做校验：拒绝 `..`、`/`、NUL、空组件、`.filebox` 系列保留名；不跟随符号链接。

## 5. 文件内容格式

### 5.1 文件头（40 字节）

| 偏移 | 长度 | 字段 | 说明 |
|-----|------|------|------|
| 0 | 4 | magic | ASCII `"FBX2"`（当前 v2；旧文件 `"FBX1"` 仅兼容读取并在首次写入时升级） |
| 4 | 1 | version | `0x02`（v2；旧文件 `0x01`） |
| 5 | 1 | flags | bit0=0 保留（全 0） |
| 6 | 1 | chunk_exp | 默认 `12`（chunk=4096）；必须等于 vault 配置 |
| 7 | 1 | reserved | 0 |
| 8 | 16 | file_id | CSPRNG 随机文件 ID |
| 24 | 16 | header_mac | `HMAC-SHA256(mac_key, bytes[0..24])[0..16]` |

打开文件必须先校验 magic、version、chunk_exp 与 `header_mac`；任一失败 → `Error::CorruptFile`（挂载层 `EIO`）。空文件仅包含 40 字节头。v2 解析同样接受 `FBX1`/version `0x01` 的 v1 文件用于读取；对 v1 文件首次写入时会在原偏移原地重写所有 chunk（新随机 file_id、新 nonce、新 header）并最后写入 `FBX2` 头，完成升级。目录元数据（`FBD1`/version 1）与 vault 配置格式未改变。

### 5.2 分块布局

```
[ header 40B ]
[ chunk 0 ] [ chunk 1 ] ... [ chunk n-1 ]
```

- `chunk_size = 1 << chunk_exp` = 4096（明文每块最多 4096 字节）。
- 密文膨胀：每 chunk 20 字节（4B seq + 16B tag）+ 文件头 40B；无填充。
- 非末尾 chunk 必须恰好为完整 4096 字节明文；末尾 chunk 为 1..=4096 字节。

### 5.3 密文 chunk 布局与 Nonce

AES-GCM 要求同一密钥下 nonce 绝不重复用于不同明文；文件可被反复随机重写，因此每个 chunk 携带随机 `nonce_seq`，每次重写该块都生成新值；v2 的 nonce 同时绑定 `chunk_index`，使同一文件不同块的 nonce 确定性不同，消除了大文件跨块随机碰撞。

| 偏移 | 长度 | 字段 |
|-----|------|------|
| 0 | 4 | `nonce_seq`（随机 u32；每次重写该块生成新值） |
| 4 | plen | ciphertext（plen = 明文长度） |
| 4+plen | 16 | GCM tag |

- **v2 nonce（12 字节）**：`file_id[0..4] || chunk_index.to_be_bytes() || nonce_seq.to_be_bytes()`
- **v1 legacy nonce（仅兼容读取/升级，12 字节）**：`file_id[0..8] || nonce_seq.to_be_bytes()`；v1 与大文件多块同时写入时 32 位随机 seq 存在生日碰撞风险，故已废弃写入；升级时重新生成 file_id 并全部按 v2 重加密。
- `aad = header[0..24] || (chunk_index as u64).to_be_bytes()`（32 字节，含 magic/version 等头前缀，v1/v2 域分离）
- 非末尾 chunk 的 plen 固定 4096 → 密文块大小 `4 + 4096 + 16 = 4116`；末尾块大小 `4 + plen + 16`，`plen ∈ [1, 4096]`，即末尾块大小 ∈ `[21, 4116]`。
- 空文件：密文大小 = 40（仅文件头，无 chunk）。
- 单文件上限：chunk_index 0..2^32-1 ≈ 16 TiB；超出拒绝写入（`EFBIG`）。
- `file_id` 与 `nonce_seq` 均由 CSPRNG 生成；同一块重写时保证新 `nonce_seq` 不等于旧值。

**明文大小计算**（给定密文文件总长 `ct_len`）：

```
if ct_len == 40: plaintext_len = 0
else:
  body = ct_len - 40
  // 前 n-1 块各 4116，最后一块 21..=4116
  n = ceil(body / 4116)                // n >= 1
  last = body - (n-1)*4116
  if last < 21 or last > 4116: invalid layout
  plaintext_len = (n-1)*4096 + (last - 20)
```

**随机读写**：

- 读偏移 `off`：`chunk_index = off / 4096`，块内偏移 `off % 4096`；定位密文偏移 `40 + chunk_index * 4116`（末尾块更短但起点公式不变）。
- 写偏移 `off` 长度 `len`：跨块循环，读取目标块（若存在）→ 修改明文 → 生成新 `nonce_seq` 重新加密 → 写回原位；若扩展超出当前块数，追加新块（文件中间稀疏空洞以全零明文块补齐，v1 不支持稀疏文件）。
- 截断：
  - 缩小到块边界：删除后续 chunk，若新长度为 0 保留 40B 头；末尾完整块不需要重加密（其 AAD 只含 index）。
  - 缩小到块内：解密末尾块、截断明文、新 `nonce_seq` 重加密。
  - 扩展：将末尾块（如非对齐）改写为新长度，追加零块（末尾可短）；不做稀疏。
- 并发：同一文件写入由上层句柄互斥串行化；chunk 更新需保证崩溃一致性（见 04 文档“写入与崩溃一致性”）。

### 5.4 完整性边界与已知限制

- 逐块 AEAD + 头 MAC 提供内容完整性、chunk 重排/错位检测（AAD 含 index）、跨文件替换检测（file_id 与 content_key）。
- **整文件截断/尾部 chunk 删除**在纯自包含格式下无法完全检测（与 gocryptfs 相同的固有限制）；通过备份/同步基线与可选未来 manifest 缓解。文档明确此限制。
- 不隐藏文件大小（由密文长度可推算近似明文长度）与 mtime（沿用底层文件系统）。
- 重命名/移动目录不会重加密内部条目（dir_id 随目录走），安全模型接受此行为（目录整体移动合法）。

## 6. 恢复密钥（导出文件）格式概览

详细流程见 [08-key-management.md](08-key-management.md)。文件扩展名 `.fbkey`，JSON 封装，含：

```json
{
  "format": "filebox-key",
  "version": 1,
  "vault_id": "9f1c2d3e4b5a4c6d8e7f0a1b2c3d4e5f",
  "protection": "passphrase" | "none",
  "master_key": "<base64url 32B>" | null,
  "wrap": { "algorithm": "aes-256-gcm", "kdf": {...}, "nonce": "...", "ciphertext": "..." } | null,
  "created_at": "2026-12-22T08:00:00Z",
  "checksum": "<base64url 16B>"
}
```

- `checksum = base64url(SHA-256("filebox-key\0" || version || vault_id_bytes || master_key_bytes)[0..16])`
- 推荐 `protection = "passphrase"`（独立恢复口令至少 8 字符、最多 1024 字节，Argon2id + AES-GCM 包装主密钥）；`none` 仅作为用户明确选择的无口令备份，前端显示高危告警并要求勾选风险确认，后端要求 `confirm_insecure: true`。
- 导入校验 checksum 与 vault_id；导入后由用户设置新 vault 密码（重新包装主密钥）。

## 7. 测试向量与合规检查

- 单元测试覆盖：头/MAC、AAD、nonce 构造、文件名 SIV 往返与篡改、dir 元数据、空文件、单块/跨块/截断、非对齐大小计算、超长名称、错误密文长度。
- 固定测试向量（固定密钥/随机种子）写入 `fixtures/format_vectors/v2.json`，同时保留 `v1.json` 验证旧格式兼容读取；任何格式改动必须升级版本号并补充迁移策略。
- 属性测试：任意 `(offset, len, data)` 写入序列后的读回一致；随机块顺序读取一致；篡改任意字节解密必失败。
