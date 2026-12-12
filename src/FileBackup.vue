<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { onUnmounted, ref, watch } from "vue";

type Scope = "images" | "videos" | "folder" | "files";
type Source = { index: number; name: string };
type Selection = { items?: Source[]; cancelled?: boolean };
type Backup = { id: string; name: string; size: number };
type BackupPage = { files: Backup[]; has_more: boolean };

const props = defineProps<{ folder: string }>();
const android = ref(false);
void invoke<boolean>("supports_file_backup").then(value => { android.value = value; });
const scope = ref<Scope>("files");
const selected = ref<Source[]>([]);
const files = ref<Backup[]>([]);
const problems = ref<{ source: Source; message: string }[]>([]);
const active = ref("");
const progress = ref("");
const error = ref("");
const hasMore = ref(false);
const listingLoaded = ref(false);
let offset = 0;
let mounted = true;

onUnmounted(() => { mounted = false; });

watch(scope, () => { selected.value = []; problems.value = []; progress.value = ""; });
watch(() => props.folder, () => {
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
    const result = await invoke<Selection>("select_backup_sources", { mode: scope.value });
    if (result.cancelled) return;
    selected.value = result.items ?? [];
    problems.value = [];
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
  listingLoaded.value = true;
  hasMore.value = result.has_more;
  offset = start + 100;
}

function upload(queue: Source[]) {
  void task("正在上传文件…", async () => {
    const folder = props.folder;
    selected.value = [];
    problems.value = [];
    for (const [index, source] of queue.entries()) {
      if (!mounted || folder !== props.folder) return;
      progress.value = `正在上传 ${index + 1}/${queue.length} · ${source.name}`;
      try {
        await invoke("upload_backup_file", { folder, ...source });
      } catch (problem) {
        problems.value.push({ source, message: String(problem) });
      }
    }
    progress.value = `已备份 ${queue.length - problems.value.length} 个文件，失败 ${problems.value.length} 个。`;
    if (mounted && folder === props.folder) await fetchPage(folder);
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
      <div class="auth-form">
        <label for="file-backup-scope">备份范围</label>
        <select id="file-backup-scope" v-model="scope" :disabled="Boolean(active)">
          <option value="files">自定义上传（可多选文件）</option>
          <option value="images">所有图片</option>
          <option value="videos">所有视频</option>
          <option value="folder">指定文件夹及子文件夹中的所有文件</option>
        </select>
        <button class="secondary" type="button" :disabled="Boolean(active)" @click="select">
          {{ scope === "files" ? "选择文件" : scope === "folder" ? "选择文件夹" : "扫描文件" }}
        </button>
        <ul v-if="selected.length && scope === 'files'" class="backup-files">
          <li v-for="(file, index) in selected" :key="file.index">
            <span>{{ file.name }}</span>
            <button type="button" class="secondary" @click="selected.splice(index, 1)">移除</button>
          </li>
        </ul>
        <button v-if="selected.length" class="primary" type="button" :disabled="Boolean(active)" @click="upload(selected)">
          备份 {{ selected.length }} 个文件
        </button>
        <button v-if="problems.length && !active" class="secondary" type="button"
          @click="upload(problems.map(item => item.source))">重试失败的文件</button>
      </div>
    </template>
    <p v-else>选择手机文件和保存下载目前支持 Android。</p>
    <p v-if="active || progress" role="status">{{ progress || active }}</p>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <details v-if="problems.length">
      <summary>{{ problems.length }} 个文件上传失败</summary>
      <ul><li v-for="item in problems" :key="item.source.index">{{ item.source.name }} · {{ item.message }}</li></ul>
    </details>
    <button class="secondary" type="button" :disabled="Boolean(active)"
      @click="task('正在读取网盘备份…', () => fetchPage(folder))">查看网盘备份</button>
    <p v-if="listingLoaded && !files.length && !hasMore">该应用目录中暂无备份文件。</p>
    <ul v-if="files.length" class="backup-files">
      <li v-for="file in files" :key="file.id">
        <span>{{ file.name }} <small>{{ file.size.toLocaleString() }} B</small></span>
        <button v-if="android" class="secondary" type="button" :disabled="Boolean(active)"
          :aria-label="`下载 ${file.name}`" @click="download(file)">下载</button>
      </li>
    </ul>
    <button v-if="hasMore" class="secondary" type="button" :disabled="Boolean(active)"
      @click="task('正在读取网盘备份…', () => fetchPage(folder, true))">加载更多</button>
  </section>
</template>

<style scoped>
.file-backup { margin-bottom: 1.5rem; padding-bottom: 1.25rem; border-bottom: 1px solid var(--border); }
.file-backup h2 { font-size: 1.1rem; margin: 0 0 0.75rem; }
.file-backup select { font: inherit; color: inherit; background: transparent; border: 1px solid currentColor; border-radius: 0.5rem; padding: 0.6rem; width: 100%; }
.backup-files { list-style: none; margin: 0.75rem 0; padding: 0; }
.backup-files li { display: flex; justify-content: space-between; gap: 0.75rem; align-items: center; padding-block: 0.4rem; }
.backup-files span { overflow-wrap: anywhere; min-width: 0; }
.backup-files small { display: block; opacity: 0.75; }
</style>
