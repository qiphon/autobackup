<script setup lang="ts">
import { Maximize, RefreshCw, Square } from "@lucide/vue";
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import CameraAccount from "./CameraAccount.vue";
import { waitForPlaybackSave, type CameraSession, type Login } from "./cameraMemory";
import { cameraFailure, retrySeconds } from "./cameraRecovery";
import TvFullscreen from "./TvFullscreen.vue";
import { invoke, record } from "./diagnostics";
import { television } from "./tvNavigation";
import { enterTvFullscreen, exitTvFullscreen } from "./tvMedia";

const props = defineProps<{
  name: string; address: string; host: string; username?: string; password?: string;
  resume?: boolean; localIp?: string; recording?: string[];
  channel: number; layout?: "nine" | "featured"; main?: boolean; offPage: boolean;
}>();
const emit = defineEmits<{ started: []; playing: [login: Login]; stop: []; promote: []; manage: [] }>();
const username = ref(props.username ?? "");
const password = ref(props.password ?? "");
const error = ref("");
const delay = ref(0);
let reconnect: ReturnType<typeof setTimeout> | undefined;
let watchdog: ReturnType<typeof setTimeout> | undefined;
let attempts = 0;
let confirmed = false;
let started = 0;
let firstFrame: number | undefined;
const stallMs = 15_000;
const fullscreenError = ref("");
const ready = ref(false);
const canvas = ref<HTMLCanvasElement>();
const stopButton = ref<HTMLButtonElement>();
const fullscreen = ref<InstanceType<typeof TvFullscreen>>();
let expandOnFrame: AbortSignal | undefined;
function expandReady() {
  if (!expandOnFrame || !ready.value) return;
  if (!expandOnFrame.aborted && !document.hidden && television.value) fullscreen.value?.expand();
  expandOnFrame = undefined;
}
watch(ready, expandReady, {flush:"post"});
function startOnTv(signal: AbortSignal, single: boolean, wake: boolean) {
  // A TV may have kept the webview alive but disconnected the network in standby.
  if (wake && error.value && props.resume && !username.value && !password.value) void play();
  if (single && !error.value) {
    expandOnFrame = signal;
    expandReady();
  }
}
// A resumed or off-page feed is recordable once it has actually decoded.
const decodedId = ref<string>();
const recordable = computed(() => decodedId.value ?
  {id: decodedId.value, channel:props.channel} : undefined);
const recordingNow = computed(() => decodedId.value && props.recording?.includes(decodedId.value));
const failedAddress = computed(() => error.value ? props.address : undefined);
defineExpose({startOnTv, recordable, failedAddress});
const tile = ref<HTMLButtonElement>();
const promote = computed(() => props.layout === "featured" && !props.main);
const action = computed(() => delay.value ? "立即重连" : error.value ? "返回列表重试" : promote.value ? "设为主画面" : "全屏");
function select() {
  if (delay.value) retry();
  else if (error.value) emit("manage");
  else if (promote.value) emit("promote");
  else if (ready.value && canvas.value && tile.value) enterTvFullscreen(canvas.value, tile.value);
}
const canExpand = document.fullscreenEnabled;
const decodeError = "当前设备无法解码此视频，请尝试摄像头的 H.264 子码流。";
let revision = 0;
let session: string | undefined;
let decoder: VideoDecoder | undefined;

function close(id: string) {
  void invoke("camera_stop", { id }).catch(() => {});
}
function release() {
  clearTimeout(reconnect);
  clearTimeout(watchdog);
  delay.value = 0;
  expandOnFrame = undefined;
  if (tile.value) exitTvFullscreen(tile.value);
  ++revision;
  if (session) close(session);
  session = decodedId.value = undefined;
  if (decoder && decoder.state !== "closed") decoder.close();
  decoder = undefined;
  ready.value = false;
  password.value = "";
}
function fail(message: string, fault = cameraFailure(message)) {
  const live = firstFrame !== undefined;
  const step = live ? "cameraLive" : session ? "cameraConnect" : "cameraOpen";
  const elapsedMs = Math.round(performance.now() - (firstFrame ?? started));
  // Brief flashes of video must not reset the backoff for a flapping camera.
  if (live && elapsedMs >= 30_000) attempts = 0;
  // After Android wakes, Wi-Fi can be visible before its routes exist.
  // Recheck a missing route briefly. A conflicting route, changed subnet
  // or refusal must wait for the user, without opening another connection.
  const waitingForLan = step === "cameraOpen" && attempts < 3 &&
    (fault.reason === "cameraNoRoute" || fault.reason === "cameraInterface");
  const again = (fault.retry || waitingForLan) && !document.hidden && !username.value && !password.value &&
    (props.resume || confirmed);
  const expand = expandOnFrame;
  release();
  error.value = message;
  if (again) {
    expandOnFrame = expand;
    delay.value = retrySeconds(++attempts);
    reconnect = setTimeout(() => {
      if (!document.hidden) void play();
    }, delay.value * 1000);
  }
  record("camera_playback", again ? "retry" : "error", {
    channel:props.channel, attempt:attempts, elapsedMs, reason:fault.reason,
    step,
  });
}

