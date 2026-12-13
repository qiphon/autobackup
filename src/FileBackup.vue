<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { Folder, FileText } from "@lucide/vue";
import { computed, onUnmounted, ref, watch } from "vue";

import { readScopes, saveScopes, type Scope } from "./profileSettings";
const emit = defineEmits<{ working: [busy:boolean] }>();
type Source = { index: number; name: string; storedName?: string };
type Selection = { items?: Source[]; cancelled?: boolean };
type Backup = { id: string; name: string; size: number };
type BackupPage = { files: Backup[]; names?: string[]; has_more: boolean };

const props = defineProps<{ folder: string }>();
const android = ref(false);
type Schedule = { mode: string; message: string; treeName?: string; lastCheck?: number; lastUpload?: number };
const schedule = ref<Schedule>({ mode: "off", message: "" });
const manualUpload = ref(Number(localStorage.getItem("backup.lastUpload") || 0));
function timestamp(value?: number) {
  return value ? new Date(value).toLocaleString("zh-CN", {hour12:false}) : "暂无";
}
const changing = ref(false);
const scheduleError = ref("");
const pendingMode = ref(localStorage.getItem("autobackup.pending-mode"));
let timer: ReturnType<typeof setInterval> | undefined;
let request = 0;
async function configure(mode?: string) {
  if (!android.value || !mounted) return;
  const id = ++request;
  changing.value = mode !== undefined;
  try {
    const result = await invoke<Schedule>("media_backup", {folder:props.folder, mode});
    if (id === request && result) {
      schedule.value = result;
      if (mode !== undefined) {
        scheduleError.value = "";
        pendingMode.value = null;
        localStorage.removeItem("autobackup.pending-mode");
      }
    }
  } catch (e) {
    if (id === request) scheduleError.value = String(e);
  } finally {
    if (id === request) changing.value = false;
  }
}
void invoke<boolean>("supports_file_backup").then(value => {
  if (!mounted || !value) return;
  android.value = true;
  const pending = pendingMode.value;
  void configure(pending && ["images","videos","both"].includes(pending) ? pending : undefined);
  timer = setInterval(() => {
    if (!changing.value && !document.hidden && (schedule.value.mode !== "off" || schedule.value.treeName)) void configure();
  }, 4000);
});
const scopes = ref<Scope[]>(readScopes() ?? ["files"]);
const choices = [
  ["files", "任意文件"], ["folder", "文件夹内所有文件"], ["images", "所有图片"], ["videos", "所有视频"],
] as const;
const excluded = ref(new Set<number>());
const chosen = computed(() => selected.value.filter(item => !excluded.value.has(item.index)));
const limit = ref(50);
function toggleAuto(mode: string, checked: boolean) {
  const other = mode === "images" ? "videos" : "images";
  const keep = schedule.value.mode === "both" || schedule.value.mode === other;
  const next = checked ? (keep ? "both" : mode) : (keep ? other : "off");
  void configure(next === "off" && schedule.value.treeName ? "mediaOff" : next);
}
const selected = ref<Source[]>([]);
const files = ref<Backup[]>([]);
const problems = ref<{ source: Source; message: string }[]>([]);
const queued = ref(new Set<number>());
const retrying = ref<number>();
const batch = ref<{ done: number; total: number; name: string }>();
let generation = 0;
const active = ref("");
const progress = ref("");
const error = ref("");
const hasMore = ref(false);
const listingLoaded = ref(false);
let offset = 0;
let mounted = true;

watch([active, changing], () => emit("working", !!active.value || changing.value));
onUnmounted(() => { emit("working", false); mounted = false; clearInterval(timer); });

const category = ref("");
function kind(name: string) {
  if (name.startsWith("autobackup-config-") && name.endsWith(".json")) return "配置";
  if (/\.(jpg|jpeg|png|gif|webp|heic|heif|avif|bmp|dng|tiff?)$/i.test(name)) return "图片";
  if (/\.(mp4|mov|m4v|3gp|avi|mkv|webm|flv|wmv|mpeg)$/i.test(name)) return "视频";
  if (/\.(mp3|aac|wav|flac|ogg|m4a)$/i.test(name)) return "音频";
  if (/\.(pdf|docx?|xlsx?|pptx?|txt|md|csv)$/i.test(name)) return "文档";
  return "其他";
}
const visibleFiles = computed(() => category.value ? files.value.filter(f => kind(f.name) === category.value) : files.value);
const folders = computed(() => ["图片","视频","音频","文档","其他","配置"].map(name =>
  ({name, count: files.value.filter(f => kind(f.name) === name).length})).filter(f => f.count));
