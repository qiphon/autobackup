// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import App from "../src/App.vue";
import MouseShare from "../src/MouseShare.vue";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: class {}, convertFileSrc: vi.fn() }));
const peer = {name:"电脑",link:"http://192.168.1.7:5000/session"};
const receive = {mode:"receive",keyboard:true,clipboard:true};
const calls = command => invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
let view, snapshot, resume, point, delta;
const tick = async ms => { await vi.advanceTimersByTimeAsync(ms); await flushPromises(); };
async function launch() {
  view = mount(App, {attachTo:document.body});
  await flushPromises();
}
async function click(label, container = view) {
  const button = container.findAll("button").find(b => b.text().includes(label));
  expect(button.isVisible()).toBe(true);
  await button.trigger("click");
  await flushPromises();
}
const tab = label => click(label, view.get(".app-navigation"));
const panel = () => view.getComponent(MouseShare);
const clipboard = () => panel().get('[aria-label="双向同步文字剪贴板"]');
const swipeOption = () => panel().findAll("label").find(l => l.text().includes("允许三指和四指手势"))?.get("input");

describe.each(["windows", "macos", "linux"])("%s persistent LAN sharing", platform => {
beforeEach(() => {
  vi.useFakeTimers({toFake:["setTimeout","clearTimeout","setInterval","clearInterval"]});
  localStorage.clear();
  point = {x:500,y:500,displays:[[0,0,1920,1080,1]]};
  delta = {x:0,y:0};
  snapshot = {enabled:true,devices:[],connections:[peer],clipboard:null,input_preferences:{[peer.link]:null}};
  resume = "off";
  invoke.mockReset().mockImplementation(async (name, args) => {
    switch (name) {
      case "screen_platform": return platform;
      case "baidu_auth_status": return {status:"idle"};
      case "lan_resume": return resume;
      case "lan_sharing_status": return {...snapshot};
      case "lan_sharing_stop": snapshot.enabled = false; snapshot.connections = []; resume = "off"; return;
      case "mouse_lease": case "clip_lease": return !args.stop;
      case "mouse_send": return "nonce";
      case "mouse_position": return args.mode === "edge" ? point : delta;
      case "remember_lan_input": snapshot.input_preferences = {[args.link]:args.input}; return;
      case "lan_history": case "lan_messages": case "browser_downloads": case "bt_tasks":
      case "browser_bookmarks": case "profile_history": return [];
      default: return null;
    }
  });
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  localStorage.clear();
  vi.useRealTimers();
});

if (platform === "windows") it("can change a restored mouse grant live and see whether Windows received a swipe", async () => {
  resume = "active";
  const mouse = {mode:"receive",keyboard:false,clipboard:false};
  snapshot.input_preferences[peer.link] = mouse;
  const normal = invoke.getMockImplementation();
  let feedback = "denied";
  invoke.mockImplementation(async (cmd, args) => cmd === "mouse_lease" && !args.stop
    ? {swipe:feedback} : normal(cmd,args));
  await launch();
  await tab("局域网互传");
  expect(swipeOption().element.checked).toBe(false);
  expect(panel().text()).toContain("已收到手势");
  const section = panel().get('[data-lan-section="键鼠共享"]').element;
  section.scrollIntoView = vi.fn();
  expect(view.text()).not.toContain("管理跨屏手势");
  await view.get('[aria-label="电脑 键鼠共享"]').trigger("click");
  await flushPromises();
  expect(document.activeElement).toBe(section);
  expect(section.scrollIntoView).toHaveBeenCalledOnce();
  await swipeOption().setValue(true);
  await flushPromises();
  expect(calls("mouse_allow").at(-1)).toEqual({link:peer.link,upgrade:true,swipes:true});
  expect(calls("remember_lan_input").at(-1)).toEqual({link:peer.link,input:{...mouse,swipes:true}});
  expect(swipeOption().element.checked).toBe(true);
  feedback = "sent";
  await tick(450);
  expect(panel().text()).toContain("已向 Windows 发送桌面快捷键");
  feedback = "blocked";
  await tick(450);
  expect(panel().text()).toContain("Windows 未接受");
  await tab("网盘");
  expect(view.get(".sharing-status").text()).toContain("Windows 未接受");
  await tab("局域网互传");
  feedback = "denied";
  await tick(450);
  expect(panel().text()).toContain("已收到手势，但这次滑动未获授权");
  expect(panel().text()).not.toContain("请打开「允许三指和四指手势」");
  await swipeOption().setValue(false);
  await flushPromises();
  expect(calls("mouse_allow").at(-1)).toEqual({link:peer.link,upgrade:true,swipes:false});
  expect(calls("remember_lan_input").at(-1)).toEqual({link:peer.link,input:mouse});
  expect(calls("mouse_lease").every(a=>!a.stop)).toBe(true);
  expect(calls("mouse_allow")).toHaveLength(3);
});

if (platform === "windows") it("shows gestures included with keyboard permission even for a mouse-only Mac sender", async () => {
  snapshot.input_preferences[peer.link] = receive;
  await launch();
  await tab("局域网互传");
  expect(swipeOption().element.checked).toBe(true);
  expect(swipeOption().element.disabled).toBe(true);
  expect(panel().text()).toContain("键鼠授权已包含");
  expect(calls("mouse_allow")).toEqual([{link:peer.link,keyboard:true}]);
});

if (platform === "windows") it("does not persist a failed gesture grant or restart control", async () => {
  snapshot.input_preferences[peer.link] = {mode:"receive",keyboard:false,clipboard:false};
  await launch();
  await tab("局域网互传");
  const normal = invoke.getMockImplementation();
  invoke.mockImplementation(async (cmd, args) => {
    if (cmd === "mouse_allow" && args.upgrade) throw new Error("revoked");
    return normal(cmd,args);
  });
  await swipeOption().setValue(true);
  await flushPromises();
  expect(panel().text()).toContain("手势授权更新失败");
  expect(swipeOption().element.checked).toBe(false);
  expect(calls("mouse_lease").some(a=>a.stop)).toBe(false);
  expect(calls("remember_lan_input")).toEqual([]);
});

if (platform === "windows") it("grants mouse swipes separately, preserves them through a keyboard upgrade and resets on stop", async () => {
  await launch();
  await tab("局域网互传");
  expect(swipeOption().element.checked).toBe(false);
  await swipeOption().setValue(true);
  await click("允许对方控制本机鼠标", panel());
  expect(calls("mouse_allow")).toEqual([{link:peer.link,swipes:true}]);
  const input = {mode:"receive",keyboard:false,clipboard:false,swipes:true};
  expect(calls("remember_lan_input")).toEqual([{link:peer.link,input}]);
  expect(panel().text()).toContain("允许三指和四指切换虚拟桌面、打开任务视图和显示桌面，不授予文字输入");
  await click("允许对方同时控制键盘", panel());
  expect(calls("mouse_allow").at(-1)).toEqual({link:peer.link,swipes:true,keyboard:true,upgrade:true});
  expect(calls("remember_lan_input").at(-1)).toEqual({link:peer.link,input:{...input,keyboard:true}});
  await click("停止共享鼠标", panel());
  expect(swipeOption().element.checked).toBe(false);
  expect(calls("remember_lan_input").at(-1)).toEqual({link:peer.link,input:null});
});

if (platform === "windows") it("does not transfer a pending swipe choice to another peer, typing or sending", async () => {
  snapshot.connections.push({name:"另一台",link:"second"});
  snapshot.input_preferences.second = null;
  await launch();
  await tab("局域网互传");
  await swipeOption().setValue(true);
  await panel().get(".device-picker select").setValue("second");
  await flushPromises();
  expect(swipeOption().element.checked).toBe(false);
  await swipeOption().setValue(true);
  await click("仅键盘", panel());
  await click("仅允许键盘输入", panel());
  expect(calls("mouse_allow")).toEqual([{link:"second",typing:true,keyboard:true}]);
  expect(calls("remember_lan_input").at(-1)).toEqual({link:"second",input:{mode:"typing",clipboard:false}});
  await click("停止接收键盘", panel());
  await click("鼠标跨屏", panel());
  await swipeOption().setValue(true);
  await click("开启跨屏", panel());
  expect(calls("remember_lan_input").at(-1)).toEqual({link:"second",input:{mode:"send",keyboard:false,clipboard:false}});
  expect(calls("mouse_allow")).toHaveLength(1);
});

it("restores explicit swipes only on Windows, and never infers them for a legacy mouse grant", async () => {
  resume = "active";
  const mouse = {mode:"receive",keyboard:false,clipboard:false};
  snapshot.input_preferences[peer.link] = {...mouse,swipes:true};
  await launch();
  expect(calls("mouse_allow")).toEqual([platform === "windows" ? {link:peer.link,swipes:true} : {link:peer.link}]);
  snapshot.connections = [{...peer,link:"legacy"}];
  snapshot.input_preferences = {legacy:mouse};
  await tick(4000);
  expect(calls("mouse_allow").at(-1)).toEqual({link:"legacy"});
  await tab("局域网互传");
  if (platform === "windows") expect(swipeOption().element.checked).toBe(false);
  await click("停止共享鼠标", panel());
  if (platform !== "windows") expect(swipeOption()).toBeUndefined();
  if (platform === "macos") expect(panel().text()).toContain("开启跨屏（仅鼠标）也能使用三指和四指手势");
});

it("shows a pending keyboard request across tabs and only upgrades by explicit local approval", async () => {
  await launch();
  await tab("局域网互传");
  await click("允许对方控制本机鼠标", panel());
  await tab("网盘");
  snapshot.keyboard_request = peer.link;
  await tick(1850);
  expect(view.get(".sharing-status").text()).toContain("请求键盘授权");
  expect(calls("mouse_allow")).toEqual([{link:peer.link}]);
  await click("管理共享");
  expect(panel().text()).toContain("电脑 请求同时使用键盘");
  await click("允许对方同时控制键盘", panel());
  expect(calls("mouse_allow").at(-1)).toEqual({link:peer.link, keyboard:true, upgrade:true});
  expect(calls("remember_lan_input").at(-1)).toEqual({link:peer.link,input:{mode:"receive",keyboard:true,clipboard:false}});
  await tab("网盘");
  expect(view.get(".sharing-status").text()).toContain("接收键鼠");
  expect(view.get(".sharing-status").text()).not.toContain("请求键盘授权");
});

it("keeps receiver and clipboard leases across all tabs, stops on explicit shutdown", async () => {
  await launch();
  await tab("局域网互传");
  const original = panel().element;
  const [clips,keyboard] = [clipboard(),panel().get('[aria-label="键盘跟随鼠标跨屏"]')];
  await keyboard.setValue(true);
  await clips.setValue(true);
  await flushPromises();
  await click("允许对方控制本机鼠标", panel());
  for (const name of ["网盘","相册备份","浏览器","设置"]) {
    await tab(name);
    expect(view.get(".lan-layout").isVisible()).toBe(false);
    expect(view.get(".sharing-status").text()).toContain("接收键鼠");
    window.dispatchEvent(new KeyboardEvent("keydown", {key:"Escape"}));
    const count = calls("mouse_lease").length;
    await tick(2400);
    expect(calls("mouse_lease").length).toBeGreaterThan(count);
    expect(calls("mouse_lease").every(args => !args.stop)).toBe(true);
    expect(calls("clip_lease").every(args => !args.stop)).toBe(true);
  }
  expect(calls("clip_lease").length).toBeGreaterThan(15);
  expect(calls("mouse_allow")).toEqual([{link:peer.link,keyboard:true}]);
  expect(calls("clip_start")).toEqual([{link:peer.link}]);
  await click("管理共享");
  expect(panel().element).toBe(original);
  await click("关闭共享");
  expect(calls("mouse_lease").at(-1)).toEqual({stop:true});
  expect(calls("clip_lease").at(-1)).toEqual({stop:true});
  await tab("网盘");
  expect(view.find(".sharing-status").exists()).toBe(false);
});

it("routes a crossing over the drive tab and returns to the same tab", async () => {
  await launch();
  await tab("局域网互传");
  await click("开启跨屏", panel());
  await tab("网盘");
  point.x = 1919;
  await tick(35);
  const surface = document.querySelector("body > .capture");
  expect(surface).not.toBeNull();
  surface.dispatchEvent(new MouseEvent("mousedown",{buttons:1}));
  await tick(12);
  expect(calls("mouse_send").at(-1).packet.buttons).toBe(1);
  delta.x = -120;
  await tick(12);
  expect(calls("mouse_position").at(-1).mode).toBe("return");
  expect(document.querySelector(".capture")).toBeNull();
  expect(view.get(".app-navigation [aria-current=page]").text()).toBe("网盘");
});

it("saves an explicit grant and reopens it with fresh credentials after an upgrade, before visiting LAN", async () => {
  await launch();
  await tab("局域网互传");
  const [clips, keyboard] = [clipboard(),panel().get('[aria-label="键盘跟随鼠标跨屏"]')];
  await keyboard.setValue(true);
  await clips.setValue(true);
  await flushPromises();
  await click("允许对方控制本机鼠标", panel());
  expect(panel().findAll("label").find(l => l.text().includes("重启或升级")).get("input").element.checked).toBe(true);
  expect(calls("remember_lan_input")).toEqual([
    {link:peer.link,input:{mode:"clipboard"}}, {link:peer.link,input:receive},
  ]);
  view.unmount();
  invoke.mockClear();
  resume = "active";
  const other = {name:peer.name,link:"temporary"};
  const renewed = {...peer,link:"fresh"};
  snapshot.connections = [other, renewed];
  snapshot.input_preferences = {[renewed.link]:receive};
  await launch();
  expect(calls("mouse_allow")).toEqual([{link:"fresh",keyboard:true}]);
  expect(calls("clip_start")).toEqual([{link:"fresh"}]);
  expect(view.get(".sharing-status").isVisible()).toBe(true);
  await tick(4000);
  expect(calls("mouse_allow")).toHaveLength(1);
  await tab("局域网互传");
  await click("停止共享鼠标", panel());
  expect(calls("remember_lan_input")).toEqual([{link:"fresh",input:{mode:"clipboard"}}]);
  await tick(4000);
  expect(calls("mouse_allow")).toHaveLength(1);
  expect(clipboard().element.checked).toBe(true);
  expect(calls("clip_lease").every(a => !a.stop)).toBe(true);
  view.unmount();
  invoke.mockClear();
  await launch();
  expect(calls("mouse_allow")).toEqual([]);
  expect(calls("clip_start")).toEqual([{link:"fresh"}]);
});

it("saves clipboard consent before the first heartbeat and allows immediate cancellation", async () => {
  await launch();
  await tab("局域网互传");
  const first = Promise.withResolvers();
  const normal = invoke.getMockImplementation();
  invoke.mockImplementation((cmd,args) => cmd === "clip_lease" && !args.stop ? first.promise : normal(cmd,args));
  await clipboard().setValue(true);
  await flushPromises();
  expect(snapshot.input_preferences[peer.link]).toEqual({mode:"clipboard"});
  expect(clipboard().element.disabled).toBe(false);
  await clipboard().setValue(false);
  first.resolve(false);
  await tick(5000);
  expect(snapshot.input_preferences[peer.link]).toBeNull();
  expect(calls("clip_start")).toHaveLength(1);
});

it("keeps the restored clipboard checked through a late peer and a failed lease, even when saving keyboard changes", async () => {
  resume = "active";
  snapshot.input_preferences[peer.link] = {mode:"receive",keyboard:false,clipboard:true};
  const normal = invoke.getMockImplementation();
  let starts = 0;
  invoke.mockImplementation(async (cmd,args) => {
    if (cmd === "clip_start" && ++starts === 1) throw new Error("still restarting");
    if (cmd === "clip_lease" && !args.stop && starts === 2) return false;
    return normal(cmd,args);
  });
  await launch();
  expect(view.get(".sharing-status").text()).toContain("剪贴板等待重连");
  await tab("局域网互传");
  expect(clipboard().element.checked).toBe(true);
  expect(panel().text()).toContain("自动重试");
  await click("允许对方同时控制键盘",panel());
  expect(snapshot.input_preferences[peer.link]).toEqual(receive);
  await tick(8000);
  expect(calls("clip_start")).toHaveLength(3);
  expect(calls("mouse_allow")).toHaveLength(2);
  expect(panel().text()).not.toContain("自动重试");
  await tab("网盘");
  expect(view.get(".sharing-status").text()).toContain("剪贴板同步中");
});

it("keeps clipboard when the restored mouse grant fails and cancels a pending retry on opt-out", async () => {
  resume = "active";
  snapshot.input_preferences[peer.link] = receive;
  const normal = invoke.getMockImplementation();
  invoke.mockImplementation(async (cmd,args) => {
    if (cmd === "mouse_allow") throw new Error("permissions not ready");
    if (cmd === "clip_lease" && !args.stop) return false;
    return normal(cmd,args);
  });
  await launch();
  await tab("局域网互传");
  expect(clipboard().element.checked).toBe(true);
  await clipboard().setValue(false);
  await tick(8000);
  expect(snapshot.input_preferences[peer.link]).toBeNull();
  expect(calls("clip_start")).toHaveLength(1);
  expect(clipboard().element.checked).toBe(false);
});

it("reopens the clipboard on a replacement link while the previous start is pending", async () => {
  resume = "active";
  snapshot.input_preferences[peer.link] = {mode:"clipboard"};
  const first = Promise.withResolvers();
  const normal = invoke.getMockImplementation();
  invoke.mockImplementation((cmd,args) => cmd === "clip_start" && args.link === peer.link
    ? first.promise : normal(cmd,args));
  await launch();
  snapshot.connections = [{...peer,link:"fresh"}];
  snapshot.input_preferences = {fresh:{mode:"clipboard"}};
  await tick(2000);
  first.resolve();
  await tick(4000);
  expect(calls("clip_start")).toEqual([{link:peer.link},{link:"fresh"}]);
  expect(calls("clip_lease").at(-1)).toEqual({stop:false});
  expect(clipboard().element.checked).toBe(true);
});

it("waits for a saved clipboard grant and stops retrying on loss of authentication", async () => {
  resume = "active";
  const normal = invoke.getMockImplementation();
  invoke.mockImplementation(async (cmd,args) => {
    if (cmd === "clip_start") throw new Error("unavailable");
    return normal(cmd,args);
  });
  await launch();
  expect(calls("clip_start")).toHaveLength(0);
  snapshot.input_preferences = {[peer.link]:{mode:"clipboard"}};
  await tick(1900);
  expect(calls("clip_start")).toHaveLength(1);
  snapshot.input_preferences = {};
  await tick(2000);
  const attempts = calls("clip_start").length;
  await tick(10000);
  expect(calls("clip_start")).toHaveLength(attempts);
  expect(clipboard().element.checked).toBe(false);
});

it("does not undo a manual clipboard stop when the authenticated preferences arrive late", async () => {
  resume = "active";
  snapshot.input_preferences = {};
  await launch();
  await tab("局域网互传");
  await clipboard().setValue(true);
  await flushPromises();
  await clipboard().setValue(false);
  await tick(2000);
  snapshot.input_preferences = {[peer.link]:{mode:"clipboard"}};
  await tick(4000);
  expect(clipboard().element.checked).toBe(false);
  expect(calls("clip_start")).toHaveLength(1);
  expect(calls("remember_lan_input")).toHaveLength(0);
});

it("persists crossing with clipboard on a trusted device by default, with an explicit opt out", async () => {
  await launch();
  await tab("局域网互传");
  const [clips, keyboard] = [clipboard(),panel().get('[aria-label="键盘跟随鼠标跨屏"]')];
  await keyboard.setValue(true);
  await click("开启跨屏",panel());
  await clips.setValue(true);
  await flushPromises();
  expect(calls("remember_lan_input")).toEqual([
    {link:peer.link,input:{mode:"send",keyboard:true,clipboard:false}},
    {link:peer.link,input:{mode:"send",keyboard:true,clipboard:true}},
  ]);
  const restore = panel().findAll("label").find(l => l.text().includes("重启或升级")).get("input");
  await restore.setValue(false);
  await clips.setValue(false);
  await clips.setValue(true);
  await flushPromises();
  expect(calls("remember_lan_input").at(-1)).toEqual({link:peer.link,input:null});
});

it("waits for the network and the authenticated link, then re-arms without sending input", async () => {
  resume = "waiting";
  await launch();
  await tick(1500);
  expect(calls("lan_resume")).toHaveLength(2);
  expect(calls("mouse_position")).toHaveLength(0);
  resume = "active";
  snapshot.connections = [{name:peer.name,link:"temporary"}];
  window.dispatchEvent(new Event("online"));
  await flushPromises();
  expect(calls("mouse_position")).toHaveLength(0);
  expect(panel().text()).not.toContain("重启或升级");
  snapshot.connections = [...snapshot.connections,peer];
  snapshot.input_preferences = {[peer.link]:{mode:"send",keyboard:true,clipboard:false}};
  await tick(1850);
  expect(calls("mouse_position").at(-1).mode).toBe("edge");
  expect(calls("mouse_send")).toEqual([]);
  point.x = 0; // The second device is placed to the left.
  await tick(35);
  expect(calls("mouse_send")[0]).toMatchObject({link:peer.link,keyboard:true,packet:null});
  window.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape"}));
  await flushPromises();
  expect(calls("remember_lan_input").at(-1)).toEqual({link:peer.link,input:null});
  expect(calls("lan_resume")).toHaveLength(3);
});

it("cancelling a pending Windows resume prevents any delayed restart", async () => {
  resume = "waiting";
  snapshot.enabled = false;
  snapshot.connections = [];
  await launch();
  await tab("局域网互传");
  await click("取消自动恢复");
  window.dispatchEvent(new Event("online"));
  await tick(6000);
  expect(calls("lan_sharing_stop")).toHaveLength(1);
  expect(calls("lan_resume")).toHaveLength(1);
  expect(view.text()).not.toContain("正在等待原局域网");
});

it("revoking auto-pairing stops restored grants even while looking at another tab", async () => {
  resume = "active";
  snapshot.input_preferences = {[peer.link]:receive};
  await launch();
  expect(calls("mouse_allow")).toHaveLength(1);
  snapshot.input_preferences = {};
  await tick(2000);
  expect(calls("mouse_lease").at(-1)).toEqual({stop:true});
  expect(calls("clip_lease").at(-1)).toEqual({stop:true});
  expect(view.find(".sharing-status").exists()).toBe(false);
});

it("binds a replaced connection to the renewed grant instead of a same-name peer", async () => {
  resume = "active";
  const other = {...peer,link:"unrelated"};
  snapshot.connections = [other,peer];
  snapshot.input_preferences = {[peer.link]:receive};
  await launch();
  expect(calls("mouse_allow")).toEqual([{link:peer.link,keyboard:true}]);
  const next = {...peer,link:"replacement"};
  snapshot.connections = [other,next];
  snapshot.input_preferences = {[next.link]:receive};
  await tick(4000);
  expect(calls("mouse_allow")).toEqual([{link:peer.link,keyboard:true},{link:"replacement",keyboard:true}]);
  expect(calls("clip_start")).toEqual([{link:peer.link},{link:"replacement"}]);
  expect(calls("remember_lan_input")).toEqual([]);
});

it("restores only the selected scope and removes the saved choice when clipboard sharing is disabled", async () => {
  resume = "active";
  snapshot.input_preferences = {[peer.link]:{mode:"clipboard"}};
  await launch();
  expect(calls("clip_start")).toEqual([{link:peer.link}]);
  expect(calls("mouse_allow")).toEqual([]);
  expect(calls("mouse_position")).toEqual([]);
  await tab("局域网互传");
  await panel().get('[aria-label="双向同步文字剪贴板"]').setValue(false);
  await flushPromises();
  expect(calls("remember_lan_input")).toEqual([{link:peer.link,input:null}]);
  await tick(2500);
  expect(calls("clip_start")).toHaveLength(1);
});

it("ends focused keyboard forwarding without stopping clipboard sync when leaving the tab", async () => {
  resume = "active";
  snapshot.input_preferences = {[peer.link]:{mode:"clipboard"}};
  await launch();
  await tab("局域网互传");
  await click("仅键盘", panel());
  await click("仅共享键盘", panel());
  expect(calls("mouse_send")).toHaveLength(1);
  await tab("网盘");
  window.dispatchEvent(new KeyboardEvent("keydown", {key:"s"}));
  await tick(2500);
  expect(calls("mouse_send")).toHaveLength(1);
  expect(calls("clip_lease").length).toBeGreaterThan(3);
  expect(calls("clip_lease").every(a => !a.stop)).toBe(true);
  expect(view.get(".sharing-status").text()).toContain("剪贴板同步中");
  expect(view.get(".sharing-status").text()).not.toContain("共享键盘");
  expect(calls("remember_lan_input")).toEqual([]);
});

it("does not transfer a clipboard grant when picking another device from the layout", async () => {
  resume = "active";
  snapshot.input_preferences = {[peer.link]:{mode:"clipboard"}, second:null};
  snapshot.connections = [peer,{name:"另一台",link:"second"}];
  await launch();
  await tab("局域网互传");
  await panel().get(".device-picker select").setValue("second");
  await flushPromises();
  await tick(2000);
  expect(calls("remember_lan_input")).toEqual([]);
  expect(snapshot.input_preferences[peer.link]).toEqual({mode:"clipboard"});
  expect(calls("clip_lease").at(-1)).toEqual({stop:true});
  expect(calls("clip_start")).toEqual([{link:peer.link}]);
});

it("keeps the owner mounted when the app is still starting the service during a tab switch", async () => {
  snapshot = {name:"本机",enabled:false,devices:[],connections:[],clipboard:null};
  const original = invoke.getMockImplementation();
  let complete;
  invoke.mockImplementation((command, args) => command === "lan_sharing_start"
    ? new Promise(resolve => { complete = resolve; }) : original(command,args));
  await launch();
  await tab("局域网互传");
  await click("开启发现与共享");
  await tab("网盘");
  snapshot = {...snapshot, enabled:true, connections:[peer],input_preferences:{[peer.link]:receive}};
  complete();
  await flushPromises();
  expect(calls("mouse_allow")).toEqual([{link:peer.link,keyboard:true}]);
  expect(view.get(".sharing-status").text()).toContain("接收键鼠");
});

it("restores a late authenticated peer and respects revocation while minimized", async () => {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  try {
    resume = "active";
    snapshot.connections = [];
    snapshot.input_preferences = {};
    await launch();
    expect(calls("mouse_allow")).toHaveLength(0);
    snapshot.connections = [peer];
    snapshot.input_preferences = {[peer.link]:{mode:"typing",clipboard:false}};
    await tick(2100);
    expect(calls("mouse_allow")).toEqual([{link:peer.link,keyboard:true,typing:true}]);
    expect(calls("clip_start")).toHaveLength(0);
    snapshot.input_preferences = {};
    await tick(2100);
    expect(calls("mouse_lease").at(-1)).toEqual({stop:true});
    expect(calls("mouse_show_error")).toHaveLength(0);
  } finally { hidden.mockRestore(); }
});
});
