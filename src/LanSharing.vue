<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { onMounted, onUnmounted, ref } from "vue";

type Device = { name: string; ip: string; port: number };
type Connection = { name: string; link: string };
type Snapshot = {
  enabled: boolean; name: string | null; pin: string | null; devices: Device[];
  connections: Connection[]; clipboard: string | null; error: string | null;
};

const emit = defineEmits<{ configurationChanged: [] }>();
const snapshot = ref<Snapshot | null>(null);
const name = ref("");
const device = ref<Device | null>(null);
const pin = ref("");
const peer = ref<Connection | null>(null);
const text = ref("");
const busy = ref(false);
const problem = ref("");
const notice = ref("");
let timer: ReturnType<typeof setInterval> | undefined;

async function refresh(mutation = false) {
  const fresh = await invoke<Snapshot>("lan_sharing_status");
  if (busy.value && !mutation) return;
  if (!snapshot.value && !name.value) name.value = fresh.name ?? "";
  snapshot.value = fresh;
  if (peer.value) peer.value = fresh.connections.find(item => item.link === peer.value?.link) ?? null;
}

async function run(action: () => Promise<void>) {
  if (busy.value) return;
  busy.value = true;
  notice.value = "";
  problem.value = "";
  try {
    await action();
    await refresh(true);
  } catch (error) {
    problem.value = typeof error === "string" ? error : "操作未完成，请重试。";
    await refresh(true).catch(() => {});
  } finally {
    busy.value = false;
  }
}

function toggle() {
  void run(async () => {
    if (snapshot.value?.enabled) {
      await invoke("lan_sharing_stop");
      device.value = null;
      pin.value = "";
      peer.value = null;
      text.value = "";
    } else {
      await invoke("lan_sharing_start", { name: name.value });
      if (snapshot.value?.name !== name.value.trim()) emit("configurationChanged");
    }
  });
}

function connect() {
  void run(async () => {
    await invoke("lan_sharing_connect", { device: device.value, pin: pin.value });
    pin.value = "";
    device.value = null;
    notice.value = "已连接，可在下方选择共享内容。";
  });
}

function files(images: boolean) {
  void run(async () => { await invoke("lan_sharing_files", { link: peer.value?.link, images }); });
}

function send() {
  void run(async () => {
    await invoke("lan_sharing_clipboard", { link: peer.value?.link, text: text.value });
    notice.value = "文字已送达。";
    text.value = "";
  });
}

async function copyReceived() {
  try {
    await navigator.clipboard.writeText(snapshot.value?.clipboard ?? "");
    notice.value = "已复制到本机剪贴板。";
  } catch {
    notice.value = "可选中文字后使用系统菜单复制。";
  }
}

onMounted(() => {
  void refresh().catch(() => { problem.value = "暂时无法读取共享设置。"; });
  timer = setInterval(() => {
    if (!busy.value && !document.hidden) void refresh().catch(() => {});
  }, 1800);
});
onUnmounted(() => clearInterval(timer));
</script>

