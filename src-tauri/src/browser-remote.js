(key => {
  // Return false for native scrolling, text editing and unsupported media controls.
  const video = window.__autoBackupVideo;
  const live = window.__autoBackupLive;
  const fullscreen = document.fullscreenElement || video?.isFullscreen();
  if (key.startsWith("Media")) return video?.media?.(key) || false;
  if (key === "ChannelUp" || key === "ChannelDown") return live?.step(key === "ChannelUp" ? 1 : -1) || false;
  if (fullscreen) {
    if (key === "ArrowUp" || key === "ArrowDown") return live?.step(key === "ArrowDown" ? 1 : -1) || false;
    if (key === "Enter") return video?.media?.("MediaPlayPause") || false;
    return false;
  }

  function visible(el) {
    if (!(el instanceof el.ownerDocument.defaultView.HTMLElement) || el.matches(":disabled,input[type=hidden]") ||
        el.closest('[inert],[hidden],[aria-hidden=true],[aria-disabled=true]')) return false;
    const style = el.ownerDocument.defaultView.getComputedStyle(el);
    if (style.visibility !== "visible" || style.opacity === "0" || style.display === "none") return false;
    return Array.from(el.getClientRects()).some(rect => rect.width > 0 && rect.height > 0);
  }

  const items = [];
  let active = document.activeElement;
  let modal = false;
  const controls = "a[href],button,input,textarea,select,summary,[tabindex],[contenteditable],audio[controls],video[controls],[role=button],[role=tab],[role=link],[role=menuitem],[role=option],[onclick]";
  // Translate frame-local positions to the page's coordinates. Never ask a
  // cross-origin frame to expose its document or dispatch a synthetic key.
  function collect(doc, left, top, depth) {
    const dialogs = doc.querySelectorAll("dialog[open], [role=dialog][aria-modal=true]");
    const root = Array.from(dialogs).reverse().find(visible) || doc;
    if (root !== doc) modal = true;
    const channels = doc === document ? live?.controls() : null;
    const candidates = root.querySelectorAll(controls + ",iframe,div,li,span");
    let extra = 0;
    for (const el of candidates) {
      if (items.length >= 1024) break;
      if (el.matches("iframe")) {
        if (depth < 4 && el.contentDocument?.defaultView && visible(el)) {
          if (active === el) active = el.contentDocument.activeElement;
          const rect = el.getBoundingClientRect();
          collect(el.contentDocument, left + rect.left, top + rect.top, depth+1);
        }
        continue;
      }
      // SPA buttons may use delegated handlers instead of inline onclick.
      // Limit style checks on long pages and avoid focus stops inside a button.
      if (!el.matches(controls) && !channels?.has(el)) {
        if (++extra > 512 || el.parentElement?.closest(controls) ||
            doc.defaultView.getComputedStyle(el).cursor !== "pointer" ||
            el.parentElement && doc.defaultView.getComputedStyle(el.parentElement).cursor === "pointer") continue;
      }
      if (el.tabIndex < 0 && el.hasAttribute("tabindex") && el !== active || !visible(el)) continue;
      items.push({ el, left, top });
    }
  }
  collect(document,0,0,0);
  const towardMenu = key === "ArrowRight" && !modal;
  if (!items.length) return towardMenu ? "menu" : false;
  const order = item => item.el.tabIndex > 0 ? item.el.tabIndex : Infinity;
  items.sort((a,b) => order(a) - order(b));
  const index = items.findIndex(item => item.el === active);
  if (index >= 0) {
    if (active.isContentEditable) return false;
    if (key === "Enter") {
      if (active.matches("input,select,textarea,video,audio")) return false;
      active.click();
      return true;
    }
    if (active.matches("input,textarea") && !active.readOnly) {
      const {selectionStart:start, selectionEnd:end, value} = active;
      if (key === "ArrowLeft" && (start > 0 || active.type === "range") ||
          key === "ArrowRight" && ((end !== null && end < value.length) || active.type === "range") ||
          active.matches("textarea") && (key === "ArrowUp" ? value.slice(0,start).includes("\n") :
            key === "ArrowDown" && value.slice(end).includes("\n"))) return false;
    }
  }
  const horizontal = key === "ArrowLeft" || key === "ArrowRight";
  const step = key === "ArrowLeft" || key === "ArrowUp" ? -1 : 1;
  let target;
  if (index >= 0) {
    const from = active.getBoundingClientRect();
    let best = Infinity;
    for (const {el,left,top} of items) {
      if (el === active) continue;
      const to = el.getBoundingClientRect();
      const dx = left - items[index].left + (to.left + to.right - from.left - from.right) / 2;
      const dy = top - items[index].top + (to.top + to.bottom - from.top - from.bottom) / 2;
      const distance = step * (horizontal ? dx : dy);
      if (distance <= 0) continue;
      const cross = horizontal ? Math.abs(dy) : Math.abs(dx);
      const score = distance + cross * 2;
      if (score < best) { best = score; target = el; }
    }
  }
  if (!target && towardMenu && index >= 0) return "menu";
  target = target || items[index < 0 ? (step < 0 ? items.length - 1 : 0)
    : (index + step + items.length) % items.length].el;
  if (active === target) return false;
  const temporary = target.tabIndex < 0 && !target.hasAttribute("tabindex");
  if (temporary) target.tabIndex = -1;
  target.focus({preventScroll:true});
  if (target.ownerDocument.activeElement !== target) {
    if (temporary) target.removeAttribute("tabindex");
    return false;
  }
  target.scrollIntoView({block:"nearest",inline:"nearest"});
  const style = target.style;
  const outline = style.getPropertyValue("outline");
  const priority = style.getPropertyPriority("outline");
  style.setProperty("outline", "3px solid #1685ff", "important");
  target.addEventListener("blur", () => {
    style.setProperty("outline", outline, priority);
    if (temporary) target.removeAttribute("tabindex");
  }, {once:true});
  return true;
})
