// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { mount, flushPromises, enableAutoUnmount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import SystemLog from "../src/SystemLog.vue";
import { television } from "../src/tvNavigation";

vi.mock("@tauri-apps/api/core", () => ({invoke:vi.fn()}));
enableAutoUnmount(afterEach);

const writeText = vi.fn();
beforeEach(() => {
  invoke.mockReset().mockImplementation(async (cmd, args) => {
    if (cmd === "read_system_log")
      return args.offset ? ["1 较早记录\n",null] : ["2 开始\n3 最新记录\n",20];
  });
  Object.defineProperty(navigator, "clipboard", {configurable:true,value:{writeText}});
  writeText.mockReset().mockResolvedValue(undefined);
});

afterEach(() => {
  television.value = false;
  delete navigator.clipboard;
  delete document.execCommand;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function press(view, label) {
  const button = view.findAll("button").find(b=>b.text().includes(label));
  expect(button,label).toBeDefined();
  await button.trigger("click");
  await flushPromises();
}

it("copies the formatted current page only, and resets on paging and clear", async () => {
  const view = mount(SystemLog);
  await press(view,"打开系统日志");
  expect(view.text()).toContain("4 MiB");
  expect(view.text()).toContain("2 个");
  await press(view,"复制本页日志");
  const latest = view.get("pre").element.textContent;
  expect(latest.indexOf("最新记录")).toBeLessThan(latest.indexOf("开始"));
  expect(writeText).toHaveBeenCalledWith(latest);
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(view.text()).toContain("已复制");
  await press(view,"查看更早日志");
  expect(view.text()).not.toContain("已复制");
  await press(view,"复制本页日志");
  expect(writeText).toHaveBeenLastCalledWith(view.get("pre").element.textContent);
  expect(writeText.mock.calls[1][0]).toContain("较早记录");
  await press(view,"一键清除日志");
  expect(view.text()).not.toContain("已复制");
  expect(view.get(".copy-logs").element.disabled).toBe(true);
});

it("uses the Android clipboard on TV and does not send log text to diagnostics", async () => {
  television.value = true;
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.spyOn(navigator,"userAgent","get").mockReturnValue("Android TV");
  const view = mount(SystemLog);
  expect(view.get(".copy-logs").element.disabled).toBe(true);
  await press(view,"读取日志");
  await press(view,"复制本页日志");
  const text = view.get("pre").element.textContent;
  expect(invoke).toHaveBeenCalledWith("copy_lan_text",{text});
  expect(writeText).not.toHaveBeenCalled();
  expect(invoke.mock.calls.some(([cmd])=>cmd === "write_system_log")).toBe(false);
});

it("disables concurrent actions while copying and selects the text for manual fallback", async () => {
  const view = mount(SystemLog,{attachTo:document.body});
  await press(view,"打开系统日志");
  let fail;
  writeText.mockImplementation(()=>new Promise((_,reject)=>{ fail=reject; }));
  document.execCommand = vi.fn(()=>false);
  await press(view,"复制本页日志");
  expect(view.findAll("#system-log button").every(b=>b.element.disabled)).toBe(true);
  fail(new Error("private error"));
  await flushPromises();
  expect(document.execCommand).toHaveBeenCalledWith("copy");
  expect(window.getSelection().toString()).toBe(view.get("pre").element.textContent);
  expect(view.get("[role=alert]").text()).toContain("手动复制");
  expect(view.text()).not.toContain("private error");
  expect(view.get(".copy-logs").element.disabled).toBe(false);
});