function size(bytes: number) {
  if (bytes < 1024) return bytes + " B";
  const n = Math.min(3, Math.floor(Math.log(bytes) / Math.log(1024)));
  return (bytes / 1024 ** n).toFixed(1) + " " + ["B","KB","MB","GB"][n];
}

watch(scopes, () => { saveScopes(scopes.value); excluded.value.clear(); selected.value = []; problems.value = []; progress.value = ""; });
watch(() => props.folder, () => {
  generation++;
  category.value = "";
  if (mounted) void configure(schedule.value.mode);
  queued.value.clear();
  batch.value = undefined;
  selected.value = [];
  problems.value = [];
  files.value = [];
  hasMore.value = false;
  listingLoaded.value = false;
  progress.value = "";
  offset = 0;
});

async function task(action: string, run: () => Promise<void>) {
  if (active.value) return;
  active.value = action;
  progress.value = "";
  error.value = "";
  try {
    await run();
  } catch (problem) {
    error.value = String(problem);
  } finally {
    active.value = "";
  }
}

function select() {
  void task("正在读取文件…", async () => {
    const current = generation;
    const combined = new Map<number, Source>();
    for (const mode of scopes.value) {
      const args = combined.size ? { mode, append:true } : { mode };
      const result = await invoke<Selection>("select_backup_sources", args);
      if (!mounted || generation !== current) return;
      if (result.cancelled) continue;
      if (!combined.size) {
        problems.value = [];
        excluded.value.clear();
        limit.value = 50;
      }
      for (const item of result.items ?? []) combined.set(item.index, item);
      selected.value = [...combined.values()];
    }
    progress.value = selected.value.length ? "" : "没有找到可备份的文件。";
  });
}

async function fetchPage(folder: string, more = false) {
  const start = more ? offset : 0;
  const result = await invoke<BackupPage>("list_file_backups", { folder, offset: start });
  if (!mounted || folder !== props.folder) return;
  files.value = more
    ? [...files.value, ...result.files.filter(file => !files.value.some(existing => existing.id === file.id))]
    : result.files;
  if (!more) category.value = "";
  listingLoaded.value = true;
  hasMore.value = result.has_more;
  offset = start + 100;
}

function retry(sources: Source[]) {
  for (const source of sources) {
    if (retrying.value !== source.index) queued.value.add(source.index);
  }
  if (!active.value) upload([]);
}

async function single() {
  if (active.value) return;
  let picked: Source | undefined;
  const current = generation;
  await task("请选择要上传的文件…", async () => {
    const result = await invoke<Selection>("select_backup_sources", {mode:"single", append:true});
    if (!result.cancelled && result.items?.length === 1) picked = result.items[0];
  });
  if (picked && mounted && generation === current) upload([picked], true);
}

