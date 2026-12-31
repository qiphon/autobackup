// @vitest-environment jsdom
// The former edge window's settings belong to the same authorized crossing.
import { mount, flushPromises, enableAutoUnmount } from "@vue/test-utils";
import { afterEach, beforeEach, it, expect, vi } from "vitest";
import { invoke } from "../src/diagnostics";
import MouseShare from "../src/MouseShare.vue";

vi.mock("../src/diagnostics", () => ({invoke: vi.fn()}));
enableAutoUnmount(afterEach);
const peer = {name:"电脑", link:"http://192.168.0.1:1234/grant"};
let sample, delta, platform;
const calls = name => invoke.mock.calls.filter(([cmd]) => cmd === name).map(([,args]) => args);
const tick = async ms => { await vi.advanceTimersByTimeAsync(ms); await flushPromises(); };
const click = async (view, name) => {
  await view.findAll("button").find(b => b.text().startsWith(name)).trigger("click");
  await flushPromises();
};
async function render(saved = null) {
  const view = mount(MouseShare, {attachTo:document.body, props:{
    peers:[peer], activeLink:peer.link, preferences:{[peer.link]:saved},
  }});
  await flushPromises();
  return view;
}
beforeEach(() => {
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout"]});
  localStorage.clear();
  platform = "windows";
  sample = {x:500,y:500,displays:[[0,0,1000,1000,1]]};
  delta = {x:0,y:0};
  invoke.mockReset().mockImplementation(async (cmd,args) => {
    if (cmd === "screen_platform") return platform;
    if (cmd === "mouse_position") return args.mode === "edge" ? sample : delta;
    if (cmd === "mouse_send") return "nonce";
  });
});
afterEach(() => vi.useRealTimers());

it.each([["shift",1],["ctrl",2],["alt",4],["meta",8]])("checks %s on the shared desktop edge before authorization", async (hold, bit) => {
  const view = await render();
  await view.get('[aria-label="跨屏修饰键"]').setValue(hold);
  await click(view,"开启跨屏");
  expect(calls("mouse_position")[0]).toMatchObject({mode:"edge",checkModifiers:true});
  sample.x = 999;
  await tick(35);
  sample.edgeModifiers = 15 ^ bit;
  await tick(35);
  expect(calls("mouse_send")).toHaveLength(0);
  sample.edgeModifiers = bit;
  await tick(35);
  expect(calls("mouse_send")[1]).toMatchObject({link:peer.link,packet:{x:512,y:32800}});
  expect(calls("edge_open")).toEqual([]);
  expect(calls("input_send")).toEqual([]);
  expect(calls("remember_lan_input").at(-1).input).toEqual({mode:"send",keyboard:false,clipboard:false,hold});
});

it("locks the pointer once per key press, preserves reversed scrolling and releases on Esc",async () => {
  const view = await render();
  await view.get('[aria-label="跨屏反向滚动"]').setValue(true);
  await click(view,"开启跨屏");
  sample.x=999;
  await tick(35);
  const fire = (code, repeat=false) => window.dispatchEvent(new KeyboardEvent("keydown",{code,key:code,repeat}));
  fire("ScrollLock");
  fire("ScrollLock",true);
  delta.x=-100;
  await view.get(".capture").trigger("wheel",{deltaX:40,deltaY:-40});
  await tick(12);
  expect(calls("mouse_send").at(-1).packet).toMatchObject({wheel:1,horizontal:-1});
  expect(view.text()).toContain("指针已锁定");
  fire("F14");
  delta.x=-1;
  await tick(12);
  expect(view.find(".capture").exists()).toBe(true);
  delta.x=-100;
  await tick(12);
  expect(calls("mouse_position").at(-1).mode).toBe("return");
  sample.x=700;
  await tick(35);
  sample.x=999;
  await tick(35);
  fire("F14");
  fire("Escape");
  await flushPromises();
  expect(view.text()).toContain("开启跨屏");
  expect(calls("mouse_send").every(a=>!a.packet?.stroke)).toBe(true);
});

it("restores the trigger and transforms on the Mac native stream, without creating another window",async()=>{
  platform="macos";
  const saved={mode:"send",keyboard:true,clipboard:false,hold:"ctrl",swap:true,reverse:true};
  delta.background=true;
  delta.session=1;
  const stream = Promise.withResolvers();
  const renew = Promise.withResolvers();
  const base = invoke.getMockImplementation();
  invoke.mockImplementation((cmd,args) => cmd==="mouse_stream" ? stream.promise :
    args?.mode==="renew" ? renew.promise : base(cmd,args));
  const view=await render(saved);
  sample.x=999;
  await tick(35);
  expect(calls("mouse_send")).toHaveLength(0);
  sample.edgeModifiers=2;
  await tick(35);
  expect(calls("mouse_stream")).toEqual([expect.objectContaining({
    link:peer.link,route:expect.objectContaining({keyboard:true,reverse:true,swap:true}),
  })]);
  expect(calls("edge_open")).toEqual([]);
  expect(calls("input_allow")).toEqual([]);
  stream.resolve(true);
  await flushPromises();
  renew.resolve({session:1,locked:true});
  await flushPromises();
  expect(view.text()).toContain("跨屏待命");
  expect(view.text()).not.toContain("指针已锁定");
});

it("swaps only physical crossing shortcuts and keeps IME commits intact",async()=>{
  const view=await render({mode:"send",keyboard:true,clipboard:false,swap:true});
  sample.x=999;
  await tick(35);
  const input=view.get(".capture textarea");
  await input.trigger("keydown",{key:"c",ctrlKey:true});
  await input.trigger("keydown",{key:"v",metaKey:true});
  input.element.dispatchEvent(new CompositionEvent("compositionend",{data:"中"}));
  await tick(36);
  const strokes=calls("mouse_send").flatMap(a=>a.packet?.stroke??[]);
  expect(strokes).toMatchObject([
    {key:"c",meta:true,ctrl:false,primary:false},
    {key:"v",ctrl:true,primary:false},
    {key:"中",physical:false,primary:false,ctrl:false},
  ]);
  expect(strokes[2].meta).toBeFalsy();
});
