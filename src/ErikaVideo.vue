<script setup lang="ts">
import { onMounted, onBeforeUnmount, ref, watch } from "vue";
import type { Player } from "@aimessoft/liberika-web";

const props = defineProps<{ url: string; rate: number; start: number }>();
const emit = defineEmits<{ fallback: [position: number] }>();
const canvas = ref<HTMLCanvasElement>();
const playing = ref(false);
const ready = ref(false);
const duration = ref(0);
const time = ref(props.start);
let player: Player | undefined;
let stopped = false;
let timeout: ReturnType<typeof setTimeout>;

function fallback() {
  if (!stopped) emit("fallback", time.value);
}
function clock(seconds: number) {
  return Math.floor(seconds / 60) + ":" + String(Math.floor(seconds % 60)).padStart(2, "0");
}
function toggle() {
  if (!player) return;
  void (playing.value ? player.pause() : player.play()).catch(fallback);
}
function seek(event: Event) {
  void player?.seek((event.target as HTMLInputElement).valueAsNumber).catch(fallback);
}
watch(() => props.rate, rate => {
  if (ready.value) void player?.setRate(rate).catch(fallback);
});
onMounted(async () => {
  timeout = setTimeout(fallback, 20000);
  try {
    const { Player } = await import("@aimessoft/liberika-web");
    if (!canvas.value || stopped) return;
    const instance = await Player.create({ canvas: canvas.value });
    if (stopped) return void instance.destroy().catch(() => {});
    player = instance;
    player.addEventListener("error", fallback);
    player.addEventListener("timeupdate", () => { time.value = instance.currentTime; });
    player.addEventListener("play", () => { playing.value = true; });
    for (const event of ["pause", "ended"]) {
      player.addEventListener(event, () => { playing.value = false; });
    }
    const info = await player.open(props.url);
    if (stopped) return;
    duration.value = info.duration;
    if (props.start > 0 && props.start < info.duration) await instance.seek(props.start);
    if (stopped) return;
    await instance.setRate(props.rate);
    if (stopped) return;
    ready.value = true;
    clearTimeout(timeout);
    await instance.play();
  } catch { fallback(); }
});
onBeforeUnmount(() => {
  stopped = true;
  clearTimeout(timeout);
  void player?.destroy().catch(() => {});
});
</script>

<template>
  <canvas ref="canvas" aria-label="liberika 视频画面" />
  <p v-if="!ready" role="status">liberika 正在打开视频…</p>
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
