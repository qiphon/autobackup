// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import ScreenCast from "../src/ScreenCast.vue";
import { invoke } from "../src/diagnostics";

vi.mock("../src/diagnostics", () => ({ invoke: vi.fn() }));
const peers = [{ name: "Mac", link: "a" }, { name: "PC", link: "b" }];
afterEach(() => {
  vi.useRealTimers();
  invoke.mockReset();
});

it("opens a viewer with the watched devices and leaves inline viewing active", async () => {
  invoke.mockResolvedValueOnce("macos").mockResolvedValue("frame");
  const wrapper = mount(ScreenCast, { props: { peers } });
  await flushPromises();
  await wrapper.find("[aria-pressed]").trigger("click");
  await wrapper.get("h3 button").trigger("click");
  expect(invoke).toHaveBeenCalledWith("open_cast_window", { links: ["a"] });
  expect(wrapper.findAll("img")).toHaveLength(1);
  wrapper.unmount();
});

it.each(["android", "ios"])("hides the desktop action on %s", async platform => {
  invoke.mockResolvedValue(platform);
  const wrapper = mount(ScreenCast, { props: { peers } });
  await flushPromises();
  expect(wrapper.find("h3 button").exists()).toBe(false);
  wrapper.unmount();
});

it("keeps multiple views, removes disconnected devices and stops polling on close", async () => {
  vi.useFakeTimers();
  let snapshot = [peers, ["a", "b"]];
  invoke.mockImplementation(async command => command === "cast_window_peers" ? snapshot : "frame");
  const wrapper = mount(ScreenCast, { props: { peers: [], standalone: true } });
  await flushPromises();
  expect(wrapper.findAll("img")).toHaveLength(2);
  expect(wrapper.text()).toBe("");
  expect(wrapper.find("button, h3, figcaption, .controls, .casting").exists()).toBe(false);
  expect(wrapper.get(".viewer").element.children).toHaveLength(2);
  snapshot = [[peers[1]], []];
  await vi.advanceTimersByTimeAsync(1000);
  expect(wrapper.get("img").attributes("alt")).toBe("PC 的屏幕");
  expect(wrapper.findAll("img")).toHaveLength(1);
  wrapper.unmount();
  expect(invoke).not.toHaveBeenCalledWith("screen_stop");
  invoke.mockClear();
  await vi.advanceTimersByTimeAsync(2000);
  expect(invoke).not.toHaveBeenCalled();
});

it("opens the sole peer directly without requiring controls in the viewer", async () => {
  invoke.mockResolvedValueOnce("macos");
  const wrapper = mount(ScreenCast, { props: { peers: [peers[0]] } });
  await flushPromises();
  await wrapper.get("h3 button").trigger("click");
  expect(invoke).toHaveBeenCalledWith("open_cast_window", { links: ["a"] });
  wrapper.unmount();
});

it("renders no labels or placeholders while waiting for frames", async () => {
  invoke.mockResolvedValueOnce([peers, ["a"]]).mockResolvedValue("");
  const wrapper = mount(ScreenCast, { props: { peers: [], standalone: true } });
  await flushPromises();
  expect(wrapper.get(".viewer").element.childElementCount).toBe(0);
  expect(wrapper.text()).toBe("");
  wrapper.unmount();
});
