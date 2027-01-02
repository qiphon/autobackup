<script setup lang="ts">
import { computed, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { television } from "./tvNavigation";
import { copyLanText } from "./lanClipboard";
import { ChevronDown, Copy, ScrollText, Trash2 } from "@lucide/vue";

const opened = ref(false);
const loading = ref(false);
const clearing = ref(false);
const copying = ref(false);
const copied = ref(false);
const busy = computed(() => loading.value || clearing.value || copying.value);
const cleared = ref(false);
const loaded = ref(false);
const text = ref("");
const error = ref("");
const next = ref<number | null>(null);
const panel = ref<HTMLElement>();

async function read(offset = 0) {
  if (busy.value) return;
  copied.value = false;
  cleared.value = false;
  loaded.value = true;
  loading.value = true;
  error.value = "";
  try {
    const [raw, cursor] = await invoke<[string, number | null]>("read_system_log", { offset });
    const lines = raw.trimEnd().split("\n").reverse().map(line =>
      line.replace(/^(\d+) /, (_, stamp) => new Date(Number(stamp)).toLocaleString() + " "));
    text.value = lines.join("\n");
    next.value = cursor;
    if (panel.value) panel.value.scrollTop = 0;
  } catch {
    error.value = "无法读取日志，请刷新重试。";
  } finally { loading.value = false; }
}

async function copyPage() {
  if (busy.value || !text.value) return;
  copying.value = true;
  copied.value = false;
  error.value = "";
  try {
    // Do not append a copy event that moves the current log page cursor.
    await copyLanText(text.value, invoke);
    copied.value = true;
  } catch {
    // Older WebViews may only support copying a visible selection.
    try {
      const selection = window.getSelection();
      if (panel.value && selection) {
        const range = document.createRange();
        range.selectNodeContents(panel.value);
        selection.removeAllRanges();
        selection.addRange(range);
        copied.value = document.execCommand("copy");
        if (copied.value) selection.removeAllRanges();
      }
    } catch { /* Keep the visible text selectable. */ }
    if (!copied.value) error.value = "无法自动复制，请选中本页日志手动复制。";
  } finally { copying.value = false; }
}

async function clearLogs() {
  if (busy.value) return;
  copied.value = false;
  clearing.value = true;
  cleared.value = false;
  error.value = "";
  try {
    await invoke("clear_system_log");
    text.value = "";
    next.value = null;
    loaded.value = cleared.value = true;
  } catch {
    error.value = "未能清除全部日志，请刷新后重试。";
  } finally { clearing.value = false; }
}

function toggle() {
  if (television.value) return;
  opened.value = !opened.value;
  if (opened.value) void read();
}
</script>

<template>
  <section class="feature-panel logs" aria-label="系统日志">
    <h2 class="panel-title">
      <component :is="television ? 'span' : 'button'" class="panel-heading"
        :aria-expanded="television ? undefined : opened" :aria-controls="opened ? 'system-log' : undefined" @click="toggle">
        <span class="panel-icon"><ScrollText :size="19" aria-hidden="true" /></span>
        <span class="panel-label">{{ television ? "系统日志" : opened ? "关闭系统日志" : "打开系统日志" }}</span>
        <ChevronDown v-if="!television" class="panel-chevron" :size="18" aria-hidden="true" />
      </component>
    </h2>
    <div id="system-log" class="panel-content" v-if="opened || television">
      <p>仅保存在本机，每个文件最多 4 MiB，最多保留 2 个文件。写满后自动替换最早的日志文件。</p>
      <div class="actions">
        <button :disabled="busy" @click="read()">{{ loaded ? "刷新日志" : "读取日志" }}</button>
        <button v-if="next !== null" :disabled="busy" @click="read(next)">查看更早日志</button>
        <button type="button" class="copy-logs" :disabled="busy || !text" @click="copyPage">
          <Copy :size="16" aria-hidden="true" />{{ copying ? "复制中…" : "一键复制本页日志" }}
        </button>
        <button class="clear-logs" :disabled="busy" @click="clearLogs">
          <Trash2 :size="16" aria-hidden="true" />{{ clearing ? "清除中…" : "一键清除日志" }}
        </button>
      </div>
      <p v-if="error" role="alert">{{ error }}</p>
      <p v-else-if="copied" role="status">本页日志已复制到剪贴板。</p>
      <p v-else-if="cleared" role="status">已清除全部系统日志。</p>
      <p v-else-if="loaded && (loading || !text)" role="status">{{ loading ? "读取中…" : "暂无日志" }}</p>
      <pre v-show="text" ref="panel" tabindex="0" aria-label="系统日志内容">{{ text }}</pre>
    </div>
  </section>
</template>

<style scoped>
.logs { min-width: 0; }
.actions { display: flex; gap: 8px; flex-wrap: wrap; }
.clear-logs { color: var(--destructive); }
pre { max-height: 48vh; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere;
  user-select: text; font-size: 13px; line-height: 1.7; background: var(--muted);
  padding: 12px; border-radius: var(--radius); }
pre:focus-visible { outline: 2px solid var(--primary); }
</style>
