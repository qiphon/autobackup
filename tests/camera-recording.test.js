// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { computed, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import LanCamera from "../src/LanCamera.vue";
import { cameraCloudKey, clearCameraFolder, readCameraFolder, saveCameraFolder, validCameraFolder } from "../src/cameraCloud";

vi.mock("@tauri-apps/api/core", () => ({invoke:vi.fn()}));
const folder = "AutoBackup/家里/庭院";
const calls = cmd => invoke.mock.calls.filter(([name]) => name === cmd).map(([,args])=>args);
const controls = () => view.get("[data-camera-recorder]");
const button = (label, root = controls()) => root.findAll("button").find(b=>b.text().includes(label));
async function press(label, root) {
  const target = button(label,root);
  expect(target,label).toBeDefined();
  await target.trigger("click");
  await flushPromises();
}
const wall = "dialog[data-camera-wall][open]";
const connected = ref(true);
const replay = vi.fn();
let view, status, streams, outputs, respond;
beforeEach(()=>{
  localStorage.clear();
  connected.value = true;
  replay.mockReset();
  outputs = [];
  streams = [{name:"庭院", address:"rtsp://192.168.1.20/live?private=secret"}];
  status = {active:[],finishing:0,pending:0,failed:0,uploaded:0,folder:"",error:"",lastFile:""};
  respond = {};
  const opened = new Set();
  let sessions = 0;
  invoke.mockReset().mockImplementation(async(cmd,args)=>{
    if (respond[cmd]) return respond[cmd](args);
    if (cmd === "camera_memory" && args.action === "load") return {streams,layout:"list",featured:[],page:0};
    if (cmd === "camera_open") return "session-" + ++sessions;
    if (cmd === "camera_frame") {
      if (opened.has(args.id)) return new Promise(()=>{});
      opened.add(args.id);
      return new Uint8Array([4,0,0,0,0,0,0,0,0,97,118,99,49,65]).buffer;
    }
    if (cmd === "camera_record_start") status = {...status,folder:args.folder,active:args.streams.map(s=>s.id)};
    if (cmd === "camera_record_stop") status = {...status,active:[],pending:1};
    if (cmd.startsWith("camera_record_")) return status;
    return null;
  });
  vi.stubGlobal("VideoDecoder",class {
    constructor({output}) { this.output = output; }
    configure(){}
    decode() { outputs.push(()=>this.output({displayWidth:64,displayHeight:48,close(){}})); }
    close(){}
  });
  vi.stubGlobal("EncodedVideoChunk",class {});
  vi.spyOn(HTMLCanvasElement.prototype,"getContext").mockReturnValue({drawImage:vi.fn()});
});
afterEach(()=>{
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
async function open(count=1) {
  while (streams.length<count) streams.push({name:"门口"+streams.length,address:"rtsp://192.168.1."+(20+streams.length)+"/other"});
  view = mount(LanCamera,{props:{android:true},attachTo:document.body,global:{provide:{
    [cameraCloudKey]:{connected:computed(()=>connected.value),backupFolder:ref("AutoBackup/家里"),openReplay:replay}
  }}});
  await flushPromises();
}

it("accepts relative multi-level Baidu folders and ignores malformed saved values",()=>{
  for (const invalid of ["/apps/x","apps/../x","apps//x","a\\b","a/b?","./a","a/ b","x/",""]) {
    expect(validCameraFolder(invalid)).toBe(false);
    saveCameraFolder(invalid);
  }
  expect(readCameraFolder("AutoBackup")).toBe("AutoBackup/摄像头");
  const long = "家".repeat(256);
  expect(validCameraFolder(long)).toBe(true);
  expect(validCameraFolder(long + "a")).toBe(false);
  expect(readCameraFolder(long)).toBe("AutoBackup/摄像头");
  saveCameraFolder(folder);
  expect(readCameraFolder("AutoBackup")).toBe(folder);
  clearCameraFolder();
  expect(readCameraFolder("AutoBackup")).toBe("AutoBackup/摄像头");
});

it("only records after a decoded frame and explicit start, then waits for uploads before replay",async()=>{
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout"]});
  await open();
  expect(calls("camera_record_status")).toHaveLength(0);
  await press("网盘录像");
  expect(button("开始录像").element.disabled).toBe(true);
  outputs[0]();
  await flushPromises();
  expect(calls("camera_record_start")).toHaveLength(0);
  const path = controls().get('input[type=text]');
  expect(path.element.value).toBe("AutoBackup/家里/摄像头");
  await path.setValue("A/../B");
  expect(button("开始录像").element.disabled).toBe(true);
  await path.setValue(folder);
  button("开始录像").element.focus();
  await press("开始录像");
  expect(document.activeElement).toBe(button("停止录像").element);
  expect(calls("camera_record_start")).toEqual([{folder,streams:[{id:"session-1",name:"庭院"}]}]);
  expect(readCameraFolder("base")).toBe(folder);
  expect(view.get("[data-camera]").text()).toContain("录像中");
  expect(button("查看回放").element.disabled).toBe(true);
  await press("停止录像");
  expect(document.activeElement).toBe(button("网盘录像").element);
  expect(calls("camera_stop")).toHaveLength(0);
  expect(button("开始录像").element.disabled).toBe(true);
  expect(controls().text()).toContain("待上传");
  status = {...status,pending:0,uploaded:1,lastFile:"/apps/"+folder+"/segment.mp4"};
  await vi.advanceTimersByTimeAsync(2500);
  expect(controls().text()).toContain("已上传 1 段");
  expect(button("开始录像").element.disabled).toBe(false);
  await press("查看回放");
  expect(replay).toHaveBeenCalledWith(folder);
  expect(JSON.stringify(localStorage)).not.toContain("secret");
});

it("starts only selected sessions from the Android grid without reopening previews",async()=>{
  await open(3);
  outputs.forEach(play=>play());
  await flushPromises();
  await press("宫格播放",view);
  await press("网盘录像",view.get(wall));
  expect(view.find(wall).exists()).toBe(false);
  await press("全部选择");
  const choices = controls().findAll("input[type=checkbox]");
  expect(choices).toHaveLength(3);
  await choices[1].setValue(false);
  await press("开始录像");
  expect(calls("camera_record_start")[0].streams).toEqual([{id:"session-1",name:"庭院"},{id:"session-3",name:"门口2"}]);
  await press("宫格播放",view);
  expect(view.get(wall).findAll("[data-camera]").map(c=>c.text().includes("录像中"))).toEqual([true,false,true]);
  await press("停止录像",view.get(wall));
  expect(calls("camera_record_stop")).toHaveLength(1);
  expect(calls("camera_open")).toHaveLength(3);
  expect(calls("camera_stop")).toHaveLength(0);
});

it("distinguishes unnamed, default and duplicate camera labels even before all first frames arrive",async()=>{
  streams = ["ONVIF 摄像头", "", "车库", "车库"].map((name,index)=>
    ({name,address:"rtsp://192.168.1."+(20+index)+"/live"}));
  await open(4);
  outputs.slice(0,3).forEach(play=>play());
  await flushPromises();
  await press("网盘录像");
  await press("全部选择");
  expect(controls().text()).toContain("画面3 车库");
  outputs[3]();
  await flushPromises();
  await controls().findAll("input[type=checkbox]")[3].setValue(true);
  await press("开始录像");
  expect(calls("camera_record_start")[0].streams.map(item=>item.name))
    .toEqual(["画面1 ONVIF 摄像头","画面2","画面3 车库","画面4 车库"]);
});

it("does not activate recording on remembered streams or inherit choices across closed sessions",async()=>{
  await open(2);
  outputs.forEach(play=>play());
  await flushPromises();
  await press("网盘录像");
  await press("全部选择");
  await press("停止播放",view.findAll("[data-camera]")[0]);
  await press("开始录像");
  expect(calls("camera_record_start")[0].streams).toEqual([{id:"session-2",name:"门口1"}]);
  view.unmount();
  await flushPromises();
  expect(calls("camera_stop")).toHaveLength(2);
});

it("caps a recording at nine and never forwards camera URLs as names",async()=>{
  streams[0].name = streams[0].address;
  await open(10);
  outputs.forEach(play=>play());
  await flushPromises();
  await press("网盘录像");
  const choices = controls().findAll("input[type=checkbox]");
  for(const choice of choices.slice(0,9)) await choice.setValue(true);
  expect(choices[9].element.disabled).toBe(true);
  await press("开始录像");
  expect(calls("camera_record_start")[0].streams).toHaveLength(9);
  expect(JSON.stringify(calls("camera_record_start"))).not.toMatch(/rtsp|secret|192\.168/);
});

it("explains Baidu sign-in without submitting a recording", async()=>{
  connected.value = false;
  await open();
  outputs[0]();
  await press("网盘录像");
  expect(controls().text()).toContain("连接百度网盘");
  expect(calls("camera_record_status")).toHaveLength(0);
  expect(calls("camera_record_start")).toHaveLength(0);
});

it("recovers from a failed status check and ignores pending responses after disconnect",async()=>{
  let complete;
  respond.camera_record_status = async()=>{ throw "读取失败"; };
  await open();
  outputs[0]();
  await press("网盘录像");
  expect(button("开始录像").element.disabled).toBe(true);
  expect(controls().text()).toContain("读取失败");
  delete respond.camera_record_status;
  await press("刷新状态");
  expect(button("开始录像").element.disabled).toBe(false);
  respond.camera_record_start = ()=>new Promise(resolve=>{complete=resolve;});
  await press("开始录像");
  connected.value = false;
  await flushPromises();
  complete({...status,active:["session-1"],folder});
  await flushPromises();
  expect(controls().text()).toContain("连接百度网盘");
  expect(controls().text()).not.toContain("录像中");
  expect(readCameraFolder("base")).toBe("base/摄像头");
});

it("lets users retry failed segments and requires confirmation before discarding them",async()=>{
  status = {...status,folder,pending:2,failed:2,error:"上传失败"};
  streams = [];
  await open(0);
  await press("网盘录像");
  expect(controls().text()).toContain("上传失败");
  await press("重试上传");
  expect(calls("camera_record_retry")).toHaveLength(1);
  await press("丢弃");
  expect(calls("camera_record_discard")).toHaveLength(0);
  await press("取消");
  expect(calls("camera_record_discard")).toHaveLength(0);
  await press("丢弃");
  await press("确认丢弃");
  expect(calls("camera_record_discard")).toHaveLength(1);
});

it("keeps a rejected cloud directory editable without starting or saving it",async()=>{
  let rejectDirectory;
  respond.camera_record_start = ()=>new Promise((_,reject)=>{ rejectDirectory = reject; });
  await open();
  outputs[0]();
  await press("网盘录像");
  const input = controls().get("input[type=text]");
  await input.setValue("OtherApp/客厅");
  await press("开始录像");
  expect(controls().text()).toContain("正在检查网盘录像目录");
  expect(input.element.disabled).toBe(true);
  rejectDirectory("无法创建录像目录，请检查路径和网盘授权。");
  await flushPromises();
  expect(controls().text()).toContain("无法创建录像目录");
  expect(controls().text()).not.toContain("录像中");
  expect(input.element.disabled).toBe(false);
  expect(readCameraFolder("base")).toBe("base/摄像头");
  delete respond.camera_record_start;
  await input.setValue(folder);
  await press("开始录像");
  expect(readCameraFolder("base")).toBe(folder);
  expect(calls("camera_open")).toHaveLength(1);
});
