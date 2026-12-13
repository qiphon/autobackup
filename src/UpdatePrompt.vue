<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { onMounted, ref, watch } from "vue";

type Update = { tag: string; build: string; size: number };
const update = ref<Update>();
const downloading = ref(false);
const message = ref("");

const props = defineProps<{ expanded?: boolean }>();
const emit = defineEmits<{ close: [] }>();
const info = ref<{ version: string; number?: string; supported: boolean }>();
const checking = ref(false);
const dismissed = ref(false);

watch(() => props.expanded, async expanded => {
  if (!expanded || info.value) return;
  try {
    info.value = await invoke("update_info");
  } catch {
    message.value = "无法读取当前版本。";
  }
}, { immediate: true });

async function check() {
  if (checking.value || downloading.value) return;
  checking.value = true;
  update.value = undefined;
  message.value = "正在检查更新…";
  try {
    update.value = await invoke<Update | undefined>("check_update");
    dismissed.value = false;
    message.value = update.value ? "" : "未发现可用更新。";
  } catch (error) {
    message.value = typeof error === "string" ? error : "检查失败，请稍后重试。";
  } finally {
    checking.value = false;
  }
}

onMounted(check);

function later() {
  dismissed.value = true;
  emit("close");
}

async function install() {
  if (!update.value || downloading.value || checking.value) return;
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
  <aside v-if="expanded || (update && !dismissed)" id="update-settings" class="update" aria-live="polite">
    <template v-if="expanded">
      <strong>设置 · 软件更新</strong>
      <p v-if="info">当前版本 v{{ info.version }}{{ info.number ? ' · 构建 #' + info.number : '' }}</p>
      <p v-if="info?.supported === false">当前平台暂不支持应用内升级。</p>
      <button class="primary check-upgrade" :disabled="checking || downloading || info?.supported === false" @click="check">检查升级</button>
    </template>
    <template v-if="update">
      <strong>发现新版 {{ update.tag }}</strong>
      <p>{{ (update.size / 1048576).toFixed(1) }} MB · 下载并校验后将打开安装包。</p>
    </template>
    <p role="status" style="overflow-wrap: anywhere" v-if="message && info?.supported !== false">{{ message }}</p>
    <div v-if="update">
      <button class="secondary" :disabled="downloading || checking" @click="later">稍后</button>
      <button class="primary" :disabled="downloading || checking" @click="install">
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
.update .check-upgrade { width: 100%; margin-block: 14px; }
</style>
