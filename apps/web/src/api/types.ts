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
}

export interface VaultStatusResult {
  locked: boolean;
  mounts: MountInfo[];
  syncs: unknown[];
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
