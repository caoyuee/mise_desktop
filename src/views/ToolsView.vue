<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import AsyncStateView from "../components/AsyncStateView.vue";
import CommandPreview from "../components/CommandPreview.vue";
import InlineNoticeBar from "../components/InlineNoticeBar.vue";
import {
  affectedFilesForToolCommand,
  progressStepLabel,
  progressValue,
  useToolsStore,
  type ActionPreviewData,
} from "../stores/tools";
import type {
  HealthLevel,
  HistoryEntry,
  InlineNotice,
  ToolCommandAction,
  ToolRecord,
  ToolVersionRecord,
} from "../lib/mise";
import { fuzzyMatch, highlightMatches } from "../utils/fuzzy";

const store = useToolsStore();

// ---------------------------------------------------------------------------
// Issue #17: client-side fuzzy filter over the displayed tool list.
// ---------------------------------------------------------------------------

const toolQuery = ref("");

const filteredTools = computed<ToolRecord[]>(() => {
  const query = toolQuery.value.trim();
  if (query.length === 0) {
    return store.displayTools;
  }
  return store.displayTools.filter(
    (tool) => fuzzyMatch(query, tool.name) || fuzzyMatch(query, tool.id),
  );
});

// ---------------------------------------------------------------------------
// Issue #18: the detail workspace renders immediately from local store data;
// only the remote-candidates region owns async loading / failure states, so
// installed versions never wait on network data.
// ---------------------------------------------------------------------------

function remoteRegionLoading(tool: ToolRecord): boolean {
  return store.loadingToolIds.has(tool.id);
}

function remoteRegionFailed(tool: ToolRecord): boolean {
  return store.failedToolIds.has(tool.id);
}

function remoteFailureNotice(): InlineNotice {
  return {
    title: "远程版本读取失败",
    message: "可能是网络暂时不可用，或 mise 数据源无响应。已安装版本不受影响，可点击重试。",
    level: "warning",
    commandPreview: null,
  };
}

// ---------------------------------------------------------------------------
// Page-level dialog state (Dart: page state + showActionPreviewDialog flow)
// ---------------------------------------------------------------------------

const previewData = ref<ActionPreviewData | null>(null);

const installDialogOpen = ref(false);
const installToolText = ref("");
const installVersionText = ref("");
const versionFocused = ref(false);
const versionSuggestions = ref<string[]>([]);
const versionLookupMessage = ref<string | null>(null);
const versionLookupLoading = ref(false);
let lookupToken = 0;
let lookupTimer: ReturnType<typeof setTimeout> | null = null;

const suggestionsVisible = computed(
  () =>
    versionFocused.value &&
    (versionLookupLoading.value ||
      versionSuggestions.value.length > 0 ||
      versionLookupMessage.value !== null),
);

const runningAction = computed(() => store.activeAction);
const runningLogs = computed(() =>
  runningAction.value ? [...runningAction.value.logs].toReversed() : [],
);
const runningProgress = computed(() =>
  runningAction.value ? progressValue(runningAction.value) : null,
);
const runningStepLabel = computed(() =>
  runningAction.value ? progressStepLabel(runningAction.value) : "",
);

onMounted(() => {
  if (store.tools.length === 0) {
    void store.loadTools();
  }
});

// ---------------------------------------------------------------------------
// Presentation helpers
// ---------------------------------------------------------------------------

function levelColor(level: HealthLevel): string {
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
}

function latestListValue(tool: ToolRecord): string {
  if (store.loadingToolIds.has(tool.id)) {
    return "加载中...";
  }
  if (store.failedToolIds.has(tool.id)) {
    return "读取失败";
  }
  if (!store.requestedToolIds.has(tool.id)) {
    return "点击查看";
  }
  if (tool.remoteState === "unavailable") {
    return "未获取";
  }
  return tool.latestStableVersion;
}

function hasActiveVersion(tool: ToolRecord): boolean {
  return tool.installedVersions.some((version) => version.isActive);
}

function quickActionPreview(action: ToolCommandAction): ActionPreviewData {
  return {
    title: action.label,
    summary: action.summary,
    command: action.command,
    level: action.level,
    affectedFiles: [],
    impactScope: [],
    riskNotes: [],
    confirmLabel: "确认执行",
  };
}

function heroLatestLabel(tool: ToolRecord): string {
  switch (tool.remoteState) {
    case "pending":
      return "读取中";
    case "unavailable":
      return "未获取";
    case "ready":
      return tool.latestStableVersion;
  }
}

function recommendedVersion(tool: ToolRecord): ToolVersionRecord | null {
  return tool.remoteVersions.find((version) => version.isRecommended) ?? null;
}

function upgradeVersion(tool: ToolRecord): ToolVersionRecord | null {
  if (tool.updateVersion === null) {
    return null;
  }
  return recommendedVersion(tool);
}

function versionStatusLabel(version: ToolVersionRecord): string | null {
  if (version.isActive) {
    return "当前使用";
  }
  if (version.isRecommended) {
    return "推荐升级";
  }
  if (version.isAlias) {
    return "别名映射";
  }
  return null;
}

function versionStatusLevel(version: ToolVersionRecord): HealthLevel {
  if (version.isActive) {
    return "healthy";
  }
  if (version.isRecommended) {
    return "info";
  }
  return version.level;
}

function canRetryRemoteNotice(tool: ToolRecord, notice: InlineNotice): boolean {
  return tool.remoteState === "unavailable" && notice.title.includes("远端目录暂时不可用");
}

// ---------------------------------------------------------------------------
// Action preview builders
// ---------------------------------------------------------------------------

