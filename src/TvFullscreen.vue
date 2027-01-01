<script setup lang="ts">
import { Maximize } from "@lucide/vue";
import { onBeforeUnmount, ref } from "vue";
import { enterTvFullscreen, exitTvFullscreen } from "./tvMedia";
import { television } from "./tvNavigation";

const props = defineProps<{target?: HTMLElement; label: string}>();
const button = ref<HTMLButtonElement>();
function expand() {
  const opener = button.value;
  // Each inline cast figure owns one image. Its src changes on every frame.
  const target = props.target ?? opener?.closest("figure")?.querySelector("img");
  if (opener && target) enterTvFullscreen(target, opener);
}
defineExpose({expand});
onBeforeUnmount(() => {
  if (button.value) exitTvFullscreen(button.value);
});
</script>

<template>
  <button v-if="television" ref="button" type="button" :aria-label="label" @click="expand">
    <Maximize :size="17" aria-hidden="true" />全屏
  </button>
</template>
