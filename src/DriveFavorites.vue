<script setup lang="ts">
import { Folder, Star } from "@lucide/vue";

defineProps<{ paths: Set<string>; current?: string; pending?: string }>();
const emit = defineEmits<{ open: [path: string]; remove: [path: string]; empty: [] }>();

function remove(path: string, event: MouseEvent) {
  const button = event.currentTarget as HTMLButtonElement;
  const row = button.closest("li");
  const neighbor = row?.nextElementSibling ?? row?.previousElementSibling;
  emit("remove", path);
  if (document.activeElement !== button) return;
  if (neighbor) neighbor.querySelector("button")?.focus();
  else emit("empty");
}
</script>

<template>
  <nav v-if="paths.size" aria-label="收藏的文件夹" class="card favorites">
    <h2><Star :size="17" fill="currentColor" aria-hidden="true" />收藏的文件夹</h2>
    <ul>
      <li v-for="path in paths" :key="path" :class="{ current: current === path }">
        <button type="button" class="shortcut" :title="path" :aria-label="'打开 ' + path"
          :aria-current="current === path ? 'location' : undefined" :aria-busy="pending === path"
          @click="$emit('open', path)">
          <Folder :size="18" aria-hidden="true" />
          <span class="path"><span class="file-name prefix">{{ path.slice(0, path.lastIndexOf("/")) }}</span><span class="file-name">{{ path.slice(path.lastIndexOf("/")) }}</span></span>
        </button>
        <button type="button" class="unpin" :aria-label="'取消收藏 ' + path" title="取消收藏"
          @click="remove(path, $event)"><Star :size="16" fill="currentColor" aria-hidden="true" /></button>
      </li>
    </ul>
  </nav>
</template>

<style scoped>
.favorites { padding: 14px 16px; }
h2 { display: flex; align-items: center; gap: 8px; font-size: 16px; margin-bottom: 10px; }
h2 svg, .unpin, .shortcut svg { color: var(--primary); }
ul { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(320px, 100%), 1fr)); gap: 8px; }
li { display: flex; min-width: 0; background: var(--muted); border-radius: var(--radius); }
.current { background: var(--accent); color: var(--accent-foreground); }
button { background: transparent; border: 0; box-shadow: none; }
.shortcut { flex: 1; justify-content: flex-start; padding: 7px 10px; }
.path { min-width: 0; display: flex; }
.prefix { color: var(--muted-foreground); font-weight: 400; flex-shrink: 4; }
.shortcut:focus-visible .path { display: block; text-align: left; }
.shortcut:focus-visible .file-name { display: inline; white-space: pre-wrap; overflow-wrap: anywhere; }
.unpin { flex: none; width: 44px; padding: 0; }
button:enabled:hover { background: var(--card); box-shadow: inset 0 0 0 1px var(--border); }
</style>
