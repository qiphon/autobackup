// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import CameraPreview from "../src/CameraPreview.vue";
import { createPlaybackSaver } from "../src/cameraMemory";

vi.mock("@tauri-apps/api/core", () => ({ invoke:vi.fn() }));
const address = "rtsp://192.168.1.32/live?token=secret";
const localIp = "192.168.1.2";
const props = { name:"front", address, localIp, host:"192.168.1.32", channel:2, offPage:false, resume:true };
const calls = cmd => invoke.mock.calls.filter(([name])=>name===cmd).map(([,args])=>args);
const logs = () => calls("write_system_log").filter(row=>row.event==="camera_playback");
const keyframe = () => new Uint8Array([4,0,0,0,0,0,0,0,0,97,118,99,49,65]).buffer;
const readers = new Map();
const decoders = [];
let view, silent, save, opening;
async function advance(ms) {
  await vi.advanceTimersByTimeAsync(ms);
  await flushPromises();
}
async function disconnect(id, message="视频流已断开，请检查摄像头和网络后重试。") {
  readers.get(id).reject(message);
  await flushPromises();
}
beforeEach(()=>{
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout","performance"]});
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  silent = false;
  save = undefined;
  opening = undefined;
  readers.clear();
  decoders.length = 0;
  vi.stubGlobal("EncodedVideoChunk", class {});
  vi.stubGlobal("VideoDecoder", class {
    constructor(opts) { this.opts=opts; decoders.push(this); }
    configure() {}
    decode() { if (!silent) this.opts.output({displayWidth:80,displayHeight:48,close(){}}); }
    close() { this.state="closed"; }
  });
  vi.spyOn(HTMLCanvasElement.prototype,"getContext").mockReturnValue({drawImage:vi.fn()});
  invoke.mockReset().mockImplementation(async(cmd,args)=>{
    if (cmd==="camera_memory") return save;
    if (cmd==="camera_open") return opening ?? "id-" + calls("camera_open").length;
    if (cmd==="camera_frame") {
      if (readers.has(args.id)) return new Promise((resolve,reject)=>readers.set(args.id,{resolve,reject}));
      readers.set(args.id,null);
      return keyframe();
    }
  });
});
afterEach(()=>{
  view?.unmount();
  view=undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("distinguishes a rejected camera_open from a failure while waiting for the first frame", async()=>{
  opening = Promise.reject("摄像头或本机网络已变更，请重新选择摄像头。");
  view = mount(CameraPreview,{props});
  await flushPromises();
  expect(calls("camera_frame")).toEqual([]);
  expect(logs()[0].details).toMatchObject({channel:2,step:"cameraOpen"});
  opening = undefined;
  silent = true;
  await view.get("form").trigger("submit");
  await flushPromises();
  await disconnect("id-2");
  expect(logs()[1].details).toMatchObject({channel:2,step:"cameraConnect"});
  expect(JSON.stringify(calls("write_system_log"))).not.toMatch(/secret|192\.168|front/);
});

it("reopens only the dropped tile, with no old session or credentials, and traces the first decoded frame",async()=>{
  view = mount(CameraPreview,{props});
  await flushPromises();
  expect(view.vm.recordable.id).toBe("id-1");
  await advance(2400);
  await disconnect("id-1");
  expect(view.vm.recordable).toBeUndefined();
  expect(calls("camera_stop")).toEqual([{id:"id-1"}]);
  expect(decoders[0].state).toBe("closed");
  expect(view.text()).toContain("自动重连");
  await advance(999);
  expect(calls("camera_open")).toHaveLength(1);
  await advance(1);
  expect(calls("camera_open").at(-1)).toEqual({address,localIp,username:"",password:"",resume:true});
  expect(view.vm.recordable.id).toBe("id-2");
  decoders[0].opts.error(new Error("late decoder failure"));
  expect(view.vm.recordable.id).toBe("id-2");
  expect(logs().map(item=>item.state)).toEqual(["ok","retry","recovered"]);
  expect(logs()[1].details).toMatchObject({channel:2,elapsedMs:2400,attempt:1,reason:"offline"});
  expect(JSON.stringify(calls("write_system_log"))).not.toMatch(/secret|192\.168|front|id-1/);
});

it("waits for the secure login write, including when a stream drops immediately after its first frame",async()=>{
  let finish;
  save = new Promise(resolve=>{finish=resolve;});
  const persist = createPlaybackSaver();
  view = mount(CameraPreview,{props:{...props,resume:false,username:"viewer",password:"secret",
    onPlaying(login) { void persist(localIp,{layout:"list",page:0,featured:[],streams:[{address,name:"front",...login}]}); }
  }});
  await flushPromises();
  await disconnect("id-1","播放已停止。");
  await advance(1500);
  const count = calls("camera_open").length;
  finish();
  await flushPromises();
  expect(count).toBe(1);
  expect(calls("camera_open")[1]).toEqual({address,localIp,resume:true,username:"",password:""});
  expect(calls("camera_memory")).toHaveLength(1);
  expect(JSON.stringify(logs())).not.toContain("secret");
});

it("increases retry delay for short-lived streams and cancels it on unmount",async()=>{
  view = mount(CameraPreview,{props:{...props,layout:"nine"}});
  await flushPromises();
  await disconnect("id-1");
  await advance(1000);
  await disconnect("id-2","等待画面超时，请检查摄像头的视频流配置。");
  await advance(1999);
  expect(calls("camera_open")).toHaveLength(2);
  await advance(1);
  expect(calls("camera_open")).toHaveLength(3);
  await disconnect("id-3");
  view.unmount();
  view=undefined;
  await advance(60000);
  expect(calls("camera_open")).toHaveLength(3);
});

it.each(["摄像头拒绝访问，请核对账号和密码。","摄像头视频流地址无效，请检查 RTSP 路径。","摄像头或本机网络已变更，请重新选择摄像头。","没有可播放的视频轨道，请在摄像头设置中开启 H.264。"])("stops automatic retries on %s",async message=>{
  view=mount(CameraPreview,{props});
  await flushPromises();
  await disconnect("id-1",message);
  await advance(60000);
  expect(calls("camera_open")).toHaveLength(1);
  expect(view.text()).toContain(message);
  expect(view.find('input[type=password]').exists()).toBe(true);
});

it("allows an immediate retry and cleans up a late open after navigation",async()=>{
  view=mount(CameraPreview,{props:{...props,layout:"nine"}});
  await flushPromises();
  await disconnect("id-1");
  let resolve;
  opening = new Promise(done=>{resolve=done;});
  await view.get(".tile").trigger("click");
  await flushPromises();
  expect(calls("camera_open")).toHaveLength(2);
  view.unmount();
  view=undefined;
  resolve("late");
  await advance(5000);
  expect(calls("camera_stop")).toEqual([{id:"id-1"},{id:"late"}]);
  expect(calls("camera_open")).toHaveLength(2);
});

it("detects stalled WebCodecs output even when transport has not reported an error",async()=>{
  view=mount(CameraPreview,{props});
  await flushPromises();
  silent=true;
  for(let t=0;t<16;t++) {
    readers.get("id-1").resolve(keyframe());
    await advance(1000);
  }
  expect(calls("camera_stop")[0]).toEqual({id:"id-1"});
  expect(logs().find(item=>item.state==="retry")?.details.reason).toBe("decode");
});

it.each([
  ["摄像头没有可用的局域网接口，请连接 Wi-Fi 或有线网络。","cameraInterface"],
  ["摄像头所选网络已断开，请重新选择本机网络。","cameraInterface"],
  ["无法确定摄像头的网络出口，请检查 Wi-Fi 或 VPN 的局域网设置。","cameraNoRoute"],
  ["摄像头流量未走所选局域网，请检查本机网络或 VPN 的局域网设置。","cameraRoute"],
  ["摄像头所在网络与播放记录不符，请切回原网络或重新选择摄像头。","cameraSubnet"],
  ["找不到对应的摄像头播放记录，请重新选择摄像头。","cameraHistory"],
  ["请允许局域网访问后再连接摄像头。","cameraPermission"],
])("distinguishes a failed camera_open before asking for a single frame: %s",async(message,reason)=>{
  opening = Promise.reject(message);
  view = mount(CameraPreview,{props});
  await flushPromises();
  expect(calls("camera_frame")).toHaveLength(0);
  const failures = calls("write_system_log").filter(item=>item.state==="error" || item.state==="retry");
  expect(failures).toMatchObject([
    {event:"camera_open",details:{step:"history",reason}},
    {event:"camera_playback",details:{step:"cameraOpen",channel:2,reason}},
  ]);
  expect(JSON.stringify(failures)).not.toMatch(/secret|192\.168|front|rtsp:/);
  opening = undefined;
  if (["cameraNoRoute","cameraInterface"].includes(reason)) {
    await advance(1000);
  } else {
    await advance(30000);
    expect(calls("camera_open")).toHaveLength(1);
    await view.get("form").trigger("submit");
    await flushPromises();
  }
  expect(calls("camera_open").at(-1)).toEqual({address,localIp,username:"",password:"",resume:true});
  expect(view.vm.recordable.id).toBe("id-2");
});

it("keeps the opening subnet with each first frame through coalesced login and layout writes",async()=>{
  const subnet = {network:"192.168.1.0",prefix:24};
  const second = "rtsp://192.168.2.24/live";
  const other = {network:"192.168.2.0",prefix:24};
  const persist = createPlaybackSaver();
  opening = {id:"test-session",subnet};
  const first = {address,name:"front"};
  const back = {address:second,name:"back"};
  const layout = {layout:"nine",page:0,featured:[]};
  view = mount(CameraPreview,{props:{...props,resume:false,username:"viewer",password:"secret",
    onPlaying(login) {
      void persist(undefined,{...layout,streams:[{...first,...login}]});
      void persist(undefined,{...layout,streams:[first,{...back,username:"",password:"",subnet:other}]});
      void persist(undefined,{...layout,streams:[{address,name:"front"},back]});
    }
  }});
  await flushPromises();
  expect(calls("camera_frame")[0]).toEqual({id:"test-session"});
  expect(calls("camera_memory")).toHaveLength(1);
  expect(calls("camera_memory")[0].snapshot.streams).toMatchObject([
    {subnet,username:"viewer",password:"secret"},{subnet:other,username:"",password:""},
  ]);
  expect(JSON.stringify(calls("write_system_log"))).not.toMatch(/secret|192\.168|test-session/);
});

it("stops checking a missing Wi-Fi route after three short delays without sending a fresh login",async()=>{
  opening = Promise.reject("无法确定摄像头的网络出口，请检查 Wi-Fi 或 VPN 的局域网设置。");
  view = mount(CameraPreview,{props});
  await flushPromises();
  await advance(60000);
  expect(calls("camera_open")).toHaveLength(4);
  expect(calls("camera_open").every(args=>args.resume && !args.username && !args.password)).toBe(true);
  expect(calls("camera_frame")).toHaveLength(0);
  expect(logs().map(row=>row.state)).toEqual(["retry","retry","retry","error"]);
  expect(view.get("form").text()).toContain("重试");
});
