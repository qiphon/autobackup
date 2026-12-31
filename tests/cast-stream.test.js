// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import ScreenCast from "../src/ScreenCast.vue";
import { invoke } from "../src/diagnostics";
import { captureJpeg, castReader } from "../src/castStream";
import BrowserCast from "../src/BrowserCast.vue";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

vi.mock("../src/diagnostics", () => ({ invoke: vi.fn() }));

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  invoke.mockReset();
});

function urls() {
  const url = { createObjectURL: vi.fn(() => "blob:frame"), revokeObjectURL: vi.fn() };
  vi.stubGlobal("URL", url);
  return url;
}

function packet(seq, size, age = 0) {
  const frame = new ArrayBuffer(size + 16);
  const trailer = new DataView(frame, size);
  trailer.setBigUint64(0, BigInt(seq));
  trailer.setUint32(8, age);
  trailer.setUint32(12, Math.ceil((size + 28) / 2500));
  return frame;
}

it("reuses a static picture, resets its cursor on errors and disposes late IPC replies", async () => {
  const url = urls();
  const reader = castReader("peer");
  invoke.mockResolvedValueOnce(packet(5, 300000)).mockResolvedValueOnce(packet(5, 0, 20000));
  expect(await reader.read()).toEqual({ image: "blob:frame", interval: 121 });
  expect(await reader.read()).toEqual({ image: "blob:frame", interval: 500 });
  expect(invoke).toHaveBeenLastCalledWith("screen_read", { link: "peer", after: 5 });
  expect(url.createObjectURL).toHaveBeenCalledOnce();
  reader.clear();
  expect(url.revokeObjectURL).toHaveBeenCalledOnce();
  invoke.mockResolvedValueOnce(packet(6, 5));
  const pending = reader.read();
  reader.close();
  expect(await pending).toBeUndefined();
  expect(invoke).toHaveBeenLastCalledWith("screen_read", { link: "peer" });
  expect(url.createObjectURL).toHaveBeenCalledOnce();
});

it("does not multiply the long-poll waiting period for static views", async () => {
  urls();
  const reader = castReader("peer");
  invoke.mockResolvedValueOnce(packet(1, 300000)).mockResolvedValueOnce(packet(1, 0, 20000))
    .mockResolvedValueOnce(packet(2, 300000));
  expect((await reader.read(8)).interval).toBe(121 * 8);
  expect((await reader.read(8)).interval).toBe(500);
  expect((await reader.read(8)).interval).toBe(121 * 8);
  reader.close();
});

it("handles the WebView JSON byte fallback and zero-cursor legacy frames", async () => {
  const url = urls();
  const reader = castReader("peer");
  invoke.mockResolvedValueOnce([...new Uint8Array(packet(0, 20))]).mockResolvedValueOnce(packet(1, 10));
  expect((await reader.read()).image).toBe("blob:frame");
  await reader.read();
  expect(invoke).toHaveBeenLastCalledWith("screen_read", { link: "peer" });
  reader.close();
  expect(url.revokeObjectURL).toHaveBeenCalledTimes(2);
});

it("limits desktop JPEG quality under pressure and retries oversized frames", async () => {
  const sizes = [1_125_001, 500, 400];
  const canvas = { toBlob: vi.fn(cb => cb({
    size: sizes.shift(), arrayBuffer: async () => new Uint8Array([0xff, 0xd8, 0xff]).buffer,
  })) };
  await captureJpeg(canvas, 1920, 0);
  await captureJpeg(canvas, 1920, 2);
  expect(canvas.toBlob.mock.calls.map(call => call[2])).toEqual([0.9, 0.45, 0.66]);
});

it("keeps browser pictures on a no-change response and resets the cursor on pause", async () => {
  vi.useFakeTimers();
  invoke.mockResolvedValueOnce([17, "jpeg"]).mockResolvedValueOnce([17, null]).mockResolvedValueOnce([18, "next"]);
  const view = mount(BrowserCast, { props: { source: "test" } });
  await view.get("button").trigger("click");
  await flushPromises();
  await vi.advanceTimersByTimeAsync(100);
  expect(invoke).toHaveBeenLastCalledWith("browser_cast_frame", { stop: false, after: 17 });
  expect(view.get("img").attributes("src")).toBe("data:image/jpeg;base64,jpeg");
  await view.get("button").trigger("click");
  await view.get("button").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("browser_cast_frame", { stop: false });
  expect(view.get("img").attributes("src")).toBe("data:image/jpeg;base64,next");
  view.unmount();
});

