// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { nextTick } from "vue";
import { invoke } from "@tauri-apps/api/core";
import BrowserTab from "../src/BrowserTab.vue";
import { television } from "../src/tvNavigation";
import { defaults, uaKey } from "../src/browserPreferences";

vi.mock("@tauri-apps/api/core", () => ({ invoke:vi.fn(), Channel:class {} }));
enableAutoUnmount(afterEach);

const home = "https://example.org/home";
const bookmark = "https://example.org/bookmark";
const resume = "https://example.org/article";
const desktop = { desktopMode:true, userAgent:expect.stringMatching(/Windows NT .+Win64.+Chrome\//) };

beforeEach(() => {
  localStorage.setItem("browser.homepage.v1", home);
  invoke.mockImplementation(async name => name === "browser_bookmarks" ? [bookmark] : []);
});
afterEach(() => {
  television.value = false;
  invoke.mockReset();
  localStorage.clear();
});

function launches() {
  return invoke.mock.calls.filter(([name]) => name === "open_browser").map(([,args]) => args);
}

it.each([
  { mode:"system", custom:"" },
  { mode:"mobile", custom:"" },
  { mode:"custom", custom:"Reader/1" },
  { mode:"custom", custom:"bad\nuser-agent" },
])("uses desktop UA and layout for every TV entry with saved %j", async preferences => {
  const saved = JSON.stringify({...defaults, ...preferences});
  localStorage.setItem(uaKey, saved);
  television.value = true;
  const view = mount(BrowserTab);
  await flushPromises();
  await view.vm.openWindow();
  await view.get("#browser-address").setValue("https://example.org/typed");
  await view.get(".auth-form").trigger("submit");
  await flushPromises();
  await view.get(".visit").trigger("click");
  await flushPromises();
  await view.findAll("button").find(button => button.text() === "打开首页").trigger("click");
  await flushPromises();
  view.vm.showTools(resume);
  await nextTick();
  await view.findAll("button").find(button => button.text() === "应用设置并返回网页").trigger("click");
  await flushPromises();
  await view.vm.openLive();
  expect(launches()).toEqual([
    { address:home, ...desktop },
    { address:"https://example.org/typed", ...desktop },
    { address:bookmark, ...desktop },
    { address:home, ...desktop },
    { address:resume, resume:true, ...desktop },
    { address:"https://www.yangshipin.cn/tv/home", ...desktop },
  ]);
  expect(localStorage.getItem(uaKey)).toBe(saved);
});

it("shows a read-only desktop identity on TV and restores the custom preference when disabled", async () => {
  localStorage.setItem(uaKey, JSON.stringify({...defaults, mode:"custom", custom:"Reader/1"}));
  const view = mount(BrowserTab);
  television.value = true;
  await nextTick();
  expect(view.get(".browser-ua").text()).toContain("电脑端");
  expect(view.find("select#ua-mode").exists()).toBe(false);
  expect(view.find('[aria-label="自定义 User-Agent"]').exists()).toBe(false);
  await view.get('input[type="range"]').setValue(72);
  expect(JSON.parse(localStorage.getItem(uaKey))).toEqual({...defaults, mode:"custom", custom:"Reader/1",size:72});
  television.value = false;
  await nextTick();
  expect(view.get("#ua-mode").element.value).toBe("custom");
  await view.vm.openWindow();
  expect(launches()).toEqual([{address:home, userAgent:"Reader/1", dotColor:defaults.color, dotSize:72}]);
});

it("ignores an invalid custom UA draft on TV without saving it", async () => {
  const saved = {...defaults, mode:"custom", custom:"Reader/1"};
  localStorage.setItem(uaKey, JSON.stringify(saved));
  const view = mount(BrowserTab);
  await view.get('[aria-label="自定义 User-Agent"]').setValue("bad\nuser-agent");
  television.value = true;
  await nextTick();
  expect(view.get(".auth-form button[type=submit]").element.disabled).toBe(false);
  await view.vm.openWindow();
  expect(launches()).toEqual([{address:home, ...desktop}]);
  await view.get('input[type="range"]').setValue(72);
  expect(JSON.parse(localStorage.getItem(uaKey))).toEqual({...saved,size:72});
  television.value = false;
  await nextTick();
  expect(view.get('[aria-label="自定义 User-Agent"]').attributes("aria-invalid")).toBe("true");
});
