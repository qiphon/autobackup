// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import android from "../crates/mobile-permissions/android/src/main/java/com/qiphon/autobackup/permissions/BrowserSession.kt?raw";

// Exercise the exact fallback injected by old Android providers without a private profile.
const cleanup = android.match(/LEGACY_CLEANUP = """([\s\S]*?)"""/)[1];

it("clears both DOM stores, cache storage and workers even if one database is blocked", async () => {
  const session = {};
  const blocked = {};
  const unregister = vi.fn().mockResolvedValue(true);
  const workers = {getRegistrations: async () => [{unregister}]};
  const caches = {keys: async () => ["images", "assets"], delete: vi.fn().mockResolvedValue(true)};
  const db = {
    databases: async () => [{name:"site"}],
    deleteDatabase: vi.fn().mockReturnValue(blocked)
  };
  localStorage.setItem("login", "value");
  sessionStorage.setItem("state", "value");
  const run = new Function("window", "indexedDB", "navigator", "caches", cleanup);
  run(session, db, {serviceWorker:workers}, caches);
  await vi.waitFor(() => expect(blocked.onblocked).toBeTypeOf("function"));
  expect(session.__abStorageCleared).toBe(false);
  blocked.onblocked();
  await vi.waitFor(() => expect(session.__abStorageCleared).toBe(true));
  expect([localStorage.length,sessionStorage.length]).toEqual([0,0]);
  expect(db.deleteDatabase).toHaveBeenCalledWith("site");
  expect(caches.delete.mock.calls).toEqual([["images"],["assets"]]);
  expect(unregister).toHaveBeenCalledOnce();
});

it("tolerates unavailable storage APIs on older WebViews", async () => {
  const session = {};
  const clear = vi.fn();
  const run = new Function("window", "localStorage", "sessionStorage", "indexedDB", "navigator", "caches", cleanup);
  run(session, null, {clear}, {}, {}, undefined);
  await vi.waitFor(() => expect(session.__abStorageCleared).toBe(true));
  expect(clear).toHaveBeenCalledOnce();
});
