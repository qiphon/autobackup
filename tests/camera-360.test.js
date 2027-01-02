// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { computed, ref } from "vue";
import Camera360 from "../src/Camera360.vue";
import { cameraCloudKey } from "../src/cameraCloud";
import { cameraTabKey } from "../src/cameraMemory";
import { invoke } from "../src/diagnostics";

vi.mock("../src/diagnostics", () => ({invoke:vi.fn()}));
const calls = name => invoke.mock.calls.filter(([cmd])=>cmd===name).map(([,args])=>args);
const devices = [
  {id:"qh-a",name:"前门",model:"D816",ptz:true},
  {id:"qh-b",name:"庭院",model:"D816",ptz:false},
  {id:"qh-c",name:"车库",offline:true},
];
let view, account, tab, status, replay;
const frames = () => view.findAll("iframe").map(i => i.element.contentWindow);
async function click(label, root = view) {
  const button = root.findAll("button").find(b=>b.text().includes(label));
  expect(button,label).toBeDefined();
  await button.trigger("click");
  await flushPromises();
}
async function message(source,type,origin="null") {
  window.dispatchEvent(new MessageEvent("message",{source, origin, data:{type}}));
  await flushPromises();
}
async function open() {
  view=mount(Camera360,{attachTo:document.body, global:{provide:{
    [cameraCloudKey]:{connected:computed(()=>true),backupFolder:ref("我的备份"),openReplay:replay},
    [cameraTabKey]:tab,
  }}});
  await flushPromises();
}
beforeEach(()=>{
  localStorage.clear();
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout"]});
  tab={};
  account={connected:true,devices};
  status={active:[],finishing:0,pending:0,failed:0,uploaded:0,folder:""};
  replay=vi.fn();
  let id=0;
  invoke.mockReset().mockImplementation(async(cmd,args)=>{
    if (cmd==="camera360_account") {
      if (args.action==="logout") account={connected:false,devices:[]};
      if (args.action==="login") account={connected:true,devices};
      if (args.action==="authorize") account={...account,authorized:true};
      return account;
    }
    if (cmd==="camera360_open") return {lease:"lease-"+ ++id,url:"http://127.0.0.1:4000/"+id};
    if (cmd==="camera_record_start") status={...status,folder:args.folder,active:args.streams.map(s=>s.id),ticket:"test-ticket"};
    if (cmd==="camera_record_stop") status={...status,active:status.active.filter(s=>args?.feed && s!==args.feed)};
    if (cmd.startsWith("camera_record_")) return status;
  });
});
afterEach(()=>{
  view?.unmount();
  view=undefined;
  vi.useRealTimers();
  vi.restoreAllMocks();
  localStorage.clear();
});

it("官网登录后列出 D816，九宫格只播在线设备，云台需画面和本路授权",async()=>{
  account={connected:false,devices:[]};
  await open();
  expect(calls("camera360_account")).toEqual([{action:"status"}]);
  await click("登录 360 账号");
  expect(view.text()).toContain("D816");
  await click("播放在线设备");
  expect(frames()).toHaveLength(2);
  expect(view.get("iframe").attributes("sandbox")).toBe("allow-scripts");
  const up = view.get('[aria-label="云台向上"]');
  expect(view.findAll('[aria-label="云台向上"]')).toHaveLength(1);
  const [first,second] = frames();
  await message(first,"playing","https://example.org");
  await message(second,"playing");
  await up.trigger("click");
  expect(calls("camera360_ptz")).toHaveLength(0);
  await message(first,"playing");
  await up.trigger("click");
  expect(calls("camera360_ptz")).toEqual([{device:"qh-a",lease:"lease-1",direction:0}]);
  await click("配置云台");
  await view.get("form input[type=text]").setValue("example");
  await view.get("form input[type=password]").setValue("fixture");
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(view.find("form").exists()).toBe(false);
  expect(localStorage.length).toBe(0);
  expect(frames()[0]).toBe(first);
  await click("退出登录");
  expect(calls("camera360_stop")).toHaveLength(2);
  expect(frames()).toHaveLength(0);
  expect(tab.cloudSelection).toEqual([]);
});

