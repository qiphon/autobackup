<script setup lang="ts">
import { CheckCheck, ChevronDown, CirclePlay, CloudUpload, RotateCw, Square, Trash2 } from "@lucide/vue";
import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from "vue";
import { cameraCloudKey, readCameraFolder, saveCameraFolder, validCameraFolder } from "./cameraCloud";
import { invoke } from "./diagnostics";

type Feed = { id: string; name: string; lease?: string };
type Recording = {
  active: string[]; ticket?: string; finishing: number; pending: number; failed: number; uploaded: number;
  folder: string; error: string; lastFile: string;
};
const props = defineProps<{ streams: Feed[]; beforeStop?: () => Promise<void> }>();
const { connected, backupFolder, openReplay } = inject(cameraCloudKey)!;
const limit = 9;
const panelId = useId();
const trigger = ref<HTMLButtonElement>();
const stopButton = ref<HTMLButtonElement>();
const expanded = ref(false);
const status = ref<Recording>();
const busy = ref(false);
const starting = ref(false);
const problem = ref("");
const discarding = ref(false);
const folder = ref(readCameraFolder(backupFolder.value));
const valid = computed(() => validCameraFolder(folder.value.trim()));
const active = computed(() => status.value?.active ?? []);
const ticket = computed(() => status.value?.ticket);
const locked = computed(() => !!(active.value.length || status.value?.finishing || status.value?.pending));
const discardable = computed(() => !active.value.length && !status.value?.finishing &&
  !!status.value?.failed && status.value.pending === status.value.failed);

const selected = ref<string[]>([]);
const chosen = computed(() => props.streams.filter(feed => selected.value.includes(feed.id)));
const all = computed(() => chosen.value.length === props.streams.length);
watch(() => props.streams, (streams, previous) => {
  // Selections belong to confirmed playback sessions, not reusable display positions.
  selected.value = chosen.value.map(feed => feed.id);
  if (!previous?.length && streams.length === 1) selected.value = [streams[0].id];
}, {immediate:true});

const canStart = computed(() => connected.value && status.value && !locked.value && valid.value &&
  chosen.value.length > 0 && chosen.value.length <= limit);

let timer: ReturnType<typeof setTimeout> | undefined;
let revision = 0;
function cancel() {
  ++revision;
  clearTimeout(timer);
}
function focusButton(button?: HTMLButtonElement) {
  button?.focus({preventScroll:true});
  button?.scrollIntoView?.({block:"center"});
}
async function request(action: "status" | "start" | "stop" | "retry" | "discard") {
  if (busy.value || !connected.value || (action === "start" && !canStart.value) ||
      (action === "discard" && (!discardable.value || !discarding.value))) return;
  cancel();
  const current = revision;
  const focused = document.activeElement;
  const restoreFocus = action !== "status" && focused?.closest("[data-camera-recorder]");
  busy.value = action !== "status";
  starting.value = action === "start";
  problem.value = "";
  discarding.value = false;
  try {
    const args = action === "start" ? {
      streams: chosen.value,
      folder: folder.value.trim(),
    } : action === "stop" && ticket.value ? {ticket:ticket.value} : undefined;
    if (action === "stop") await props.beforeStop?.();
    if (current !== revision) return;
    const result = await invoke<Recording>("camera_record_" + action, args);
    if (current !== revision) return;
    status.value = result;
    if (result.folder && (locked.value || action === "start")) folder.value = result.folder;
    if (action === "start") saveCameraFolder(result.folder);
  } catch (error) {
    if (current === revision) problem.value = typeof error === "string" ? error : "无法读取录像状态，请重试。";
  } finally {
    if (current === revision) {
      starting.value = busy.value = false;
      if (restoreFocus) void nextTick(() => {
        if (current === revision && document.activeElement === document.body)
          focusButton(stopButton.value ?? trigger.value);
      });
      if (!document.hidden && locked.value && !discardable.value)
        timer = setTimeout(() => request("status"), 2000);
    }
  }
}
let stopping: Promise<void> | undefined;
function stop() {
  if (stopping) return stopping;
  if (!active.value.length) return;
  stopping = request("stop").finally(() => { stopping = undefined; });
  return stopping;
}
function reveal() {
  if (!expanded.value) folder.value = readCameraFolder(backupFolder.value);
  expanded.value = true;
  void request("status");
  void nextTick(() => focusButton(trigger.value));
}
defineExpose({active, ticket, reveal, stop});

function refresh() {
  clearTimeout(timer);
  if (document.hidden) return;
  if (expanded.value || locked.value) void request("status");
}
watch(connected, () => {
  cancel();
  starting.value = busy.value = discarding.value = false;
  status.value = undefined;
  problem.value = "";
  folder.value = readCameraFolder(backupFolder.value);
  refresh();
});
onMounted(() => document.addEventListener("visibilitychange", refresh));
onBeforeUnmount(() => {
  cancel();
  document.removeEventListener("visibilitychange", refresh);
});
</script>