async function play() {
  clearTimeout(reconnect);
  delay.value = 0;
  const request = ++revision;
  started = performance.now();
  firstFrame = undefined;
  error.value = fullscreenError.value = "";
  try {
    const resume = (props.resume || confirmed) && !username.value.trim() && !password.value;
    if (resume && confirmed) {
      await waitForPlaybackSave();
      if (request !== revision) return;
    }
    let login: Login | undefined = resume ? undefined : {username: username.value.trim(), password: password.value};
    const opening = invoke<CameraSession | string>("camera_open", {
      address: props.address, localIp:props.localIp || null, ...(login ?? {username:"", password:"", resume:true}),
    });
    password.value = "";
    // Older native builds returned only the id. A new login must keep
    // the opening subnet through asynchronous decode and vault writes.
    const opened = await opening;
    const id = typeof opened === "string" ? opened : opened.id;
    if (login && typeof opened !== "string") login.subnet = opened.subnet;
    if (request !== revision) return close(id);
    session = id;
    await nextTick();
    if (request !== revision) return;
    const screen = canvas.value!;
    const context = screen.getContext("2d");
    if (!context) return fail(decodeError);

    // A WebView decoder can silently stop producing frames while RTSP is
    // still delivering packets. Arm once per stream, not once per packet.
    let lastOutput: number | undefined;
    function checkOutput() {
      if (request !== revision || lastOutput === undefined) return;
      const remaining = stallMs - (performance.now() - lastOutput);
      if (remaining > 0) watchdog = setTimeout(checkOutput, remaining);
      else fail("画面解码超时，请检查摄像头或切换至 H.264 子码流。", {reason:"decode",retry:true});
    }
    function decoderFailed() {
      if (request === revision) fail(decodeError, {reason:"decode",retry:confirmed});
    }
    decoder = new VideoDecoder({
      output(frame) {
        try {
          // Keep the reference frames for instant page changes, but skip hidden canvas uploads.
          if (request !== revision) return;
          // camera_open only allocates a session. A decoded frame confirms the login.
          lastOutput = performance.now();
          if (firstFrame === undefined) {
            firstFrame = lastOutput;
            confirmed = true;
            decodedId.value = id;
            record("camera_playback", attempts ? "recovered" : "ok", {
              channel:props.channel, attempt:attempts, step:"cameraFirst", elapsedMs:Math.round(firstFrame-started),
            });
          }
          if (login) {
            username.value = "";
            emit("playing", login);
            login = undefined;
          }
          if (props.offPage) return;
          if (screen.width !== frame.displayWidth) screen.width = frame.displayWidth;
          if (screen.height !== frame.displayHeight) screen.height = frame.displayHeight;
          context.drawImage(frame, 0, 0);
          ready.value = true;
        } catch {
          decoderFailed();
        } finally {
          frame.close();
        }
      },
      error: decoderFailed,
    });

    let codec = "";
    while (request === revision) {
      const packet = await invoke<ArrayBuffer>("camera_frame", { id });
      if (request !== revision) return;
      const bytes = new Uint8Array(packet);
      // Match camera::next_frame. A codec name marks a self-contained keyframe.
      const size = bytes[0];
      if (bytes.length <= 9 + size) return fail(decodeError);
      if (decoder.decodeQueueSize > 8) {
        decoder.reset();
        codec = "";
      }
      if (size) {
        const next = new TextDecoder().decode(bytes.subarray(9, 9 + size));
        if (next !== codec) {
          codec = next;
          decoder.configure({codec, optimizeForLatency: true});
        }
      }
      if (!codec) continue;
      if (lastOutput === undefined) {
        lastOutput = performance.now();
        watchdog = setTimeout(checkOutput, stallMs);
      }
      const timestamp = Number(new DataView(bytes.buffer).getBigInt64(1, true));
      decoder.decode(new EncodedVideoChunk({
        timestamp, type: size ? "key" : "delta", data: bytes.subarray(9 + size),
      }));
    }
  } catch (reason) {
    if (request !== revision) return;
    if (typeof reason === "string") fail(reason);
    else fail(decodeError, {reason:"decode",retry:confirmed});
  }
}

function retry() {
  if (!error.value) return;
  void play();
  void nextTick(() => {
    if (document.activeElement === document.body) stopButton.value?.focus();
  });
}

