<script setup lang="ts">
import { ArrowLeft, ChevronLeft, ChevronRight, CloudUpload, Grid2X2, Grid3X3, LayoutPanelLeft, Square } from "@lucide/vue";
import { computed, nextTick, ref, watch } from "vue";
import CameraPreview from "./CameraPreview.vue";
import { recordingLabels } from "./cameraCloud";
import { pageSize, type Camera, type CameraView, type Login } from "./cameraMemory";
import { exitTvFullscreen } from "./tvMedia";
import { television, tvKeyName } from "./tvNavigation";

export type CameraStream = Camera & Partial<Login> & { host: string; resume?: boolean; localIp?: string; key?: symbol };
type Layout = "nine" | "featured";
const props = defineProps<{ streams: CameraStream[]; view: CameraView; android?: boolean; recording?: string[] }>();
const emit = defineEmits<{
  started: [index: number]; playing: [index: number, login: Login]; change: [view: CameraView];
  stop: [index: number]; stopAll: []; record: []; stopRecording: [];
}>();
const mobile = computed(() => props.android && !television.value);
const supportsWall = computed(() => television.value || props.android);
const smallGrid = computed(() => mobile.value && props.streams.length <= 4);
const layouts = computed(() => [
  { id: "nine", label: smallGrid.value ? "宫格播放" : "九宫格", icon: smallGrid.value ? Grid2X2 : Grid3X3 },
  { id: "featured", label: "一大多小", icon: LayoutPanelLeft },
] as const);
const dialog = ref<HTMLDialogElement>();
const grid = ref<HTMLElement>();
const layout = ref<Layout>();
const previews = ref<InstanceType<typeof CameraPreview>[]>([]);
const page = computed(() => props.view.page);
const pages = computed(() => Math.ceil(props.streams.length / pageSize));
const first = computed(() => page.value * pageSize);
const count = computed(() => Math.min(pageSize, props.streams.length - first.value));
const automaticGrid = computed(() => layout.value === "nine" && count.value <= 4 &&
  (mobile.value || props.view.layout === "list"));
const tvFallback = computed(() => automaticGrid.value && television.value);
const main = computed(() => {
  const address = props.view.featured[page.value];
  const index = props.streams.findIndex(camera => camera.address === address);
  return index >= first.value && index < first.value + count.value ? index : first.value;
});
let opener: HTMLButtonElement | undefined;

function focusCamera(index: number, retry = false) {
  const wall = grid.value;
  const tiles = wall?.querySelectorAll<HTMLElement>("[data-camera]");
  const tile = tiles?.[Math.min(index, tiles.length - 1)];
  const target = tile?.querySelector<HTMLElement>(retry ? "input" : "button");
  target?.focus({preventScroll: true});
  if (!layout.value) {
    const visible = wall && wall.offsetHeight <= window.innerHeight ? wall : tile;
    visible?.scrollIntoView?.({block: "nearest"});
  }
}
function restore(launch?: AbortSignal, wake = false) {
  if (!supportsWall.value || launch?.aborted || (launch && !television.value)) return false;
  const single = props.streams.length === 1;
  if (launch) {
    if (single) focusCamera(0);
    for (const preview of previews.value) preview.startOnTv(launch, single, wake);
  }
  if (single) return !!launch;
  // A TV startup fills the screen even for the ordinary list. This fallback
  // should not replace a layout the user explicitly selected.
  if (props.view.layout === "list" && !launch) return false;
  show(props.view.layout === "list" ? "nine" : props.view.layout, false);
  return true;
}
function openGrid() {
  if (mobile.value && props.streams.length > 1) show("nine");
}
const labels = computed(() => recordingLabels(props.streams.map(stream => stream.name)));
const recordable = computed(() => previews.value.flatMap(item => item.recordable ?? [])
  .sort((a,b) => a.channel - b.channel)
  .map(({id,channel}) => ({id, name:labels.value[channel-1]})));
function record() {
  if (props.recording?.length) return emit("stopRecording");
  leave();
  void nextTick(() => emit("record"));
}
const failedAddresses = computed(() => new Set(previews.value.map(item => item.failedAddress)));
defineExpose({ focusCamera, restore, openGrid, recordable, failedAddresses });