<template>
  <section data-camera-recorder aria-label="百度网盘录像">
    <div class="actions">
      <button type="button" ref="trigger" :aria-expanded="expanded" :aria-controls="panelId"
        @click="expanded ? expanded = false : reveal()">
        <CloudUpload :size="18" aria-hidden="true" />网盘录像<ChevronDown :size="16" aria-hidden="true" />
      </button>
      <button v-if="active.length" type="button" ref="stopButton" class="stop" :disabled="busy" @click="stop">
        <Square :size="16" aria-hidden="true" />停止录像
      </button>
      <small v-if="starting" role="status">正在检查网盘录像目录…</small>
      <small v-else-if="status && (locked || status.uploaded)" role="status">
        <strong v-if="active.length">{{ active.length }} 路录像中 · </strong>
        <span v-if="status.finishing">正在保存 {{ status.finishing }} 路 · </span>
        已上传 {{ status.uploaded }} 段<span v-if="status.pending"> · 待上传 {{ status.pending }} 段</span>
      </small>
    </div>
    <p v-if="problem || status?.error" role="alert" class="error">{{ problem || status?.error }}</p>
    <div v-if="expanded" :id="panelId" class="options">
      <p v-if="!connected">请先在设置中连接百度网盘。</p>
      <template v-else>
        <label>录像目录
          <input type="text" v-model="folder" :disabled="busy || locked" autocomplete="off" spellcheck="false"
            autocapitalize="off" placeholder="AutoBackup/摄像头" :aria-invalid="!valid" />
        </label>
        <small v-if="!valid" role="alert" class="error">请输入有效的多级目录，例如 AutoBackup/摄像头，不含 /apps/ 前缀。</small>
        <small v-else>从百度网盘「我的应用数据」下的应用名开始填写。缺少的目录会自动创建。</small>
        <fieldset v-if="streams.length && !locked" :disabled="busy">
          <legend>选择画面 · {{ chosen.length }} / {{ streams.length }} 路，最多 {{ limit }} 路</legend>
          <button v-if="streams.length > 1 && streams.length <= limit" type="button"
            @click="selected = all ? [] : streams.map(feed=>feed.id)">
            <CheckCheck :size="16" aria-hidden="true" />{{ all ? "取消全选" : "全部选择" }}
          </button>
          <div class="choices">
            <label v-for="feed in streams" :key="feed.id">
              <input v-model="selected" :value="feed.id" type="checkbox"
                :disabled="selected.length >= limit && !selected.includes(feed.id)" />
              <span class="file-name">{{ feed.name }}</span>
            </label>
          </div>
        </fieldset>
        <small v-else-if="!locked">播放摄像头，画面出现后即可选择录像。</small>
        <small v-if="beforeStop">每路约每分钟保存一段无声 MP4 或 WebM，取决于系统录制支持。请仅录制获授权的画面。离开前请先停止录像，避免丢失最后一段。</small>
        <small v-else>每路约每分钟保存一段无声 MP4，从下一个关键帧开始。停止播放、离开摄像头页或应用进入后台会结束录像。请仅录制获授权的画面。</small>
        <div class="actions">
          <button v-if="!active.length" type="button" class="primary" :disabled="busy || !canStart" @click="request('start')">
            <CloudUpload :size="17" aria-hidden="true" />开始录像
          </button>
          <button type="button" :disabled="busy || !valid || !!active.length" @click="openReplay(folder.trim())">
            <CirclePlay :size="17" aria-hidden="true" />查看回放
          </button>
          <button v-if="problem" type="button" :disabled="busy" @click="request('status')">
            <RotateCw :size="16" aria-hidden="true" />刷新状态
          </button>
          <button v-if="status?.failed" type="button" :disabled="busy" @click="request('retry')">
            <RotateCw :size="16" aria-hidden="true" />重试上传
          </button>
          <button v-if="discardable && !discarding" type="button" :disabled="busy" @click="discarding = true">
            <Trash2 :size="16" aria-hidden="true" />丢弃未上传录像
          </button>
        </div>
        <small v-if="status?.lastFile" class="file-name" :title="status.lastFile">最近上传 · {{ status.lastFile }}</small>
        <small v-if="status?.pending">退出应用或断开百度网盘会丢失未上传的录像，请等待上传完成。</small>
        <div v-if="discarding && discardable" class="actions">
          <p>将永久删除 {{ status?.failed }} 段上传失败的本机临时录像。</p>
          <button type="button" @click="discarding = false">取消</button>
          <button type="button" class="stop" @click="request('discard')">确认丢弃</button>
        </div>
        <small>其他设备登录同一百度网盘账号，打开相同目录即可回放。查看回放前请先停止录像。</small>
      </template>
    </div>
  </section>
</template>

<style scoped>
section, .options, label { display: grid; gap: 10px; min-width: 0; }
.actions, .choices label { display: flex; align-items: center; gap: 8px; }
.actions { flex-wrap: wrap; }
.options { padding: 12px; border-radius: var(--radius); background: var(--muted); }
.stop, strong { color: var(--destructive); }
.stop { background: var(--danger-muted); }
.choices { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 155px), 1fr)); gap: 0 12px; }
.choices label { min-height: 44px; cursor: pointer; }
legend { margin-bottom: 6px; }
</style>
