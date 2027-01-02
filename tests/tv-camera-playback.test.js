// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import App from "../src/App.vue";

vi.mock("@tauri-apps/api/core", () => ({invoke:vi.fn(), Channel:class {}}));
const settings = {tv:true, mode:"on", startPage:"camera", launch:"boot", boot:true, wake:true};
const event = () => window.dispatchEvent(new Event("autobackup-tv-camera"));
const back = () => !window.dispatchEvent(new Event("autobackup-back", {cancelable:true}));
const calls = cmd => invoke.mock.calls.filter(([name]) => name === cmd).map(([, args]) => args);
const wall = '[role="dialog"][aria-modal="true"]';
const single = 'canvas[data-tv-fullscreen]';
const never = () => new Promise(() => {});
const frames = new Set();
function history(count, layout = "list", page = 0) {
  const streams = Array.from({length:count}, (_,i) => ({
    name:"镜头" + (i+1), address:`rtsp://192.168.1.${20+i}/live`,
  }));
  return {streams,layout,page,featured:[streams[3]?.address,streams[10]?.address].filter(Boolean)};
}
let view, responses;
async function launch(overrides = {}, saved = history(1)) {
  responses.status = {...settings,...overrides};
  responses.camera_memory = () => saved;
  view = mount(App,{attachTo:document.body});
  await flushPromises();
}
beforeEach(() => {
  localStorage.clear();
  frames.clear();
  responses = {
    screen_platform:"android", baidu_auth_status:{status:"connected"}, drive_list:{items:[],more:false},
    lan_sharing_status:{enabled:false,devices:[],connections:[],clipboard:null},
    lan_history:[],lan_messages:[], browser_downloads:[],list_file_backups:{files:[],has_more:false},
    awaitPage:{ready:true}, awaitCamera:{ready:true},
    camera_open:({address})=>address,
    camera_frame:({id})=>{
      if (frames.has(id)) return never();
      frames.add(id);
      return new Uint8Array([4,0,0,0,0,0,0,0,0,97,118,99,49,65]).buffer;
    },
  };
  invoke.mockReset().mockImplementation(async (cmd,args) => {
    const response = responses[cmd === "tv_startup" ? args.action : cmd];
    return typeof response === "function" ? response(args) : response;
  });
  vi.stubGlobal("VideoDecoder", class {
    constructor({output}) { this.render = output; }
    configure() {}
    decode() { this.render({displayWidth:64,displayHeight:48, close() {}}); }
    close() {}
  });
  vi.stubGlobal("EncodedVideoChunk", class {});
  vi.spyOn(HTMLCanvasElement.prototype,"getContext").mockReturnValue({drawImage:vi.fn()});
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it.each(["boot","wake","home"])("waits for %s readiness and restores the featured page without reading the drive",async reason => {
  let finish;
  responses.awaitPage = () => new Promise(r=>{finish=r;});
  const saved = history(11,"featured",1);
  await launch({launch:reason}, saved);
  expect(view.text()).toContain("准备打开局域网摄像头");
  expect(calls("camera_memory")).toEqual([]);
  finish({ready:true});
  await flushPromises();
  expect(calls("drive_list")).toEqual([]);
  expect(calls("open_browser")).toEqual([]);
  expect(view.get(".app-navigation [aria-current=page]").text()).toBe("摄像头");
  expect(calls("lan_history")).toEqual([]);
  expect(calls("camera_discover")).toEqual([]);
  expect(calls("camera_memory")).toEqual([{action:"load",localIp:null}]);
  expect(calls("camera_open")).toEqual(saved.streams.map(({address})=>({address,username:"",password:"",resume:true,localIp:null})));
  expect(view.get(wall).get("[data-main]").text()).toContain("镜头11");
  expect(document.activeElement.closest("[data-main]")).toBeTruthy();
  await view.get(wall).findAll("button").find(b=>b.text().includes("上一页")).trigger("click");
  await flushPromises();
  expect(view.get(wall).get("[data-main]").text()).toContain("镜头4");
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.find(wall).exists()).toBe(false);
  expect(calls("camera_stop")).toEqual([]);
});

it.each([[4,"list"],[5,"list"],[4,"nine"]])("opens the multi-camera viewer for %i feeds with saved %s on manual TV launch", async (n,mode)=>{
  await launch({launch:"manual"},history(n,mode));
  expect(view.get(wall).findAll("[data-camera]")).toHaveLength(n);
  expect(calls("camera_memory").map(a=>a.action)).toEqual(["load"]);
  expect(calls("drive_list")).toEqual([]);
});

it("expands a single camera when the first frame arrives and lets Back return to that camera",async()=>{
  await launch();
  expect(view.get(single).element.width).toBe(64);
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.find(single).exists()).toBe(false);
  expect(document.activeElement.closest("[data-camera]")).toBeTruthy();
  expect(calls("camera_open")).toHaveLength(1);
  expect(calls("camera_stop")).toEqual([]);
});

it("does not reopen a single feed over user input during a slow first frame",async()=>{
  let deliver;
  const read = responses.camera_frame;
  responses.camera_frame = args => frames.has(args.id) ? never() : new Promise(r=>{deliver=()=>r(read(args));});
  await launch();
  expect(view.find(single).exists()).toBe(false);
  window.dispatchEvent(new KeyboardEvent("keydown",{key:"ArrowRight"}));
  deliver();
  await flushPromises();
  expect(view.get("canvas").element.width).toBe(64);
  expect(view.find(single).exists()).toBe(false);
});

