// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { mount, flushPromises } from "@vue/test-utils";
import { readFileSync } from "node:fs";
import { invoke } from "@tauri-apps/api/core";
import TvStartup from "../src/TvStartup.vue";
import { navigateTv } from "../src/tvNavigation";
vi.mock("@tauri-apps/api/core", () => ({invoke:vi.fn()}));

let view;
afterEach(() => { view?.unmount(); view = undefined; invoke.mockReset(); });

it("does not expose launcher settings on phones", async () => {
  invoke.mockResolvedValue(false);
  view = mount(TvStartup);
  await flushPromises();
  expect(view.find("section").exists()).toBe(false);
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("keeps boot and desktop independent and checks the system choice on return", async () => {
  const state = {tv:true, boot:false, home:false, selected:false};
  invoke.mockImplementation(async (key, {action} = {}) => {
    if (key === "television_mode") return true;
    if (action === "choose") state.home = true;
    if (action === "remove" && !state.selected) state.home = false;
    if (action === "bootOn" || action === "bootOff") state.boot = action === "bootOn";
    return {...state};
  });
  view = mount(TvStartup, {attachTo:document.body});
  await flushPromises();
  const toggle = () => view.get('[role=switch]');
  const status = () => view.get('[role=status]').text();
  expect(toggle().attributes("aria-checked")).toBe("false");
  expect(status()).toContain("开机自启已关闭");
  await toggle().trigger("click");
  await flushPromises();
  expect(toggle().attributes("aria-checked")).toBe("true");
  expect(status()).toContain("已登记开机广播");
  expect(status()).toContain("系统可能限制");
  expect(status()).toContain("默认桌面");
  const choose = view.findAll("button").find(button => button.text() === "设为默认桌面");
  choose.element.focus();
  await choose.trigger("click");
  await flushPromises();
  expect(view.text()).toContain("请在系统中选择");
  expect(status()).toContain("已登记开机广播");
  state.selected = true;
  window.dispatchEvent(new Event("focus"));
  await flushPromises();
  expect(status()).toContain("当前默认桌面");
  expect(document.activeElement.textContent).toContain("切换默认桌面");
  await toggle().trigger("click");
  await flushPromises();
  expect(toggle().attributes("aria-checked")).toBe("false");
  expect(status()).toContain("当前默认桌面");
  expect(status()).not.toContain("已关闭");
  expect(view.text()).toContain("切换默认桌面");
  await view.findAll("button").find(button => button.text() === "切换默认桌面").trigger("click");
  expect(invoke).toHaveBeenCalledWith("tv_startup", {action:"remove"});
  state.selected = false;
  window.dispatchEvent(new Event("focus"));
  await flushPromises();
  const remove = view.findAll("button").find(button => button.text() === "关闭桌面入口");
  expect(status()).toContain("开机自启已关闭");
  remove.element.focus();
  await remove.trigger("click");
  await flushPromises();
  expect(view.text()).not.toContain("关闭桌面入口");
  expect(document.activeElement.textContent).toContain("设为默认桌面");
});

it("opens manufacturer settings by remote and offers another path when app details are missing", async () => {
  invoke.mockImplementation(async (_name, {action}) => ({
    tv:true, boot:true, home:false, selected:false, unsupported:action === "appSettings"
  }));
  view = mount(TvStartup, {attachTo:document.body, props:{android:true}});
  await flushPromises();
  view.get("section").element.classList.add("app-shell");
  const settings = ["应用设置","电视系统设置"].map((name, i) => {
    const button = view.findAll("button").find(item => item.text() === name).element;
    button.getBoundingClientRect = () => new DOMRect(i * 150, 10, 140, 50);
    button.scrollIntoView = vi.fn();
    return button;
  });
  const press = key => navigateTv(new KeyboardEvent("keydown", { key, cancelable:true }));
  settings[0].focus();
  press("Enter");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"appSettings"});
  expect(view.get("[role=alert]").text()).toContain("电视系统设置");
  expect(view.get("[role=alert]").text()).toContain("自启动");
  press("ArrowRight");
  expect(document.activeElement).toBe(settings[1]);
  press("Enter");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"settings"});
  expect(view.find("[role=alert]").exists()).toBe(false);
  document.dispatchEvent(new Event("visibilitychange"));
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"status"});
});

it("explains missing vendor Home settings", async () => {
  invoke.mockResolvedValueOnce(true).mockResolvedValueOnce({tv:true}).mockResolvedValueOnce({tv:true,unsupported:true});
  view = mount(TvStartup);
  await flushPromises();
  await view.findAll("button").find(button => button.text() === "设为默认桌面").trigger("click");
  await flushPromises();
  expect(view.get('[role=alert]').text()).toContain("系统未提供");
});