function show(mode: Layout, remember = true) {
  if (!layout.value) {
    opener = grid.value?.parentElement?.querySelector<HTMLButtonElement>(`[data-layout="${mode}"]`) ?? undefined;
    const panel = dialog.value!;
    if (panel.showModal) panel.showModal();
    else panel.open = true;
  }
  layout.value = mode;
  if (remember && mode !== props.view.layout) emit("change", {...props.view, layout: mode});
  void nextTick(() => focusCamera(mode === "featured" ? main.value : first.value));
}
function turn(delta: number) {
  emit("change", {...props.view, page: page.value + delta});
  void nextTick(() => focusCamera(layout.value === "featured" ? main.value : first.value));
}
function promote(index: number) {
  const featured = [...props.view.featured];
  featured[page.value] = props.streams[index].address;
  emit("change", {...props.view, featured});
}
// Back closes the viewer to manage cameras, not the saved layout.
function leave(retry?: number) {
  if (!layout.value) return;
  layout.value = undefined;
  const panel = dialog.value;
  if (panel?.open) {
    if (panel.close) panel.close();
    else panel.open = false;
  }
  const button = opener;
  opener = undefined;
  void nextTick(() => {
    if (retry !== undefined) focusCamera(retry, true);
    else if (button?.isConnected) button.focus();
  });
}
function back(event: Event) {
  if (event.defaultPrevented) return;
  event.preventDefault();
  event.stopImmediatePropagation();
  if (event instanceof KeyboardEvent && event.repeat) return;
  // Android phones don't install the TV navigation handler. Peel off a
  // fullscreen feed before closing the wall, including WebView fallback mode.
  if (dialog.value?.hasAttribute("data-tv-expanded") && exitTvFullscreen()) return;
  leave();
}
function keydown(event: KeyboardEvent) {
  if (["Escape", "Back", "GoBack", "BrowserBack"].includes(tvKeyName(event))) back(event);
}
// TV navigation handles single-camera fullscreen first, then the wall, then the app.
watch(() => !!layout.value, (open, _, cleanup) => {
  if (!open) return;
  window.addEventListener("autobackup-back", back, true);
  window.addEventListener("keydown", keydown, true);
  cleanup(() => {
    window.removeEventListener("autobackup-back", back, true);
    window.removeEventListener("keydown", keydown, true);
  });
});
watch(supportsWall, enabled => { if (!enabled) leave(); });
</script>

