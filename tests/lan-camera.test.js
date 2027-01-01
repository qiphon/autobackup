// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import LanCamera from "../src/LanCamera.vue";
import { disableTvNavigation, enableTvNavigation } from "../src/tvNavigation";

vi.mock("@tauri-apps/api/core", () => ({invoke: vi.fn()}));
let view;
const address = "http://192.168.1.20:8000/onvif/device_service";
const rtsp = "rtsp://192.168.2.12:8554/live";

function keyframe(timestamp) {
  const bytes = new Uint8Array([11,0,0,0,0,0,0,0,0,...new TextEncoder().encode("avc1.42c00a"),0,0,0,1,0x65]);
  new DataView(bytes.buffer).setBigInt64(1,BigInt(timestamp),true);
  return bytes.buffer;
}

afterEach(() => {
  view?.unmount();
  view = undefined;
  disableTvNavigation();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  invoke.mockReset();
});

it("discovers only on request, selects an address without connecting and forgets credentials on edits", async () => {
  invoke.mockResolvedValue([{name: "前门", address}]);
  view = mount(LanCamera, {props:{localIp:"192.168.1.5"}});
  expect(invoke).not.toHaveBeenCalled();
  await view.get("button").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("camera_discover", {localIp:"192.168.1.5"});
  await view.get("[aria-pressed=false]").trigger("click");
  expect(view.get("input[type=url]").element.value).toBe(address);
  expect(invoke).toHaveBeenCalledTimes(1);
  await view.get("input[type=password]").setValue("secret");
  await view.get("input[type=url]").setValue(rtsp);
  expect(view.get("input[type=password]").element.value).toBe("");
  await view.setProps({localIp:"192.168.2.6"});
  expect(view.text()).not.toContain("前门");
  expect(view.get("input[type=url]").element.value).toBe("");
});

it("offers manual connection when discovery is empty and explains missing video support", async () => {
  vi.stubGlobal("VideoDecoder", undefined);
  invoke.mockResolvedValue([]);
  view = mount(LanCamera);
  await view.get("button").trigger("click");
  await flushPromises();
  expect(view.text()).toContain("手动输入");
  await view.get("input[type=url]").setValue(rtsp);
  await view.get("form").trigger("submit");
  expect(view.get("[role=alert]").text()).toContain("WebCodecs");
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("renders the binary keyframe and closes the decoder and session when stopped", async () => {
  const drawImage = vi.fn();
  const frame = {displayWidth:64, displayHeight:48, close:vi.fn()};
  const close = vi.fn();
  const configure = vi.fn();
  vi.spyOn(HTMLCanvasElement.prototype,"getContext").mockReturnValue({drawImage});
  vi.stubGlobal("VideoDecoder", class {
    constructor(opts) { this.output = opts.output; }
    configure = configure;
    close = close;
    decode(chunk) {
      expect(chunk.type).toBe("key");
      expect(chunk.timestamp).toBe(150000);
      expect([...chunk.data]).toEqual([0,0,0,1,0x65]);
      this.output(frame);
    }
  });
  vi.stubGlobal("EncodedVideoChunk", class { constructor(init) { Object.assign(this,init); } });
  invoke.mockResolvedValueOnce("id").mockResolvedValueOnce(keyframe(150000))
    .mockReturnValueOnce(new Promise(() => {})).mockResolvedValue(undefined);
  view = mount(LanCamera);
  await view.get("input[type=url]").setValue(rtsp);
  await view.findAll("input")[1].setValue("viewer");
  await view.get("input[type=password]").setValue("p1");
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("camera_open",{address:rtsp,username:"viewer",password:"p1"});
  expect(configure).toHaveBeenCalledWith({codec:"avc1.42c00a",optimizeForLatency:true});
  expect(drawImage).toHaveBeenCalledWith(frame,0,0);
  expect(frame.close).toHaveBeenCalledOnce();
  expect(view.get("canvas").element.width).toBe(64);
  await view.get("button").trigger("click");
  expect(close).toHaveBeenCalledOnce();
  expect(invoke).toHaveBeenLastCalledWith("camera_stop",{id:"id"});
  expect(view.get("input[type=password]").element.value).toBe("");
});

it("closes a late session if the user leaves during connection", async () => {
  vi.stubGlobal("VideoDecoder", class {});
  let finish;
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; })).mockResolvedValue(undefined);
  view = mount(LanCamera);
  await view.get("input[type=url]").setValue(rtsp);
  await view.get("form").trigger("submit");
  view.unmount();
  view = undefined;
  finish("late");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("camera_stop",{id:"late"});
});

