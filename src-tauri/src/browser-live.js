// Started only by the Android TV browser after committing the top-level page.
// A saved value is a short channel label, never a URL, selector or script.
(saved => {
  const home = () => window === window.top &&
    ["https://www.yangshipin.cn", "https://yangshipin.cn"].includes(location.origin) &&
    /^\/tv\/home\/?$/.test(location.pathname);
  const player = window.__autoBackupVideo;
  if (!home() || !player || window.__autoBackupLive) return;

  const visible = el => !el.closest('[hidden],[inert],[aria-hidden=true],[aria-disabled=true],:disabled') &&
    el.getClientRects().length && getComputedStyle(el).visibility === "visible";
  const blocked = () => document.hidden || Array.from(document.querySelectorAll(
    'dialog[open],[role=dialog][aria-modal=true],[role=alertdialog]'
  )).some(visible);

  function label(input) {
    const text = (input || "").trim().toUpperCase();
    const match = text.match(/^CCTV[ -]?(1[0-7]|[1-9])(K|\+)?(?=$|[\s\u4e00-\u9fff-])/);
    if (match) return "CCTV" + match[1] + (match[2] || "");
    return /^[\u4e00-\u9fff]{2,8}卫视$/.test(text) ? text : "";
  }
  function station(el) {
    if (!(el instanceof HTMLElement) || el.closest('form,[download],[target]') || !visible(el)) return false;
    const link = el.closest('a[href]');
    if (!link) return true;
    try {
      const url = new URL(link.href);
      return url.origin === location.origin && /^\/tv\/home\/?$/.test(url.pathname) &&
        (/^[0-9]{1,20}$/.test(url.searchParams.get("pid")) || link.getAttribute("href").startsWith("#"));
    } catch { return false; }
  }
  function channels() {
    const result = new Map();
    if (!home()) return result;
    // Only known TV channel controls, not arbitrary links, ads or programme cards.
    const nodes = document.querySelectorAll(
      '[data-channel-id],[data-channel],[data-pid],[class*="channel-item" i],[class*="channel_item" i],' +
      '[class*="channelItem" i],[class*="tv-item" i],[class*="tv_item" i],[class*="tvItem" i],' +
      '[class*="tvList" i] li,[class*="tv-list" i] li,[class*="channel" i] li,[class*="channel" i] [role=tab],' +
      '[class*="channel" i] a,[class*="channel" i] button,[class*="channel" i] [class*="name" i],' +
      '[class*="channel" i] img[alt],a[href*="/tv/home?"]'
    );
    for (const el of Array.from(nodes).slice(0, 300)) {
      if (!station(el)) continue;
      const value = label(el.dataset.channel) || label(el.getAttribute("aria-label")) ||
        label(el.getAttribute("title")) || label(el.getAttribute("alt")) || label(el.textContent);
      if (value && !result.has(value)) result.set(value, el);
    }
    return result;
  }
  function active(list) {
    for (const [id,el] of list) {
      if (el.closest('.active,.selected,.current,[aria-selected=true],[aria-current=true],[aria-pressed=true]')) return id;
    }
    return "";
  }

  let selected = "";
  let wanted = /[?&](pid|cid|channel|channelId)=/i.test(location.search) ? "" : label(saved);
  let auto = true;
  let previousPlayer;
  let timer;
  let ticks = 0;
  let tries = 0;
  let stopped = false;

  function leave() {
    auto = false;
    previousPlayer = undefined;
    clearTimeout(timer);
  }
  function close() {
    leave();
    stopped = true;
    document.removeEventListener("click", clicked, true);
    document.removeEventListener("playing", playing, true);
    window.removeEventListener("pagehide",close);
    delete window.__autoBackupLive;
  }
  function select(id) {
    wanted = "";
    selected = id;
    player.newChannel(player.current());
  }
  function clicked(event) {
    if (!home()) return;
    for (const [id,el] of channels()) {
      if (el.contains(event.target)) {
        select(id);
        return;
      }
    }
  }
  function step(direction) {
    if (!home() || blocked()) return false;
    const list = channels();
    if (list.size < 2) return "channels";
    const ids = Array.from(list.keys());
    const current = ids.indexOf(selected || active(list));
    const id = ids[(Math.max(0,current) + direction + ids.length) % ids.length];
    const resume = player.isFullscreen();
    select(id);
    if (resume) {
      previousPlayer = player.current();
      auto = true;
      ticks = 0;
      tries = 0;
      clearTimeout(timer);
      timer = setTimeout(start, 500);
    }
    list.get(id).click();
    return true;
  }
  function playing(event) {
    if (!auto || wanted || !home() || blocked()) return;
    const video = player.current();
    if (!video || video !== event.target || video.paused || video.ended) return;
    // A channel click can replace the element in the same task. Give the old
    // fullscreen observer time to restore layout before focusing the new one.
    if (!player.isFullscreen() && player.enter() && video !== previousPlayer) leave();
  }
  function start() {
    if (!auto || stopped) return;
    if (!home()) return close();
    if (++ticks > 32) return leave();
    timer = setTimeout(start, 500);
    if (blocked()) return;
    if (wanted) {
      const list = channels();
      if (list.has(wanted)) {
        const id = wanted;
        wanted = "";
        if (id !== active(list)) {
          previousPlayer = player.current();
          select(id);
          list.get(id).click();
          return;
        }
      } else if (ticks < 24) return;
      else wanted = "";
    }
    const video = player.current();
    if (!video || video.ended) return;
    if (!video.paused) {
      // A station can keep the old player running for several seconds
      // while its replacement buffers. Back/pause cancel this bounded wait.
      if (player.isFullscreen()) {
        if (video !== previousPlayer) leave();
        return;
      }
      return playing({target:video});
    }
    // Do not keep restarting a paused stream after the viewer takes control.
    if (tries >= 4 || ticks % 2 === 0) return;
    tries++;
    try {
      video.muted = false;
      video.defaultMuted = false;
      video.volume = 1;
      video.play()?.catch(() => {});
    } catch { /* Some providers expose the player before media is attached. */ }
  }
  window.__autoBackupLive = {
    step, leave,
    channel: () => home() && !wanted ? selected || active(channels()) : "",
    controls: () => new Set(channels().values())
  };
  window.addEventListener("pagehide",close);
  document.addEventListener("click",clicked,true);
  document.addEventListener("playing",playing,true);
  start();
})