it("leaves HOME and boot disabled in the manifest until runtime TV configuration", () => {
  const xml = readFileSync("src-tauri/gen/android/app/src/main/AndroidManifest.xml", "utf8");
  const doc = new DOMParser().parseFromString(xml,"application/xml");
  const alias = doc.querySelector("activity-alias");
  const receiver = doc.querySelector("receiver");
  expect(alias.getAttribute("android:enabled")).toBe("false");
  expect(alias.getAttribute("android:targetActivity")).toBe(".MainActivity");
  const names = node => Array.from(node.querySelectorAll("category"), c => c.getAttribute("android:name"));
  expect(names(alias)).toContain("android.intent.category.HOME");
  expect(names(doc.querySelector("activity"))).toEqual(["android.intent.category.LAUNCHER","android.intent.category.LEANBACK_LAUNCHER"]);
  expect(receiver.getAttribute("android:enabled")).toBe("false");
  expect(receiver.getAttribute("android:exported")).toBe("false");
  expect(receiver.querySelector("action").getAttribute("android:name")).toBe("android.intent.action.BOOT_COMPLETED");
});

it("declares a TV banner and scoped launcher visibility instead of all packages", () => {
  const xml = readFileSync("src-tauri/gen/android/app/src/main/AndroidManifest.xml", "utf8");
  const doc = new DOMParser().parseFromString(xml, "application/xml");
  expect(doc.querySelector("application").getAttribute("android:banner")).toBe("@drawable/tv_banner");
  expect(Array.from(doc.querySelectorAll("queries intent category"), e => e.getAttribute("android:name")).sort()).toEqual([
    "android.intent.category.HOME", "android.intent.category.LAUNCHER", "android.intent.category.LEANBACK_LAUNCHER"
  ]);
  expect(xml).not.toContain("QUERY_ALL_PACKAGES");
});

it("distinguishes Xiaomi Home permission from the actual launcher and refreshes diagnostics", async () => {
  const state = {
    tv:true, xiaomi:true, device:"小米电视 5 · HyperOS · Android 9", boot:true, home:true,
    selected:false, homeMismatch:true, backgroundRestricted:true, bootPermission:false,
    network:false, events:["12:05 开机广播", "12:00 待机"]
  };
  invoke.mockImplementation(async (_name, {action}) => {
    if (action === "clearEvents") state.events = [];
    return {...state};
  });
  view = mount(TvStartup, {attachTo:document.body, props:{android:true}});
  await flushPromises();
  const button = label => view.findAll("button").find(b => b.text() === label);
  const status = () => view.get("[role=status]").text();
  expect(view.text()).toContain(state.device);
  expect(status()).toContain("默认桌面未生效");
  expect(status()).toContain("主页键");
  expect(status()).not.toContain("当前默认桌面为 AutoBackup");
  expect(button("关闭桌面入口")).toBeUndefined();
  await button("切换默认桌面").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"choose"});
  await button("关闭").trigger("click");
  await flushPromises();
  expect(view.get("[role=alert]").text()).toContain("默认桌面");
  expect(view.text()).toContain("后台运行受限");
  expect(view.text()).toContain("缺少开机广播权限");
  expect(view.text()).toContain("网络未连接");
  const log = view.get('[aria-label="启动记录"]');
  expect(log.attributes("data-tv-scroll")).toBeDefined();
  expect(log.attributes("tabindex")).toBe("0");
  expect(log.findAll("li").map(item => item.text())).toEqual(state.events);

  Object.assign(state, {homeMismatch:false, selected:true, bootPermission:true, backgroundRestricted:false, network:true});
  await button("刷新诊断").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"status"});
  expect(status()).toContain("当前默认桌面为 AutoBackup");
  expect(view.text()).not.toContain("默认桌面未生效");
  expect(view.text()).not.toContain("后台运行受限");
  expect(view.find("[role=alert]").exists()).toBe(false);
  expect(view.text()).toContain("网络已连接");
  const clear = button("清空记录");
  clear.element.focus();
  await clear.trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"clearEvents"});
  expect(view.text()).toContain("暂无启动记录");
  expect(document.activeElement).toBe(button("刷新诊断").element);
});

it("keeps wake recovery independent of boot and sends the selected delay in seconds", async () => {
  const state = {tv:true, boot:false, delay:3, wake:true};
  invoke.mockImplementation(async (_name, {action}) => {
    if (action === "wakeOff" || action === "wakeOn") state.wake = action === "wakeOn";
    if (action.startsWith("delay")) state.delay = Number(action.slice(5));
    return {...state};
  });
  view = mount(TvStartup, {props:{android:true}});
  await flushPromises();
  const [boot, wake] = view.findAll('[role="switch"]');
  expect(wake.text()).toContain("待机唤醒");
  for (const enabled of [false, true]) {
    await wake.trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:enabled ? "wakeOn" : "wakeOff"});
    expect(wake.attributes("aria-checked")).toBe(String(enabled));
    expect(boot.attributes("aria-checked")).toBe("false");
  }
  const controls = view.get('[aria-label="开机延迟"]');
  expect(controls.get('[aria-pressed=true]').text()).toBe("3 秒");
  for (const [index, seconds] of [[2, 5], [0, 0], [1, 3]]) {
    const button = controls.findAll("button")[index];
    await button.trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"delay" + seconds});
    expect(button.attributes("aria-pressed")).toBe("true");
  }
  expect(view.emitted("live")).toBeUndefined();
  expect(view.emitted("change")).toBeUndefined();
});

