<script setup lang="ts">
/**
 * Vue port of the Flutter Dashboard page
 * (mise_gui-master/lib/features/dashboard/presentation/dashboard_page.dart).
 * Information architecture: metric grid (container-width aware, like the
 * Dart LayoutBuilder) → mise self-update panel → recent history panel.
 * Feedback uses the dashboard store's InlineNoticeBar notice instead of
 * snackbars; “查看全部” expands inline instead of opening a dialog.
 */
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch, type Component } from "vue";
import { RouterLink } from "vue-router";
import AsyncStateView from "../components/AsyncStateView.vue";
import CommandPreview from "../components/CommandPreview.vue";
import InlineNoticeBar from "../components/InlineNoticeBar.vue";
import MetricTile from "../components/MetricTile.vue";
import { onActionProgress } from "../lib/events";
import { miseApi, type HistoryEntry } from "../lib/mise";
import { useDashboardStore } from "../stores/dashboard";

const SELF_UPDATE_COMMAND = "mise self-update --yes";
const INSTALL_SOURCE_LABEL = "直接安装";
const GITHUB_LATEST_RELEASE_URL = "https://api.github.com/repos/jdx/mise/releases/latest";
const MAX_UPDATE_LOG_LINES = 80;

const store = useDashboardStore();

function parseVersionLine(raw: string): { version: string } {
  const firstLine =
    raw
      .split("\n")
      .map((line) => line.trim())
      .find((line) => line.length > 0) ?? "";
  const match = /(\d+(?:\.\d+){1,3})/.exec(firstLine);
  return { version: match?.[1] ?? firstLine };
}

function formatClock(value: Date): string {
  const hours = String(value.getHours()).padStart(2, "0");
  const minutes = String(value.getMinutes()).padStart(2, "0");
  return `${hours}:${minutes}`;
}

/** Port of the Dart release normalization (strip refs/tags, v prefix, build). */
function normalizeReleaseVersion(raw: string): string | null {
  let version = raw.trim();
  if (version.startsWith("refs/tags/")) {
    version = version.slice("refs/tags/".length);
  }
  if (version.startsWith("v") || version.startsWith("V")) {
    version = version.slice(1);
  }
  const buildIndex = version.indexOf("+");
  if (buildIndex >= 0) {
    version = version.slice(0, buildIndex);
  }
  return version || null;
}

function splitReleaseVersion(version: string): {
  core: number[];
  prerelease: string[] | null;
} {
  const [main, ...rest] = version.split("-");
  const prerelease =
    rest.length > 0
      ? rest
          .join("-")
          .split(".")
          .filter((part) => part.length > 0)
      : null;
  const core = main.split(".").map((part) => Number.parseInt(part, 10) || 0);
  return { core, prerelease };
}

/** Port of compareReleaseVersions (numeric core, release > prerelease). */
function isDirectReleaseNewer(candidate: string, current: string): boolean {
  const candidateVersion = normalizeReleaseVersion(candidate);
  const currentVersion = normalizeReleaseVersion(current);
  if (!candidateVersion || !currentVersion) {
    return false;
  }
  const candidateParts = splitReleaseVersion(candidateVersion);
  const currentParts = splitReleaseVersion(currentVersion);
  const length = Math.max(candidateParts.core.length, currentParts.core.length);
  for (let index = 0; index < length; index += 1) {
    const candidateValue = candidateParts.core[index] ?? 0;
    const currentValue = currentParts.core[index] ?? 0;
    if (candidateValue !== currentValue) {
      return candidateValue > currentValue;
    }
  }
  if (!candidateParts.prerelease && currentParts.prerelease) {
    return true;
  }
  if (candidateParts.prerelease && !currentParts.prerelease) {
    return false;
  }
  if (candidateParts.prerelease && currentParts.prerelease) {
    const shared = Math.min(candidateParts.prerelease.length, currentParts.prerelease.length);
    for (let index = 0; index < shared; index += 1) {
      const candidateToken = candidateParts.prerelease[index];
      const currentToken = currentParts.prerelease[index];
      const candidateNumber = /^\d+$/.test(candidateToken) ? Number(candidateToken) : null;
      const currentNumber = /^\d+$/.test(currentToken) ? Number(currentToken) : null;
      if (candidateNumber !== null && currentNumber !== null) {
        if (candidateNumber !== currentNumber) {
          return candidateNumber > currentNumber;
        }
      } else if (candidateToken !== currentToken) {
        return candidateToken > currentToken;
      }
    }
    return candidateParts.prerelease.length > currentParts.prerelease.length;
  }
  return false;
}

