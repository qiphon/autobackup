// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { mount, flushPromises } from "@vue/test-utils";
import LanTransfer from "../src/LanTransfer.vue";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({invoke:vi.fn(),Channel:class {}}));
let view;
const links = () => view.findAll("nav .links button");
const labels = () => links().map(b => b.text());
async function jump(label) {
  await links().find(b => b.text() === label).trigger("click");
  await flushPromises();
  expect(view.get("nav [aria-current=location]").text()).toBe(label);
}
async function render(enabled) {
  const state = {enabled, devices:[], connections:[], clipboard:null, address:"192.168.1.1:1234", browser_code:"abc"};
  if (enabled) state.connections.push({name:"PC", link:"http://192.168.1.2:9000/share"});
  invoke.mockImplementation(async cmd => ({
    lan_sharing_status: structuredClone(state), lan_history:[], lan_messages:[], screen_platform:"windows"
  })[cmd] ?? null);
  view = mount(LanTransfer, {attachTo:document.body});
  await flushPromises();
  return state;
}
afterEach(() => {
  view?.unmount();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it("offers only available sections while discovery is off and tracks manual scrolling", async () => {
  await render(false);
  expect(labels()).toEqual(["共享设置","接收文件","发送文件","传输记录"]);
  view.findAll("[data-lan-section]").forEach((el,i) => {
    vi.spyOn(el.element,"getBoundingClientRect").mockReturnValue({top:[-320,10,10,350][i]});
  });
  window.dispatchEvent(new Event("scroll"));
  await vi.waitFor(() => expect(view.get("nav [aria-current]").text()).toBe("接收文件"));
  await view.get(".trigger").trigger("click");
  expect(view.get(".links").classes()).toContain("expanded");
  await view.get(".trigger").trigger("keydown",{key:"Escape"});
  expect(view.get(".trigger").attributes("aria-expanded")).toBe("false");
});

it("opens collapsed destinations, moves focus and drops disconnected controls", async () => {
  vi.useFakeTimers({toFake:["setInterval","clearInterval"]});
  const state = await render(true);
  expect(labels()).toContain("屏幕投送");
  expect(labels()).toContain("键鼠共享");
  const room = view.get("details.browser-room").element;
  room.scrollIntoView = vi.fn();
  await jump("浏览器互传");
  expect(room.open).toBe(true);
  expect(document.activeElement).toBe(room);
  expect(room.scrollIntoView).toHaveBeenCalledOnce();
  const chat = view.get("[data-lan-section=聊天记录]").element;
  chat.scrollIntoView = vi.fn();
  await view.get("[data-expand-chat]").trigger("click");
  expect(view.get("[data-expand-chat]").attributes("aria-expanded")).toBe("false");
  await jump("聊天记录");
  expect(view.get("[data-expand-chat]").attributes("aria-expanded")).toBe("true");
  state.connections = [];
  await vi.advanceTimersByTimeAsync(3000);
  await flushPromises();
  for (const name of ["聊天记录","键鼠共享","屏幕投送","文件与文字"]) expect(labels()).not.toContain(name);
  expect(view.findAll("nav [aria-current]")).toHaveLength(1);
});
