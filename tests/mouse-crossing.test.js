// @vitest-environment jsdom
import { it, expect, vi, afterEach, beforeEach } from "vitest";
import { mount, flushPromises } from "@vue/test-utils";
import MouseShare from "../src/MouseShare.vue";
import { crossing, returnPoint } from "../src/mouseEdge";
import { invoke } from "../src/diagnostics";

vi.mock("../src/diagnostics", () => ({ invoke: vi.fn() }));
const main = [0, 0, 1920, 1080, 1];
const left = [-2560, -400, 2560, 1600, 2];
const displays = [main, left];

it.each([
  [1919, 0, false, true, 0, [1903, 0]],
  [0, 1079, false, false, 65535, [16, 1079]],
  [0, 0, true, false, 0, [0, 16]],
  [1919, 1080, true, true, 65535, [1919, 1063]],
])("maps entry and return at %i,%i", (x, y, vertical, forward, offset, result) => {
  const edge = crossing({x, y, displays:[main]}, vertical, forward);
  expect(edge.hit).toBe(true);
  expect(edge.offset).toBe(offset);
  expect(returnPoint(main, vertical, forward, offset)).toEqual(result);
});

it.each([[0,400,false,false],[-1,400,false,true],[1800,400,false,true],[5000,0,false,true]])(
  "ignores internal seams, interior and invalid points %i,%i", (x,y,v,f) => {
    expect(crossing({x,y,displays},v,f)?.hit).toBeFalsy();
  });
it("allows the exposed part of a partially covered edge", () => {
  expect(crossing({x:-1,y:-150,displays},false,true).hit).toBe(true);
});
it("allows scaled edges on negative-origin displays", () => {
  const edge = crossing({x:-2557,y:1199,displays},false,false);
  expect(edge.hit).toBe(true);
  expect(returnPoint(edge.display,false,false,edge.offset)).toEqual([-2528,1199]);
});

const peers = [{name:"first",link:"http://192.168.1.2/a"},{name:"second",link:"http://192.168.1.3/b"}];
let view, point, delta, allowed, handshake;
const calls = cmd => invoke.mock.calls.filter(([name]) => name === cmd).map(([,args]) => args);
const tick = async ms => { await vi.advanceTimersByTimeAsync(ms); await flushPromises(); };
async function click(label) {
  await view.findAll("button").find(b => b.text().includes(label)).trigger("click");
  await flushPromises();
}
beforeEach(async () => {
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout"]});
  localStorage.clear();
  point = {x:500,y:500,displays};
  delta = {x:0,y:0};
  allowed = true;
  handshake = async () => "first-token";
  invoke.mockReset().mockImplementation(async (cmd, args) => {
    if (cmd === "screen_platform") return "macos";
    if (cmd === "mouse_position") return args.mode === "edge" ? point : delta;
    if (cmd === "mouse_send") return args.packet ? "next-token" : handshake();
    if (cmd === "mouse_lease") return allowed && !args.stop;
  });
  view = mount(MouseShare,{props:{peers}});
  await flushPromises();
});
afterEach(() => { view.unmount(); vi.useRealTimers(); });
async function enter() {
  await click("开启跨屏");
  point.x = 1919;
  await tick(35);
}
it("does not jump when armed on an edge, then enters after moving inward", async () => {
  point.x = 1919;
  await enter();
  expect(calls("mouse_send")).toHaveLength(0);
  point.x = 1500;
  await tick(35);
  point.x = 1919;
  await tick(35);
  expect(view.find(".capture").exists()).toBe(true);
});
it("sends entry immediately, forwards clicks and scroll, releases on return and can cross again", async () => {
  await enter();
  expect(calls("mouse_send")[1]).toMatchObject({challenge:"first-token",packet:{x:512,buttons:0}});
  await view.get(".capture").trigger("mousedown",{buttons:1});
  await view.get(".capture").trigger("wheel",{deltaY:40});
  await tick(12);
  expect(calls("mouse_send")[2]).toMatchObject({challenge:"next-token",packet:{buttons:1,wheel:1}});
  delta.x = -100;
  await tick(12);
  expect(calls("mouse_send").at(-1).packet).toMatchObject({buttons:0,wheel:0,x:0});
  expect(calls("mouse_position").at(-1)).toEqual({mode:"return",target:[1903,500]});
  point.x = 1903;
  await tick(35);
  point.x = 1919;
  await tick(35);
  expect(calls("mouse_send").filter(a => !a.packet)).toHaveLength(2);
});
it("routes to the selected peer via its own edge on a second monitor", async () => {
  await click("second");
  await click("开启跨屏");
  point.x = 0;
  await tick(35);
  expect(calls("mouse_send")).toHaveLength(0);
  point.x = -2557;
  await tick(35);
  expect(calls("mouse_send")[1]).toMatchObject({link:peers[1].link,packet:{x:65023}});
});
it("does not capture on denied authorization",async () => {
  handshake = async () => { throw "未授权"; };
  await enter();
  expect(view.get('[role="alert"]').text()).toBe("未授权");
  expect(calls("mouse_position").every(a => a.mode === "edge")).toBe(true);
});
it("discards a late handshake after Esc",async () => {
  let resolve;
  handshake = () => new Promise(done => { resolve = done; });
  await enter();
  window.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape"}));
  resolve("late");
  await tick(100);
  expect(calls("mouse_send")).toHaveLength(1);
  expect(view.find(".capture").exists()).toBe(false);
});
it.each(["blur","disconnect","Escape"])("stops sending on %s",async reason => {
  await enter();
  if (reason === "disconnect") await view.setProps({peers:peers.slice(1)});
  else window.dispatchEvent(reason === "blur" ? new Event("blur") : new KeyboardEvent("keydown",{key:reason}));
  await tick(100);
  expect(calls("mouse_send")).toHaveLength(2);
  expect(view.find(".capture").exists()).toBe(false);
});
it("renews consent only while the receiver remains available",async () => {
  await click("允许对方");
  expect(calls("mouse_allow")).toEqual([{link:peers[0].link}]);
  allowed = false;
  await tick(1000);
  expect(calls("mouse_lease").map(a=>a.stop)).toEqual([false,false,true]);
  expect(view.get('[role="alert"]').text()).toContain("辅助功能权限");
});
