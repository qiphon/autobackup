<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { updateBookmarks } from "./bookmarks";
import { saveScopes, type ProfileResult } from "./profileSettings";
import CloudRestore from "./CloudRestore.vue";
import LocalProfile from "./LocalProfile.vue";
import Drive from "./Drive.vue";
import Help from "./Help.vue";
import FileBackup from "./FileBackup.vue";
import BackupPermissions from "./BackupPermissions.vue";
import LanTransfer from "./LanTransfer.vue";
import { Settings } from "@lucide/vue";
import BrowserTab from "./BrowserTab.vue";
import UpdatePrompt from "./UpdatePrompt.vue";
import { nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import {
  ArrowUpRight, Check, CircleAlert, CloudUpload,
  Image, KeyRound, LoaderCircle, LockKeyhole, Video,
} from "@lucide/vue";

type AuthStatus = "idle" | "pending" | "connected";
type AuthSnapshot = { recovery?: string; status: AuthStatus; error: string | null; user_code: string | null; saved_app_key: string | null };

const status = ref<AuthStatus>("idle");
const buildNumber = import.meta.env.VITE_BUILD_NUMBER;
const settingsOpen = ref(false);
watch(settingsOpen, open => {
  if (open && document.scrollingElement) document.scrollingElement.scrollTop = 0;
}, { flush: "post" });
const browserTab = ref<InstanceType<typeof BrowserTab>>();
async function openBrowserTab() {
  settingsOpen.value = false;
  page.value = "browser";
  await nextTick();
  await browserTab.value?.openWindow();
}

const page = ref<"backup" | "drive" | "lan" | "browser">("backup");
const appKey = ref("");
const secretKey = ref("");
const recovery = ref<string>();
const savedAppKey = ref<string | null>(null);
let nextConnectedCheck = 0;
let restoringConnection = true;
const userCode = ref<string | null>(null);
let refreshing = false;
const busy = ref(false);
const errorMessage = ref("");
let statusTimer: ReturnType<typeof setInterval> | undefined;

const folderStorageKey = "autobackup.baidu-app-folder";
const backupFolder = ref(localStorage.getItem(folderStorageKey) ?? "AutoBackup");
const savedBackupFolder = ref(backupFolder.value);
const backupRunning = ref(false);
const backupPath = ref("");
const backupError = ref("");
let backupRequested = false;

const includeBookmarks = ref(false);
async function manualBackup() {
  saveBackupFolder();
  const include = includeBookmarks.value;
  includeBookmarks.value = false;
  await backupConfiguration(include);
}
async function backupConfiguration(withBookmarks = false) {
  if (status.value !== "connected") return;
  backupRequested = true;
  if (backupRunning.value) return;
  backupRunning.value = true;
  try {
    while (backupRequested && status.value === "connected") {
      backupRequested = false;
      backupPath.value = "";
      backupError.value = "";
      try {
        const options = withBookmarks ? {bookmarks: await updateBookmarks()} : {};
        withBookmarks = false;
        const path = await invoke<string>("backup_configuration", { folder: backupFolder.value, ...options });
        if (status.value === "connected") backupPath.value = path;
      } catch (error) {
        if (status.value === "connected") {
          backupError.value = typeof error === "string" ? error : "配置备份失败，请重试。";
        }
      }
    }
  } finally {
    backupRunning.value = false;
  }
}

function saveBackupFolder() {
  savedBackupFolder.value = backupFolder.value.trim();
  localStorage.setItem(folderStorageKey, savedBackupFolder.value);
}

watch(status, (next) => {
  if (next === "connected") {
    if (!restoringConnection) void backupConfiguration();
  } else {
    backupRequested = false;
    backupPath.value = "";
    backupError.value = "";
  }
}, { flush: "sync" });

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
    saveBackupFolder();
    if (savedAppKey.value !== appKey.value.trim()) localStorage.removeItem("autobackup.pending-mode");
    try {
      await invoke("baidu_start_device_auth", {
        appKey: appKey.value,
        secretKey: secretKey.value,
      });
    } catch (error) {
      await refreshStatus();
      if (savedAppKey.value === appKey.value.trim()) secretKey.value = "";
      throw error;
    }
    secretKey.value = "";
    await refreshStatus();
  });
}

async function reset(forget = false) {
  await run(async () => {
    const clear = forget || status.value === "connected";
    await invoke("baidu_reset_auth", { forget: clear });
    if (clear) { appKey.value = ""; localStorage.removeItem("autobackup.pending-mode"); }
    secretKey.value = "";
    status.value = "idle";
    userCode.value = null;
    await refreshStatus();
  });
}

