// @vitest-environment jsdom
// @vitest-environment-options {"url":"https://www.yangshipin.cn/tv/home"}
import {afterEach, beforeEach, expect, it, vi} from "vitest";
import defaults from "../src-tauri/src/browser-video.js?raw";
import live from "../src-tauri/src/browser-live.js?raw";
import remote from "../src-tauri/src/browser-remote.js?raw";

const tv = channel => window.eval(live)(channel);
const key = name => window.eval(remote)(name);
window.eval(defaults);
beforeEach(() => {
  vi.useFakeTimers();
  history.replaceState(null,"","/tv/home");
  vi.spyOn(HTMLElement.prototype,"getClientRects").mockReturnValue([new DOMRect(0,0,200,50)]);
  HTMLElement.prototype.scrollIntoView = vi.fn();
});
afterEach(() => {
  window.dispatchEvent(new Event("pagehide"));
  document.body.replaceChildren();
  vi.restoreAllMocks();
  vi.useRealTimers();
  delete HTMLElement.prototype.scrollIntoView;
});
function mount() {
  document.body.innerHTML = '<div class="channel-list"><div class="channel-item active">CCTV-1 综合</div><div class="channel-item">CCTV-2 财经</div><div class="channel-item">CCTV-5+ 体育赛事</div></div><video muted></video>';
  const video = document.querySelector("video");
  const channels = [...document.querySelectorAll(".channel-item")];
  video.muted = true;
  let paused = true;
  vi.spyOn(video,"paused","get").mockImplementation(() => paused);
  const play = vi.spyOn(video,"play").mockImplementation(async () => {
    paused = false;
    video.dispatchEvent(new Event("playing"));
  });
  const pause = vi.spyOn(video,"pause").mockImplementation(() => { paused = true; });
  const clicks = vi.fn();
  channels.forEach((el,i) => el.addEventListener("click",() => {
    clicks(i);
    channels.forEach(c => c.classList.toggle("active", c === el));
    video.muted = true;
    video.play();
  }));
  return {video,channels,clicks,play,pause};
}

it("starts late live video, restores the saved channel once and stays out after Back",async () => {
  tv("CCTV2"); tv("CCTV2");
  const {video,clicks} = mount();
  await vi.advanceTimersByTimeAsync(1200);
  expect(clicks.mock.calls).toEqual([[1]]);
  expect(window.__autoBackupLive.channel()).toBe("CCTV2");
  expect(video.muted).toBe(false);
  expect(window.__autoBackupVideo.isFullscreen()).toBe(true);
  window.__autoBackupVideo.exit();
  video.dispatchEvent(new Event("playing"));
  await vi.advanceTimersByTimeAsync(20000);
  expect(window.__autoBackupVideo.isFullscreen()).toBe(false);
});

it("supports fullscreen direction and dedicated channel keys, wraps and resets reused players",async () => {
  const {video,clicks,pause} = mount();
  tv("");
  await vi.advanceTimersByTimeAsync(500);
  expect(window.__autoBackupVideo.isFullscreen()).toBe(true);
  expect(key("ArrowDown")).toBe(true);
  expect(clicks.mock.calls).toEqual([[1]]);
  expect(video.muted).toBe(false);
  expect(key("ChannelUp")).toBe(true);
  expect(window.__autoBackupLive.channel()).toBe("CCTV5+");
  expect(key("ChannelUp")).toBe(true);
  expect(key("ArrowUp")).toBe(true);
  expect(key("ChannelDown")).toBe(true);
  expect(clicks.mock.calls).toEqual([[1],[2],[0],[2],[1]]);
  expect(key("Enter")).toBe(true);
  expect(pause).toHaveBeenCalledOnce();
  await vi.advanceTimersByTimeAsync(3000);
  expect(video.paused).toBe(true);
  window.__autoBackupVideo.exit();
  expect(key("ChannelDown")).toBe(true);
  await vi.advanceTimersByTimeAsync(2000);
  expect(window.__autoBackupVideo.isFullscreen()).toBe(false);
});

it("does not trigger autoplay outside tv/home, behind a prompt or after leaving the page",async () => {
  history.replaceState(null,"","/video/other");
  const {play,clicks} = mount();
  tv("CCTV2");
  await vi.advanceTimersByTimeAsync(1000);
  expect(play).not.toHaveBeenCalled();
  history.replaceState(null,"","/tv/home");
  document.body.insertAdjacentHTML("beforeend",'<dialog open><button>确认</button></dialog>');
  tv("CCTV2");
  await vi.advanceTimersByTimeAsync(1000);
  expect(clicks).not.toHaveBeenCalled();
  expect(play).not.toHaveBeenCalled();
  document.querySelector("dialog").remove();
  history.replaceState(null,"","/other");
  await vi.advanceTimersByTimeAsync(20000);
  expect(play).not.toHaveBeenCalled();
  expect(key("ChannelDown")).toBe(false);
});

