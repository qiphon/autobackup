<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { type Bookmark, updateBookmarks, parseBookmarks, validateUrl } from "./bookmarks";
import { computed, onMounted, onUnmounted, ref } from "vue";
import { ArrowRight, Download, Globe, BookmarkPlus, BookMarked, Pencil, Trash2, Search, FileUp } from "@lucide/vue";

type DownloadRecord = { id: string; name: string; status: "downloading" | "saving" | "cancelled" | "saved" | "failed"; detail: string; received: number; total: number | null };
function size(bytes: number) {
  if (bytes < 1024) return bytes + " B";
  if (bytes < 1048576) return (bytes / 1024).toFixed(1) + " KB";
  return (bytes / 1048576).toFixed(1) + " MB";
}
function label(d: DownloadRecord) {
  if (d.status === "cancelled") return "已中断";
  if (d.status === "saving") return "正在保存";
  if (d.status === "saved") return "已保存";
  if (d.status === "failed") return "下载失败";
  if (d.total == null) return "正在下载";
  return d.received >= d.total ? "正在保存" : Math.floor(d.received * 100 / d.total) + "%";
}
const address = ref("");
const opening = ref(false);
const error = ref("");
const downloads = ref<DownloadRecord[]>([]);
let timer: ReturnType<typeof setInterval> | undefined;

const pendingActions = ref(new Set<string>());
const actionError = ref("");
async function changeDownload(id: string, retry = false) {
  if (pendingActions.value.has(id)) return;
  pendingActions.value.add(id);
  actionError.value = "";
  try {
    await invoke(retry ? "retry_browser_download" : "cancel_browser_download", { id });
    await refresh();
  } catch (problem) {
    actionError.value = retry ? String(problem) : "无法中断下载，请重试。";
  } finally {
    pendingActions.value.delete(id);
  }
}

async function refresh() {
  try {
    downloads.value = await invoke<DownloadRecord[]>("browser_downloads");
  } catch {
    error.value = "无法读取下载记录。";
  }
}
const bookmarks = ref<Bookmark[]>([]);
const query = ref("");
const editing = ref("");
const draft = ref("");
const saving = ref(false);
const notice = ref("");
const filtered = computed(() => bookmarks.value.filter(b =>
  (b.title + " " + b.url).toLowerCase().includes(query.value.trim().toLowerCase())));
function host(url: string) { return new URL(url).host; }
let revision = 0;
async function edit(action = "list", value = "", imported: Bookmark[] = []) {
  if (saving.value) return;
  const current = ++revision;
  if (action !== "list") { saving.value = true; notice.value = ""; error.value = ""; }
  try {
    let title = "";
    if (action === "add") {
      value = value.trim();
      value = validateUrl(value.includes("://") ? value : "https://" + value).href;
      if (!bookmarks.value.some(b => b.url === value)) {
        try { title = (await invoke<string>("bookmark_title", {address:value}) || "").trim().slice(0,120); }
        catch { /* Keep the URL usable even offline. */ }
      }
      query.value = "";
    }
    if (action === "rename") {
      title = draft.value.trim();
      if (!title) { error.value = "请输入书签名称。"; return; }
    }
    const result = await updateBookmarks(action,value,title,imported);
    if (current !== revision) return;
    if (action === "merge") notice.value = "已导入 " + (result.length - bookmarks.value.length) + " 条新书签，已有书签保留。";
    bookmarks.value = result;
    if (action !== "list") editing.value = "";
  } catch { error.value = "无法保存或读取书签，请检查网址。"; }
  finally { if (current === revision) saving.value = false; }
}
async function importBookmarks(event: Event) {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = "";
  if (!file) return;
  try {
    if (file.size > 4 * 1024 * 1024) throw Error();
    const items = parseBookmarks(JSON.parse(await file.text()).bookmarks);
    await edit("merge", "", items);
  } catch { error.value = "请选择含书签的网盘配置 JSON 文件。"; }
}
function loadBookmarks() { void edit(); }
onMounted(() => {
  loadBookmarks();
  window.addEventListener("focus", loadBookmarks);
  window.addEventListener("bookmarks-restored", loadBookmarks);
  void refresh();
  timer = setInterval(refresh, 1000);
});
onUnmounted(() => { clearInterval(timer); window.removeEventListener("focus", loadBookmarks); window.removeEventListener("bookmarks-restored", loadBookmarks); });

async function openFolder() {
  error.value = "";
  try {
    await invoke("open_download_folder");
  } catch (problem) {
    error.value = String(problem);
  }
}

async function open() {
  if (opening.value || !address.value.trim()) return;
  opening.value = true;
  error.value = "";
  try {
    await invoke("open_browser", { address: address.value });
  } catch (problem) {
    error.value = String(problem);
  } finally {
    opening.value = false;
  }
}

async function openWindow() {
  if (!address.value.trim()) address.value = "https://www.baidu.com/";
  await open();
}

