<script setup lang="ts">
import { Cctv, Grid2X2, Play, Plus, Search } from "@lucide/vue";
import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import CameraAccount from "./CameraAccount.vue";
import CameraRecorder from "./CameraRecorder.vue";
import { cameraCloudKey } from "./cameraCloud";
import CameraWall, { type CameraStream } from "./CameraWall.vue";
import { invoke } from "./diagnostics";
import { reasonFor } from "./operationLog";
import { television } from "./tvNavigation";
import { cameraView, listView, loadPlayback, createPlaybackSaver, type Camera, type CameraView, type Login } from "./cameraMemory";

const props = defineProps<{ android?: boolean; localIp?: string; defaultIp?: string; passive?: boolean }>();
const view = ref(listView());
const memoryError = ref("");
const remembered = new Set<string>();
const savePlayback = createPlaybackSaver();
let entered = false;
let resumeOnShow = false;
let loading = false;
// Tie search results to the selected interface. Automatic playback still
// asks the native vault to resolve the live interface at the time of use.
const searchIp = computed(() => props.localIp || props.defaultIp);
const devices = ref<Camera[]>();
const missed = ref<Camera[]>([]);
const discovered = computed(() => new Map([...(devices.value ?? []), ...missed.value].map(item => [item.address, item])));
const streams = ref<CameraStream[]>([]);
// Each feed keeps the interface where it was discovered. An explicit choice
// also applies to existing previews on their next retry, even when the IP
// shown for automatic selection did not change.
const routedStreams = computed(() => props.localIp
  ? streams.value.map(camera => ({...camera, localIp:props.localIp}))
  : streams.value);
const playing = computed(() => new Set(streams.value.map(camera => camera.address)));
const remaining = computed(() => devices.value?.filter(camera => !playing.value.has(camera.address)) ?? []);
const mobileGrid = computed(() => props.android && !television.value && streams.value.length + remaining.value.length > 1);
const searching = ref(false);
const adding = ref(false);
const address = ref("");
const username = ref("");
const password = ref("");
const editing = computed(() => !streams.value.length && !!(address.value || username.value || password.value));
const error = ref("");
const wall = ref<InstanceType<typeof CameraWall>>();
const reconnecting = computed(() => wall.value?.failedAddresses.has(address.value.trim()));
const cloud = inject(cameraCloudKey, null);
const recorder = ref<InstanceType<typeof CameraRecorder>>();
const searchButton = ref<HTMLButtonElement>();
const playAllButton = ref<HTMLButtonElement>();
let manualNumber = 0;
let revision = 0;