it("bounds rejected playback attempts and does not follow arbitrary links as channels",async () => {
  const {play,clicks} = mount();
  play.mockRejectedValue(new DOMException("refused","NotAllowedError"));
  const link = document.createElement("a");
  link.textContent = "CCTV3";
  link.href = "https://example.org/";
  const clicked = vi.fn(e=>e.preventDefault());
  link.addEventListener("click",clicked);
  document.querySelector(".channel-list").append(link);
  tv("CCTV3");
  await vi.advanceTimersByTimeAsync(30000);
  expect(play.mock.calls.length).toBeGreaterThan(0);
  expect(play.mock.calls.length).toBeLessThanOrEqual(4);
  expect(window.__autoBackupVideo.isFullscreen()).toBe(false);
  expect(clicks).not.toHaveBeenCalled();
  expect(clicked).not.toHaveBeenCalled();
});

it("returns to fullscreen for a replacement player and respects a manual exit",async () => {
  const {video,channels} = mount();
  tv("");
  const replacement=document.createElement("video");
  const play=vi.spyOn(replacement,"play").mockImplementation(async () => {
    replacement.dispatchEvent(new Event("playing"));
  });
  vi.spyOn(replacement,"paused","get").mockReturnValue(false);
  channels[1].addEventListener("click", () => {
    video.replaceWith(replacement);
    play();
  });
  expect(key("ArrowDown")).toBe(true);
  await vi.advanceTimersByTimeAsync(600);
  expect(replacement.style.position).toBe("fixed");
  window.__autoBackupVideo.exit();
  replacement.dispatchEvent(new Event("playing"));
  expect(replacement.style.position).toBe("");
});

it("respects explicit station URLs without replacing the requested station", async () => {
  history.replaceState(null,"","/tv/home?pid=12345");
  const {clicks}=mount();
  tv("CCTV2");
  await vi.advanceTimersByTimeAsync(600);
  expect(clicks).not.toHaveBeenCalled();
});

it("handles chart-style station lists without indiscriminately clicking page content", async () => {
  mount();
  document.querySelector(".channel-list").remove();
  const list = document.createElement("div");
  list.className = "tvList";
  list.innerHTML='<div class="tv-item selected">CCTV1</div><div class="tv-item">湖南卫视</div>';
  document.body.append(list);
  const clicked = vi.fn();
  list.lastElementChild.addEventListener("click",clicked);
  tv("湖南卫视");
  await vi.advanceTimersByTimeAsync(1000);
  expect(clicked).toHaveBeenCalledOnce();
  expect(window.__autoBackupLive.channel()).toBe("湖南卫视");
});

it("allows a same-origin tv/home channel link and skips external links and program tiles", async () => {
  mount();
  document.querySelector(".channel-list").remove();
  document.body.insertAdjacentHTML("beforeend",
    '<a href="/tv/home?pid=111" class="active">CCTV-1</a>' +
    '<a href="https://example.org/tv/home?pid=222">CCTV-2</a>' +
    '<a href="/video?pid=333">CCTV-3</a>' +
    '<a href="/tv/home?pid=444">CCTV-4</a>');
  const links = [...document.querySelectorAll("a")];
  const clicked = vi.fn(e=>e.preventDefault());
  links.forEach(el=>el.addEventListener("click",clicked));
  tv("");
  expect(key("ChannelUp")).toBe(true);
  expect(clicked.mock.calls.map(([event])=>event.target)).toEqual([links[3]]);
});

it("returns feedback for an unrecognized station list without clicking arbitrary page elements",async () => {
  mount();
  document.querySelector(".channel-list").remove();
  tv("");
  expect(key("ChannelUp")).toBe("channels");
  expect(key("ArrowDown")).toBe("channels");
});

it("opens audio on a reused MSE player when the channel changes without another playing event", async () => {
  const {video,play} = mount();
  tv("");
  play.mockImplementation(async () => {});
  expect(key("ChannelUp")).toBe(true);
  await Promise.resolve();
  expect(video.muted).toBe(false);
  await vi.advanceTimersByTimeAsync(3000);
  video.muted = true;
  await vi.advanceTimersByTimeAsync(2000);
  expect(video.muted).toBe(true);
});

it("keeps the preferred channel while the station list is loading after boot", async () => {
  tv("CCTV2");
  await vi.advanceTimersByTimeAsync(8500);
  const {clicks} = mount();
  expect(window.__autoBackupLive.channel()).toBe("");
  await vi.advanceTimersByTimeAsync(600);
  expect(clicks.mock.calls).toEqual([[1]]);
  expect(window.__autoBackupLive.channel()).toBe("CCTV2");
});