defineExpose({ openWindow });
</script>

<template>
  <main class="browser-panel">
    <h1><Globe :size="23" aria-hidden="true" />浏览器</h1>
    <form class="auth-form" @submit.prevent="open">
      <label for="browser-address">网址</label>
      <div class="address-bar">
        <div class="field">
          <input id="browser-address" v-model="address" placeholder="https://example.com"
            inputmode="url" autocomplete="url" autocapitalize="none" spellcheck="false" required />
        </div>
        <button class="primary" type="submit" :disabled="opening">
          {{ opening ? "正在打开" : "打开" }} <ArrowRight :size="18" aria-hidden="true" />
        </button>
      </div>
    </form>
    <section class="download-section shelf">
      <h2><BookMarked :size="20" />我的书签<span class="count">{{ bookmarks.length }}</span>
        <button type="button" class="secondary" :disabled="saving || !address.trim()" @click="edit('add', address)">
          <BookmarkPlus :size="17" />添加书签
        </button>
      </h2>
      <label v-if="bookmarks.length" class="filter"><Search :size="17" />
        <input v-model="query" type="search" placeholder="搜索名称或网址" aria-label="搜索书签" />
      </label>
      <p v-if="!bookmarks.length" class="empty">收藏常用网站，下次一点就能打开。<br>也可在手机悬浮菜单中收藏当前页。</p>
      <p v-else-if="!filtered.length" class="empty">没有匹配的书签</p>
      <div class="bookmark" v-for="b in filtered" :key="b.url">
        <template v-if="editing === b.url">
          <input class="rename" aria-label="书签名称" v-model="draft" maxlength="120" @keydown.enter.prevent="edit('rename', b.url)" @keydown.esc="editing = ''" />
          <button class="save" :disabled="saving || !draft.trim()" @click="edit('rename', b.url)">保存名称</button>
          <button @click="editing = ''">取消</button>
        </template>
        <template v-else>
          <button class="visit" :title="b.url" @click="address = b.url; open()">
            <span class="avatar" :data-letter="host(b.url).replace(/^www\./,'').charAt(0).toUpperCase()" aria-hidden="true"></span>
            <span class="meta"><strong>{{ b.title || b.url }}</strong><small v-if="b.title">{{ host(b.url) }}</small></span>
          </button>
          <button aria-label="编辑名称" :disabled="saving" @click="editing = b.url; draft = b.title || host(b.url)"><Pencil :size="17" /><span class="sr">编辑名称</span></button>
          <button aria-label="删除书签" :disabled="saving" @click="edit('remove', b.url)"><Trash2 :size="17" /><span class="sr">删除书签</span></button>
        </template>
      </div>
      <p v-if="notice" role="status">{{ notice }}</p>
      <label class="import"><FileUp :size="16"/>从网盘配置导入书签<input type="file" accept=".json,application/json" @change="importBookmarks" :disabled="saving" /></label>
    </section>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <section class="download-section" aria-labelledby="browser-downloads">
      <h2 id="browser-downloads"><Download :size="20" aria-hidden="true" />下载<button type="button" class="secondary" @click="openFolder">打开下载目录</button></h2>
      <p v-if="actionError" class="error" role="alert">{{ actionError }}</p>
      <p v-if="!downloads.length" class="section-description">网页下载会自动保存到设备的下载目录。</p>
      <ul v-else>
        <li v-for="download in downloads" :key="download.id">
          <strong>{{ download.name }}</strong>
          <span :class="download.status">{{ label(download) }}</span>
          <template v-if="download.status === 'downloading'">
            <progress :aria-label="download.name" :value="download.total ? download.received : undefined" :max="download.total || 1"></progress>
            <small>{{ size(download.received) }}{{ download.total ? " / " + size(download.total) : "" }}</small>
            <button type="button" class="secondary cancel-download" :disabled="pendingActions.has(download.id)"
              @click="changeDownload(download.id)">{{ pendingActions.has(download.id) ? "中断中…" : "中断下载" }}</button>
          </template>
          <small v-if="download.detail">{{ download.detail }}</small>
          <button v-if="download.status === 'failed' || download.status === 'cancelled'"
            type="button" class="secondary retry-download" :disabled="pendingActions.has(download.id)"
            @click="changeDownload(download.id, true)">{{ pendingActions.has(download.id) ? "重试中…" : "重试下载" }}</button>
        </li>
      </ul>
    </section>
  </main>
</template>

