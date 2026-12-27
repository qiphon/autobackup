<script setup lang="ts">
import { invoke } from "./diagnostics";
import LanSharing from "./LanSharing.vue";
import { QrcodeSvg } from "qrcode.vue";
import WebConversation from "./WebConversation.vue";
import { Clipboard, Download, Globe, Send } from "@lucide/vue";
import { onMounted, onUnmounted, ref } from "vue";

defineProps<{ settingsOpen?: boolean; syncStatus?: string }>();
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
  <main class="transfer">
    <header>
      <h1>局域网互传</h1>
      <p>在同一 Wi-Fi 或有线网络内分享内容。</p>
    </header>

    <section class="card web-share" aria-labelledby="receive-heading">
      <div class="heading">
        <h2 id="receive-heading"><Globe :size="21" aria-hidden="true" />网页分享</h2>
        <button v-if="invitation" type="button" :disabled="busy"
          @click="action(async () => { await invoke('lan_stop'); invitation = null; await refresh(); })">停止接收</button>
        <button v-else class="primary-action" type="button" :disabled="busy"
          @click="action(async () => { invitation = await invoke<string>('lan_start'); })">开启接收</button>
      </div>
      <p v-if="!invitation">生成 15 分钟有效的链接和二维码。对方用浏览器打开，就能和你聊天、互发剪贴板文字和文件。</p>
      <div v-else class="invitation">
        <QrcodeSvg :value="invitation" :size="148" :margin="4" role="img" aria-label="网页分享二维码" />
        <div>
          <label for="invite">用浏览器扫码或打开链接</label>
          <div class="link-row">
            <input id="invite" ref="inviteInput" :value="invitation" readonly @focus="inviteInput?.select()" />
            <button type="button" @click="copy"><Clipboard :size="17" aria-hidden="true" />复制</button>
          </div>
          <p>请保持应用打开。链接 15 分钟有效，持有链接的人均可查看本次分享。仅在可信网络使用。</p>
        </div>
      </div>
      <p v-if="message" role="status">{{ message }}</p>
      <p v-if="error" class="error-text" role="alert">{{ error }}</p>
      <WebConversation v-if="invitation" :key="invitation" :link="invitation" />
      <form v-else @submit.prevent="action(async () => { await invoke('lan_send', { link: receiverLink }); })">
        <label for="receiver-link">已有对方的链接？</label>
        <div class="link-row">
          <input id="receiver-link" v-model="receiverLink" type="url" required placeholder="http://192.168.1.10:…" />
          <button :disabled="busy"><Send :size="16" aria-hidden="true" />打开发送页</button>
        </div>
      </form>
    </section>

    <LanSharing :settings-open="settingsOpen" :sync-status="syncStatus" @configuration-changed="emit('configurationChanged')" />

    <section class="history" aria-labelledby="history-heading">
      <h2 id="history-heading">传输记录</h2>
      <p v-if="!records.length">成功接收的文件会显示在这里。</p>
      <ul v-else>
        <li v-for="record in records" :key="record.id">
          <div>
            <strong>{{ record.name }}</strong>
            <p>已接收 · {{ size(record.bytes) }} · {{ new Date(record.received_at * 1000).toLocaleString() }}</p>
          </div>
          <button type="button" :disabled="busy" :aria-label="`下载 ${record.name}`"
            @click="action(async () => { await invoke('lan_download', { id: record.id }); })">
            <Download :size="18" aria-hidden="true" /> 下载
          </button>
        </li>
      </ul>
    </section>
  </main>
</template>

<style scoped>
header p, section p { margin-top: 6px; }
.web-share { display: grid; gap: 12px; grid-template-columns: minmax(0, 1fr); }
.heading, h2, .invitation, .link-row, .history li { display: flex; align-items: center; gap: 10px; }
.heading { justify-content: space-between; flex-wrap: wrap; }
h2 svg { color: var(--primary); }
.link-row { margin-top: 6px; }
.link-row input, .invitation > div, .history li div { flex: 1; min-width: 0; }
.history li { margin-top: 14px; border-top: 1px solid var(--border); padding-top: 14px; }
@media (max-width: 540px) {
  .invitation { flex-direction: column; }
  .invitation > div { width: 100%; }
}
</style>
