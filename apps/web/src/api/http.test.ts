import { afterEach, describe, expect, it, vi } from "vitest";

import { createHttpTransport, httpRequestFor } from "./http";
import { ApiError } from "./transport";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("httpRequestFor", () => {
  it("maps vault and mount methods to REST endpoints", () => {
    expect(httpRequestFor("vault.list", {})).toEqual({ method: "GET", path: "/api/vaults" });
    expect(
      httpRequestFor("vault.unlock", { vault_id: "abc", password: "pw", remember: true }),
    ).toEqual({
      method: "POST",
      path: "/api/vaults/abc/unlock",
      body: { password: "pw", remember: true },
    });
    expect(httpRequestFor("vault.remove", { vault_id: "abc", delete_data: true })).toEqual({
      method: "DELETE",
      path: "/api/vaults/abc?delete_data=true",
    });
    expect(httpRequestFor("mount.unmount", { mount_id: "m 1" })).toEqual({
      method: "DELETE",
      path: "/api/mounts/m%201",
    });
    expect(httpRequestFor("key.export", { vault_id: "v", out_path: "/tmp/k.fbkey", protection: "none" })).toEqual({
      method: "POST",
      path: "/api/vaults/v/key/export",
      body: {
        out_path: "/tmp/k.fbkey",
        protection: "none",
        passphrase: null,
        confirm_insecure: false,
      },
    });
    expect(httpRequestFor("config.update", { log_level: "debug" })).toEqual({
      method: "PATCH",
      path: "/api/config",
      body: { log_level: "debug" },
    });
    expect(httpRequestFor("auth.login", { token: "tok" })).toEqual({
      method: "POST",
      path: "/api/auth/login",
      body: { token: "tok" },
    });
    expect(httpRequestFor("auth.logout", {})).toEqual({
      method: "POST",
      path: "/api/auth/logout",
      body: {},
    });
    expect(httpRequestFor("sync.accounts.list", {})).toEqual({
      method: "GET",
      path: "/api/sync/accounts",
    });
    expect(
      httpRequestFor("sync.account.add", {
        name: "NAS",
        backend: "webdav",
        config: { url: "https://nas.example.com/dav" },
        secrets: { password: "pw" },
      }),
    ).toEqual({
      method: "POST",
      path: "/api/sync/accounts",
      body: {
        name: "NAS",
        backend: "webdav",
        config: { url: "https://nas.example.com/dav" },
        secrets: { password: "pw" },
      },
    });
    expect(
      httpRequestFor("sync.account.update", {
        account_id: "acc 1",
        patch: { name: "Renamed" },
      }),
    ).toEqual({
      method: "PATCH",
      path: "/api/sync/accounts/acc%201",
      body: { name: "Renamed" },
    });
    expect(httpRequestFor("sync.account.remove", { account_id: "acc1" })).toEqual({
      method: "DELETE",
      path: "/api/sync/accounts/acc1",
    });
    expect(httpRequestFor("sync.account.test", { account_id: "acc1" })).toEqual({
      method: "POST",
      path: "/api/sync/accounts/acc1/test",
      body: {},
    });
    expect(httpRequestFor("sync.targets.list", { vault_id: "v1" })).toEqual({
      method: "GET",
      path: "/api/sync/targets?vault_id=v1",
    });
    expect(
      httpRequestFor("sync.target.update", { target_id: "t1", patch: { name: "NAS" } }),
    ).toEqual({
      method: "PATCH",
      path: "/api/sync/targets/t1",
      body: { name: "NAS" },
    });
    expect(httpRequestFor("sync.run", { target_id: "t1" })).toEqual({
      method: "POST",
      path: "/api/sync/targets/t1/run",
      body: {},
    });
    expect(httpRequestFor("sync.conflicts.list", { target_id: "t1" })).toEqual({
      method: "GET",
      path: "/api/sync/targets/t1/conflicts",
    });
    expect(httpRequestFor("unknown.method", {})).toBeNull();
  });
});

describe("createHttpTransport", () => {
  it("unwraps ok envelopes and sends JSON headers", async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      status: 200,
      ok: true,
      text: async () => JSON.stringify({ ok: true, data: { version: "0.1.0" } }),
    });
    vi.stubGlobal("fetch", fetchMock);
    const transport = createHttpTransport();

    const result = await transport.call<{ version: string }>("system.ping");
    expect(result.version).toBe("0.1.0");
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/system/ping",
      expect.objectContaining({
        method: "GET",
        credentials: "same-origin",
        headers: expect.objectContaining({
          "Content-Type": "application/json",
          "X-FileBox-Request": "1",
        }),
      }),
    );
  });

  it("maps error envelopes to ApiError with kind", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue({
        status: 400,
        ok: false,
        text: async () =>
          JSON.stringify({
            ok: false,
            error: { kind: "INVALID_PASSWORD", message: "nope", code: -32001 },
          }),
      }),
    );
    const transport = createHttpTransport();
    await expect(
      transport.call("vault.unlock", { vault_id: "v", password: "bad" }),
    ).rejects.toMatchObject({
      kind: "INVALID_PASSWORD",
      message: "nope",
      code: -32001,
    });
  });

  it("maps 401 to UNAUTHENTICATED and unknown methods to METHOD_NOT_FOUND", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue({
        status: 401,
        ok: false,
        text: async () => "",
      }),
    );
    const transport = createHttpTransport();
    const error = await transport.call("vault.list").catch((err: unknown) => err);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).kind).toBe("UNAUTHENTICATED");

    await expect(transport.call("no.such.method")).rejects.toMatchObject({
      kind: "METHOD_NOT_FOUND",
    });
  });
});
