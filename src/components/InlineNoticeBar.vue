<script setup lang="ts">
import { computed } from "vue";
import type { HealthLevel, InlineNotice } from "../lib/mise";

const props = defineProps<{
  notice: InlineNotice;
  actionLabel?: string;
  onAction?: () => void;
}>();

const accent = computed(() => {
  const level = props.notice.level as HealthLevel;
  switch (level) {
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
  <div
    class="flex w-full items-start gap-3 rounded-[20px] border px-4 py-3.5"
    :style="{
      borderColor: `color-mix(in srgb, ${accent} 32%, transparent)`,
      backgroundColor: `color-mix(in srgb, ${accent} 8%, var(--panel-raised))`,
    }"
  >
    <div
      class="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl text-sm font-bold"
      :style="{ color: accent, backgroundColor: `color-mix(in srgb, ${accent} 14%, transparent)` }"
    >
      i
    </div>
    <div class="min-w-0 flex-1">
      <p class="text-sm font-bold text-ink-1">{{ notice.title }}</p>
      <p class="mt-1 text-xs leading-relaxed text-ink-2">{{ notice.message }}</p>
      <pre
        v-if="notice.commandPreview"
        class="mt-2 overflow-x-auto rounded-xl border border-line bg-bg-soft px-3 py-2 font-mono text-xs text-ink-1"
        >{{ notice.commandPreview }}</pre>
    </div>
    <button
      v-if="actionLabel && onAction"
      class="app-button-secondary shrink-0 !px-3 !py-2 text-xs"
      @click="onAction"
    >
      {{ actionLabel }}
    </button>
  </div>
</template>
