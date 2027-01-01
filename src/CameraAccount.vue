<script setup lang="ts">
const username = defineModel<string>("username", { required: true });
const password = defineModel<string>("password", { required: true });
</script>

<template>
  <div class="account">
    <label>摄像头账号<input v-model="username" maxlength="256" autocapitalize="off" placeholder="按设备要求填写" /></label>
    <label>密码<input v-model="password" type="password" maxlength="1024" autocomplete="new-password" placeholder="播放成功后安全保存在本机" /></label>
  </div>
</template>

<style scoped>
.account { display: grid; grid-template-columns: repeat(auto-fit,minmax(min(100%, 200px),1fr)); gap: 12px; }
label { display: grid; min-width: 0; gap: 6px; }
</style>
