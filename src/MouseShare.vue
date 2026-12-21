<script setup lang="ts">
import { MousePointer2 } from "@lucide/vue";
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { invoke } from "./diagnostics";

type Peer = { name: string; link: string };
const props = defineProps<{ peers: Peer[] }>();
const platform = ref("");
const selected = ref("");
const peer = computed(() => props.peers.find(item => item.link === selected.value));
const side = ref("right");
const mode = ref<"idle" | "receive" | "armed" | "control">("idle");
const error = ref("");
let generation = 0;
let timer: ReturnType<typeof setTimeout>;
let buttons = 0;
let wheel = 0;
let changes: number[] = [];

function stop(message = "") {
  generation++;
  clearTimeout(timer);
  if (mode.value === "receive") void invoke("mouse_lease", { stop: true }).catch(() => {});
  mode.value = "idle";
  error.value = message;
  buttons = wheel = 0;
  changes = [];
}
function escape(event: KeyboardEvent) {
  if (event.key === "Escape" && mode.value !== "idle") {
    event.preventDefault();
    event.stopImmediatePropagation();
    stop();
  }
}
function blur() {
  if (mode.value === "control") stop();
}
function button(event: MouseEvent) {
  if (changes.length >= 32) return stop("网络延迟过高，已停止控制。");
  changes.push(event.buttons & 7);
}
function fail(id: number, reason: unknown) {
  if (generation === id) stop(typeof reason === "string" ? reason : "鼠标共享已中断。");
}
async function allow() {
  if (!peer.value || mode.value !== "idle") return;
  const id = ++generation;
  mode.value = "receive";
  error.value = "";
  try {
    await invoke("mouse_allow", { link: selected.value });
    async function renew() {
      if (generation !== id) return;
      try {
        if (!await invoke("mouse_lease", { stop: false })) throw "无法接收鼠标，请检查辅助功能权限或重新授权。";
        if (generation === id) timer = setTimeout(renew, 400);
      } catch (e) { fail(id, e); }
    }
    await renew();
  } catch (e) { fail(id, e); }
}

function arm() {
  if (!peer.value || mode.value !== "idle") return;
  const id = ++generation;
  const link = selected.value;
  const right = side.value === "right";
  mode.value = "armed";
  error.value = "";
  let ready = false;
  let x = 0, y = 0, challenge = "";
  const position = (mode: string) => invoke<number[]>("mouse_position", { mode });
  const clamp = (n: number) => Math.max(0, Math.min(65535, Math.round(n)));
  async function tick() {
    try {
      if (mode.value === "armed") {
        const [px, py, w, h] = await position("edge");
        if (id !== generation) return;
        const distance = right ? w - 1 - px : px;
        if (distance > 8) ready = true;
        if (ready && distance >= 0 && distance <= 1 && py >= 0 && py < h) {
          challenge = await invoke<string>("mouse_send", { link, challenge: "", packet: null });
          if (id !== generation) return;
          x = right ? 256 : 65279;
          y = clamp(py * 65535 / h);
          mode.value = "control";
          await position("enter");
        }
      } else {
        const [dx, dy, w, h] = await position("move");
        if (id !== generation) return;
        x = clamp(x + dx * 65535 / w);
        y = clamp(y + dy * 65535 / h);
        const back = right ? x === 0 : x === 65535;
        buttons = back ? 0 : changes.shift() ?? buttons;
        const packet = { x, y, buttons, wheel };
        wheel = 0;
        challenge = await invoke<string>("mouse_send", { link, challenge, packet });
        if (id !== generation) return;
        if (back) {
          mode.value = "armed";
          ready = false;
          changes = [];
        }
      }
      if (generation === id) timer = setTimeout(tick, mode.value === "armed" ? 35 : 12);
    } catch (e) { fail(id, e); }
  }
  void tick();
}
watch(() => props.peers, peers => {
  if (!peers.some(p => p.link === selected.value)) {
    if (mode.value !== "idle") stop("设备已断开。");
    selected.value = peers[0]?.link ?? "";
  }
}, { immediate: true });
onMounted(async () => {
  window.addEventListener("keydown", escape, true);
  window.addEventListener("blur", blur);
  try { platform.value = await invoke<string>("screen_platform"); } catch { /* unsupported */ }
});
onUnmounted(() => {
  stop();
  window.removeEventListener("keydown", escape, true);
  window.removeEventListener("blur", blur);
});
</script>
<template>
  <section v-if="['macos','windows','linux'].includes(platform)" aria-label="鼠标共享">
    <h3><MousePointer2 :size="18"/>鼠标共享</h3>
    <template v-if="mode === 'idle'">
      <label>已配对设备
        <select v-model="selected"><option v-for="p in peers" :key="p.link" :value="p.link">{{ p.name }}</option></select>
      </label>
      <small>允许后，对方可以移动鼠标、点击和滚动本机桌面。仅授权可信设备。</small>
      <button :disabled="!peer" @click="allow">允许对方控制本机鼠标</button>
      <div class="row">
        <select v-model="side" aria-label="对方屏幕位置">
          <option value="left">对方在左侧</option><option value="right">对方在右侧</option>
        </select>
        <button :disabled="!peer" @click="arm">开启跨屏</button>
      </div>
      <small>请先在对方电脑上允许控制。macOS 需要辅助功能权限，Linux 需要 X11。</small>
    </template>
    <div v-else-if="mode === 'control'" class="capture" role="status" @contextmenu.prevent
      @mousedown.prevent="button" @mouseup.prevent="button" @auxclick.prevent
      @wheel.prevent="wheel = Math.max(-8, Math.min(8, wheel + Math.sign($event.deltaY)))">
      正在控制 {{ peer?.name }} · 移回{{ side === "right" ? "左" : "右" }}边缘返回，按 Esc 停止
    </div>
    <template v-else>
      <p role="status">{{ mode === "receive" ? '已允许 ' + peer?.name + ' 控制本机鼠标' : '移到主屏幕' + (side === "right" ? "右" : "左") + '边缘控制 ' + peer?.name }}</p>
      <button @click="stop()">停止共享鼠标（Esc）</button>
    </template>
    <p v-if="error" role="alert">{{ error }}</p>
  </section>
</template>
<style scoped>
section { display: grid; gap: 10px; padding-block: 14px; min-width: 0; }
.row, h3 { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
.row > * { flex: 1 1 120px; }
small { color: var(--muted-foreground); }
[role=alert] { color: var(--destructive); }
.capture { position: fixed; inset: 0; z-index: 9999; background: var(--background); color: var(--foreground); display: grid; place-items: center; cursor: none; text-align: center; padding: 20px; user-select: none; }
</style>