interface LatestReleaseInfo {
  tag: string;
  url: string | null;
}

async function fetchLatestRelease(): Promise<LatestReleaseInfo> {
  const response = await fetch(GITHUB_LATEST_RELEASE_URL, {
    headers: { Accept: "application/vnd.github+json" },
  });
  if (!response.ok) {
    throw new Error(`GitHub API ${response.status}`);
  }
  const payload = (await response.json()) as {
    tag_name?: unknown;
    html_url?: unknown;
  };
  const tag = typeof payload.tag_name === "string" ? payload.tag_name.trim() : "";
  if (!tag) {
    throw new Error("GitHub 响应缺少 tag_name。");
  }
  const url = typeof payload.html_url === "string" ? payload.html_url : null;
  return { tag, url };
}

async function ensureMiseContext(): Promise<{ version: string } | null> {
  try {
    const version = parseVersionLine(await miseApi.version()).version;
    if (!version) {
      return null;
    }
    return { version };
  } catch {
    return null;
  }
}

// ---------------------------------------------------------------------------
// Metric grid (port of the Dart container-width LayoutBuilder)
// ---------------------------------------------------------------------------

const metricsSection = ref<HTMLElement | null>(null);
const metricsWidth = ref(0);
let metricsObserver: ResizeObserver | null = null;

const metrics = computed(() => store.snapshot?.metrics ?? []);

const metricLayout = computed(() => {
  const currentMetrics = metrics.value;
  const systemMetric = currentMetrics.find((metric) => metric.label === "当前系统") ?? null;
  const compactMetrics = currentMetrics.filter((metric) => metric.label !== "当前系统");
  const width = metricsWidth.value;
  const useSplitLayout = systemMetric !== null && compactMetrics.length >= 3 && width >= 1180;
  const compactColumns = width >= 980 ? 3 : width >= 700 ? 2 : 1;
  return { systemMetric, compactMetrics, useSplitLayout, compactColumns };
});

watch(
  () => store.snapshot,
  async () => {
    // The metric area only exists once AsyncStateView renders the slot.
    await nextTick();
    const element = metricsSection.value;
    if (!element) {
      return;
    }
    metricsWidth.value = element.clientWidth;
    if (!metricsObserver && typeof ResizeObserver !== "undefined") {
      metricsObserver = new ResizeObserver((entries) => {
        const width = entries[0]?.contentRect.width ?? 0;
        if (width > 0) {
          metricsWidth.value = width;
        }
      });
    }
    metricsObserver?.observe(element);
  },
  { once: true },
);

function linkComponentFor(label: string): Component | string {
  return label === "已装工具" || label === "项目覆盖" ? RouterLink : "div";
}

function linkTargetFor(label: string): string | undefined {
  if (label === "已装工具") {
    return "/tools";
  }
  if (label === "项目覆盖") {
    return "/projects";
  }
  return undefined;
}

// ---------------------------------------------------------------------------
// Snackbar feedback → InlineNoticeBar notice
// ---------------------------------------------------------------------------

const feedbackNotice = computed(() => {
  const current = store.feedback;
  if (!current) {
    return null;
  }
  return {
    title: current.message,
    message: "",
    level: current.level,
    commandPreview: null as string | null,
  };
});

function handleRefreshClick(): void {
  void store.handleRefresh();
}

// ---------------------------------------------------------------------------
// mise self-update panel (port of _MiseSelfUpdatePanel + service logic)
// ---------------------------------------------------------------------------

const checkingForUpdate = ref(false);
const updatingMise = ref(false);
const updateAvailable = ref(false);
const currentVersion = ref<string | null>(null);
const latestVersion = ref<string | null>(null);
const releaseUrl = ref<string | null>(null);
const updateLogs = ref<string[]>([]);
const confirmingUpgrade = ref(false);

const updateChecksBusy = computed(() => checkingForUpdate.value || updatingMise.value);

