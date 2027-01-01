// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import LanCamera from "../src/LanCamera.vue";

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

function mountCameras(open = args => args.address === address ? "front" : "garage", failFrame = "") {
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
    if (cmd === "camera_discover") return cameras;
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
