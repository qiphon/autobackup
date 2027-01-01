<script setup lang="ts">
import { Cctv, Grid2X2, Play, Plus, Search, Square } from "@lucide/vue";
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import CameraAccount from "./CameraAccount.vue";
import CameraPreview from "./CameraPreview.vue";
import { invoke } from "./diagnostics";

const props = defineProps<{ localIp?: string }>();
type Camera = { name: string; address: string };
type Stream = Camera & { host: string; username?: string; password?: string };
const devices = ref<Camera[]>();
const streams = ref<Stream[]>([]);
const playing = computed(() => new Set(streams.value.map(camera => camera.address)));
const remaining = computed(() => devices.value?.filter(camera => !playing.value.has(camera.address)) ?? []);
const searching = ref(false);
const adding = ref(false);
const address = ref("");
const username = ref("");
const password = ref("");
const error = ref("");
const grid = ref<HTMLElement>();
const searchButton = ref<HTMLButtonElement>();
const playAllButton = ref<HTMLButtonElement>();
let manualNumber = 0;
let revision = 0;

function clearAccount() {
  username.value = password.value = error.value = "";
}
function choose(target: string) {
  clearAccount();
  address.value = target;
}
async function search() {
  if (searching.value) return;
  const request = ++revision;
  const restoreFocus = document.activeElement === searchButton.value;
  searching.value = true;
  devices.value = undefined;
  choose("");
  try {
    const results = await invoke<Camera[]>("camera_discover", {localIp: props.localIp || null});
    if (request === revision) devices.value = results;
  } catch (reason) {
    if (request === revision) error.value = typeof reason === "string" ? reason : "搜索失败，请检查局域网权限。";
  } finally {
    if (request === revision) {
      searching.value = false;
      await nextTick();
      if (restoreFocus && document.activeElement === document.body && request === revision)
        (playAllButton.value ?? searchButton.value)?.focus();
    }
  }
}

function focusCamera(index: number) {
  void nextTick(() => {
    const wall = grid.value;
    const tiles = wall?.querySelectorAll<HTMLElement>("[data-camera]");
    const tile = tiles?.[Math.min(index, tiles.length - 1)];
    const target = tile?.querySelector("button") ?? searchButton.value;
    target?.focus({preventScroll: true});
    const visible = wall && wall.offsetHeight <= window.innerHeight ? wall : tile ?? target;
    visible?.scrollIntoView?.({block: "nearest"});
  });
}

function play(targets: Camera[]) {
  if (searching.value || !targets.length) return;
  if (typeof VideoDecoder === "undefined") {
    error.value = "当前系统 WebView 不支持 WebCodecs，无法播放摄像头视频。";
    return;
  }
  const selected = address.value.trim();
  const first = streams.value.length;
  const added = new Set(playing.value);
  for (const camera of targets) {
    if (!camera.address || added.has(camera.address)) continue;
    added.add(camera.address);
    let host = "";
    // Show only the host. Manual RTSP paths and queries can be private.
    try { host = new URL(camera.address).host; } catch { /* Native validation reports an invalid address. */ }
    // Never reuse the selected device's credentials on another discovered host.
    const account = camera.address === selected ? { username: username.value, password: password.value } : {};
    streams.value.push({ ...camera, host, ...account });
  }
  clearAccount();
  adding.value = false;
  focusCamera(first);
}
function playOne() {
  const target = address.value.trim();
  if (!target || playing.value.has(target)) return;
  play([devices.value?.find(camera => camera.address === target) ?? {name:"手动摄像头 " + ++manualNumber, address:target}]);
}
function stop(index: number) {
  streams.value.splice(index, 1);
  if (!streams.value.length) adding.value = false;
  focusCamera(index);
}
function stopAll() {
  ++revision;
  searching.value = adding.value = false;
  // Each keyed preview owns its decoder and closes even a late session on unmount.
  streams.value = [];
  clearAccount();
}
function toggleAdd() {
  adding.value = !adding.value;
  choose("");
  if (adding.value) void nextTick(() => searchButton.value?.focus());
}
function hide() {
  if (document.hidden) stopAll();
}
watch(() => props.localIp, () => {
  stopAll();
  devices.value = undefined;
  address.value = "";
});
onMounted(() => document.addEventListener("visibilitychange", hide));
onBeforeUnmount(() => {
  document.removeEventListener("visibilitychange", hide);
  stopAll();
});
</script>

