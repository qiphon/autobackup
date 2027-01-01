<script setup lang="ts">
import { Star } from "@lucide/vue";
import { computed } from "vue";

const props = defineProps<{ saved: boolean; name?: string }>();
const action = computed(() => props.name
  ? props.saved ? "取消收藏" : "收藏文件夹"
  : props.saved ? "取消收藏当前文件夹" : "收藏当前文件夹");
</script>

<template>
  <button type="button" :aria-pressed="saved" :title="action"
    :aria-label="name ? action + ' ' + name : action">
    <Star :size="16" :fill="saved ? 'currentColor' : 'none'" aria-hidden="true" />
  </button>
</template>
