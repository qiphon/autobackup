// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { mount, flushPromises } from "@vue/test-utils";
import * as tv from "../src/tvNavigation";
import LanNavigation from "../src/LanNavigation.vue";
import LanVideo from "../src/LanVideo.vue";
import ErikaVideo from "../src/ErikaVideo.vue";
import DriveText from "../src/DriveText.vue";
import Drive from "../src/Drive.vue";
import InputControl from "../src/InputControl.vue";
import BrowserCast from "../src/BrowserCast.vue";
import ScreenCast from "../src/ScreenCast.vue";
import { invoke } from "../src/diagnostics";
vi.mock("../src/diagnostics", () => ({ invoke:vi.fn(), record:vi.fn() }));

function press(key, extra = {}) {
  const e = new KeyboardEvent("keydown", { key, bubbles:true, cancelable:true, ...extra });
  document.activeElement.dispatchEvent(e);
  return e.defaultPrevented;
}
function back() {
  return !window.dispatchEvent(new Event("autobackup-back", { cancelable:true }));
}

let view;
beforeEach(() => {
  document.body.innerHTML = '<div class="app-shell"><nav class="app-navigation"><button aria-current="page">局域网互传</button></nav><section id="mount"></section></div>';
  invoke.mockReset().mockResolvedValue("http://127.0.0.1:8888/movie.mp4");
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function(){
    return new DOMRect(0, Array.from(document.querySelectorAll("*")).indexOf(this) * 60, 120, 38);
  });
  HTMLElement.prototype.scrollIntoView = vi.fn();
  tv.enableTvNavigation();
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  tv.disableTvNavigation();
  document.body.replaceChildren();
  vi.restoreAllMocks();
  delete document.fullscreenElement;
  delete document.exitFullscreen;
});

it("enters the LAN destination after quick navigation instead of jumping back to the tab bar", async () => {
  view = mount(LanNavigation, {attachTo:"#mount", slots:{
    default:'<section data-lan-section="发送文件"><button>选择文件</button></section>'
  }});
  await flushPromises();
  view.get(".links button").element.focus();
  press("Enter");
  await flushPromises();
  press("ArrowDown");
  expect(document.activeElement).toBe(view.get("[data-lan-section] button").element);
});
it("scrolls through text, then lets focus leave at its edge", () => {
  view = mount(DriveText, {attachTo:"#mount", props:{name:"a.txt",content:{text:"abc\n".repeat(500),encoding:"UTF-8"}}});
  const text = view.get("pre").element;
  Object.defineProperties(text, { scrollHeight:{value:10000}, clientHeight:{value:400} });
  text.focus();
  expect(press("ArrowDown")).toBe(true);
  expect(text.scrollTop).toBeGreaterThan(0);
  expect(document.activeElement).toBe(text);
  text.scrollTop = 0;
  press("ArrowUp");
  expect(document.activeElement).toBe(view.get("button").element);
});
it("can change a select using OK and arrows, skip disabled options and cancel with Back", () => {
  document.querySelector("#mount").innerHTML = '<select><option>A</option><option disabled>B</option><option>C</option></select><button>Next</button>';
  const select = document.querySelector("select");
  select.onchange = vi.fn();
  select.focus();
  press("DPadCenter"); press("ArrowDown"); press("Enter");
  expect(select.value).toBe("C");
  expect(select.onchange).toHaveBeenCalledOnce();
  press("Enter"); press("ArrowUp");
  expect(back()).toBe(true);
  expect(select.value).toBe("C");
  expect(select.onchange).toHaveBeenCalledOnce();
  press("ArrowDown");
  expect(document.activeElement.textContent).toBe("Next");
});
it("responds to menu once, disengages dynamically and retains normal text input", () => {
  const menu = vi.fn();
  window.addEventListener("autobackup-menu", menu);
  try {
    tv.enableTvNavigation();
    press("ContextMenu"); press("ContextMenu",{repeat:true});
    expect(menu).toHaveBeenCalledOnce();
    tv.disableTvNavigation();
    expect(document.documentElement.classList.contains("tv")).toBe(false);
    expect(press("ArrowDown")).toBe(false);
    press("Menu");
    expect(menu).toHaveBeenCalledOnce();
  } finally { window.removeEventListener("autobackup-menu",menu); }
});

