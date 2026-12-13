<script setup lang="ts">
import { computed } from "vue";
import type { HealthLevel } from "../lib/mise";

const props = defineProps<{ label: string; level: HealthLevel }>();

const color = computed(() => {
  switch (props.level) {
    case "healthy":
      return "var(--accent)";
    case "info":
      return "var(--info)";
    case "warning":
      return "var(--warning)";
    case "critical":
      return "var(--danger)";
  }
});
</script>

<template>
  <span
    class="inline-flex items-center rounded-full border px-3 py-2 text-xs font-bold"
    :style="{
      color: color,
      borderColor: `color-mix(in srgb, ${color} 35%, transparent)`,
      backgroundColor: `color-mix(in srgb, ${color} 14%, transparent)`,
    }"
  >
    {{ label }}
  </span>
</template>
