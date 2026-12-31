<script setup lang="ts">
import { FastForward, Play, Rewind } from "@lucide/vue";
import { mediaCommand } from "./tvMedia";
import { television } from "./tvNavigation";
import TvFullscreen from "./TvFullscreen.vue";
defineProps<{target?: HTMLMediaElement}>();
</script>

<template>
  <div v-if="television && target" class="tv-playback" role="group" aria-label="遥控播放">
    <button type="button" @click="mediaCommand(target, 'rewind')"><Rewind :size="17" />后退 10 秒</button>
    <button type="button" @click="mediaCommand(target, 'toggle')"><Play :size="17" />播放 / 暂停</button>
    <button type="button" @click="mediaCommand(target, 'forward')"><FastForward :size="17" />前进 10 秒</button>
    <TvFullscreen v-if="target.tagName === 'VIDEO'" :target="target" label="视频全屏" />
  </div>
</template>

<style scoped>
.tv-playback { display:flex; gap:0.5rem; flex-wrap:wrap; justify-content:center; margin-block:0.5rem; }
</style>