function openPreview(data: ActionPreviewData | Promise<ActionPreviewData>) {
  void Promise.resolve(data).then((value) => {
    previewData.value = value;
  });
}

async function upgradeAction(
  tool: ToolRecord,
  version: ToolVersionRecord,
): Promise<ActionPreviewData> {
  return {
    title: `升级 ${tool.name} 到 ${version.version}`,
    summary: "会先安装新版本，再切换到这个版本。",
    command: version.commandPreview,
    level: "healthy",
    affectedFiles: await affectedFilesForToolCommand(version.commandPreview),
    impactScope: ["会新增本地已安装版本。", "默认使用的版本会切换到新版本。"],
    riskNotes: ["升级时需要访问网络，过程可能会持续一段时间。"],
    confirmLabel: "确认升级",
  };
}

async function uninstallToolAction(tool: ToolRecord): Promise<ActionPreviewData> {
  return {
    title: `卸载 ${tool.name}`,
    summary: "会卸载这个工具的全部本机版本，并把全局默认配置中的对应条目移除。",
    command: `mise uninstall ${tool.id} --all\nmise use --global --remove ${tool.id}`,
    level: "warning",
    affectedFiles: await affectedFilesForToolCommand(
      `mise uninstall ${tool.id} --all\nmise use --global --remove ${tool.id}`,
    ),
    impactScope: [
      "会移除本地全部已安装版本。",
      "全局默认配置中的对应条目会被移除。",
      "项目里仍然引用这个工具的配置需要手动调整。",
    ],
    riskNotes: ["卸载会影响所有继续依赖这个工具的项目，请先确认没有项目还在使用它。"],
    confirmLabel: "确认卸载",
  };
}

async function switchVersionAction(version: ToolVersionRecord): Promise<ActionPreviewData> {
  return {
    title: `切换到 ${version.version}`,
    summary: "这个版本已经在本机安装，确认后会开始版本切换。",
    command: version.commandPreview,
    level: "info",
    affectedFiles: await affectedFilesForToolCommand(version.commandPreview),
    impactScope: ["当前工具的默认激活版本会变化。", "相关项目的解析结果可能随之更新。"],
    riskNotes: ["切换前请先确认是否有项目级版本覆盖。"],
    confirmLabel: "确认切换",
  };
}

async function installVersionAction(
  tool: ToolRecord,
  version: ToolVersionRecord,
): Promise<ActionPreviewData> {
  const willUpgrade = tool.updateVersion !== null;
  return {
    title: `安装 ${version.version}`,
    summary: "这个版本还没安装到本机，确认后会开始安装。",
    command: version.commandPreview,
    level: willUpgrade ? "healthy" : "info",
    affectedFiles: await affectedFilesForToolCommand(version.commandPreview),
    impactScope: ["会新增本地已安装版本记录。", "如果接着激活，当前版本来源也可能改变。"],
    riskNotes: ["安装时会访问网络，并更新本地缓存。"],
    confirmLabel: willUpgrade ? "确认升级" : "确认安装",
  };
}

async function uninstallVersionAction(
  tool: ToolRecord,
  version: ToolVersionRecord,
): Promise<ActionPreviewData> {
  return {
    title: `卸载 ${tool.name} ${version.version}`,
    summary: "只卸载这个具体版本，不会改动全局或项目里的版本配置。",
    command: version.commandPreview,
    level: "info",
    affectedFiles: await affectedFilesForToolCommand(version.commandPreview),
    impactScope: ["只移除这个具体版本的本地安装记录。", "全局和项目配置不会被自动修改。"],
    riskNotes: [
      "如果这个版本是当前激活版本，卸载后需要手动切换到其他已安装版本。",
      "确认没有项目锁定这个版本后再执行。",
    ],
    confirmLabel: "确认卸载版本",
  };
}

async function installNewToolAction(toolName: string, version: string): Promise<ActionPreviewData> {
  const command = `mise install ${toolName}@${version}\nmise use --global ${toolName}@${version}`;
  return {
    title: `安装 ${toolName}@${version}`,
    summary: "会先安装这个版本，再把它写成全局默认版本。",
    command,
    level: "info",
    affectedFiles: await affectedFilesForToolCommand(command),
    impactScope: ["会改变全局默认工具版本。", "安装完成后会自动刷新工具页与总览页数据。"],
    riskNotes: [
      "安装时需要访问网络，过程可能会持续一段时间。",
      "如果版本号无效，安装会失败，失败结果会记录到最近操作。",
    ],
    confirmLabel: "确认安装",
  };
}

// ---------------------------------------------------------------------------
// Dialog interactions
// ---------------------------------------------------------------------------

function confirmPreview() {
  const data = previewData.value;
  previewData.value = null;
  if (data) {
    void store.executeAction(data);
  }
}

function cancelPreview() {
  const data = previewData.value;
  previewData.value = null;
  if (data && data.confirmLabel) {
    store.recordActionCancellation(data);
  }
}

async function copyCommand(command: string) {
  try {
    await navigator.clipboard.writeText(command);
    store.showFeedback("已复制实际 CLI 命令。");
  } catch {
    store.showFeedback("复制失败，请手动复制。");
  }
}

// Install dialog: tool text lookup with 350ms debounce + stale-token guard.
watch(installToolText, () => scheduleVersionLookup());