<template>
  <div class="monitor" :class="{mobile, recordable:!!recording}">
    <dialog ref="dialog" data-camera-wall :role="layout ? 'dialog' : undefined" :aria-modal="layout ? true : undefined"
      aria-label="摄像头多画面" @cancel="back"></dialog>
    <!-- Move the existing players into the dialog without replacing decoders or canvases. -->
    <Teleport :to="dialog ?? 'body'" :disabled="!layout">
      <div v-if="streams.length > 1" class="toolbar">
        <strong>{{ streams.length }} 路摄像头{{ tvFallback ? " · 自动布局" : "" }}</strong>
        <template v-if="supportsWall">
          <button v-for="item in layouts" :key="item.id" type="button"
            :data-layout="item.id" :aria-pressed="layout && !tvFallback && layout === item.id" @click="show(item.id)">
            <component :is="item.icon" :size="18" aria-hidden="true" />{{ item.label }}
          </button>
        </template>
        <template v-if="layout">
          <template v-if="pages > 1">
            <button type="button" :disabled="page === 0" @click="turn(-1)">
              <ChevronLeft :size="16" aria-hidden="true" />上一页
            </button>
            <span role="status">{{ page + 1 }} / {{ pages }}</span>
            <button type="button" :disabled="page + 1 === pages" @click="turn(1)">
              下一页<ChevronRight :size="16" aria-hidden="true" />
            </button>
          </template>
          <button v-if="recording" type="button" class="record" :class="{live:recording.length}" @click="record">
            <component :is="recording.length ? Square : CloudUpload" :size="16" aria-hidden="true" />
            {{ recording.length ? "停止录像" : "网盘录像" }}
          </button>
          <button type="button" @click="leave()"><ArrowLeft :size="16" aria-hidden="true" />返回列表</button>
        </template>
        <button v-else type="button" @click="$emit('stopAll')">
          <Square :size="16" aria-hidden="true" />全部停止
        </button>
      </div>
      <div ref="grid" class="streams" :class="[layout, {quad: !layout && streams.length === 4, automaticGrid}]" :data-count="count">
        <CameraPreview ref="previews" v-for="(camera, index) in streams" :key="camera.key ?? camera.address" v-bind="camera"
          :recording="recording" :channel="index + 1" :off-page="!!layout && (index < first || index >= first + count)"
          :layout="layout" :main="layout === 'featured' && index === main"
          @playing="emit('playing', index, $event)" @promote="promote(index)" @manage="leave(index)"
          @started="$emit('started', index)" @stop="$emit('stop', index)" />
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.monitor, .streams { display: grid; min-width: 0; gap: 12px; }
.toolbar { display: flex; align-items: center; flex-wrap: wrap; gap: 10px; }
.toolbar strong { margin-right: auto; }
.live { color: var(--destructive); background: var(--danger-muted); }
.streams { grid-template-columns: repeat(auto-fit,minmax(min(100%, 18rem),1fr)); gap: 18px 12px; }
.quad {
  grid-template-columns: repeat(auto-fit,minmax(min(100%, max(18rem, 34%)),1fr));
  width: 100%; max-width: max(40rem, calc((100vh - 14rem) * 16 / 9)); margin-inline: auto;
}
dialog[open] {
  position: fixed; inset: 0; width: 100%; height: 100%; max-width: none; max-height: none;
  margin: 0; padding: .8rem; border: 0; color: var(--foreground); background: var(--background);
  display: grid; grid-template-rows: auto minmax(0, 1fr); gap: .8rem; overflow: hidden;
}
dialog .streams {
  grid-template: repeat(3, minmax(0, 1fr)) / repeat(3, minmax(0, 1fr));
  gap: .7rem;
}
dialog .automaticGrid { grid-template: repeat(2, minmax(0, 1fr)) / repeat(2, minmax(0, 1fr)); }
dialog .automaticGrid[data-count="2"] { grid-template-rows: minmax(0, 1fr); }
.featured > [data-main] { grid-area: 1 / 1 / 3 / 3; }
/* Up to three thumbnails sit to the right. Larger groups also use the bottom row. */
.featured:is([data-count="2"],[data-count="3"],[data-count="4"]) > [data-main] { grid-row-end: -1; }
.featured[data-count="2"] > :not([data-main]) { grid-area: 2 / 3; }
.featured[data-count="3"] { grid-template-rows: repeat(2, minmax(0, 1fr)); }
dialog .featured:is([data-count="7"],[data-count="8"],[data-count="9"]) {
  grid-template: repeat(4, minmax(0, 1fr)) / repeat(4, minmax(0, 1fr));
}
.featured:is([data-count="7"],[data-count="8"]) > [data-main] { grid-area: 1 / 1 / 4 / 4; }
dialog .featured[data-count="9"] { grid-template-rows: repeat(4, minmax(0, 3fr)) minmax(0, 4fr); }
.featured[data-count="9"] > [data-main] { grid-area: 1 / 1 / 5 / 4; }
dialog .streams[data-count="1"] > [data-camera] { grid-area: 1 / 1 / -1 / -1; }
@media (max-width: 760px) {
  dialog .toolbar strong, dialog .toolbar svg { display: none; }
  dialog .toolbar { gap: 6px; }
  dialog .toolbar button { padding: 5px 8px; }
}
.mobile dialog[open] {
  padding: max(8px, env(safe-area-inset-top)) max(8px, env(safe-area-inset-right))
    max(8px, env(safe-area-inset-bottom)) max(8px, env(safe-area-inset-left));
  gap: 8px;
}
.mobile dialog .streams { gap: 6px; }
@media (orientation: portrait) {
  .mobile dialog .automaticGrid[data-count="2"] {
    grid-template: repeat(2, minmax(0, 1fr)) / minmax(0, 1fr);
  }
  /* Give the main feed the full phone width and place smaller feeds below. */
  .mobile dialog .featured {
    grid-template: minmax(0, 2fr) / repeat(3, minmax(0, 1fr));
    grid-auto-rows: minmax(0, 1fr);
  }
  .mobile dialog .featured[data-count="2"] { grid-template-columns: minmax(0, 1fr); }
  .mobile dialog .featured[data-count="3"] { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .mobile dialog .featured > [data-main] { grid-area: 1 / 1 / 2 / -1; }
  .mobile dialog .featured[data-count="2"] > :not([data-main]) { grid-area: auto; }
}
@media (max-width: 520px) {
  .mobile .toolbar { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 6px; text-align: center; }
  .mobile .toolbar strong { grid-column: 1 / -1; }
  .mobile .toolbar svg { display: none; }
  .mobile .toolbar button { padding: 5px 2px; }
  .mobile .toolbar [data-layout] { grid-row: 1; }
  .mobile > .toolbar [data-layout] { grid-row: 2; }
  .mobile dialog .toolbar button:last-child { grid-area: 1 / 3; }
  .mobile.recordable dialog .toolbar { grid-template-columns: repeat(6, minmax(0, 1fr)); }
  .mobile.recordable dialog .toolbar > * { grid-column: span 2; }
  .mobile.recordable dialog .toolbar [data-layout] { grid-column: span 3; }
  .mobile.recordable dialog .toolbar .record,
  .mobile.recordable dialog .toolbar button:last-child { grid-column: span 3; grid-row: 2; }
}
</style>
