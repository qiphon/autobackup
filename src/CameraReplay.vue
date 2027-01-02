<script setup lang="ts">
import { ArrowLeft, Download, Play, RefreshCw } from "@lucide/vue";
import { computed, inject, onMounted, ref } from "vue";
import { cameraCloudKey, readCameraFolder, validCameraFolder } from "./cameraCloud";
import { readPage, type Entry, type Listing } from "./driveFiles";

const props = defineProps<{ folder?: string; playingId?: string; saving: string }>();
const emit = defineEmits<{ exit: []; play: [file: Entry]; download: [file: Entry] }>();
const cloud = inject(cameraCloudKey, undefined);
const folder = ref(props.folder ?? readCameraFolder(cloud?.backupFolder.value ?? "AutoBackup"));
const path = computed(() => "/apps/" + folder.value);
const directory = ref("");
const camera = ref("");
const loading = ref(false);
const error = ref("");
const page = ref<Listing>();
const back = ref<HTMLButtonElement>();
const rows = ref<HTMLButtonElement[]>([]);

// The recorder uses UTC in the filename. Uploads may finish out of order,
// so show local recording time rather than the drive's modification time.
const clock = new Intl.DateTimeFormat("zh-CN", {
  year:"numeric", month:"2-digit", day:"2-digit", hour:"2-digit", minute:"2-digit", second:"2-digit", hour12:false
});
function segment(file: Entry) {
  if (file.folder) return;
  const parts = /^camera_(\d{4})(\d{2})(\d{2})_(\d{2})(\d{2})(\d{2})_(.+)_[0-9a-f]{32}\.(?:mp4|webm)$/i.exec(file.name);
  if (!parts) return;
  const [,year,month,day,hour,minute,second,name] = parts;
  const iso = `${year}-${month}-${day}T${hour}:${minute}:${second}.000Z`;
  const start = new Date(iso);
  if (!Number.isFinite(start.getTime()) || start.toISOString() !== iso) return;
  return { file, name, iso, time: clock.format(start) };
}
const clips = computed(() => (page.value?.items ?? []).map(segment).filter(clip => clip !== undefined)
  .sort((a,b) => b.iso.localeCompare(a.iso)));
const cameras = computed(() => new Set(clips.value.map(clip => clip.name)));
const visible = computed(() => clips.value.filter(clip => !camera.value || camera.value === clip.name));
const current = computed(() => clips.value.find(clip => clip.file.id === props.playingId));
const neighbors = computed(() => {
  const selected = current.value;
  if (!selected) return;
  const group = clips.value.filter(clip => clip.name === selected.name);
  const at = group.indexOf(selected);
  return { previous: group[at+1]?.file, next: group[at-1]?.file };
});
function focusClip(id: string) {
  const row = rows.value.find(button => button.dataset.clip === id);
  row?.focus({ preventScroll: true });
  row?.scrollIntoView?.({ block: "nearest" });
}
defineExpose({ directory, current, neighbors, focusClip });

async function load(append = false) {
  if (loading.value || props.playingId || (append && !page.value?.more)) return;
  error.value = "";
  if (!append) {
    folder.value = folder.value.trim();
    if (!validCameraFolder(folder.value)) {
      error.value = "请填写有效的回放目录，例如 AutoBackup/摄像头，无需填写 /apps/。";
      return;
    }
    if (directory.value !== path.value) camera.value = "";
    directory.value = path.value;
    page.value = undefined;
  }
  loading.value = true;
  try {
    page.value = await readPage(directory.value, append ? page.value : undefined);
    if (!cameras.value.has(camera.value)) camera.value = "";
  } catch (reason) {
    error.value = "请核对录像目录和百度网盘访问权限。" + String(reason);
  } finally {
    loading.value = false;
  }
}
onMounted(() => {
  back.value?.focus();
  void load();
});
</script>

<template>
  <section class="card replay" aria-label="摄像头回放">
    <header>
      <button ref="back" aria-label="返回网盘" type="button" @click="emit('exit')"><ArrowLeft :size="18" /></button>
      <h2>摄像头回放</h2>
    </header>
    <form @submit.prevent="load()">
      <label>回放目录
        <input v-model="folder" aria-label="回放目录" :disabled="loading" spellcheck="false" autocapitalize="off"
          placeholder="AutoBackup/摄像头">
      </label>
      <button type="submit" :disabled="loading" class="primary">
        <RefreshCw :size="16" aria-hidden="true" />{{ directory === path ? "刷新" : "查看录像" }}
      </button>
    </form>
    <small>在其他设备登录同一百度网盘账号，填写录制时的目录（省略 /apps/）即可回看，无需连接摄像头所在的局域网。</small>
    <p v-if="error" role="alert" class="error">{{ error }}</p>
    <p v-if="loading" role="status">正在读取录像…</p>
    <template v-if="page && directory === path">
      <div v-if="clips.length" class="filters">
        <select v-if="cameras.size > 1" v-model="camera" aria-label="筛选摄像头">
          <option value="">全部摄像头</option>
          <option v-for="name in cameras" :key="name" :value="name">{{ name }}</option>
        </select>
        <small>已加载 {{ visible.length }} 段 · 按本机时间从新到旧</small>
      </div>
      <p v-else-if="!loading" role="status">{{ page.more ? "当前页没有录像，可继续加载。" : "暂未找到录像，请核对目录或等分段上传后刷新。" }}</p>
      <div v-for="clip in visible" :key="clip.file.id" class="clip">
        <button ref="rows" :data-clip="clip.file.id" type="button" :title="clip.file.name"
          :aria-label="'播放 ' + clip.name + ' ' + clip.time" :disabled="loading" @click="emit('play', clip.file)">
          <Play :size="19" aria-hidden="true" />
          <span><span class="file-name">{{ clip.name }}</span><time :datetime="clip.iso">{{ clip.time }}</time></span>
        </button>
        <button type="button" :disabled="!!saving || loading" :aria-label="'下载录像 ' + clip.name + ' ' + clip.time"
          title="下载录像" @click="emit('download', clip.file)"><Download :size="17" aria-hidden="true" /></button>
      </div>
      <button v-if="page.more" type="button" :disabled="loading" @click="load(true)">加载更早的录像</button>
    </template>
  </section>
</template>

<style scoped>
.replay, label { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
label { flex: 1 1 138px; gap: 6px; }
header, form, .filters, .clip { display: flex; align-items: center; gap: 10px; }
form, .filters { flex-wrap: wrap; }
form { align-items: flex-end; }
@media (max-width: 360px) {
  form label { flex-basis:100%; }
  form svg { display: none; }
}
.clip { border-top: 1px solid var(--border); padding-top: 8px; }
.clip [data-clip] { flex: 1; justify-content: flex-start; text-align: left; border: 0; box-shadow: none; padding: 5px 0; }
.clip [data-clip] > span { min-width: 0; }
.clip svg { color: var(--primary); }
time { font-weight: 400; font-variant-numeric: tabular-nums; }
</style>
