<script setup lang="ts">
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { onMounted, onUnmounted, ref } from "vue";
import { Folder, Image, Film, File, ArrowLeft, RefreshCw, Download } from "@lucide/vue";

type Entry = { id: string; name: string; folder: boolean; size: number };
const items = ref<Entry[]>([]);
const directory = ref("/");
const more = ref(false);
const loading = ref(false);
const message = ref("");
const saving = ref("");
const preview = ref<{ ticket: string; url: string; file: Entry }>();
const video = ref<HTMLVideoElement>();
const speed = ref(1);
const failed = ref(false);
let offset = 0;
let disposed = false;

function kind(file: Entry) {
  if (file.folder) return "folder";
  if (/\.(png|jpe?g|webp|gif|bmp|avif)$/i.test(file.name)) return "photo";
  return /\.(mp4|m4v|webm|mov|ogv|mkv|3gp)$/i.test(file.name) ? "video" : "file";
}
function size(bytes: number) {
  if (bytes < 1024) return bytes + " B";
  const power = Math.min(3, Math.floor(Math.log(bytes) / Math.log(1024)));
  return (bytes / 1024 ** power).toFixed(1) + ["", " KiB", " MiB", " GiB"][power];
}
async function load(path: string, append = false) {
  if (loading.value) return;
  loading.value = true;
  message.value = "";
  try {
    const start = append ? offset : 0;
    const page = await invoke<{items: Entry[]; more: boolean}>("drive_list", { directory: path, offset: start });
    const merged = append ? items.value.concat(page.items) : page.items;
    items.value = [...new Map(merged.map(file => [file.id, file])).values()];
    directory.value = path;
    offset = start + 100;
    more.value = page.more;
  } catch (error) { message.value = String(error); }
  finally { loading.value = false; }
}
async function download(file: Entry) {
  if (saving.value) return;
  saving.value = file.name;
  message.value = "";
  try { message.value = await invoke<string>("drive_download", { id: file.id, directory: directory.value }); }
  catch (error) { message.value = String(error); }
  finally { saving.value = ""; }
}
function release(ticket: string) {
  void invoke("drive_close", { ticket }).catch(() => {});
}
function close() {
  if (preview.value) release(preview.value.ticket);
  preview.value = undefined;
}
async function open(file: Entry) {
  if (file.folder) return load((directory.value === "/" ? "" : directory.value) + "/" + file.name);
  if (kind(file) === "file") return;
  loading.value = true;
  failed.value = false;
  speed.value = 1;
  message.value = "";
  try {
    const ticket = await invoke<string>("drive_preview", { directory: directory.value, id: file.id });
    if (disposed) return release(ticket);
    try { preview.value = { ticket, url: convertFileSrc(ticket, "drive"), file }; }
    catch (error) { release(ticket); throw error; }
  } catch (error) { message.value = String(error); }
  finally { loading.value = false; }
}
function setSpeed() {
  if (video.value) video.value.playbackRate = speed.value;
}
onMounted(() => load("/"));
onUnmounted(() => { disposed = true; close(); });
</script>

<template>
  <section class="drive">
    <header>
      <button v-if="directory !== '/'" aria-label="上一级" :disabled="loading"
        @click="load(directory.slice(0, directory.lastIndexOf('/')) || '/')"><ArrowLeft :size="18"/></button>
      <strong>{{ directory === "/" ? "全部文件" : directory }}</strong>
      <button aria-label="刷新目录" :disabled="loading" @click="load(directory)"><RefreshCw :size="17"/></button>
    </header>
    <p role="status">{{ saving ? "正在下载 · " + saving : loading ? "正在读取…" : message || (items.length ? "仅显示百度授权可访问的内容" : "此目录暂无可见文件") }}</p>
    <article v-for="file in items" :key="file.id">
      <button class="entry" data-entry :disabled="loading || kind(file) === 'file'" @click="open(file)">
        <component :is="{folder: Folder, photo: Image, video: Film, file: File}[kind(file)]" :size="23"/>
        <span>{{ file.name }}<small>{{ file.folder ? "文件夹" : size(file.size) }}
          {{ kind(file) === "video" ? " · 播放" : kind(file) === "photo" ? " · 预览" : "" }}</small></span>
      </button>
      <button v-if="!file.folder" :disabled="!!saving" @click="download(file)"><Download :size="14"/>下载</button>
    </article>
    <button v-if="more" class="more" :disabled="loading" @click="load(directory, true)">加载更多</button>
    <div v-if="preview" role="dialog" aria-modal="true" aria-label="文件预览" tabindex="-1" @keydown.esc="close">
      <header><strong>{{ preview.file.name }}</strong><button autofocus @click="close">关闭预览</button></header>
      <p v-if="failed">预览失败，可能是链接失效或设备不支持此格式。请重新打开或下载原文件。</p>
      <img v-else-if="kind(preview.file) === 'photo'" :alt="preview.file.name" :src="preview.url" @error="failed = true"/>
      <video v-else ref="video" controls autoplay playsinline :src="preview.url" @loadedmetadata="setSpeed" @error="failed = true"/>
      <footer>
        <label v-if="kind(preview.file) === 'video'">倍速
          <select v-model.number="speed" aria-label="播放速度" @change="setSpeed">
            <option v-for="rate in [0.5,0.75,1,1.25,1.5,1.75,2,2.5,3]" :key="rate" :value="rate">{{ rate }}×</option>
          </select>
        </label>
        <button :disabled="!!saving" @click="download(preview.file); close()">下载原文件</button>
      </footer>
    </div>
  </section>
</template>

<style scoped>
.drive { background:white; border-radius:20px; padding:16px; border:1px solid var(--border); overflow-wrap:anywhere; }
header,article,button,footer { display:flex; align-items:center; gap:8px; }
strong,.entry { flex:1; min-width:0; }
button,select { background:#edf6f1; color:var(--green); border:0; padding:10px; border-radius:12px; font:inherit; font-size:14px; min-height:44px; white-space:nowrap; cursor:pointer; }
article { border-top:1px solid var(--border); }
.entry { white-space:normal; text-align:left; color:inherit; background:none; padding:14px 0; gap:12px; font-size:15px; }
.entry:disabled { opacity:1; cursor:default; }
.entry svg { color:var(--green); flex:none; }
small,p { color:var(--muted); display:block; font-size:13px; margin-top:5px; }
.more { margin:16px auto 0; }
[role=dialog] { position:fixed; inset:0; z-index:100; background:#101916; color:white; display:flex; flex-direction:column; justify-content:space-between; padding:max(18px,env(safe-area-inset-top)) 16px max(20px,env(safe-area-inset-bottom)); gap:12px; overflow:auto; }
[role=dialog] p { color:white; }
video,img { width:100%; object-fit:contain; min-height:0; flex:1; }
footer { justify-content:space-between; }
</style>