const second = "http://192.168.1.21:8000/onvif/device_service";
const cameras = [{name:"前门", address}, {name:"车库", address:second}];
const calls = cmd => invoke.mock.calls.filter(([name]) => name === cmd).map(([,args]) => args);
const stops = () => calls("camera_stop").map(item => item.id).sort();
const tile = name => view.findAll("[data-camera]").find(item => item.text().includes(name));

async function press(text, root = view) {
  const button = root.findAll("button").find(item => item.text().includes(text));
  expect(button, text).toBeDefined();
  await button.trigger("click");
  await flushPromises();
}

function mountCameras(open = args => args.address === address ? "front" : "garage", failFrame = "", devices = cameras) {
  const closed = vi.fn();
  const seen = new Set();
  vi.spyOn(HTMLCanvasElement.prototype,"getContext").mockReturnValue({drawImage:vi.fn()});
  vi.stubGlobal("EncodedVideoChunk", class { constructor(init) { Object.assign(this,init); } });
  vi.stubGlobal("VideoDecoder", class {
    constructor(opts) { this.output = opts.output; }
    configure() {}
    close = closed;
    // Distinct widths identify the source session even when opens resolve out of order.
    decode(chunk) { this.output({displayWidth:chunk.timestamp,displayHeight:48,close() {}}); }
  });
  invoke.mockImplementation(async (cmd, args) => {
    if (cmd === "camera_discover") return devices;
    if (cmd === "camera_open") return open(args);
    if (cmd === "camera_stop") return;
    if (cmd !== "camera_frame") throw new Error("Unexpected command " + cmd);
    if (args.id === failFrame) throw "摄像头要求授权";
    if (seen.has(args.id)) return new Promise(() => {});
    seen.add(args.id);
    return keyframe(args.id === "front" ? 64 : 96);
  });
  view = mount(LanCamera, {attachTo:document.body, props:{localIp:"192.168.1.5"}});
  return closed;
}

async function discoverTwo(open, failFrame) {
  const closed = mountCameras(open, failFrame);
  await press("搜索摄像头");
  expect(calls("camera_open")).toHaveLength(0);
  return closed;
}

it("opens all cameras concurrently, keeps credentials on the selected address and stops a single tile", async () => {
  let connectFront;
  const closed = await discoverTwo(args => args.address === address
    ? new Promise(resolve => { connectFront = resolve; }) : "garage");
  await press("前门");
  await view.findAll("input")[1].setValue("viewer");
  await view.get("input[type=password]").setValue("front-only");
  await press("全部播放");
  expect(calls("camera_open")).toHaveLength(2);
  expect(calls("camera_open")).toEqual(expect.arrayContaining([
    {address,username:"viewer",password:"front-only"},
    {address:second,username:"",password:""},
  ]));
  expect(tile("车库").get("canvas").element.width).toBe(96);
  expect(view.findAll("input[type=password]").every(input => !input.element.value)).toBe(true);
  connectFront("front");
  await flushPromises();
  expect(tile("前门").get("canvas").element.width).toBe(64);
  expect(view.findAll("canvas")).toHaveLength(2);
  expect(stops()).toEqual([]);
  await press("停止播放", tile("前门"));
  expect(stops()).toEqual(["front"]);
  expect(closed).toHaveBeenCalledTimes(1);
  expect(view.get("canvas").element.width).toBe(96);
  expect(calls("camera_open")).toHaveLength(2);
});