async function videoPreview() {
  view = mount(LanVideo,{attachTo:"#mount",props:{compact:false,item:{id:"abc",name:"movie.mp4"},link:"peer"}});
  await view.get("button").trigger("click");
  await flushPromises();
  return view.get("video").element;
}
it("uses Back to exit native video fullscreen before closing a shared video", async () => {
  const video = await videoPreview();
  Object.defineProperty(document, "fullscreenElement", {value:video,configurable:true});
  document.exitFullscreen = vi.fn(async () => { delete document.fullscreenElement; });
  video.pause = vi.fn();
  window.dispatchEvent(new KeyboardEvent("keydown", {key:"MediaPause",cancelable:true}));
  expect(video.pause).toHaveBeenCalledOnce();
  expect(back()).toBe(true);
  expect(document.exitFullscreen).toHaveBeenCalledOnce();
  expect(view.find("dialog").exists()).toBe(true);
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.find("dialog").exists()).toBe(false);
});
it("retains the preview on TV fullscreen exit, supports media keys and restores focus", async () => {
  const video = await videoPreview();
  video.requestFullscreen = vi.fn().mockRejectedValue(new Error("unsupported"));
  Object.defineProperty(video,"duration",{value:65});
  video.play = vi.fn().mockResolvedValue(undefined);
  const button = view.get('button[aria-label="视频全屏"]').element;
  button.focus(); press("Enter");
  await flushPromises();
  expect(video.hasAttribute("data-tv-fullscreen")).toBe(true);
  press("Enter"); press("Enter",{repeat:true});
  expect(video.play).toHaveBeenCalledOnce();
  press("ArrowRight");
  expect(video.currentTime).toBe(10);
  press("MediaRewind");
  expect(video.currentTime).toBe(0);
  video.currentTime = 64;
  press("Unidentified", {keyCode:90});
  expect(video.currentTime).toBe(65);
  expect(back()).toBe(true);
  expect(video.hasAttribute("data-tv-fullscreen")).toBe(false);
  expect(document.activeElement).toBe(button);
  expect(view.find("dialog").exists()).toBe(true);
});
it("refocuses the initiating TV button after native fullscreen stops making it inert", async () => {
  const video = await videoPreview();
  const button = view.get('button[aria-label="视频全屏"]').element;
  video.requestFullscreen = vi.fn(async () => {
    Object.defineProperty(document, "fullscreenElement", {value:video, configurable:true});
    button.blur();
    button.disabled = true;
  });
  document.exitFullscreen = vi.fn(async () => {
    await Promise.resolve();
    delete document.fullscreenElement;
    button.disabled = false;
    document.dispatchEvent(new Event("fullscreenchange"));
  });
  button.focus();
  press("Enter");
  await flushPromises();
  expect(document.fullscreenElement).toBe(video);
  expect(press("Escape")).toBe(true);
  await flushPromises();
  expect(document.activeElement === button).toBe(true);
});

it("leaves browser cast fullscreen on OK and clears the overlay when stopped", async () => {
  invoke.mockResolvedValue([1,"YWJj"]);
  view = mount(BrowserCast,{attachTo:"#mount",props:{source:"Peer"}});
  await view.get("button").trigger("click");
  await flushPromises();
  const button = view.get('button[aria-label="投屏全屏"]').element;
  button.focus(); press("Enter");
  expect(view.get("img").element.hasAttribute("data-tv-fullscreen")).toBe(true);
  press("Enter");
  expect(view.get("img").element.hasAttribute("data-tv-fullscreen")).toBe(false);
  press("Enter");
  await view.findAll("button")[1].trigger("click");
  expect(back()).toBe(false);
});

