<script setup lang="ts">
/**
 * Vue port of lib/features/projects/presentation/projects_page.dart —
 * 项目覆盖 page: scan-directory management (add / remove / pause), manual
 * rescan with progress, per-directory scan summaries, project details and the
 * global-version overrides table. All Chinese copy mirrors the Dart original.
 */
import { computed, h, onBeforeUnmount, ref, watch } from "vue";
import type { FunctionalComponent } from "vue";
import AsyncStateView from "../components/AsyncStateView.vue";
import InlineNoticeBar from "../components/InlineNoticeBar.vue";
import StatusBadge from "../components/StatusBadge.vue";
import { miseApi } from "../lib/mise";
import type {
  InlineNotice,
  ProjectRecord,
  ProjectToolBinding,
  ScanDirectoryRecord,
} from "../lib/mise";
import { onConfigChanged } from "../lib/events";
import {
  bindingOverridesGlobal,
  compareLowercase,
  containsPath,
  hasOverrideRisk,
  pathBasename,
  useProjectsStore,
} from "../stores/projects";
import type { ScanDirectoryRisk } from "../stores/projects";

// ---------------------------------------------------------------------------
// Inline stroke icons (no icon library in this project; mirrors AppSidebar).
// ---------------------------------------------------------------------------

const ICON_PATHS = {
  refresh: ["M23 4v6h-6", "M20.49 15a9 9 0 1 1-2.12-9.36L23 10"],
  folderCopy: [
    "M6 6V5a2 2 0 0 1 2-2h4l2 3h5a2 2 0 0 1 2 2v1",
    "M3 9h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  ],
  folderPlus: [
    "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z",
    "M12 11v6",
    "M9 14h6",
  ],
  folderOpen: ["M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"],
  plus: ["M12 5v14", "M5 12h14"],
  plusCircle: ["M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z", "M12 8v8", "M8 12h8"],
  minusCircle: ["M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z", "M8 12h8"],
  chevronDown: ["M6 9l6 6 6-6"],
  copy: [
    "M9 9h11a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2z",
    "M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1",
  ],
  trash: [
    "M3 6h18",
    "M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2",
    "M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6",
  ],
  checkCircle: ["M22 11.08V12a10 10 0 1 1-5.93-9.14", "M22 4L12 14.01l-3-3"],
  warning: [
    "M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z",
    "M12 9v4",
    "M12 17h.01",
  ],
  paused: ["M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z", "M10 9v6", "M14 9v6"],
  empty: ["M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16z", "M21 21l-4.35-4.35", "M4 4l13 13"],
  activity: ["M22 12h-4l-3 9L9 3l-3 9H2"],
} as const;

type IconName = keyof typeof ICON_PATHS;

const AppIcon: FunctionalComponent<{ name: IconName }> = ({ name }) =>
  h(
    "svg",
    {
      viewBox: "0 0 24 24",
      fill: "none",
      stroke: "currentColor",
      "stroke-width": 1.8,
      "stroke-linecap": "round",
      "stroke-linejoin": "round",
      "aria-hidden": "true",
    },
    ICON_PATHS[name].map((d) => h("path", { d })),
  );

// ---------------------------------------------------------------------------
// Scan-directory summary (port of `_DirectoryScanSummary`).
// ---------------------------------------------------------------------------

type DirectorySummaryLevel = "info" | "healthy" | "warning";

interface DirectoryScanSummary {
  message: string;
  icon: IconName;
  level: DirectorySummaryLevel;
}

function directoryScanSummary(
  enabled: boolean,
  projectCount: number,
  overrideProjectCount: number,
): DirectoryScanSummary {
  if (!enabled) {
    return {
      message: "已暂停扫描，保留上次扫描结果。",
      icon: "paused",
      level: "info",
    };
  }
  if (projectCount === 0) {
    return { message: "未发现 mise 项目。", icon: "empty", level: "info" };
  }
  if (overrideProjectCount > 0) {
    return {
      message: `发现 ${projectCount} 个 mise 项目，其中 ${overrideProjectCount} 个存在版本覆盖。`,
      icon: "warning",
      level: "warning",
    };
  }
  return {
    message: `发现 ${projectCount} 个 mise 项目，暂无版本覆盖。`,
    icon: "healthy" as IconName,
    level: "healthy",
  };
}

function summaryBannerColor(summary: DirectoryScanSummary): string {
  if (summary.level === "warning") {
    return "var(--warning)";
  }
  if (summary.level === "healthy") {
    return "var(--accent)";
  }
  return "var(--ink-2)";
}

function summaryBannerStyle(summary: DirectoryScanSummary): Record<string, string> {
  const color = summaryBannerColor(summary);
  return {
    color,
    backgroundColor: `color-mix(in srgb, ${color} 8%, transparent)`,
    borderColor: `color-mix(in srgb, ${color} 20%, transparent)`,
  };
}

// ---------------------------------------------------------------------------
// State + derived data.
// ---------------------------------------------------------------------------

const store = useProjectsStore();

interface DirectoryCard {
  directory: ScanDirectoryRecord;
  projects: ProjectRecord[];
  projectCount: number;
  overrideProjectCount: number;
  summary: DirectoryScanSummary;
}

/** Port of `_ScanDirectoriesPanel` — projects grouped per scan directory. */
const directoryCards = computed<DirectoryCard[]>(() =>
  store.directories.map((directory) => {
    const projects = store.projects
      .filter((project) => containsPath(directory.path, project.path))
      .toSorted((a, b) => compareLowercase(a.path, b.path));
    const overrideProjectCount = projects.filter(hasOverrideRisk).length;
    return {
      directory,
      projects,
      projectCount: projects.length,
      overrideProjectCount,
      summary: directoryScanSummary(directory.enabled, projects.length, overrideProjectCount),
    };
  }),
);

/** Port of `_watchPaths` — Dart watches `$HOME/.config/mise/config.toml` too;
 * the web layer discovers HOME best-effort inside the store. */
const expandedDirectories = ref<Set<string>>(new Set());
const addDialogOpen = ref(false);
const addPathInput = ref("");
const pendingRiskPath = ref("");
const riskDialog = ref<ScanDirectoryRisk | null>(null);
const removeDialog = ref<ScanDirectoryRecord | null>(null);

const feedbackNotice = computed<InlineNotice | null>(() =>
  store.feedback
    ? { title: "提示", message: store.feedback, level: "info", commandPreview: null }
    : null,
);

function directoryDetailSubtitle(card: DirectoryCard): string {
  return card.overrideProjectCount > 0
    ? `${card.projectCount} 个 mise 项目，${card.overrideProjectCount} 个存在覆盖`
    : `${card.projectCount} 个 mise 项目，暂无版本覆盖`;
}

// ---------------------------------------------------------------------------
// Interactions.
// ---------------------------------------------------------------------------

function refresh(): void {
  void store.refresh();
}

function dismissFeedback(): void {
  store.setFeedback(null);
}

function openAddDialog(): void {
  addPathInput.value = "";
  addDialogOpen.value = true;
}

function closeAddDialog(): void {
  addDialogOpen.value = false;
}

/** Port note: the Dart page opens the OS directory picker (file_selector with
 * a macOS osascript fallback). The Tauri build does not ship a dialog plugin
 * yet, so surface the original picker-failure copy instead. */
function browseLocalDirectory(): void {
  store.setFeedback("目录选择器暂时不可用，请手动输入路径。");
}

async function submitDirectory(rawPath: string, riskConfirmed: boolean): Promise<void> {
  try {
    const outcome = await store.submitDirectory(rawPath, { riskConfirmed });
    if (outcome.kind === "risk") {
      pendingRiskPath.value = rawPath;
      riskDialog.value = outcome.risk;
    }
  } catch {
    store.setFeedback("添加扫描目录失败，请稍后重试。");
  }
}

async function confirmAddDirectory(): Promise<void> {
  const rawPath = addPathInput.value.trim();
  if (!rawPath) {
    return;
  }
  addDialogOpen.value = false;
  await submitDirectory(rawPath, false);
}

function confirmRisk(): void {
  const rawPath = pendingRiskPath.value;
  riskDialog.value = null;
  pendingRiskPath.value = "";
  if (rawPath) {
    void submitDirectory(rawPath, true);
  }
}

function cancelRisk(): void {
  riskDialog.value = null;
  pendingRiskPath.value = "";
}

function requestRemove(directory: ScanDirectoryRecord): void {
  removeDialog.value = directory;
}

function cancelRemove(): void {
  removeDialog.value = null;
}

async function confirmRemove(): Promise<void> {
  const directory = removeDialog.value;
  removeDialog.value = null;
  if (!directory) {
    return;
  }
  try {
    await store.removeDirectory(directory);
  } catch {
    store.setFeedback("删除扫描目录失败，请稍后重试。");
  }
}

async function toggleDirectory(card: DirectoryCard): Promise<void> {
  try {
    await store.toggleDirectory(card.directory, !card.directory.enabled);
  } catch {
    store.setFeedback("更新扫描目录状态失败，请稍后重试。");
  }
}

async function copyProjectPath(path: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(path);
    store.setFeedback("项目路径已复制。");
  } catch {
    store.setFeedback("复制失败，请手动复制路径。");
  }
}

