// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import Camera360 from "../src/Camera360.vue";
import App from "../src/App.vue";

vi.mock("@tauri-apps/api/core", () => ({invoke: vi.fn(), Channel: class {}}));
const calls = name => invoke.mock.calls.filter(([cmd]) => cmd === name).map(([,args]) => args);
const cameras = [
  { name:"前门", address:"rtsp://192.168.1.20/live" },
  { name:"庭院", address:"rtsp://192.168.1.21/live" },
];
const lan = "局域网互传";
const panel = () => app.get("[data-panel=lan-camera]");
async function press(label, root = app.get(".app-navigation")) {
  const button = root.findAll("button").find(item => item.text().includes(label));
  expect(button,label).toBeDefined();
  await button.trigger("click");
  await flushPromises();
}
async function enter(platform = "android") {
  responses.screen_platform = platform;
  app = mount(App,{attachTo:document.body});
  await flushPromises();
  await press(lan);
}
async function jump() {
  await press("摄像头");
  expect(app.get(".app-navigation [aria-current=page]").text()).toBe("摄像头");
  await flushPromises();
}

let app, responses, saved;
beforeEach(() => {
  localStorage.clear();
  saved = { streams:cameras,layout:"featured",page:0,featured:[cameras[1].address] };
  let index = 0;
  const frames = new Set();
  responses = {
    tv_startup:{tv:false,mode:"off",startPage:"app"},baidu_auth_status:{status:"idle"},
    lan_sharing_status:{enabled:false,devices:[],connections:[],clipboard:null},
    lan_history:[], lan_messages:[],list_file_backups:{files:[],has_more:false},
    camera_memory:({action}) => action === "load" ? saved : null,
    camera_open:()=> "id-" + ++index,
    camera_frame:({id})=>{
      if (frames.has(id)) return new Promise(()=>{});
      frames.add(id);
      return new Uint8Array([4,0,0,0,0,0,0,0,0,97,118,99,49,65]).buffer;
    },
  };
  invoke.mockReset().mockImplementation(async(cmd,args)=>{
    const result = responses[cmd];
    return typeof result === "function" ? result(args) : result;
  });
  vi.stubGlobal("VideoDecoder",class {
    constructor({output}) {this.output = output;}
    configure(){}
    decode(){ this.output({displayWidth:64,displayHeight:48,close(){}}); }
    close(){}
  });
  vi.stubGlobal("EncodedVideoChunk",class {});
  vi.spyOn(HTMLCanvasElement.prototype,"getContext").mockReturnValue({drawImage:vi.fn()});
});
afterEach(()=>{
  app?.unmount();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("opens a standalone camera tab and restores only the group being watched across Android tabs",async()=>{
  localStorage.setItem("autobackup.panel.lan-camera","closed");
  await enter();
  expect(app.find("[data-panel=lan-camera]").exists()).toBe(false);
  expect(app.get("#lan-links").text()).not.toContain("摄像头");
  await press("网盘");
  await press(lan);
  expect(calls("camera_memory")).toEqual([]);
  await jump();
  expect(panel().get("[data-main]").text()).toContain("庭院");
  await press("返回列表",panel());
  await press("网盘");
  expect(calls("camera_stop")).toHaveLength(2);
  await jump();
  expect(calls("camera_open")).toHaveLength(4);
  expect(panel().get("[data-main]").text()).toContain("庭院");
  expect(calls("camera_discover")).toEqual([]);
  expect(calls("camera_record_start")).toEqual([]);
  await press("返回列表",panel());
  await press(lan);
  expect(calls("camera_stop")).toHaveLength(4);
  expect(calls("camera_open")).toHaveLength(4);
  expect(app.find("[data-panel=lan-camera]").exists()).toBe(false);
});

it("waits for a manual login to be saved before using the vault on a fast tab return",async()=>{
  saved = null;
  let done;
  const pending = new Promise(resolve=>{done=resolve;});
  responses.camera_memory = async ({action,snapshot})=>{
    if (action === "load") return saved;
    await pending;
    saved = {...snapshot,streams:[cameras[0]]};
  };
  await enter();
  await jump();
  await panel().get("input[type=url]").setValue(cameras[0].address);
  await panel().get(".account input").setValue("viewer");
  await panel().get("input[type=password]").setValue("secret");
  await panel().get("form").trigger("submit");
  await flushPromises();
  try {
    await press("网盘");
    await jump();
    expect(calls("camera_open")).toHaveLength(1);
  } finally { done(); }
  await flushPromises();
  expect(calls("camera_open")[1]).toEqual({address:cameras[0].address,username:"",password:"",resume:true,localIp:null});
  expect(JSON.stringify(localStorage)).not.toMatch(/secret|192\.168/);
  await press("停止播放",panel());
  await press("网盘");
  await jump();
  expect(calls("camera_open")).toHaveLength(2);
});

it("starts without LAN transfer and waits for an explicit TV camera selection and the current address",async()=>{
  responses.tv_startup = {tv:true, mode:"on", startPage:"app"};
  let finish;
  responses.lan_sharing_status = () => new Promise(resolve=>{finish=resolve;});
  responses.screen_platform = "android";
  app = mount(App,{attachTo:document.body});
  await flushPromises();
  expect(calls("camera_memory")).toEqual([]);
  await jump();
  expect(calls("camera_open")).toEqual([]);
  expect(calls("lan_history")).toEqual([]);
  finish({enabled:true,devices:[],connections:[],address:"192.168.1.3:4433"});
  await flushPromises();
  expect(calls("camera_memory")).toEqual([{action:"load",localIp:"192.168.1.3"}]);
  expect(calls("camera_open")).toHaveLength(2);
  await press("返回列表",panel());
  await jump();
  expect(calls("camera_open")).toHaveLength(2);
});

it("cancels a pending restore after leaving cameras for transfers",async()=>{
  let finish;
  responses.camera_memory = ()=>new Promise(resolve=>{finish=resolve;});
  await enter();
  await jump();
  await press(lan);
  finish(saved);
  await flushPromises();
  expect(calls("camera_open")).toEqual([]);
});

it("uses the selected LAN interface and lets the camera tab choose a separate adapter",async()=>{
  saved = null;
  responses.lan_sharing_status.interfaces = [{name:"en0",ip:"192.168.1.4"},{name:"en1",ip:"192.168.2.4"}];
  responses.camera_discover = [];
  await enter();
  await app.get("#lan-interface").setValue("192.168.2.4");
  await jump();
  expect(calls("camera_memory")).toEqual([{action:"load",localIp:"192.168.2.4"}]);
  await panel().get("#camera-interface").setValue("192.168.1.4");
  await press("搜索摄像头",panel());
  expect(calls("camera_discover")).toEqual([{localIp:"192.168.1.4"}]);
  await press("网盘");
  await jump();
  expect(panel().get("#camera-interface").element.value).toBe("192.168.1.4");
});

it("keeps desktop sharing alive but waits for the refreshed LAN binding before resuming cameras",async()=>{
  vi.useFakeTimers({toFake:["setInterval", "clearInterval"]});
  const status = {...responses.lan_sharing_status,enabled:true,address:"192.168.1.3:5700"};
  responses.lan_sharing_status = status;
  await enter("windows");
  await jump();
  await press("网盘");
  expect(calls("camera_stop")).toHaveLength(2);
  let done;
  // The background LAN poll and the camera tab both wait for the same
  // network change. A later poll must not replace the first resolver.
  const refreshed = new Promise(resolve=>{done=resolve;});
  responses.lan_sharing_status = () => refreshed;
  await jump();
  expect(calls("camera_open")).toHaveLength(2);
  await vi.advanceTimersByTimeAsync(1800);
  expect(calls("camera_open")).toHaveLength(2);
  done({...status,address:"192.168.1.5:5700"});
  await flushPromises();
  expect(calls("camera_memory").at(-1)).toEqual({action:"load",localIp:"192.168.1.5"});
  expect(calls("camera_open").slice(2)).toEqual(cameras.map(({address})=>({address,username:"",password:"",resume:true,localIp:"192.168.1.5"})));
});

it("never resumes unrelated vault entries and consumes the return request if no network matches",async()=>{
  saved = {...saved,streams:[cameras[0]],layout:"list"};
  await enter();
  await jump();
  await press("网盘");
  saved = {...saved,streams:cameras};
  await jump();
  expect(calls("camera_open").map(item=>item.address)).toEqual([cameras[0].address,cameras[0].address]);
  await press("网盘");
  const original = saved;
  saved = null;
  await jump();
  await press("网盘");
  saved = original;
  await jump();
  expect(calls("camera_open")).toHaveLength(2);
});

it("does not start a camera solely because a panel preference says open",async()=>{
  localStorage.setItem("autobackup.panel.lan-camera","open");
  await enter();
  await press("网盘");
  await press(lan);
  expect(calls("camera_memory")).toEqual([]);
  expect(calls("camera_open")).toEqual([]);
});

it("cancels late replies from intermediate tabs without losing the last active group",async()=>{
  saved = {...saved,layout:"list"};
  await enter();
  await jump();
  await press("网盘");
  let finish;
  const load = responses.camera_memory;
  responses.camera_memory = () => new Promise(resolve=>{finish=resolve;});
  await jump();
  await press("网盘");
  responses.camera_memory = load;
  await jump();
  expect(calls("camera_open")).toHaveLength(4);
  finish(saved);
  await flushPromises();
  expect(calls("camera_open")).toHaveLength(4);
  expect(calls("camera_stop")).toHaveLength(2);
});

it("does not replace manual input during a slow network refresh on return",async()=>{
  saved = {...saved,layout:"list"};
  await enter();
  await jump();
  await press("网盘");
  const network = responses.lan_sharing_status;
  let done;
  responses.lan_sharing_status = () => new Promise(resolve=>{done=resolve;});
  await jump();
  const target = "rtsp://192.168.1.23/live";
  await panel().get("input[type=url]").setValue(target);
  done(network);
  await flushPromises();
  expect(calls("camera_open")).toHaveLength(2);
  expect(panel().get("input[type=url]").element.value).toBe(target);
});

it("discards old camera replies when peer sharing is still bound to the previous Wi-Fi", async () => {
  vi.useFakeTimers({toFake:["setInterval","clearInterval"]});
  const state = responses.lan_sharing_status = {...responses.lan_sharing_status,enabled:true,address:"192.168.1.1:1234"};
  saved = null;
  await enter();
  await jump();
  const previous = invoke.getMockImplementation();
  const devices = [{name:"旧网络摄像头", address:"http://192.168.1.23/onvif/device_service"}];
  let finish;
  let attempts = 0;
  invoke.mockClear().mockImplementation(async (cmd, args) => {
    if (cmd !== "camera_discover") return previous(cmd, args);
    attempts++;
    if (attempts === 2) return new Promise(resolve => {finish=resolve;});
    return attempts === 1 ? devices : [{name:"新网络摄像头",address:"http://192.168.2.6/onvif/device_service"}];
  });
  const current = panel();
  const search = async () => {
    await current.findAll("button").find(button=>button.text().includes("搜索摄像头")).trigger("click");
    await flushPromises();
  };
  await search();
  expect(current.text()).toContain("旧网络摄像头");
  await search();
  state.network_changed = true;
  state.interfaces = [{name:"wlan0",ip:"192.168.2.30"}];
  await vi.advanceTimersByTimeAsync(1800);
  await flushPromises();
  finish(devices);
  await flushPromises();
  expect(current.text()).not.toContain("旧网络摄像头");
  await search();
  expect(invoke).toHaveBeenCalledWith("camera_discover",{localIp:"192.168.2.30"});
  expect(current.text()).not.toContain("本次未响应");
  expect(current.text()).toContain("新网络摄像头");
  state.network_changed = false;
  state.address = "192.168.2.30:5700";
  await vi.advanceTimersByTimeAsync(1800);
  await flushPromises();
  expect(current.text()).toContain("新网络摄像头");
});

it("switches camera providers without leaving LAN streams running or mounting both",async()=>{
  saved = {...saved,layout:"list"};
  await enter();
  await jump();
  const selected = () => panel().get("[aria-label=摄像头来源] [aria-pressed=true]").text();
  expect(selected()).toBe("局域网");
  await press("360 摄像机",panel());
  expect(selected()).toBe("360 摄像机");
  expect(app.findComponent({name:"LanCamera"}).exists()).toBe(false);
  expect(app.findComponent(Camera360).exists()).toBe(true);
  expect(calls("camera360_account")).toEqual([{action:"status"}]);
  expect(panel().text()).toContain("网盘录像");
  expect(calls("camera_stop")).toHaveLength(2);
  await press("网盘");
  await jump();
  expect(selected()).toBe("360 摄像机");
  expect(calls("camera_open")).toHaveLength(2);
  await press("局域网",panel());
  expect(app.findComponent(Camera360).exists()).toBe(false);
  expect(calls("camera_open")).toHaveLength(4);
});

it("does not reuse the old return group on an explicitly different network interface", async()=>{
  responses.lan_sharing_status.interfaces = [{name:"en0",ip:"192.168.1.4"},{name:"en1",ip:"192.168.2.4"}];
  saved = {...saved,layout:"list"};
  await enter();
  await app.get("#lan-interface").setValue("192.168.1.4");
  await jump();
  expect(calls("camera_open")).toHaveLength(2);
  await press(lan);
  await app.get("#lan-interface").setValue("192.168.2.4");
  await jump();
  expect(calls("camera_open")).toHaveLength(2);
  const search = panel().findAll("button").find(item=>item.text()==="搜索摄像头");
  search.element.focus();
  await flushPromises();
  expect(calls("camera_open")).toHaveLength(2);
});

it("routes automatic camera playback separately from a transfer listener on another interface",async()=>{
  responses.lan_sharing_status = {...responses.lan_sharing_status, enabled:true,
    address:"192.168.2.30:5700",interfaces:[{name:"wlan0",ip:"192.168.1.5"},{name:"eth0",ip:"192.168.2.30"}]};
  saved = {...saved,layout:"list"};
  await enter();
  await jump();
  expect(calls("camera_memory")[0]).toEqual({action:"load",localIp:null});
  expect(calls("camera_open")).toEqual(cameras.map(({address})=>({address,username:"",password:"",resume:true,localIp:null})));
  await press("全部停止",panel());
  await press("搜索摄像头",panel());
  expect(calls("camera_discover")).toEqual([{localIp:"192.168.1.5"}]);
});

it("allows another tab entry after the Wi-Fi wait expired without starting a session",async()=>{
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout"]});
  const read = responses.camera_memory;
  responses.camera_memory = ()=>{throw "摄像头没有可用的局域网接口，请连接 Wi-Fi 或有线网络。";};
  await enter();
  await jump();
  await vi.advanceTimersByTimeAsync(7100);
  await flushPromises();
  expect(calls("camera_memory")).toHaveLength(4);
  expect(calls("camera_open")).toEqual([]);
  expect(panel().text()).toContain("联网后重新进入摄像头页");
  responses.camera_memory = read;
  await press("网盘");
  await jump();
  expect(calls("camera_open")).toHaveLength(2);
});