const profileRevision = ref(0);
const fileBusy = ref(false);
async function restoreProfile(profile: ProfileResult) {
  if (profile.scopes) saveScopes(profile.scopes);
  if (profile.mode && profile.mode !== "off") localStorage.setItem("autobackup.pending-mode", profile.mode);
  else localStorage.removeItem("autobackup.pending-mode");
  status.value = "idle";
  profileRevision.value++;
  backupPath.value = "";
  backupError.value = "";
  backupFolder.value = profile.folder;
  saveBackupFolder();
  secretKey.value = "";
  savedAppKey.value = null;
  page.value = "backup";
  restoringConnection = true;
  try { await run(refreshStatus); } finally { restoringConnection = false; }
}

async function refreshStatus() {
  const snapshot = await invoke<AuthSnapshot>("baidu_auth_status");
  const enteringIdle = status.value !== "idle" || savedAppKey.value !== snapshot.saved_app_key;
  status.value = snapshot.status;
  userCode.value = snapshot.user_code;
  savedAppKey.value = snapshot.saved_app_key;
  recovery.value = snapshot.recovery;
  errorMessage.value = snapshot.error ?? "";
  if (snapshot.status === "connected") {
    appKey.value = "";
    nextConnectedCheck = Date.now() + 30_000;
  } else if (snapshot.status === "idle" && enteringIdle && snapshot.saved_app_key) {
    appKey.value = snapshot.saved_app_key;
  }

}

onMounted(() => {
  void run(async () => {
    try {
      await refreshStatus();
    } finally {
      restoringConnection = false;
    }
  });
  statusTimer = setInterval(async () => {
    if (busy.value || document.hidden || refreshing) return;
    if (status.value !== "pending" &&
        (status.value !== "connected" || Date.now() < nextConnectedCheck)) return;
    refreshing = true;
    try {
      if (userCode.value) await invoke("baidu_poll_device_auth");
      if (!busy.value) await refreshStatus();
    } catch {
      errorMessage.value = "无法读取授权状态，请重试。";
    } finally {
      refreshing = false;
    }
  }, 1000);
});
onUnmounted(() => clearInterval(statusTimer));
</script>

