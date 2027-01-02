import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const page = readFileSync("src-tauri/src/camera/qihoo/player.html", "utf8");
const source = page.match(/<script>([\s\S]*?)<\/script>/)[1];

function open() {
  const messages = [], scripts = [], events = {};
  const parent = {postMessage:data=>messages.push(data)};
  const config = {
    textContent:JSON.stringify({src:"https://private/stream?token=secret", key:"secret"}),
    remove:vi.fn(),
  };
  const window = {
    parent, setInterval, clearInterval, setTimeout, clearTimeout,
    addEventListener:(name,handler)=>{events[name]=handler;},
    document:{
      head:{append:node=>scripts.push(node)}, createElement:()=>({remove:vi.fn()}),
      getElementById:()=>config, addEventListener:vi.fn(), querySelectorAll:()=>[],
    },
  };
  window.window = window;
  const denied = {configurable:true,get(){throw new DOMException("opaque origin","SecurityError");}};
  Object.defineProperty(window, "localStorage", denied);
  Object.defineProperty(window, "sessionStorage", denied);
  Object.defineProperty(window.document, "cookie", denied);
  const destroy = vi.fn();
  let hooks;
  class Player {
    constructor() {
      const {localStorage, sessionStorage, document} = window;
      if (localStorage.getItem("seen") || sessionStorage.getItem("seen") || document.cookie)
        throw Error("unexpected persisted data");
      localStorage.setItem("seen", 1);
      document.cookie = "test=secret";
    }
    on(handlers) { hooks = handlers; }
    destroy() { destroy(); }
  }
  runInNewContext(source, {...window});
  const load = (sdk = Player) => {
    window.QhwwPlayer = sdk;
    scripts.at(-1).onload();
    return hooks;
  };
  return {window, Player, load, scripts, config, messages, events, destroy, hooks:()=>hooks};
}
beforeEach(()=>vi.useFakeTimers());
afterEach(()=>vi.useRealTimers());

it("两路播放器的临时存储相互隔离，脚本延迟就绪也能显示首帧", () => {
  const a = open(), b = open();
  a.scripts[0].onload();
  const other = b.load();
  vi.advanceTimersByTime(120);
  expect(a.messages.some(m=>m.type==="error")).toBe(false);
  a.window.QhwwPlayer = a.Player;
  vi.advanceTimersByTime(500);
  for (const [frame,handlers] of [[a,a.hooks()],[b,other]]) {
    handlers.ready();
    handlers.playing();
    expect(frame.messages).toEqual([
      {type:"loading",stage:"sdkLoad"}, {type:"loading",stage:"sdkInit"},
      {type:"loading",stage:"sdkReady"}, {type:"playing"},
    ]);
    expect(frame.config.remove).toHaveBeenCalledOnce();
    expect(frame.window.document.cookie).toBe("");
    expect(frame.window.localStorage.getItem("seen")).toBe("1");
    expect(frame.window.sessionStorage.getItem("seen")).toBeNull();
  }
  a.window.localStorage.clear();
  expect(b.window.localStorage.length).toBe(1);
});

it("CDN 首次加载中断时在原会话内补试一次，销毁后不会重建播放器", () => {
  const {scripts,messages,load,events,destroy} = open();
  scripts[0].onerror();
  vi.advanceTimersByTime(1000);
  expect(scripts).toHaveLength(2);
  expect(scripts[1].src).toBe(scripts[0].src);
  load().playing();
  expect(messages.at(-1)).toEqual({type:"playing"});
  events.pagehide();
  expect(destroy).toHaveBeenCalledOnce();
  vi.advanceTimersByTime(12000);
  expect(scripts).toHaveLength(2);
  expect(messages.some(m=>m.type==="error")).toBe(false);
});

it("重复加载失败、SDK 未导出、初始化抛错和中途离开均有界", () => {
  const a = open();
  a.scripts[0].onerror();
  vi.advanceTimersByTime(1000);
  a.scripts.at(-1).onerror();
  expect(a.messages.at(-1)).toEqual({type:"error",reason:"sdkLoad"});
  const b = open();
  b.scripts[0].onload();
  vi.advanceTimersByTime(11000);
  expect(b.messages.at(-1)).toEqual({type:"error",reason:"sdkInit"});
  const c = open();
  c.load(class {constructor(){throw new Error("secret");}});
  expect(c.messages.at(-1)).toEqual({type:"error",reason:"sdkInit"});
  const d = open();
  d.scripts[0].onload();
  d.events.pagehide();
  d.window.QhwwPlayer = d.Player;
  vi.advanceTimersByTime(11000);
  expect(d.hooks()).toBeUndefined();
  expect(d.messages.some(m=>m.type==="error")).toBe(false);
});

it("启动中的 stop 可由首帧取消，真正停播和迟到的错误只报告一次", () => {
  const {load,messages,destroy} = open();
  const hooks = load();
  hooks.stop();
  vi.advanceTimersByTime(500);
  hooks.playing();
  vi.advanceTimersByTime(2500);
  expect(messages.at(-1)).toEqual({type:"playing"});
  hooks.stop();
  hooks.error("network");
  expect(messages.at(-1)).toEqual({type:"error",reason:"sdkStop"});
  expect(destroy).toHaveBeenCalledOnce();
  const stalled = open();
  stalled.load().stop();
  vi.advanceTimersByTime(2500);
  expect(stalled.messages.at(-1)).toEqual({type:"error",reason:"sdkStop"});
});

it("收到就绪通知后允许等待关键帧，真实连接错误优先于启动时的停止信号", () => {
  const a = open(), b = open();
  const first = a.load(), second = b.load();
  first.stop();
  second.stop();
  vi.advanceTimersByTime(200);
  first.ready();
  second.error({message:"network error"});
  vi.advanceTimersByTime(2000);
  first.playing();
  expect(a.messages.at(-1)).toEqual({type:"playing"});
  expect(a.destroy).not.toHaveBeenCalled();
  expect(b.messages.filter(m=>m.type==="error")).toEqual([{type:"error",reason:"sdkSocket"}]);
});

it.each([
  [{message:"worker failed secret"},"sdkWorker"], [{msg:"fetch error secret"},"sdkSocket"],
  [{info:"WebGL secret"},"sdkWebGL"], ["video decode failed secret","sdkDecode"],
  [new DOMException("secret","SecurityError"),"sdkBlocked"], [{code:1234},"sdkError"],
])("错误只发送固定类别 %s", (error,reason) => {
  const {load,messages} = open();
  load().error(error);
  expect(messages.at(-1)).toEqual({type:"error",reason});
  expect(JSON.stringify(messages)).not.toContain("secret");
});
