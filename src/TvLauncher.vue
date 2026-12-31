<script setup lang="ts">
import { nextTick, onUnmounted, ref } from "vue";
import { LayoutGrid, RefreshCw, X } from "@lucide/vue";
import { updateTvSettings, type TvApp } from "./tvSettings";

const trigger = ref<HTMLButtonElement>();
const dialog = ref<HTMLDialogElement>();
const opened = ref(false);
const apps = ref<TvApp[]>([]);
const loading = ref(false);
const launching = ref(false);
const warning = ref("");
let generation = 0;

function close() {
  if (!opened.value) return;
  generation++;
  window.removeEventListener("autobackup-back", back, true);
  dialog.value?.close?.();
  opened.value = false;
  apps.value = [];
  launching.value = false;
  loading.value = false;
  void nextTick(() => trigger.value?.focus());
}

function back(event: Event) {
  event.preventDefault();
  event.stopImmediatePropagation();
  close();
}

async function refresh() {
  if (loading.value || launching.value) return;
  const current = ++generation;
  loading.value = true;
  warning.value = "";
  try {
    const result = await updateTvSettings("apps");
    if (current !== generation) return;
    apps.value = result.apps ?? [];
    await nextTick();
    if (current === generation) dialog.value?.querySelector<HTMLButtonElement>("[data-tv-app]")?.focus();
  } catch {
    if (current === generation) warning.value = "无法读取应用列表，请刷新重试。";
  } finally {
    if (current === generation) loading.value = false;
  }
}

async function open() {
  if (opened.value) return;
  opened.value = true;
  window.addEventListener("autobackup-back", back, true);
  await nextTick();
  if (!dialog.value || !opened.value) return;
  if (dialog.value.showModal) dialog.value.showModal();
  else dialog.value.open = true;
  await refresh();
}

async function launch(app: TvApp) {
  if (launching.value || loading.value) return;
  const current = generation;
  launching.value = true;
  warning.value = "";
  try {
    const result = await updateTvSettings("launch:" + app.packageName);
    if (current !== generation) return;
    if (result.unsupported || !result.tv) {
      warning.value = "此应用当前无法打开，请刷新应用列表。";
    } else {
      close();
    }
  } catch {
    if (current === generation) warning.value = "无法启动此应用，请稍后重试。";
  } finally {
    if (current === generation) launching.value = false;
  }
}

onUnmounted(close);
</script>

<template>
  <button ref="trigger" type="button" class="tv-launch-trigger" aria-haspopup="dialog"
    :aria-expanded="opened" @click="open"><LayoutGrid :size="19" aria-hidden="true" />应用列表</button>
  <Teleport to="body">
    <dialog v-if="opened" ref="dialog" class="card tv-launcher" aria-labelledby="tv-apps-title"
      @cancel.prevent="close" @keydown.esc.prevent.stop="close">
      <header>
        <h2 id="tv-apps-title">应用列表</h2>
        <button type="button" :aria-disabled="loading || launching" @click="refresh">
          <RefreshCw :size="18" aria-hidden="true" />刷新
        </button>
        <button type="button" @click="close"><X :size="18" aria-hidden="true" />关闭</button>
      </header>
      <p v-if="warning" role="alert">{{ warning }}</p>
      <p v-else-if="loading" role="status">正在读取应用列表…</p>
      <p v-else-if="!apps.length" role="status">没有找到其他可打开的应用。</p>
      <ul v-if="apps.length">
        <li v-for="app in apps" :key="app.packageName">
          <button type="button" data-tv-app :aria-disabled="loading || launching" @click="launch(app)">
            <span>{{ app.label }}</span>
            <small class="file-name">{{ app.packageName }}</small>
          </button>
        </li>
      </ul>
    </dialog>
  </Teleport>
</template>

<style scoped>
.tv-launch-trigger { border: 0; background: transparent; box-shadow: none; color: var(--muted-foreground); padding: 7px 2px; }
.tv-launcher { margin: auto; width: min(90vw, 1030px); max-height: 86vh; color: var(--foreground); }
.tv-launcher[open] { display: flex; flex-direction: column; gap: 14px; }
.tv-launcher::backdrop { background: rgb(0 0 0 / 52%); }
header { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; }
h2 { margin-right: auto; }
ul { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 210px), 1fr)); gap: 14px; overflow: auto; padding: 8px; }
li { display: grid; min-width: 0; }
li button { flex-direction: column; padding: 16px; min-height: 92px; }
li span { font-size: 18px; font-weight: 650; }
small { color: var(--muted-foreground); }
[role=alert] { color: var(--destructive); }
button:focus { outline: 4px solid var(--ring); outline-offset: 2px; scroll-margin: 10px; }
li button:focus { color: var(--accent-foreground); background: var(--accent); }
</style>
