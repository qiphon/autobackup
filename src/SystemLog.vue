<script setup lang="ts">
import { ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { ScrollText } from "@lucide/vue";

const opened = ref(false);
const loading = ref(false);
const text = ref("");
const error = ref("");
const next = ref<number | null>(null);
const panel = ref<HTMLElement>();

async function read(offset = 0) {
  if (loading.value) return;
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

function toggle() {
  opened.value = !opened.value;
  if (opened.value) void read();
}
</script>

<template>
  <section class="card logs" aria-label="系统日志">
    <button :aria-expanded="opened" aria-controls="system-log" @click="toggle">
      <ScrollText :size="18" aria-hidden="true" />{{ opened ? "关闭系统日志" : "打开系统日志" }}
    </button>
    <div id="system-log" v-if="opened">
      <p>仅保存在本机，最多 5 MiB。空间不足时自动删除最早的日志。</p>
      <div class="actions">
        <button :disabled="loading" @click="read()">刷新日志</button>
        <button v-if="next !== null" :disabled="loading" @click="read(next)">查看更早日志</button>
      </div>
      <p v-if="error" role="alert">{{ error }}</p>
      <p v-else-if="loading || !text" role="status">{{ loading ? "读取中…" : "暂无日志" }}</p>
      <pre v-show="text" ref="panel" tabindex="0" aria-label="系统日志内容">{{ text }}</pre>
    </div>
  </section>
</template>

<style scoped>
.logs { min-width: 0; }
.actions { display: flex; gap: 8px; flex-wrap: wrap; }
pre { max-height: 48vh; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere;
  user-select: text; font-size: 13px; line-height: 1.7; background: var(--muted);
  padding: 12px; border-radius: var(--radius); }
pre:focus-visible { outline: 2px solid var(--primary); }
</style>