it("keeps the healthy camera playing while retrying only the failed one with its own credentials", async () => {
  const closed = await discoverTwo(args => args.address === address ? "front"
    : args.password === "garage-only" ? "garage" : "denied", "denied");
  await press("全部播放");
  const front = tile("前门").get("canvas").element;
  expect(front.width).toBe(64);
  expect(stops()).toEqual(["denied"]);
  const garage = tile("车库");
  expect(garage.text()).toContain("摄像头要求授权");
  await garage.get("input:not([type=password])").setValue("guest");
  await garage.get("input[type=password]").setValue("garage-only");
  await press("重试", garage);
  expect(calls("camera_open")).toHaveLength(3);
  expect(calls("camera_open").at(-1)).toEqual({address:second,username:"guest",password:"garage-only"});
  expect(tile("车库").get("canvas").element.width).toBe(96);
  expect(tile("前门").get("canvas").element).toBe(front);
  expect(stops()).toEqual(["denied"]);
  await press("全部停止");
  expect(stops()).toEqual(["denied","front","garage"]);
  expect(closed).toHaveBeenCalledTimes(3);
  expect(view.find("canvas").exists()).toBe(false);
  expect(view.get("input[type=password]").element.value).toBe("");
});

it.each(["全部停止", "切换网络", "隐藏页面", "离开页面"])("%s releases every stream including a late camera_open", async action => {
  let finish;
  const closed = await discoverTwo(args => args.address === address ? "front"
    : new Promise(resolve => { finish = resolve; }));
  await press("全部播放");
  expect(tile("前门").get("canvas").element.width).toBe(64);
  if (action === "切换网络") await view.setProps({localIp:"192.168.2.6"});
  else if (action === "隐藏页面") {
    vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
  } else if (action === "离开页面") {
    view.unmount();
    view = undefined;
  } else await press("全部停止");
  await flushPromises();
  expect(stops()).toEqual(["front"]);
  expect(closed).toHaveBeenCalledTimes(1);
  finish("late");
  await flushPromises();
  expect(stops()).toEqual(["front","late"]);
  expect(calls("camera_frame")).not.toContainEqual({id:"late"});
  if (view) expect(view.find("canvas").exists()).toBe(false);
});

it("adds only the remaining devices when playing all from an existing preview", async () => {
  await discoverTwo();
  await press("前门");
  await view.findAll("input")[1].setValue("viewer");
  await view.get("input[type=password]").setValue("front-only");
  await view.get("form").trigger("submit");
  await flushPromises();
  const front = tile("前门").get("canvas").element;
  expect(front.width).toBe(64);
  await press("全部播放");
  expect(calls("camera_open")).toEqual([
    {address,username:"viewer",password:"front-only"},
    {address:second,username:"",password:""},
  ]);
  expect(tile("前门").get("canvas").element).toBe(front);
  expect(tile("车库").get("canvas").element.width).toBe(96);
  expect(stops()).toEqual([]);
});

it("adds a second manual RTSP feed without discovery or reusing the previous login", async () => {
  mountCameras(args => args.address === rtsp ? "front" : "garage");
  const other = "rtsp://192.168.2.12:8554/stream-two?channel=2";
  await view.get("input[type=url]").setValue(rtsp);
  await view.findAll("input")[1].setValue("viewer");
  await view.get("input[type=password]").setValue("front-only");
  await view.get("form").trigger("submit");
  await flushPromises();
  const front = view.get("canvas").element;
  await press("添加摄像头");
  expect(view.findAll("input").map(input => input.element.value)).toEqual(["","",""]);
  await view.get("input[type=url]").setValue(other);
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(calls("camera_discover")).toEqual([]);
  expect(calls("camera_open")).toEqual([
    {address:rtsp,username:"viewer",password:"front-only"},
    {address:other,username:"",password:""},
  ]);
  expect(view.findAll("canvas").map(c => c.element.width)).toEqual([64,96]);
  expect(view.get("canvas").element).toBe(front);
  expect(view.text()).not.toContain("stream-two");
  expect(tile("手动摄像头 1").get("canvas").element).toBe(front);
  expect(tile("手动摄像头 2").get("canvas").element.width).toBe(96);
  expect(stops()).toEqual([]);
  await press("全部停止");
  expect(stops()).toEqual(["front","garage"]);
});

