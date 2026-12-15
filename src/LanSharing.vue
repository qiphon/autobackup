<script setup lang="ts">
const harmony = String(import.meta.env.HARMONY) === "true";
import ScreenCast from "./ScreenCast.vue";
import { invoke } from "@tauri-apps/api/core";
import { onMounted, onUnmounted, ref } from "vue";

type Device = { name: string; ip: string; port: number };
type Connection = { name: string; link: string };
type Snapshot = {
  enabled: boolean; name: string | null; pin: string | null; devices: Device[];
  connections: Connection[]; clipboard: string | null; error: string | null;
};

defineProps<{ syncStatus?: string }>();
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
  if (fresh.name && (snapshot.value ? name.value === snapshot.value.name : !name.value)) name.value = fresh.name;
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

function saveName() {
  void run(async () => {
    const value = name.value.trim();
    if (!value || new TextEncoder().encode(value).length > 96) {
      problem.value = "请输入有效的用户名，最多 96 字节。";
      return;
    }
    await invoke("restore_cloud_name", { name: value });
    name.value = value;
    notice.value = "用户名已保存到本机。";
    emit("configurationChanged");
  });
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
      name.value = name.value.trim();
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
        <input id="lan-name" v-model="name" :disabled="busy || snapshot?.enabled" maxlength="48"
          required placeholder="例如 Qiphon 的手机" autocomplete="off" />
        <button v-if="!snapshot?.enabled" type="button" :disabled="busy || !name.trim()" @click="saveName">保存用户名</button>
        <button v-if="!harmony" :disabled="busy" :class="{ primary: !snapshot?.enabled }">
          {{ snapshot?.enabled ? "关闭共享" : "开启发现与共享" }}
        </button>
      </div>
      <small role="status">{{ syncStatus || "用户名会随配置备份到百度网盘。" }}</small>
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
      <ScreenCast v-if="snapshot.connections.length" :peers="snapshot.connections" />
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
.sharing-head, .controls, li { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
.sharing-head, li { justify-content: space-between; }
.sharing-head span { font-size: 13px; color: var(--muted-foreground); }
.settings, .paired { display: grid; grid-template-columns: minmax(0,1fr); gap: 10px; }
.controls input { flex: 1 1 120px; }
li { padding-block: 10px; border-bottom: 1px solid var(--border); }
.pair-code { padding: 14px; background: var(--accent); color: var(--accent-foreground); text-align: center; font: 600 22px monospace; letter-spacing: .14em; border-radius: var(--radius); }
</style>
