// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import Camera360Tile from "../src/Camera360Tile.vue";
import catalog from "../src/diagnosticEvents.json";

vi.mock("@tauri-apps/api/core", () => ({invoke:vi.fn(), convertFileSrc:vi.fn()}));
const playback = () => invoke.mock.calls
  .filter(([cmd,args]) => cmd === "write_system_log" && args.event === "camera_playback")
  .map(([,args]) => args);
let view, clock;
async function message(type, reason, stage) {
  window.dispatchEvent(new MessageEvent("message", {
    origin:"null", source:view.get("iframe").element.contentWindow,
    data:{type,reason,stage,message:"https://private/?token=private"},
  }));
  await flushPromises();
}
beforeEach(async () => {
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout"]});
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  clock = vi.spyOn(performance, "now").mockReturnValue(100);
  let id = 0;
  invoke.mockReset().mockImplementation(async cmd => {
    if (cmd === "camera360_open") return {lease:"private-" + ++id,url:"http://127.0.0.1:4000/private"};
  });
  view = mount(Camera360Tile, {attachTo:document.body, props:{
    device:"private-id", name:"前门", channel:2, ptz:false,
  }});
  await flushPromises();
});
afterEach(() => {
  view.unmount();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it("仅向隔离播放器委派自动播放", () => {
  const iframe = view.get("iframe");
  expect(iframe.attributes("allow")).toBe("autoplay");
  expect(iframe.attributes("sandbox")).toBe("allow-scripts");
});

it.each([
  ["sdkLoad","camera360Load","脚本超时"],
  ["sdkInit","camera360Init","初始化 360 播放器超时"],
  ["sdkReady","camera360Ready","等待首帧超时"],
])("启动阶段 %s 更新超时提示，但不延长首帧期限，重连重置阶段", async (stage, step, label) => {
  await vi.advanceTimersByTimeAsync(24000);
  await message("loading", undefined, stage);
  await message("loading", undefined, "private");
  await vi.advanceTimersByTimeAsync(1000);
  expect(view.text()).toContain(label);
  expect(playback()[0].details).toMatchObject({step, reason:"timeout"});
  await vi.advanceTimersByTimeAsync(26000);
  expect(playback()[1].details).toMatchObject({step:"camera360Wait", reason:"timeout"});
});

it.each([
  ["sdkExecute","脚本执行失败"], ["sdkExport","未提供播放入口"],
  ["sdkLoad","脚本加载失败"], ["sdkInit","初始化失败"], ["sdkBlocked","安全策略"],
  ["sdkWorker","解码组件加载失败"], ["sdkSocket","视频流连接失败"], ["sdkDecode","解码失败"],
  ["sdkWebGL","WebGL"], ["sdkStop","播放器已停止"], ["sdkError","播放器异常"],
  ["leaseExpired","预览会话已失效"],
])("会话已创建但未显示首帧时，画面和日志都指出 360 播放故障 %s", async (reason, label) => {
  clock.mockReturnValue(370);
  await message("error", reason);
  expect(playback()).toEqual([{event:"camera_playback", state:"retry", details:{
    step:"camera360Wait", reason, channel:2, attempt:1, elapsedMs:270,
  }}]);
  expect(catalog.reasons[reason]).toContain(label);
  expect(view.text()).toContain(catalog.reasons[reason]);
  expect(view.text()).toContain("1 秒后重连");
  expect(view.text() + JSON.stringify(playback())).not.toContain("private");
});

it.each([undefined, "http403", "constructor", "private", ["sdkInit"], {toString:"private"}]
  .map(reason => [reason]))("忽略播放器未声明的错误内容 %j", async reason => {
  await message("error", reason);
  expect(playback()[0].details.reason).toBe("sdkError");
  expect(view.text()).toContain("播放器异常");
  expect(view.text() + JSON.stringify(playback())).not.toContain("private");
});

it("分别标识等待首帧超时、重连恢复、直播中断以及已播放后的解码失败", async () => {
  await vi.advanceTimersByTimeAsync(25000);
  expect(view.text()).toContain("首帧超时");
  await vi.advanceTimersByTimeAsync(1000);
  await message("playing");
  await message("loading", undefined, "sdkInit");
  await vi.advanceTimersByTimeAsync(15000);
  expect(view.text()).toContain("直播画面更新超时");
  await vi.advanceTimersByTimeAsync(2000);
  await message("playing");
  await message("error", "sdkDecode");
  expect(playback().map(({state,details:d}) => [state,d.step,d.reason,d.attempt])).toEqual([
    ["retry","camera360Wait","timeout",1],
    ["recovered","cameraFirst",undefined,1],
    ["retry","cameraLive","timeout",2],
    ["recovered","cameraFirst",undefined,2],
    ["retry","cameraLive","sdkDecode",3],
  ]);
});

it("360 明确要求重新登录后停止自动重连，保留手动操作", async () => {
  const original=invoke.getMockImplementation();
  invoke.mockImplementation(async (cmd,args)=>{
    if (cmd==="camera360_open") throw "360 登录已过期，请重新登录。";
    return original(cmd,args);
  });
  await message("error","sdkSocket");
  await vi.advanceTimersByTimeAsync(60000);
  expect(playback().map(({state,details})=>[state,details.reason])).toEqual([["retry","sdkSocket"],["error","auth"]]);
  expect(view.text()).toContain("请重新登录");
  expect(view.text()).not.toContain("秒后重连");
  expect(view.text()).toContain("立即重连");
});