it("restores fullscreen after a delayed station replacement", async () => {
  const {video}=mount();
  tv("");
  expect(key("ChannelUp")).toBe(true);
  await vi.advanceTimersByTimeAsync(1700);
  const next = document.createElement("video");
  vi.spyOn(next,"paused","get").mockReturnValue(false);
  video.replaceWith(next);
  next.dispatchEvent(new Event("playing"));
  await vi.advanceTimersByTimeAsync(800);
  expect(next.style.position).toBe("fixed");
  expect(key("ArrowDown")).toBe(true);
  window.__autoBackupVideo.exit();
  await vi.advanceTimersByTimeAsync(3000);
  expect(next.style.position).toBe("");
});

it("keeps fullscreen when restoring the last station replaces a playing default station", async () => {
  const { video,play } = mount();
  await play();
  tv("CCTV2");
  await vi.advanceTimersByTimeAsync(1000);
  const next = document.createElement("video");
  vi.spyOn(next,"paused","get").mockReturnValue(false);
  video.replaceWith(next);
  next.dispatchEvent(new Event("playing"));
  await vi.advanceTimersByTimeAsync(600);
  expect(next.style.position).toBe("fixed");
  expect(window.__autoBackupLive.channel()).toBe("CCTV2");
});

it("restores a sleeping live player, the latest station and sound on an explicit TV wake", async () => {
  const {video,channels,play,clicks} = mount();
  tv("");
  key("ChannelUp");
  await vi.advanceTimersByTimeAsync(18000);
  // The provider fell back to its default station during standby.
  channels[1].classList.remove("active");
  channels[0].classList.add("active");
  video.pause();
  video.muted = true;
  video.volume = 0;
  const next = document.createElement("video");
  vi.spyOn(next,"paused","get").mockReturnValue(false);
  channels[1].addEventListener("click", () => {
    video.replaceWith(next);
    next.muted = true;
    next.dispatchEvent(new Event("playing"));
  });
  expect(window.__autoBackupLive.wake("CCTV1")).toBe(true);
  await vi.advanceTimersByTimeAsync(1000);
  expect(clicks.mock.calls).toEqual([[1],[1]]);
  expect(window.__autoBackupLive.channel()).toBe("CCTV2");
  expect(next.muted).toBe(false);
  expect(next.style.position).toBe("fixed");
  expect(play).toHaveBeenCalledTimes(3);
});

it("rearms playback and audio on the same media source only after an explicit wake", async () => {
  const {video,play,clicks} = mount();
  tv("");
  await vi.advanceTimersByTimeAsync(2500);
  video.pause();
  video.muted = true;
  video.volume = 0;
  document.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(2500);
  expect(video.paused).toBe(true);
  // Same two arguments the native browser passes at commit and on wake.
  window.eval(live)("CCTV1",false);
  expect(video.paused).toBe(true);
  window.eval(live)("CCTV1",true);
  await vi.advanceTimersByTimeAsync(500);
  expect(play).toHaveBeenCalledTimes(2);
  expect(clicks).not.toHaveBeenCalled();
  expect([video.paused,video.muted,video.volume]).toEqual([false,false,1]);
  expect(window.__autoBackupVideo.isFullscreen()).toBe(true);
  video.muted = true;
  window.__autoBackupLive.wake("CCTV1");
  await Promise.resolve();
  expect(play).toHaveBeenCalledTimes(2);
  expect(video.muted).toBe(false);
});

it("respects remote pause and Back across wake without reviving stale pages", async () => {
  const {video,play,clicks} = mount();
  tv("");
  const api = window.__autoBackupLive;
  key("MediaPause");
  expect(api.wake("CCTV2")).toBe(false);
  await vi.advanceTimersByTimeAsync(20000);
  expect(video.paused).toBe(true);
  expect(play).toHaveBeenCalledOnce();
  key("MediaPlay");
  video.pause();
  expect(api.wake("CCTV1")).toBe(true);
  expect(video.paused).toBe(false);
  window.__autoBackupVideo.exit();
  expect(api.wake("CCTV2")).toBe(false);
  await vi.advanceTimersByTimeAsync(20000);
  expect(window.__autoBackupVideo.isFullscreen()).toBe(false);
  expect(clicks).not.toHaveBeenCalled();
  window.dispatchEvent(new Event("pagehide"));
  expect(api.wake("CCTV2")).toBe(false);
});

it("leaves prompts, hidden documents and pages outside the live route alone on wake", () => {
  const {video,clicks,play} = mount();
  tv("");
  video.pause();
  const api = window.__autoBackupLive;
  document.body.insertAdjacentHTML("beforeend",'<dialog open></dialog>');
  expect(api.wake("CCTV2")).toBe(false);
  document.querySelector("dialog").remove();
  const hidden = vi.spyOn(document,"hidden","get").mockReturnValue(true);
  expect(api.wake("CCTV2")).toBe(false);
  hidden.mockRestore();
  history.replaceState(null,"","/tv/home/else");
  expect(api.wake("CCTV2")).toBe(false);
  expect(clicks).not.toHaveBeenCalled();
  expect(play).toHaveBeenCalledOnce();
});