const updateStatusText = computed(() => {
  if (updatingMise.value) {
    return "正在执行升级命令,请保持应用打开。";
  }
  if (checkingForUpdate.value) {
    return "正在对比 GitHub 最新 release。";
  }
  if (currentVersion.value === null) {
    return "检查当前 mise CLI 版本,并对比 GitHub 最新 release。";
  }
  if (updateAvailable.value && latestVersion.value) {
    return `发现 ${latestVersion.value},将通过 ${INSTALL_SOURCE_LABEL} 在 GUI 内执行升级。`;
  }
  return "当前 mise 已是最新版本。";
});

/** Newest line first; the log box renders the array as-is. */
function appendLog(raw: string): void {
  const trimmed = raw.trimEnd();
  if (!trimmed) {
    return;
  }
  for (const line of trimmed.split(/\r?\n/)) {
    if (!line.trim()) {
      continue;
    }
    updateLogs.value.unshift(line);
  }
  if (updateLogs.value.length > MAX_UPDATE_LOG_LINES) {
    updateLogs.value.length = MAX_UPDATE_LOG_LINES;
  }
}

async function checkForUpdate(preserveLogs: boolean): Promise<void> {
  if (checkingForUpdate.value || updatingMise.value) {
    return;
  }
  checkingForUpdate.value = true;
  if (!preserveLogs) {
    updateLogs.value = [];
  }
  try {
    let localVersion: string | null = null;
    try {
      localVersion = parseVersionLine(await miseApi.version()).version || null;
    } catch {
      localVersion = null;
    }
    currentVersion.value = localVersion;
    const release = await fetchLatestRelease();
    latestVersion.value = release.tag;
    releaseUrl.value = release.url;
    updateAvailable.value =
      localVersion !== null && isDirectReleaseNewer(release.tag, localVersion);
    if (updateAvailable.value) {
      updateLogs.value = [
        `发现新版本:${release.tag}。`,
        `本地版本:${localVersion ?? "未知"}。`,
        ...updateLogs.value,
      ];
      store.pushFeedback({
        level: "warning",
        message: `发现 mise ${release.tag} 可用。`,
      });
    } else {
      updateLogs.value = [`当前已是最新版本:${localVersion ?? release.tag}。`, ...updateLogs.value];
      store.pushFeedback({
        level: "healthy",
        message: "mise 已是最新版本。",
      });
    }
  } catch (error) {
    appendLog(String(error));
    store.pushFeedback({
      level: "critical",
      message: "检查 mise 更新失败,请稍后重试。",
    });
  } finally {
    checkingForUpdate.value = false;
  }
}

function handleCheckUpdateClick(): void {
  void checkForUpdate(false);
}

async function runSelfUpdate(): Promise<void> {
  if (updatingMise.value) {
    return;
  }
  const context = await ensureMiseContext();
  if (!context) {
    store.pushFeedback({
      level: "warning",
      message: "未检测到可用的 mise CLI,无法执行升级。",
    });
    return;
  }
  updatingMise.value = true;
  confirmingUpgrade.value = false;
  updateLogs.value = [`$ ${SELF_UPDATE_COMMAND}`];
  const unlisten = await onActionProgress((event) => {
    if (event.type === "output" && event.command.includes("self-update")) {
      const output = event.output;
      if (output) {
        appendLog(output);
      }
    }
  });
  try {
    const result = await miseApi.runActionScript(SELF_UPDATE_COMMAND);
    appendLog(`exit ${result.exitCode}`);
    const failure = !result.isSuccess || result.exitCode !== 0;
    const status = failure ? ("failure" as const) : ("success" as const);
    await miseApi.appendHistoryEntry({
      command: SELF_UPDATE_COMMAND,
      timestamp: formatClock(new Date()),
      detail: failure
        ? `${SELF_UPDATE_COMMAND} 执行失败。`
        : `已通过界面执行 ${SELF_UPDATE_COMMAND}。`,
      level: failure ? "warning" : "healthy",
      status,
      exitCode: result.exitCode,
      durationMs: result.durationMs,
      stdout: result.stdout,
      stderr: result.stderr,
      stdoutSnippet: result.stdoutSnippet,
      stderrSnippet: result.stderrSnippet,
    });
    if (failure) {
      store.pushFeedback({
        level: "critical",
        message: "mise 升级失败,已记录详情。",
      });
    } else {
      store.pushFeedback({ level: "healthy", message: "mise 升级完成。" });
      void checkForUpdate(true);
    }
    await store.refreshDashboard({ silent: true });
  } catch (error) {
    const detail = String(error);
    appendLog(detail);
    await miseApi.appendHistoryEntry({
      command: SELF_UPDATE_COMMAND,
      timestamp: formatClock(new Date()),
      detail: "mise self-update 执行异常。",
      level: "warning",
      status: "failure",
      exitCode: -1,
      durationMs: null,
      stdout: "",
      stderr: detail,
      stdoutSnippet: null,
      stderrSnippet: detail,
    });
    store.pushFeedback({
      level: "critical",
      message: "mise 升级异常,已记录详情。",
    });
  } finally {
    unlisten();
    updatingMise.value = false;
  }
}

