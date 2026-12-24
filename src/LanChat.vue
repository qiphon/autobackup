<script setup lang="ts">
import { ChevronDown, Copy, MessageCircle, Send } from "@lucide/vue";
import { copyLanText } from "./lanClipboard";
import { nextTick, onMounted, onUnmounted, ref, useId } from "vue";
import { invoke } from "./diagnostics";

const props = defineProps<{ link: string; name: string }>();
const messages = ref<{mine: boolean; text: string}[]>([]);
const historyId = useId();
const expanded = ref(true);
const unread = ref(false);
const copyStatus = ref("");
let noticeTimer: ReturnType<typeof setTimeout> | undefined;
async function copyMessage(text: string) {
  clearTimeout(noticeTimer);
  try {
    await copyLanText(text);
    copyStatus.value = "已复制到本机剪贴板。";
  } catch {
    copyStatus.value = "复制失败，请检查系统剪贴板是否可用。";
  }
  noticeTimer = setTimeout(() => { copyStatus.value = ""; }, 3000);
}
let loaded = false;
async function toggleHistory() {
  expanded.value = !expanded.value;
  if (!expanded.value) return;
  unread.value = false;
  await nextTick();
  if (log.value) log.value.scrollTop = log.value.scrollHeight;
}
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
    const follow = force || !el || (!el.contains(document.activeElement) && el.scrollHeight - el.scrollTop - el.clientHeight < 32);
    if (loaded && !expanded.value && !unread.value) {
      // The server rolls the history at 100, so the length alone isn't enough.
      const incoming = (list: typeof items) => list.filter(m => !m.mine).map(m => m.text);
      const before = incoming(messages.value);
      const after = incoming(items);
      unread.value = after.length > before.length ||
        after.some((text, i) => text !== before[before.length - after.length + i]);
    }
    loaded = true;
    messages.value = items;
    if (!expanded.value) return;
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
onUnmounted(() => { revision++; clearInterval(timer); clearTimeout(noticeTimer); });
</script>
<template>
  <section aria-label="局域网消息" data-lan-section="聊天记录">
    <h3>
      <button type="button" class="toggle" data-expand-chat :aria-expanded="expanded" :aria-controls="historyId"
        @click="toggleHistory">
        <MessageCircle :size="18" aria-hidden="true" />
        <span class="peer" :title="name">{{ name }}</span>
        <span>聊天记录</span>
        <span class="count" :class="{ unread }" aria-live="polite">{{ unread ? "新消息" : messages.length }}</span>
        <ChevronDown class="arrow" :size="17" aria-hidden="true" />
      </button>
    </h3>
    <div :id="historyId" v-show="expanded" class="history">
      <div ref="log" role="log" aria-label="聊天记录" :tabindex="messages.length ? -1 : 0">
        <p v-if="!messages.length && !offline" class="empty">{{ loaded ? "暂无消息" : "正在加载…" }}</p>
        <div v-for="(item,i) in messages" :key="i" class="bubble" :class="{mine:item.mine}">
          <span class="content"><span class="sender">{{ item.mine ? "我" : name }}：</span>{{ item.text }}</span>
          <button type="button" class="copy" :aria-label="'复制第 ' + (i+1) + ' 条消息'" @click="copyMessage(item.text)">
            <Copy :size="16" aria-hidden="true" />复制
          </button>
        </div>
      </div>
      <small role="status">{{ copyStatus || "仅保留本次连接最近 100 条消息。双方需使用支持聊天的版本。" }}</small>
    </div>
    <form @submit.prevent="send">
      <textarea v-model="draft" aria-label="消息内容" rows="2" placeholder="输入消息" :disabled="sending"
        @keydown.ctrl.enter.prevent="send" @keydown.meta.enter.prevent="send"></textarea>
      <button class="primary" :disabled="sending || !draft.trim()">
        <Send :size="16" aria-hidden="true" />{{ sending ? "发送中…" : "发送消息" }}
      </button>
    </form>
    <p v-if="error || offline" role="alert">{{ error || "暂时无法接收消息，正在重试。" }}</p>
  </section>
</template>
<style scoped>
section {
  background: var(--card);
  border: 1px solid var(--border);
  border-radius: calc(var(--radius) + 4px);
  container-type: inline-size;
}
.toggle {
  width: 100%;
  min-height: 50px;
  padding: 10px 12px;
  border: none;
  box-shadow: none;
  font-size: 15px;
  font-weight: 600;
  white-space: nowrap;
}
.toggle > svg:first-child { color: var(--primary); }
.peer { overflow: hidden; text-overflow: ellipsis; min-width: 0; }
.count {
  margin-left: auto;
  background: var(--muted);
  color: var(--muted-foreground);
  border-radius: 20px;
  padding: 2px 8px;
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}
.unread { background: var(--primary); color: var(--primary-foreground); }
.arrow { color: var(--muted-foreground); }
[aria-expanded=true] .arrow { transform: rotate(180deg); }
.history { border-top: 1px solid var(--border); }
[role=log] {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 10px;
  max-height: min(42vh, 320px);
  overflow: auto;
  overscroll-behavior: contain;
  padding: 14px 12px;
}
.empty { text-align: center; padding: 12px; }
.bubble {
  display: flex;
  align-items: center;
  gap: 10px;
  justify-self: start;
  max-width: 86%;
  padding: 9px 13px;
  border-radius: 14px 14px 14px 4px;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  background: var(--muted);
}
.content { min-width: 0; user-select: text; }
.copy { flex: none; min-height: 40px; padding: 6px 9px; font-size: 13px; }
.mine {
  justify-self: end;
  border-radius: 14px 14px 4px 14px;
  background: var(--accent);
  color: var(--accent-foreground);
}
.sender { position: absolute; clip-path: inset(50%); width: 1px; height: 1px; overflow: hidden; }
small { display: block; padding: 0 12px 10px; font-size: 12px; }
form {
  display: flex;
  align-items: end;
  gap: 8px;
  border-top: 1px solid var(--border);
  padding: 10px 12px;
}
textarea { flex: 1; min-height: 44px; line-height: 1.4; }
.primary { flex: none; }
[role=alert] { color: var(--destructive); padding: 0 12px 10px; }
@container (max-width: 340px) {
  form { flex-direction: column; }
  textarea { flex: auto; }
  .toggle { gap: 5px; padding-inline: 8px; }
  .toggle > svg:first-child { display: none; }
}
</style>