function scheduleVersionLookup() {
  const tool = installToolText.value.trim();
  const token = lookupToken + 1;
  lookupToken = token;

  if (lookupTimer !== null) {
    clearTimeout(lookupTimer);
    lookupTimer = null;
  }

  versionSuggestions.value = [];
  if (tool.length === 0) {
    versionLookupMessage.value = null;
    versionLookupLoading.value = false;
    return;
  }
  versionLookupMessage.value = "正在读取远端版本...";
  versionLookupLoading.value = true;
  lookupTimer = setTimeout(() => {
    lookupTimer = null;
    void loadRemoteVersions(token);
  }, 350);
}

async function loadRemoteVersions(token: number) {
  const tool = installToolText.value.trim();
  if (tool.length === 0) {
    if (token === lookupToken) {
      versionLookupLoading.value = false;
      versionSuggestions.value = [];
      versionLookupMessage.value = null;
    }
    return;
  }

  versionLookupLoading.value = true;
  versionLookupMessage.value = null;
  try {
    const selected = await store.fetchRemoteVersionSuggestions(tool);
    if (token !== lookupToken) {
      return;
    }
    versionLookupLoading.value = false;
    versionSuggestions.value = selected;
    versionLookupMessage.value = selected.length === 0 ? "没有拉到可选版本，仍可手动输入。" : null;
  } catch {
    if (token !== lookupToken) {
      return;
    }
    versionLookupLoading.value = false;
    versionSuggestions.value = [];
    versionLookupMessage.value = "远端版本读取失败，仍可手动输入版本号。";
  }
}

function selectSuggestion(version: string) {
  installVersionText.value = version;
  versionFocused.value = false;
}

function submitInstall() {
  const tool = installToolText.value.trim();
  const version = installVersionText.value.trim();
  if (tool.length === 0 || version.length === 0) {
    store.showFeedback("请先填写工具名和版本号。");
    return;
  }
  closeInstallDialog();
  openPreview(installNewToolAction(tool, version));
}

function closeInstallDialog() {
  installDialogOpen.value = false;
  installToolText.value = "";
  installVersionText.value = "";
  versionFocused.value = false;
  versionSuggestions.value = [];
  versionLookupMessage.value = null;
  versionLookupLoading.value = false;
  if (lookupTimer !== null) {
    clearTimeout(lookupTimer);
    lookupTimer = null;
  }
  lookupToken += 1;
}

// Failure dialog helpers.
function historyStatusLabel(entry: HistoryEntry): string {
  if (entry.status === "canceled") {
    return "用户取消";
  }
  if (entry.status === "failure") {
    return entry.exitCode === -1 ? "执行异常" : "CLI 失败";
  }
  return "执行成功";
}

function isFailureEntry(entry: HistoryEntry): boolean {
  return entry.status === "failure" || (entry.exitCode !== null && entry.exitCode !== 0);
}

const failureStatusColor = computed(() =>
  store.failureEntry && isFailureEntry(store.failureEntry) ? "var(--warning)" : "var(--accent)",
);

function contextLine(entry: HistoryEntry): string {
  const parts = [entry.timestamp];
  if (entry.exitCode !== null) {
    parts.push(`exit ${entry.exitCode}`);
  }
  if (entry.durationMs !== null) {
    parts.push(`${entry.durationMs}ms`);
  }
  return parts.join("  ·  ");
}
</script>

