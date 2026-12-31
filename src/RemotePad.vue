<script setup lang="ts">
import { ShieldAlert } from "@lucide/vue";
import { computed, onMounted, onUnmounted, ref } from "vue";
import { invoke } from "./diagnostics";
import InputControl from "./InputControl.vue";

const props = defineProps<{ peer: { name: string; link: string }; platform: string }>();
const link = props.peer.link;
const scopes = { all: "键盘和鼠标", mouse: "仅鼠标", keyboard: "仅键盘", mouseSwipes: "鼠标和三指、四指手势" };
const scope = ref<keyof typeof scopes>("all");
const receiving = ref(false);
const controlling = ref(false);
const pending = ref(false);
const error = ref("");
const status = computed(() => pending.value ? "正在更新触控板授权" :
  receiving.value ? "已授权远程触控板" : controlling.value ? "正在使用远程触控板" : "");
defineExpose({ status });
let grantRequest = 0;
let heartbeat: ReturnType<typeof setTimeout> | undefined;

function showError(reason: unknown) {
  error.value = typeof reason === "string" ? reason : "暂时无法操作，请检查系统权限。";
}

async function revoke() {
  clearTimeout(heartbeat);
  receiving.value = false;
  pending.value = true;
  try { await invoke("input_revoke", { link }); }
  catch { error.value = "无法确认授权已撤销，请关闭共享。"; }
  finally { pending.value = false; }
}

async function check() {
  try {
    const active = await invoke<boolean>("input_status", { link });
    if (!receiving.value) return;
    if (active) heartbeat = setTimeout(check, 1000);
    else {
      receiving.value = false;
      error.value = "键鼠授权已结束。";
    }
  } catch (reason) {
    if (receiving.value) {
      showError(reason);
      await revoke();
    }
  }
}

async function allow() {
  const request = ++grantRequest;
  error.value = "";
  pending.value = true;
  try {
    await invoke("input_allow", scope.value === "all" ? { link } : { link, scope: scope.value });
    if (request !== grantRequest) return await revoke();
    receiving.value = true;
    heartbeat = setTimeout(check, 1000);
  } catch (reason) { showError(reason); }
  finally { pending.value = false; }
}

function stop(message = "") {
  controlling.value = false;
  error.value = message;
}

function escape(event: KeyboardEvent) {
  if (event.key !== "Escape" || !status.value) return;
  event.preventDefault();
  onExit();
}

function onExit() {
  // A pending grant may complete after Escape, disconnect or a peer change.
  grantRequest++;
  if (receiving.value) void revoke();
  stop();
}

onMounted(() => {
  window.addEventListener("keydown", escape);
  window.addEventListener("autobackup-exit", onExit);
});
onUnmounted(() => {
  window.removeEventListener("keydown", escape);
  window.removeEventListener("autobackup-exit", onExit);
  onExit();
});
</script>

<template>
  <div class="input-panel" role="group" aria-label="触控板遥控">
    <div v-if="receiving" class="error" role="status">
      <ShieldAlert :size="18" aria-hidden="true" />
      <strong>已允许 {{ peer.name }} 控制本机 · {{ scopes[scope] }} · 按 Esc 停止</strong>
      <button type="button" @click="revoke">停止授权</button>
    </div>
    <InputControl v-else-if="controlling" :peer="peer" @stop="stop" />
    <template v-else>
      <small>遥控 {{ peer.name }} 前，请对方在「远程触控板」中授权。只向可信设备开放，离开互传页面后授权结束。</small>
      <div class="controls">
        <button type="button" :disabled="pending" @click="error = ''; controlling = true">控制对方</button>
      </div>
      <div v-if="platform && platform !== 'ios'" class="controls">
        <label>本机授权
          <select v-model="scope" aria-label="允许控制的输入设备" :disabled="pending">
            <template v-for="(text, value) in scopes" :key="value">
              <option v-if="value !== 'mouseSwipes' || platform === 'windows'" :value="value">{{ text }}</option>
            </template>
          </select>
        </label>
        <button type="button" :disabled="pending" @click="allow">允许对方控制本机</button>
        <button v-if="platform === 'android'" type="button" @click="invoke('input_settings').catch(showError)">无障碍设置</button>
      </div>
      <small v-if="platform === 'windows'">「鼠标和三指、四指手势」允许切换桌面和打开任务视图，不允许键盘输入。</small>
      <small v-if="platform === 'android'">接收控制需开启「AutoBackup 局域网键鼠」无障碍服务，用于模拟触摸和编辑当前输入框。授权期间可点屏幕顶部的「停止键鼠控制」。</small>
      <small v-if="platform === 'ios'">iOS 仅支持控制其他设备。</small>
    </template>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.input-panel { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
.controls, .error { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
strong { margin-right: auto; }
</style>
