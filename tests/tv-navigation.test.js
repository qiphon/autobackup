// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { navigateTv } from "../src/tvNavigation";

function place(el, left, top, width = 90) {
  el.getBoundingClientRect = () => new DOMRect(left,top,width,40);
  el.scrollIntoView = vi.fn();
  return el;
}
function press(key, extra = {}) {
  const event = new KeyboardEvent("keydown", { key, cancelable:true, ...extra });
  navigateTv(event);
  return event.defaultPrevented;
}
afterEach(() => {
  document.body.replaceChildren();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("navigates visible TV controls in four directions and confines focus to dialogs", () => {
  document.body.innerHTML = `<div class="app-shell"><button aria-current="page">备份</button>
    <button disabled>忙碌</button><button hidden>隐藏</button><button>局域网</button><button>配对</button>
    <dialog><button>取消</button><button>确定</button></dialog></div>`;
  const [home,,,lan,pair,cancel,ok] = Array.from(document.querySelectorAll("button"),
    (el,i) => place(el, i===4 ? 300 : i*100, i===4 ? 100 : 0));
  press("ArrowDown"); expect(document.activeElement).toBe(home);
  press("ArrowRight"); expect(document.activeElement).toBe(lan);
  press("ArrowDown"); expect(document.activeElement).toBe(pair);
  press("ArrowUp"); expect(document.activeElement).toBe(lan);
  press("ArrowLeft"); expect(document.activeElement).toBe(home);
  document.querySelector("dialog").open = true;
  press("ArrowDown"); expect(document.activeElement).toBe(cancel);
  press("ArrowRight"); expect(document.activeElement).toBe(ok);
  press("ArrowDown"); expect(document.activeElement).toBe(ok);
});

it("keeps caret navigation inside text and permits leaving at its edge", () => {
  document.body.innerHTML = '<div class="app-shell"><input value="ab"><button>发送</button></div>';
  const input = place(document.querySelector("input"),0,0);
  const send = place(document.querySelector("button"),100,0);
  input.focus();
  input.setSelectionRange(1,1);
  expect(press("ArrowRight")).toBe(false);
  input.setSelectionRange(2,2);
  expect(press("ArrowRight",{ctrlKey:true})).toBe(false);
  press("ArrowRight"); expect(document.activeElement).toBe(send);
});

it("handles remote key codes and sends a single OK to the focused button", () => {
  document.body.innerHTML = '<div class="app-shell"><button>1</button><button>2</button></div>';
  const [a,b] = Array.from(document.querySelectorAll("button"),(el,i) => place(el, i*100, 0));
  a.focus();
  b.onclick = vi.fn();
  press("Unidentified", {keyCode:22});
  expect(document.activeElement).toBe(b);
  press("Unidentified", {keyCode:23});
  press("Unidentified", {keyCode:23, repeat:true});
  expect(b.onclick).toHaveBeenCalledOnce();
});
