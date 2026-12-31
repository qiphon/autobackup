<script setup lang="ts">
import TvFullscreen from "./TvFullscreen.vue";
import { ref, watch } from "vue";
import { television } from "./tvNavigation";
import { ZoomIn, ZoomOut } from "@lucide/vue";
import MediaLoading from "./MediaLoading.vue";

const props = defineProps<{ name: string; url?: string; hasNeighbors?: boolean }>();
const emit = defineEmits<{ error: [event: Event]; step: [delta: number] }>();
const stage = ref<HTMLElement>();
const image = ref<HTMLImageElement>();
const loaded = ref(false);
const scale = ref(1);
const x = ref(0);
const y = ref(0);
let timeout: ReturnType<typeof setTimeout>;
function failed(e: Event) {
  clearTimeout(timeout);
  emit("error", e);
}
function finish() {
  clearTimeout(timeout);
  loaded.value = true;
}
watch(() => props.url, (url, _, cleanup) => {
  loaded.value = false;
  scale.value = 1;
  x.value = y.value = 0;
  if (url) timeout = setTimeout(() => image.value?.dispatchEvent(new Event("error")), 60000);
  cleanup(() => clearTimeout(timeout));
}, { immediate: true });

function move(dx: number, dy: number) {
  const box = image.value;
  if (!box) return;
  const fit = Math.min(box.clientWidth / (box.naturalWidth || 1), box.clientHeight / (box.naturalHeight || 1));
  const limitX = Math.max(0, (box.naturalWidth * fit * scale.value - box.clientWidth) / 2);
  const limitY = Math.max(0, (box.naturalHeight * fit * scale.value - box.clientHeight) / 2);
  x.value = Math.max(-limitX, Math.min(limitX, x.value + dx));
  y.value = Math.max(-limitY, Math.min(limitY, y.value + dy));
}
function zoom(value: number) {
  scale.value = Math.max(1, Math.min(4, value));
  move(0, 0);
}

function remote(event: Event) {
  const {key, repeat} = (event as CustomEvent<{key:string; repeat:boolean}>).detail;
  if (["Enter","DPadCenter","Select"].includes(key)) {
    if (loaded.value && !repeat) zoom(scale.value > 1 ? 1 : 2);
  } else if (!loaded.value || !image.value) return;
  else if (key === "MediaFastForward" || key === "MediaRewind") {
    zoom(scale.value + (key === "MediaFastForward" ? 0.5 : -0.5));
  } else if (scale.value > 1 && key.startsWith("Arrow")) {
    const step = Math.max(1, Math.round(Math.min(image.value.clientWidth, image.value.clientHeight) / 5));
    move(key === "ArrowRight" ? -step : key === "ArrowLeft" ? step : 0,
      key === "ArrowDown" ? -step : key === "ArrowUp" ? step : 0);
  } else if (props.hasNeighbors && (key === "ArrowRight" || key === "ArrowLeft")) {
    emit("step", key === "ArrowRight" ? 1 : -1);
  } else return;
  event.preventDefault();
}

const points = new Map<number, {x:number; y:number}>();
let swipe: {x:number; y:number} | undefined;
function distance() {
  const [a,b] = [...points.values()];
  return Math.hypot(a.x-b.x, a.y-b.y);
}
function down(e: PointerEvent) {
  if (e.button !== 0 || points.size >= 2) return;
  (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId);
  const point = {x:e.clientX, y:e.clientY};
  points.set(e.pointerId, point);
  swipe = points.size === 1 && scale.value === 1 ? point : undefined;
}
function drag(e: PointerEvent) {
  const old = points.get(e.pointerId);
  if (!old) return;
  const before = points.size === 2 ? distance() : 0;
  points.set(e.pointerId, {x:e.clientX, y:e.clientY});
  if (before) zoom(scale.value * distance() / before);
  else if (scale.value > 1) move(e.clientX-old.x, e.clientY-old.y);
}
function end(e: PointerEvent) {
  if (!points.delete(e.pointerId)) return;
  const start = swipe;
  swipe = undefined;
  if (!start || e.type !== "pointerup" || scale.value !== 1) return;
  const dx = e.clientX-start.x;
  if (Math.abs(dx) > 50 && Math.abs(dx) > Math.abs(e.clientY-start.y)*1.5) emit("step",dx < 0 ? 1 : -1);
}
</script>

<template>
  <div ref="stage" class="photo-stage" :tabindex="television ? 0 : undefined" data-tv-photo
    :aria-label="name" @tv-photo="remote" :aria-busy="!loaded" @pointerdown="down" @pointermove="drag"
    @pointerup="end" @pointercancel="end" @lostpointercapture="end" @dblclick="zoom(scale > 1 ? 1 : 2)">
    <img v-if="url" :key="url" ref="image" :alt="name" :src="url" draggable="false" @load="finish"
      @error="failed"
      :style="{ transform: 'translate('+x+'px,'+y+'px) scale('+scale+')', opacity: loaded ? 1 : 0 }" />
    <MediaLoading v-if="!loaded" :title="url ? '正在加载图片…' : '正在获取网盘链接…'" />
    <span v-else-if="television" :key="scale" class="photo-hint">{{ scale > 1 ? "方向键平移 · 确定还原" : (hasNeighbors ? "左右切换 · " : "") + "确定放大" }}</span>
  </div>
  <div v-show="loaded" class="zoom" role="group" aria-label="缩放图片">
    <TvFullscreen :target="stage" label="图片全屏" />
    <button aria-label="缩小" :disabled="scale <= 1" @click="zoom(scale - 0.5)"><ZoomOut :size="18" /></button>
    <button aria-label="还原图片" @click="zoom(1)">{{ Math.round(scale * 100) }}%</button>
    <button aria-label="放大" :disabled="scale >= 4" @click="zoom(scale + 0.5)"><ZoomIn :size="18" /></button>
  </div>
</template>

<style scoped>
.photo-stage { position: relative; flex: 1; min-height: 120px; overflow: hidden; touch-action: none; user-select: none; display: grid; border-radius: var(--radius); background: #09090b; }
img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; pointer-events: none; }
.photo-hint { display:none; position:absolute; justify-self:center; bottom:.5rem; padding:.25rem .75rem;
  background:rgb(0 0 0 / 70%); border-radius:var(--radius); color:white; font-size:.85rem; pointer-events:none; }
.photo-stage:focus .photo-hint, [data-tv-fullscreen] .photo-hint { display:block; animation:dismiss-hint 3s forwards; }
@keyframes dismiss-hint { 0%,80% { opacity:1; } 100% { opacity:0; } }
.zoom { display: flex; justify-content: center; gap: 8px; }
.zoom button { min-width: 44px; min-height: 44px; }
</style>
