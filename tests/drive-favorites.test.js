// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import Drive from "../src/Drive.vue";
import { invoke } from "../src/diagnostics";

vi.mock("../src/diagnostics", () => ({ invoke: vi.fn(), record: vi.fn(), convertFileSrc: vi.fn() }));
enableAutoUnmount(afterEach);
afterEach(() => localStorage.clear());

const favorites = 'nav[aria-label="收藏的文件夹"]';
const panel = '[data-panel="drive"]';
const heading = panel + ' button[aria-expanded]';
const deep = "/资料/旅行 & 照片";
const file = { name: "计划.txt", id: "42", folder: false, size: 0 };
const folder = (id, name) => ({ name, id, folder: true, size: 0 });

beforeEach(() => {
  invoke.mockReset().mockImplementation(async (cmd, args) => {
    if (cmd === "drive_manage" || cmd === "drive_delete") return;
    if (cmd !== "drive_list") throw new Error("未预期的调用 " + cmd);
    const folders = {
      "/": [folder("1", "资料"), folder("2", "资料库"), file],
      "/资料": [folder("3", "旅行 & 照片")],
      "/资料库": [folder("4", "旅行 & 照片")],
      [deep]: [file],
    };
    return { items: folders[args.directory] ?? [], more: false };
  });
});

async function render(props = {}) {
  const view = mount(Drive, { props, attachTo: document.body });
  await flushPromises();
  return view;
}
async function click(view, selector) {
  await view.get(selector).trigger("click");
  await flushPromises();
}
const press = (view, label) => click(view, `button[aria-label="${label}"]`);
const paths = view => view.findAll(favorites + ' button[aria-label^="打开 /"]').map(b => b.text()).sort();

async function saveNested(view) {
  await click(view, "[data-entry]");
  await press(view, "收藏文件夹 旅行 & 照片");
  await press(view, "上一级");
}

it("仅文件夹可收藏，行内星标不进入目录，可取消且不影响相册预览", async () => {
  const view = await render();
  expect(view.find(favorites).exists()).toBe(false);
  expect(view.find('[aria-label="收藏文件夹 计划.txt"]').exists()).toBe(false);
  invoke.mockClear();
  await press(view, "收藏文件夹 资料");
  expect(paths(view)).toEqual(["/资料"]);
  await press(view, "取消收藏 资料");
  expect(view.find(favorites).exists()).toBe(false);
  expect(invoke).not.toHaveBeenCalled();
  await press(view, "收藏文件夹 资料");
  view.unmount();
  const gallery = await render({ gallery: { directory: "/", files: [file], id: file.id } });
  expect(gallery.find('[role="dialog"]').exists()).toBe(true);
  expect(gallery.find(favorites).exists()).toBe(false);
});

it("当前目录星标与上一级列表、顶部路径的收藏状态一致，根目录不提供星标", async () => {
  const view = await render();
  expect(view.find('[aria-label="收藏当前文件夹"]').exists()).toBe(false);
  await click(view, "[data-entry]");
  await press(view, "收藏当前文件夹");
  expect(paths(view)).toEqual(["/资料"]);
  expect(view.get('[aria-label="打开 /资料"]').attributes("aria-current")).toBe("location");
  await press(view, "上一级");
  expect(view.get('[aria-label="取消收藏 资料"]').attributes("aria-pressed")).toBe("true");
  await press(view, "打开 /资料");
  await press(view, "取消收藏当前文件夹");
  expect(view.find(favorites).exists()).toBe(false);
  await press(view, "上一级");
  expect(view.get('[aria-label="收藏文件夹 资料"]').attributes("aria-pressed")).toBe("false");
});

