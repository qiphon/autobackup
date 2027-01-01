// Started only by the Android TV browser after committing the top-level page.
// A saved value is a short channel label, never a URL, selector or script.
((saved, waking = false) => {
  const home = () => window === window.top &&
    ["https://www.yangshipin.cn", "https://yangshipin.cn"].includes(location.origin) &&
    /^\/tv\/home\/?$/.test(location.pathname);
  const player = window.__autoBackupVideo;
  if (!home() || !player) return;
  if (window.__autoBackupLive) {
    if (waking) window.__autoBackupLive.wake?.(saved);
    return;
  }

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
  const preferred = value => /[?&](pid|cid|channel|channelId)=/i.test(location.search) ? "" : label(value);
  let wanted = preferred(saved);
  let auto = true;
  let previousPlayer;
  let timer;
  let ticks = 0;
  let tries = 0;
  let stopped = false;

  let switching = false;
  let viewerPaused = false;
  let viewerExited = false;
  let recovery;

  function finish() {
    auto = false;
    previousPlayer = undefined;
    clearTimeout(timer);
  }
  function cancelRecovery() {
    clearTimeout(recovery);
  }
  // Only a viewer action opts out of future automatic playback. Completing
  // normal startup (or running out of retries) must not disable TV wake.
  function leave(paused = false) {
    if (paused) viewerPaused = true;
    else viewerExited = true;
    cancelRecovery();
    finish();
  }
  function close() {
    cancelRecovery();
    finish();
    stopped = true;
    document.removeEventListener("visibilitychange", cancelRecovery);
    document.removeEventListener("click", clicked, true);
    document.removeEventListener("playing", playing, true);
    window.removeEventListener("blur",cancelRecovery);
    window.removeEventListener("pagehide",close);
    delete window.__autoBackupLive;
  }
  function wake(saved) {
    if (stopped || !home() || blocked() || viewerPaused || viewerExited) return false;
    cancelRecovery();
    finish();
    const url = location.href;
    const current = player.current();
    const position = current?.currentTime;
    const wasPaused = current?.paused;
    wanted = selected || wanted || preferred(saved);
    auto = true;
    ticks = tries = 0;
    // A sleeping WebView can keep the old MSE source but lose its audio.
    player.newChannel(current);
    start();
    // Give delayed stations time to appear and the native browser time to
    // sample the selected channel (12.5 s) before the one allowed reload.
    recovery = setTimeout(() => {
      if (stopped || wanted || viewerPaused || viewerExited || !home() || location.href !== url || blocked()) return;
      const video = player.current();
      const stalled = video && video === current && video.currentTime === position &&
        (video.paused ? wasPaused && video.readyState < 2 && tries >= 4 : video.readyState < 3);
      if (!video || video.error || video.ended || stalled) {
        finish();
        location.reload();
      }
    }, 15000);
    return true;
  }
  function select(id) {
    wanted = "";
    selected = id;
    player.newChannel(player.current());
  }
  function switchTo(id, control) {
    select(id);
    // A delayed automatic station click is not a viewer interruption.
    switching = true;
    try { control.click(); } finally { switching = false; }
  }
  function clicked(event) {
    if (switching || !home()) return;
    for (const [id,el] of channels()) {
      if (el.contains(event.target)) {
        cancelRecovery();
        select(id);
        return;
      }
    }
  }
  function step(direction) {
    if (!home() || blocked()) return false;
    cancelRecovery();
    const list = channels();
    if (list.size < 2) return "channels";
    const ids = Array.from(list.keys());
    const current = ids.indexOf(selected || active(list));
    const id = ids[(Math.max(0,current) + direction + ids.length) % ids.length];
    const resume = player.isFullscreen();
    if (resume) {
      previousPlayer = player.current();
      auto = true;
      ticks = 0;
      tries = 0;
      clearTimeout(timer);
      timer = setTimeout(start, 500);
    }
    switchTo(id, list.get(id));
    return true;
  }
  function playing(event) {
    if (!home() || blocked()) return;
    const video = player.current();
    if (!video || video !== event.target || video.paused || video.ended) return;
    viewerPaused = false;
    if (!auto || wanted) return;
    // A channel click can replace the element in the same task. Give the old
    // fullscreen observer time to restore layout before focusing the new one.
    if (!player.isFullscreen() && player.enter() && video !== previousPlayer) finish();
  }
  function start() {
    if (!auto || stopped) return;
    if (!home()) return close();
    if (++ticks > 32) return finish();
    timer = setTimeout(start, 500);
    if (blocked()) return;
    if (wanted) {
      const list = channels();
      if (list.has(wanted)) {
        const id = wanted;
        wanted = "";
        if (id !== active(list)) {
          previousPlayer = player.current();
          switchTo(id, list.get(id));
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
        if (video !== previousPlayer) finish();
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
    step, leave, wake,
    entered: () => { viewerExited = false; },
    channel: () => home() && !wanted ? selected || active(channels()) : "",
    controls: () => new Set(channels().values())
  };
  window.addEventListener("pagehide",close);
  window.addEventListener("blur",cancelRecovery);
  document.addEventListener("visibilitychange",cancelRecovery);
  document.addEventListener("click",clicked,true);
  document.addEventListener("playing",playing,true);
  if (waking) wake(saved); else start();
})
