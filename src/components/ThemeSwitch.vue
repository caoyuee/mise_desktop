<script setup lang="ts">
import { useThemeStore, type ThemePreference } from "../stores/theme";

const options: { value: ThemePreference; label: string }[] = [
  { value: "system", label: "系统" },
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
];

const store = useThemeStore();
</script>

<template>
  <div
    class="flex overflow-hidden rounded-lg border border-line bg-panel text-xs"
  >
    <button
      v-for="option in options"
      :key="option.value"
      class="px-3 py-1.5 transition-colors"
      :class="
        store.preference === option.value
          ? 'bg-accent-soft font-medium text-accent'
          : 'text-ink-2 hover:text-ink-1'
      "
      @click="store.set(option.value)"
    >
      {{ option.label }}
    </button>
  </div>
</template>