<template>
  <div class="app-shell">
    <header class="topbar">
      <div class="brand">
        <span class="brand-icon"><CloudUpload :size="23" aria-hidden="true" /></span>
        <span>AutoBackup<small v-if="buildNumber">构建 #{{ buildNumber }}</small></span>
      </div>
      <p class="connection" role="status" :data-state="status">
        <span class="connection-dot"></span>
        网盘{{ status === "connected" ? "已连接" : status === "pending" ? "等待授权" : "未连接" }}
      </p>
      <button type="button" class="header-settings" aria-controls="update-settings"
        :aria-expanded="settingsOpen" @click="settingsOpen = !settingsOpen">
        <Settings :size="18" aria-hidden="true" />{{ settingsOpen ? "关闭设置" : "设置" }}
      </button>
    </header>

    <nav class="app-navigation" aria-label="应用功能">
      <button type="button" :aria-current="!settingsOpen && page === 'backup' ? 'page' : undefined" @click="settingsOpen = false; page = 'backup'">相册备份</button>
      <button type="button" :aria-current="!settingsOpen && page === 'drive' ? 'page' : undefined" @click="settingsOpen = false; page = 'drive'">网盘</button>
      <button type="button" :aria-current="!settingsOpen && page === 'lan' ? 'page' : undefined" @click="settingsOpen = false; page = 'lan'">局域网互传</button>
      <button type="button" :aria-current="!settingsOpen && page === 'browser' ? 'page' : undefined" @click="openBrowserTab">浏览器</button>
      <button type="button" class="settings-tab" aria-label="设置" :aria-expanded="settingsOpen"
        :aria-current="settingsOpen ? 'page' : undefined" aria-controls="update-settings"
        @click="settingsOpen = !settingsOpen">
        <Settings :size="16" aria-hidden="true" />设置
      </button>
    </nav>
    <Help v-if="settingsOpen" />
    <UpdatePrompt :expanded="settingsOpen" @close="settingsOpen = false" />
    <div v-show="!settingsOpen">
    <template v-if="page === 'drive' && !settingsOpen">
      <Drive v-if="status === 'connected'" :key="profileRevision" />
      <button v-else class="secondary" @click="settingsOpen = true">前往设置连接百度网盘</button>
    </template>
    <LanTransfer v-if="page === 'lan'" @configuration-changed="backupConfiguration" />
    <BrowserTab ref="browserTab" v-if="page === 'browser'" />
    <main v-show="page === 'backup'" class="workspace">
      <section class="auth">
        <FileBackup v-if="status === 'connected'" :key="profileRevision" :folder="savedBackupFolder" @working="fileBusy = $event" />
        <template v-else>
          <h1>文件备份</h1>
          <p class="section-description">连接百度网盘后，即可上传文件或开启每小时自动备份。</p>
          <button class="secondary" @click="settingsOpen = true">前往设置连接百度网盘</button>
        </template>
        <BackupPermissions />
      </section>
    </main>
    </div>
    <main v-show="settingsOpen" class="workspace" aria-label="百度网盘连接设置">
      <aside v-if="status !== 'connected'" class="intro" aria-label="备份目的地">
        <div class="artwork" aria-hidden="true">
          <div class="orbit orbit-outer"></div>
          <div class="orbit orbit-inner"></div>
          <div class="art-tile art-photo"><Image :size="27" :stroke-width="1.65" /></div>
          <div class="art-tile art-video"><Video :size="23" :stroke-width="1.65" /></div>
          <div class="art-tile art-cloud"><CloudUpload :size="59" :stroke-width="1.4" /></div>
        </div>
        <div class="intro-copy">
          <p>文件备份</p>
          <h2>照片、视频和文件<br />备份到百度网盘</h2>
        </div>
      </aside>

      <section class="auth" aria-labelledby="auth-heading" :aria-busy="busy">
        <ol v-if="status !== 'connected'" class="steps" aria-label="连接步骤">
          <li :aria-current="status === 'idle' ? 'step' : undefined" :class="{ done: status !== 'idle' }">
            <span v-if="status === 'idle'">1</span><span v-else><Check :size="13" aria-hidden="true" /></span>
            应用配置
          </li>
          <li :aria-current="status === 'pending' ? 'step' : undefined">
            <span>2</span>
            账号授权
          </li>
        </ol>

        <template v-if="status === 'idle'">
          <h1 id="auth-heading">连接百度网盘</h1>
          <p class="section-description">输入在百度网盘开放平台创建的应用凭据。</p>
          <p v-if="recovery === 'restored' && savedAppKey" class="guidance" role="status">
            已自动恢复 App Key 和 Secret Key。密钥无需重填，请重新获取设备授权码。
          </p>
          <form class="auth-form" @submit.prevent="start">
            <label for="app-key">App Key</label>
            <div class="field">
              <KeyRound :size="18" class="field-icon" aria-hidden="true" />
              <input id="app-key" v-model="appKey" placeholder="输入 App Key" required
                autocomplete="off" autocapitalize="off" spellcheck="false" />
            </div>

            <label for="secret-key">Secret Key（明文输入）</label>
            <div class="field">
              <KeyRound :size="18" class="field-icon" aria-hidden="true" />
              <input id="secret-key" v-model="secretKey" type="text" inputmode="text" autocorrect="off"
                :placeholder="savedAppKey === appKey.trim() ? '已保存在本机，留空沿用' : '输入 Secret Key'"
                :required="savedAppKey !== appKey.trim()" autocomplete="off" autocapitalize="off" spellcheck="false" />
            </div>

            <label for="backup-folder">网盘应用目录名</label>
            <div class="field">
              <input id="backup-folder" v-model.trim="backupFolder" required
                aria-describedby="backup-folder-hint" />
            </div>
            <p id="backup-folder-hint" class="field-hint">填写百度网盘「我的应用数据」下的应用文件夹名称。连接后会自动备份配置。</p>

            <button class="primary" :disabled="busy">
              {{ busy ? "正在处理…" : "获取设备授权码" }}
              <LoaderCircle v-if="busy" class="spin" :size="19" aria-hidden="true" />
              <ArrowUpRight v-else :size="19" aria-hidden="true" />
            </button>
          </form>
          <button v-if="savedAppKey" class="secondary" type="button" :disabled="busy"
            @click="reset(true)">清除已保存的密钥</button>
        </template>

        <template v-else-if="status === 'pending'">
          <h1 id="auth-heading">完成百度授权</h1>
          <template v-if="userCode">
            <p class="section-description">把下面的设备码填到百度授权页，完成后点击授权页可拖动的「关闭浏览器」按钮，返回 AutoBackup。</p>
            <div class="guidance">
              <strong aria-label="设备授权码">{{ userCode }}</strong>
            </div>
            <button class="primary" type="button" :disabled="busy"
              @click="run(async () => { await invoke('baidu_open_device_page'); })">打开百度授权页</button>
          </template>
          <button class="secondary disconnect" type="button" :disabled="busy" @click="reset()">取消授权</button>
        </template>

        <template v-else>

          <h1 id="auth-heading">百度网盘已连接</h1>
          <CloudRestore :folder="savedBackupFolder" />
          <p class="section-description">授权已保存在本机，下次打开会自动恢复。</p>
          <div role="status">
            <p v-if="backupRunning">正在上传配置备份…</p>
            <p v-else-if="backupPath">配置已备份到 {{ backupPath }}</p>
          </div>
          <p v-if="backupError" class="error" role="alert">{{ backupError }}</p>
          <form class="auth-form" @submit.prevent="manualBackup">
            <label for="connected-backup-folder">网盘应用目录名</label>
            <div class="field">
              <input id="connected-backup-folder" v-model.trim="backupFolder" required :disabled="backupRunning || fileBusy" />
            </div>
            <label class="bookmark-option"><input id="include-bookmarks" type="checkbox" v-model="includeBookmarks" />
              本次备份包含浏览器书签</label>
            <small>名称和完整网址将写入网盘 JSON，请确认网址不含私密信息。</small>
            <button class="secondary" :disabled="backupRunning || fileBusy" type="submit">备份配置</button>
          </form>
          <button class="secondary disconnect" type="button" :disabled="busy || fileBusy" @click="reset()">断开连接</button>
        </template>

        <div v-if="errorMessage" class="error" role="alert">
          <CircleAlert :size="18" aria-hidden="true" /><span>{{ errorMessage }}</span>
        </div>
        <p v-if="status !== 'connected'" class="session-note">
          <LockKeyhole :size="15" aria-hidden="true" />
          密钥和令牌保存在本机的系统凭据库中
        </p>
        <p v-if="recovery === 'saved'" class="field-hint">已保存同机恢复副本。重装恢复需要开启系统备份，并使用相同包名和签名。断开连接会清除副本。</p>
        <p v-else-if="recovery === 'temporary'" class="field-hint">当前为临时签名版。同机恢复需要开启系统备份并重装同一签名的安装包，换构建前请自行保留密钥。</p>
        <p v-else-if="recovery === 'unavailable'" class="field-hint">重装恢复不可用。请检查 Google Play 服务和系统备份，或手动输入密钥。</p>
        <p v-else-if="recovery === 'clear_failed'" class="error" role="alert">本机凭据已清除，但系统恢复副本未确认删除。请恢复 Google Play 服务后重启应用重试。</p>
      </section>
    </main>
    <LocalProfile v-if="settingsOpen" :folder="savedBackupFolder"
      :can-export="status === 'connected' || !!savedAppKey" :pending="status === 'pending'"
      :blocked="busy || backupRunning || fileBusy"
      @restored="restoreProfile" />
  </div>
