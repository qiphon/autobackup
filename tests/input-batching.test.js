import { afterEach, expect, it, vi } from "vitest";
import { invoke } from "../src/diagnostics";
import { inputChannel } from "../src/inputChannel";
import { trackpad } from "../src/trackpad";

vi.mock("../src/diagnostics", () => ({ invoke: vi.fn() }));
afterEach(() => vi.resetAllMocks());

it("同次触控板点击的按下和抬起合并为一包，实际拖动仍按时间分开发送", async () => {
  const channel = inputChannel("peer", vi.fn());
  try {
    const pad = trackpad(channel.send, () => 1, () => false, () => true);
    pad.click(0);
    await Promise.resolve();
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("input_send", { link: "peer", events: [
      { type: "button", button: 0, down: true },
      { type: "button", button: 0, down: false },
    ] });
    const edge = down => ({ type: "button", button: 0, down });
    channel.send(edge(true));
    await Promise.resolve();
    pad.move(5, 8);
    channel.send(edge(false));
    await Promise.resolve();
    expect(invoke.mock.calls.slice(1).map(([, args]) => args.events)).toEqual([
      [edge(true)],
      [{ type: "move", dx: 5, dy: 8 }, edge(false)],
    ]);
  } finally {
    channel.stop();
  }
});

it("离开控制区会在发送前丢弃刚缓存的按键并及时释放", async () => {
  const channel = inputChannel("peer", vi.fn());
  channel.send({ type: "key", code: "KeyX", down: true, swap: false });
  channel.stop();
  await Promise.resolve();
  expect(invoke.mock.calls).toEqual([["input_send", { link: "peer", events: [{ type: "reset" }] }]]);
});
