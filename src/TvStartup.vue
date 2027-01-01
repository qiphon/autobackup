<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import { Play, Tv } from "@lucide/vue";
import { invoke } from "./diagnostics";
import { updateTvSettings, type TvSettings } from "./tvSettings";

const props = defineProps<{android?: boolean}>();
const emit = defineEmits<{ change: [state: TvSettings]; live: []; camera: [] }>();
const state = ref<TvSettings>();
const camera = computed(() => state.value?.startPage === "camera");
const recoveryName = computed(() => camera.value ? "摄像头" : "央视频");
const liveConnected = computed(() => {
  const tv = state.value;
  return tv?.liveRecovery && tv.liveAccess && tv.accessibilityOn && tv.liveBound;
});
const available = ref(false);
const busy = ref(false);
const warning = ref("");
const homeButton = ref<HTMLButtonElement>();
const refreshButton = ref<HTMLButtonElement>();
let refreshPending = false;
const modes = [
  { value: "auto", text: "自动识别", action: "modeAuto" },
  { value: "on", text: "启用", action: "modeOn" },
  { value: "off", text: "关闭", action: "modeOff" }
];
const pages = [
  { value: "app", text: "主应用", action: "startApp" },
  { value: "yangshipin", text: "央视频直播", action: "startYangshipin" },
  { value: "browser", text: "浏览器首页", action: "startBrowser" },
  { value: "camera", text: "局域网摄像头", action: "startCamera" }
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
    if ((result.selected || result.homeMismatch) &&
        (action === "modeOff" || (action === "modeAuto" && result.mode !== "auto"))) {
      warning.value = "请先在系统设置中切换默认桌面，再关闭电视模式。";
    } else if (result.unsupported && action === "liveSettings") {
      warning.value = "请从「电视系统设置 → 无障碍」找到「AutoBackup 电视直播恢复」。";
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
    <p v-if="warning" role="alert" class="problem">{{ warning }}</p>
    <p v-if="!state.tv">遥控器无法移动焦点时，可手动启用电视模式。</p>
    <template v-else>
      <p v-if="state.device">{{ state.device }}</p>
      <h3>电视启动页</h3>
      <div role="group" aria-label="电视启动页">
        <button v-for="option in pages" :key="option.value" type="button"
          :aria-pressed="(state.startPage ?? 'app') === option.value" :aria-disabled="busy"
          @click="update(option.action)">{{ option.text }}</button>
      </div>
      <div v-if="camera">
        <button type="button" @click="emit('camera')"><Play :size="18" aria-hidden="true" />打开摄像头</button>
        <small>选择此页会开启开机广播和待机恢复，可分别关闭。开机或唤醒时，电视会全屏恢复上次播放的摄像头、布局和主画面。首次使用请先选择摄像头并播放。</small>
      </div>
      <div v-else>
        <button type="button" @click="emit('live')"><Play :size="18" aria-hidden="true" />打开央视频</button>
        <small>启动页在下次启动应用时生效。</small>
      </div>
      <template v-if="state.liveRecovery != null">
        <h3>{{ recoveryName }}自动恢复</h3>
        <p id="tv-live-help">
          <template v-if="camera">开启后保留摄像头启动页，同时打开开机广播和待机恢复。即使待机前在使用其他应用，唤醒后也会尝试全屏播放摄像头。请注意画面隐私。</template>
          <template v-else>开启后将启动页设为央视频直播，同时打开开机广播和待机恢复。即使待机前在使用其他应用，唤醒后也会尝试播放央视频。</template>
        </p>
        <small>需要单独授权「AutoBackup 电视直播恢复」。此服务不读取屏幕内容、不接管按键，也不授予远程控制权限。</small>
        <button type="button" role="switch" :aria-label="recoveryName + '增强恢复'" aria-describedby="tv-live-help"
          :aria-checked="state.liveRecovery" :aria-disabled="busy"
          @click="update(state.liveRecovery ? 'liveOff' : 'liveOn')">
          {{ recoveryName }}增强恢复
          <span aria-hidden="true">{{ !state.liveRecovery ? "已关闭" : liveConnected ? "已连接" : "待设置" }}</span>
        </button>
        <template v-if="state.liveRecovery || state.liveAccess">
          <p aria-live="polite">
            <template v-if="!state.liveRecovery">增强恢复已关闭。系统仍保留登记，可在无障碍设置中撤销授权。</template>
            <template v-else-if="!state.liveAccess">请在无障碍设置中开启「AutoBackup 电视直播恢复」。</template>
            <template v-else-if="!state.accessibilityOn">无障碍总开关已关闭，请在系统中开启。</template>
            <template v-else-if="!liveConnected">服务已登记，正在等待系统连接。稍后请重新检查。</template>
            <template v-else>直播恢复服务已连接。{{ !state.boot && !state.wake ? "开机广播和待机恢复均已关闭，请按需开启。" : "应用被系统回收后，需系统重新连接服务才能恢复。" }}</template>
          </p>
          <div>
            <button type="button" :class="{primary: state.liveRecovery && !liveConnected}" :aria-disabled="busy"
              @click="update('liveSettings')">打开无障碍设置</button>
            <button type="button" :aria-disabled="busy" @click="update('status')">重新检查</button>
          </div>
        </template>
        <small>切换到主应用、浏览器首页或关闭电视模式会停用增强恢复。单独关闭后保留启动页、开机广播和待机恢复设置。</small>
      </template>
      <h3>开机自启</h3>
      <p role="status" :class="{ problem: state.homeMismatch }">
        <template v-if="state.homeMismatch">默认桌面未生效。系统已授权，请重新选择 AutoBackup 并按主页键验证。关闭桌面入口或电视模式前，请先切换回系统桌面。</template>
        <template v-else-if="state.selected">当前默认桌面为 AutoBackup。请按主页键验证，关闭开机广播不影响默认桌面。</template>
        <template v-else>
          {{ state.boot ? "已登记开机广播，系统可能限制后台启动。" : "开机自启已关闭。" }}
          {{ state.home ? "请在系统中选择 AutoBackup 作为默认桌面。" : "建议设为默认桌面，再按主页键验证。" }}
        </template>
      </p>
      <div>
        <button ref="homeButton" type="button" :class="{primary: !state.selected}" :aria-disabled="busy"
          @click="update(state.selected ? 'remove' : 'choose')">{{ state.selected || state.homeMismatch ? "切换默认桌面" : "设为默认桌面" }}</button>
        <button v-if="state.home && !state.selected && !state.homeMismatch" type="button" :aria-disabled="busy"
          @click="homeButton?.focus(); update('remove')">关闭桌面入口</button>
      </div>
      <button type="button" role="switch" :aria-checked="state.boot" :aria-disabled="busy"
        @click="update(state.boot ? 'bootOff' : 'bootOn')">
        开机广播 <span aria-hidden="true">{{ state.boot ? "已开启" : "已关闭" }}</span>
      </button>
      <small>首次启用电视模式时默认开启开机广播。若开机后未启动，请在应用设置或电视系统设置中允许 AutoBackup 自启动。</small>
      <template v-if="state.delay != null">
        <div role="group" aria-label="开机延迟">
          <span>开机延迟</span>
          <button v-for="seconds in [0, 3, 5]" :key="seconds" type="button"
            :aria-pressed="state.delay === seconds" :aria-disabled="busy"
            @click="update('delay' + seconds)">{{ seconds ? seconds + " 秒" : "不延迟" }}</button>
        </div>
        <small>收到开机广播后延迟打开应用。设为默认桌面后，系统直接打开应用，仅延迟打开启动页。网络未就绪时会短暂等待。</small>
      </template>
      <template v-if="state.wake != null">
        <button type="button" role="switch" :aria-checked="state.wake" :aria-disabled="busy"
          @click="update(state.wake ? 'wakeOff' : 'wakeOn')">
          待机唤醒时恢复 <span aria-hidden="true">{{ state.wake ? "已开启" : "已关闭" }}</span>
        </button>
        <small v-if="liveConnected">开启后，电视唤醒时会尝试播放{{ recoveryName }}。强行停止应用或系统限制后台启动时可能无法恢复。</small>
        <small v-else-if="camera">待机前正在使用 AutoBackup，且应用仍在运行时，唤醒后会尝试全屏恢复摄像头。系统可能限制后台启动。</small>
        <small v-else>待机前正在使用 AutoBackup，且应用仍在运行时，唤醒后会尝试恢复原画面和央视频直播。系统可能限制后台启动。</small>
      </template>
      <div>
        <button type="button" :aria-disabled="busy" @click="update('appSettings')">应用设置</button>
        <button type="button" :aria-disabled="busy" @click="update('settings')">电视系统设置</button>
      </div>
      <template v-if="state.events">
        <h3>启动诊断</h3>
        <ul class="checks">
          <li v-if="state.bootPermission != null" :class="{ issue: !state.bootPermission }">
            {{ state.bootPermission ? "已获开机广播权限" : "缺少开机广播权限" }}
          </li>
          <li v-if="state.backgroundRestricted != null" :class="{ issue: state.backgroundRestricted }">
            {{ state.backgroundRestricted ? "后台运行受限" : "未检测到后台限制" }}
          </li>
          <li v-if="state.network != null" :class="{ issue: !state.network }">
            {{ state.network ? "网络已连接" : "网络未连接" }}
          </li>
        </ul>
        <small v-if="state.xiaomi">小米和 Redmi 电视可能限制第三方桌面。请分别测试系统重启和遥控器待机唤醒，再刷新诊断查看记录。</small>
        <div>
          <button ref="refreshButton" type="button" :aria-disabled="busy" @click="update('status')">刷新诊断</button>
          <button v-if="state.events.length" type="button" :aria-disabled="busy"
            @click="refreshButton?.focus(); update('clearEvents')">清空记录</button>
        </div>
        <ul v-if="state.events.length" class="events" tabindex="0" data-tv-scroll aria-label="启动记录">
          <li v-for="(event, index) in state.events" :key="index">{{ event }}</li>
        </ul>
        <p v-else>暂无启动记录</p>
      </template>
    </template>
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
.checks { display: flex; gap: .6rem 1.2rem; flex-wrap: wrap; }
.events { max-height: 32vh; overflow: auto; padding: 12px; line-height: 1.7; font-variant-numeric: tabular-nums;
  background: var(--muted); border-radius: var(--radius); }
.events li + li { border-top: 1px solid var(--border); }
.checks .issue { color: var(--destructive); }
.startup [role=alert] { position: sticky; top: 12px; }
.startup [role=alert] ~ :focus, .startup [role=alert] ~ div :focus { scroll-margin-top: 7rem; }
:global(.tv .startup button) { min-height: 50px; }
</style>