function handleStartUpgradeClick(): void {
  void runSelfUpdate();
}

// ---------------------------------------------------------------------------
// Recent history panel (port of _RecentHistoryPanel / RecentHistoryListTile)
// ---------------------------------------------------------------------------

const showAllHistory = ref(false);

const historyEntries = computed(() => store.snapshot?.history ?? []);

const displayedHistory = computed(() => {
  const entries = historyEntries.value;
  return showAllHistory.value ? entries : entries.slice(0, 3);
});

function isFailureEntry(entry: HistoryEntry): boolean {
  return entry.status === "failure" || (entry.exitCode !== null && entry.exitCode !== 0);
}

function outcomeLabel(entry: HistoryEntry): string {
  if (entry.status === "canceled") {
    return "用户取消";
  }
  if (isFailureEntry(entry)) {
    return entry.exitCode === -1 ? "执行异常" : "CLI 失败";
  }
  return "执行成功";
}

function firstLines(raw: string | null, maxLines = 3): string {
  if (!raw) {
    return "";
  }
  return raw.split(/\r?\n/).slice(0, maxLines).join("\n").trim().trimEnd();
}

/** Port of _resolvePreview: failure shows stderr, success shows stdout. */
function resolvePreview(entry: HistoryEntry): string {
  const failure = isFailureEntry(entry);
  const snippet = failure ? entry.stderrSnippet : entry.stdoutSnippet;
  const trimmed = snippet?.trim();
  if (trimmed) {
    return trimmed;
  }
  return firstLines(failure ? entry.stderr : entry.stdout);
}

// ---------------------------------------------------------------------------
// Lifecycle (port of initState auto-refresh + TickerMode visibility gating)
// ---------------------------------------------------------------------------

function handleVisibilityChange(): void {
  if (document.hidden) {
    store.stopAutoRefresh();
  } else {
    store.startAutoRefresh();
  }
}

onMounted(() => {
  void store.ensureLoaded();
  store.startAutoRefresh();
  document.addEventListener("visibilitychange", handleVisibilityChange);
});

onBeforeUnmount(() => {
  document.removeEventListener("visibilitychange", handleVisibilityChange);
  store.stopAutoRefresh();
  metricsObserver?.disconnect();
  metricsObserver = null;
});
</script>