</template>

<style>
:root {
  font-family: "Inter", "PingFang SC", "Microsoft YaHei", "Noto Sans CJK SC", system-ui, sans-serif;
  color: #132a25;
  background: #edf3ee;
  color-scheme: light;
  --muted: #52685f;
  --green: #125440;
  --border: #d8e3dc;
}

* { box-sizing: border-box; }
body { margin: 0; min-width: 280px; }
button, input { font: inherit; }
.workspace > .auth:only-child { grid-column: 1 / -1; justify-content: flex-start; }
.app-navigation { display: grid; grid-template-columns: 1fr .64fr 1.25fr .85fr .85fr; gap: 5px; margin-bottom: 14px; }
.app-navigation button { padding: 9px 2px; font-size: clamp(12px, 3.3vw, 16px); border: 1px solid var(--border); border-radius: 10px; min-height: 44px; background: #fff; color: var(--green); cursor: pointer; }
.app-navigation button[aria-current] { background: var(--green); color: white; }
button:focus-visible { outline: 3px solid #247a60; outline-offset: 3px; }

.app-shell {
  width: min(100%, 1120px);
  margin-inline: auto;
  padding: 8px max(20px, env(safe-area-inset-right))
    max(32px, env(safe-area-inset-bottom)) max(20px, env(safe-area-inset-left));
}

.topbar, .brand, .connection, .steps li, .field, .guidance, .error, .session-note {
  display: flex;
  align-items: center;
}

.settings-tab { display: flex; align-items: center; justify-content: center; gap: 4px; }
@media (max-width: 420px) { .settings-tab svg { display: none; } }
#secret-key { -webkit-text-security: none; }
.brand small { display: block; font-size: 12px; color: var(--muted); letter-spacing: normal; }
.header-settings {
  display: inline-flex; gap: 6px; align-items: center; justify-content: center;
  min-height: 44px; padding: 0 14px; border: none; border-radius: 12px;
  background: var(--green); color: white; font-weight: 700; cursor: pointer;
}
.topbar { gap: 8px; position: sticky; top: 0; z-index: 5; background: #f6faf7; padding-block: max(8px, env(safe-area-inset-top)) 8px; }
.topbar .connection { margin-left: auto; }
@media (max-width: 430px) {
  .topbar .connection { order: 1; margin-left: 0; }
  .header-settings { margin-left: auto; }
  .topbar .brand { flex: 1 0 55%; }
}
@media (max-width: 340px) { .topbar .brand-icon { display: none; } }
.topbar { flex-wrap: wrap; justify-content: space-between; margin-bottom: 25px; }
.brand { gap: 11px; font-size: 1.2rem; letter-spacing: -0.04em; font-weight: 760; }
.brand-icon {
  display: grid;
  place-items: center;
  width: 40px;
  height: 40px;
  border-radius: 13px;
  background: #123f33;
  color: #d8ffad;
}
.connection {
  gap: 7px;
  margin: 0;
  padding: 7px 11px;
  border: 1px solid #d9e4dd;
  border-radius: 999px;
  font-size: 0.78rem;
  color: var(--muted);
  background: #f8fbf8;
  white-space: nowrap;
}
.connection-dot { width: 7px; height: 7px; border-radius: 50%; background: #687b71; }
.connection[data-state="pending"] .connection-dot { background: #946017; }
.connection[data-state="connected"] .connection-dot { background: #238058; }

.workspace {
  display: grid;
  grid-template-columns: minmax(0, 0.88fr) minmax(0, 1.12fr);
  min-height: 590px;
  overflow: hidden;
  border: 1px solid #dce6dc;
  border-radius: 28px;
  background: #fff;
  box-shadow: 0 22px 52px #183e2920;
}

.intro {
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  padding: clamp(24px, 4vw, 48px);
  background: radial-gradient(ellipse at 55% 30%, #27715b, transparent 64%), #123d32;
  color: #f4fff4;
}
.intro-copy p { margin: 0 0 10px; color: #c5eba9; font-size: 0.9rem; font-weight: 680; letter-spacing: 0.08em; }
.intro-copy h2 { margin: 0; font-size: clamp(1.8rem, 3.55vw, 3.1rem); line-height: 1.22; letter-spacing: -0.065em; }

.artwork { position: relative; min-height: 245px; flex: 1; display: grid; place-items: center; isolation: isolate; }
.orbit { position: absolute; left: 50%; top: 49%; transform: translate(-50%, -50%) rotate(-28deg); border: 1px solid #d7ffb840; border-radius: 48%; pointer-events: none; }
.orbit-outer { width: min(90%, 290px); aspect-ratio: 1; }
.orbit-inner { width: min(72%, 232px); aspect-ratio: 1; border-style: dashed; }
.art-tile { position: absolute; display: grid; place-items: center; }
.art-cloud {
  width: 108px;
  height: 108px;
  border-radius: 32px;
  transform: translateY(-7px) rotate(-8deg);
  border: 1px solid #ebffca;
  background: linear-gradient(145deg, #edffce, #a6dd82);
  color: #153d2d;
  box-shadow: 0 18px 40px #09271f80, inset 0 1px 1px #fff9;
}
.art-photo, .art-video {
  width: 52px;
  height: 52px;
  border-radius: 16px;
  border: 1px solid #d9ffbe5c;
  color: #ddffc5;
  background: #347362;
}
.art-photo { left: 13%; top: 23%; transform: rotate(-14deg); }
.art-video { right: 11%; bottom: 23%; transform: rotate(12deg); }

.auth { min-width: 0; align-self: center; padding: clamp(28px, 4.55vw, 58px); }
.steps { display: flex; flex-wrap: wrap; gap: 9px 18px; margin: 0 0 25px; padding: 0; list-style: none; }
.steps li { gap: 6px; font-size: 0.8rem; color: var(--muted); }
.steps li span { display: grid; place-items: center; width: 23px; height: 23px; border-radius: 50%; border: 1px solid var(--border); font-size: 0.72rem; }
.steps li[aria-current="step"] { color: var(--green); font-weight: 750; }
.steps li[aria-current="step"] span { background: var(--green); border-color: var(--green); color: white; }
.steps li.done span { background: #e6f4eb; border-color: #d8eadf; color: var(--green); }

h1 { margin: 0; font-size: clamp(1.65rem, 3vw, 2.4rem); letter-spacing: -0.055em; line-height: 1.24; }
.section-description { margin: 10px 0 22px; color: var(--muted); font-size: 0.94rem; line-height: 1.6; }
label { display: block; margin: 15px 0 7px; font-size: 0.85rem; font-weight: 720; }
.field {
  min-height: 50px;
  gap: 10px;
  padding-left: 13px;
  border: 1px solid #d3dfd6;
  border-radius: 12px;
  background: #f6f9f6;
}
.field:focus-within { border-color: #347c65; outline: 2px solid #347c6538; background: white; }
.field-icon { color: #5b7468; flex: none; }
.field input { min-width: 0; width: 100%; min-height: 48px; padding: 0 10px 0 0; border: 0; outline: 0; background: transparent; color: #132a25; font-size: 1rem; }
.field input::placeholder { color: #687b72; }
.field-hint { margin: 8px 0 0; font-size: 0.78rem; color: var(--muted); line-height: 1.5; }

.primary, .secondary { display: flex; align-items: center; justify-content: center; min-height: 48px; gap: 10px; padding: 10px 15px; border: 1px solid transparent; border-radius: 12px; font-weight: 720; cursor: pointer; }
.primary { width: 100%; margin-top: 23px; background: var(--green); color: white; }
.primary:hover { background: #0e4333; }
.secondary { background: white; color: var(--green); border-color: var(--border); }
.secondary:hover { background: #f4f9f5; }
button:disabled { opacity: 0.62; cursor: wait; }
.disconnect { margin-top: 22px; }
.guidance, .error { gap: 9px; align-items: flex-start; padding: 12px; border-radius: 12px; font-size: 0.88rem; line-height: 1.5; }
.guidance svg, .error svg, .session-note svg { flex: none; }
.guidance { color: var(--green); background: #edf6ee; }
.guidance p { margin: 0; }
.error { margin-top: 14px; color: #8c2626; background: #fff0ee; }
.session-note { justify-content: center; gap: 6px; margin: 17px 0 0; color: var(--muted); font-size: 0.75rem; line-height: 1.4; }
.success-icon { display: grid; place-items: center; width: 55px; height: 55px; margin-bottom: 17px; border-radius: 17px; background: #e5f4e7; color: var(--green); }
.spin { animation: spin 1s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }

@media (max-width: 700px) {
  .workspace { min-height: auto; grid-template-columns: minmax(0, 1fr); border-radius: 22px; }
  .topbar { margin-bottom: 16px; }
  .intro { flex-direction: row-reverse; align-items: center; gap: 8px; min-height: 112px; padding: 18px 20px; }
  .intro-copy p { margin-bottom: 5px; font-size: 0.74rem; }
  .intro-copy h2 { font-size: clamp(1.12rem, 4.9vw, 1.65rem); line-height: 1.18; }
  .artwork { flex: 0 0 clamp(74px, 24vw, 125px); min-height: 78px; }
  .art-cloud { width: 52px; height: 52px; border-radius: 16px; transform: rotate(-8deg); }
  .art-cloud svg { width: 29px; height: 29px; }
  .art-photo, .art-video { width: 24px; height: 24px; border-radius: 7px; }
  .art-photo svg, .art-video svg { width: 13px; height: 13px; }
  .art-photo { left: 0; top: 11%; }
  .art-video { right: 0; bottom: 7%; }
  .orbit-inner { display: none; }
  .orbit-outer { width: 86%; }
  .auth { padding: clamp(17px, 5.7vw, 29px); }
  .steps { margin-bottom: 16px; }
  .section-description { margin-bottom: 15px; }
}
@media (max-width: 360px) {
  .app-shell { padding-inline: 12px; }
  .intro { padding-inline: 16px; }
}
@media (prefers-reduced-motion: reduce) {
  .spin { animation: none; }
}
.bookmark-option { display:flex; align-items:center; gap:8px; }
.bookmark-option input { width:20px; height:20px; accent-color:#125440; }
</style>
