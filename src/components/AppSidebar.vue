<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import { getVersion } from "@tauri-apps/api/app";
import { routes } from "../router";
import { useAppUpdateStore } from "../stores/appUpdate";

const icons: Record<string, string> = {
  dashboard:
    "M3.75 3.75h6.5v6.5h-6.5v-6.5Zm0 10h6.5v6.5h-6.5v-6.5Zm10-10h6.5v6.5h-6.5v-6.5Zm0 10h6.5v6.5h-6.5v-6.5Z",
  tools:
    "M14.7 6.3a4 4 0 0 0-5.4 5.1L3.9 16.8a1.5 1.5 0 1 0 2.1 2.1l5.4-5.4a4 4 0 0 0 5.1-5.4l-2.3 2.3-2.1-2.1 2.3-2.3Z",
  projects:
    "M6 8a2.5 2.5 0 1 1 4.9 0M13.1 8A2.5 2.5 0 1 1 18 8m-6 .1c0 1.4-1.1 2.4-2.4 2.4H7.4A2.4 2.4 0 0 0 5 12.9v3.6A2.5 2.5 0 0 0 7.5 19h9a2.5 2.5 0 0 0 2.5-2.5v-3.6a2.4 2.4 0 0 0-2.4-2.4h-2.2c-1.3 0-2.4-1-2.4-2.4Z",
  config:
    "M4 7h10m4 0h2M4 17h4m4 0h10M14 5a2 2 0 1 1 0 4 2 2 0 0 1 0-4ZM8 15a2 2 0 1 1 0 4 2 2 0 0 1 0-4Z",
};

const route = useRoute();
const appUpdate = useAppUpdateStore();
const appVersion = ref<string | null>(null);

onMounted(async () => {
  try {
    appVersion.value = await getVersion();
  } catch {
    appVersion.value = null;
  }
});

const updateLabel = computed(() => {
  switch (appUpdate.phase) {
    case "checking":
      return "检查更新中…";
    case "available":
      return `发现新版本 ${appUpdate.version ?? ""}`;
    case "downloading":
      return `下载中 ${formatProgress()}`;
    case "ready":
      return "重启以完成更新";
    case "uptodate":
      return "已是最新版本";
    case "failed":
      return appUpdate.message ? `检查更新失败:${appUpdate.message}` : "检查更新失败";
    default:
      return "检查应用更新";
  }
});

function formatProgress(): string {
  const total = appUpdate.totalBytes;
  const done = appUpdate.downloadedBytes;
  if (total > 0) {
    return `${Math.min(100, Math.round((done / total) * 100))}%`;
  }
  return `${Math.round(done / 1024)} KB`;
}

function onUpdateClick(): void {
  if (appUpdate.phase === "available") {
    void appUpdate.downloadAndInstall();
    return;
  }
  if (appUpdate.phase === "ready") {
    void appUpdate.restart();
    return;
  }
  void appUpdate.check();
}
</script>

<template>
  <aside class="flex w-60 shrink-0 flex-col border-r border-line bg-panel-soft">
    <div class="flex items-center gap-3 px-5 pt-6 pb-4">
      <div class="flex size-10 items-center justify-center rounded-xl bg-accent-soft">
        <span class="text-lg font-black text-accent">M</span>
      </div>
      <div>
        <p class="text-sm font-semibold text-ink-1">mise Desktop</p>
        <p class="text-xs text-ink-3">本地环境统一管理</p>
      </div>
    </div>

    <nav class="flex flex-col gap-1 px-3 py-2">
      <router-link
        v-for="entry in routes"
        :key="entry.name"
        :to="entry.path"
        class="flex items-center gap-3 rounded-lg px-3 py-2 text-sm transition-colors"
        :class="
          route.name === entry.name
            ? 'bg-accent-soft font-medium text-accent'
            : 'text-ink-2 hover:bg-panel hover:text-ink-1'
        "
      >
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.6"
          stroke-linecap="round"
          stroke-linejoin="round"
          class="size-[18px]"
        >
          <path :d="icons[entry.name]" />
        </svg>
        {{ entry.label }}
      </router-link>
    </nav>

    <div class="mt-auto flex flex-col gap-2 px-5 pb-5">
      <button
        type="button"
        class="flex items-center gap-2 rounded-lg px-3 py-2 text-left text-xs transition-colors"
        :class="
          appUpdate.phase === 'available' || appUpdate.phase === 'ready'
            ? 'bg-accent-soft text-accent'
            : 'text-ink-3 hover:bg-panel hover:text-ink-2'
        "
        :disabled="appUpdate.phase === 'checking' || appUpdate.phase === 'downloading'"
        @click="onUpdateClick"
      >
        <span
          class="size-2 rounded-full"
          :class="{
            'bg-accent': appUpdate.phase === 'available' || appUpdate.phase === 'ready',
            'bg-ink-3 animate-pulse':
              appUpdate.phase === 'checking' || appUpdate.phase === 'downloading',
            'bg-ink-3/50':
              appUpdate.phase === 'idle' ||
              appUpdate.phase === 'uptodate' ||
              appUpdate.phase === 'failed',
          }"
        />
        <span class="truncate">{{ updateLabel }}</span>
      </button>
      <p class="text-xs text-ink-3">Tauri 重构版 · v{{ appVersion ?? "1.0.0" }}</p>
    </div>
  </aside>
</template>
