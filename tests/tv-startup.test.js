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
