<script setup lang="ts">
import { nextTick, onMounted, onUnmounted, ref } from "vue";
import { invoke } from "./diagnostics";

const props = defineProps<{ link: string; name: string }>();
const messages = ref<{mine: boolean; text: string}[]>([]);
const draft = ref("");
const sending = ref(false);
const error = ref("");
const offline = ref(false);
const log = ref<HTMLElement>();
let timer: ReturnType<typeof setInterval>;
let revision = 0;
async function refresh(force = false) {
  const id = ++revision;
  try {
    const items = await invoke<typeof messages.value>("lan_messages", {link:props.link});
    if (id !== revision) return;
    offline.value = false;
    const el = log.value;
    const follow = force || !el || el.scrollHeight - el.scrollTop - el.clientHeight < 32;
    messages.value = items;
    await nextTick();
    if (follow && log.value) log.value.scrollTop = log.value.scrollHeight;
  } catch { if (id === revision) offline.value = true; }
}
async function send() {
  if (sending.value || !draft.value.trim()) return;
  sending.value = true;
  error.value = "";
  try {
    await invoke("lan_send_message", {link:props.link,text:draft.value});
    draft.value = "";
    await refresh(true);
  } catch (e) {
    error.value = typeof e === "string" ? e : "发送失败，请检查设备连接。";
  } finally { sending.value = false; }
}
onMounted(() => {
  void refresh();
  timer = setInterval(() => { if (!document.hidden && !sending.value) void refresh(); }, 1200);
});
onUnmounted(() => { revision++; clearInterval(timer); });
</script>
<template>
  <section aria-label="局域网消息">
    <h3>与 {{ name }} 聊天</h3>
    <small>双方需更新到支持消息的版本。仅保留本次连接最近 100 条消息。</small>
    <div ref="log" role="log" aria-label="聊天记录" tabindex="0">
      <p v-for="(item,i) in messages" :key="i" :class="{mine:item.mine}"><small>{{ item.mine ? "我" : name }}</small>{{ item.text }}</p>
    </div>
    <form @submit.prevent="send">
      <textarea v-model="draft" aria-label="消息内容" rows="2" placeholder="输入消息" :disabled="sending" @keydown.ctrl.enter.prevent="send" @keydown.meta.enter.prevent="send"></textarea>
      <button class="primary" :disabled="sending || !draft.trim()">{{ sending ? "发送中…" : "发送消息" }}</button>
    </form>
    <p v-if="error || offline" role="alert">{{ error || "暂时无法接收消息，正在重试。" }}</p>
  </section>
</template>
<style scoped>
section,form,[role=log]{display:grid;gap:8px;min-width:0;grid-template-columns:minmax(0,1fr)}
[role=log]{max-height:280px;overflow:auto}
[role=log] p{white-space:pre-wrap;overflow-wrap:anywhere;background:var(--muted);border-radius:var(--radius);padding:8px 12px;justify-self:start;max-width:88%;box-sizing:border-box}
[role=log] .mine{justify-self:end;background:var(--accent);color:var(--accent-foreground)}
small{display:block;color:var(--muted-foreground)}
[role=alert]{color:var(--destructive)}
textarea{width:100%;box-sizing:border-box}
button{justify-self:end}
</style>
