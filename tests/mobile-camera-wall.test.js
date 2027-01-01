// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import CameraWall from "../src/CameraWall.vue";
import { cameraView, listView } from "../src/cameraMemory";
import { disableTvNavigation, enableTvNavigation } from "../src/tvNavigation";

vi.mock("@tauri-apps/api/core", () => ({invoke: vi.fn()}));
let view;
const dialog = "dialog[data-camera-wall][open]";
const feeds = () => view.get(dialog).findAll("[data-camera]").filter(tile => tile.isVisible());
const back = () => !window.dispatchEvent(new Event("autobackup-back", {cancelable:true}));
const calls = name => invoke.mock.calls.filter(([command]) => command === name);

async function mountWall(count, saved = listView(), android = true) {
  const streams = Array.from({length:count}, (_,n) => {
    const host = "192.168.1." + (n + 20);
    return {name:"前门" + (n + 1), host, address:"rtsp://" + host + "/stream"};
  });
  const frames = new Set();
  invoke.mockImplementation(async (cmd, args) => {
    if (cmd === "camera_open") return args.address;
    if (cmd === "camera_frame") {
      if (frames.has(args.id)) return new Promise(() => {});
      frames.add(args.id);
      return new Uint8Array([4,0,0,0,0,0,0,0,0,97,118,99,49,65]).buffer;
    }
  });
  vi.spyOn(HTMLCanvasElement.prototype,"getContext").mockReturnValue({drawImage:vi.fn()});
  vi.stubGlobal("VideoDecoder", class {
    constructor({output}) { this.render = output; }
    configure() {}
    decode() { this.render({displayWidth:64,displayHeight:48,close() {}}); }
    close() {}
  });
  vi.stubGlobal("EncodedVideoChunk", class {});
  view = mount(CameraWall, {attachTo:document.body, props:{
    streams, android, view:cameraView(saved, streams),
    onChange:next => view.setProps({view:cameraView(next, streams)}),
  }});
  await flushPromises();
}

afterEach(() => {
  view?.unmount();
  view = undefined;
  disableTvNavigation();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  invoke.mockReset();
});

it.each([2,3,4])("opens a compact grid for %i Android feeds and returns to the same players", async count => {
  await mountWall(count);
  const originals = view.findAll("canvas").map(item => item.element);
  expect(view.get("[data-layout=nine]").text()).toContain("宫格播放");
  await view.get("[data-layout=nine]").trigger("click");
  await flushPromises();
  expect(view.get(dialog).get(".automaticGrid").attributes("data-count")).toBe(String(count));
  expect(view.get(dialog).get("[aria-pressed=true]").text()).toContain("宫格播放");
  expect(feeds()).toHaveLength(count);
  expect(view.props("view").layout).toBe("nine");
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.find(dialog).exists()).toBe(false);
  originals.forEach((canvas,i) => expect(view.findAll("canvas")[i].element).toBe(canvas));
  expect(calls("camera_open")).toHaveLength(count);
  expect(calls("camera_stop")).toHaveLength(0);
});

it("opens Android Play All in a paged grid and restores the selected page and main feed", async () => {
  await mountWall(11);
  view.vm.openGrid();
  await flushPromises();
  expect(feeds()).toHaveLength(9);
  expect(view.get(dialog).get("[aria-pressed=true]").text()).toContain("九宫格");
  await view.get(dialog).findAll("button").find(b => b.text().includes("下一页")).trigger("click");
  await flushPromises();
  expect(feeds()).toHaveLength(2);
  expect(view.get(dialog).get(".automaticGrid").attributes("data-count")).toBe("2");
  await view.get("[data-layout=featured]").trigger("click");
  await flushPromises();
  await feeds()[1].get("button").trigger("click");
  await flushPromises();
  const saved = view.props("view");
  expect(saved).toMatchObject({layout:"featured",page:1});
  expect(saved.featured[1]).toBe(view.props("streams")[10].address);
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.vm.restore()).toBe(true);
  await flushPromises();
  expect(view.get(dialog).get("[data-main]").text()).toContain("前门11");
  expect(calls("camera_open")).toHaveLength(11);
  expect(calls("camera_stop")).toHaveLength(0);
});

it.each(["touch", "system", "cancel"])("returns from a single Android feed to the grid on %s", async via => {
  await mountWall(6);
  await view.get("[data-layout=nine]").trigger("click");
  await flushPromises();
  await feeds()[2].get("button").trigger("click");
  const expanded = view.get("canvas[data-tv-fullscreen]");
  if (via === "touch") await expanded.trigger("click");
  if (via === "system") expect(back()).toBe(true);
  if (via === "cancel") await view.get(dialog).trigger("cancel");
  await flushPromises();
  expect(view.find("[data-tv-fullscreen]").exists()).toBe(false);
  expect(feeds()).toHaveLength(6);
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.find(dialog).exists()).toBe(false);
  expect(back()).toBe(false);
});

it("keeps desktop, Android single feed, and TV Play All unchanged", async () => {
  await mountWall(1);
  view.vm.openGrid();
  expect(view.find("[data-layout]").exists()).toBe(false);
  expect(view.find(dialog).exists()).toBe(false);
  await view.setProps({android:false,streams:[...view.props("streams"), {host:"192.168.1.22",name:"后门",address:"rtsp://192.168.1.22/live"}]});
  view.vm.openGrid();
  await flushPromises();
  expect(view.find("[data-layout]").exists()).toBe(false);
  expect(view.find(dialog).exists()).toBe(false);
  enableTvNavigation();
  await view.setProps({android:true});
  view.vm.openGrid();
  await flushPromises();
  expect(view.get("[data-layout=nine]").text()).toBe("九宫格");
  expect(view.find(dialog).exists()).toBe(false);
});
