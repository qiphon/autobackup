// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import LanCamera from "../src/LanCamera.vue";

vi.mock("@tauri-apps/api/core", () => ({invoke:vi.fn()}));
const cameras = ["门口", "庭院", "车库"].map((name,index)=>({
  name,address:`http://192.168.1.${20+index}:8000/onvif/device_service`
}));
let view;
const controls = text => view.findAll("button").filter(el => el.text().includes(text));
const opened = () => invoke.mock.calls.filter(([cmd])=>cmd==="camera_open").map(([,args])=>args.address);
async function press(text) {
  await controls(text)[0].trigger("click");
  await flushPromises();
}
async function setup(...responses) {
  vi.stubGlobal("VideoDecoder",class {});
  invoke.mockImplementation(async (cmd) => {
    if (cmd==="camera_discover") return responses.shift()();
    if (cmd==="camera_open") return new Promise(()=>{});
    return null;
  });
  view = mount(LanCamera,{attachTo:document.body, props:{android:true,localIp:"192.168.1.10"}});
  await flushPromises();
}
afterEach(()=>{
  view?.unmount();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  invoke.mockReset();
});

it("holds the previous list during a refresh and limits Android grid playback to this search", async()=>{
  let complete;
  await setup(()=>cameras, ()=>new Promise(resolve=>{complete=resolve;}));
  await press("搜索摄像头");
  await press("庭院");
  await view.get("input[type=password]").setValue("fixture");
  await press("搜索摄像头");
  expect(view.text()).toContain("庭院");
  expect(view.get("input[type=password]").element.value).toBe("");
  expect(controls("全部播放").some(button=>!button.element.disabled)).toBe(false);
  complete([cameras[0],cameras[2]]);
  await flushPromises();
  expect(view.text()).toContain("找到 2 台");
  expect(controls("庭院")[0].text()).toContain("本次未响应");
  expect(opened()).toEqual([]);
  await press("全部播放 · 宫格");
  expect(opened()).toEqual([cameras[0].address,cameras[2].address]);
  expect(view.get("dialog[open]").findAll("[data-camera]")).toHaveLength(2);
});

it("does not count missed cameras as online or keep them beyond one missed search",async()=>{
  await setup(()=>cameras,()=>[],()=>[cameras[0]]);
  await press("搜索摄像头");
  await press("搜索摄像头");
  expect(view.text()).toContain("找到 0 台");
  expect(controls("本次未响应")).toHaveLength(3);
  expect(controls("全部播放")).toHaveLength(0);
  await press("庭院");
  expect(view.get("input[type=url]").element.value).toBe(cameras[1].address);
  expect(opened()).toEqual([]);
  await press("搜索摄像头");
  expect(controls("本次未响应")).toHaveLength(0);
  expect(controls("庭院")).toHaveLength(0);
  expect(controls("门口")).toHaveLength(1);
});

it("keeps a changed service address on the same camera from appearing twice",async()=>{
  const moved = {...cameras[0],address:cameras[0].address.replace("8000","8080")};
  await setup(()=>cameras,()=>[moved,cameras[2]],()=>cameras);
  await press("搜索摄像头");
  await press("搜索摄像头");
  expect(controls("门口")).toHaveLength(1);
  expect(controls("门口")[0].text()).toContain("8080");
  expect(controls("本次未响应")).toHaveLength(1);
  await press("搜索摄像头");
  expect(controls("本次未响应")).toHaveLength(0);
  expect(controls("庭院")).toHaveLength(1);
});

it.each(["network","hidden"])("drops the previous search and late replies on %s",async cause=>{
  let complete;
  await setup(()=>cameras,()=>new Promise(resolve=>{complete=resolve;}));
  await press("搜索摄像头");
  await press("搜索摄像头");
  if (cause==="network") await view.setProps({localIp:"192.168.2.10"});
  else {
    vi.spyOn(document,"hidden","get").mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
  }
  complete(cameras);
  await flushPromises();
  expect(controls("门口")).toHaveLength(0);
  expect(controls("全部播放")).toHaveLength(0);
  expect(view.get("input[type=url]").element.value).toBe("");
});

it("does not offer stale devices for batch playback after a failed search",async()=>{
  await setup(()=>cameras,()=>{throw "无法搜索";});
  await press("搜索摄像头");
  await press("搜索摄像头");
  expect(view.text()).toContain("无法搜索");
  expect(controls("全部播放")).toHaveLength(0);
  expect(opened()).toEqual([]);
});