// Keep only proven logins and previously remembered streams (even if briefly offline).
function persist(update?: { camera: CameraStream; login: Login }) {
  const saved = streams.value.filter(camera => remembered.has(camera.address)).map(({name, address}) => ({
    name, address, ...(address === update?.camera.address ? update.login : {}),
  }));
  const snapshot = saved.length ? {...cameraView(view.value, saved), streams:saved} : null;
  void savePlayback(props.localIp, snapshot).then(() => {
    memoryError.value = "";
    // A manual feed that disconnects in standby can now use the native vault.
    if (update) update.camera.resume = true;
  }).catch(() => {
    memoryError.value = snapshot
      ? "未能安全保存本次播放，请检查本机凭据库和网络。"
      : "未能清除播放记忆，请重试。";
  });
}
function confirmed(index: number, login: Login) {
  const camera = streams.value[index];
  if (!camera) return;
  remembered.add(camera.address);
  persist({camera, login});
}
function changeView(next: CameraView) {
  view.value = cameraView(next, streams.value);
  if (remembered.size) persist();
}
async function activate(launch?: AbortSignal, returning?: Set<string>) {
  // The user may already be editing a camera while the camera tab
  // waits for the current interface. Never replace that new interaction.
  if (document.hidden || searching.value || launch?.aborted || (returning && entered) || (!launch && editing.value)) return;
  if (loading) {
    // The foreground visibility callback can race an authenticated wake request.
    if (!launch) return;
    cancelRestore();
  }
  if (streams.value.length) {
    wall.value?.restore(launch, true);
    return;
  }
  entered = true;
  loading = true;
  const request = ++revision;
  const cancelled = () => request !== revision || document.hidden || launch?.aborted;
  try {
    // A TV or phone can wake before it has a LAN address. No preview
    // exists yet to handle that delay. Only retry the missing adapter.
    let saved;
    for (let attempt = 0; !cancelled(); attempt++) {
      try {
        saved = await loadPlayback(props.localIp);
        break;
      } catch (reason) {
        if (reasonFor(reason) !== "cameraInterface" || attempt === 3) throw reason;
        await new Promise(resolve => setTimeout(resolve, 1000 * 2 ** attempt));
      }
    }
    if (cancelled()) return;
    memoryError.value = "";
    // A slow or failed vault update must not revive a previously stopped
    // channel or a different group when returning from another tab.
    const restored = returning ? saved?.streams.filter(item => returning.has(item.address)) : saved?.streams;
    if (!saved || !restored?.length) {
      if (launch) error.value = "当前网络没有可恢复的摄像头，请先选择摄像头并播放。";
      return;
    }
    view.value = cameraView(saved, restored);
    play(restored, true, launch);
  } catch (reason) {
    if (cancelled()) return;
    if (reasonFor(reason) === "cameraInterface") {
      memoryError.value = "本机局域网还未就绪，请联网后重新进入摄像头页。";
      return "offline";
    }
    memoryError.value = "无法读取上次播放，可手动连接摄像头。";
  } finally {
    if (request === revision) {
      loading = false;
      if (launch && !launch.aborted && !document.hidden && !streams.value.length) {
        searchButton.value?.focus();
        searchButton.value?.scrollIntoView?.({block:"center"});
      }
    }
  }
}
defineExpose({ activate, cancelRestore, watched: () => new Set(remembered) });
function manual() {
  entered = true;
  cancelRestore();
}
function cancelRestore() {
  if (loading) {
    ++revision;
    loading = false;
  }
}
function clearAccount() {
  username.value = password.value = error.value = "";
}
function choose(target: string) {
  clearAccount();
  address.value = target;
}
async function search() {
  if (searching.value) return;
  manual();
  const request = ++revision;
  const restoreFocus = document.activeElement === searchButton.value;
  searching.value = true;
  choose("");
  try {
    const results = await invoke<Camera[]>("camera_discover", {localIp: searchIp.value || null});
    if (request !== revision) return;
    // Discovery identifies one device per source IPv4. Keep one missed round
    // as a manual choice only, including when a camera is slow to rejoin Wi-Fi.
    const responded = new Set(results.map(item => new URL(item.address).hostname));
    missed.value = devices.value?.filter(item => !responded.has(new URL(item.address).hostname)) ?? [];
    devices.value = results;
  } catch (reason) {
    if (request !== revision) return;
    devices.value = undefined;
    missed.value = [];
    error.value = typeof reason === "string" ? reason : "搜索失败，请检查局域网权限。";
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
    if (wall.value) wall.value.focusCamera(index);
    else searchButton.value?.focus();
  });
}

