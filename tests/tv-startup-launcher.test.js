// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { mount, flushPromises } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import TvLauncher from "../src/TvLauncher.vue";
import TvStartup from "../src/TvStartup.vue";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

let view;
afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.restoreAllMocks();
  invoke.mockReset();
});

function android(initial) {
  vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue("Android 14");
  const state = {tv:false, mode:"auto", startPage:"app", home:false, selected:false, boot:false, ...initial};
  invoke.mockImplementation(async (name, {action} = {}) => {
    if (name === "television_mode") return state.tv;
    if (action === "modeOn") Object.assign(state, {tv:true, mode:"on", boot:true});
    if (action === "modeOff" && !state.selected) Object.assign(state, {tv:false, mode:"off", home:false, boot:false});
    if (action === "startYangshipin") state.startPage = "yangshipin";
    if (action === "startBrowser") state.startPage = "browser";
    if (action === "startApp") state.startPage = "app";
    return {...state};
  });
  return state;
}

async function click(text) {
  await view.findAll("button").find(b => b.text() === text).trigger("click");
  await flushPromises();
}

it("allows an unrecognized Android box to opt in, choose the first page and opt out", async () => {
  android();
  view = mount(TvStartup);
  await flushPromises();
  expect(view.text()).toContain("自动识别");
  expect(view.text()).not.toContain("开机自启");
  await click("启用");
  expect(view.emitted("change")[0][0]).toMatchObject({mode:"on", tv:true, boot:true, selected:false});
  expect(view.get("[role=status]").text()).toContain("已登记开机广播");
  expect(invoke).not.toHaveBeenCalledWith("tv_startup", {action:"choose"});
  await click("央视频直播");
  expect(view.emitted("change").at(-1)[0]).toMatchObject({startPage:"yangshipin", boot:true});
  expect(view.emitted("live")).toBeUndefined();
  await click("浏览器首页");
  expect(view.emitted("change").at(-1)[0].startPage).toBe("browser");
  await click("主应用");
  expect(view.emitted("change").at(-1)[0].startPage).toBe("app");
  await click("打开央视频");
  expect(view.emitted("live")).toHaveLength(1);
  await click("关闭");
  expect(view.text()).not.toContain("开机自启");
  expect(view.emitted("change").at(-1)[0]).toMatchObject({mode:"off", tv:false});
});

it("leaves navigation available until the default Home has been replaced", async () => {
  android({tv:true, mode:"on", selected:true, home:true});
  view = mount(TvStartup);
  await flushPromises();
  await click("关闭");
  expect(view.get('[role=alert]').text()).toContain("默认桌面");
  expect(view.text()).toContain("切换默认桌面");
});

it("lists apps only on demand, launches a package and restores focus", async () => {
  invoke.mockImplementation(async (_name, {action}) => ({
    tv:true, apps:action === "apps" ? [{packageName:"tv.test", label:"新闻"}] : []
  }));
  view = mount(TvLauncher, {attachTo:document.body});
  expect(invoke).not.toHaveBeenCalled();
  await view.get("button").trigger("click");
  await flushPromises();
  const app = document.querySelector("dialog button[data-tv-app]");
  expect(app.textContent).toContain("新闻");
  expect(document.activeElement).toBe(app);
  app.click();
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("tv_startup", {action:"launch:tv.test"});
  expect(document.querySelector("dialog")).toBeNull();
  expect(document.activeElement).toBe(view.get("button").element);
});

it("consumes Android Back while the app picker is open and ignores a stale response", async () => {
  let resolve;
  invoke.mockReturnValueOnce(new Promise(done => { resolve = done; }));
  view = mount(TvLauncher, {attachTo: document.body});
  await view.get("button").trigger("click");
  expect(window.dispatchEvent(new Event("autobackup-back", {cancelable:true}))).toBe(false);
  resolve({tv:true, apps:[{packageName:"tv.test", label:"新闻"}]});
  await flushPromises();
  expect(document.querySelector("dialog")).toBeNull();
  expect(document.activeElement).toBe(view.get("button").element);
  expect(window.dispatchEvent(new Event("autobackup-back", {cancelable:true}))).toBe(true);
});
