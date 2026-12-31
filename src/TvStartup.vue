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
      <h3>电视启动</h3>
      <p role="status">{{ state.selected ? "当前默认桌面为 AutoBackup，开机或按主页键即可进入。" :
        state.home ? "已启用桌面入口，请在系统中选择 AutoBackup 作为默认桌面。" :
        "设为默认桌面后，开机或按主页键即可进入 AutoBackup。" }}</p>
      <div>
        <button v-if="!state.selected" type="button" :aria-disabled="busy" @click="update('choose')">设为默认桌面</button>
        <button v-if="state.home" type="button" :aria-disabled="busy" @click="update('remove')">{{ state.selected ? "切换默认桌面" : "关闭桌面入口" }}</button>
        <button type="button" :aria-disabled="busy" @click="update('settings')">电视系统设置</button>
      </div>
      <button type="button" role="switch" :aria-checked="state.boot" :aria-disabled="busy"
        @click="update(state.boot ? 'bootOff' : 'bootOn')">
        开机自启 <span>{{ state.boot ? "已开启" : "已关闭" }}</span>
      </button>
      <small>部分电视会限制后台启动。已设为默认桌面时不会重复启动。关闭电视模式会同时关闭开机自启和桌面入口。</small>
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
