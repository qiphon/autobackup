<script setup lang="ts">
import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Maximize, RefreshCw, Square } from "@lucide/vue";
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { invoke } from "./diagnostics";
import { record, reasonFor, type Reason, type Step } from "./operationLog";
import catalog from "./diagnosticEvents.json";
import { retrySeconds } from "./cameraRecovery";
import { enterTvFullscreen, exitTvFullscreen } from "./tvMedia";

type Frame = { lease: string; url: string };
const props = defineProps<{ device: string; name: string; channel: number; ptz: boolean; ticket?: string }>();
defineEmits<{ stop: [] }>();
const frame = ref<Frame>();
const player = ref<HTMLIFrameElement>();
const expand = ref<HTMLButtonElement>();
const screen = ref<HTMLDivElement>();
const ready = ref(false);
const problem = ref("");
const note = ref("");
const moving = ref(false);
// Only these codes may cross the sandbox boundary. Never display or log
// exception details, playback URLs or arbitrary labels from the player.
const playerErrors: readonly Reason[] = [
  "sdkLoad", "sdkExecute", "sdkExport", "sdkInit", "sdkBlocked", "sdkStop", "sdkError", "sdkWorker",
  "sdkSocket", "sdkDecode", "sdkWebGL", "leaseExpired",
];
const controls = [
  { label:"上", direction:0, icon:ArrowUp }, { label:"左", direction:6, icon:ArrowLeft },
  { label:"右", direction:2, icon:ArrowRight }, { label:"下", direction:4, icon:ArrowDown },
];
let retry: ReturnType<typeof setTimeout> | undefined;
let watchdog: ReturnType<typeof setTimeout> | undefined;
let attempts = 0;
let started = 0;
let step: Step = "cameraConnect";
let revision = 0;
let waiting: Promise<void> | undefined;
let acknowledge: (() => void) | undefined;
let sent = "";
let heldLease = "";

function stop(lease: string) {
  void invoke("camera360_stop", {device:props.device, lease}).catch(() => {});
}
function post(type: "record" | "flush", ticket?: string) {
  // A sandboxed frame without allow-same-origin has an opaque origin.
  player.value?.contentWindow?.postMessage({type, ticket}, "*");
}
function flush(): Promise<void> {
  if (waiting) return waiting;
  if (!sent || !player.value?.contentWindow) return Promise.resolve();
  sent = "";
  waiting = new Promise<void>(resolve => {
    const timer = setTimeout(() => {
      note.value = "保存最后一段超时，请核对网盘录像。";
      acknowledge?.();
    },20000);
    acknowledge = () => {
      clearTimeout(timer);
      acknowledge = waiting = undefined;
      resolve();
    };
    post("flush");
  });
  return waiting;
}
function startRecording() {
  if (!props.ticket || !ready.value || sent === props.ticket || waiting) return;
  sent = props.ticket;
  note.value = "";
  post("record", sent);
}
watch(() => props.ticket, ticket => {
  if (ticket) startRecording();
  else void flush();
});
defineExpose({device:props.device, lease:computed(() => frame.value?.lease), ready, flush});

