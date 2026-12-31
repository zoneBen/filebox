export type MountStatus =
  | "starting"
  | "mounted"
  | "unmounting"
  | "stopped"
  | "error";

export interface MountInfo {
  mount_id: string;
  vault_id: string;
  mount_point: string;
  read_only: boolean;
  status: MountStatus;
  started_at: string;
  error?: string | null;
}

export interface VaultSummary {
  id: string;
  name: string;
  storage_path: string;
  created_at: string;
  locked: boolean;
  mounts: MountInfo[];
  last_mount_point?: string | null;
}

export interface MountCandidatesResult {
  vault_id: string;
  platform: string;
  saved_mount_point?: string | null;
  candidates: string[];
}

export interface VaultStatusResult {
  locked: boolean;
  mounts: MountInfo[];
  syncs: unknown[];
}

export interface VaultUsageResult {
  vault_id: string;
  storage_path: string;
  total_bytes: number;
  file_count: number;
}

export interface PingResult {
  version: string;
  pid: number;
  uptime_secs: number;
}

export interface AppInfoResult {
  version: string;
  os: string;
  home: string;
  config_dir: string;
  logs_dir: string;
  run_dir: string;
  data_dir: string;
  socket: string;
}

export interface ConfigGetResult {
  version: number;
  language: string;
  log_level: string;
  attr_ttl_ms: number;
  mount_default_uid: number;
  mount_default_gid: number;
  web_enabled: boolean;
  web_bind: string;
  web_port: number;
  trust_this_machine: boolean;
}

export interface KdfParams {
  algorithm: string;
  m_cost_kib: number;
  t_cost: number;
  p_cost: number;
  salt: string;
}

export interface VaultCreateParams {
  name: string;
  storage_path: string;
  password: string;
  kdf?: KdfParams | null;
}

export interface VaultRegisterParams {
  name: string;
  storage_path: string;
}

export interface VaultImportParams {
  name: string;
  storage_path: string;
  key_file_path?: string;
  key_content?: string | null;
  key_passphrase?: string | null;
  new_password: string;
  kdf?: KdfParams | null;
}

export interface VaultUnlockResult {
  mountable: boolean;
}

export interface MountParams {
  vault_id: string;
  mount_point: string;
  read_only: boolean;
  allow_other: boolean;
}

export interface KeyExportResult {
  path: string;
  checksum: string;
}

export interface VaultEvent {
  vault_id: string;
  state: string;
  error?: string | null;
}

export interface MountEvent {
  mount_id: string;
  vault_id: string;
  status: MountStatus;
  mount_point: string;
  error?: string | null;
}

export interface ToastEvent {
  level: string;
  title: string;
  message: string;
}

export interface ConnectionStatus {
  connected: boolean;
  endpoint?: string;
  error?: string | null;
}

export type SyncRunState = "idle" | "queued" | "running" | "error";

export interface SyncProgress {
  done: number;
  total: number;
  current?: string | null;
}

export interface SyncSummaryInfo {
  uploaded: number;
  downloaded: number;
  deleted: number;
  conflicts: number;
  errors: number;
  deferred: number;
  uploaded_bytes: number;
  quota_used_bytes: number;
  scanned_local: number;
  scanned_remote: number;
  started_at: string;
  finished_at: string;
}

export interface SyncStatusInfo {
  target_id: string;
  vault_id: string;
  state: SyncRunState;
  phase?: string | null;
  progress?: SyncProgress | null;
  result?: SyncSummaryInfo | null;
  error?: string | null;
  last_sync_at?: string | null;
  next_planned_at?: string | null;
  paused: boolean;
  running: boolean;
}

export type SyncDirection = "bidirectional" | "upload" | "download";
export type SyncBackendKind = "webdav" | "ftp" | "sftp";

export interface SyncAccountInfo {
  id: string;
  name: string;
  backend: SyncBackendKind | string;
  config: Record<string, unknown>;
  has_secret: boolean;
  target_count: number;
}

export interface SyncAccountAddInput {
  name: string;
  backend: SyncBackendKind;
  config: Record<string, unknown>;
  secrets: Record<string, unknown>;
}

export interface SyncAccountPatch {
  name?: string;
  backend?: SyncBackendKind;
  config?: Record<string, unknown>;
  secrets?: Record<string, unknown>;
}

export interface SyncTargetInfo {
  id: string;
  vault_id: string;
  name: string;
  account_id: string;
  account_name: string;
  backend: SyncBackendKind | string;
  root: string;
  enabled: boolean;
  auto_sync: boolean;
  interval_secs: number;
  conflict_policy: string;
  direction: SyncDirection;
  delete_remote_missing_local: boolean;
  delete_local_missing_remote: boolean;
  daily_upload_limit_bytes: number;
  exclude: string[];
  config: Record<string, unknown>;
  has_secret: boolean;
  status: SyncStatusInfo;
}

export interface SyncTargetAddInput {
  vault_id: string;
  name: string;
  account_id?: string;
  /** Inline account fields kept for backward compatibility. */
  backend?: SyncBackendKind;
  root: string;
  config?: Record<string, unknown>;
  secrets?: Record<string, unknown>;
  options: {
    enabled: boolean;
    auto_sync: boolean;
    interval_secs: number;
    conflict_policy: string;
    direction: SyncDirection;
    delete_remote_missing_local: boolean;
    delete_local_missing_remote: boolean;
    daily_upload_limit_bytes: number;
    exclude: string[];
  };
}

export interface SyncTargetPatch {
  name?: string;
  account_id?: string;
  backend?: SyncBackendKind;
  root?: string;
  config?: Record<string, unknown>;
  secrets?: Record<string, unknown>;
  enabled?: boolean;
  auto_sync?: boolean;
  interval_secs?: number;
  conflict_policy?: string;
  direction?: SyncDirection;
  delete_remote_missing_local?: boolean;
  delete_local_missing_remote?: boolean;
  daily_upload_limit_bytes?: number;
  exclude?: string[];
}

export interface SyncTargetTestResult {
  ok: boolean;
  latency_ms: number;
  message?: string | null;
}

export interface ConflictRecordInfo {
  id: number;
  rel_path: string;
  conflict_path: string;
  detected_at: string;
  resolved_at?: string | null;
  local_kept: boolean;
}

export interface SyncEventPayload {
  target_id: string;
  phase?: string;
  progress?: SyncProgress;
  result?: SyncSummaryInfo;
  error?: string;
}

export interface ConflictEventPayload {
  target_id: string;
  rel_path: string;
  conflict_path: string;
}