it("backs off a slow browser uploader, skips repeated images and later recovers quality", async () => {
  let now = 0;
  const s = {};
  const canvas = {
    getContext: () => ({ drawImage() {} }),
    toBlob: callback => callback(new Blob([new Uint8Array(10000)], { type: "image/jpeg" })),
  };
  const video = { videoWidth: 1920, videoHeight: 1080 };
  const ctx = {
    performance: { now: () => now }, Blob,
    document: { querySelector: () => ({ value: "1440" }) },
  };
  runInNewContext(readFileSync("crates/lan-transfer/src/cast.js", "utf8"), ctx);
  expect((await ctx.captureCast(s, video, canvas)).size).toBe(10000);
  now = 40;
  expect(ctx.castDelay(s)).toBe(40);
  expect(await ctx.captureCast(s, video, canvas)).toBeNull();
  now = 1800;
  expect((await ctx.captureCast(s, video, canvas)).size).toBe(0);
  for (let n = 0; n < 3; n++) {
    s.started = now; s.bytes = 500000;
    now += 100;
    expect(ctx.castDelay(s)).toBe(100);
  }
  expect(s.level).toBe(1);
  for (let n = 0; n < 24; n++) {
    s.started = now; s.bytes = 10000;
    now += 20;
    ctx.castDelay(s);
  }
  expect(s.level).toBe(0);
});

// This model runs the real Vue reader against a simulated iOS cache and HTTP
// long poll. A 60 Hz callback with >140 ms spacing yields a frame every 150 ms.
// Count responses issued in [0,60 s), including one still in transit at 60 s.
it.each([false, true])("paces 60 s of iOS frames at 40 ms per read (static=%s)", async still => {
  vi.useFakeTimers();
  const url = urls();
  const peer = { link: "peer", name: "iPhone" };
  const start = performance.now();
  const captured = time => still ? 1 : Math.floor(time / 150) + 1;
  const published = time => captured(Math.floor(time / 67) * 67);
  const stats = { requests: 0, pictures: 0, bytes: 0, maxInFlight: 0, encryptions: 0 };
  let inFlight = 0, previous = 0;
  for (let time = 0; time < 60000; time += 67) {
    const seq = captured(time);
    if (seq !== previous) stats.encryptions++;
    previous = seq;
  }
  invoke.mockImplementation(async (command, args) => {
    if (command === "cast_window_peers") return [[peer], ["peer"]];
    if (command !== "screen_read") throw Error("Unexpected IPC");
    stats.requests++;
    stats.maxInFlight = Math.max(stats.maxInFlight, ++inFlight);
    const now = performance.now() - start;
    const due = published(now) !== args.after ? now
      : still ? now + 900 : Math.ceil(args.after * 150 / 67) * 67;
    const seq = published(due);
    const bytes = seq === args.after ? 0 : 150000;
    if (bytes && due < 60000) {
      stats.pictures++;
      stats.bytes += bytes + 28;
    }
    await new Promise(resolve => setTimeout(resolve, due - now + 40));
    inFlight--;
    return packet(seq, bytes, still ? due : 0);
  });
  const view = mount(ScreenCast, { props: { peers: [], standalone: true } });
  await flushPromises();
  await vi.advanceTimersByTimeAsync(59999);
  view.unmount();
  console.log("cast_sim", { still, ...stats });
  expect(stats.maxInFlight).toBe(1);
  expect(stats.pictures).toBe(still ? 1 : 400);
  expect(stats.encryptions).toBe(stats.pictures);
  expect(stats.requests).toBeLessThanOrEqual(still ? 66 : 401);
  expect(url.createObjectURL).toHaveBeenCalledTimes(stats.pictures);
  expect(url.revokeObjectURL).toHaveBeenCalledTimes(stats.pictures);
});
