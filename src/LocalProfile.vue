<script setup lang="ts">
import { ref, onMounted } from "vue";
import { invoke } from "@tauri-apps/api/core";
const props = defineProps<{ folder:string; canExport:boolean; canImport:boolean }>();
const emit = defineEmits<{ restored:[folder:string] }>();
const available = ref(false);
const password = ref("");
const includeLogin = ref(false);
const message = ref("");
const busy = ref(false);
onMounted(async () => { available.value = await invoke<boolean>("supports_file_backup"); });
async function transfer(action:"export"|"import") {
  if (busy.value) return;
  busy.value = true;
  message.value = "请选择本地文件…";
  try {
    const result = await invoke<{done:boolean;folder:string}>("local_profile", {
      action, password:password.value, folder:props.folder, includeLogin:includeLogin.value,
    });
    if (!result.done) { message.value = "已取消。"; return; }
    if (action === "import") emit("restored", result.folder);
    message.value = action === "export" ? "加密配置已保存。请妥善保管文件和密码。" : "已恢复本地配置，请关闭设置查看网盘连接状态。";
  } catch (e) {
    message.value = String(e);
  } finally {
    password.value = "";
    busy.value = false;
  }
}
</script>
<template>
  <section v-if="available" class="profile">
    <strong>本地配置与迁移</strong>
    <p>卸载前导出到手机「下载」或「文档」。重装后选择原文件并输入同一密码，即可恢复应用密钥和网盘目录。</p>
    <label for="profile-password">配置文件密码（至少 10 个字符）</label>
    <input id="profile-password" type="password" v-model="password" autocomplete="off" :disabled="busy" />
    <label v-if="canExport" class="login"><input type="checkbox" v-model="includeLogin" :disabled="busy" />在加密文件中包含登录令牌</label>
    <p v-if="includeLogin">持有文件和密码的人可能访问网盘。断开连接不会删除已导出的文件，令牌过期后需重新授权。</p>
    <div>
      <button class="primary" v-if="canExport" :disabled="busy || password.length < 10" @click="transfer('export')">导出加密配置</button>
      <button class="secondary" v-if="canImport" :disabled="busy || password.length < 10" @click="transfer('import')">导入加密配置</button>
    </div>
    <p role="status" v-if="message">{{ message }}</p>
  </section>
</template>
<style scoped>
.profile { background:white; border:1px solid var(--border); border-radius:16px; padding:16px; }
p { color:var(--muted); font-size:.88rem; line-height:1.6; }
#profile-password { font:inherit; width:100%; min-height:46px; border:1px solid var(--border); border-radius:10px; padding:10px; }
.login, .profile div { display:flex; gap:8px; align-items:center; flex-wrap:wrap; }
.login input { width:20px; height:20px; accent-color:var(--green); }
button { flex:1; white-space:nowrap; margin-top:12px; }
</style>
