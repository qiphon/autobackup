<script setup lang="ts">
import { Maximize, RefreshCw, Square } from "@lucide/vue";
import { nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import CameraAccount from "./CameraAccount.vue";
import TvFullscreen from "./TvFullscreen.vue";
import { invoke } from "./diagnostics";
import { television } from "./tvNavigation";

const props = defineProps<{ name: string; address: string; host: string; username?: string; password?: string }>();
const emit = defineEmits<{ started: []; stop: [] }>();
const username = ref(props.username ?? "");
const password = ref(props.password ?? "");
const error = ref("");
const fullscreenError = ref("");
const ready = ref(false);
const canvas = ref<HTMLCanvasElement>();
const stopButton = ref<HTMLButtonElement>();
const canExpand = document.fullscreenEnabled;
const decodeError = "当前设备无法解码此视频，请尝试摄像头的 H.264 子码流。";
let revision = 0;
let session: string | undefined;
let decoder: VideoDecoder | undefined;

function close(id: string) {
  void invoke("camera_stop", { id }).catch(() => {});
}
function release() {
  ++revision;
  if (session) close(session);
  session = undefined;
  if (decoder && decoder.state !== "closed") decoder.close();
  decoder = undefined;
  ready.value = false;
  password.value = "";
}
function fail(message: string) {
  release();
  error.value = message;
}

async function play() {
  const request = ++revision;
  error.value = fullscreenError.value = "";
  try {
    const opening = invoke<string>("camera_open", {
      address: props.address, username: username.value.trim(), password: password.value,
    });
    password.value = "";
    const id = await opening;
    if (request !== revision) return close(id);
    session = id;
    await nextTick();
    if (request !== revision) return;
    const screen = canvas.value!;
    const context = screen.getContext("2d");
    if (!context) return fail(decodeError);

    decoder = new VideoDecoder({
      output(frame) {
        try {
          if (request !== revision) return;
          if (screen.width !== frame.displayWidth) screen.width = frame.displayWidth;
          if (screen.height !== frame.displayHeight) screen.height = frame.displayHeight;
          context.drawImage(frame, 0, 0);
          ready.value = true;
        } finally {
          frame.close();
        }
      },
      error() { if (request === revision) fail(decodeError); },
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
      const timestamp = Number(new DataView(bytes.buffer).getBigInt64(1, true));
      decoder.decode(new EncodedVideoChunk({
        timestamp, type: size ? "key" : "delta", data: bytes.subarray(9 + size),
      }));
    }
  } catch (reason) {
    if (request === revision) fail(typeof reason === "string" ? reason : decodeError);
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
  <section data-camera :aria-label="name + ' ' + host">
    <header><strong class="file-name" :title="name">{{ name }}</strong><small>{{ host }}</small></header>
    <form v-if="error" autocomplete="off" @submit.prevent="retry">
      <p role="alert" class="error">{{ error }}</p>
      <CameraAccount v-model:username="username" v-model:password="password" />
      <button type="submit" class="retry"><RefreshCw :size="16" aria-hidden="true" />重试</button>
    </form>
    <div v-else class="preview">
      <canvas ref="canvas" :aria-label="name + ' 实时画面'"></canvas>
      <span v-if="!ready" role="status">正在连接摄像头，等待首帧…</span>
    </div>
    <div class="actions">
      <button type="button" ref="stopButton" @click="emit('stop')"><Square :size="16" aria-hidden="true" />停止播放</button>
      <TvFullscreen v-if="television && ready" :target="canvas" :label="name + ' 全屏'" />
      <button v-else-if="canExpand && ready" type="button"
        @click="canvas?.requestFullscreen().catch(() => fullscreenError = '当前设备无法全屏。')">
        <Maximize :size="16" aria-hidden="true" />全屏
      </button>
    </div>
    <p v-if="fullscreenError" role="alert" class="error">{{ fullscreenError }}</p>
  </section>
</template>

<style scoped>
section, form { display: grid; min-width: 0; gap: 10px; align-content: start; }
header, .actions { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
header strong { flex: 1 1 7em; }
.actions, .retry { justify-self: start; }
.preview { position: relative; aspect-ratio: 16 / 9; display: grid; place-items: center;
  padding: 0; background: #09090b; color: white; border-radius: var(--radius); overflow: hidden; }
.preview span { padding: 8px; text-align: center; font-size: 14px; }
canvas { position: absolute; width: 100%; height: 100%; object-fit: contain; }
</style>