it("waits for a confirmed warm camera event, ignores duplicates and preserves an existing session",async()=>{
  await launch({startPage:"app"});
  window.dispatchEvent(new Event("focus"));
  await flushPromises();
  expect(calls("camera_memory")).toEqual([]);
  let finish;
  responses.awaitCamera = () => new Promise(r=>{finish=r;});
  event();event();
  await flushPromises();
  expect(calls("tv_startup").filter(a=>a.action==="awaitCamera")).toHaveLength(1);
  finish({ready:false});
  await flushPromises();
  expect(calls("camera_memory")).toEqual([]);
  responses.awaitCamera = {ready:true};
  event();
  await flushPromises();
  expect(view.find(single).exists()).toBe(true);
  back();
  await flushPromises();
  event();
  await flushPromises();
  expect(view.find(single).exists()).toBe(true);
  expect(calls("camera_open")).toHaveLength(1);
});

it("cancels a pending camera launch if the user selects another page",async()=>{
  let finish;
  responses.awaitPage = () => new Promise(r=>{finish=r;});
  await launch();
  window.dispatchEvent(new KeyboardEvent("keydown",{key:"ArrowRight"}));
  finish({ready:true});
  await flushPromises();
  expect(calls("camera_memory")).toEqual([]);
});

it("leaves focus on camera controls when there is no memory on this network",async()=>{
  await launch({},null);
  expect(calls("camera_discover")).toEqual([]);
  expect(calls("camera_open")).toEqual([]);
  expect(document.activeElement.closest("[data-panel=lan-camera]")).toBeTruthy();
  expect(view.find(wall).exists()).toBe(false);
});

it("ignores TV camera events on a phone",async()=>{
  await launch({tv:false});
  event();
  await flushPromises();
  expect(calls("camera_memory")).toEqual([]);
});

it("waits for the WebView to become visible if Android resumes first", async () => {
  await launch({startPage:"app"});
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  document.dispatchEvent(new Event("visibilitychange"));
  event();
  await flushPromises();
  expect(calls("camera_memory")).toHaveLength(0);
  hidden.mockReturnValue(false);
  document.dispatchEvent(new Event("visibilitychange"));
  await flushPromises();
  expect(calls("tv_startup").filter(a=>a.action==="awaitCamera")).toHaveLength(1);
  expect(view.find(single).exists()).toBe(true);
});

it.each([1, 3])("honours Back during a wake network wait over %i active cameras", async n => {
  await launch({},history(n));
  let finish;
  responses.awaitCamera = () => new Promise(r=>{finish=r;});
  event();
  await flushPromises();
  expect(back()).toBe(true);
  finish({ready:true});
  await flushPromises();
  expect(view.find(n === 1 ? single : wall).exists()).toBe(false);
  expect(calls("camera_open")).toHaveLength(n);
});

it("reconnects a manual feed from the native vault after a standby disconnect", async () => {
  await launch({},null);
  const address = "rtsp://192.168.1.29/live";
  const panel = view.get("[data-panel=lan-camera]");
  await panel.get("input[type=url]").setValue(address);
  await panel.get(".account input").setValue("viewer");
  await panel.get("input[type=password]").setValue("fixture");
  let disconnect;
  const read = responses.camera_frame;
  responses.camera_frame = args => frames.has(args.id) ? new Promise((_,reject)=>{disconnect=reject;}) : read(args);
  await panel.get("form").trigger("submit");
  await flushPromises();
  expect(calls("camera_memory").at(-1).action).toBe("save");
  disconnect("网络已断开");
  await flushPromises();
  frames.clear();
  event();
  await flushPromises();
  expect(calls("camera_open").at(-1)).toEqual({address,username:"",password:"",resume:true,localIp:null});
  expect(view.find(single).exists()).toBe(true);
});

it("refreshes a sleeping LAN session's address before restoring the TV grid", async()=>{
  responses.lan_sharing_status = {...responses.lan_sharing_status,enabled:true,address:"192.168.1.2:5700"};
  await launch({},null);
  expect(calls("camera_memory").at(-1).localIp).toBe("192.168.1.2");
  responses.lan_sharing_status = {...responses.lan_sharing_status, address:"192.168.1.8:5700"};
  responses.camera_memory = ({localIp})=>localIp==="192.168.1.8" ? history(3,"nine") : null;
  event();
  await flushPromises();
  expect(calls("camera_memory").at(-1).localIp).toBe("192.168.1.8");
  expect(view.get(wall).findAll("[data-camera]")).toHaveLength(3);
});

it("a confirmed LAN wake returns from another provider to the standalone camera viewer",async()=>{
  await launch({},null);
  const source = view.get("[aria-label=摄像头来源]");
  await source.findAll("button").find(b=>b.text()==="360 摄像机").trigger("click");
  await flushPromises();
  expect(source.get("[aria-pressed=true]").text()).toBe("360 摄像机");
  responses.camera_memory = () => history(1);
  event();
  await flushPromises();
  expect(source.get("[aria-pressed=true]").text()).toBe("局域网");
  expect(view.find(single).exists()).toBe(true);
});