function upload(queue: Source[], preserve = false) {
  void task("正在上传文件…", async () => {
    const folder = props.folder;
    const current = generation;
    const valid = () => mounted && current === generation;
    const nextRetries = () => problems.value
      .filter(item => queued.value.has(item.source.index)).map(item => item.source);
    let retryBatch = queue.length === 0;
    if (retryBatch) queue = nextRetries();
    const known = new Set<string>();
    try {
      while (queue.length && valid()) {
        batch.value = undefined;
        try {
          for (let start = 0; ; start += 100) {
            progress.value = "正在核对网盘文件名 · 第 " + (start / 100 + 1) + " 页";
            const page = await invoke<BackupPage>("list_file_backups", { folder, offset: start });
            if (!valid()) return;
            for (const name of page.names ?? page.files.map(file => file.name)) known.add(name);
            if (!page.has_more) break;
          }
        } catch (problem) {
          if (!valid()) return;
          queued.value.clear();
          progress.value = "";
          throw new Error("无法核对网盘文件名，已暂停本批上传。请重试。" + String(problem));
        }
        if (!preserve) selected.value = [];
        let skipped = 0;
        batch.value = { done: 0, total: queue.length, name: "" };
        let failed = 0;
        for (const [index, source] of queue.entries()) {
          const id = source.index;
          if (retryBatch) {
            queued.value.delete(id);
            retrying.value = id;
          }
          batch.value.name = source.name;
          progress.value = (retryBatch ? "正在重传 " : "正在上传 ") + (index + 1) + "/" + queue.length;
          try {
            const name = source.storedName ?? source.name;
            if (known.has(name)) {
              skipped++;
            } else {
              await invoke("upload_backup_file", { folder, index: id, name: source.name });
              known.add(name);
              manualUpload.value = Date.now();
              try { localStorage.setItem("backup.lastUpload", String(manualUpload.value)); } catch { /* session only */ }
            }
            if (!valid()) return;
            if (retryBatch) problems.value = problems.value.filter(item => item.source.index !== id);
          } catch (problem) {
            if (!valid()) return;
            failed++;
            const message = String(problem).includes("could not verify the existing destination file")
              ? "无法核验网盘已有文件。重试时会先按文件名检查。"
              : String(problem);
            const existing = retryBatch && problems.value.find(item => item.source.index === id);
            if (existing) existing.message = message;
            else problems.value.push({ source, message });
          }
          retrying.value = undefined;
          batch.value.done++;
        }
        progress.value = (retryBatch ? "本次重传成功 " : "已备份 ") + (queue.length - failed - skipped)
          + " 个文件，已跳过 " + skipped + " 个同名文件，失败 " + failed + " 个。";
        queue = nextRetries();
        retryBatch = true;
      }
    } finally {
      batch.value = undefined;
      retrying.value = undefined;
    }
    if (valid()) await fetchPage(folder);
  });
}

function download(file: Backup) {
  void task("正在下载文件…", async () => {
    const saved = await invoke<boolean>("download_backup_file", { folder: props.folder, id: file.id });
    progress.value = saved ? `已保存 ${file.name}` : "已取消保存。";
  });
}
</script>

