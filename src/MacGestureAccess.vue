<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import { ArrowRight, FolderOpen, RefreshCw } from "@lucide/vue";
import { invoke } from "./diagnostics";

const permissions = [
  { key: "accessibility", label: "辅助功能" },
  { key: "monitoring", label: "输入监控" },
] as const;
type Permission = typeof permissions[number]["key"];
type Access = Record<Permission, boolean> & { tap: boolean | null };
const access = ref<Access>();
const granted = computed(() => access.value?.accessibility && access.value.monitoring);
const error = ref("");
const revealing = ref(false);
let revision = 0;

async function refresh(permission?: Permission) {
  const id = ++revision;
  try {
    const status = await invoke<Access>("mouse_gesture_access",
      permission ? { request: true, permission } : { request: false });
    // Returning from Settings can trigger another check before the open call resolves.
    if (id !== revision) return;
    access.value = status;
    error.value = "";
  } catch {
    if (id === revision) error.value = permission
      ? "未能打开系统设置，请手动前往「隐私与安全性」。"
      : "暂时无法读取 Mac 权限，请重新检查。";
  }
}
async function revealApp() {
  if (revealing.value) return;
  const id = revision;
  revealing.value = true;
  error.value = "";
  try {
    await invoke("mouse_reveal_app");
  } catch {
    if (id === revision) error.value = "未能在访达中显示当前应用，请手动选择本次启动的 AutoBackup.app。";
  } finally {
    revealing.value = false;
  }
}
function check() { void refresh(); }
onMounted(() => {
  window.addEventListener("focus", check);
  check();
});
onUnmounted(() => {
  revision++;
  window.removeEventListener("focus", check);
});
</script>

<template>
  <div v-if="error || (access && (!granted || !access.tap))" class="gesture-access" role="group" aria-label="Mac 跨屏权限">
    <div class="heading">
      <strong>Mac 跨屏权限</strong>
      <button type="button" @click="check"><RefreshCw :size="15" aria-hidden="true" />重新检查</button>
    </div>
    <template v-if="access && (!granted || !access.tap)">
      <small v-if="!granted" role="status">后台跨屏鼠标可能卡顿，三指、四指手势可能仍在 Mac 上执行。请在「系统设置 → 隐私与安全性」中开启两项权限。</small>
      <small v-else-if="access.tap === false" role="status">两项权限已开启，但 AutoBackup 无法拦截系统手势，后台跨屏鼠标可能卡顿。</small>
      <small v-else-if="access.tap === null" role="status">两项权限已开启，请重新检查系统手势是否可用。</small>
      <div v-for="{key, label} in permissions" :key="key" class="permission">
        <span>{{ label }} <small :class="{ granted: access[key] }">{{ access[key] ? "已授权" : "未检测到授权" }}</small></span>
        <button v-if="!access[key] || (granted && access.tap === false)" type="button" @click="refresh(key)">
          打开{{ label }}<ArrowRight :size="16" aria-hidden="true" />
        </button>
      </div>
      <template v-if="!granted || access.tap === false">
        <small><strong>已开启仍未生效？</strong>升级后旧条目可能仍指向其他版本。请在两项设置中移除旧条目，重新添加访达中选中的 AutoBackup.app 并开启。更改后按 ⌘Q 完全退出，再重新打开应用。</small>
        <button type="button" :disabled="revealing" @click="revealApp">
          <FolderOpen :size="16" aria-hidden="true" />在访达中显示当前应用
        </button>
      </template>
    </template>
    <small v-if="error" role="alert">{{ error }}</small>
  </div>
</template>

<style scoped>
.gesture-access {
  display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px;
  padding: 12px 14px; border-radius: 14px; background: var(--muted); font-size: 14px;
}
.heading, .permission { display: flex; align-items: center; justify-content: space-between; gap: 6px; flex-wrap: wrap; }
.permission { border-top: 1px solid var(--border); padding-top: 8px; }
.permission span { display: inline-flex; align-items: center; gap: 8px; flex-wrap: wrap; }
small strong { color: var(--foreground); }
.granted { color: var(--primary); }
[role=alert] { color: var(--destructive); }
</style>
