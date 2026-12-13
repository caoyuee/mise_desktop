<script setup lang="ts">
defineProps<{ title: string; command: string }>();
</script>

<template>
  <div class="app-panel p-6">
    <h3 class="app-heading text-lg text-ink-1">{{ title }}</h3>
    <pre
      class="mt-3.5 overflow-x-auto rounded-2xl border border-line bg-bg-soft p-4 font-mono text-[13px] leading-relaxed whitespace-pre-wrap text-ink-1"
      >{{ command }}</pre>
  </div>
</template>
