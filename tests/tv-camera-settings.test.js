// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import TvStartup from "../src/TvStartup.vue";
import { navigateTv } from "../src/tvNavigation";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

let view;
afterEach(() => {
  view?.unmount();
  invoke.mockReset();
});

async function settings(startPage) {
  const state = { tv:true, startPage, boot:false, wake:false, liveRecovery:false };
  invoke.mockImplementation(async (_cmd, {action}) => {
    if (action === "startCamera") Object.assign(state, {startPage:"camera", boot:true, wake:true});
    if (action === "liveOn") Object.assign(state, {liveRecovery:true, boot:true, wake:true});
    if (action === "bootOff") state.boot = false;
    if (action === "wakeOff") state.wake = false;
    return {...state};
  });
  view = mount(TvStartup, {props:{android:true}, attachTo:document.body});
  await flushPromises();
  return state;
}

const pages = () => view.get('[aria-label="电视启动页"]');
const selected = () => pages().get("[aria-pressed=true]").text();
const toggle = name => view.findAll('[role="switch"]').find(button => button.text().includes(name));

it("selects camera startup with the TV remote and exposes both independent recovery switches", async () => {
  await settings("app");
  expect(invoke.mock.calls).toEqual([["tv_startup",{action:"status"}]]);
  const buttons = pages().findAll("button");
  expect(buttons.map(b => b.text())).toContain("局域网摄像头");
  view.element.classList.add("app-shell");
  buttons.forEach(({element}, i) => {
    element.getBoundingClientRect = () => new DOMRect(i * 150, 0, 140, 50);
    element.scrollIntoView = vi.fn();
  });
  const press = key => navigateTv(new KeyboardEvent("keydown", {key, cancelable:true}));
  buttons[0].element.focus();
  const camera = buttons.findIndex(button => button.text() === "局域网摄像头");
  for (let i = 0; i < camera; ++i) press("ArrowRight");
  expect(document.activeElement).toBe(buttons[camera].element);
  press("DPadCenter");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"startCamera"});
  expect(selected()).toBe("局域网摄像头");
  expect(document.activeElement).toBe(buttons[camera].element);
  expect(view.emitted("change").at(-1)[0]).toMatchObject({startPage:"camera", boot:true, wake:true});
  expect(view.emitted("camera")).toBeUndefined();
  await view.findAll("button").find(b => b.text() === "打开摄像头").trigger("click");
  expect(view.emitted("camera")).toHaveLength(1);
  expect(view.emitted("live")).toBeUndefined();
  expect(toggle("摄像头增强恢复").attributes("aria-checked")).toBe("false");
  const boot = toggle("开机广播"), wake = toggle("待机唤醒时恢复");
  expect(boot.attributes("aria-checked")).toBe("true");
  expect(wake.attributes("aria-checked")).toBe("true");
  await boot.trigger("click");
  await flushPromises();
  expect(boot.attributes("aria-checked")).toBe("false");
  expect(wake.attributes("aria-checked")).toBe("true");
  await wake.trigger("click");
  await flushPromises();
  expect(wake.attributes("aria-checked")).toBe("false");
  expect(selected()).toBe("局域网摄像头");
});

it("keeps saved camera startup during optional enhanced recovery and explains its separate permission", async () => {
  const state = await settings("camera");
  expect(selected()).toBe("局域网摄像头");
  expect(view.text()).toContain("全屏");
  expect(view.text()).toContain("主画面");
  expect(view.text()).not.toContain("打开央视频");
  expect(view.text()).not.toContain("开启后将启动页设为央视频直播");
  expect(view.emitted("change")).toBeUndefined();
  await view.get('[aria-label="摄像头增强恢复"]').trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("tv_startup", {action:"liveOn"});
  expect(view.text()).toContain("AutoBackup 电视直播恢复");
  expect(view.text()).toContain("打开无障碍设置");
  expect(selected()).toBe("局域网摄像头");
  Object.assign(state, {liveAccess:true, accessibilityOn:true, liveBound:true});
  window.dispatchEvent(new Event("focus"));
  await flushPromises();
  expect(toggle("摄像头增强恢复").text()).toContain("已连接");
  expect(view.text()).not.toContain("播放央视频");
  expect(view.emitted("live")).toBeUndefined();
});
