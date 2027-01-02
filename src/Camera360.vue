<script setup lang="ts">
import { Grid2x2, Move, LogIn, LogOut, RefreshCw, Square } from "@lucide/vue";
import { computed, inject, nextTick, onBeforeMount, onBeforeUnmount, onMounted, ref } from "vue";
import Camera360Tile from "./Camera360Tile.vue";
import CameraRecorder from "./CameraRecorder.vue";
import { cameraTabKey, pageSize } from "./cameraMemory";
import { recordingLabels } from "./cameraCloud";
import { invoke } from "./diagnostics";

type Device = { id: string; name: string; model: string; offline: boolean; ptz: boolean };
type Account = {
  connected: boolean; authorized: boolean; devices: Device[]; controlNotice: string;
  remembered?: boolean; restorePending?: boolean; clearPending?: boolean; sessionNotice?: string;
};
const tab = inject(cameraTabKey, {});
const account = ref<Account>();
const panel = ref<HTMLElement>();
const canRetry = computed(() => !account.value || account.value.restorePending);
const busy = ref("");
const error = ref("");
const editing = ref(false);
const appKey = ref("");
const appSecret = ref("");
function closeForm() {
  editing.value = false;
  appKey.value = appSecret.value = "";
}
const selected = ref<string[]>([]);
const visible = ref(!document.hidden);
const recorder = ref<InstanceType<typeof CameraRecorder>>();
const tiles = ref<InstanceType<typeof Camera360Tile>[]>([]);
const devices = computed(() => account.value?.devices ?? []);
const playing = computed(() => devices.value.filter(d => selected.value.includes(d.id)));
const recording = computed(() => recorder.value?.active ?? []);
const labels = computed(() => recordingLabels(devices.value.map(d => d.name)));
const feeds = computed(() => devices.value.flatMap((d, i) => {
  const tile = tiles.value.find(t => t.device === d.id && t.ready);
  return tile?.lease ? [{id:d.id, name:labels.value[i], lease:tile.lease}] : [];
}));
let gone = false;

function choose(ids: string[]) {
  tab.cloudSelection = selected.value = ids.slice(0, pageSize);
}
async function flush() {
  await Promise.all(tiles.value.map(tile => tile.flush()));
}
async function toggle(device: Device) {
  if (selected.value.includes(device.id)) {
    await tiles.value.find(tile => tile.device === device.id)?.flush();
    choose(selected.value.filter(id => id !== device.id));
  } else {
    choose([...selected.value, device.id]);
  }
}
async function stopAll() {
  await flush();
  choose([]);
}
async function update(action: "status" | "login" | "refresh" | "logout" | "authorize" | "revoke") {
  if (busy.value) return;
  const restoreFocus = panel.value?.contains(document.activeElement);
  busy.value = action;
  error.value = "";
  try {
    const args = action === "authorize" ? {action, appKey:appKey.value.trim(), appSecret:appSecret.value.trim()} : {action};
    closeForm();
    if (action === "logout" || action === "login") await stopAll();
    const result = await invoke<Account>("camera360_account", args);
    if (gone) return;
    account.value = result;
    if (!result?.connected) choose([]);
    else if (action === "status")
      choose((tab.cloudSelection ?? []).filter(id => devices.value.some(d => d.id === id)));
  } catch (e) {
    if (!gone) error.value = typeof e === "string" ? e : "360 账号操作失败，请稍后再试。";
  } finally {
    busy.value = "";
    if (restoreFocus) void nextTick(() => {
      if (!gone && document.activeElement === document.body)
        panel.value?.querySelector<HTMLButtonElement>("button:enabled")?.focus();
    });
  }
}
function finish() {
  if (recorder.value?.ticket) return recorder.value.stop();
}
defineExpose({finish});
async function visibility() {
  if (document.hidden) await finish();
  visible.value = !document.hidden;
}
onBeforeMount(() => { void update("status"); });
onMounted(() => { document.addEventListener("visibilitychange",visibility); });
onBeforeUnmount(() => {
  gone = true;
  document.removeEventListener("visibilitychange",visibility);
});
</script>