it("卡住或断流仅替换故障路，停止后不再重试，迟到的旧画面事件无效",async()=>{
  await open();
  await click("播放在线设备");
  const [first,second]=frames();
  await message(first,"playing");
  await message(second,"playing");
  await message(first,"error");
  await vi.advanceTimersByTimeAsync(1000);
  expect(calls("camera360_open").map(x=>x.device)).toEqual(["qh-a","qh-b","qh-a"]);
  expect(frames()[1]).toBe(second);
  await message(first,"error");
  expect(frames()).toHaveLength(2);
  await message(frames()[0],"playing");
  await vi.advanceTimersByTimeAsync(10000);
  await message(second,"playing");
  await vi.advanceTimersByTimeAsync(5001);
  expect(view.text()).toContain("超时");
  await click("全部停止");
  await vi.advanceTimersByTimeAsync(90000);
  expect(calls("camera360_open")).toHaveLength(3);
});

it("只把确认播放的设备传给录像，停止等尾段，重复心跳不会重新开启录像",async()=>{
  await open();
  await click("播放在线设备");
  const [first,second]=frames();
  const a=vi.spyOn(first,"postMessage").mockImplementation(()=>{});
  const b=vi.spyOn(second,"postMessage").mockImplementation(()=>{});
  await message(first,"playing");
  await message(second,"playing");
  await click("网盘录像");
  await click("全部选择");
  await view.get("input[type=text]").setValue("我的备份/摄像头/D816");
  await click("开始录像");
  expect(calls("camera_record_start")).toEqual([{streams:[{id:"qh-a",name:"前门",lease:"lease-1"},{id:"qh-b",name:"庭院",lease:"lease-2"}],folder:"我的备份/摄像头/D816"}]);
  expect(a).toHaveBeenCalledWith({type:"record",ticket:"test-ticket"},"*");
  await click("停止录像");
  expect(b).toHaveBeenLastCalledWith(expect.objectContaining({type:"flush"}),"*");
  await message(first,"flushed");
  await message(first,"playing");
  expect(a).toHaveBeenCalledTimes(2);
  expect(calls("camera_record_stop")).toHaveLength(0);
  await message(second,"flushed");
  expect(calls("camera_record_stop")).toEqual([{ticket:"test-ticket"}]);
  await click("查看回放");
  expect(replay).toHaveBeenCalledWith("我的备份/摄像头/D816");
});

it("切回标签恢复仅本次会话的画面，限制九路，手动停播不恢复",async()=>{
  account.devices=Array.from({length:12},(_,i)=>({...devices[0],id:"qh-"+i,name:"位置 "+i}));
  await open();
  await click("播放前 9 路");
  expect(frames()).toHaveLength(9);
  view.unmount();
  await open();
  expect(frames()).toHaveLength(9);
  expect(calls("camera_record_start")).toHaveLength(0);
  await click("全部停止");
  view.unmount();
  await open();
  expect(frames()).toHaveLength(0);
});

it("卸载后才返回的播放会话会立即关闭",async()=>{
  await open();
  let resolve;
  invoke.mockImplementationOnce(()=>new Promise(r=>{resolve=r;}));
  await click("前门");
  view.unmount();
  view=undefined;
  resolve({lease:"late",url:"http://127.0.0.1:4000/late"});
  await flushPromises();
  expect(calls("camera360_stop")).toEqual([{device:"qh-a",lease:"late"}]);
});

it("短暂断流仅在原会话内续录，退出前会等到最后一段交付",async()=>{
  await open();
  await click("前门");
  const [first]=frames();
  const post=vi.spyOn(first,"postMessage").mockImplementation(()=>{});
  await message(first,"playing");
  await click("网盘录像");
  await click("开始录像");
  await message(first,"error");
  expect(post).toHaveBeenLastCalledWith(expect.objectContaining({type:"flush"}),"*");
  await message(first,"flushed");
  expect(calls("camera360_stop")).toHaveLength(0);
  await vi.advanceTimersByTimeAsync(1000);
  const [replacement]=frames();
  expect(replacement).not.toBe(first);
  const resumed=vi.spyOn(replacement,"postMessage").mockImplementation(()=>{});
  await message(replacement,"playing");
  expect(resumed).toHaveBeenCalledWith({type:"record",ticket:"test-ticket"},"*");
  const leaving=view.vm.finish();
  expect(calls("camera_record_stop")).toHaveLength(0);
  await message(replacement,"flushed");
  await leaving;
  expect(calls("camera_record_stop")).toEqual([{ticket:"test-ticket"}]);
  expect(calls("camera_record_start")).toHaveLength(1);
});