it("allows leaving a preselected text input and steps a range without consuming vertical navigation", () => {
  document.querySelector("#mount").innerHTML = '<input type="text" value="name"><input type="range" value="7"><button>Next</button>';
  const [input, range] = document.querySelectorAll("input");
  input.focus();
  input.select();
  expect(press("ArrowRight")).toBe(false);
  expect(press("ArrowDown", {isComposing:true})).toBe(false);
  press("ArrowDown");
  expect(document.activeElement).toBe(range);
  range.onchange = vi.fn();
  press("Unidentified", {keyCode:22});
  expect(range.valueAsNumber).toBe(8);
  expect(range.onchange).toHaveBeenCalledOnce();
  press("ArrowDown");
  expect(document.activeElement.textContent).toBe("Next");
});

it("keeps focus in the top dialog, blocks the menu and restores the underlying controls", () => {
  document.querySelector("#mount").innerHTML = '<dialog open><button>First</button></dialog><dialog open><button>Last</button></dialog>';
  const menu = vi.fn();
  window.addEventListener("autobackup-menu", menu);
  try {
    press("ArrowDown");
    expect(document.activeElement.textContent).toBe("Last");
    press("Menu");
    expect(menu).not.toHaveBeenCalled();
    document.querySelector("dialog:last-child").remove();
    press("ArrowUp");
    expect(document.activeElement.textContent).toBe("First");
  } finally { window.removeEventListener("autobackup-menu",menu); }
});

it("controls liberika both inline and in fullscreen, then safely disables TV mode", async () => {
  const player = Object.assign(new EventTarget(), {
    open: vi.fn(async () => ({duration:90})), seek: vi.fn(async () => {}),
    play: vi.fn(async () => {}), pause: vi.fn(async () => {}), destroy: vi.fn(async () => {}), currentTime:6
  });
  vi.doMock("@aimessoft/liberika-web", () => ({Player:{create:async () => player}}));
  try {
    view = mount(ErikaVideo,{attachTo:"#mount",props:{url:"http://127.0.0.1/test.mkv",rate:1,start:0,software:false}});
    await vi.waitFor(() => expect(player.play).toHaveBeenCalled(), {timeout:5000});
    player.dispatchEvent(new Event("play"));
    player.dispatchEvent(new Event("timeupdate"));
    press("MediaPause");
    expect(player.pause).toHaveBeenCalledOnce();
    press("MediaFastForward");
    expect(player.seek).toHaveBeenLastCalledWith(16);
    const button = view.get('[aria-label="视频全屏"]').element;
    button.focus(); press("Enter");
    expect(view.get(".video-stage").element.hasAttribute("data-tv-fullscreen")).toBe(true);
    press("ArrowLeft");
    expect(player.seek).toHaveBeenLastCalledWith(0);
    tv.disableTvNavigation();
    await flushPromises();
    expect(view.get(".video-stage").element.hasAttribute("data-tv-fullscreen")).toBe(false);
    expect(view.find('[aria-label="视频全屏"]').exists()).toBe(false);
  } finally { vi.doUnmock("@aimessoft/liberika-web"); }
});

it("moves between the sticky LAN shortcuts and their actions without drifting into other shortcuts", async () => {
  view = mount(LanNavigation, {attachTo:"#mount", slots:{
    default:'<section data-lan-section="附近设备"><button>搜索</button></section><section data-lan-section="发送文件"><button>选择文件</button></section>'
  }});
  await flushPromises();
  const links = view.findAll(".links button");
  links[0].element.focus();
  press("ArrowDown");
  expect(document.activeElement).toBe(links[1].element);
  press("ArrowRight");
  await flushPromises();
  const section = view.get('[data-lan-section="发送文件"]');
  expect(document.activeElement).toBe(section.element);
  press("Enter");
  expect(document.activeElement).toBe(section.get("button").element);
  press("ArrowLeft");
  expect(document.activeElement).toBe(links[1].element);
});

it("expands only the requested LAN screen and leaves fullscreen when that peer disconnects", async () => {
  const peers = [{name:"Mac",link:"a"},{name:"PC",link:"b"}];
  invoke.mockImplementation(async command => command === "screen_platform" ? "android" : "frame");
  view = mount(ScreenCast,{attachTo:"#mount", props:{peers}});
  await flushPromises();
  for (const button of view.findAll(".controls button[aria-pressed]")) await button.trigger("click");
  await flushPromises();
  const [first, second] = view.findAll("figure");
  second.get('[aria-label="投屏全屏"]').element.focus();
  press("Enter");
  expect(first.get("img").element.hasAttribute("data-tv-fullscreen")).toBe(false);
  expect(second.get("img").element.hasAttribute("data-tv-fullscreen")).toBe(true);
  await view.setProps({peers:[peers[0]]});
  expect(document.documentElement.classList.contains("tv-expanded")).toBe(false);
  expect(back()).toBe(false);
});

