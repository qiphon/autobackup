// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { mount, flushPromises } from "@vue/test-utils";
import { capturePlayback } from "../crates/lan-transfer/src/cast-audio.js";
import { castAudio } from "../src/castAudio";
import ScreenCast from "../src/ScreenCast.vue";
import { invoke } from "../src/diagnostics";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

vi.mock("../src/diagnostics", () => ({invoke:vi.fn()}));
afterEach(() => { vi.unstubAllGlobals(); invoke.mockReset(); });

function audio() {
  const samples = [], close = vi.fn(async () => {});
  const processor = {connect(){}, disconnect(){}};
  vi.stubGlobal("AudioContext", class {
    currentTime = 0;
    state = "running";
    sampleRate = 16000;
    close = close;
    async resume() {}
    createMediaStreamSource() { return {connect(){},disconnect(){}}; }
    createScriptProcessor() { return processor; }
    createBuffer(_,length,rate) {
      const pcm = new Float32Array(length);
      return {getChannelData:()=>pcm,duration:length/rate};
    }
    createBufferSource() {
      return {connect(){},start(){ samples.push([...this.buffer.getChannelData(0)]); }};
    }
  });
  const capture = capturePlayback({getAudioTracks:()=>[{}]});
  return {capture,samples,close,push(data) {
    processor.onaudioprocess({inputBuffer:{getChannelData:()=>data}});
  }};
}

const jpeg = Uint8Array.from([255,216,255,224,0,2,255,217]);
it("retains JPEG markers and only plays new samples after an explicit unmute", async () => {
  expect(capturePlayback({getAudioTracks:()=>[]})).toBeUndefined();
  const {capture,push,samples,close} = audio();
  const player = castAudio();
  push([-1,0,0.5]);
  const first = capture.attach(jpeg,600000);
  expect([...first.slice(0,14)]).toEqual([255,216,255,239,0,16,65,66,65,49,0,0,0,3]);
  const skip = new DataView(first.buffer).getUint16(4);
  expect([...first.slice(0,2),...first.slice(4+skip)]).toEqual([...jpeg]);
  expect(player.accept(first)).toBe(true);
  expect(samples).toEqual([]);
  await player.enable();
  expect(player.accept(jpeg)).toBe(false);
  expect(player.accept(first.subarray(0,17))).toBe(false);
  expect(player.accept(btoa(String.fromCharCode(...first)))).toBe(true);
  expect(capture.attach(jpeg,600000)).toBe(jpeg);
  push([0.25,0.125]);
  const next = capture.attach(jpeg,600000);
  player.accept(next);
  player.accept(next);
  player.close();
  player.accept(first);
  capture.close();
  expect(samples).toEqual([[-1,0,0.5],[0.25,0.125]]);
  expect(close).toHaveBeenCalledTimes(2);
});

it("caps the PCM ring and rejects corrupt audio without affecting the JPEG", async () => {
  const {capture,push} = audio();
  push(new Float32Array(10000).fill(0.125));
  const frame = capture.attach(jpeg,600000);
  expect(frame.byteLength).toBe(4096*2+12+jpeg.length);
  const player = castAudio();
  for (const size of [0,1,9,11,8204,65535]) {
    new DataView(frame.buffer).setUint16(4,size);
    expect(player.accept(frame)).toBe(false);
  }
  push([0.5]);
  expect(capture.attach(jpeg,jpeg.length+12)).toBe(jpeg);
  expect(capture.attach(jpeg,jpeg.length+14)).toHaveLength(jpeg.length+14);
  capture.close();
});

it("sends new browser audio over a static frame and skips repeats", async () => {
  const ctx = { Blob, document:{querySelector:()=>({value:"1440"})} };
  runInNewContext(readFileSync("crates/lan-transfer/src/cast.js","utf8"),ctx);
  const {capture,push}=audio();
  const canvas = {
    getContext:()=>({ drawImage(){} }),
    toBlob:cb=>cb(new Blob([jpeg],{type:"image/jpeg"}))
  };
  const video = {videoWidth:640,videoHeight:480,getVideoPlaybackQuality:()=>({totalVideoFrames:1})};
  const pace = {audio:capture};
  expect((await ctx.captureCast(pace,video,canvas)).size).toBe(jpeg.length);
  push([0.25]);
  expect((await ctx.captureCast(pace,video,canvas)).size).toBe(jpeg.length+14);
  expect(await ctx.captureCast(pace,video,canvas)).toBeNull();
  capture.close();
});

it("asks for Android playback audio only if selected for this cast", async () => {
  invoke.mockImplementation(async cmd => cmd === "screen_platform" ? "android" : true);
  const view = mount(ScreenCast, {props:{peers:[{name:"电视",link:"tv"}]}});
  await flushPromises();
  const audio = view.get("input[type=checkbox]");
  expect(audio.element.checked).toBe(false);
  await audio.setValue(true);
  await view.findAll("button").find(b => b.text() === "向对方投屏").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("screen_start",expect.objectContaining({link:"tv",audio:true}));
  expect(audio.element.disabled).toBe(true);
  view.unmount();
});
