<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import { Play, Tv } from "@lucide/vue";
import { invoke } from "./diagnostics";
import { updateTvSettings, type TvSettings } from "./tvSettings";

const props = defineProps<{android?: boolean}>();
const emit = defineEmits<{ change: [state: TvSettings]; live: [] }>();
const state = ref<TvSettings>();
const available = ref(false);
const busy = ref(false);
const warning = ref("");
const homeButton = ref<HTMLButtonElement>();
let refreshPending = false;
const modes = [
  { value: "auto", text: "自动识别", action: "modeAuto" },
  { value: "on", text: "启用", action: "modeOn" },
  { value: "off", text: "关闭", action: "modeOff" }
];
const pages = [
  { value: "app", text: "主应用", action: "startApp" },
  { value: "yangshipin", text: "央视频直播", action: "startYangshipin" },
  { value: "browser", text: "浏览器首页", action: "startBrowser" }
];

async function update(action: string) {
  if (busy.value) {
    if (action === "status") refreshPending = true;
    return;
  }
  busy.value = true;
  try {
    const result = await updateTvSettings(action);
    const previous = state.value;
    state.value = result;
    if (result.selected && (action === "modeOff" || (action === "modeAuto" && result.mode !== "auto"))) {
      warning.value = "请先在系统设置中切换默认桌面，再关闭电视模式。";
    } else if (result.unsupported && action === "appSettings") {
      warning.value = "系统未提供应用设置入口。请在「电视系统设置」中查找自启动权限。";
    } else if (result.unsupported && action === "settings") {
      warning.value = "无法打开电视系统设置，请用遥控器进入系统设置。";
    } else {
      warning.value = result.unsupported ? "系统未提供此入口，请从电视系统设置中查找默认桌面。" : "";
    }
    if (previous && (previous.mode !== result.mode || previous.tv !== result.tv ||
        previous.startPage !== result.startPage)) emit("change", result);
  } catch {
    warning.value = "无法读取或修改电视设置，请重试。";
  } finally {
    busy.value = false;
    if (refreshPending) {
      refreshPending = false;
      refresh();
    }
  }
}

function refresh() {
  if (available.value && !document.hidden) void update("status");
}
onMounted(async () => {
  // Some boxes identify as phones. Keep the manual switch reachable on Android.
  if (!props.android && !/Android/i.test(navigator.userAgent) &&
      !await invoke<boolean>("television_mode").catch(() => false)) return;
  available.value = true;
  refresh();
});
window.addEventListener("focus", refresh);
document.addEventListener("visibilitychange", refresh);
onUnmounted(() => {
  window.removeEventListener("focus", refresh);
  document.removeEventListener("visibilitychange", refresh);
});
</script>

<template>
  <section v-if="state" class="card startup" aria-labelledby="tv-title">
    <h2 id="tv-title"><Tv :size="21" aria-hidden="true" />电视模式</h2>
    <div role="group" aria-label="电视模式">
      <button v-for="option in modes" :key="option.value" type="button"
        :aria-pressed="(state.mode ?? 'auto') === option.value" :aria-disabled="busy"
        @click="update(option.action)">{{ option.text }}</button>
    </div>
    <p v-if="!state.tv">遥控器无法移动焦点时，可手动启用电视模式。</p>
    <template v-else>
      <h3>电视启动页</h3>
      <div role="group" aria-label="电视启动页">
        <button v-for="option in pages" :key="option.value" type="button"
          :aria-pressed="(state.startPage ?? 'app') === option.value" :aria-disabled="busy"
          @click="update(option.action)">{{ option.text }}</button>
      </div>
      <div>
        <button type="button" @click="emit('live')"><Play :size="18" aria-hidden="true" />打开央视频</button>
        <small>启动页在下次启动应用时生效。</small>
      </div>
      <h3>开机自启</h3>
      <p role="status">
        <template v-if="state.selected">当前默认桌面为 AutoBackup。开机或按主页键即可进入，关闭开机广播也不影响。</template>
        <template v-else>
          {{ state.boot ? "已登记开机广播，系统可能限制后台启动。" : "开机自启已关闭。" }}
          {{ state.home ? "请在系统中选择 AutoBackup 作为默认桌面。" : "建议设为默认桌面，开机或按主页键即可进入 AutoBackup。" }}
        </template>
      </p>
      <div>
        <button ref="homeButton" type="button" :class="{primary: !state.selected}" :aria-disabled="busy"
          @click="update(state.selected ? 'remove' : 'choose')">{{ state.selected ? "切换默认桌面" : "设为默认桌面" }}</button>
        <button v-if="state.home && !state.selected" type="button" :aria-disabled="busy"
          @click="homeButton?.focus(); update('remove')">关闭桌面入口</button>
      </div>
      <button type="button" role="switch" :aria-checked="state.boot" :aria-disabled="busy"
        @click="update(state.boot ? 'bootOff' : 'bootOn')">
        开机广播 <span aria-hidden="true">{{ state.boot ? "已开启" : "已关闭" }}</span>
      </button>
      <small>首次启用电视模式时默认开启开机广播。若开机后未启动，请在应用设置或电视系统设置中允许 AutoBackup 自启动。</small>
      <div>
        <button type="button" :aria-disabled="busy" @click="update('appSettings')">应用设置</button>
        <button type="button" :aria-disabled="busy" @click="update('settings')">电视系统设置</button>
      </div>
    </template>
    <p v-if="warning" role="alert">{{ warning }}</p>
  </section>
  <section v-else-if="available && warning" class="card startup">
    <p role="alert">{{ warning }}</p>
    <button type="button" @click="refresh">重试读取电视启动设置</button>
  </section>
</template>

<style scoped>
.startup { display: grid; gap: 12px; }
.startup h2, .startup div { display: flex; align-items: center; flex-wrap: wrap; gap: 10px; }
.startup h3 { padding-top: 14px; border-top: 1px solid var(--border); }
.startup button[role=switch] { display: flex; justify-content: space-between; }
.startup button[aria-checked=true] { background: var(--primary); color: var(--primary-foreground); }
.startup small { color: var(--muted-foreground); line-height: 1.6; }
.startup [role=alert] { color: var(--destructive); }
:global(.tv .startup button) { min-height: 50px; }
</style>
