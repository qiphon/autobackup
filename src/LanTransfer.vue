<script setup lang="ts">
import { invoke } from "./diagnostics";
import LanSharing from "./LanSharing.vue";
import LanNavigation from "./LanNavigation.vue";
import { Clipboard, Download, Radio, Send } from "@lucide/vue";
import { onMounted, onUnmounted, ref } from "vue";

defineProps<{ syncStatus?: string }>();
const emit = defineEmits<{ configurationChanged: [] }>();

type TransferRecord = { id: string; name: string; bytes: number; received_at: number };
const invitation = ref<string | null>(null);
const receiverLink = ref("");
const records = ref<TransferRecord[]>([]);
const busy = ref(false);
const message = ref("");
const error = ref("");
const inviteInput = ref<HTMLInputElement | null>(null);
let timer: ReturnType<typeof setInterval> | undefined;

async function refresh() {
  const [link, history] = await Promise.all([
    invoke<string | null>("lan_status"), invoke<TransferRecord[]>("lan_history"),
  ]);
  invitation.value = link;
  records.value = history;
}

async function action(callback: () => Promise<void>) {
  if (busy.value) return;
  busy.value = true;
  message.value = "";
  error.value = "";
  try {
    await callback();
  } catch (reason) {
    error.value = typeof reason === "string" ? reason : "操作失败，请重试。";
  } finally {
    busy.value = false;
  }
}

const saving = ref("");
function downloadRecord(record: TransferRecord) {
  void action(async () => {
    saving.value = record.id;
    try {
      const location = await invoke<string>("lan_download", { id: record.id });
      message.value = "已保存到 " + location;
    } finally {
      saving.value = "";
    }
  });
}

async function copy() {
  if (!invitation.value) return;
  try {
    await navigator.clipboard.writeText(invitation.value);
    message.value = "已复制接收链接。";
  } catch {
    inviteInput.value?.focus();
    inviteInput.value?.select();
    message.value = "链接已选中，可用系统菜单复制。";
  }
}

function size(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KiB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MiB`;
  return `${(bytes / 1024 ** 3).toFixed(2)} GiB`;
}

onMounted(() => {
  void action(refresh);
  timer = setInterval(() => {
    if (!busy.value && !document.hidden) void refresh().catch(() => {});
  }, 2500);
});
onUnmounted(() => clearInterval(timer));
</script>

<template>
  <LanNavigation>
    <header>
      <h1>局域网互传</h1>
      <p>让设备连接同一 Wi-Fi 或有线网络，再直接发送文件。</p>
    </header>

    <LanSharing :sync-status="syncStatus" @configuration-changed="emit('configurationChanged')" />

    <div class="transfer-grid">
      <section data-lan-section="接收文件" aria-labelledby="receive-heading">
        <Radio :size="23" aria-hidden="true" />
        <h2 id="receive-heading">接收文件</h2>
        <p v-if="!invitation">开启后，把临时链接发给同一网络里的设备。</p>
        <template v-else>
          <p>链接 15 分钟后失效。接收期间请保持应用打开，并在可信网络使用。</p>
          <label for="invite">接收链接</label>
          <div class="link-row">
            <input id="invite" ref="inviteInput" :value="invitation" readonly @focus="inviteInput?.select()" />
            <button type="button" @click="copy"><Clipboard :size="17" aria-hidden="true" />复制</button>
          </div>
        </template>
        <button v-if="invitation" type="button" :disabled="busy"
          @click="action(async () => { await invoke('lan_stop'); await refresh(); })">停止接收</button>
        <button v-else class="primary-action" type="button" :disabled="busy"
          @click="action(async () => { invitation = await invoke<string>('lan_start'); })">开启接收</button>
      </section>

      <section data-lan-section="发送文件" aria-labelledby="send-heading">
        <Send :size="23" aria-hidden="true" />
        <h2 id="send-heading">发送文件</h2>
        <p>粘贴接收设备的链接，在浏览器选择要发送的文件。</p>
        <form @submit.prevent="action(async () => { await invoke('lan_send', { link: receiverLink }); })">
          <label for="receiver-link">接收设备的链接</label>
          <input id="receiver-link" v-model="receiverLink" type="url" required placeholder="http://192.168.1.10:…" />
          <button class="primary-action" :disabled="busy">打开发送页</button>
        </form>
      </section>
    </div>

    <p v-if="message" role="status">{{ message }}</p>
    <p v-if="error" class="error-text" role="alert">{{ error }}</p>
    <section data-lan-section="传输记录" class="history" aria-labelledby="history-heading">
      <h2 id="history-heading">传输记录</h2>
      <p v-if="!records.length">成功接收的文件会显示在这里。</p>
      <ul v-else>
        <li v-for="record in records" :key="record.id">
          <div>
            <strong>{{ record.name }}</strong>
            <p>已接收 · {{ size(record.bytes) }} · {{ new Date(record.received_at * 1000).toLocaleString() }}</p>
          </div>
          <button type="button" :disabled="busy" :aria-label="`下载 ${record.name}`"
            @click="downloadRecord(record)">
            <Download :size="18" aria-hidden="true" /> {{ saving === record.id ? "保存中…" : "下载" }}
          </button>
        </li>
      </ul>
    </section>
  </LanNavigation>
</template>

<style scoped>
.history strong, [role=status] { overflow-wrap: anywhere; }
header p, section p { margin-top: 6px; }
.transfer-grid { display: grid; gap: 16px; grid-template-columns: repeat(2,minmax(0,1fr)); }
.transfer-grid section, form { display: flex; flex-direction: column; gap: 10px; }
section > svg { color: var(--primary); }
.transfer-grid section > button, form { margin-top: auto; }
.link-row, .history li { display: flex; align-items: center; gap: 10px; }
.link-row input, .history li div { flex: 1; min-width: 0; }
.history li { margin-top: 14px; border-top: 1px solid var(--border); padding-top: 14px; }
@media (max-width: 700px) { .transfer-grid { grid-template-columns: minmax(0,1fr); } }
</style>