it("pans a magnified cloud photo and steps the gallery without tearing down fullscreen", async () => {
  invoke.mockImplementation(async (command, args) => {
    if (command === "drive_list") return {items:["a.jpg","b.jpg"].map((name,index) => ({name,id:String(index),size:150,folder:false})),more:false};
    if (command === "drive_preview") return {ticket:args.id,url:"http://127.0.0.1/" + args.id};
  });
  view = mount(Drive, {attachTo:"#mount"});
  await flushPromises();
  await view.get(".gallery").trigger("click");
  await flushPromises();
  const first = view.get(".photo-stage img");
  Object.defineProperties(first.element, {
    clientWidth:{value:800},clientHeight:{value:600},naturalWidth:{value:800},naturalHeight:{value:600}
  });
  await first.trigger("load");
  const stage = view.get(".photo-stage").element;
  stage.focus();
  press("Enter");
  press("ArrowRight");
  await flushPromises();
  expect(first.element.style.transform).toContain("scale(2)");
  expect(first.element.style.transform).toMatch(/translate\(-\d+px(?:,\s*0px)?\)/);
  press("Enter");
  view.get('[aria-label="图片全屏"]').element.focus();
  press("Enter"); press("DPadCenter"); press("ArrowDown");
  await flushPromises();
  expect(first.element.style.transform).toMatch(/translate\(0px,\s*-\d+px\) scale\(2\)/);
  press("Enter"); press("ArrowRight");
  await flushPromises();
  const next = view.get(".photo-stage img");
  expect(next.attributes("alt")).toBe("b.jpg");
  expect(view.get(".photo-stage").element).toBe(stage);
  expect(stage.hasAttribute("data-tv-fullscreen")).toBe(true);
  await next.trigger("load");
  expect(next.element.style.transform).toContain("scale(1)");
  press("ArrowRight");
  expect(invoke.mock.calls.filter(([cmd]) => cmd === "drive_preview")).toHaveLength(2);
  expect(back()).toBe(true);
  expect(view.get('[aria-label="图片全屏"]').element).toBe(document.activeElement);
});

it("uses the remote locally until forwarding is explicitly selected, and Back releases held keys first", async () => {
  view = mount(InputControl, {attachTo:"#mount", props:{peer:{link:"a",name:"PC"}}});
  const events = () => invoke.mock.calls.filter(([cmd]) => cmd === "input_send").flatMap(([, args]) => args.events);
  const pad = view.get(".pad").element;
  pad.focus();
  press("ArrowDown",{code:"ArrowDown"});
  expect(document.activeElement.textContent).toBe("左键");
  press("Enter",{code:"Enter"});
  await flushPromises();
  expect(events().filter(e => e.type === "key")).toEqual([]);
  expect(events().filter(e => e.type === "button")).toEqual([true,false].map(down => ({type:"button",button:0,down})));
  const toggle = view.get("[data-tv-forward]").element;
  toggle.focus();
  press("Enter",{code:"Enter"});
  document.activeElement.dispatchEvent(new KeyboardEvent("keyup",{key:"Enter",code:"Enter",bubbles:true}));
  press("Unidentified",{keyCode:22});
  await flushPromises();
  expect(events().filter(e => e.type === "key")).toEqual([expect.objectContaining({code:"ArrowRight",down:true})]);
  expect(back()).toBe(true);
  await flushPromises();
  expect(view.emitted("stop")).toBeUndefined();
  expect(events().at(-1)).toEqual({type:"reset"});
  expect(document.activeElement).toBe(toggle);
  press("ArrowDown",{code:"ArrowDown"});
  expect(document.activeElement).not.toBe(toggle);
  expect(back()).toBe(true);
  expect(view.emitted("stop")).toHaveLength(1);
});
