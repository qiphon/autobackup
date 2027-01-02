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
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  invoke.mockReset();
});

it("discovers only on request, selects an address without connecting and forgets credentials on edits", async () => {
  invoke.mockImplementation(async cmd => cmd === "camera_discover" ? [{name: "前门", address}] : null);
  view = mount(LanCamera, {props:{localIp:"192.168.1.5"}});
  await flushPromises();
  expect(calls("camera_discover")).toHaveLength(0);
  expect(calls("camera_open")).toHaveLength(0);
  await view.get("button").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("camera_discover", {localIp:"192.168.1.5"});
  await view.get("[aria-pressed=false]").trigger("click");
  expect(view.get("input[type=url]").element.value).toBe(address);
  expect(calls("camera_discover")).toHaveLength(1);
  expect(calls("camera_open")).toHaveLength(0);
  await view.get("input[type=password]").setValue("secret");
  await view.get("input[type=url]").setValue(rtsp);
  expect(view.get("input[type=password]").element.value).toBe("");
  await view.setProps({localIp:"192.168.2.6"});
  expect(view.text()).not.toContain("前门");
  expect(view.get("input[type=url]").element.value).toBe("");
});

it("offers manual connection when discovery is empty and explains missing video support", async () => {
  vi.stubGlobal("VideoDecoder", undefined);
  invoke.mockImplementation(async cmd => cmd === "camera_discover" ? [] : null);
  view = mount(LanCamera);
  await view.get("button").trigger("click");
  await flushPromises();
  expect(view.text()).toContain("手动输入");
  await view.get("input[type=url]").setValue(rtsp);
  await view.get("form").trigger("submit");
  expect(view.get("[role=alert]").text()).toContain("WebCodecs");
  expect(calls("camera_discover")).toHaveLength(1);
  expect(calls("camera_open")).toHaveLength(0);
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
  let decoded = false;
  invoke.mockImplementation(async cmd => {
    if (cmd === "camera_open") return "id";
    if (cmd === "camera_frame") {
      if (decoded) return new Promise(() => {});
      decoded = true;
      return keyframe(150000);
    }
    return null;
  });
  view = mount(LanCamera);
  await view.get("input[type=url]").setValue(rtsp);
  await view.findAll("input")[1].setValue("viewer");
  await view.get("input[type=password]").setValue("p1");
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("camera_open",{address:rtsp,username:"viewer",password:"p1",localIp:null});
  expect(configure).toHaveBeenCalledWith({codec:"avc1.42c00a",optimizeForLatency:true});
  expect(drawImage).toHaveBeenCalledWith(frame,0,0);
  expect(frame.close).toHaveBeenCalledOnce();
  expect(view.get("canvas").element.width).toBe(64);
  await view.get("button").trigger("click");
  expect(close).toHaveBeenCalledOnce();
  expect(invoke).toHaveBeenCalledWith("camera_stop",{id:"id"});
  expect(view.get("input[type=password]").element.value).toBe("");
});

