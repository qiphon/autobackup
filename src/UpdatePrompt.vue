<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { onMounted, ref } from "vue";

type Update = { tag: string; build: string; size: number };
const update = ref<Update>();
const downloading = ref(false);
const message = ref("");

onMounted(async () => {
  try {
    update.value = await invoke<Update | undefined>("check_update");
  } catch {
    // Offline startup should not block backups.
  }
});

async function install() {
  if (!update.value || downloading.value) return;
  downloading.value = true;
  message.value = "";
  try {
    message.value = await invoke<string>("install_update", { build: update.value.build });
  } catch (error) {
    message.value = String(error);
  } finally {
    downloading.value = false;
  }
}
</script>

<template>
  <aside v-if="update" class="update" aria-live="polite">
    <strong>发现新版 {{ update.tag }}</strong>
    <p>{{ (update.size / 1048576).toFixed(1) }} MB · 下载并校验后将打开安装包。</p>
    <p v-if="message">{{ message }}</p>
    <div>
      <button class="secondary" :disabled="downloading" @click="update = undefined">稍后</button>
      <button class="primary" :disabled="downloading" @click="install">
        {{ downloading ? "正在下载并校验…" : "下载并升级" }}
      </button>
    </div>
  </aside>
</template>

<style scoped>
.update { background: #fff; border: 1px solid var(--border); padding: 16px; border-radius: 16px; margin-bottom: 16px; }
.update p { font-size: .9rem; color: var(--muted); }
.update div { display: flex; justify-content: flex-end; gap: 10px; flex-wrap: wrap; }
.update button { margin: 0; }
</style>