<template>
  <AsyncStateView :loading="store.loading" :error="store.notReady ? store.error : null">
    <section class="flex flex-col gap-7">
      <header class="flex flex-wrap items-center justify-between gap-4">
        <div>
          <h2 class="app-heading text-2xl text-ink-1">环境总览</h2>
          <p class="mt-1 text-sm text-ink-2">检查 mise 与各项目工具版本的整体状态。</p>
        </div>
        <button
          type="button"
          class="app-button-secondary inline-flex items-center gap-2"
          @click="handleRefreshClick"
        >
          <span
            v-if="store.refreshing"
            class="h-4 w-4 animate-spin rounded-full border-2 border-line-strong border-t-accent"
            aria-hidden="true"
          ></span>
          <span>{{ store.refreshing ? "刷新中..." : "刷新环境数据" }}</span>
        </button>
      </header>

      <InlineNoticeBar v-if="feedbackNotice" :notice="feedbackNotice" />

      <div ref="metricsSection">
        <div
          v-if="metricLayout.useSplitLayout && metricLayout.systemMetric"
          class="grid items-start gap-5 lg:grid-cols-[minmax(0,0.55fr)_minmax(0,0.45fr)]"
        >
          <component
            :is="linkComponentFor(metricLayout.systemMetric.label)"
            :to="linkTargetFor(metricLayout.systemMetric.label)"
            class="block"
          >
            <MetricTile v-bind="metricLayout.systemMetric" />
          </component>
          <div class="flex flex-col gap-5">
            <component
              :is="linkComponentFor(metric.label)"
              v-for="metric in metricLayout.compactMetrics"
              :key="metric.label"
              :to="linkTargetFor(metric.label)"
              class="block"
            >
              <MetricTile v-bind="metric" />
            </component>
          </div>
        </div>
        <div
          v-else
          class="grid gap-5"
          :style="{
            gridTemplateColumns: `repeat(${metricLayout.compactColumns}, minmax(0, 1fr))`,
          }"
        >
          <component
            :is="linkComponentFor(metric.label)"
            v-for="metric in metrics"
            :key="metric.label"
            :to="linkTargetFor(metric.label)"
            :class="metric.label === '当前系统' ? 'col-span-full block' : 'block'"
          >
            <MetricTile v-bind="metric" />
          </component>
        </div>
      </div>

      <section class="app-panel p-6">
        <div class="flex flex-wrap items-start justify-between gap-4">
          <div class="flex items-start gap-3">
            <span
              class="flex size-11 shrink-0 items-center justify-center rounded-[13px] bg-accent-soft"
              :class="updateAvailable ? 'text-warning' : 'text-info'"
            >
              <svg
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="1.8"
                stroke-linecap="round"
                stroke-linejoin="round"
                class="size-5"
                aria-hidden="true"
              >
                <path d="M21 12a9 9 0 1 1-2.64-6.36" />
                <path d="M21 3v6h-6" />
              </svg>
            </span>
            <div>
              <h3 class="app-heading text-lg text-ink-1">mise 本体更新</h3>
              <p class="mt-1 text-sm text-ink-2">{{ updateStatusText }}</p>
            </div>
          </div>
          <div class="flex flex-wrap items-center gap-3">
            <button
              type="button"
              class="app-button-secondary inline-flex items-center gap-2"
              :disabled="updateChecksBusy"
              @click="handleCheckUpdateClick"
            >
              <span
                v-if="checkingForUpdate"
                class="h-4 w-4 animate-spin rounded-full border-2 border-line-strong border-t-accent"
                aria-hidden="true"
              ></span>
              <span>{{ checkingForUpdate ? "检查中..." : "检查更新" }}</span>
            </button>
            <button
              type="button"
              class="app-button inline-flex items-center gap-2"
              :disabled="!updateAvailable || updatingMise"
              @click="confirmingUpgrade = true"
            >
              <span
                v-if="updatingMise"
                class="h-4 w-4 animate-spin rounded-full border-2 border-line-strong border-t-accent"
                aria-hidden="true"
              ></span>
              <span>{{ updatingMise ? "升级中..." : "升级 mise" }}</span>
            </button>
          </div>
        </div>

        <div
          v-if="currentVersion !== null || latestVersion !== null"
          class="mt-5 flex flex-wrap items-stretch gap-3"
        >
          <div class="rounded-xl border border-line bg-panel-muted px-3 py-2.5">
            <p class="text-[11px] font-semibold uppercase tracking-wide text-ink-2">当前</p>
            <p class="mt-0.5 font-mono text-sm text-ink-1">
              {{ currentVersion ?? "未知" }}
            </p>
          </div>
          <div class="rounded-xl border border-line bg-panel-muted px-3 py-2.5">
            <p class="text-[11px] font-semibold uppercase tracking-wide text-ink-2">最新</p>
            <p class="mt-0.5 font-mono text-sm text-ink-1">
              {{ latestVersion ?? "未检查" }}
            </p>
          </div>
          <div class="rounded-xl border border-line bg-panel-muted px-3 py-2.5">
            <p class="text-[11px] font-semibold uppercase tracking-wide text-ink-2">来源</p>
            <p class="mt-0.5 text-sm text-ink-1">{{ INSTALL_SOURCE_LABEL }}</p>
          </div>
          <div
            v-if="!updateAvailable && latestVersion !== null"
            class="rounded-xl border border-line bg-panel-muted px-3 py-2.5"
          >
            <p class="text-[11px] font-semibold uppercase tracking-wide text-ink-2">状态</p>
            <p class="mt-0.5 text-sm text-ink-1">无需升级</p>
          </div>
        </div>

        <div v-if="releaseUrl" class="mt-3 text-xs text-ink-2">
          来源地址:
          <a
            :href="releaseUrl"
            target="_blank"
            rel="noreferrer"
            class="text-accent hover:opacity-80"
            >{{ releaseUrl }}</a
          >
        </div>

        <CommandPreview class="mt-4" title="升级命令" :command="SELF_UPDATE_COMMAND" />

        <div
          v-if="confirmingUpgrade"
          class="mt-5 rounded-2xl border border-warning/40 bg-warning/10 p-4"
        >
          <p class="text-sm text-ink-1">
            将执行
            <code class="font-mono">{{ SELF_UPDATE_COMMAND }}</code>
            ,从 {{ currentVersion ?? "未知" }} 升级到 {{ latestVersion ?? "未知" }}。
          </p>
          <p class="mt-1 text-sm text-ink-2">已检测到安装来源:{{ INSTALL_SOURCE_LABEL }}。</p>
          <div class="mt-3 flex justify-end gap-3">
            <button type="button" class="app-button-secondary" @click="confirmingUpgrade = false">
              取消
            </button>
            <button type="button" class="app-button" @click="handleStartUpgradeClick">
              开始升级
            </button>
          </div>
        </div>

        <div
          v-if="updateLogs.length > 0"
          class="mt-5 max-h-[180px] overflow-y-auto rounded-xl border border-line bg-bg-deep/40 p-3"
        >
          <p
            v-for="(line, index) in updateLogs"
            :key="`${index}-${line}`"
            class="whitespace-pre-wrap break-all font-mono text-xs leading-relaxed text-ink-2"
          >
            {{ line }}
          </p>
        </div>
      </section>

      <section class="app-panel p-6">
        <div class="flex flex-wrap items-center justify-between gap-4">
          <div>
            <h3 class="app-heading text-lg text-ink-1">最近活动</h3>
            <p class="mt-1 text-sm text-ink-2">查看最近通过界面执行过的操作结果。</p>
          </div>
          <button
            v-if="historyEntries.length > 0"
            type="button"
            class="text-sm font-semibold text-accent hover:opacity-80"
            @click="showAllHistory = !showAllHistory"
          >
            {{ showAllHistory ? "收起" : "查看全部" }}
          </button>
        </div>

        <div
          v-if="displayedHistory.length === 0"
          class="mt-5 rounded-2xl border border-line bg-panel/60 px-4 py-6 text-sm text-ink-2"
        >
          当前还没有最近操作记录。
        </div>
        <ul v-else class="mt-5 flex flex-col gap-4">
          <li
            v-for="entry in displayedHistory"
            :key="`${entry.timestamp}-${entry.command}`"
            class="rounded-[22px] border border-line bg-panel-raised/80 p-4.5"
          >
            <div class="flex items-center gap-2 text-xs">
              <span
                class="size-[7px] rounded-full"
                :class="isFailureEntry(entry) ? 'bg-warning' : 'bg-accent'"
              ></span>
              <span
                class="font-semibold"
                :class="isFailureEntry(entry) ? 'text-warning' : 'text-accent'"
                >{{ outcomeLabel(entry) }}</span
              >
              <span class="text-ink-2">·</span>
              <span class="font-mono text-ink-2">{{ entry.timestamp }}</span>
            </div>
            <p class="mt-2 break-all font-mono text-[15px] font-bold text-ink-1">
              {{ entry.command }}
            </p>
            <p v-if="entry.detail" class="mt-1 text-sm text-ink-2">
              {{ entry.detail }}
            </p>
            <pre
              v-if="resolvePreview(entry)"
              class="mt-3 max-h-[96px] overflow-y-auto whitespace-pre-wrap rounded-xl border border-line bg-panel-muted/70 p-3 font-mono text-xs leading-relaxed"
              :class="isFailureEntry(entry) ? 'text-warning' : 'text-ink-2'"
              >{{ resolvePreview(entry) }}</pre>
          </li>
        </ul>
      </section>
    </section>
  </AsyncStateView>
</template>
