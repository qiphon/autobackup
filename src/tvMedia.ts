// The browser WebView has its own video controller. These commands belong
// only to the currently visible player in the application window.
export type MediaAction = "toggle" | "play" | "pause" | "forward" | "rewind";
export const mediaKeys: Record<string, MediaAction | undefined> = {
  MediaPlayPause: "toggle", MediaPlay: "play", MediaPause: "pause",
  MediaFastForward: "forward", MediaRewind: "rewind",
};
const player = "video[controls], audio[controls], [data-tv-player]";

export function mediaCommand(target: HTMLElement, action: MediaAction) {
  if (target instanceof HTMLMediaElement) {
    if (action === "rewind" || action === "forward") {
      const end = Number.isFinite(target.duration) ? target.duration : Infinity;
      const position = target.currentTime + (action === "rewind" ? -10 : 10);
      if (target.readyState || Number.isFinite(end)) target.currentTime = Math.max(0, Math.min(end, position));
    } else if (action === "pause" || (action === "toggle" && !target.paused)) {
      target.pause();
    } else {
      void target.play()?.catch(() => { /* The player's error UI handles unavailable media. */ });
    }
  } else {
    target.dispatchEvent(new CustomEvent<MediaAction>("tv-media", { detail: action }));
  }
}

export function currentPlayer(root: Element) {
  return Array.from(root.querySelectorAll<HTMLElement>(player)).find(el =>
    el.getBoundingClientRect().width && !el.closest("[hidden], [inert], [aria-hidden=true]"));
}

type Session = { target: HTMLElement; opener: HTMLElement };
let session: Session | undefined;

function restore(active: Session) {
  if (session !== active) return;
  session = undefined;
  active.target.removeAttribute("data-tv-fullscreen");
  active.target.closest("dialog")?.removeAttribute("data-tv-expanded");
  document.documentElement.classList.remove("tv-expanded");
  document.removeEventListener("fullscreenchange", fullscreenChanged);
  if (active.opener.isConnected) active.opener.focus({preventScroll:true});
}

function fullscreenChanged() {
  if (session && !document.fullscreenElement) restore(session);
}

export function enterTvFullscreen(target: HTMLElement, opener: HTMLElement) {
  if (session || document.fullscreenElement) return;
  const active = session = {target, opener};
  // Apply the in-window layout synchronously. Some Android WebViews have
  // no Fullscreen API or expose one that rejects requestFullscreen().
  target.setAttribute("data-tv-fullscreen", "");
  target.closest("dialog")?.setAttribute("data-tv-expanded", "");
  document.documentElement.classList.add("tv-expanded");
  document.addEventListener("fullscreenchange", fullscreenChanged);
  if (document.fullscreenEnabled !== false && target.requestFullscreen) {
    try {
      void target.requestFullscreen()?.then(() => {
        // Back may arrive while the platform is still entering fullscreen.
        if (session !== active && session?.target !== target && document.fullscreenElement === target)
          void document.exitFullscreen?.()?.catch(() => {});
      }).catch(() => {});
    } catch { /* Keep the in-window layout. */ }
  }
}

export function exitTvFullscreen(opener?: HTMLElement): boolean {
  if (opener && session?.opener !== opener) return false;
  if (!session && !document.fullscreenElement) return false;
  const active = session;
  if (document.fullscreenElement && document.exitFullscreen) {
    // Native fullscreen keeps the opener inert until exit completes. The
    // fullscreenchange handler may also restore it first.
    void document.exitFullscreen()?.then(() => {
      if (active) restore(active);
    }).catch(() => {});
  } else if (active) restore(active);
  return true;
}

export function photoKey(target: Element | null, key: string, repeat: boolean) {
  if (!target?.hasAttribute("data-tv-photo")) return false;
  return !target.dispatchEvent(new CustomEvent("tv-photo", {cancelable:true, detail:{key, repeat}}));
}

export function fullscreenKey(key: string, repeat: boolean) {
  // Native video controls can enter fullscreen without our own button.
  const target = session?.target ?? (document.fullscreenElement instanceof HTMLMediaElement ? document.fullscreenElement : null);
  if (!target) return false;
  const ok = ["DPadCenter", "Enter", "Select"].includes(key);
  if (key === "Escape" || key === "GoBack" || key === "BrowserBack" || key === "Back") {
    if (!repeat) exitTvFullscreen();
  } else if (photoKey(target, key, repeat)) return true;
  else if (target.matches(player)) {
    const action = mediaKeys[key] ?? (ok ? "toggle" : key === "ArrowLeft" ? "rewind" :
      key === "ArrowRight" ? "forward" : undefined);
    if (action && (!repeat || action === "rewind" || action === "forward")) mediaCommand(target, action);
  } else if (ok && !repeat) exitTvFullscreen();
  // Do not move focus into the page underneath the expanded content.
  return ok || key.startsWith("Arrow") || !!mediaKeys[key] ||
    ["Escape","GoBack","BrowserBack","Back","Menu","ContextMenu","Settings"].includes(key);
}
