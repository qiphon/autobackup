import { nextTick, ref } from "vue";
import { currentPlayer, exitTvFullscreen, fullscreenKey, mediaCommand, mediaKeys, photoKey } from "./tvMedia";

export const television = ref(false);

const controls = "video[controls], audio[controls], button, a[href], input, textarea, select, summary, [tabindex], [contenteditable=true]";

function visible(el: HTMLElement) {
  if ((el.tabIndex < 0 && !el.matches("summary:not([tabindex])")) || el.matches(":disabled") ||
      el.closest('[inert],[hidden],[aria-hidden=true],[aria-disabled=true]')) return false;
  const box = el.getBoundingClientRect();
  return box.width > 1 && box.height > 1 && getComputedStyle(el).visibility === "visible";
}

function moveTo(el: HTMLElement) {
  el.focus({ preventScroll: true });
  el.scrollIntoView?.({ block: "nearest", inline: "nearest" });
}

function editing(el: HTMLElement, key: string) {
  if (el.isContentEditable) return true;
  if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) || el.readOnly) return false;
  if (el.selectionStart === null || el.selectionEnd === null) return false;
  const { selectionStart: start, selectionEnd: end, value } = el;
  if (start !== end) return key === "ArrowLeft" || key === "ArrowRight" || el instanceof HTMLTextAreaElement;
  if (key === "ArrowLeft") return start > 0;
  if (key === "ArrowRight") return end < value.length;
  if (el instanceof HTMLTextAreaElement) {
    return key === "ArrowUp" ? value.slice(0, start).includes("\n") : value.slice(end).includes("\n");
  }
  return false;
}

const androidKeys: Record<number, string> = {
  4: "GoBack", 19: "ArrowUp", 20: "ArrowDown", 21: "ArrowLeft", 22: "ArrowRight", 23: "DPadCenter",
  66: "Enter", 82: "Menu", 85: "MediaPlayPause", 89: "MediaRewind", 90: "MediaFastForward",
  126: "MediaPlay", 127: "MediaPause", 176: "Settings"
};
export function tvKeyName(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return "";
  return event.key && event.key !== "Unidentified" ? event.key : androidKeys[event.keyCode] ?? "";
}
function changed(el: HTMLElement) {
  el.dispatchEvent(new Event("input", {bubbles:true}));
  el.dispatchEvent(new Event("change", {bubbles:true}));
}

// Native pickers may require a touch gesture. Keep the displayed value in
// sync with the remote and defer changes to the form until OK is pressed.
let choosing: {select: HTMLSelectElement; original: number; hint: HTMLElement} | undefined;
function finishChoice(commit = false) {
  if (!choosing) return false;
  const {select, original, hint} = choosing;
  choosing = undefined;
  select.removeEventListener("blur", cancelChoice);
  select.removeAttribute("data-tv-choosing");
  hint.remove();
  if (!commit) select.selectedIndex = original;
  else if (select.selectedIndex !== original) changed(select);
  return true;
}
function cancelChoice() { return finishChoice(); }
function beginChoice(select: HTMLSelectElement) {
  const hint = document.createElement("div");
  hint.className = "tv-choice-hint";
  hint.setAttribute("role", "status");
  hint.textContent = "方向键切换 · 确定保存 · 返回取消";
  (select.closest("dialog") ?? document.body).append(hint);
  choosing = {select, original:select.selectedIndex, hint};
  select.setAttribute("data-tv-choosing", "");
  select.addEventListener("blur", cancelChoice);
}
function choose(select: HTMLSelectElement, direction: number) {
  for (let i = select.selectedIndex + direction; i >= 0 && i < select.options.length; i += direction) {
    if (!select.options[i].closest("[disabled],[hidden]")) {
      select.selectedIndex = i;
      return;
    }
  }
}

