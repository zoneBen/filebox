import { describe, expect, it } from "vitest";

import { dictionaries } from "./index";

describe("i18n dictionaries", () => {
  it("have identical key sets and non-empty messages", () => {
    const zhKeys = Object.keys(dictionaries["zh-CN"]).sort();
    const enKeys = Object.keys(dictionaries["en-US"]).sort();
    expect(enKeys).toEqual(zhKeys);
    for (const key of zhKeys) {
      expect((dictionaries["zh-CN"] as Record<string, string>)[key].length).toBeGreaterThan(0);
      expect((dictionaries["en-US"] as Record<string, string>)[key].length).toBeGreaterThan(0);
    }
  });

  it("covers core error kinds", () => {
    for (const kind of [
      "INVALID_PASSWORD",
      "VAULT_LOCKED",
      "VAULT_MOUNTED",
      "MOUNT_DRIVER_MISSING",
      "MOUNT_POINT_BUSY",
      "KEY_FILE_INVALID",
      "DAEMON_UNAVAILABLE",
    ]) {
      expect((dictionaries["zh-CN"] as Record<string, string>)[`errors.${kind}`]).toBeTruthy();
      expect((dictionaries["en-US"] as Record<string, string>)[`errors.${kind}`]).toBeTruthy();
    }
  });
});
