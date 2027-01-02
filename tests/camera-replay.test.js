// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { computed, ref } from "vue";
import { invoke } from "../src/diagnostics";
import { cameraCloudKey, readCameraFolder, saveCameraFolder } from "../src/cameraCloud";
import Drive from "../src/Drive.vue";

vi.mock("@tauri-apps/api/core", () => ({Channel:class {}}));
vi.mock("../src/diagnostics", () => ({invoke:vi.fn(), record:vi.fn(), convertFileSrc:vi.fn()}));
enableAutoUnmount(afterEach);
const calls = cmd => invoke.mock.calls.filter(([op])=>op===cmd).map(([,args])=>args);
const clip = (id, time, camera="门口_1") => ({
  name:"camera_20270101_" + time + "_" + camera + "_" + id.padStart(32,"0") + ".mp4",
  id, size:8192, folder:false,
});
const recordings = [
  clip("1","105959"), clip("2","110030","院子"), clip("3","110105"),
  {...clip("4","115959"),folder:true}, clip("5","250000"),
  {name:"其它视频.mp4",id:"6",size:10}, {name:"笔记.txt",id:"7",size:10},
];
const rows = v => v.findAll("[data-clip]");
const click = async (view, name) => {
  const button = view.findAll("button").find(b=>b.text()===name);
  expect(button, name).toBeDefined();
  await button.trigger("click");
  await flushPromises();
};
async function render(props={}) {
  const view = mount(Drive,{props, attachTo:document.body, global:{provide:{
    [cameraCloudKey]:{connected:computed(()=>true), backupFolder:ref("长廊/监控"),openReplay:vi.fn()}
  }}});
  await flushPromises();
  return view;
}
beforeEach(()=>{
  localStorage.clear();
  vi.spyOn(HTMLMediaElement.prototype,"play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype,"canPlayType").mockReturnValue("probably");
  invoke.mockReset().mockImplementation(async (cmd,args)=>{
    if (cmd==="drive_list") return {items:args.directory==="/"?[]:recordings,more:false};
    if (cmd==="drive_preview") return {ticket:args.id,url:"http://127.0.0.1:1234/"+args.id};
    if (cmd==="drive_download") return "已下载";
    if (cmd!=="drive_close") throw new Error("仅需百度网盘");
  });
});
afterEach(()=>{
  vi.restoreAllMocks();
  localStorage.clear();
});

it("从网盘进入回放，无需局域网或本机摄像头，按本机时间展示并筛选录像",async()=>{
  const v=await render();
  expect(calls("drive_list")).toEqual([{directory:"/",offset:0}]);
  await click(v,"摄像头回放");
  expect(calls("drive_list").at(-1)).toEqual({directory:"/apps/长廊/监控/摄像头",offset:0});
  expect(rows(v).map(b=>b.attributes("title"))).toEqual([recordings[2].name,recordings[1].name,recordings[0].name]);
  expect(rows(v)[0].text()).toContain("门口_1");
  expect(rows(v)[0].get("time").attributes("datetime")).toBe("2027-01-01T11:01:05.000Z");
  await v.get('[aria-label="筛选摄像头"]').setValue("院子");
  expect(rows(v)).toHaveLength(1);
  expect(rows(v)[0].text()).toContain("院子");
  expect(v.vm.back()).toBe(true);
  await flushPromises();
  expect(v.find('[data-panel="drive"]').exists()).toBe(true);
  expect(invoke.mock.calls.map(([cmd])=>cmd)).toEqual(["drive_list","drive_list"]);
});
it("本机直达多级目录，重用网盘播放器、同一摄像头前后切换和原片下载",async()=>{
  const v=await render({replayFolder:"AutoBackup/客厅/录像"});
  const directory="/apps/AutoBackup/客厅/录像";
  expect(calls("drive_list")).toEqual([{directory,offset:0}]);
  await rows(v)[0].trigger("click");
  await flushPromises();
  expect(calls("drive_preview")[0]).toMatchObject({directory,id:"3"});
  expect(v.get("video").attributes("src")).toContain("/3");
  expect(v.find('[aria-label="视频画质"]').exists()).toBe(true);
  await click(v,"上一段");
  expect(calls("drive_close")).toEqual([{ticket:"3"}]);
  expect(calls("drive_preview")[1]).toMatchObject({directory,id:"1"});
  await click(v,"下一段");
  expect(calls("drive_preview")[2]).toMatchObject({directory,id:"3"});
  expect(v.vm.back()).toBe(true);
  await flushPromises();
  expect(v.find("video").exists()).toBe(false);
  expect(document.activeElement).toBe(rows(v)[0].element);
  await v.get('[aria-label^="下载录像"]').trigger("click");
  await flushPromises();
  expect(calls("drive_download")).toEqual([{directory,id:"3"}]);
  expect(v.text()).toContain("已下载");
  expect(v.vm.back()).toBe(true);
  await flushPromises();
  expect(calls("drive_list").at(-1)).toEqual({directory:"/",offset:0});
});
it("可切换其他设备的回放目录，不修改录制路径，也不接受越界路径",async()=>{
  saveCameraFolder("AutoBackup/本机");
  const v=await render();
  await click(v,"摄像头回放");
  expect(calls("drive_list").at(-1).directory).toBe("/apps/AutoBackup/本机");
  const input=v.get('[aria-label="回放目录"]');
  const submit=async name=>{
    await input.setValue(name);
    await v.get("form").trigger("submit");
    await flushPromises();
  };
  for (const path of ["A/../B","/apps/外部","A//B","A/B:C"]) {
    await submit(path);
    expect(v.get('[role="alert"]').text()).toContain("目录");
  }
  expect(calls("drive_list")).toHaveLength(2);
  await submit("项目/门口/二楼");
  expect(calls("drive_list").at(-1)).toEqual({directory:"/apps/项目/门口/二楼",offset:0});
  expect(readCameraFolder("a")).toBe("AutoBackup/本机");
});
it("可翻页到更早录像并去重，切换到无权限目录不混入上一目录文件",async()=>{
  invoke.mockImplementation(async (_,args)=>{
    if (args.directory.endsWith("私密")) throw "目录无权访问";
    return args.offset ? {items:[recordings[2],recordings[0]],more:false} : {items:[recordings[2]],more:true};
  });
  const v=await render({replayFolder:"ab/录像"});
  await click(v,"加载更早的录像");
  expect(calls("drive_list").at(-1)).toEqual({directory:"/apps/ab/录像",offset:100});
  expect(rows(v)).toHaveLength(2);
  await v.get('[aria-label="回放目录"]').setValue("ab/私密");
  await v.get("form").trigger("submit");
  await flushPromises();
  expect(v.get('[role="alert"]').text()).toContain("目录无权访问");
  expect(rows(v)).toHaveLength(0);
});
it("切换录像后丢弃迟到的网盘链接，返回普通网盘后沿用原目录",async()=>{
  const v=await render();
  await click(v,"摄像头回放");
  let finish;
  invoke.mockImplementationOnce(()=>new Promise(resolve=>{finish=resolve;}));
  await rows(v)[0].trigger("click");
  await click(v,"上一段");
  finish({ticket:"stale",url:"http://127.0.0.1:1234/3"});
  await flushPromises();
  expect(v.get("video").attributes("src")).toContain("/1");
  expect(calls("drive_close")).toEqual([{ticket:"stale"}]);
  await click(v,"关闭预览");
  expect(document.activeElement).toBe(rows(v)[2].element);
  await v.get('[aria-label="返回网盘"]').trigger("click");
  await flushPromises();
  expect(calls("drive_list").map(args=>args.directory)).toEqual(["/","/apps/长廊/监控/摄像头"]);
  expect(document.activeElement.textContent).toContain("摄像头回放");
});
it("相册预览不显示回放入口",async()=>{
  const v=await render({gallery:{directory:"/照片",files:[recordings[0]],id:"1"}});
  expect(v.text()).not.toContain("摄像头回放");
  expect(calls("drive_list")).toHaveLength(0);
  expect(calls("drive_preview")[0]).toMatchObject({directory:"/照片",id:"1"});
});

it("同一回放目录支持 360 录制的 WebM 分段",async()=>{
  const movie=clip("1","121212","D816");
  movie.name=movie.name.replace(".mp4",".webm");
  invoke.mockImplementation(async cmd=>cmd==="drive_list"?{items:[movie],more:false}:null);
  const view=await render();
  await click(view,"摄像头回放");
  expect(rows(view)[0].attributes("title")).toBe(movie.name);
});
