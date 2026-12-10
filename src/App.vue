<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { onMounted, ref } from "vue";

type AuthStatus = "idle" | "pending" | "connected";

const status = ref<AuthStatus>("idle");
const appKey = ref("");
const secretKey = ref("");
const redirectUri = ref("");
const callback = ref("");
const busy = ref(false);
const errorMessage = ref("");

async function run(action: () => Promise<void>) {
  if (busy.value) return;
  busy.value = true;
  errorMessage.value = "";
  try {
    await action();
  } catch (error) {
    errorMessage.value = typeof error === "string" ? error : "操作失败，请重试。";
  } finally {
    busy.value = false;
  }
}

async function start() {
  await run(async () => {
    await invoke("baidu_start_auth", {
      appKey: appKey.value,
      secretKey: secretKey.value,
      redirectUri: redirectUri.value,
    });
    secretKey.value = "";
    status.value = "pending";
  });
}

async function finish() {
  await run(async () => {
    try {
      await invoke("baidu_finish_auth", { callback: callback.value });
      callback.value = "";
      appKey.value = "";
      redirectUri.value = "";
    } finally {
      status.value = await invoke<AuthStatus>("baidu_auth_status");
    }
  });
}

async function reset() {
  await run(async () => {
    await invoke("baidu_reset_auth");
    callback.value = "";
    secretKey.value = "";
    status.value = "idle";
  });
}

onMounted(() => run(async () => {
  status.value = await invoke<AuthStatus>("baidu_auth_status");
}));
</script>

<template>
  <main>
    <header>
      <h1>AutoBackup</h1>
      <p>百度网盘相册备份</p>
    </header>

    <section aria-labelledby="auth-heading" :aria-busy="busy">
      <h2 id="auth-heading">连接百度网盘</h2>

      <form v-if="status === 'idle'" @submit.prevent="start">
        <p>填入你在百度网盘开放平台创建的应用凭据。</p>
        <label>
          App Key
          <input v-model="appKey" required autocomplete="off" autocapitalize="off" spellcheck="false" />
        </label>
        <label>
          Secret Key
          <input v-model="secretKey" required type="password" autocomplete="off" />
        </label>
        <label>
          OAuth 回调地址
          <input v-model="redirectUri" required type="url" placeholder="https://你的域名/callback"
            autocomplete="off" autocapitalize="off" spellcheck="false" />
          <small>与百度开放平台安全设置中的回调地址保持一致。</small>
        </label>
        <button :disabled="busy">打开百度授权</button>
      </form>

      <form v-else-if="status === 'pending'" @submit.prevent="finish">
        <p>在浏览器登录百度并同意授权，然后复制浏览器地址栏中的完整回调网址。</p>
        <label>
          授权后的回调网址
          <input v-model="callback" required type="url" placeholder="https://…?code=…&amp;state=…"
            autocomplete="off" autocapitalize="off" spellcheck="false" />
        </label>
        <div class="actions">
          <button :disabled="busy">完成授权</button>
          <button class="secondary" type="button" :disabled="busy" @click="reset">取消</button>
        </div>
      </form>

      <div v-else>
        <p role="status">百度网盘已授权。本次连接在应用进程退出后结束。</p>
        <button class="secondary" type="button" :disabled="busy" @click="reset">断开连接</button>
      </div>

      <p v-if="busy" class="feedback" role="status">正在处理…</p>
      <p v-if="errorMessage" class="error" role="alert">{{ errorMessage }}</p>
    </section>
  </main>
</template>

<style>
:root {
  font-family: system-ui, sans-serif;
  color: #14283b;
  background: #eff4f8;
  color-scheme: light;
}

body { margin: 0; }

main {
  box-sizing: border-box;
  max-width: 38rem;
  margin-inline: auto;
  padding: max(2rem, env(safe-area-inset-top)) 1.25rem 2rem;
}

header { margin-bottom: 2rem; }
h1, h2 { margin: 0; }
h2 { font-size: 1.15rem; }
p { color: #485b6e; line-height: 1.6; }

section {
  padding: 1.5rem;
  background: white;
  border: 1px solid #dce6ee;
  border-radius: 1rem;
}

label { display: block; margin-block: 1rem; font-weight: 650; }
small { display: block; margin-top: 0.4rem; color: #485b6e; font-weight: 400; }
input, button { box-sizing: border-box; min-height: 2.75rem; border-radius: 0.5rem; font: inherit; }

input {
  width: 100%;
  padding: 0.55rem 0.7rem;
  margin-top: 0.35rem;
  border: 1px solid #a8bbc9;
  font-weight: 400;
}

button {
  border: 1px solid #12549c;
  padding: 0.55rem 0.9rem;
  background: #12549c;
  color: white;
  cursor: pointer;
}

button.secondary { background: white; color: #12549c; }
button:disabled { opacity: 0.55; cursor: wait; }
.actions { display: flex; flex-wrap: wrap; gap: 0.6rem; }
.feedback, .error { margin-bottom: 0; }
.error { color: #a22424; }
</style>