function scrollText(el: HTMLElement, horizontal: boolean, direction: number) {
  const axis = horizontal ? "scrollLeft" : "scrollTop";
  const size = horizontal ? el.clientWidth : el.clientHeight;
  const limit = (horizontal ? el.scrollWidth : el.scrollHeight) - size;
  const next = Math.max(0, Math.min(limit, el[axis] + direction * size * 0.75));
  if (Math.abs(next - el[axis]) < 1) return false;
  el[axis] = next;
  return true;
}

function modalRoot() {
  const dialogs = Array.from(document.querySelectorAll('dialog[open], [role=dialog][aria-modal=true]'));
  return dialogs.reverse().find(el => !el.closest('[hidden],[inert],[aria-hidden=true]') &&
    getComputedStyle(el).display !== "none");
}

function interceptBack(event: Event) {
  if (event.defaultPrevented || !(cancelChoice() || exitTvFullscreen())) return;
  event.preventDefault();
  event.stopImmediatePropagation();
}

// Consume these before a preview's Escape / arrow handlers see the event.
function interceptKey(event: KeyboardEvent) {
  const key = tvKeyName(event);
  if (!key) return;
  if (fullscreenKey(key, event.repeat)) {
    event.preventDefault();
    event.stopImmediatePropagation();
  } else if (["Escape", "Back", "GoBack", "BrowserBack"].includes(key)) interceptBack(event);
}

