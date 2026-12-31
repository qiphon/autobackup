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
