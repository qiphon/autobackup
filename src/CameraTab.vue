<script setup lang="ts">
import { Cctv, Cloud, Network } from "@lucide/vue";
import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import Camera360 from "./Camera360.vue";
import FeaturePanel from "./FeaturePanel.vue";
import LanCamera from "./LanCamera.vue";
import { cameraTabKey, type CameraNetwork } from "./cameraMemory";
import { invoke } from "./diagnostics";

const props = defineProps<{ android?: boolean; launch?: AbortSignal }>();
const tab = inject(cameraTabKey, {});
const source = ref<"lan" | "360">(props.launch ? "lan" : tab.source ?? "lan");
const camera = ref<InstanceType<typeof LanCamera>>();
const network = shallowRef<CameraNetwork>();
const selected = ref(tab.selection ?? tab.lanSelection ?? "");
// The sharing listener may be on a different LAN. Let native code
// choose the camera route when multiple interfaces are available.
const bound = computed(() => {
  const current = network.value;
  if (!current || current.network_changed || (current.interfaces?.length ?? 0) > 1) return;
  const ip = current.address?.split(":")[0];
  if (!current.interfaces || current.interfaces.some(item => item.ip === ip)) return ip;
});
let interval: ReturnType<typeof setInterval>;
let revision = 0;
let pending = false;

async function refresh(force = false) {
  const current = revision;
  pending = true;
  try {
    // A desktop sharing session already polls the adapters. On entry and TV
    // wake ask for a fresh binding, since DHCP may have changed in standby.
    const snapshot = !force && tab.liveNetwork ? tab.liveNetwork : await invoke<CameraNetwork>("lan_sharing_status");
    if (current !== revision) return;
    const {interfaces, address, network_changed} = snapshot;
    network.value = {interfaces, address, network_changed};
    if (selected.value && !interfaces?.some(item => item.ip === selected.value)) {
      selected.value = "";
      tab.selection = undefined;
    }
  } catch {
    // Native playback can resolve the default interface when sharing is unavailable.
    if (force && current === revision) network.value = undefined;
  } finally {
    if (current === revision) pending = false;
  }
}

async function enter(launch?: AbortSignal) {
  const current = ++revision;
  const selection = selected.value;
  await refresh(true);
  await nextTick();
  if (current !== revision || launch?.aborted) return;
  const previous = launch ? undefined : tab.watched;
  if (previous === null) return;
  if ((!launch && selection !== selected.value) ||
      (previous && (previous.selection !== selected.value || network.value?.network_changed))) {
    tab.watched = null;
    return;
  }
  const result = await camera.value?.activate(launch, previous?.addresses);
  // A failed adapter lookup did not consume the pending return group.
  if (current === revision) tab.watched = result === "offline" ? previous : null;
}

function leave() {
  ++revision;
  pending = false;
  const watched = camera.value?.watched();
  // Preserve a pending return during a rapid second tab switch. Never cache
  // form credentials or resume a recording automatically.
  if (watched?.size) tab.watched = { addresses: watched, selection: selected.value };
}

const cloud = ref<InstanceType<typeof Camera360>>();
function finish() { return cloud.value?.finish(); }
defineExpose({finish});
async function changeSource(next: "lan" | "360", launch?: AbortSignal) {
  if (next === source.value && !launch) return;
  const ending = finish();
  if (ending) await ending;
  if (launch?.aborted) return;
  if (next === "360") leave();
  source.value = tab.source = next;
  if (next === "lan") void enter(launch);
}

watch(() => props.launch, signal => {
  if (signal) changeSource("lan", signal);
});
onMounted(() => {
  tab.source = source.value;
  if (source.value === "lan") void enter(props.launch);
  interval = setInterval(() => {
    if (source.value === "lan" && !pending && !document.hidden) void refresh();
  }, 1800);
});
onBeforeUnmount(() => {
  clearInterval(interval);
  leave();
});
</script>

<template>
  <FeaturePanel name="lan-camera" label="摄像头" :icon="Cctv" pinned>
    <div class="sources" role="group" aria-label="摄像头来源">
      <button type="button" :aria-pressed="source === 'lan'" @click="changeSource('lan')">
        <Network :size="17" aria-hidden="true" />局域网
      </button>
      <button type="button" :aria-pressed="source === '360'" @click="changeSource('360')">
        <Cloud :size="17" aria-hidden="true" />360 摄像机
      </button>
    </div>
    <Camera360 ref="cloud" v-if="source === '360'" />
    <template v-else>
      <label v-if="network?.interfaces && network.interfaces.length > 1" for="camera-interface">
        本机网络
        <select id="camera-interface" v-model="selected" @change="tab.selection = selected">
          <option value="">自动选择 · 搜索使用 {{ network.interfaces[0].ip }}</option>
          <option v-for="item in network.interfaces" :key="item.ip" :value="item.ip">{{ item.name }} · {{ item.ip }}</option>
        </select>
      </label>
      <LanCamera ref="camera" passive :android="android" :local-ip="selected || bound"
        :default-ip="network?.interfaces?.[0]?.ip" />
    </template>
  </FeaturePanel>
</template>

<style scoped>
.sources { display: flex; flex-wrap: wrap; gap: 8px; }
label { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
@media (max-width: 520px) {
  .sources button { flex: 1 1 auto; padding-inline: 6px; }
  select { width: 100%; }
}
</style>
