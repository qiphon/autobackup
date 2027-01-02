// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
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
  panel().element.scrollIntoView = vi.fn();
  await press("局域网摄像头",app.get("#lan-links"));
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
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("reopens only a watched panel after changing Android tabs, including a temporary shortcut expansion",async()=>{
  await enter();
  await press("网盘");
  await press(lan);
  expect(calls("camera_memory")).toEqual([]);
  await jump();
  expect(panel().get("[data-main]").text()).toContain("庭院");
  await press("返回列表",panel());
  await press("网盘");
  expect(calls("camera_stop")).toHaveLength(2);
  await press(lan);
  expect(calls("camera_open")).toHaveLength(4);
  expect(panel().get("[data-main]").text()).toContain("庭院");
  expect(calls("camera_discover")).toEqual([]);
  expect(calls("camera_record_start")).toEqual([]);
  await press("返回列表",panel());
  await panel().get(".panel-heading").trigger("click");
  await press("网盘");
  await press(lan);
  expect(calls("camera_open")).toHaveLength(4);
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
    await press(lan);
    expect(calls("camera_open")).toHaveLength(1);
  } finally { done(); }
  await flushPromises();
  expect(calls("camera_open")[1]).toEqual({address:cameras[0].address,username:"",password:"",resume:true,localIp:null});
  expect(JSON.stringify(localStorage)).not.toMatch(/secret|192\.168/);
  await press("停止播放",panel());
  await press("网盘");
  await press(lan);
  expect(calls("camera_open")).toHaveLength(2);
});

it("keeps desktop sharing alive but waits for the refreshed LAN binding before resuming cameras",async()=>{
  const status = {...responses.lan_sharing_status,enabled:true,address:"192.168.1.3:5700"};
  responses.lan_sharing_status = status;
  await enter("windows");
  await jump();
  await press("网盘");
  expect(calls("camera_stop")).toHaveLength(2);
  let done;
  responses.lan_sharing_status = () => new Promise(resolve=>{done=resolve;});
  await press(lan);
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
  await press(lan);
  expect(calls("camera_open").map(item=>item.address)).toEqual([cameras[0].address,cameras[0].address]);
  await press("网盘");
  const original = saved;
  saved = null;
  await press(lan);
  await press("网盘");
  saved = original;
  await press(lan);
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
  await press(lan);
  await press("网盘");
  responses.camera_memory = load;
  await press(lan);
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
  await press(lan);
  const target = "rtsp://192.168.1.23/live";
  await panel().get("input[type=url]").setValue(target);
  done(network);
  await flushPromises();
  expect(calls("camera_open")).toHaveLength(2);
  expect(panel().get("input[type=url]").element.value).toBe(target);
});