function arm(ms: number) {
  clearTimeout(watchdog);
  watchdog = setTimeout(() => disconnect(
    ready.value ? "360 直播画面更新超时。" : catalog.steps[step] + "超时。", "timeout"
  ),ms);
}
async function disconnect(message: string, reason = reasonFor(message)) {
  if (problem.value) return;
  clearTimeout(watchdog);
  const current = ++revision;
  // A provider sign-in challenge needs user action. A single stream
  // rejection must not erase the saved login for the whole account.
  const again = reason !== "auth";
  const delay = again ? retrySeconds(++attempts) : 0;
  record("camera_playback",again ? "retry" : "error",{channel:props.channel,attempt:attempts,reason,
    step,elapsedMs:Math.round(performance.now()-started)});
  ready.value = false;
  problem.value = message;
  await flush();
  if (revision !== current) return;
  // A replacement stream inherits the same recording selection. Keep the
  // lease only during a short outage. The server expires it without pings.
  if (frame.value) {
    if (props.ticket) heldLease = frame.value.lease;
    else stop(frame.value.lease);
  }
  frame.value = undefined;
  if (!again) {
    if (heldLease) stop(heldLease);
    heldLease = "";
    return;
  }
  problem.value = message + " " + delay + " 秒后重连。";
  retry = setTimeout(connect, delay * 1000);
}
async function connect() {
  clearTimeout(retry);
  const current = ++revision;
  started = performance.now();
  step = "cameraConnect";
  problem.value = "";
  try {
    const opened = await invoke<Frame>("camera360_open", {device:props.device});
    if (current !== revision) return stop(opened.lease);
    heldLease = "";
    frame.value = opened;
    step = "camera360Wait";
    arm(25000);
  } catch (e) {
    if (current === revision) void disconnect(typeof e === "string" ? e : "无法打开 360 直播。");
  }
}
function receive(event: MessageEvent) {
  if (!frame.value || !event.source || event.source !== player.value?.contentWindow || event.origin !== "null") return;
  switch (event.data?.type) {
    case "loading":
      // Progress only annotates the deadline. Never let a stalled player
      // postpone a retry or reclassify an already live stream.
      if (problem.value || ready.value) return;
      switch (event.data.stage) {
        case "sdkLoad": step = "camera360Load"; break;
        case "sdkInit": step = "camera360Init"; break;
        case "sdkReady": step = "camera360Ready"; break;
      }
      break;
    case "playing":
      if (problem.value) return;
      if (!ready.value) {
        record("camera_playback",attempts ? "recovered" : "ok",{channel:props.channel,attempt:attempts,
          step:"cameraFirst",elapsedMs:Math.round(performance.now()-started)});
        ready.value = true;
        step = "cameraLive";
        startRecording();
      } else {
        attempts = 0;
      }
      arm(15000);
      break;
    case "error": {
      const reason = playerErrors.find(code => code === event.data.reason) ?? "sdkError";
      void disconnect(catalog.reasons[reason] + "。", reason);
      break;
    }
    case "flushed": acknowledge?.(); break;
    case "unsupported":
    case "recordError":
      note.value = event.data.type === "unsupported" ? "此设备不支持录制 360 画面。" : "本路录像失败，已停止录制。";
      if (props.ticket) void invoke("camera_record_stop",{feed:props.device,ticket:props.ticket}).catch(() => {});
      break;
  }
}
async function move(direction: number) {
  if (moving.value || !props.ptz || !frame.value || !ready.value) return;
  moving.value = true;
  note.value = "";
  try {
    await invoke("camera360_ptz",{device:props.device,lease:frame.value.lease,direction});
  } catch (e) {
    note.value = typeof e === "string" ? e : "云台操作失败，请重试。";
  } finally {
    moving.value = false;
  }
}
function fullscreen() {
  const button = expand.value;
  if (!button || !screen.value || !ready.value || exitTvFullscreen(button)) return;
  enterTvFullscreen(screen.value,button);
}
onMounted(() => {
  window.addEventListener("message",receive);
  void connect();
});
onBeforeUnmount(() => {
  ++revision;
  if (expand.value) exitTvFullscreen(expand.value);
  window.removeEventListener("message",receive);
  clearTimeout(retry);
  clearTimeout(watchdog);
  acknowledge?.();
  if (frame.value) stop(frame.value.lease);
  if (heldLease) stop(heldLease);
});
</script>

<template>
  <article :aria-label="name">
    <div class="heading">
      <strong class="file-name">{{ name }}</strong>
      <button type="button" :aria-label="'停止播放 ' + name" @click="$emit('stop')"><Square :size="15" /></button>
    </div>
    <div class="screen" ref="screen">
      <iframe v-if="frame" :key="frame.lease" ref="player" :src="frame.url" sandbox="allow-scripts" allow="autoplay"
        tabindex="-1" referrerpolicy="no-referrer" :title="name + ' 直播'" />
      <button type="button" ref="expand" :aria-label="name + ' 全屏'" :aria-disabled="!ready" @click="fullscreen">
        <span v-if="!ready" role="status">{{ problem ? "已断开" : "正在连接…" }}</span>
        <Maximize v-else :size="16" aria-hidden="true" />
        <span v-if="ticket && ready" class="recording">录像中</span>
      </button>
    </div>
    <p v-if="problem" role="status">{{ problem }}</p>
    <button v-if="problem" type="button" :disabled="!!frame" @click="connect">
      <RefreshCw :size="16" aria-hidden="true" />立即重连
    </button>
    <div v-if="ptz" class="controls" role="group" :aria-label="name + ' 云台'">
      <button v-for="item in controls" :key="item.direction" type="button" :aria-label="'云台向' + item.label"
        :aria-disabled="moving || !ready" @click="move(item.direction)">
        <component :is="item.icon" :size="18" aria-hidden="true" />
      </button>
    </div>
    <small v-if="note" role="alert" class="error">{{ note }}</small>
  </article>
</template>

<style scoped>
article { min-width:0; display:grid; align-content:start; gap:6px; }
.heading, .controls { display:flex; align-items:center; justify-content:space-between; gap:4px; min-width:0; }
.heading button, .controls button { padding:6px; min-width:0; }
.heading button { min-width:44px; }
.controls button { flex:1; min-height:44px; }
@media (max-width:455px) {
  article:not(:only-child) .controls { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); }
}
.screen { position:relative; aspect-ratio:16/9; overflow:hidden; border:0; width:100%; padding:0;
  background:black; border-radius:var(--radius); }
.screen button { position:absolute; inset:0; width:100%; height:100%; min-height:0; padding:0;
  background:transparent; color:white; border:0; outline-offset:-4px; box-shadow:none; }
.screen iframe { position:absolute; inset:0; width:100%; height:100%; border:0; pointer-events:none; }
.screen span { position:relative; }
.screen svg, .screen .recording { position:absolute; bottom:6px; right:6px; }
.screen .recording { left:6px; right:auto; background:var(--destructive); color:var(--background); padding:0 5px; border-radius:4px; }
[aria-disabled=true] { cursor:default; }
.controls [aria-disabled=true] { opacity:.55; }
</style>
