import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { afterEach, expect, it, vi } from "vitest";

// Exercise the actual sandbox script without downloading 360 code or video.
function sandbox() {
  vi.useFakeTimers();
  const page = readFileSync("src-tauri/src/camera/qihoo/player.html","utf8");
  const messages = [], encoders = [], calls = [];
  const events = {};
  const parent = {postMessage:({type})=>messages.push(type)};
  const config = {textContent:JSON.stringify({src:"test-stream",key:"fixture"}),remove:vi.fn()};
  const track = {stop:vi.fn()};
  const canvas = {tagName:"CANVAS",width:320,height:180,captureStream:()=>({
    getAudioTracks:()=>[],getVideoTracks:()=>[track],getTracks:()=>[track]
  })};
  const script = {};
  let player;
  class Recorder {
    static isTypeSupported(type) { return type === "video/webm"; }
    constructor(_,options) { this.mimeType = options.mimeType; encoders.push(this); }
    start() { this.state="recording"; }
    stop() { this.state="inactive"; this.onstop(); }
    chunk(size) { this.ondataavailable({data:{size}}); }
  }
  const context = {
    parent, Blob, AbortController, Date, setInterval, clearInterval, setTimeout, clearTimeout,
    location:{href:"http://127.0.0.1:8080/opaque"},
    addEventListener:(name,fn)=>{events[name]=fn;},
    document:{
      getElementById:()=>config,createElement:()=>script,querySelectorAll:()=>[canvas],
      addEventListener:vi.fn(),head:{append:vi.fn()},
    },
    fetch:async (url,options)=>{calls.push({url,options});return {ok:true,status:204};},
    MediaRecorder:Recorder,
    QhwwPlayer:class {
      on(handlers) {player=handlers; handlers.playing();}
      destroy() {}
    },
  };
  context.window=context;
  runInNewContext(page.match(/<script>([\s\S]*?)<\/script>/)[1],context);
  script.onload();
  const send=(type,ticket="ticket",source=parent)=>events.message({data:{type,ticket},source});
  return {messages,calls,encoders,send,player,track};
}
afterEach(()=>vi.useRealTimers());

it("沙盒只接受父窗口的录像指令，高码率提前切段，停止时先提交尾段再确认",async()=>{
  const {send,calls,encoders,messages,track}=sandbox();
  send("record","../other");
  send("record","ticket",{});
  expect(encoders).toHaveLength(0);
  send("record");
  const start=Math.floor(Date.now()/1000);
  await vi.advanceTimersByTimeAsync(30000);
  encoders[0].chunk(19*1024*1024);
  expect(encoders).toHaveLength(2);
  encoders[1].chunk(512);
  send("flush");
  expect(messages).not.toContain("flushed");
  await vi.advanceTimersByTimeAsync(0);
  const clips=calls.filter(c=>!c.url.endsWith("/ping"));
  expect(clips.map(c=>c.url)).toEqual([start,start+30].map(t=>"http://127.0.0.1:8080/opaque/ticket?start="+t));
  for (const clip of clips) expect(clip.options).toMatchObject({method:"POST",credentials:"omit",redirect:"error"});
  expect(messages.at(-1)).toBe("flushed");
  expect(track.stop).toHaveBeenCalledOnce();
});

it("画面断流也会提交尾段，超出硬限制时拒绝上传",async()=>{
  const {send,player,calls,encoders,messages}=sandbox();
  send("record");
  encoders[0].chunk(25*1024*1024);
  expect(messages).toContain("recordError");
  expect(calls).toHaveLength(0);
  send("record");
  encoders[1].chunk(512);
  player.error();
  send("flush");
  await vi.advanceTimersByTimeAsync(0);
  expect(calls).toHaveLength(1);
  expect(messages.slice(-2)).toEqual(["error","flushed"]);
});