<template>
  <section class="sharing" aria-labelledby="nearby-heading">
    <header class="sharing-head">
      <h2 id="nearby-heading">附近设备与共享</h2>
      <span role="status">{{ snapshot?.enabled ? "共享开启" : "共享关闭" }}</span>
    </header>
    <form class="settings" @submit.prevent="toggle">
      <label for="lan-name">局域网用户名</label>
      <div class="controls">
        <input id="lan-name" v-model="name" :disabled="snapshot?.enabled" maxlength="48"
          required placeholder="例如 Qiphon 的手机" autocomplete="off" />
        <button :disabled="busy" :class="{ primary: !snapshot?.enabled }">
          {{ snapshot?.enabled ? "关闭共享" : "开启发现与共享" }}
        </button>
      </div>
    </form>

    <template v-if="snapshot?.enabled">
      <p>把本机配对码告诉对方，以允许对方连接。关闭共享后，配对码和连接立即失效。</p>
      <output class="pair-code" aria-label="本机配对码">{{ snapshot.pin }}</output>
      <h3>同一网络的设备</h3>
      <p v-if="!snapshot.devices.length">正在发现附近设备。请在另一台设备也开启共享。</p>
      <ul v-else>
        <li v-for="entry in snapshot.devices" :key="`${entry.ip}:${entry.port}`">
          <span>{{ entry.name }} <small>{{ entry.ip }}</small></span>
          <button :disabled="busy" type="button" @click="device = entry; pin = ''">连接</button>
        </li>
      </ul>
      <form v-if="device" class="settings pairing" @submit.prevent="connect">
        <label for="pair-code">{{ device.name }} 的配对码</label>
        <div class="controls">
          <input id="pair-code" v-model="pin" required maxlength="12" autocomplete="off" autocapitalize="off" />
          <button class="primary" :disabled="busy">确认连接</button>
          <button type="button" @click="device = null; pin = ''">取消</button>
        </div>
      </form>
      <h3>已连接</h3>
      <p v-if="!snapshot.connections.length">完成配对后可以双向共享。</p>
      <ul v-else>
        <li v-for="connection in snapshot.connections" :key="connection.link">
          <span>{{ connection.name }}</span>
          <button type="button" :aria-pressed="peer?.link === connection.link" @click="peer = connection">选择</button>
        </li>
      </ul>
      <div v-if="peer" class="paired">
        <h3>发送给 {{ peer.name }}</h3>
        <div class="controls">
          <button type="button" :disabled="busy" @click="files(true)">共享图片</button>
          <button type="button" :disabled="busy" @click="files(false)">共享文件</button>
        </div>
        <form class="settings" @submit.prevent="send">
          <label for="share-text">共享剪贴板文字</label>
          <textarea id="share-text" v-model="text" rows="3" required placeholder="粘贴要共享的文字"></textarea>
          <button class="primary" :disabled="busy">发送文字</button>
        </form>
      </div>
      <div v-if="snapshot.clipboard !== null" class="paired">
        <h3>收到的剪贴板文字</h3>
        <textarea :value="snapshot.clipboard" readonly rows="3" aria-label="收到的剪贴板文字"></textarea>
        <button type="button" @click="copyReceived">复制到剪贴板</button>
      </div>
    </template>
    <p v-if="problem || snapshot?.error" class="problem" role="alert">{{ problem || snapshot?.error }}</p>
    <p v-if="notice" role="status">{{ notice }}</p>
  </section>
</template>

<style scoped>
.sharing { padding: clamp(16px, 3vw, 25px); background: white; border: 1px solid var(--border); border-radius: 18px; }
.sharing-head, .controls, li { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.sharing-head, li { justify-content: space-between; }
h2 { margin: 0; font-size: 1.1rem; }
h3 { font-size: .95rem; margin: 16px 0 5px; }
label { display: block; font-weight: 650; margin: 8px 0 5px; }
p, small, header span { color: var(--muted); font-size: .87rem; }
input, textarea, button, output { border: 1px solid var(--border); border-radius: 10px; padding: 8px 11px; min-height: 44px; font: inherit; }
input { flex: 1; min-width: 130px; }
textarea { width: 100%; resize: vertical; display: block; margin-bottom: 7px; }
button { background: white; color: var(--green); cursor: pointer; }
button.primary, button[aria-pressed="true"] { background: var(--green); color: white; }
ul { padding: 0; list-style: none; }
li { border-top: 1px solid var(--border); padding: 5px 0; overflow-wrap: anywhere; }
.pair-code { display: inline-flex; align-items: center; font-family: monospace; letter-spacing: .08em; background: #eff6ef; }
.paired, .pairing { padding: 10px; margin-top: 8px; border: 1px solid var(--border); border-radius: 12px; }
.problem { color: #8c2626; }
</style>