const wall = '[role="dialog"][aria-modal="true"]';
const back = () => !window.dispatchEvent(new Event("autobackup-back", {cancelable:true}));
const visibleFeeds = () => view.get(wall).findAll("[data-camera]").filter(item => item.isVisible());
const mainFeed = () => visibleFeeds().filter(item => item.element.hasAttribute("data-main"));

async function playTv(count) {
  enableTvNavigation();
  const devices = Array.from({length:count}, (_,index) => ({
    name:"镜头" + String(index + 1).padStart(2, "0"),
    address:`http://192.168.1.${index + 20}:8000/onvif/device_service`,
  }));
  const close = mountCameras(({address}) => devices.find(item => item.address === address).name, "", devices);
  await press("搜索摄像头");
  await press("全部播放");
  expect(calls("camera_open")).toHaveLength(count);
  return close;
}

it("offers TV layouts only for multiple cameras on a TV", async () => {
  await discoverTwo();
  await press("全部播放");
  expect(view.text()).not.toMatch(/九宫格|一大多小/);
  enableTvNavigation();
  await flushPromises();
  expect(view.text()).toContain("九宫格");
  expect(view.text()).toContain("一大多小");
  await press("停止播放", tile("前门"));
  expect(view.text()).not.toMatch(/九宫格|一大多小/);
  expect(view.find(wall).exists()).toBe(false);
  expect(stops()).toEqual(["front"]);
});

it("switches TV layouts and promotes a thumbnail with remote OK without recreating any feeds", async () => {
  const close = await playTv(9);
  const canvases = view.findAll("canvas").map(item => item.element);
  expect(canvases).toHaveLength(9);
  await press("九宫格");
  expect(visibleFeeds()).toHaveLength(9);
  expect(mainFeed()).toHaveLength(0);
  expect(view.get(wall).get('[aria-pressed="true"]').text()).toContain("九宫格");
  await press("一大多小", view.get(wall));
  expect(view.get(wall).get('[aria-pressed="true"]').text()).toContain("一大多小");
  expect(mainFeed()).toHaveLength(1);
  expect(mainFeed()[0].get("canvas").element).toBe(canvases[0]);

  const promote = tile("镜头09").get('button[aria-label*="设为主画面"]').element;
  vi.spyOn(promote, "getBoundingClientRect").mockReturnValue(new DOMRect(0,0,120,80));
  promote.focus();
  promote.dispatchEvent(new KeyboardEvent("keydown",{key:"DPadCenter",bubbles:true,cancelable:true}));
  await flushPromises();
  expect(mainFeed()).toHaveLength(1);
  expect(mainFeed()[0].get("canvas").element).toBe(canvases[8]);
  expect(visibleFeeds()).toHaveLength(9);
  await press("九宫格", view.get(wall));
  expect(mainFeed()).toHaveLength(0);
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.find(wall).exists()).toBe(false);
  expect(back()).toBe(false);
  expect(calls("camera_open")).toHaveLength(9);
  expect(stops()).toEqual([]);
  expect(close).not.toHaveBeenCalled();
  const restored = view.findAll("canvas");
  canvases.forEach((canvas,i) => expect(restored[i].element).toBe(canvas));
});

