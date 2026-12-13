<script setup lang="ts">
import { computed } from "vue";
import { useRoute } from "vue-router";
import { routes } from "./router";
import AppSidebar from "./components/AppSidebar.vue";
import ThemeSwitch from "./components/ThemeSwitch.vue";
import MiseVersionChip from "./components/MiseVersionChip.vue";

const route = useRoute();
const current = computed(
  () => routes.find((entry) => entry.name === route.name) ?? routes[0],
);
</script>

<template>
  <div class="flex h-full">
    <AppSidebar />
    <main class="flex min-w-0 flex-1 flex-col">
      <header
        class="flex items-center justify-between gap-4 border-b border-line px-8 py-4"
      >
        <div class="min-w-0">
          <h1 class="truncate text-lg font-semibold text-ink-1">
            {{ current.label }}
          </h1>
          <p class="mt-0.5 truncate text-xs text-ink-3">
            {{ current.description }}
          </p>
        </div>
        <div class="flex shrink-0 items-center gap-3">
          <MiseVersionChip />
          <ThemeSwitch />
        </div>
      </header>
      <div class="min-h-0 flex-1 overflow-y-auto px-8 py-6">
        <router-view />
      </div>
    </main>
  </div>
</template>