<template>
  <section class="file-backup" aria-labelledby="file-backup-heading" :aria-busy="Boolean(active)">
    <h2 id="file-backup-heading">文件备份与下载</h2>
    <template v-if="android">
      <button type="button" class="secondary" :disabled="!!active" @click="single">上传单个文件</button>
      <small>选择后直接上传，已有同名文件将跳过。</small>
      <div class="auth-form">
        <fieldset class="choices" :disabled="Boolean(active)">
          <legend>备份范围 · 可多选</legend>
          <label v-for="[mode, title] in choices" :key="mode">
            <input type="checkbox" v-model="scopes" :value="mode" />{{ title }}
          </label>
        </fieldset>
        <button class="secondary" type="button" :disabled="Boolean(active) || !scopes.length" @click="select">
          {{ scopes.includes("files") ? "选择文件" : scopes.includes("folder") ? "选择文件夹" : "扫描文件" }}
        </button>
        <template v-if="selected.length">
          <label class="all"><input type="checkbox" :checked="chosen.length === selected.length"
            :indeterminate="chosen.length > 0 && chosen.length < selected.length" :disabled="!!active"
            @change="excluded = ($event.target as HTMLInputElement).checked ? new Set() : new Set(selected.map(f => f.index))" />
            全选 · 已选 {{ chosen.length }} / {{ selected.length }}</label>
          <ul class="backup-files pick-list">
            <li v-for="file in selected.slice(0, limit)" :key="file.index">
              <label class="file-choice"><input type="checkbox" :disabled="!!active" :checked="!excluded.has(file.index)"
                @change="excluded.has(file.index) ? excluded.delete(file.index) : excluded.add(file.index)" />
                <span>{{ file.name }}</span></label>
            </li>
          </ul>
          <button v-if="limit < selected.length" class="secondary" @click="limit += 50">显示更多文件</button>
          <small>自动跳过当前网盘目录中的同名文件，即使文件内容不同。</small>
          <button class="primary" type="button" :disabled="!!active || !chosen.length" @click="upload(chosen)">
            备份 {{ chosen.length }} 个文件
          </button>
        </template>
      </div>
      <div class="automatic">
        <fieldset class="choices" :disabled="changing">
          <legend>后台自动备份 · 每小时检查</legend>
          <label v-for="[mode,title] in choices.slice(2)" :key="mode">
            <input type="checkbox" :value="mode" :checked="schedule.mode === mode || schedule.mode === 'both'"
              @change="toggleAuto(mode, ($event.target as HTMLInputElement).checked)" />{{ title }}
          </label>
          <label>
            <input type="checkbox" value="tree" :checked="!!schedule.treeName"
              @change="configure(($event.target as HTMLInputElement).checked ? 'pickFolder' : 'removeFolder')" />
            指定文件夹内所有文件
          </label>
        </fieldset>
        <button v-if="schedule.treeName" type="button" class="secondary" :disabled="changing"
          @click="configure('pickFolder')">更换文件夹 · {{ schedule.treeName }}</button>
        <small>包含子目录中的文档、音频、压缩包等所有类型。联网后自动上传，可能使用移动流量。同名文件只上传一次。</small>
        <button v-if="pendingMode && scheduleError" class="secondary" type="button"
          :disabled="changing" @click="configure(pendingMode)">重试恢复后台备份</button>
        <div class="sync-times">
          <div>上次检查完成：{{ timestamp(schedule.lastCheck) }}</div>
          <div>上次上传完成：{{ timestamp(Math.max(manualUpload, schedule.lastUpload || 0)) }}</div>
        </div>
        <small role="status">{{ scheduleError || schedule.message || "勾选上方选项开启自动备份。" }}</small>
      </div>
    </template>
    <p v-else>选择手机文件和保存下载目前支持 Android。</p>
    <div v-if="active || progress" class="transfer-status" role="status">
      <strong>{{ progress || active }}</strong>
      <template v-if="batch">
        <progress :value="batch.done" :max="batch.total" aria-label="已处理文件数" />
        <span>{{ batch.name }}</span>
      </template>
    </div>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <section v-if="problems.length" class="failures" aria-label="上传失败">
      <div class="failure-header">
        <strong>{{ problems.length }} 个文件上传失败</strong>
        <button type="button" :disabled="(!!active && !batch) || problems.every(item =>
          queued.has(item.source.index) || retrying === item.source.index)"
          @click="retry(problems.map(item => item.source))">重试失败的文件</button>
      </div>
      <p v-if="queued.size">本批结束后重传 {{ queued.size }} 个文件</p>
      <ul>
        <li v-for="{ source, message } in problems" :key="source.index" class="failed-file">
          <div>
            <strong>{{ source.name }}</strong>
            <p>{{ message }}</p>
          </div>
          <button type="button" :aria-label="'重新上传 ' + source.name"
            :disabled="(!!active && !batch) || queued.has(source.index) || retrying === source.index"
            @click="retry([source])">
            {{ retrying === source.index ? "重传中…" : queued.has(source.index) ? "已排队" : "重新上传" }}
          </button>
        </li>
      </ul>
    </section>
    <button class="secondary" type="button" :disabled="Boolean(active)"
      @click="task('正在读取网盘备份…', () => fetchPage(folder))">查看网盘备份</button>
    <p v-if="listingLoaded && !files.length && !hasMore">该应用目录中暂无备份文件。</p>
    <section v-if="files.length" class="cloud">
      <div v-if="!category" class="folders">
        <button v-for="group in folders" :key="group.name" class="folder-card"
          :aria-label="'打开' + group.name + '文件夹'" @click="category = group.name">
          <Folder :size="32" fill="#bfe5ce" aria-hidden="true" />
          <strong>{{ group.name }}</strong><small>{{ group.count }} 个文件</small>
        </button>
      </div>
      <div v-else class="crumb"><button type="button" @click="category = ''">返回文件夹</button> / {{ category }}</div>
      <small v-if="hasMore">仅统计已加载的文件，加载更多可查看其他备份。</small>
      <ul class="backup-files" v-show="category">
        <li v-for="file in visibleFiles" :key="file.id" class="cloud-file">
          <FileText :size="21" aria-hidden="true" />
          <span>{{ file.name }} <small>{{ size(file.size) }}</small></span>
          <button v-if="android" class="secondary" type="button" :disabled="Boolean(active)"
            :aria-label="`下载 ${file.name}`" @click="download(file)">下载</button>
        </li>
      </ul>
    </section>
    <button v-if="hasMore" class="secondary" type="button" :disabled="Boolean(active)"
      @click="task('正在读取网盘备份…', () => fetchPage(folder, true))">加载更多</button>
  </section>
</template>

