export type {
  AppInfoResult,
  ConfigGetResult,
} from "../api/types";

/** Backend config.update params always omit the read-only version field. */
export type VaultConfigPatch = Partial<
  Omit<import("../api/types").ConfigGetResult, "version">
>;