it("offers live recovery only on supported TVs and never changes settings on mount", async () => {
  invoke.mockResolvedValue({tv:true, startPage:"app", boot:true});
  view = mount(TvStartup, {props:{android:true}});
  await flushPromises();
  expect(view.text()).not.toContain("央视频自动恢复");
  expect(invoke.mock.calls).toEqual([["tv_startup", {action:"status"}]]);
});

it("requires explicit live recovery and separate system consent, then rechecks binding on return", async () => {
  const state = {
    tv:true, device:"小米电视 5", startPage:"browser", boot:false, wake:false,
    liveRecovery:false, liveAccess:false, accessibilityOn:false, liveBound:false
  };
  invoke.mockImplementation(async (_name, {action}) => {
    if (action === "liveOn") Object.assign(state, {liveRecovery:true, startPage:"yangshipin", boot:true, wake:true});
    if (action === "liveOff") Object.assign(state, {liveRecovery:false, liveBound:false});
    return {...state};
  });
  view = mount(TvStartup, {attachTo:document.body, props:{android:true}});
  await flushPromises();
  const toggle = view.get('[aria-label="央视频增强恢复"]');
  expect(toggle.attributes("aria-checked")).toBe("false");
  expect(view.text()).toContain("即使待机前在使用其他应用");
  expect(view.text()).toContain("开机广播");
  expect(view.text()).toContain("不读取屏幕内容");
  expect(view.text()).not.toContain("打开无障碍设置");
  expect(invoke).toHaveBeenCalledTimes(1);
  toggle.element.focus();
  await toggle.trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"liveOn"});
  expect(view.emitted("change").at(-1)[0]).toMatchObject({startPage:"yangshipin", boot:true, wake:true});
  expect(view.emitted("live")).toBeUndefined();
  expect(toggle.attributes("aria-checked")).toBe("true");
  expect(document.activeElement).toBe(toggle.element);
  expect(view.text()).toContain("请在无障碍设置中开启「AutoBackup 电视直播恢复」");
  const settings = view.findAll("button").find(b => b.text() === "打开无障碍设置");
  await settings.trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"liveSettings"});
  const returned = async patch => {
    Object.assign(state, patch);
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"status"});
  };
  await returned({liveAccess:true});
  expect(view.text()).toContain("无障碍总开关已关闭");
  await returned({accessibilityOn:true});
  expect(view.text()).toContain("已登记，正在等待系统连接");
  expect(view.text()).not.toContain("直播恢复服务已连接");
  await returned({liveBound:true});
  expect(view.text()).toContain("直播恢复服务已连接");
  await returned({wake:false, boot:false});
  expect(view.text()).toContain("开机广播和待机恢复均已关闭");
  await returned({wake:true, boot:true});
  await toggle.trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"liveOff"});
  expect(toggle.attributes("aria-checked")).toBe("false");
  expect(view.text()).toContain("关闭后保留启动页、开机广播和待机恢复设置");
  expect(view.text()).toContain("撤销授权");
  expect(view.text()).not.toContain("直播恢复服务已连接");
  expect(view.get('[aria-label="电视启动页"] [aria-pressed=true]').text()).toBe("央视频直播");
});

it("explains how to find the correct accessibility service when the vendor shortcut is absent", async () => {
  invoke.mockImplementation(async (_name, {action}) => ({
    tv:true, startPage:"yangshipin", liveRecovery:true, liveAccess:false, liveBound:false,
    unsupported:action === "liveSettings"
  }));
  view = mount(TvStartup, {props:{android:true}});
  await flushPromises();
  await view.findAll("button").find(b => b.text() === "打开无障碍设置").trigger("click");
  await flushPromises();
  const warning = view.get('[role=alert]').text();
  expect(warning).toContain("电视系统设置");
  expect(warning).toContain("AutoBackup 电视直播恢复");
  expect(warning).not.toContain("默认桌面");
});

it("ships TV live recovery disabled and isolated from the keyboard and screen controls", () => {
  const parse = path => new DOMParser().parseFromString(
    readFileSync("crates/mobile-permissions/android/src/main/" + path, "utf8"), "application/xml");
  const manifest = parse("AndroidManifest.xml");
  const service = [...manifest.querySelectorAll("service")].find(node =>
    node.getAttribute("android:name")?.endsWith(".TvLiveService"));
  expect(service.getAttribute("android:enabled")).toBe("false");
  expect(service.getAttribute("android:permission")).toBe("android.permission.BIND_ACCESSIBILITY_SERVICE");
  expect(service.querySelector("action").getAttribute("android:name")).toBe("android.accessibilityservice.AccessibilityService");
  expect(service.querySelector("meta-data").getAttribute("android:resource")).toBe("@xml/autobackup_tv_live");
  const policy = parse("res/xml/autobackup_tv_live.xml").documentElement;
  expect(policy.tagName).toBe("accessibility-service");
  expect(policy.hasAttribute("android:accessibilityEventTypes")).toBe(false);
  for (const ability of ["canRetrieveWindowContent","canRequestFilterKeyEvents","canPerformGestures"]) {
    expect(policy.getAttribute("android:" + ability)).toBe("false");
  }
});