<template>
  <template v-if="streams.length">
    <div v-if="streams.length > 1" class="actions">
      <strong>{{ streams.length }} 路摄像头</strong>
      <button type="button" @click="stopAll(); focusCamera(0)">
        <Square :size="16" aria-hidden="true" />全部停止
      </button>
    </div>
    <div ref="grid" class="streams" :class="{ quad: streams.length === 4 }">
      <CameraPreview v-for="(camera, index) in streams" :key="camera.address" v-bind="camera"
        @started="camera.password = ''" @stop="stop(index)" />
    </div>
    <div class="actions">
      <button type="button" :disabled="searching" :aria-expanded="adding" @click="toggleAdd">
        <Plus :size="16" aria-hidden="true" />{{ adding ? "取消添加" : "添加摄像头" }}
      </button>
      <button v-if="!adding && remaining.length" type="button" @click="play(remaining)">
        <Grid2X2 :size="16" aria-hidden="true" />全部播放
      </button>
    </div>
  </template>
  <div v-if="!streams.length || adding" class="camera">
    <div class="actions">
      <button ref="searchButton" type="button" :disabled="searching" @click="search">
        <Search :size="16" aria-hidden="true" />{{ searching ? "正在搜索…" : "搜索摄像头" }}
      </button>
      <button v-if="devices && devices.length > 1 && remaining.length" ref="playAllButton" type="button" class="primary"
        @click="play(remaining)">
        <Grid2X2 :size="16" aria-hidden="true" />全部播放
      </button>
      <small role="status">{{ devices ? '找到 ' + devices.length + ' 台摄像头' : '搜索同一网段开启 ONVIF 的设备' }}</small>
    </div>
    <small v-if="devices && !devices.length">请确认摄像头已开启 ONVIF。跨网段时，可手动输入能直连的内网地址。</small>
    <div v-if="devices?.length" class="devices">
      <button v-for="item in devices" :key="item.address" type="button" :disabled="playing.has(item.address)"
        :aria-pressed="address === item.address" @click="choose(item.address)">
        <Cctv :size="20" aria-hidden="true" />
        <span>{{ item.name }}<small>{{ item.address.split('/')[2] }}</small></span>
      </button>
    </div>
    <form autocomplete="off" @submit.prevent="playOne">
      <label>ONVIF 服务地址或 RTSP 视频流
        <input v-model="address" maxlength="2048" required type="url" spellcheck="false" autocapitalize="off"
          placeholder="rtsp://192.168.1.20:554/stream" @input="clearAccount" />
      </label>
      <CameraAccount v-model:username="username" v-model:password="password" />
      <small v-if="devices && devices.length > 1">账号和密码仅用于所选地址。全部播放后，可为需要登录的摄像头分别填写并重试。</small>
      <div class="actions">
        <button type="submit" class="primary" :disabled="searching || !address.trim() || playing.has(address.trim())">
          <Play :size="16" aria-hidden="true" />播放
        </button>
        <small>请核对设备 IP，仅在可信网络查看已获授权的画面。RTSP 视频未加密。</small>
      </div>
    </form>
  </div>
  <p v-if="error" role="alert" class="error">{{ error }}</p>
</template>

<style scoped>
.camera, form, label, .devices, .streams { display: grid; min-width: 0; gap: 12px; }
.streams { grid-template-columns: repeat(auto-fit,minmax(min(100%, 18rem),1fr)); gap: 18px 12px; }
/* Leave room for both rows of captions and controls on a TV. */
.quad {
  grid-template-columns: repeat(auto-fit,minmax(min(100%, max(18rem, 34%)),1fr));
  width: 100%; max-width: max(40rem, calc((100vh - 14rem) * 16 / 9)); margin-inline: auto;
}
.devices { grid-template-columns: repeat(auto-fit,minmax(min(100%, 200px),1fr)); }
label { gap: 6px; }
.actions { display: flex; align-items: center; flex-wrap: wrap; gap: 10px; }
.actions small { flex: 1 1 180px; }
.actions strong { margin-right: auto; }
.devices button { justify-content: flex-start; gap: 10px; text-align: left; overflow-wrap: anywhere; }
.devices svg { flex: none; }
.devices small { display: block; font-weight: 400; color: inherit; }
</style>