export function navigateTv(event: KeyboardEvent) {
  const key = tvKeyName(event);
  if (!key || document.fullscreenElement) return;
  const modal = modalRoot();
  const root = modal ?? document.querySelector(".app-shell");
  if (!root) return;
  const active = document.activeElement;
  if (choosing && active !== choosing.select) cancelChoice();
  if (["Menu","ContextMenu","Settings"].includes(key)) {
    event.preventDefault();
    if (!event.repeat && !modal && !choosing) {
      window.dispatchEvent(new Event("autobackup-menu"));
      void nextTick(() => {
        const current = document.querySelector<HTMLElement>('.app-navigation [aria-current=page]');
        if (television.value && current && !modalRoot() && visible(current)) moveTo(current);
      });
    }
    return;
  }
  if (root.contains(active) && photoKey(active, key, event.repeat)) {
    event.preventDefault();
    return;
  }
  const action = mediaKeys[key];
  if (action) {
    const target = currentPlayer(root);
    if (target) {
      event.preventDefault();
      if (!event.repeat || action === "forward" || action === "rewind") mediaCommand(target, action);
    }
    return;
  }
  const ok = ["Enter","DPadCenter","Select"].includes(key);
  if (!ok && !["ArrowUp","ArrowDown","ArrowLeft","ArrowRight"].includes(key)) return;
  const horizontal = key === "ArrowLeft" || key === "ArrowRight";
  const direction = key === "ArrowLeft" || key === "ArrowUp" ? -1 : 1;
  if (choosing) {
    event.preventDefault();
    if (!ok) choose(choosing.select, direction);
    else if (!event.repeat) finishChoice(true);
    return;
  }
  // Text scrolling, caret motion and activation do not require a layout pass
  // over every row of the cloud drive or the chat history.
  if (active instanceof HTMLElement && root.contains(active)) {
    if (ok && active.matches(controls) && visible(active)) {
      if (active.matches('button,summary,a[href],input[type=checkbox],input[type=radio],input[type=file],select,audio,video')) {
        event.preventDefault();
        if (event.repeat) return;
        if (active instanceof HTMLSelectElement) beginChoice(active);
        else if (active instanceof HTMLMediaElement) mediaCommand(active, "toggle");
        else active.click();
      }
      return;
    }
    if (!ok) {
      if (editing(active, key)) return;
      if (active instanceof HTMLInputElement && active.type === "range" && horizontal) {
        event.preventDefault();
        const previous = active.value;
        if (direction === 1) active.stepUp(); else active.stepDown();
        if (active.value !== previous) changed(active);
        return;
      }
      if (active.matches("pre, [data-tv-scroll]") && scrollText(active, horizontal, direction)) {
        event.preventDefault();
        return;
      }
    }
  }
  const items = Array.from(root.querySelectorAll<HTMLElement>(controls)).filter(visible);
  if (!items.length) return;
  // A sticky rail scrolls independently. Vertical moves in the main column
  // must not land on its buttons, even when the next field is a screen away.
  const rail = window.innerWidth > 760 ? root.querySelector("[data-tv-rail]") : null;
  const onRail = rail?.contains(active);
  const besideRail = rail?.parentElement?.contains(active) && !onRail;
  const location = rail?.querySelector<HTMLElement>('[aria-current=location]');
  if (onRail && active instanceof HTMLElement && key === "ArrowRight") {
    event.preventDefault();
    if (!event.repeat) active.click();
    return;
  }
  if (!(active instanceof HTMLElement) || !items.includes(active)) {
    event.preventDefault();
    const section = active?.closest("[data-lan-section]");
    if (section && root.contains(section)) {
      if (key === "ArrowLeft" && location && items.includes(location)) return moveTo(location);
      const first = items.find(el => section.contains(el));
      if (first) return moveTo(first);
      const next = items.find(el => section.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING);
      if (next) return moveTo(next);
    }
    moveTo(items.find(el => el.matches('[aria-current=page]')) ?? items[0]);
    return;
  }
  event.preventDefault();
  const log = active.closest('[role=log]');
  if (log && !horizontal) {
    const buttons = items.filter(el => log.contains(el));
    const sibling = buttons[buttons.indexOf(active) + direction];
    if (sibling) { moveTo(sibling); return; }
  }
  const from = (log ?? active).getBoundingClientRect();
  let best: HTMLElement | undefined;
  let score = Infinity;
  for (const el of items) {
    if (el === active || (besideRail && rail?.contains(el))) continue;
    if (onRail && rail?.parentElement?.contains(el) && !rail.contains(el)) continue;
    const otherLog = el.closest('[role=log]');
    // Enter history at the latest message. Within it, step through messages in order.
    if (otherLog && (otherLog === log || el !== otherLog.querySelector(".bubble:last-child button"))) continue;
    const to = (otherLog ?? el).getBoundingClientRect();
    const gapX = Math.max(from.left - to.right, to.left - from.right, 0);
    const gapY = Math.max(from.top - to.bottom, to.top - from.bottom, 0);
    const dx = (to.left + to.right - from.left - from.right) / 2;
    const dy = (to.top + to.bottom - from.top - from.bottom) / 2;
    if (direction * (horizontal ? dx : dy) <= 0) continue;
    if (horizontal ? gapY > 0 : gapY === 0 && Math.abs(dy) < (from.height + to.height) / 2) continue;
    const cost = horizontal ? gapX + Math.abs(dy) : gapY + Math.min(gapX, 80) * 0.4 + Math.abs(dx) * 0.01;
    if (cost < score) { score = cost; best = el; }
  }
  if (best) moveTo(best);
  else if (besideRail && key === "ArrowLeft" && location && items.includes(location)) moveTo(location);
  else if (!horizontal) {
    const viewport = modal ?? document.scrollingElement;
    if (viewport instanceof HTMLElement) scrollText(viewport, false, direction);
  }
}

export function enableTvNavigation() {
  television.value = true;
  document.documentElement.classList.add("tv");
  window.addEventListener("keydown", interceptKey, true);
  window.addEventListener("keydown", navigateTv);
  window.addEventListener("autobackup-back", interceptBack, true);
  if (document.activeElement === document.body) {
    const current = document.querySelector<HTMLElement>('.app-navigation [aria-current=page]');
    if (current && visible(current)) moveTo(current);
  }
}

export function disableTvNavigation() {
  if (!television.value) return;
  cancelChoice();
  if (document.documentElement.classList.contains("tv-expanded")) exitTvFullscreen();
  window.removeEventListener("keydown", interceptKey, true);
  window.removeEventListener("keydown", navigateTv);
  window.removeEventListener("autobackup-back", interceptBack, true);
  document.documentElement.classList.remove("tv");
  television.value = false;
}