<style scoped>
.file-backup { margin-bottom: 1.5rem; padding-bottom: 1.25rem; border-bottom: 1px solid var(--border); }
.file-backup h2 { font-size: 1.1rem; margin: 0 0 0.75rem; }
.file-backup select { font: inherit; color: inherit; background: #f7faf8; border: 1px solid var(--border); min-height: 46px; border-radius: 0.5rem; padding: 0.6rem; width: 100%; }
.backup-files { list-style: none; margin: 0.75rem 0; padding: 0; }
.backup-files li { display: flex; justify-content: space-between; gap: 0.75rem; align-items: center; padding-block: 0.4rem; }
.backup-files span { overflow-wrap: anywhere; min-width: 0; }
.backup-files small { display: block; opacity: 0.75; }
.file-backup .auth-form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
.file-backup label { margin: 0; }
.file-backup > button { width: 100%; margin-top: 14px; }
.transfer-status, .failures { margin-top: 14px; padding: 14px; border-radius: 14px; overflow-wrap: anywhere; }
.transfer-status { display: grid; gap: 8px; color: var(--green); background: #edf7f1; font-size: .92rem; }
.transfer-status span { color: #53695f; font-size: .83rem; }
progress { width: 100%; height: 7px; accent-color: var(--green); }
progress::-webkit-progress-bar { background: #d4e7dd; border-radius: 8px; }
progress::-webkit-progress-value { background: var(--green); border-radius: 8px; }
.failures { background: #fff7f2; border: 1px solid #f4d8c6; color: #933b21; font-size: .88rem; }
.failures ul { list-style: none; margin: 0; padding: 0; max-height: 42vh; overflow-y: auto; }
.failure-header, .failed-file { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; justify-content: space-between; }
.failed-file { margin-top: 10px; padding-top: 12px; border-top: 1px solid #f0dacc; color: #392b26; }
.failed-file div { flex: 1 1 145px; min-width: 0; }
.failures p { margin: 4px 0; color: #775345; font-size: .82rem; line-height: 1.5; }
.failures button { min-height: 44px; padding: 0 10px; border-radius: 10px; background: white; border: 1px solid #ebc7af; color: #903c20; font-size: .83rem; font-weight: 650; cursor: pointer; }
.failure-header button { background: #983f21; color: white; border: none; }
.automatic, .cloud { margin-top: 16px; }
.automatic { background: #f1f7f4; border-radius: 14px; padding: 14px; display: grid; gap: 8px; }
.automatic small, .cloud small { color: var(--muted); line-height: 1.55; }
.folders { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(120px, 100%), 1fr)); gap: 10px; }
.folder-card { display: grid; justify-items: start; gap: 5px; padding: 15px; color: var(--green); background: #f6fbf8; border: 1px solid var(--border); border-radius: 14px; cursor: pointer; }
.folder-card:active { background: #def2e7; }
.crumb button { min-height: 44px; background: none; color: var(--green); border: none; font-weight: bold; cursor: pointer; }
.cloud-file { border-bottom: 1px solid var(--border); font-size: .9rem; }
.cloud-file span { flex: 1; }
.cloud-file button, .cloud-file svg { flex: none; white-space: nowrap; color: var(--green); }
.choices { border: 0; padding: 0; margin: 0; min-width: 0; display: grid; grid-template-columns: repeat(2,minmax(0,1fr)); gap: 8px; }
.choices legend { padding: 0 0 10px; font-weight: 700; font-size: .9rem; }
.choices label, .file-choice, .all { display: flex; flex: 1; align-items: center; gap: 7px; min-height: 44px; cursor: pointer; }
.choices label { padding: 8px; border: 1px solid var(--border); background: white; border-radius: 10px; }
.choices label:has(:checked) { background: #e5f5ec; border-color: var(--green); color: var(--green); }
.file-backup input[type=checkbox] { flex: none; width: 19px; height: 19px; margin: 0; accent-color: var(--green); }
.pick-list { max-height: 32vh; overflow: auto; margin: 0; }
.pick-list li { padding: 0; border-bottom: 1px solid var(--border); }
.file-choice { min-width: 0; font-weight: 500; }
.sync-times { padding:12px; border-radius:12px; background:#eff7f3; font-size:.86rem; line-height:1.9; font-variant-numeric:tabular-nums; }
</style>