it("closes a late session if the user leaves during connection", async () => {
  vi.stubGlobal("VideoDecoder", class {});
  let finish;
  invoke.mockImplementation(async cmd => cmd === "camera_open" ? new Promise(resolve => { finish = resolve; }) : null);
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

const localIp = "192.168.1.5";
const cameraPanel = (props = {localIp}) => mount(LanCamera, {attachTo:document.body, props});
const saves = () => calls("camera_memory").filter(call => call.action === "save").map(call => call.snapshot);
const clears = () => calls("camera_memory").filter(call => call.action === "clear");

// The native vault only sends the stream identities and presentation back to the UI.
function memory(saved = null) {
  return ({action, snapshot}) => {
    if (action === "load") return saved;
    if (action === "clear") saved = null;
    if (action === "save") saved = {
      ...snapshot,
      streams: snapshot.streams.map(({name,address}) => ({name,address})),
    };
    return null;
  };
}

async function revisit() {
  view.unmount();
  await flushPromises();
  view = cameraPanel();
  await flushPromises();
}

function mountCameras(open = args => args.address === address ? "front" : "garage", failFrame = "", devices = cameras, remember = memory(), props) {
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
    if (cmd === "camera_memory") return remember(args);
    if (cmd === "camera_discover") return devices;
    if (cmd === "camera_open") return open(args);
    if (cmd === "camera_stop") return;
    if (cmd !== "camera_frame") throw new Error("Unexpected command " + cmd);
    if (args.id === failFrame) throw "摄像头要求授权";
    if (seen.has(args.id)) return new Promise(() => {});
    seen.add(args.id);
    return keyframe(args.id === "front" ? 64 : 96);
  });
  view = cameraPanel(props);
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
    {address,username:"viewer",password:"front-only",localIp},
    {address:second,username:"",password:"",localIp},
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
  expect(calls("camera_open").at(-1)).toEqual({address:second,username:"guest",password:"garage-only",localIp});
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
    {address,username:"viewer",password:"front-only",localIp},
    {address:second,username:"",password:"",localIp},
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
    {address:rtsp,username:"viewer",password:"front-only",localIp},
    {address:other,username:"",password:"",localIp},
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
  const close = mountCameras(({address,resume}) => (resume ? "again-" : "") + devices.find(item => item.address === address).name, "", devices);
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

it("remembers a manual RTSP login only after decoding and resumes through the native vault", async () => {
  const storage = vi.spyOn(Storage.prototype, "setItem");
  const target = rtsp + "?stream=private-path";
  mountCameras(({resume}) => resume ? "again" : "first");
  let output;
  vi.stubGlobal("VideoDecoder", class {
    constructor(options) { output = options.output; }
    configure() {}
    decode() {}
    close() {}
  });
  await flushPromises();
  await view.get("input[type=url]").setValue(target);
  await view.findAll("input")[1].setValue("viewer");
  await view.get("input[type=password]").setValue("private-login");
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(calls("camera_frame")).toContainEqual({id:"first"});
  expect(saves()).toEqual([]);
  output({displayWidth:64,displayHeight:48,close() {}});
  await flushPromises();
  expect(saves()).toContainEqual(expect.objectContaining({
    layout:"list", streams:[expect.objectContaining({address:target,username:"viewer",password:"private-login"})],
  }));
  await revisit();
  expect(calls("camera_open").at(-1)).toEqual({address:target,username:"",password:"",resume:true,localIp});
  expect(calls("camera_discover")).toEqual([]);
  expect(clears()).toEqual([]);
  expect(view.text()).not.toMatch(/private-path|private-login/);
  expect(JSON.stringify(storage.mock.calls)).not.toMatch(/private-path|private-login/);
});

it("keeps the last login when a camera fails and updates only after a successful retry", async () => {
  const saved = {streams:[cameras[0]],layout:"list",page:0,featured:[]};
  mountCameras(({password}) => password === "new-login" ? "front" : "denied", "denied", cameras, memory(saved));
  await flushPromises();
  expect(calls("camera_open")).toEqual([{address,username:"",password:"",resume:true,localIp}]);
  const front = tile("前门");
  await front.get("input:not([type=password])").setValue("viewer");
  await front.get("input[type=password]").setValue("wrong-login");
  await press("重试", front);
  expect(saves()).toEqual([]);
  expect(clears()).toEqual([]);
  await front.get("input[type=password]").setValue("new-login");
  await press("重试", front);
  expect(calls("camera_open").at(-1)).toEqual({address,username:"viewer",password:"new-login",localIp});
  expect(saves()).toContainEqual(expect.objectContaining({
    streams:[expect.objectContaining({address,username:"viewer",password:"new-login"})],
  }));
  expect(JSON.stringify(saves())).not.toContain("wrong-login");
});

it("pins discovered cameras to the search interface without pinning an unrelated manual RTSP URL", async () => {
  mountCameras(args => args.address, "", cameras, memory(), {defaultIp:localIp});
  await press("搜索摄像头");
  expect(calls("camera_discover")).toEqual([{localIp}]);
  await press("全部播放");
  expect(calls("camera_open").map(item => item.localIp)).toEqual([localIp,localIp]);
  await press("添加摄像头");
  await view.get('input[type="url"]').setValue(rtsp);
  await view.get(".camera form").trigger("submit");
  await flushPromises();
  expect(calls("camera_open").at(-1)).toEqual({address:rtsp,localIp:null,username:"",password:""});
});

it("uses the current adapter choice for retries when automatic and explicit selection show the same IP", async () => {
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout"]});
  const saved = {streams:[cameras[0]],layout:"list",page:0,featured:[]};
  mountCameras(() => { throw "网络已断开"; }, "", cameras, memory(saved), {defaultIp:localIp});
  await flushPromises();
  expect(calls("camera_open")[0].localIp).toBeNull();
  await view.setProps({localIp});
  await vi.advanceTimersByTimeAsync(1000);
  await flushPromises();
  expect(calls("camera_open")[1]).toMatchObject({localIp,resume:true});
  await view.setProps({localIp:undefined});
  await press("立即重连");
  expect(calls("camera_open")[2]).toMatchObject({localIp:null,resume:true});
});

it("keeps freshly typed input while the initial network and restore requests arrive", async () => {
  mountCameras(undefined, "", cameras, memory({streams:cameras,layout:"list",page:0,featured:[]}), {passive:true});
  await view.get('input[type="url"]').setValue(rtsp);
  await view.get(".account input").setValue("viewer");
  await view.get('input[type="password"]').setValue("new-login");
  await view.setProps({defaultIp:localIp});
  await view.vm.activate();
  await flushPromises();
  expect(calls("camera_open")).toEqual([]);
  expect(view.findAll("input").map(input=>input.element.value)).toEqual([rtsp,"viewer","new-login"]);
});

it("keeps failed addresses and their new login out of batch playback", async () => {
  const extra = {name:"庭院",address:"http://192.168.1.22:8000/onvif/device_service"};
  const saved = {streams:cameras,layout:"list",page:0,featured:[]};
  mountCameras(args => {
    if (args.resume) throw "摄像头所在网络与播放记录不符，请切回原网络或重新选择摄像头。";
    return "new";
  }, "", [...cameras,extra], memory(saved));
  await flushPromises();
  await press("添加摄像头");
  await press("搜索摄像头");
  await press("车库",view.get(".devices"));
  await view.get(".camera .account input").setValue("garage");
  await view.get('.camera input[type="password"]').setValue("garage-only");
  await press("全部播放");
  expect(calls("camera_open").slice(2)).toEqual([{address:extra.address,localIp,username:"",password:""}]);
  expect(JSON.stringify(saves())).not.toContain("garage-only");
  expect(view.findAll("[data-camera]")).toHaveLength(3);
});

it.each(["搜索", "手动输入"])("allows %s to reconnect a failed saved address without moving its tile or replacing an active feed", async mode => {
  enableTvNavigation();
  const saved = {streams:cameras,layout:"featured",page:0,featured:[second]};
  mountCameras(args => {
    if (args.address === address) return "front";
    if (args.resume) throw "摄像头流量未走所选局域网，请检查本机网络或 VPN 的局域网设置。";
    return "garage";
  }, "", cameras, memory(saved), {defaultIp:localIp});
  await flushPromises();
  expect(mainFeed()[0].text()).toContain("车库");
  await press("返回列表重试", tile("车库"));
  const front = tile("前门").get("canvas").element;
  await press("重试", tile("车库"));
  expect(calls("camera_open").at(-1)).toEqual({address:second,username:"",password:"",resume:true,localIp:null});
  await press("添加摄像头");
  const form = view.get(".camera form");
  const submit = form.get('button[type="submit"]');
  if (mode === "搜索") {
    await press("搜索摄像头");
    const [healthy, failed] = view.findAll(".devices button");
    expect(healthy.element.disabled).toBe(true);
    expect(failed.element.disabled).toBe(false);
    expect(view.findAll("button").some(item => item.text().includes("全部播放"))).toBe(false);
    await failed.trigger("click");
    expect(form.get("input[type=url]").element.value).toBe(second);
  } else {
    await form.get("input[type=url]").setValue(address);
    expect(submit.element.disabled).toBe(true);
    await form.get("input[type=url]").setValue(second);
    await form.get(".account input").setValue("new-viewer");
    await form.get("input[type=password]").setValue("new-login");
  }
  expect(submit.element.disabled).toBe(false);
  expect(submit.text()).toContain("重新连接");
  expect(calls("camera_open")).toHaveLength(3);
  let output;
  vi.stubGlobal("VideoDecoder", class {
    constructor(options) { output = options.output; }
    configure() {}
    decode() {}
    close() {}
  });
  await form.trigger("submit");
  await flushPromises();
  const login = mode === "搜索" ? {username:"",password:""} : {username:"new-viewer",password:"new-login"};
  expect(calls("camera_open")).toHaveLength(4);
  expect(calls("camera_open").at(-1)).toEqual({address:second,localIp:mode === "搜索" ? localIp : null,...login});
  expect(saves()).toEqual([]);
  expect(clears()).toEqual([]);
  output({displayWidth:96,displayHeight:48,close() {}});
  await flushPromises();
  expect(saves()).toEqual([{...saved,streams:[cameras[0],{...cameras[1],...login}]}]);
  expect(stops()).toEqual([]);
  expect(tile("前门").get("canvas").element).toBe(front);
  expect(tile("车库").get("canvas").element.width).toBe(96);
  await press("一大多小");
  expect(mainFeed()[0].text()).toContain("车库");
  expect(calls("camera_open")).toHaveLength(4);
});

it("reopens the TV wall at the last page with a separate featured camera per page after exiting to the list", async () => {
  await playTv(11);
  const order = calls("camera_open").map(item => item.address);
  await press("一大多小");
  await tile("镜头04").get('button[aria-label*="设为主画面"]').trigger("click");
  await press("下一页", view.get(wall));
  await tile("镜头11").get('button[aria-label*="设为主画面"]').trigger("click");
  await press("返回列表", view.get(wall));
  expect(saves().at(-1)).toMatchObject({layout:"featured", page:1, featured:[order[3],order[10]]});
  await revisit();
  expect(calls("camera_discover")).toHaveLength(1);
  expect(calls("camera_open").slice(11)).toEqual(order.map(address => ({address,username:"",password:"",resume:true,localIp})));
  expect(visibleFeeds()).toHaveLength(2);
  expect(mainFeed()[0].text()).toContain("镜头11");
  await press("上一页", view.get(wall));
  expect(mainFeed()[0].text()).toContain("镜头04");
  await press("九宫格", view.get(wall));
  await revisit();
  expect(visibleFeeds()).toHaveLength(9);
  expect(view.get(wall).get('[aria-pressed="true"]').text()).toContain("九宫格");
  expect(mainFeed()).toHaveLength(0);
});

it("forgets a manually stopped feed and clears memory when the last one is stopped", async () => {
  await discoverTwo();
  await press("全部播放");
  await press("停止播放", tile("前门"));
  expect(saves().at(-1).streams.map(item => item.address)).toEqual([second]);
  await revisit();
  expect(calls("camera_open").slice(2)).toEqual([{address:second,username:"",password:"",resume:true,localIp}]);
  await press("停止播放", tile("车库"));
  expect(clears()).not.toHaveLength(0);
  await revisit();
  expect(calls("camera_open")).toHaveLength(3);
  expect(view.find("[data-camera]").exists()).toBe(false);
});

it("resumes after a visibility pause but never after Stop All", async () => {
  await discoverTwo();
  await press("全部播放");
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  document.dispatchEvent(new Event("visibilitychange"));
  await flushPromises();
  expect(stops()).toEqual(["front","garage"]);
  expect(clears()).toEqual([]);
  hidden.mockReturnValue(false);
  document.dispatchEvent(new Event("visibilitychange"));
  await flushPromises();
  expect(calls("camera_open").slice(2)).toEqual(cameras.map(({address}) => ({address,username:"",password:"",resume:true,localIp})));
  await press("全部停止");
  expect(clears()).not.toHaveLength(0);
  await revisit();
  expect(calls("camera_open")).toHaveLength(4);
  expect(calls("camera_discover")).toHaveLength(1);
});

it.each(["离开", "切换网络", "手动搜索"])("ignores a late camera restore after %s", async action => {
  let finish;
  const pending = new Promise(resolve => { finish = resolve; });
  mountCameras(undefined, "", cameras, ({action,localIp:ip}) => action === "load" && ip === localIp ? pending : null);
  await flushPromises();
  expect(calls("camera_memory")).toContainEqual(expect.objectContaining({action:"load",localIp}));
  if (action === "离开") {
    view.unmount();
    view = undefined;
  } else if (action === "切换网络") await view.setProps({localIp:"192.168.2.2"});
  else await press("搜索摄像头");
  finish({streams:cameras,layout:"list",page:0,featured:[]});
  await flushPromises();
  expect(calls("camera_open")).toEqual([]);
  expect(saves()).toEqual([]);
  expect(clears()).toEqual([]);
});

it("does not resume from a camera panel that is only visible alongside unrelated TV controls", async () => {
  enableTvNavigation();
  vi.stubGlobal("VideoDecoder", class {});
  invoke.mockResolvedValue({streams:cameras,layout:"nine",page:0,featured:[]});
  view = mount(LanCamera, {attachTo:document.body, props:{localIp,passive:true}});
  await flushPromises();
  expect(invoke).not.toHaveBeenCalled();
  expect(view.find(wall).exists()).toBe(false);
});

it("still plays manually without writing passwords to web storage when the vault is unavailable", async () => {
  const storage = vi.spyOn(Storage.prototype, "setItem");
  mountCameras(undefined, "", cameras, () => { throw "凭据库不可用"; });
  await flushPromises();
  await view.get("input[type=url]").setValue(rtsp);
  await view.findAll("input")[1].setValue("viewer");
  await view.get("input[type=password]").setValue("unavailable-secret");
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(view.get("canvas").element.width).toBe(96);
  expect(stops()).toEqual([]);
  expect(JSON.stringify(storage.mock.calls)).not.toContain("unavailable-secret");
});

it("orders Stop All and a fast return behind a pending vault write", async () => {
  const store = memory();
  let finish;
  const pending = new Promise(resolve => { finish = resolve; });
  mountCameras(undefined, "", cameras, async args => {
    if (args.action === "save") await pending;
    return store(args);
  });
  try {
    await press("搜索摄像头");
    await press("全部播放");
    expect(saves()).not.toHaveLength(0);
    await press("全部停止");
    await revisit();
  } finally {
    finish();
  }
  await flushPromises();
  expect(calls("camera_memory").slice(-2).map(args => args.action)).toEqual(["clear","load"]);
  expect(calls("camera_open")).toHaveLength(2);
  expect(view.find("[data-camera]").exists()).toBe(false);
});

it("does not clear a previous recording when dismissing a failed manual preview", async () => {
  mountCameras(() => "failed", "failed");
  await flushPromises();
  await view.get("input[type=url]").setValue(rtsp);
  await view.get("form").trigger("submit");
  await flushPromises();
  await press("停止播放");
  expect(clears()).toEqual([]);
  expect(saves()).toEqual([]);
});

it.each(["恢复播放","手动输入","离开页面"])("waits for Wi-Fi before loading history after Android wake: %s",async action=>{
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout"]});
  let tries = 0;
  const saved = {streams:cameras,layout:"list",page:0,featured:[]};
  mountCameras(undefined,"",cameras,()=>{
    if (++tries < 3) throw "摄像头没有可用的局域网接口，请连接 Wi-Fi 或有线网络。";
    return saved;
  },{android:true});
  await flushPromises();
  expect(tries).toBe(1);
  if (action==="手动输入") await view.get("input[type=url]").setValue(rtsp);
  if (action==="离开页面") {
    view.unmount();
    view = undefined;
  }
  await vi.advanceTimersByTimeAsync(2999);
  expect(calls("camera_open")).toEqual([]);
  await vi.advanceTimersByTimeAsync(1);
  await flushPromises();
  expect(tries).toBe(action==="恢复播放" ? 3 : 1);
  expect(calls("camera_open")).toHaveLength(action==="恢复播放" ? 2 : 0);
});