it("pages nine cameras at a time and returns to the list with off-page sessions intact", async () => {
  const close = await playTv(11);
  const first = tile("镜头01").get("canvas").element;
  const tenth = tile("镜头10").get("canvas").element;
  await press("一大多小");
  expect(visibleFeeds()).toHaveLength(9);
  expect(tile("镜头10").isVisible()).toBe(false);
  await press("下一页", view.get(wall));
  expect(visibleFeeds()).toHaveLength(2);
  expect(tile("镜头01").isVisible()).toBe(false);
  expect(tile("镜头10").text()).toContain("10 · 镜头10");
  expect(mainFeed()).toHaveLength(1);
  expect(mainFeed()[0].get("canvas").element).toBe(tenth);
  await press("九宫格", view.get(wall));
  expect(visibleFeeds()).toHaveLength(2);
  await press("上一页", view.get(wall));
  expect(visibleFeeds()).toHaveLength(9);
  expect(tile("镜头01").get("canvas").element).toBe(first);
  await press("返回列表", view.get(wall));
  expect(view.find(wall).exists()).toBe(false);
  expect(view.findAll("[data-camera]").filter(item => item.isVisible())).toHaveLength(11);
  expect(tile("镜头10").get("canvas").element).toBe(tenth);
  expect(calls("camera_open")).toHaveLength(11);
  expect(stops()).toEqual([]);
  expect(close).not.toHaveBeenCalled();
  await press("停止播放", tile("镜头10"));
  expect(stops()).toEqual(["镜头10"]);
  await press("全部停止");
  expect(new Set(stops()).size).toBe(11);
  expect(close).toHaveBeenCalledTimes(11);
});

it("leaves the TV wall and releases even off-page streams when the local network changes", async () => {
  const close = await playTv(10);
  await press("九宫格");
  await press("下一页", view.get(wall));
  expect(visibleFeeds()).toHaveLength(1);
  await view.setProps({localIp:"192.168.2.5"});
  await flushPromises();
  expect(view.find(wall).exists()).toBe(false);
  expect(back()).toBe(false);
  expect(view.find("canvas").exists()).toBe(false);
  expect(new Set(stops()).size).toBe(10);
  expect(close).toHaveBeenCalledTimes(10);
});

it.each(["九宫格", "一大多小"])("backs out of fullscreen to %s before returning to the list", async layout => {
  await playTv(4);
  await press(layout);
  const feed = tile("镜头01");
  const opener = feed.get('button[aria-label*="全屏"]');
  opener.element.focus();
  await opener.trigger("click");
  expect(feed.get("canvas").element.hasAttribute("data-tv-fullscreen")).toBe(true);
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.find("[data-tv-fullscreen]").exists()).toBe(false);
  expect(visibleFeeds()).toHaveLength(4);
  expect(document.activeElement === opener.element).toBe(true);
  const held = new KeyboardEvent("keydown", {key:"GoBack", repeat:true, cancelable:true, bubbles:true});
  opener.element.dispatchEvent(held);
  await flushPromises();
  expect(held.defaultPrevented).toBe(true);
  expect(visibleFeeds()).toHaveLength(4);
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.find(wall).exists()).toBe(false);
  expect(stops()).toEqual([]);
});

it("returns from a failed TV feed to its own login fields without interrupting healthy streams", async () => {
  enableTvNavigation();
  await discoverTwo(undefined, "garage");
  await press("全部播放");
  const front = tile("前门").get("canvas").element;
  await press("九宫格");
  expect(tile("车库").findAll('input[type="password"]').some(field => field.isVisible())).toBe(false);
  await press("返回列表重试", tile("车库"));
  expect(view.find(wall).exists()).toBe(false);
  expect(tile("车库").get('input[type="password"]').isVisible()).toBe(true);
  expect(tile("车库").element.contains(document.activeElement)).toBe(true);
  expect(tile("前门").get("canvas").element).toBe(front);
  expect(calls("camera_open")).toHaveLength(2);
  expect(stops()).toEqual(["garage"]);
});
