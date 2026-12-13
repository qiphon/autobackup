<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { onMounted, onUnmounted, ref } from "vue";
import { ArrowRight, Download, Globe } from "@lucide/vue";

type DownloadRecord = { id: string; name: string; status: "downloading" | "saved" | "failed"; detail: string };
const address = ref("");
const opening = ref(false);
const error = ref("");
const downloads = ref<DownloadRecord[]>([]);
let timer: ReturnType<typeof setInterval> | undefined;

async function refresh() {
  try {
    downloads.value = await invoke<DownloadRecord[]>("browser_downloads");
  } catch {
    error.value = "无法读取下载记录。";
  }
}
onMounted(() => {
  void refresh();
  timer = setInterval(refresh, 1000);
});
onUnmounted(() => clearInterval(timer));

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
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <section class="download-section" aria-labelledby="browser-downloads">
      <h2 id="browser-downloads"><Download :size="20" aria-hidden="true" />下载<button type="button" class="secondary" @click="openFolder">打开下载目录</button></h2>
      <p v-if="!downloads.length" class="section-description">网页下载会自动保存到设备的下载目录。</p>
      <ul v-else>
        <li v-for="download in downloads" :key="download.id">
          <strong>{{ download.name }}</strong>
          <span>{{ download.status === "saved" ? "已保存" : download.status === "failed" ? "下载失败" : "正在下载" }}</span>
          <small v-if="download.detail">{{ download.detail }}</small>
        </li>
      </ul>
    </section>
  </main>
</template>

<style scoped>
.browser-panel { width: min(100%, 52rem); margin: 0 auto; padding: 1.6rem 1rem; }
h1, h2 { display: flex; align-items: center; gap: .65rem; }
h2 { font-size: 1.1rem; flex-wrap: wrap; }
h2 button { margin-left: auto; font-size: .88rem; }
.address-bar { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: .6rem; }
.download-section { margin-top: 2rem; }
ul { list-style: none; margin: 0; padding: 0; }
li { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: .25rem 1rem; padding: .8rem 0; border-bottom: 1px solid #8884; overflow-wrap: anywhere; }
small { grid-column: 1 / -1; opacity: .8; }
</style>