<template>
  <section class="mx-auto flex w-full max-w-[1180px] flex-col">
    <!-- Page header (AppPageScaffold header + actions) -->
    <div class="flex flex-wrap items-center justify-between gap-4">
      <div class="max-w-[720px]">
        <h2 class="app-heading text-[32px] leading-tight text-ink-1">工具版本</h2>
        <p class="mt-2 text-[15px] leading-relaxed text-ink-2">
          按工具查看当前版本，并在需要时升级或卸载。
        </p>
      </div>
      <div class="flex flex-wrap items-center gap-3">
        <button
          type="button"
          class="app-button-secondary inline-flex items-center gap-2 disabled:cursor-not-allowed disabled:opacity-55"
          :disabled="store.refreshing"
          @click="store.refreshTools()"
        >
          <span
            v-if="store.refreshing"
            class="h-4 w-4 animate-spin rounded-full border-2 border-line-strong border-t-accent"
          />
          {{ store.refreshing ? "刷新中..." : "刷新状态" }}
        </button>
        <button
          type="button"
          class="app-button inline-flex items-center gap-2"
          @click="installDialogOpen = true"
        >
          安装工具
        </button>
      </div>
    </div>
    <div class="my-6 h-px w-full bg-line/40" />

    <AsyncStateView :loading="store.toolsLoading" :error="store.toolsError">
      <!-- Tool list (Dart _ToolList / _ToolListItem) -->
      <div class="app-panel p-6">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div class="min-w-0">
            <h3 class="app-heading text-xl text-ink-1">已安装</h3>
            <p class="mt-1 text-sm text-ink-2">按工具查看当前版本，并按需加载可升级信息。</p>
          </div>
          <input
            v-model="toolQuery"
            type="text"
            class="app-input w-full max-w-[240px]"
            placeholder="搜索工具…"
          />
        </div>

        <div class="mt-5 flex flex-col gap-3">
          <div v-for="(tool, index) in filteredTools" :key="tool.id" class="flex flex-col">
            <button
              type="button"
              class="w-full cursor-pointer rounded-[22px] p-4 text-left transition-colors"
              :class="
                store.selectedToolId === tool.id
                  ? 'bg-info/10'
                  : 'bg-panel-raised/84 hover:bg-hover'
              "
              @click="store.selectTool(tool.id)"
            >
              <div class="flex flex-wrap items-center justify-between gap-3">
                <div class="min-w-0">
                  <p class="truncate text-[17px] font-bold text-ink-1">
                    <span
                      v-for="(segment, segmentIndex) in highlightMatches(tool.name, toolQuery)"
                      :key="segmentIndex"
                      :class="{ 'text-info': segment.hit }"
                      >{{ segment.text }}</span
                    >
                  </p>
                  <p class="mt-1 text-xs text-ink-2">{{ tool.category }}</p>
                  <p class="mt-1 max-w-full truncate text-[11px] text-ink-2">
                    已装 {{ tool.installedVersions.length }} 个版本 · 请求版本
                    {{ tool.requestedVersion || "—" }} · 来源 {{ tool.source || "—" }}
                  </p>
                </div>
                <div class="flex flex-wrap items-center gap-2 font-mono text-xs text-ink-2">
                  <span
                    v-if="tool.updateVersion"
                    class="rounded-full px-3 py-2 font-sans font-bold text-info"
                    :style="{ backgroundColor: 'color-mix(in srgb, var(--info) 14%, transparent)' }"
                  >
                    可升级 {{ tool.updateVersion }}
                  </span>
                  <span class="rounded-full bg-bg-soft px-3 py-2">
                    {{ hasActiveVersion(tool) ? "当前" : "已装" }}: {{ tool.activeVersion }}
                  </span>
                  <span class="rounded-full bg-bg-soft px-3 py-2"
                    >最新: {{ latestListValue(tool) }}</span
                  >
                </div>
              </div>
            </button>

            <Transition name="accordion">
              <div v-if="store.selectedToolId === tool.id" class="pb-5 pt-3">
                <!-- Detail workspace (issue #18: renders immediately from
                     local store data; only the remote section is async). -->
                <div class="flex flex-col gap-4">
                  <!-- Hero panel -->
                  <div class="rounded-[20px] border border-line/36 bg-panel-raised/36 p-[18px]">
                    <div class="flex flex-wrap items-center justify-between gap-3">
                      <div class="flex flex-wrap items-center gap-2">
                        <span
                          class="rounded-full bg-bg-soft px-3 py-2 text-xs font-semibold text-ink-1"
                        >
                          当前 {{ tool.activeVersion }}
                        </span>
                        <span
                          class="rounded-full bg-bg-soft px-3 py-2 text-xs font-semibold"
                          :style="{ color: levelColor(tool.level) }"
                        >
                          最新稳定版 {{ heroLatestLabel(tool) }}
                        </span>
                      </div>
                      <div class="flex flex-wrap items-center gap-2">
                        <button
                          v-if="upgradeVersion(tool)"
                          type="button"
                          class="app-button inline-flex items-center gap-2 text-sm"
                          @click="openPreview(upgradeAction(tool, upgradeVersion(tool)!))"
                        >
                          升级到 {{ upgradeVersion(tool)!.version }}
                        </button>
                        <button
                          type="button"
                          class="inline-flex items-center gap-1.5 rounded-full px-3 py-2 text-sm font-bold text-ink-2 transition-colors hover:bg-hover hover:text-ink-1"
                          @click="openPreview(uninstallToolAction(tool))"
                        >
                          卸载工具
                        </button>
                      </div>
                    </div>
                    <div v-if="tool.notices.length > 0" class="mt-[18px] flex flex-col gap-3">
                      <InlineNoticeBar
                        v-for="notice in tool.notices"
                        :key="notice.title"
                        :notice="notice"
                        :action-label="canRetryRemoteNotice(tool, notice) ? '重试' : undefined"
                        :on-action="
                          canRetryRemoteNotice(tool, notice)
                            ? () => store.retryToolDetail(tool.id)
                            : undefined
                        "
                      />
                    </div>
                    <div v-if="tool.quickActions.length > 0" class="mt-4 flex flex-wrap gap-2">
                      <button
                        v-for="action in tool.quickActions"
                        :key="action.label"
                        type="button"
                        class="inline-flex items-center rounded-full border border-line bg-bg-soft px-3 py-2 text-sm font-semibold text-ink-1 transition-colors hover:bg-hover"
                        @click="openPreview(quickActionPreview(action))"
                      >
                        {{ action.label }}
                      </button>
                    </div>
                  </div>

                  <!-- Installed versions inventory -->
                  <div class="rounded-[20px] border border-line/32 bg-panel-raised/24 p-[18px]">
                    <div class="flex flex-wrap items-center justify-between gap-2">
                      <p class="app-heading text-[17px] text-ink-1">已安装版本</p>
                      <span class="text-xs text-ink-2">{{ tool.installedVersions.length }} 条</span>
                    </div>
                    <p class="mt-1 text-xs text-ink-2">已安装到本机，可直接切换。</p>

                    <div
                      v-if="tool.installedVersions.length === 0"
                      class="mt-3 rounded-[22px] border border-line bg-panel-raised/78 p-[18px]"
                    >
                      <div class="flex items-start gap-3">
                        <span
                          class="flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-sm font-bold"
                          :style="{
                            color: levelColor('info'),
                            backgroundColor: 'color-mix(in srgb, var(--info) 14%, transparent)',
                          }"
                          >i</span
                        >
                        <div class="min-w-0">
                          <p class="text-sm font-bold text-ink-1">当前还没有本地版本库存</p>
                          <p class="mt-1 text-xs leading-relaxed text-ink-2">
                            安装过至少一个版本后，这里会显示完整的本机版本列表。
                          </p>
                        </div>
                      </div>
                    </div>

                    <div v-else class="mt-2">
                      <template
                        v-for="(version, versionIndex) in tool.installedVersions"
                        :key="version.version"
                      >
                        <div class="flex flex-col gap-3 py-3 sm:flex-row sm:items-center">
                          <div class="flex min-w-0 flex-1 items-center gap-3">
                            <span
                              class="h-2.5 w-2.5 shrink-0 rounded-full"
                              :style="{ backgroundColor: levelColor(version.level) }"
                            />
                            <div class="min-w-0">
                              <p class="truncate font-mono text-sm font-bold text-ink-1">
                                {{ version.version }}
                              </p>
                              <p
                                v-if="versionStatusLabel(version)"
                                class="mt-0.5 text-xs font-semibold"
                                :style="{ color: levelColor(versionStatusLevel(version)) }"
                              >
                                {{ versionStatusLabel(version) }}
                              </p>
                            </div>
                          </div>
                          <div class="flex flex-wrap items-center gap-1">
                            <button
                              v-if="version.isRecommended"
                              type="button"
                              class="inline-flex items-center rounded-full px-3 py-2 text-sm font-bold text-info transition-colors hover:bg-hover"
                              @click="openPreview(upgradeAction(tool, version))"
                            >
                              升级
                            </button>
                            <button
                              v-else-if="!version.isActive"
                              type="button"
                              class="inline-flex items-center rounded-full px-3 py-2 text-sm font-bold text-info transition-colors hover:bg-hover"
                              @click="openPreview(switchVersionAction(version))"
                            >
                              切换
                            </button>
                            <button
                              type="button"
                              class="inline-flex items-center rounded-full px-3 py-2 text-sm font-bold text-ink-2 transition-colors hover:bg-hover hover:text-ink-1"
                              @click="openPreview(uninstallVersionAction(tool, version))"
                            >
                              卸载
                            </button>
                          </div>
                        </div>
                        <div
                          v-if="versionIndex < tool.installedVersions.length - 1"
                          class="h-px w-full bg-line/45"
                        />
                      </template>
                    </div>
                  </div>

                  <!-- Remote versions inventory (issue #18: async region) -->
                  <div class="rounded-[20px] border border-line/32 bg-panel-raised/24 p-[18px]">
                    <div class="flex flex-wrap items-center justify-between gap-2">
                      <p class="app-heading text-[17px] text-ink-1">远程可升级</p>
                      <span
                        v-if="!remoteRegionLoading(tool) && !remoteRegionFailed(tool)"
                        class="text-xs text-ink-2"
                        >{{ tool.remoteVersions.length }} 条</span
                      >
                    </div>
                    <p class="mt-1 text-xs text-ink-2">
                      远程可安装或升级的版本，独立加载，不阻塞已安装列表。
                    </p>

                    <!-- Skeleton while the remote preview loads -->
                    <div
                      v-if="remoteRegionLoading(tool)"
                      class="mt-3 flex flex-col gap-2.5"
                      aria-hidden="true"
                    >
                      <div
                        v-for="skeletonIndex in 3"
                        :key="skeletonIndex"
                        class="flex items-center gap-3 rounded-[16px] border border-line/30 bg-panel-raised/50 px-4 py-3.5"
                      >
                        <span
                          class="h-2.5 w-2.5 shrink-0 animate-pulse rounded-full bg-panel-muted"
                        />
                        <div class="min-w-0 flex-1">
                          <span class="block h-3 w-28 animate-pulse rounded-full bg-panel-muted" />
                          <span
                            class="mt-2 block h-2.5 w-40 animate-pulse rounded-full bg-panel-muted/70"
                          />
                        </div>
                        <span
                          class="h-6 w-16 shrink-0 animate-pulse rounded-full bg-panel-muted/70"
                        />
                      </div>
                      <p class="text-xs text-ink-2">
                        正在读取远程可升级版本，已安装版本不受影响，可继续切换或卸载。
                      </p>
                    </div>

                    <!-- Retryable failure: the installed region stays usable -->
                    <div v-else-if="remoteRegionFailed(tool)" class="mt-3">
                      <InlineNoticeBar
                        :notice="remoteFailureNotice()"
                        action-label="重试"
                        :on-action="() => store.retryToolDetail(tool.id)"
                      />
                    </div>

                    <div
                      v-else-if="tool.remoteVersions.length === 0"
                      class="mt-3 rounded-[22px] border border-line bg-panel-raised/78 p-[18px]"
                    >
                      <div class="flex items-start gap-3">
                        <span
                          class="flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-sm font-bold"
                          :style="{
                            color: levelColor(tool.level),
                            backgroundColor: `color-mix(in srgb, ${levelColor(tool.level)} 14%, transparent)`,
                          }"
                          >i</span
                        >
                        <div class="min-w-0">
                          <p class="text-sm font-bold text-ink-1">暂时没有拉到远端版本</p>
                          <p class="mt-1 text-xs leading-relaxed text-ink-2">
                            可以稍后重试同步，或者先使用上面的本机版本库存继续切换。
                          </p>
                        </div>
                      </div>
                    </div>

                    <div v-else class="mt-2">
                      <template
                        v-for="(version, versionIndex) in tool.remoteVersions"
                        :key="version.version"
                      >
                        <div class="flex flex-col gap-3 py-3 sm:flex-row sm:items-center">
                          <div class="flex min-w-0 flex-1 items-center gap-3">
                            <span
                              class="h-2.5 w-2.5 shrink-0 rounded-full"
                              :style="{ backgroundColor: levelColor(version.level) }"
                            />
                            <div class="min-w-0">
                              <p class="truncate font-mono text-sm font-bold text-ink-1">
                                {{ version.version }}
                              </p>
                              <p
                                v-if="versionStatusLabel(version)"
                                class="mt-0.5 text-xs font-semibold"
                                :style="{ color: levelColor(versionStatusLevel(version)) }"
                              >
                                {{ versionStatusLabel(version) }}
                              </p>
                            </div>
                          </div>
                          <div class="flex flex-wrap items-center gap-1">
                            <button
                              v-if="version.isRecommended"
                              type="button"
                              class="inline-flex items-center rounded-full px-3 py-2 text-sm font-bold text-info transition-colors hover:bg-hover"
                              @click="openPreview(upgradeAction(tool, version))"
                            >
                              升级
                            </button>
                            <button
                              v-else-if="!version.isActive"
                              type="button"
                              class="inline-flex items-center rounded-full px-3 py-2 text-sm font-bold transition-colors hover:bg-hover"
                              :class="
                                version.isInstalled ? 'text-info' : 'text-ink-2 hover:text-ink-1'
                              "
                              @click="
                                version.isInstalled
                                  ? openPreview(switchVersionAction(version))
                                  : openPreview(installVersionAction(tool, version))
                              "
                            >
                              {{ version.isInstalled ? "切换" : "安装" }}
                            </button>
                            <button
                              v-if="version.isInstalled"
                              type="button"
                              class="inline-flex items-center rounded-full px-3 py-2 text-sm font-bold text-ink-2 transition-colors hover:bg-hover hover:text-ink-1"
                              @click="openPreview(uninstallVersionAction(tool, version))"
                            >
                              卸载
                            </button>
                          </div>
                        </div>
                        <div
                          v-if="versionIndex < tool.remoteVersions.length - 1"
                          class="h-px w-full bg-line/45"
                        />
                      </template>
                    </div>
                  </div>
                </div>
              </div>
            </Transition>

            <div v-if="index < filteredTools.length - 1" class="h-px w-full bg-line/45" />
          </div>

          <p
            v-if="filteredTools.length === 0 && toolQuery.trim().length > 0"
            class="py-6 text-center text-sm text-ink-2"
          >
            没有匹配「{{ toolQuery.trim() }}」的工具
          </p>
        </div>
      </div>
    </AsyncStateView>

    <!-- Dialogs & feedback (ported Dart dialogs; rendered as overlays) -->
    <Teleport to="body">
      <!-- Install new tool dialog -->
      <Transition name="dialog">
        <div
          v-if="installDialogOpen"
          class="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-6"
          @click.self="closeInstallDialog"
        >
          <div class="app-panel w-full max-w-[460px] p-6">
            <h3 class="app-heading text-xl text-ink-1">安装新工具</h3>
            <p class="mt-2 text-sm leading-relaxed text-ink-2">
              输入要安装的工具名和版本，随后会进入执行前预览与确认。
            </p>

            <div class="mt-5 flex flex-col gap-4">
              <div>
                <p class="mb-1.5 text-xs font-semibold text-ink-2">Tool</p>
                <input
                  v-model="installToolText"
                  type="text"
                  class="app-input w-full"
                  placeholder="例如: node / python / go / php"
                />
              </div>

              <div class="relative">
                <p class="mb-1.5 text-xs font-semibold text-ink-2">Version</p>
                <input
                  v-model="installVersionText"
                  type="text"
                  class="app-input w-full"
                  placeholder="例如: 20 或 20.19.0 / 3.12 或 3.12.9 / latest"
                  @focus="versionFocused = true"
                  @blur="versionFocused = false"
                />
                <div
                  v-if="suggestionsVisible"
                  class="absolute inset-x-0 top-full z-10 mt-2 rounded-2xl border border-line bg-panel-raised/80 p-2.5"
                >
                  <span
                    v-if="versionLookupLoading"
                    class="mise-indeterminate block h-[4px] w-full overflow-hidden rounded-full bg-panel-muted"
                  />
                  <template v-else>
                    <p class="px-1 pb-2 text-[11px] font-semibold text-ink-2">
                      远端可选版本（各大版本最新发行版）
                    </p>
                    <p v-if="versionLookupMessage" class="px-1 pb-2 text-xs text-ink-2">
                      {{ versionLookupMessage }}
                    </p>
                    <button
                      v-for="(version, versionIndex) in versionSuggestions"
                      :key="version"
                      type="button"
                      class="flex w-full items-center justify-between rounded-xl px-3 py-2.5 text-left font-mono text-sm font-bold text-ink-1 transition-colors"
                      :class="
                        installVersionText.trim() === version
                          ? 'bg-info/12'
                          : 'bg-panel/70 hover:bg-hover'
                      "
                      @mousedown.prevent="selectSuggestion(version)"
                    >
                      <span class="flex items-center gap-2">
                        {{ version }}
                        <span
                          v-if="versionIndex === 0"
                          class="rounded-full px-2 py-1 text-[11px] font-bold text-accent"
                          :style="{
                            backgroundColor: 'color-mix(in srgb, var(--accent) 14%, transparent)',
                          }"
                          >最新</span
                        >
                      </span>
                      <span
                        v-if="installVersionText.trim() === version"
                        class="text-sm font-bold text-info"
                        >✓</span
                      >
                    </button>
                  </template>
                </div>
              </div>
            </div>

            <p class="mt-4 text-xs text-ink-2">安装后会直接写成全局默认版本。</p>

            <div class="mt-5 flex justify-end gap-3">
              <button
                type="button"
                class="app-button-secondary text-sm"
                @click="closeInstallDialog"
              >
                取消
              </button>
              <button
                type="button"
                class="app-button inline-flex items-center gap-2 text-sm"
                @click="submitInstall"
              >
                继续预览 →
              </button>
            </div>
          </div>
        </div>
      </Transition>

      <!-- Action preview dialog -->
      <Transition name="dialog">
        <div
          v-if="previewData"
          class="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-6"
          @click.self="cancelPreview"
        >
          <div
            class="app-panel flex max-h-[86vh] w-full max-w-[900px] flex-col overflow-hidden p-6"
          >
            <div class="flex items-start gap-4">
              <div class="min-w-0 flex-1">
                <h3 class="app-heading text-xl text-ink-1">{{ previewData.title }}</h3>
                <p class="mt-2.5 text-sm leading-relaxed text-ink-2">{{ previewData.summary }}</p>
              </div>
              <button
                type="button"
                class="app-button-secondary shrink-0 !px-3.5 !py-2 text-sm"
                @click="cancelPreview"
              >
                ✕
              </button>
            </div>

            <div class="mt-5 min-h-0 flex-1 overflow-y-auto pr-1">
              <div class="flex flex-col gap-4">
                <div>
                  <CommandPreview title="实际命令" :command="previewData.command" />
                  <div class="mt-2 flex justify-end">
                    <button
                      type="button"
                      class="app-button-secondary text-xs"
                      @click="copyCommand(previewData.command)"
                    >
                      复制命令
                    </button>
                  </div>
                </div>

                <div
                  v-if="previewData.affectedFiles.length > 0"
                  class="rounded-[20px] border border-line bg-panel-raised/85 p-4"
                >
                  <p class="font-mono text-base font-bold text-ink-1">影响文件</p>
                  <div class="mt-3 flex flex-col gap-2">
                    <div
                      v-for="file in previewData.affectedFiles"
                      :key="file"
                      class="flex items-start gap-2 text-sm leading-relaxed text-ink-1"
                    >
                      <span class="mt-2 h-1.5 w-1.5 shrink-0 rounded-full bg-current" />
                      <span class="min-w-0 break-all font-mono">{{ file }}</span>
                    </div>
                  </div>
                </div>

                <div
                  v-if="previewData.impactScope.length > 0"
                  class="rounded-[20px] border border-line bg-panel-raised/85 p-4"
                >
                  <p class="font-mono text-base font-bold text-ink-1">影响范围</p>
                  <div class="mt-3 flex flex-col gap-2">
                    <div
                      v-for="item in previewData.impactScope"
                      :key="item"
                      class="flex items-start gap-2 text-sm leading-relaxed text-ink-1"
                    >
                      <span class="mt-2 h-1.5 w-1.5 shrink-0 rounded-full bg-current" />
                      <span class="min-w-0">{{ item }}</span>
                    </div>
                  </div>
                </div>

                <div
                  v-if="previewData.riskNotes.length > 0"
                  class="rounded-[20px] border border-line bg-panel-raised/85 p-4"
                >
                  <p class="font-mono text-base font-bold text-warning">风险提示</p>
                  <div class="mt-3 flex flex-col gap-2">
                    <div
                      v-for="item in previewData.riskNotes"
                      :key="item"
                      class="flex items-start gap-2 text-sm leading-relaxed text-warning"
                    >
                      <span class="mt-2 h-1.5 w-1.5 shrink-0 rounded-full bg-current" />
                      <span class="min-w-0">{{ item }}</span>
                    </div>
                  </div>
                </div>
              </div>
            </div>

            <div class="mt-5 flex shrink-0 justify-end gap-3">
              <button type="button" class="app-button-secondary text-sm" @click="cancelPreview">
                取消
              </button>
              <button
                type="button"
                class="app-button inline-flex items-center gap-2 text-sm"
                @click="confirmPreview"
              >
                {{ previewData.confirmLabel ?? "确认执行" }}
              </button>
            </div>
          </div>
        </div>
      </Transition>

      <!-- Running progress dialog (barrierDismissible: false) -->
      <Transition name="dialog">
        <div
          v-if="runningAction"
          class="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-6"
        >
          <div class="app-panel w-full max-w-[620px] p-6">
            <div class="flex items-start gap-4">
              <span
                class="mt-0.5 h-5 w-5 shrink-0 animate-spin rounded-full border-2 border-line-strong border-t-accent"
              />
              <div class="min-w-0 flex-1">
                <h3 class="app-heading text-lg text-ink-1">{{ runningAction.title }}</h3>
                <div class="mt-1.5 flex items-center gap-3 text-xs text-ink-2">
                  <span>{{ runningAction.status }}</span>
                  <span class="tabular-nums">{{ runningStepLabel }}</span>
                </div>
              </div>
            </div>

            <div class="mt-4 h-[5px] w-full overflow-hidden rounded-full bg-panel-muted">
              <div
                v-if="runningProgress !== null"
                class="h-full rounded-full bg-accent transition-[width] duration-200"
                :style="{ width: `${Math.round(runningProgress * 100)}%` }"
              />
              <div v-else class="mise-indeterminate h-full w-full" />
            </div>

            <div class="mt-4 rounded-[16px] border border-line bg-panel-muted/70 px-4 py-3">
              <p class="truncate font-mono text-xs text-ink-1">
                {{ runningAction.currentCommand }}
              </p>
            </div>

            <div
              class="mt-3 h-[240px] overflow-y-auto rounded-[18px] border border-line bg-bg-deep/70 p-4"
            >
              <template v-if="runningLogs.length === 0">
                <p class="text-xs text-ink-2">等待 mise 输出...</p>
              </template>
              <template v-else>
                <p
                  v-for="(log, logIndex) in runningLogs"
                  :key="`${logIndex}-${log}`"
                  class="font-mono text-xs leading-relaxed text-ink-2"
                >
                  {{ log }}
                </p>
              </template>
            </div>
          </div>
        </div>
      </Transition>

      <!-- Failure / history entry dialog -->
      <Transition name="dialog">
        <div
          v-if="store.failureEntry"
          class="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-6"
          @click.self="store.dismissFailureEntry()"
        >
          <div class="app-panel flex max-h-[86vh] w-full max-w-[960px] flex-col overflow-hidden">
            <div class="flex items-start gap-4 px-[26px] pb-5 pt-6">
              <div class="min-w-0 flex-1">
                <div class="flex items-center gap-2">
                  <span
                    class="h-2 w-2 rounded-full"
                    :style="{ backgroundColor: failureStatusColor }"
                  />
                  <span class="text-[13px] font-bold" :style="{ color: failureStatusColor }">
                    {{ historyStatusLabel(store.failureEntry) }}
                  </span>
                </div>
                <h3 class="app-heading mt-3.5 text-xl text-ink-1">操作详情</h3>
                <p class="mt-2 whitespace-pre-line text-sm leading-relaxed text-ink-2">
                  {{ store.failureEntry.detail }}
                </p>
                <p class="mt-2.5 font-mono text-xs font-semibold text-ink-2">
                  {{ contextLine(store.failureEntry) }}
                </p>
              </div>
              <button
                type="button"
                class="app-button-secondary shrink-0 !px-3.5 !py-2 text-sm"
                @click="store.dismissFailureEntry()"
              >
                ✕
              </button>
            </div>
            <div class="h-px w-full bg-line/45" />
            <div class="min-h-0 flex-1 overflow-y-auto p-[26px]">
              <CommandPreview title="实际命令" :command="store.failureEntry.command" />
              <div class="mt-2 flex justify-end">
                <button
                  type="button"
                  class="app-button-secondary text-xs"
                  @click="copyCommand(store.failureEntry.command)"
                >
                  复制命令
                </button>
              </div>

              <div class="mt-4 grid gap-3.5 md:grid-cols-2">
                <div class="rounded-[20px] border border-line bg-panel-raised/85 p-4">
                  <p class="font-mono text-base font-bold text-ink-1">标准输出</p>
                  <pre
                    class="mt-3 max-h-[280px] min-h-[190px] overflow-auto whitespace-pre-wrap break-all rounded-[16px] border border-line/34 bg-bg-soft/72 p-4 font-mono text-[13px] leading-relaxed text-ink-1"
                    >{{
                      store.failureEntry.stdout?.trim()
                        ? store.failureEntry.stdout
                        : "没有记录到标准输出。"
                    }}</pre>
                </div>
                <div class="rounded-[20px] border border-line bg-panel-raised/85 p-4">
                  <p
                    class="font-mono text-base font-bold"
                    :class="isFailureEntry(store.failureEntry) ? 'text-warning' : 'text-ink-1'"
                  >
                    {{ isFailureEntry(store.failureEntry) ? "错误输出" : "运行日志" }}
                  </p>
                  <pre
                    class="mt-3 max-h-[280px] min-h-[190px] overflow-auto whitespace-pre-wrap break-all rounded-[16px] border border-line/34 bg-bg-soft/72 p-4 font-mono text-[13px] leading-relaxed"
                    :class="isFailureEntry(store.failureEntry) ? 'text-warning' : 'text-ink-1'"
                    >{{
                      store.failureEntry.stderr?.trim()
                        ? store.failureEntry.stderr
                        : isFailureEntry(store.failureEntry)
                          ? "没有记录到错误输出。"
                          : "没有记录到运行日志。"
                    }}</pre>
                </div>
              </div>
            </div>
          </div>
        </div>
      </Transition>

      <!-- Snackbar feedback -->
      <div v-if="store.feedback" class="fixed bottom-6 left-1/2 z-[60] -translate-x-1/2">
        <div
          class="rounded-[18px] border border-line-strong bg-panel-raised px-5 py-3 text-sm text-ink-1 shadow-xl"
        >
          {{ store.feedback }}
        </div>
      </div>
    </Teleport>
  </section>
</template>

<style scoped>
/* Indeterminate progress bar (Dart LinearProgressIndicator with null value). */
@keyframes mise-indeterminate {
  0% {
    left: -40%;
    width: 40%;
  }
  60%,
  100% {
    left: 100%;
    width: 60%;
  }
}

.mise-indeterminate {
  position: relative;
  overflow: hidden;
}

.mise-indeterminate::after {
  content: "";
  position: absolute;
  top: 0;
  bottom: 0;
  border-radius: 999px;
  background: var(--accent);
  animation: mise-indeterminate 1.4s ease infinite;
}

/* Accordion expand/collapse (Dart AnimatedSwitcher 220ms, simplified). */
.accordion-enter-active,
.accordion-leave-active {
  transition:
    opacity 180ms ease,
    transform 180ms ease;
}

.accordion-enter-from,
.accordion-leave-to {
  opacity: 0;
  transform: translateY(-4px);
}

/* Overlay dialog fade. */
.dialog-enter-active,
.dialog-leave-active {
  transition: opacity 160ms ease;
}

.dialog-enter-from,
.dialog-leave-to {
  opacity: 0;
}
</style>
