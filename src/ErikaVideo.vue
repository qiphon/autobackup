<script setup lang="ts">
import { record } from "./diagnostics";
import { onMounted, onBeforeUnmount, ref, watch } from "vue";
import type { Player } from "@aimessoft/liberika-web";

const props = defineProps<{ url: string; rate: number; start: number; software: boolean }>();
const emit = defineEmits<{ fallback: [position: number]; failed: [position: number, reason: string] }>();
const canvas = ref<HTMLCanvasElement>();
const playing = ref(false);
const ready = ref(false);
const duration = ref(0);
const time = ref(props.start);
let player: Player | undefined;
let stopped = false;
let timeout: ReturnType<typeof setTimeout>;

let failed = false;
function reportFailure(error: unknown) {
  if (stopped || failed) return;
  failed = true;
  clearTimeout(timeout);
  const cause = error instanceof CustomEvent ? error.detail : error;
  const message = String(cause);
  const reason = /timeout/i.test(message) ? "加载超时"
    : /fetch|network|range|HTTP/i.test(message) ? "无法读取视频流"
    : /audio|音频/i.test(message) ? "音频解码失败"
    : /decode|codec/i.test(message) ? "视频解码失败"
    : player ? "打开视频失败" : "渲染器初始化失败";
  record(props.software ? "erika_software" : "erika", reason);
  emit("failed", time.value, reason);
}
function fallback() {
  if (!stopped) emit("fallback", time.value);
}
function clock(seconds: number) {
  return Math.floor(seconds / 60) + ":" + String(Math.floor(seconds % 60)).padStart(2, "0");
}
function toggle() {
  if (!player) return;
  void (playing.value ? player.pause() : player.play()).catch(reportFailure);
}
function seek(event: Event) {
  void player?.seek((event.target as HTMLInputElement).valueAsNumber).catch(reportFailure);
}
watch(() => props.rate, rate => {
  if (ready.value) void player?.setRate(rate).catch(reportFailure);
});
onMounted(async () => {
  record(props.software ? "erika_software" : "erika", "start");
  timeout = setTimeout(() => reportFailure("timeout"), 30000);
  try {
    const { Player } = await import("@aimessoft/liberika-web");
    if (!canvas.value || stopped) return;
    const instance = await Player.create({ canvas: canvas.value, renderer: props.software ? "webgl2" : "auto" });
    if (stopped) return void instance.destroy().catch(() => {});
    player = instance;
    player.addEventListener("error", reportFailure);
    player.addEventListener("timeupdate", () => { time.value = instance.currentTime; });
    player.addEventListener("play", () => { playing.value = true; });
    for (const event of ["pause", "ended"]) {
      player.addEventListener(event, () => { playing.value = false; });
    }
    const info = props.software ? await player.open(props.url, { hardwareDecode: false }) : await player.open(props.url);
    if (stopped) return;
    duration.value = info.duration;
    if (props.start > 0 && props.start < info.duration) await instance.seek(props.start);
    if (stopped) return;
    await instance.setRate(props.rate);
    if (stopped) return;
    ready.value = true;
    record(props.software ? "erika_software" : "erika");
    clearTimeout(timeout);
    await instance.play();
  } catch (error) { reportFailure(error); }
});
onBeforeUnmount(() => {
  stopped = true;
  clearTimeout(timeout);
  void player?.destroy().catch(() => {});
});
</script>

<template>
  <canvas ref="canvas" aria-label="liberika 视频画面" />
  <p v-if="!ready" role="status">{{ software ? "liberika 正在尝试软件解码…" : "liberika 正在打开视频…" }}</p>
  <input v-if="ready && duration > 0" type="range" min="0" :max="duration" :value="time"
    step="0.1" aria-label="播放进度" @change="seek" />
  <div class="controls">
    <button v-if="ready" @click="toggle">{{ playing ? "暂停" : "播放" }}</button>
    <small v-if="ready">{{ clock(time) }} / {{ clock(duration) }}</small>
    <button @click="fallback">切换兼容播放</button>
  </div>
</template>

<style scoped>
canvas { flex: 1; min-height: 0; width: 100%; object-fit: contain; background: black; }
.controls { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
input { width: 100%; accent-color: var(--primary); }
</style>