it("单路不支持录制只停止该路录像，保留直播",async()=>{
  await open();
  await click("前门");
  const [item]=frames();
  vi.spyOn(item,"postMessage").mockImplementation(()=>{});
  await message(item,"playing");
  await click("网盘录像");
  await click("开始录像");
  await message(item,"unsupported");
  expect(calls("camera_record_stop")).toEqual([{feed:"qh-a",ticket:"test-ticket"}]);
  expect(view.text()).toContain("不支持录制");
  expect(frames()[0]).toBe(item);
  expect(calls("camera360_stop")).toHaveLength(0);
});

it("冷启动仅调用原生状态恢复，验证完成前不闪现登录入口，也不自动打开摄像头", async()=>{
  let finish;
  account=new Promise(resolve=>{finish=resolve;});
  const write=vi.spyOn(Storage.prototype,"setItem");
  await open();
  expect(view.get('[role="status"]').text()).toContain("恢复 360 登录");
  expect(view.text()).not.toContain("登录 360 账号");
  finish({connected:true,remembered:true,devices,authorized:false});
  await flushPromises();
  expect(view.text()).toContain("已在本机加密保存");
  expect(view.text()).toContain("D816");
  expect(calls("camera360_account")).toEqual([{action:"status"}]);
  expect(calls("camera360_open")).toHaveLength(0);
  expect(write).not.toHaveBeenCalled();
  await click("退出登录");
  view.unmount();
  await open();
  expect(view.text()).toContain("登录 360 账号");
  expect(view.text()).not.toContain("已在本机加密保存");
  expect(view.text()).not.toContain("登录只在本次应用运行期间有效");
});

it("恢复时临时断网可以重试、重新登录或退出，恢复后保持键盘焦点",async()=>{
  account={connected:false,restorePending:true,sessionNotice:"网络暂不可用，请重试。",devices:[]};
  await open();
  expect(view.text()).toContain(account.sessionNotice);
  expect(view.text()).toContain("重新登录");
  expect(view.text()).toContain("退出登录");
  const retry=view.findAll("button").find(b=>b.text().includes("重试恢复"));
  retry.element.focus();
  account={connected:true,remembered:true,devices};
  await click("重试恢复");
  expect(calls("camera360_account")).toEqual([{action:"status"},{action:"status"}]);
  expect(view.text()).toContain("D816");
  expect(document.activeElement).toBe(view.findAll("button").find(b=>b.text().includes("刷新设备")).element);
  expect(view.text()).not.toContain("网络暂不可用");
});

it("退出时清除失败只能重试清除，避免触发旧登录恢复",async()=>{
  await open();
  const blocked={connected:false,restorePending:true,clearPending:true,sessionNotice:"本机登录信息未清除，请重试。",devices:[]};
  invoke.mockResolvedValueOnce(blocked);
  await click("退出登录");
  expect(view.text()).toContain(blocked.sessionNotice);
  expect(view.text()).not.toContain("重试恢复");
  expect(view.text()).not.toContain("D816");
  await click("重试清除");
  expect(calls("camera360_account").map(a=>a.action)).toEqual(["status","logout","logout"]);
  expect(view.text()).toContain("登录 360 账号");
});

it("账号过期后提示重新登录，清除上个账号的选择和云台输入",async()=>{
  await open();
  await click("配置云台");
  await view.get("form input[type=password]").setValue("fixture");
  tab.cloudSelection=["qh-a"];
  account={connected:false,devices:[],sessionNotice:"360 登录已过期，请重新登录。"};
  await click("刷新设备");
  expect(view.text()).toContain(account.sessionNotice);
  expect(tab.cloudSelection).toEqual([]);
  expect(view.find("form").exists()).toBe(false);
  expect(view.text()).not.toContain("重试恢复");
  await click("登录 360 账号");
  await click("配置云台");
  expect(view.get("form input[type=password]").element.value).toBe("");
  expect(calls("camera360_open")).toHaveLength(0);
});

it("本机安全存储不可用仍能在本次运行使用，显示原生提示",async()=>{
  account={connected:true,remembered:false,sessionNotice:"本机无法安全保存登录，仅本次运行有效。",devices};
  await open();
  expect(view.text()).toContain(account.sessionNotice);
  expect(view.text()).not.toContain("已在本机加密保存");
  await click("前门");
  expect(frames()).toHaveLength(1);
});
