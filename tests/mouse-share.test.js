// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import MouseShare from "../src/MouseShare.vue";
import { invoke } from "../src/diagnostics";
vi.mock("../src/diagnostics", () => ({ invoke: vi.fn() }));
const peers = [{ name: "Mac", link: "paired" }];
let wrapper;
afterEach(() => {
  wrapper?.unmount();
  vi.useRealTimers();
  invoke.mockReset();
});

it.each(["left","right"])("crosses the %s edge, preserves clicks, returns and stops on Escape", async side => {
  vi.useFakeTimers();
  const sign = side === "left" ? -1 : 1;
  const edge = sign < 0 ? 0 : 999;
  const positions = [[500,400],[edge,400],[0,0],[sign * 20,0],[0,0],[-sign * 100,0]];
  const packets = [];
  invoke.mockImplementation(async (cmd, args) => {
    if (cmd === "screen_platform") return "macos";
    if (cmd === "mouse_position") return [...positions.shift(),1000,800];
    if (cmd === "mouse_send") {
      if (args.packet) packets.push(args.packet);
      return "challenge";
    }
  });
  wrapper = mount(MouseShare, {props:{peers}});
  await flushPromises();
  await wrapper.get("select[aria-label]").setValue(side);
  await wrapper.get(".row button").trigger("click");
  await vi.advanceTimersByTimeAsync(35);
  const capture = wrapper.get(".capture");
  await capture.trigger("mousedown",{buttons:1});
  await capture.trigger("mouseup",{buttons:0});
  await capture.trigger("wheel",{deltaY:90});
  await vi.advanceTimersByTimeAsync(36);
  expect(packets.map(p=>p.buttons)).toEqual([1,0,0]);
  expect(packets[0].wheel).toBe(1);
  expect(packets[2].x).toBe(sign < 0 ? 65535 : 0);
  expect(wrapper.find(".capture").exists()).toBe(false);
  window.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape"}));
  await flushPromises();
  expect(wrapper.find(".row").exists()).toBe(true);
});

it("requires explicit permission and revokes on disconnect", async () => {
  invoke.mockResolvedValueOnce("windows").mockResolvedValue(true);
  wrapper = mount(MouseShare,{props:{peers}});
  await flushPromises();
  expect(invoke).toHaveBeenCalledTimes(1);
  await wrapper.get("button").trigger("click");
  expect(invoke).toHaveBeenCalledWith("mouse_allow",{link:"paired"});
  await wrapper.setProps({peers:[]});
  expect(invoke).toHaveBeenCalledWith("mouse_lease",{stop:true});
});

it("does not present desktop controls on Android", async () => {
  invoke.mockResolvedValue("android");
  wrapper = mount(MouseShare,{props:{peers}});
  await flushPromises();
  expect(wrapper.find("button").exists()).toBe(false);
});
