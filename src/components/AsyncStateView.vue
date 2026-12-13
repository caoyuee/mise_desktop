<script setup lang="ts">
defineProps<{
  loading: boolean;
  error: string | null;
}>();

const RECOMMENDED_INSTALL_COMMAND = "curl https://mise.run | sh";

function isMiseMissing(error: string | null): boolean {
  if (!error) return false;
  const normalized = error.toLowerCase();
  return (
    normalized.includes("unable to launch mise") ||
    normalized.includes("not found") ||
    normalized.includes("no such file")
  );
}
</script>

<template>
  <div v-if="loading" class="flex flex-1 items-center justify-center py-16">
    <div class="h-9 w-9 animate-spin rounded-full border-2 border-line-strong border-t-accent" />
  </div>
  <div v-else-if="error" class="flex justify-center py-10">
    <div class="app-panel max-w-[520px] p-6">
      <template v-if="isMiseMissing(error)">
        <h3 class="app-heading text-lg text-ink-1">还没有检测到 mise</h3>
        <p class="mt-3 text-sm leading-relaxed text-ink-2">
          当前页面需要可用的 mise CLI 才能继续读取环境信息。先完成安装，再回到应用里刷新即可。
        </p>
        <pre
          class="mt-4 overflow-x-auto rounded-2xl border border-line bg-bg-soft p-3 font-mono text-sm text-ink-1"
          >{{ RECOMMENDED_INSTALL_COMMAND }}</pre>
      </template>
      <template v-else>
        <p class="text-sm leading-relaxed text-ink-1">页面加载失败: {{ error }}</p>
      </template>
    </div>
  </div>
  <slot v-else />
</template>
