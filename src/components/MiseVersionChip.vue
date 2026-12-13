<script setup lang="ts">
import { onMounted, ref } from "vue";
import { miseApi } from "../lib/mise";

const version = ref<string | null>(null);
const failed = ref(false);

onMounted(async () => {
  try {
    version.value = await miseApi.version();
  } catch {
    failed.value = true;
  }
});
</script>

<template>
  <span
    class="rounded-lg border border-line bg-panel px-3 py-1.5 font-mono text-xs"
    :class="failed ? 'text-ink-3' : 'text-ink-2'"
  >
    {{ failed ? "mise 不可用" : version || "检测 mise…" }}
  </span>
</template>
