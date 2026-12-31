<script setup lang="ts">
import { soundControl } from "./castAudio";
import { onUnmounted, reactive, ref, watch } from "vue";
import { invoke } from "./diagnostics";
import { frameDelay } from "./castStream";
import TvFullscreen from "./TvFullscreen.vue";
const screen = ref<HTMLImageElement>();
const props = defineProps<{ source: string }>();
const sound = reactive(soundControl());
watch(() => props.source, pause);
const image = ref("");
const watching = ref(false);
const error = ref("");
let timer: ReturnType<typeof setTimeout> | undefined;
let generation = 0;
function pause() {
  generation++;
  clearTimeout(timer);
  sound.close();
  watching.value = false;
  image.value = "";
}
async function watchCast() {
  const id = ++generation;
  watching.value = true;
  error.value = "";
  let after = 0;
  async function read() {
    const start = performance.now();
    try {
      const reply = await invoke<[number, string | null] | string | null>("browser_cast_frame",
        after ? { stop: false, after } : { stop: false });
      if (generation !== id) return;
      if (!reply) return pause();
      const [seq, jpeg] = typeof reply === "string" ? [0, reply] : reply;
      after = seq;
      if (jpeg) {
        sound.receive(jpeg);
        image.value = "data:image/jpeg;base64," + jpeg;
      }
      timer = setTimeout(read, frameDelay(start, 90));
    } catch {
      if (generation === id) { pause(); error.value = "无法读取画面，请重试。"; }
    }
  }
  await read();
}
async function stop() {
  pause();
  try { await invoke("browser_cast_frame", { stop: true }); }
  catch { error.value = "停止失败，请重试。"; }
}
onUnmounted(pause);
</script>
<template>
  <section aria-label="浏览器投屏">
    <strong>浏览器投屏 · {{ source }}</strong>
    <button @click="watching ? pause() : watchCast()">{{ watching ? "暂停观看" : "观看投屏" }}</button>
    <button @click="stop">结束投屏</button>
    <button v-if="sound.available" :aria-pressed="sound.playing" @click="sound.toggle()">{{ sound.playing ? "静音" : "播放声音" }}</button>
    <span v-if="sound.error" role="alert">无法播放声音，请检查音频输出。</span>
    <TvFullscreen v-if="image" :target="screen" label="投屏全屏" />
    <img v-if="image" ref="screen" :src="image" alt="浏览器共享画面" />
    <p v-if="error" role="alert">{{ error }}</p>
  </section>
</template>
<style scoped>
section { display:flex; align-items:center; gap:8px; flex-wrap:wrap; min-width:0; }
strong { margin-right:auto; overflow-wrap:anywhere; }
img { width:100%; max-height:65vh; object-fit:contain; background:black; border-radius:var(--radius); }
</style>