function play(targets: Camera[], resume = false, launch?: AbortSignal) {
  if (searching.value || !targets.length) return;
  if (typeof VideoDecoder === "undefined") {
    error.value = "当前系统 WebView 不支持 WebCodecs，无法播放摄像头视频。";
    return;
  }
  if (!resume) manual();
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
    if (resume) {
      remembered.add(camera.address);
      const number = /^手动摄像头 (\d+)$/.exec(camera.name);
      if (number) manualNumber = Math.max(manualNumber, Number(number[1]));
    }
    const account = resume ? {resume:true}
      : camera.address === selected ? {username:username.value, password:password.value} : {};
    const localIp = !resume && discovered.value.has(camera.address) ? searchIp.value : undefined;
    streams.value.push({ name:camera.name, address:camera.address, host, localIp, ...account });
  }
  clearAccount();
  adding.value = false;
  if (resume) void nextTick(() => {
    if (!launch?.aborted && wall.value && !wall.value.restore(launch)) wall.value.focusCamera(first);
  });
  else focusCamera(first);
}
function playAll() {
  if (searching.value || !remaining.value.length) return;
  const grid = mobileGrid.value;
  play(remaining.value);
  if (grid) void nextTick(() => wall.value?.openGrid());
}
function playOne() {
  const target = address.value.trim();
  if (!target || searching.value) return;
  const device = discovered.value.get(target);
  const index = streams.value.findIndex(camera => camera.address === target);
  if (index >= 0) {
    if (!reconnecting.value) return;
    // Only an explicit single-camera submission may replace a failed feed.
    // A fresh instance drops the previous login and cancels its retry timer.
    // Keep its slot and vault entry intact until the first decoded frame.
    manual();
    streams.value[index] = {
      ...streams.value[index], key:Symbol(), localIp:device ? searchIp.value : undefined, resume:false,
      username:username.value, password:password.value,
    };
    clearAccount();
    adding.value = false;
    focusCamera(index);
    return;
  }
  play([device ?? {name:"手动摄像头 " + ++manualNumber, address:target}]);
}
function stop(index: number) {
  const [removed] = streams.value.splice(index, 1);
  view.value = cameraView(view.value, streams.value);
  if (remembered.delete(removed.address)) persist();
  if (!streams.value.length) {
    adding.value = false;
    view.value = listView();
  }
  focusCamera(index);
}
function release() {
  ++revision;
  loading = false;
  remembered.clear();
  view.value = listView();
  searching.value = adding.value = false;
  // Each keyed preview owns its decoder and closes even a late session on unmount.
  streams.value = [];
  clearAccount();
}
function stopAll() {
  const forget = remembered.size > 0;
  release();
  if (forget) persist();
  focusCamera(0);
}
function toggleAdd() {
  adding.value = !adding.value;
  choose("");
  if (adding.value) void nextTick(() => searchButton.value?.focus());
}
function clearSearch() {
  devices.value = undefined;
  missed.value = [];
  address.value = "";
}
function visibility() {
  if (document.hidden) {
    resumeOnShow = !!streams.value.length || loading;
    release();
    clearSearch();
  } else if (resumeOnShow) {
    resumeOnShow = false;
    void activate();
  }
}
watch([searchIp, () => props.localIp], ([ip, selected], [previousIp, previousSelection]) => {
  // routedStreams handles selection changes on the same interface in place.
  if (ip === previousIp) return;
  // Initial interface enumeration may finish after the user starts typing.
  if (!previousIp && editing.value && !devices.value && !searching.value) return;
  if (selected || previousSelection) {
    resumeOnShow = entered = false;
    release();
  } else if (searching.value) {
    ++revision;
    searching.value = false;
  }
  clearSearch();
  clearAccount();
});
onMounted(() => {
  document.addEventListener("visibilitychange", visibility);
  if (!props.passive) void activate();
});
onBeforeUnmount(() => {
  document.removeEventListener("visibilitychange", visibility);
  release();
});
</script>

