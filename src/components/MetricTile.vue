<script setup lang="ts">
import StatusBadge from "./StatusBadge.vue";
import type { HealthLevel } from "../lib/mise";

defineProps<{
  label: string;
  value: string;
  caption: string;
  level: HealthLevel;
}>();
</script>

<template>
  <div class="app-panel p-6">
    <StatusBadge :label="label" :level="level" />
    <div class="app-heading mt-4 text-4xl leading-tight text-ink-1">
      {{ value }}
    </div>
    <p class="mt-2.5 text-sm leading-relaxed text-ink-2">{{ caption }}</p>
  </div>
</template>