function isOverridden(binding: ProjectToolBinding): boolean {
  return bindingOverridesGlobal(binding);
}

function toggleExpanded(path: string): void {
  const next = new Set(expandedDirectories.value);
  if (next.has(path)) {
    next.delete(path);
  } else {
    next.add(path);
  }
  expandedDirectories.value = next;
}

// ---------------------------------------------------------------------------
// Lifecycle: initial load + config-watcher auto refresh (port of
// `_ProjectsAutoRefresh`).
// ---------------------------------------------------------------------------

void store.loadCoverage();

let unlistenConfigChanged: (() => void) | null = null;

onConfigChanged(() => {
  void store.loadCoverage({ silent: true });
})
  .then((unlisten) => {
    unlistenConfigChanged = unlisten;
  })
  .catch(() => {
    // Event channel unavailable (e.g. outside Tauri) — manual refresh still works.
  });

watch(
  () => store.watchPaths,
  (paths) => {
    void miseApi.watchConfigPaths(paths).catch(() => {
      // Watcher registration is best-effort; coverage reloads stay manual.
    });
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  unlistenConfigChanged?.();
  unlistenConfigChanged = null;
});
</script>

<template>
  <section class="flex flex-col gap-5">
    <!-- Page header (port of AppPageScaffold title/description/actions). -->
    <header class="flex flex-wrap items-start justify-between gap-4">
      <div class="min-w-0">
        <h2 class="app-heading text-xl text-ink-1">项目覆盖</h2>
        <p class="mt-2 max-w-2xl text-sm leading-relaxed text-ink-2">
          管理扫描目录，只显示覆盖了全局版本的项目和版本差异。
        </p>
      </div>
      <button type="button" class="app-button flex items-center gap-2" @click="refresh">
        <AppIcon name="refresh" class="size-4" :class="{ 'animate-spin': store.scanning }" />
        {{ store.scanning ? "扫描中..." : "重新扫描" }}
      </button>
    </header>

    <AsyncStateView :loading="store.loading" :error="store.error">
      <div class="flex flex-col gap-4">
        <InlineNoticeBar
          v-if="feedbackNotice"
          :notice="feedbackNotice"
          action-label="知道了"
          @action="dismissFeedback"
        />

        <div class="flex flex-col gap-[18px] xl:flex-row xl:items-start">
          <!-- 扫描范围 -->
          <div class="app-panel w-full shrink-0 p-[18px] xl:w-[350px]">
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div class="min-w-0">
                <h3 class="app-heading text-lg text-ink-1">扫描范围</h3>
                <p class="mt-2 text-sm leading-relaxed text-ink-2">
                  添加工作区目录后，应用会在其中查找 mise 项目和项目级版本覆盖。
                </p>
              </div>
              <div class="flex flex-wrap items-center gap-2.5">
                <span
                  v-if="store.directories.length > 0"
                  class="flex h-10 items-center gap-2 rounded-2xl border border-line/40 bg-panel-raised/45 px-3 text-xs font-bold text-ink-2"
                >
                  <AppIcon name="folderCopy" class="size-4" />
                  {{ store.directories.length }} 个目录
                </span>
                <button
                  type="button"
                  class="app-button flex items-center gap-2"
                  @click="openAddDialog"
                >
                  <AppIcon name="folderPlus" class="size-4" />
                  添加目录
                </button>
              </div>
            </div>

            <div
              v-if="store.directories.length === 0"
              class="mt-[18px] rounded-2xl border border-line/35 bg-panel-raised/25 p-[18px]"
            >
              <div
                class="flex size-[42px] items-center justify-center rounded-2xl border border-info/25 bg-info/10 text-info"
              >
                <AppIcon name="folderOpen" class="size-5" />
              </div>
              <p class="mt-3 font-bold text-ink-1">还没有扫描目录</p>
              <p class="mt-1 text-sm leading-relaxed text-ink-2">
                添加一个工作区目录后，就可以开始扫描项目覆盖。
              </p>
              <button
                type="button"
                class="app-button-secondary mt-3.5 flex items-center gap-2"
                @click="openAddDialog"
              >
                <AppIcon name="plus" class="size-4" />
                添加第一个目录
              </button>
            </div>

            <div v-else class="mt-[18px] flex flex-col gap-2.5">
              <article
                v-for="card in directoryCards"
                :key="card.directory.path"
                class="rounded-2xl border border-line/35 bg-panel-raised/30 p-4"
              >
                <div class="flex items-start justify-between gap-3">
                  <div class="min-w-0">
                    <p class="truncate text-base font-bold text-ink-1">
                      {{ pathBasename(card.directory.path) }}
                    </p>
                    <p class="mt-1.5 break-all font-mono text-xs leading-relaxed text-ink-2">
                      {{ card.directory.path }}
                    </p>
                  </div>
                  <span
                    class="flex shrink-0 items-center gap-1.5 text-xs font-bold"
                    :style="{
                      color: card.directory.enabled ? 'var(--accent)' : 'var(--ink-2)',
                    }"
                  >
                    <span
                      class="size-[7px] rounded-full"
                      :style="{
                        backgroundColor: card.directory.enabled ? 'var(--accent)' : 'var(--ink-2)',
                      }"
                    />
                    {{ card.directory.enabled ? "扫描中" : "已暂停" }}
                  </span>
                </div>

                <!-- Directory summary banner (port of `_DirectorySummaryBanner`). -->
                <div
                  class="mt-3 flex items-start gap-2.5 rounded-xl border px-3 py-2.5"
                  :style="summaryBannerStyle(card.summary)"
                >
                  <AppIcon :name="card.summary.icon" class="mt-0.5 size-[18px] shrink-0" />
                  <p
                    class="text-[13px] font-bold leading-snug"
                    :class="card.summary.level === 'info' ? 'text-ink-2' : 'text-ink-1'"
                  >
                    {{ card.summary.message }}
                  </p>
                </div>

                <!-- Per-directory project details (port of `_DirectoryProjectDetails`). -->
                <div
                  v-if="card.projectCount > 0"
                  class="mt-2.5 overflow-hidden rounded-xl border border-line/30 bg-panel-raised/15"
                >
                  <button
                    type="button"
                    class="flex w-full items-center justify-between gap-2 px-2.5 py-2 text-left"
                    @click="toggleExpanded(card.directory.path)"
                  >
                    <span class="min-w-0">
                      <span class="block text-sm font-bold text-ink-1">查看项目明细</span>
                      <span
                        class="mt-0.5 block text-xs font-semibold"
                        :class="card.overrideProjectCount > 0 ? 'text-warning' : 'text-ink-2'"
                      >
                        {{ directoryDetailSubtitle(card) }}
                      </span>
                    </span>
                    <AppIcon
                      name="chevronDown"
                      class="size-4 shrink-0 text-ink-2 transition-transform"
                      :class="{ 'rotate-180': expandedDirectories.has(card.directory.path) }"
                    />
                  </button>
                  <div
                    v-show="expandedDirectories.has(card.directory.path)"
                    class="border-t border-line/35 px-2.5 pb-1.5"
                  >
                    <div
                      v-for="project in card.projects"
                      :key="project.path"
                      class="border-b border-line/25 py-2.5 last:border-b-0"
                    >
                      <div class="flex items-start justify-between gap-2">
                        <div class="min-w-0">
                          <p class="text-sm font-bold text-ink-1">{{ project.name }}</p>
                          <p class="mt-1 break-all text-xs leading-relaxed text-ink-2">
                            {{ project.path }}
                          </p>
                        </div>
                        <button
                          type="button"
                          class="shrink-0 rounded-lg p-1.5 text-ink-2 transition-colors hover:bg-info/10 hover:text-info"
                          title="复制路径"
                          @click="copyProjectPath(project.path)"
                        >
                          <AppIcon name="copy" class="size-[18px]" />
                        </button>
                      </div>
                      <div
                        v-if="project.environment || project.notes"
                        class="mt-2 flex flex-col gap-1.5"
                      >
                        <span
                          v-if="project.environment"
                          class="inline-flex w-fit items-center gap-1.5 rounded-lg border border-line/40 bg-panel-muted px-2 py-1 text-xs font-semibold text-ink-2"
                        >
                          <AppIcon name="activity" class="size-3.5" />
                          {{ project.environment }}
                        </span>
                        <p v-if="project.notes" class="text-xs leading-relaxed text-ink-2">
                          {{ project.notes }}
                        </p>
                      </div>
                      <!-- Tool bindings: project vs global version comparison. -->
                      <div v-if="project.bindings.length > 0" class="mt-2 overflow-x-auto">
                        <div class="min-w-[540px]">
                          <div
                            class="grid grid-cols-[110px_120px_120px_minmax(140px,1fr)_96px] gap-x-3 pb-1 text-xs font-bold text-ink-2"
                          >
                            <span>工具</span>
                            <span>项目版本</span>
                            <span>全局版本</span>
                            <span>来源</span>
                            <span class="text-right">覆盖</span>
                          </div>
                          <div
                            v-for="binding in project.bindings"
                            :key="binding.name"
                            class="grid grid-cols-[110px_120px_120px_minmax(140px,1fr)_96px] items-center gap-x-3 border-t border-line/25 py-1.5 text-xs"
                          >
                            <span class="truncate font-mono font-semibold text-ink-1">
                              {{ binding.name }}
                            </span>
                            <span
                              :class="
                                isOverridden(binding)
                                  ? 'font-bold text-warning'
                                  : 'font-medium text-ink-1'
                              "
                            >
                              {{ binding.projectVersion || "—" }}
                            </span>
                            <span class="font-medium text-ink-2">
                              {{ binding.globalVersion || "—" }}
                            </span>
                            <span class="truncate font-mono text-ink-2" :title="binding.source">
                              {{ binding.source || "—" }}
                            </span>
                            <span class="text-right">
                              <StatusBadge
                                v-if="isOverridden(binding)"
                                label="覆盖全局"
                                level="warning"
                              />
                            </span>
                          </div>
                        </div>
                      </div>
                    </div>
                  </div>
                </div>

                <div class="mt-2.5 flex items-center justify-between gap-2">
                  <button
                    type="button"
                    class="flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-sm font-semibold text-ink-2 transition-colors hover:bg-info/10 hover:text-info"
                    @click="toggleDirectory(card)"
                  >
                    <AppIcon
                      :name="card.directory.enabled ? 'minusCircle' : 'plusCircle'"
                      class="size-[18px]"
                    />
                    {{ card.directory.enabled ? "暂停扫描" : "启用扫描" }}
                  </button>
                  <button
                    type="button"
                    class="grid size-9 place-items-center rounded-lg border border-danger/40 bg-danger/10 text-danger transition-colors hover:border-danger/60 hover:bg-danger/20"
                    title="删除扫描目录"
                    @click="requestRemove(card.directory)"
                  >
                    <AppIcon name="trash" class="size-[18px]" />
                  </button>
                </div>
              </article>
            </div>
          </div>

          <!-- 覆盖项目 -->
          <div class="app-panel min-w-0 flex-1 p-6">
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div class="min-w-0">
                <h3 class="app-heading text-lg text-ink-1">覆盖项目</h3>
                <p class="mt-2 text-sm leading-relaxed text-ink-2">
                  只列出项目版本和全局版本不一致的条目。
                </p>
              </div>
              <StatusBadge
                v-if="store.overrideRows.length > 0"
                :label="`${store.overrideRows.length} 项`"
                level="warning"
              />
            </div>

            <div
              v-if="store.overrideRows.length === 0"
              class="mt-[18px] rounded-2xl border border-line bg-bg-soft/80 p-[18px] text-sm text-ink-2"
            >
              暂无项目覆盖全局版本
            </div>
            <div v-else class="mt-[18px] overflow-x-auto">
              <div class="min-w-[980px]">
                <!-- Overrides table header (port of `_OverridesTableHeader`). -->
                <div
                  class="grid grid-cols-[260px_120px_170px_170px_260px] gap-x-2 rounded-2xl border border-line bg-bg-soft/80 px-3.5 py-3 text-xs font-bold text-ink-2"
                >
                  <span>项目</span>
                  <span>工具</span>
                  <span>项目版本</span>
                  <span>全局版本</span>
                  <span>扫描目录</span>
                </div>
                <div class="mt-3 flex flex-col gap-3">
                  <!-- Row (port of `_OverridesTableRow`). -->
                  <div
                    v-for="row in store.overrideRows"
                    :key="`${row.projectPath}:${row.tool}`"
                    class="grid grid-cols-[260px_120px_170px_170px_260px] items-start gap-x-2 rounded-2xl border border-warning/25 bg-warning/10 px-3.5 py-3.5"
                  >
                    <div class="min-w-0">
                      <p class="truncate font-bold text-ink-1">{{ row.projectName }}</p>
                      <p class="mt-1.5 break-all text-xs leading-snug text-ink-2">
                        {{ row.projectPath }}
                      </p>
                    </div>
                    <span class="font-medium text-ink-1">{{ row.tool }}</span>
                    <span class="font-bold text-warning">{{ row.projectVersion }}</span>
                    <span class="font-medium text-ink-1">{{ row.globalVersion }}</span>
                    <div class="min-w-0">
                      <p class="truncate font-bold text-ink-1">{{ row.scanRootName }}</p>
                      <p class="mt-1.5 break-all text-xs leading-snug text-ink-2">
                        {{ row.scanRootPath }}
                      </p>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </AsyncStateView>

    <Teleport to="body">
      <!-- 添加扫描目录 (port of `_AddScanDirectoryDialog`). -->
      <div
        v-if="addDialogOpen"
        class="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-6"
        @click.self="closeAddDialog"
      >
        <div class="app-panel w-full max-w-[520px] p-6 shadow-2xl">
          <h3 class="app-heading text-lg text-ink-1">添加扫描目录</h3>
          <p class="mt-3 text-sm leading-relaxed text-ink-2">
            输入要扫描的目录路径。应用会在目录内递归查找 `mise.toml` 和常见版本文件。
          </p>
          <label class="mt-4 block text-xs font-bold text-ink-2" for="projects-add-directory-input">
            目录路径
          </label>
          <input
            id="projects-add-directory-input"
            v-model="addPathInput"
            type="text"
            autofocus
            class="app-input mt-1.5 w-full"
            placeholder="/Users/you/Projects"
            @keydown.enter.prevent="confirmAddDirectory"
          />
          <div class="mt-3">
            <button
              type="button"
              class="app-button-secondary flex items-center gap-2"
              @click="browseLocalDirectory"
            >
              <AppIcon name="folderOpen" class="size-4" />
              浏览本地目录
            </button>
          </div>
          <div class="mt-6 flex justify-end gap-3">
            <button type="button" class="app-button-secondary" @click="closeAddDialog">取消</button>
            <button
              type="button"
              class="app-button"
              :disabled="addPathInput.trim() === ''"
              @click="confirmAddDirectory"
            >
              添加
            </button>
          </div>
        </div>
      </div>

      <!-- 确认扫描范围 (port of `_confirmRiskyScanDirectory`). -->
      <div
        v-if="riskDialog"
        class="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-6"
        @click.self="cancelRisk"
      >
        <div class="app-panel w-full max-w-[480px] p-6 shadow-2xl">
          <h3 class="app-heading text-lg text-ink-1">确认扫描范围</h3>
          <p class="mt-3 text-sm leading-relaxed text-ink-1">{{ riskDialog.message }}</p>
          <p
            class="mt-3 rounded-xl border p-3 font-mono text-xs leading-relaxed"
            :style="{
              color: 'var(--ink-1)',
              backgroundColor: 'color-mix(in srgb, var(--warning) 12%, transparent)',
              borderColor: 'color-mix(in srgb, var(--warning) 36%, transparent)',
            }"
          >
            {{ riskDialog.path }}
          </p>
          <p class="mt-3 text-sm leading-relaxed text-ink-2">
            这会递归扫描大量目录，可能明显拖慢应用或触发系统权限提示。通常建议选择具体的项目工作区，例如
            ~/Projects。
          </p>
          <div class="mt-6 flex justify-end gap-3">
            <button type="button" class="app-button-secondary" @click="cancelRisk">重新选择</button>
            <button
              type="button"
              class="rounded-[18px] px-4 py-2.5 text-sm font-bold text-white"
              :style="{ backgroundColor: 'var(--warning)' }"
              @click="confirmRisk"
            >
              仍然添加
            </button>
          </div>
        </div>
      </div>

      <!-- 删除扫描目录 (port of `_handleRemoveDirectory` dialog). -->
      <div
        v-if="removeDialog"
        class="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-6"
        @click.self="cancelRemove"
      >
        <div class="app-panel w-full max-w-[440px] p-6 shadow-2xl">
          <h3 class="app-heading text-lg text-ink-1">删除扫描目录</h3>
          <p class="mt-3 break-all text-sm leading-relaxed text-ink-1">
            不再扫描 {{ removeDialog.path }}？
          </p>
          <div class="mt-6 flex justify-end gap-3">
            <button type="button" class="app-button-secondary" @click="cancelRemove">取消</button>
            <button
              type="button"
              class="rounded-[18px] px-4 py-2.5 text-sm font-bold text-white"
              :style="{ backgroundColor: 'var(--danger)' }"
              @click="confirmRemove"
            >
              删除
            </button>
          </div>
        </div>
      </div>
    </Teleport>
  </section>
</template>