onMounted(() => {
  void play();
  emit("started");
});
onBeforeUnmount(release);
</script>

<template>
  <section v-show="!offPage" data-camera :class="{ compact: layout }" :data-main="main ? '' : undefined" :aria-label="name + ' ' + host">
    <header v-if="!layout"><strong class="file-name" :title="name">{{ name }}</strong><small v-if="recordingNow" class="recording">录像中</small><small>{{ host }}</small></header>
    <div v-if="delay && !layout" class="reconnecting">
      <p role="status">{{ error }} {{ delay }} 秒后自动重连。</p>
      <button type="button" class="retry" @click="retry"><RefreshCw :size="16" aria-hidden="true" />立即重连</button>
    </div>
    <form v-else-if="error && !layout" autocomplete="off" @submit.prevent="retry">
      <p role="alert" class="error">{{ error }}</p>
      <small v-if="resume || confirmed">留空重试会使用上次保存的登录信息。也可在“添加摄像头”中重新搜索或输入地址。</small>
      <CameraAccount v-model:username="username" v-model:password="password" />
      <button type="submit" class="retry"><RefreshCw :size="16" aria-hidden="true" />重试</button>
    </form>
    <div v-else-if="!error" class="preview">
      <canvas ref="canvas" :aria-label="name + ' 实时画面'" @click="tile && exitTvFullscreen(tile)"></canvas>
      <span v-if="!ready" role="status">正在连接摄像头，等待首帧…</span>
    </div>
    <button v-if="layout" ref="tile" type="button" class="tile" :aria-label="name + ' ' + host + ' ' + action" @click="select">
      <span v-if="recordingNow" class="recording">录像中</span>
      <span v-if="delay" class="failed">{{ delay }} 秒后自动重连 · 立即重连</span>
      <span v-else-if="error" class="failed">无法播放 · 返回列表重试</span>
      <span class="caption">
        <span v-if="main" class="badge">主画面</span>
        <span class="file-name">{{ channel }} · {{ name }}</span>
        <span v-if="!error" class="hint">{{ action }}</span>
      </span>
    </button>
    <div v-else class="actions">
      <button type="button" ref="stopButton" @click="emit('stop')"><Square :size="16" aria-hidden="true" />停止播放</button>
      <TvFullscreen ref="fullscreen" v-if="television && ready" :target="canvas" :label="name + ' 全屏'" />
      <button v-else-if="canExpand && ready" type="button"
        @click="canvas?.requestFullscreen().catch(() => fullscreenError = '当前设备无法全屏。')">
        <Maximize :size="16" aria-hidden="true" />全屏
      </button>
    </div>
    <p v-if="fullscreenError" role="alert" class="error">{{ fullscreenError }}</p>
  </section>
</template>

<style scoped>
section, form, .reconnecting { display: grid; min-width: 0; gap: 10px; align-content: start; }
header, .actions { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
header strong { flex: 1 1 7em; }
.actions, .retry { justify-self: start; }
.preview { position: relative; aspect-ratio: 16 / 9; display: grid; place-items: center;
  padding: 0; background: #09090b; color: white; border-radius: var(--radius); overflow: hidden; }
.preview span { padding: 8px; text-align: center; font-size: 14px; }
canvas { position: absolute; width: 100%; height: 100%; object-fit: contain; }
.compact { position: relative; display: block; min-height: 0; background: #09090b; border-radius: var(--radius); }
.compact .preview { width: 100%; height: 100%; aspect-ratio: auto; }
.compact .tile {
  position: absolute; inset: 0; width: 100%; height: 100%; padding: 0; border: 0;
  color: white; background: transparent; box-shadow: none;
}
.caption {
  display: flex; align-items: center; gap: .5rem; position: absolute; inset: auto 0 0;
  background: linear-gradient(transparent, rgb(0 0 0 / .82)); border-radius: 0 0 var(--radius) var(--radius);
  padding: 1.3rem .65rem .45rem; text-shadow: 0 1px 3px #000;
}
.badge, .hint { flex: none; font-size: .85em; }
.badge { background: var(--primary); color: var(--primary-foreground); border-radius: .3rem; padding: .1em .4em; text-shadow: none; }
.hint { margin-left: auto; display: none; }
.tile:is(:focus,:hover) .hint { display: inline; }
.recording { color: var(--destructive); background: var(--danger-muted); font-size: 12px;
  font-weight: 600; padding: .1em .45em; border-radius: .4em; }
.tile .recording { position: absolute; top: .4em; left: .4em; }
.failed { font-size: .9em; padding-bottom: 1.5rem; }
@media (max-width: 760px) {
  .compact .tile { font-size: 12px; }
  .caption { padding: 1rem .35rem .25rem; }
  .tile:is(:focus,:hover) .hint { display: none; }
}
</style>
