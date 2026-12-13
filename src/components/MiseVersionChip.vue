<script setup lang="ts">
import { onMounted, ref } from "vue";
import { fetchMiseVersion, type MiseVersionInfo } from "../lib/mise";

const info = ref<MiseVersionInfo | null>(null);
const failed = ref(false);

onMounted(async () => {
  try {
    info.value = await fetchMiseVersion();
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
    {{ failed ? "mise 不可用" : info?.raw || "检测 mise…" }}
  </span>
</template>