it("does not override an explicit station URL on wake", () => {
  history.replaceState(null,"","/tv/home?pid=1234");
  const {video,clicks} = mount();
  tv("CCTV2");
  video.pause();
  expect(window.__autoBackupLive.wake("CCTV2")).toBe(true);
  expect(video.paused).toBe(false);
  expect(clicks).not.toHaveBeenCalled();
});

it("reloads a failed stream at most once per wake and cancels the check on Back", async () => {
  const {video} = mount();
  const {api,reload} = wakeProbe();
  Object.defineProperty(video,"error",{ value:{ code:2 } });
  api.wake("");
  api.wake("");
  await vi.advanceTimersByTimeAsync(30000);
  expect(reload).toHaveBeenCalledOnce();
  api.wake("");
  window.__autoBackupVideo.exit();
  await vi.advanceTimersByTimeAsync(30000);
  expect(reload).toHaveBeenCalledOnce();
});

function wakeProbe(channel = "", waking = false) {
  const url = new URL(location.href);
  const reload = vi.fn();
  url.reload = reload;
  window.eval(`(location => ${live})`)(url)(channel,waking);
  return { url, reload, api:window.__autoBackupLive };
}

it("reloads once after a locked station loses its player and restores the sampled station",async () => {
  const {video} = mount();
  const {api,reload} = wakeProbe();
  key("ChannelUp");
  video.remove();
  await Promise.resolve();
  api.wake("CCTV1");
  await vi.advanceTimersByTimeAsync(12500);
  const saved = api.channel();
  expect(saved).toBe("CCTV2");
  expect(reload).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(20000);
  expect(reload).toHaveBeenCalledOnce();

  window.dispatchEvent(new Event("pagehide"));
  const restored = mount();
  tv(saved);
  await vi.advanceTimersByTimeAsync(1000);
  expect(restored.clicks.mock.calls).toEqual([[1]]);
  expect([restored.video.paused,restored.video.muted,window.__autoBackupVideo.isFullscreen()]).toEqual([false,false,true]);
});

it("waits for a late station list and reloads once if selecting the saved station leaves no player",async () => {
  const {video,clicks} = mount();
  const {api,reload} = wakeProbe();
  const list = document.querySelector(".channel-list");
  list.remove();
  video.remove();
  api.wake("CCTV2");
  await vi.advanceTimersByTimeAsync(10000);
  expect(reload).not.toHaveBeenCalled();
  document.body.append(list);
  await vi.advanceTimersByTimeAsync(15000);
  expect(clicks.mock.calls).toEqual([[1]]);
  expect(api.channel()).toBe("CCTV2");
  expect(reload).toHaveBeenCalledOnce();
});

it("recovers a continuously paused source without media data after bounded play attempts",async () => {
  const {video,play} = mount();
  const {api,reload} = wakeProbe();
  video.pause();
  play.mockClear().mockResolvedValue(undefined);
  vi.spyOn(video,"readyState","get").mockReturnValue(1);
  api.wake("");
  await vi.advanceTimersByTimeAsync(30000);
  expect(play).toHaveBeenCalledTimes(4);
  expect(reload).toHaveBeenCalledOnce();
});

it.each(["station","pause","dialog","navigation","data","progress"])(
  "leaves a paused wake alone after %s",async change => {
    const {video,play} = mount();
    const {api,url,reload} = wakeProbe();
    video.pause();
    play.mockResolvedValue(undefined);
    api.wake("");
    await vi.advanceTimersByTimeAsync(5000);
    if (change === "station") key("ChannelUp");
    if (change === "pause") key("MediaPause");
    if (change === "dialog") document.body.insertAdjacentHTML("beforeend","<dialog open></dialog>");
    if (change === "navigation") url.search = "?pid=456";
    if (change === "data") vi.spyOn(video,"readyState","get").mockReturnValue(2);
    if (change === "progress") video.currentTime = 5;
    await vi.advanceTimersByTimeAsync(20000);
    expect(reload).not.toHaveBeenCalled();
  });

it("recovers a blank live document even when the wake injection is the first one",async () => {
  const {api,reload} = wakeProbe("",true);
  await vi.advanceTimersByTimeAsync(30000);
  expect(reload).toHaveBeenCalledOnce();
  api.wake("");
  expect(key("ChannelUp")).toBe("channels");
  await vi.advanceTimersByTimeAsync(30000);
  expect(reload).toHaveBeenCalledOnce();
});
