<script setup lang="ts">
import { ShieldCheck } from "@lucide/vue";
import { onMounted, ref } from "vue";
import { invoke } from "./diagnostics";

const admin = ref<boolean>();
const busy = ref(false);
const error = ref("");
onMounted(async () => {
  const status = await invoke<boolean | null>("windows_admin_status").catch(() => null);
  if (typeof status === "boolean") admin.value = status;
});

async function restart() {
  if (admin.value !== false || busy.value) return;
  busy.value = true;
  error.value = "";
  try {
    await invoke("restart_as_admin");
  } catch (reason) {
    busy.value = false;
    error.value = typeof reason === "string" ? reason : "无法重启，请检查 Windows 账户权限。";
  }
}
</script>

<template>
  <section v-if="admin !== undefined" class="windows-admin" aria-label="Windows 管理员权限">
    <h3><ShieldCheck :size="18" aria-hidden="true" />Windows 管理员权限</h3>
    <template v-if="admin">
      <strong>当前以管理员身份运行</strong>
      <small>仅向可信设备开放控制。退出后正常打开应用可恢复普通模式。</small>
    </template>
    <template v-else>
      <small>要跨屏操作本机的管理员窗口，请在本机以管理员身份重启。重启会中断传输和共享，之后需重新连接并授权。</small>
      <button type="button" :disabled="busy" @click="restart">{{ busy ? "正在请求管理员权限…" : "以管理员身份重启" }}</button>
      <small v-if="error" role="alert">{{ error }}</small>
    </template>
  </section>
</template>

<style scoped>
.windows-admin { display: grid; gap: 10px; min-width: 0; }
.windows-admin h3 { display: flex; align-items: center; gap: 8px; margin: 0; }
small { color: var(--muted-foreground); line-height: 1.6; }
[role=alert] { color: var(--destructive); }
</style>