<template>
  <CameraRecorder v-if="cloud" ref="recorder" :streams="wall?.recordable ?? []" />
  <template v-if="streams.length">
    <CameraWall ref="wall" :android="android" :streams="routedStreams" :view="view" @started="streams[$event].password = ''"
      :recording="recorder?.active" @record="recorder?.reveal()" @stop-recording="recorder?.stop()"
      @playing="confirmed" @change="changeView" @stop="stop" @stop-all="stopAll" />
    <div class="actions">
      <button type="button" :disabled="searching" :aria-expanded="adding" @click="toggleAdd">
        <Plus :size="16" aria-hidden="true" />{{ adding ? "取消添加" : "添加摄像头" }}
      </button>
      <button v-if="!adding && !searching && remaining.length" type="button" @click="playAll">
        <Grid2X2 :size="16" aria-hidden="true" />{{ mobileGrid ? "全部播放 · 宫格" : "全部播放" }}
      </button>
    </div>
  </template>
  <div v-if="!streams.length || adding" class="camera">
    <div class="actions">
      <button ref="searchButton" type="button" :disabled="searching" @pointerdown="manual" @focus="!passive && !entered && activate()" @click="search">
        <Search :size="16" aria-hidden="true" />{{ searching ? "正在搜索…" : "搜索摄像头" }}
      </button>
      <button v-if="!searching && devices && (devices.length > 1 || mobileGrid) && remaining.length" ref="playAllButton" type="button" class="primary"
        @click="playAll">
        <Grid2X2 :size="16" aria-hidden="true" />{{ mobileGrid ? "全部播放 · 宫格" : "全部播放" }}
      </button>
      <small role="status" v-if="searching">正在等待摄像头回复…</small>
      <small role="status" v-else-if="devices">找到 {{ devices.length }} 台摄像头</small>
      <small v-else>搜索同一网段开启 ONVIF 的设备</small>
    </div>
    <small v-if="!searching && devices && !devices.length">请确认摄像头已开启 ONVIF。跨网段时，可手动输入能直连的内网地址。</small>
    <div v-if="devices && (devices.length || missed.length)" class="devices" :aria-busy="searching">
      <button v-for="(item, index) in [...devices, ...missed]" :key="item.address" type="button"
        :disabled="searching || (playing.has(item.address) && !wall?.failedAddresses.has(item.address))"
        :aria-pressed="address === item.address" @click="choose(item.address)">
        <Cctv :size="20" aria-hidden="true" />
        <span>{{ item.name }}<small>{{ item.address.split('/')[2] }}</small>
          <small v-if="index >= devices.length">本次未响应</small>
          <small v-if="wall?.failedAddresses.has(item.address)">可重新连接</small>
        </span>
      </button>
    </div>
    <small v-if="!searching && missed.length">上次找到但本次未响应的摄像头可单独尝试播放，不会加入全部播放。</small>
    <form autocomplete="off" @input="manual" @submit.prevent="playOne">
      <label>ONVIF 服务地址或 RTSP 视频流
        <input v-model="address" maxlength="2048" required type="url" spellcheck="false" autocapitalize="off"
          placeholder="rtsp://192.168.1.20:554/stream" @input="clearAccount" />
      </label>
      <CameraAccount v-model:username="username" v-model:password="password" />
      <small v-if="reconnecting">仅重新连接该画面。留空将尝试匿名播放，看到画面后才会更新保存的登录信息。</small>
      <small v-else-if="devices && devices.length > 1 && remaining.length">账号和密码仅用于所选地址。全部播放后，可为需要登录的摄像头分别填写并重试。</small>
      <div class="actions">
        <button type="submit" class="primary" :disabled="searching || !address.trim() || (playing.has(address.trim()) && !reconnecting)">
          <Play :size="16" aria-hidden="true" />{{ reconnecting ? "重新连接" : "播放" }}
        </button>
        <small>请核对设备 IP，仅在可信网络查看已获授权的画面。RTSP 视频未加密。</small>
      </div>
    </form>
  </div>
  <small>本机安全保存上次播放的摄像头、登录信息和布局。下次进入时自动播放，停止播放会删除对应记忆。</small>
  <div v-if="memoryError" class="actions">
    <p role="alert" class="error">{{ memoryError }}</p>
    <button v-if="!streams.length" type="button" @click="manual(); persist()">清除播放记忆</button>
  </div>
  <p v-if="error" role="alert" class="error">{{ error }}</p>
</template>

<style scoped>
.camera, form, label, .devices { display: grid; min-width: 0; gap: 12px; }
.devices { grid-template-columns: repeat(auto-fit,minmax(min(100%, 200px),1fr)); }
label { gap: 6px; }
.actions { display: flex; align-items: center; flex-wrap: wrap; gap: 10px; }
.actions small { flex: 1 1 180px; }
.devices button { justify-content: flex-start; gap: 10px; text-align: left; overflow-wrap: anywhere; }
.devices svg { flex: none; }
.devices small { display: block; font-weight: 400; color: inherit; }
</style>
