<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, onMounted, onUnmounted, ref } from "vue";
import { ArrowUpRight, Image, Settings } from "@lucide/vue";

type MediaStatus = "prompt" | "denied" | "limited" | "granted" | "restricted";
type BackgroundStatus = "available" | "disabled" | "restricted" | "system_managed";
type Snapshot = { media: MediaStatus; background: BackgroundStatus };

const state = ref<Snapshot | null>(null);
const expanded = ref(true);
const working = ref(false);
const error = ref("");
let revision = 0;

const mediaLabels: Record<MediaStatus, string> = {
  prompt: "尚未授权",
  denied: "尚未授权",
  limited: "仅部分照片或视频可访问",
  granted: "已允许访问",
  restricted: "受系统限制",
};
const backgroundLabels: Record<BackgroundStatus, string> = {
  available: "系统后台刷新可用",
  disabled: "后台刷新已关闭",
  restricted: "后台运行受限",
  system_managed: "由系统调度",
};
const mediaAction = computed(() => {
  if (state.value?.media === "granted" || state.value?.media === "limited") return "管理访问";
  return "允许访问";
});

async function refresh() {
  if (working.value) return;
  const request = ++revision;
  try {
    const snapshot = await invoke<Snapshot | null>("backup_permissions", { action: "status" });
    if (request === revision) state.value = snapshot;
  } catch {
    if (request === revision && state.value) error.value = "暂时无法读取权限状态。";
  }
}

async function act(action: "request_media" | "open_settings") {
  if (working.value) return;
  ++revision;
  working.value = true;
  error.value = "";
  try {
    state.value = await invoke<Snapshot>("backup_permissions", { action });
  } catch (reason) {
    error.value = typeof reason === "string" ? reason : "无法打开系统权限，请稍后重试。";
  } finally {
    working.value = false;
    if (!document.hidden) void refresh();
  }
}

function onVisibility() {
  if (!document.hidden) void refresh();
}

onMounted(() => {
  void refresh();
  window.addEventListener("focus", onVisibility);
  document.addEventListener("visibilitychange", onVisibility);
});
onUnmounted(() => {
  ++revision;
  window.removeEventListener("focus", onVisibility);
  document.removeEventListener("visibilitychange", onVisibility);
});
</script>

<template>
  <section v-if="state" class="permissions" aria-labelledby="permission-heading">
    <header class="permission-heading">
      <h2 id="permission-heading">备份权限</h2>
      <button v-if="!expanded" type="button" @click="expanded = true">管理权限</button>
      <button v-else type="button" @click="expanded = false">稍后</button>
    </header>
    <div v-if="expanded" :aria-busy="working">
      <div class="permission-row">
        <Image :size="18" aria-hidden="true" />
        <div>
          <strong>照片与视频</strong>
          <p>{{ mediaLabels[state.media] }}</p>
        </div>
        <button type="button" :disabled="working || state.media === 'restricted'"
          @click="act(state.media === 'granted' || state.media === 'limited' ? 'open_settings' : 'request_media')">
          {{ mediaAction }}<ArrowUpRight :size="14" aria-hidden="true" />
        </button>
      </div>
      <div class="permission-row">
        <Settings :size="18" aria-hidden="true" />
        <div>
          <strong>后台运行</strong>
          <p>{{ backgroundLabels[state.background] }}</p>
        </div>
        <button type="button" :disabled="working" @click="act('open_settings')">
          打开设置<ArrowUpRight :size="14" aria-hidden="true" />
        </button>
      </div>
      <p class="permission-hint">可稍后设置，百度账号授权可以先完成。</p>
      <p v-if="error" class="permission-error" role="alert">{{ error }}</p>
    </div>
  </section>
</template>

<style scoped>
.permissions { margin-top: 21px; padding-top: 14px; border-top: 1px solid var(--border); }
.permission-heading, .permission-row { display: flex; align-items: center; gap: 9px; }
.permission-heading { justify-content: space-between; }
.permission-heading h2 { font-size: 0.95rem; margin: 0; }
.permission-row { min-height: 55px; padding: 6px 0; }
.permission-row > svg { color: var(--green); flex: none; }
.permission-row > div { min-width: 0; flex: 1; }
.permission-row strong { font-size: 0.84rem; }
.permission-row p, .permission-hint, .permission-error { margin: 2px 0 0; color: var(--muted); font-size: 0.75rem; }
.permission-error { color: #8c2626; }
button { display: inline-flex; align-items: center; justify-content: center; gap: 3px; min-height: 44px; padding: 4px 7px; color: var(--green); background: transparent; border: 0; border-radius: 8px; cursor: pointer; font-size: 0.8rem; flex-shrink: 0; }
button:hover:not(:disabled) { background: #edf6ee; }
</style>