<template>
  <section ref="panel" class="cloud-camera" aria-label="360 摄像机">
    <p v-if="!busy && account?.sessionNotice" class="notice" role="alert">{{ account.sessionNotice }}</p>
    <p v-if="busy === 'status'" role="status">正在恢复 360 登录并验证设备…</p>
    <div v-else-if="account?.clearPending" class="actions">
      <button type="button" :disabled="!!busy" @click="update('logout')">
        <LogOut :size="17" aria-hidden="true" />重试清除
      </button>
    </div>
    <template v-else-if="!account?.connected">
      <p v-if="!canRetry">登录绑定摄像机的 360 账号，查看 D816 等支持网页直播的设备，无需局域网搜索。</p>
      <div class="actions">
        <button v-if="canRetry" type="button" class="primary" :disabled="!!busy" @click="update('status')">
          <RefreshCw :size="17" aria-hidden="true" />重试恢复
        </button>
        <button type="button" :class="{primary:!canRetry}" :disabled="!!busy" @click="update('login')">
          <LogIn :size="17" aria-hidden="true" />{{ canRetry ? "重新登录" : "登录 360 账号" }}
        </button>
        <button v-if="canRetry" type="button" :disabled="!!busy" @click="update('logout')">
          <LogOut :size="17" aria-hidden="true" />退出登录
        </button>
      </div>
      <small>请在 360 官方页面完成验证。登录状态会加密保存在本机，退出登录后清除。</small>
    </template>
    <template v-else>
      <div class="actions">
        <strong>已登录 · {{ devices.length }} 台设备</strong>
        <button type="button" :disabled="!!busy || !!playing.length" @click="update('refresh')">
          <RefreshCw :size="16" aria-hidden="true" />刷新设备
        </button>
        <button v-if="account.authorized" type="button" :disabled="!!busy" @click="update('revoke')">
          <Move :size="16" aria-hidden="true" />清除云台授权
        </button>
        <button v-else type="button" :disabled="!!busy" :aria-expanded="editing" @click="editing ? closeForm() : editing = true">
          <Move :size="16" aria-hidden="true" />配置云台
        </button>
        <button type="button" :disabled="!!busy" @click="update('logout')">
          <LogOut :size="16" aria-hidden="true" />退出登录
        </button>
      </div>
      <small v-if="account.remembered">登录状态已在本机加密保存，退出登录后清除。</small>
      <small v-else-if="!account.sessionNotice">登录仅在本次运行期间有效。</small>
      <form v-if="editing" autocomplete="off" @submit.prevent="update('authorize')">
        <small>云台步进需要 360 IoT 应用的设备列表和 PTZActionControlV2 权限。仅填写自己的应用授权，退出登录或关闭应用后清除。直播和录像无需配置。</small>
        <label>App Key<input type="text" v-model="appKey" autocomplete="off" autocapitalize="off" spellcheck="false" required /></label>
        <label>App Secret<input type="password" v-model="appSecret" autocomplete="new-password" required /></label>
        <div class="actions">
          <button type="submit" class="primary" :disabled="!!busy || !appKey.trim() || !appSecret.trim()">验证云台授权</button>
          <button type="button" @click="closeForm">取消</button>
        </div>
      </form>
      <small v-if="account.controlNotice">{{ account.controlNotice }}</small>
      <p v-if="!devices.length">当前账号没有可用的网页摄像机。请确认绑定账号及设备是否支持 360 网页直播。</p>
      <div v-else class="devices">
        <button v-for="device in devices" :key="device.id" type="button"
          :aria-pressed="selected.includes(device.id)"
          :disabled="!!busy || (!selected.includes(device.id) && selected.length >= pageSize)" @click="toggle(device)">
          <span class="file-name">{{ device.name }}</span>
          <span v-if="device.model">{{ device.model }}</span>
          <span v-if="device.offline">离线</span>
        </button>
      </div>
      <div class="actions" v-if="devices.length">
        <button type="button" v-if="!playing.length && devices.some(d => !d.offline)" :disabled="!!busy" class="primary"
          @click="choose(devices.filter(d => !d.offline).map(d => d.id))">
          <Grid2x2 :size="17" aria-hidden="true" />{{ devices.length > pageSize ? '播放前 9 路' : '播放在线设备' }}
        </button>
        <button type="button" v-else-if="playing.length" :disabled="!!busy" @click="stopAll">
          <Square :size="16" aria-hidden="true" />全部停止
        </button>
        <small>{{ playing.length }} / {{ pageSize }} 路 · 点设备切换播放，点画面全屏</small>
      </div>
    </template>
    <p v-if="busy && busy !== 'status'" role="status">
      {{ busy === "login" ? "正在等待 360 登录和设备验证…" : busy === "logout" ? "正在清除本机登录信息…" : "正在更新 360 设备…" }}
    </p>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <div v-if="visible && playing.length" class="wall" :class="{many:playing.length > 4, single:playing.length === 1}">
      <Camera360Tile v-for="(d,i) in playing" ref="tiles" :channel="i + 1" :key="d.id" :device="d.id" :name="d.name" :ptz="d.ptz"
        :ticket="recording.includes(d.id) ? recorder?.ticket : undefined" @stop="toggle(d)" />
    </div>
    <CameraRecorder ref="recorder" :streams="feeds" :before-stop="flush" />
  </section>
</template>

<style scoped>
.cloud-camera, .wall, .devices, form, form label { display:grid; min-width:0; gap:12px; }
form { background:var(--muted); border-radius:var(--radius); padding:12px; }
.actions { display:flex; flex-wrap:wrap; align-items:center; gap:8px; }
.devices { grid-template-columns:repeat(auto-fit,minmax(min(100%,175px),1fr)); gap:8px; }
.devices button { min-width:0; justify-content:flex-start; }
.devices button span { overflow-wrap:anywhere; min-width:0; }
.devices button span:first-child { flex:1; text-align:left; }
.wall { grid-template-columns:repeat(2,minmax(0,1fr)); }
.wall.many { grid-template-columns:repeat(3,minmax(0,1fr)); }
.wall.single { grid-template-columns:minmax(0,1fr); }
@media (max-width:720px) {
  .devices { grid-template-columns:repeat(2,minmax(0,1fr)); }
  .devices button { flex-wrap:wrap; padding:8px; }
  .wall.many { grid-template-columns:repeat(2,minmax(0,1fr)); }
  .wall { gap:8px; }
}
</style>