it("重开后收藏仍置顶于已折叠的网盘面板外，点击完整路径直达文件夹", async () => {
  const view = await render();
  await saveNested(view);
  await click(view, heading);
  view.unmount();
  const next = await render();
  const nav = next.get(favorites);
  expect(nav.isVisible()).toBe(true);
  expect(nav.element.closest(panel)).toBeNull();
  expect(nav.element.compareDocumentPosition(next.get(panel).element) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(next.get(heading).attributes("aria-expanded")).toBe("false");
  expect(paths(next)).toEqual([deep]);
  invoke.mockClear();
  await press(next, "打开 " + deep);
  expect(invoke.mock.calls).toEqual([["drive_list", { directory: deep, offset: 0 }]]);
  expect(next.get(heading).attributes("aria-expanded")).toBe("true");
  expect(next.get("[data-entry]").text()).toContain(file.name);
  await press(next, "上一级");
  expect(invoke).toHaveBeenLastCalledWith("drive_list", { directory: "/资料", offset: 0 });
});

it("失效路径打开失败保留当前位置，按全路径移除收藏不影响同名文件夹", async () => {
  const view = await render();
  await saveNested(view);
  await view.findAll("[data-entry]")[1].trigger("click");
  await flushPromises();
  await press(view, "收藏文件夹 旅行 & 照片");
  const other = "/资料库/旅行 & 照片";
  expect(paths(view)).toEqual([deep, other]);
  invoke.mockRejectedValueOnce("目录无权访问");
  await press(view, "打开 " + deep);
  expect(view.get(panel).text()).toContain("无权访问");
  expect(view.get("[data-entry]").text()).toContain("旅行 & 照片");
  await press(view, "取消收藏 " + deep);
  expect(paths(view)).toEqual([other]);
  await press(view, "刷新目录");
  expect(invoke).toHaveBeenLastCalledWith("drive_list", { directory: "/资料库", offset: 0 });
  view.unmount();
  expect(paths(await render())).toEqual([other]);
});

it.each([
  ["重命名", "/新资料"],
  ["移动", "/资料库/资料"],
  ["删除", null],
  ["复制", "/资料"],
])("%s文件夹后更新自身及子目录收藏，不误改同前缀目录", async (action, path) => {
  const view = await render();
  await press(view, "收藏文件夹 资料");
  await press(view, "收藏文件夹 资料库");
  await saveNested(view);
  await press(view, "更多操作 资料");
  await view.findAll("dialog button").find(b => b.text() === action).trigger("click");
  if (action === "重命名") await view.get("dialog input").setValue("新资料");
  if (action === "移动") await press(view, "进入 资料库");
  await click(view, action === "删除" ? "dialog footer .remove" : 'dialog button[type="submit"]');
  expect(view.find("dialog").exists()).toBe(false);
  const expected = ["/资料库", ...(path ? [path, path + "/旅行 & 照片"] : [])].sort();
  expect(paths(view)).toEqual(expected);
  view.unmount();
  expect(paths(await render())).toEqual(expected);
});

it("网盘拒绝删除时保留收藏", async () => {
  const view = await render();
  await saveNested(view);
  await press(view, "删除 资料");
  invoke.mockRejectedValueOnce("无法删除");
  await click(view, "dialog footer .remove");
  expect(view.get(panel).text()).toContain("无法删除");
  expect(paths(view)).toEqual([deep]);
});

it("根目录还在读取时可直接打开收藏，迟到的根目录结果不能覆盖目标目录", async () => {
  const view = await render();
  await saveNested(view);
  view.unmount();
  let finishRoot;
  invoke.mockImplementationOnce(() => new Promise(resolve => { finishRoot = resolve; }));
  const next = await render();
  await press(next, "打开 " + deep);
  expect(next.get("[data-entry]").text()).toContain(file.name);
  finishRoot({ items: [folder("5", "迟到的目录")], more: false });
  await flushPromises();
  expect(next.get("[data-entry]").text()).toContain(file.name);
  await press(next, "刷新目录");
  expect(invoke).toHaveBeenLastCalledWith("drive_list", { directory: deep, offset: 0 });
});

it("首次打开失效收藏时保留迟到的根目录和错误提示", async () => {
  const first = await render();
  await saveNested(first);
  first.unmount();
  let finish;
  invoke.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }))
    .mockRejectedValueOnce("目录已移除");
  const next = await render();
  await press(next, "打开 " + deep);
  finish({ items: [folder("1", "资料")], more:false });
  await flushPromises();
  expect(next.get("[data-entry]").text()).toContain("资料");
  expect(next.get(panel).text()).toContain("目录已移除");
});

it("下载期间也能切换收藏，迟到的下载通知不覆盖导航错误", async () => {
  const view = await render();
  await saveNested(view);
  let finish;
  invoke.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  await press(view, "下载 计划.txt");
  await press(view, "打开 " + deep);
  expect(view.get("header strong").text()).toBe(deep);
  await press(view, "上一级");
  invoke.mockRejectedValueOnce("路径不可用");
  await press(view, "打开 " + deep);
  finish("已下载");
  await flushPromises();
  expect(view.get(panel).text()).toContain("路径不可用");
});

it("键盘移除收藏时保持焦点，最后一项移除后回到网盘面板", async () => {
  const view = await render();
  await press(view, "收藏文件夹 资料");
  await press(view, "收藏文件夹 资料库");
  await click(view, heading);
  for (const path of ["/资料", "/资料库"]) {
    const remove = view.get('[aria-label="取消收藏 ' + path + '"]');
    remove.element.focus();
    await remove.trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(path === "/资料" ?
      view.get('[aria-label="打开 /资料库"]').element : view.get(heading).element);
  }
});

it("忽略错误存储路径，按原样保留合法路径的空格和特殊字符", async () => {
  const path = "/100% #1/ A&B ";
  localStorage.setItem("autobackup.drive.favorites", JSON.stringify([
    null, {}, "/", "", "a", "/a/", "//x", "/./a", "/x/..", "/a\\b", "/a\nb", path, path,
  ]));
  const view = await render();
  expect(view.findAll(favorites + " li")).toHaveLength(1);
  await press(view, "打开 " + path);
  expect(invoke).toHaveBeenLastCalledWith("drive_list", { directory:path, offset:0 });
});