<style scoped>
.browser-panel { width: min(100%, 52rem); margin: 0 auto; padding: 1rem 0; }
h1, h2 { display: flex; align-items: center; gap: .65rem; }
h2 { font-size: 1.1rem; flex-wrap: wrap; }
h2 button { margin-left: auto; font-size: .88rem; }
.address-bar { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: .6rem; }
.download-section { margin-top: 1rem; }
ul { list-style: none; margin: 0; padding: 0; }
li { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: .25rem 1rem; padding: .8rem 0; border-bottom: 1px solid #8884; overflow-wrap: anywhere; }
small { grid-column: 1 / -1; opacity: .8; }
h1 { color:#124c3c; font-size:1.4rem; margin:0 0 1rem; }
form, .download-section { padding:1rem; background:white; border:1px solid #dce8e1; border-radius:20px; box-shadow:0 5px 16px #10463708; }
h2 { margin:0 0 .65rem; }
.field { min-width:0; }
.address-bar .primary, form > label { margin-top:0; }
.shelf .filter:focus-within { outline:2px solid #347c65; }
.bookmark button { cursor:pointer; }
li:last-child { border:0; }
li span { align-self:start; color:#125440; background:#e6f5ee; border-radius:1rem; padding:.2rem .6rem; font-size:.8rem; font-weight:600; }
li .retry-download { margin:0; min-height:44px; justify-self:end; grid-column:2; }
li .cancelled { background:#eef1f0; color:#52605c; }
li .cancel-download { margin:0; padding:.4rem .8rem; min-height:44px; color:#99391f; }
li .failed { background:#fff0eb; color:#9a3219; }
progress { grid-column:1/-1; width:100%; height:.55rem; accent-color:#11644f; margin:.4rem 0; }
small { font-variant-numeric:tabular-nums; }
.shelf h2 { gap:.4rem; color:#124c3c; }
.shelf h2 button { min-height:42px; padding:.5rem .7rem; }
.count { background:#e4f3ea; padding:.12rem .5rem; border-radius:1rem; font-size:.8rem; }
.filter, .import, .visit { display:flex; align-items:center; gap:.7rem; }
.filter { padding:0 .8rem; border-radius:14px; background:#f2f7f4; color:#527165; }
.filter input, .rename { width:100%; min-width:0; background:transparent; font:inherit; border:0; padding:.8rem 0; }
.rename { border-bottom:2px solid #125440; }
.empty { padding:1.5rem .25rem; text-align:center; color:var(--muted); line-height:1.8; font-size:.9rem; }
.bookmark { display:grid; grid-template-columns:minmax(0,1fr) auto auto; align-items:center; padding:.55rem 0; border-bottom:1px solid #eaf1ec; }
.bookmark button { min-width:44px; min-height:44px; padding:0; border:0; background:transparent; color:#43685b; font-size:.86rem; }
.bookmark .save { padding:0 .45rem; }
.bookmark .visit { text-align:left; justify-content:flex-start; min-width:0; }
.avatar::before { content:attr(data-letter); }
.avatar { flex:none; display:grid; place-items:center; width:42px; height:42px; border-radius:14px; background:#dff3e7; color:#125440; font:bold 18px system-ui; }
.bookmark:nth-of-type(3n+2) .avatar { background:#e6edfd; color:#415b8d; }
.bookmark:nth-of-type(3n) .avatar { background:#fff0d7; color:#84591b; }
.meta { min-width:0; display:grid; gap:.2rem; }
.meta strong, .meta small { white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }
.meta strong { display:-webkit-box; -webkit-box-orient:vertical; -webkit-line-clamp:2; overflow-wrap:anywhere; line-height:1.35; white-space:normal; font-size:.97rem; color:#172e26; }
.meta small { font-size:.8rem; font-weight:400; }
.import { position:relative; color:#25644d; font-size:.85rem; min-height:44px; margin-top:.4rem; justify-content:center; cursor:pointer; }
.import input { position:absolute; inset:0; opacity:0; width:100%; cursor:pointer; }
.import:focus-within { outline:2px solid #125440; }
.sr { position:absolute; width:1px; height:1px; overflow:hidden; clip-path:inset(50%); }
@media (prefers-color-scheme: dark) {
  .download-section.shelf { color-scheme:dark; background:#15231f; border-color:#344a42; color:#edf7f2; }
  .shelf h2, .shelf .meta strong, .shelf input { color:#edf7f2; }
  .shelf .filter { background:#223630; color:#b0c5bd; }
  .shelf input::placeholder, .shelf .empty, .shelf .meta small { color:#b0c5bd; }
  .shelf .bookmark { border-color:#344a42; }
  .shelf .bookmark button, .shelf .import { color:#92e5c2; }
  .shelf .count, .shelf h2 button, .shelf .avatar { background:#20483d; color:#92e5c2; border-color:#386556; }
  .shelf .bookmark:nth-of-type(3n+2) .avatar { background:#293b56; color:#b8d5ff; }
  .shelf .bookmark:nth-of-type(3n) .avatar { background:#483823; color:#ffda9b; }
  .shelf .rename { border-color:#92e5c2; }
  .shelf .filter:focus-within, .shelf .import:focus-within { outline-color:#92e5c2; }
}
</style>
