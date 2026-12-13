/**
 * Pinia store for the Dashboard page.
 * Port of the Dart `dashboardProvider` (features/dashboard/application/
 * dashboard_provider.dart) plus `DashboardRepository.loadDashboard`
 * (lib/repositories/dashboard_repository.dart) and the page-level refresh
 * orchestration of dashboard_page.dart: 1s manual debounce, silent 5s auto
 * refresh, and snackbar feedback (rendered as an InlineNoticeBar notice).
 */
import { computed, ref } from "vue";
import { defineStore } from "pinia";
import {
  miseApi,
  type DashboardToolSummary,
  type HealthLevel,
  type HistoryEntry,
  type ProjectRecord,
  type ProjectToolBinding,
} from "../lib/mise";

/** Port of the Dart `SummaryMetric`. */
export interface SummaryMetric {
  label: string;
  value: string;
  caption: string;
  level: HealthLevel;
}

/**
 * Port of the Dart `DashboardSnapshot`. The Dart fields `signals` /
 * `riskHighlights` are always empty in the dashboard repository and stay
 * unported; `history` carries the full list so the “查看全部” toggle can
 * expand inline (the Dart original opens a dialog).
 */
export interface DashboardSnapshot {
  title: string;
  subtitle: string;
  metrics: SummaryMetric[];
  /** Collapsed 最近活动 list (Dart: `recentHistory.take(3)`). */
  recentHistory: HistoryEntry[];
  /** Full history backing the “查看全部” toggle. */
  history: HistoryEntry[];
}

/** Snackbar replacement consumed by the view's InlineNoticeBar. */
export interface DashboardFeedback {
  level: HealthLevel;
  message: string;
}

interface MiseVersionMetric {
  version: string;
  detail: string;
  level: HealthLevel;
}

/** Port of Dart `isMiseCommandUnavailable`, aligned with AsyncStateView. */
function isMiseUnavailableError(error: unknown): boolean {
  const normalized = String(error).toLowerCase();
  return (
    normalized.includes("unable to launch mise") ||
    normalized.includes("not found") ||
    normalized.includes("no such file")
  );
}

interface NavigatorUAData {
  getHighEntropyValues?(hints: string[]): Promise<Record<string, string>>;
}

function userAgentData(): NavigatorUAData | undefined {
  return (navigator as Navigator & { userAgentData?: NavigatorUAData }).userAgentData;
}

async function readHighEntropyHints(hints: string[]): Promise<Record<string, string> | null> {
  try {
    const provider = userAgentData();
    const read = provider?.getHighEntropyValues?.bind(provider);
    if (typeof read !== "function") {
      return null;
    }
    return await read(hints);
  } catch {
    return null;
  }
}

function detectSystemLabel(userAgent: string): string {
  if (/Windows/i.test(userAgent)) {
    return "Windows";
  }
  if (/Mac OS X|Macintosh/i.test(userAgent)) {
    const match = /Mac OS X ([0-9_.]+)/.exec(userAgent);
    const version = match?.[1].replaceAll("_", ".");
    return version ? `macOS ${version}` : "macOS";
  }
  return "Linux";
}

/**
 * Frontend best-effort port of the Dart OS probes (sw_vers / uname / sysctl /
 * /proc + df). The webview cannot reach those, so the card keeps the same
 * caption shape (“<arch> 架构”) with whatever the browser reports.
 */
async function resolveSystemInfo(): Promise<{
  label: string;
  caption: string;
}> {
  const userAgent = navigator.userAgent;
  let label = detectSystemLabel(userAgent);
  let arch: string | null = null;

  const hints = await readHighEntropyHints(["architecture", "bitness", "platformVersion"]);
  if (hints) {
    const architecture = (hints.architecture ?? "").toLowerCase();
    const bitness = (hints.bitness ?? "").toLowerCase();
    if (architecture === "arm") {
      arch = bitness === "64" ? "arm64" : "arm";
    } else if (architecture === "x86") {
      arch = bitness === "64" ? "x64" : "x86";
    } else if (architecture) {
      arch = architecture;
    }
    if (/Windows/i.test(label)) {
      const major = Number.parseInt((hints.platformVersion ?? "").split(".")[0] ?? "", 10);
      if (Number.isFinite(major)) {
        label = major >= 13 ? "Windows 11" : "Windows 10";
      }
    }
  }
  if (!arch) {
    if (/arm64|aarch64/i.test(userAgent)) {
      arch = "arm64";
    } else if (/(x64|x86_64|win64|wow64)/i.test(userAgent)) {
      arch = "x64";
    }
  }

  const captionParts: string[] = [];
  if (arch) {
    captionParts.push(`${arch} 架构`);
  }
  return { label, caption: captionParts.join("\n") };
}

/** Port of `DashboardRepository._loadMiseVersionInfo` parsing. */
function parseMiseVersionLine(raw: string): { version: string; detail: string } {
  const firstLine =
    raw
      .split("\n")
      .map((line) => line.trim())
      .find((line) => line.length > 0) ?? "";
  const match = /(\d+(?:\.\d+){1,3})/.exec(firstLine);
  const version = match?.[1] ?? firstLine;
  const detail = firstLine.replace(version, "").trim();
  return { version: version || "未知", detail: detail || "mise CLI 已可用。" };
}

async function loadMiseVersionInfo(): Promise<MiseVersionMetric> {
  try {
    return { ...parseMiseVersionLine(await miseApi.version()), level: "info" };
  } catch (error) {
    if (isMiseUnavailableError(error)) {
      return {
        version: "未检测到",
        detail: "当前设备还没有可执行的 mise CLI。",
        level: "critical",
      };
    }
    return {
      version: "读取失败",
      detail: `无法读取 mise 版本: ${String(error)}`,
      level: "warning",
    };
  }
}

/** Port of the Dart `ProjectToolBinding.overridesGlobal` getter. */
function bindingOverridesGlobal(binding: ProjectToolBinding): boolean {
  return (
    binding.declaredInProject &&
    binding.declaredInGlobal &&
    binding.projectVersion !== binding.globalVersion
  );
}

/** Line-for-line port of `DashboardRepository.loadDashboard` metric labels. */
function buildDashboardMetrics(
  toolSummary: DashboardToolSummary,
  projects: ProjectRecord[],
  versionInfo: MiseVersionMetric,
  systemInfo: { label: string; caption: string },
): SummaryMetric[] {
  const declaredToolCount = projects.reduce(
    (sum, project) => sum + project.bindings.filter((binding) => binding.declaredInProject).length,
    0,
  );
  const overrideProjectCount = projects.filter((project) =>
    project.bindings.some(bindingOverridesGlobal),
  ).length;
  const overrideCount = projects.reduce(
    (sum, project) => sum + project.bindings.filter(bindingOverridesGlobal).length,
    0,
  );

  return [
    {
      label: "当前系统",
      value: systemInfo.label,
      caption: systemInfo.caption,
      level: "info",
    },
    {
      label: "已装工具",
      value: `${toolSummary.installedToolCount} 个`,
      caption: "当前已纳入 mise 管理的本地工具。",
      level: toolSummary.installedToolCount > 0 ? "healthy" : "info",
    },
    {
      label: "项目覆盖",
      value:
        projects.length === 0
          ? "未配置"
          : overrideCount > 0
            ? `${overrideProjectCount} 个项目`
            : "无覆盖",
      caption:
        projects.length === 0
          ? "还没有配置要扫描的项目目录。"
          : overrideCount > 0
            ? `已扫描 ${projects.length} 个项目,发现 ${overrideCount} 处覆盖,分布在 ${overrideProjectCount} 个项目里。`
            : declaredToolCount > 0
              ? `已扫描 ${projects.length} 个项目,没有发现覆盖全局版本的项目。`
              : `已扫描 ${projects.length} 个项目,暂未检测到项目级版本声明。`,
      level: overrideCount > 0 ? "warning" : projects.length === 0 ? "info" : "healthy",
    },
    {
      label: "Mise 版本",
      value: versionInfo.version,
      caption: versionInfo.detail,
      level: versionInfo.level,
    },
  ];
}

async function loadProjects(): Promise<ProjectRecord[]> {
  // The Rust scan filters disabled directories itself, like the Dart service.
  const directories = await miseApi.fetchScanDirectories();
  return miseApi.fetchProjects(directories);
}

function formatRefreshError(loadError: unknown): string {
  return isMiseUnavailableError(loadError)
    ? "刷新失败:未检测到 mise CLI。"
    : "刷新失败,请稍后重试。";
}

export const useDashboardStore = defineStore("dashboard", () => {
  /** Dart `_refreshDebounce` (1s) and `_autoRefreshInterval` (5s). */
  const REFRESH_DEBOUNCE_MS = 1_000;
  const AUTO_REFRESH_INTERVAL_MS = 5_000;
  const FEEDBACK_VISIBLE_MS = 4_000;
  const RECENT_HISTORY_LIMIT = 3;

  const loading = ref(false);
  const error = ref<string | null>(null);
  const snapshot = ref<DashboardSnapshot | null>(null);
  const refreshing = ref(false);
  const backgroundRefreshing = ref(false);
  const lastRefreshAt = ref<number | null>(null);
  const feedback = ref<DashboardFeedback | null>(null);
  /** Nothing loadable yet → AsyncStateView shows its error/引导 copy. */
  const notReady = computed(() => !loading.value && snapshot.value === null);

  let everLoaded = false;
  let loadSequence = 0;
  let autoRefreshTimer: number | null = null;
  let feedbackTimer: number | null = null;

  function pushFeedback(next: DashboardFeedback): void {
    feedback.value = next;
    if (feedbackTimer !== null) {
      window.clearTimeout(feedbackTimer);
    }
    feedbackTimer = window.setTimeout(() => {
      feedback.value = null;
      feedbackTimer = null;
    }, FEEDBACK_VISIBLE_MS);
  }

  function clearFeedback(): void {
    if (feedbackTimer !== null) {
      window.clearTimeout(feedbackTimer);
      feedbackTimer = null;
    }
    feedback.value = null;
  }

  /** Port of `DashboardRepository.loadDashboard` (parallel fetches). */
  async function loadDashboard(): Promise<void> {
    const isFirstLoad = !everLoaded;
    const sequence = ++loadSequence;
    if (isFirstLoad) {
      loading.value = true;
    }
    try {
      const [toolSummary, projects, versionInfo, history, systemInfo] = await Promise.all([
        miseApi.dashboardToolSummary(),
        loadProjects(),
        loadMiseVersionInfo(),
        miseApi.fetchHistory(),
        resolveSystemInfo(),
      ]);
      if (sequence !== loadSequence) {
        return;
      }
      snapshot.value = {
        title: "环境总览",
        subtitle: "",
        metrics: buildDashboardMetrics(toolSummary, projects, versionInfo, systemInfo),
        recentHistory: history.slice(0, RECENT_HISTORY_LIMIT),
        history,
      };
      everLoaded = true;
    } catch (loadError) {
      if (sequence !== loadSequence) {
        return;
      }
      error.value = loadError instanceof Error ? loadError.message : String(loadError);
      if (!everLoaded) {
        snapshot.value = null;
      }
      throw loadError;
    } finally {
      if (isFirstLoad) {
        loading.value = false;
      }
    }
  }

  /** Port of `_refreshDashboard` (silent = background auto refresh). */
  async function refreshDashboard(options: { silent: boolean }): Promise<void> {
    if (options.silent) {
      if (refreshing.value || backgroundRefreshing.value) {
        return;
      }
      backgroundRefreshing.value = true;
    } else {
      if (refreshing.value) {
        return;
      }
      refreshing.value = true;
    }
    try {
      await loadDashboard();
      if (!options.silent) {
        pushFeedback({ level: "info", message: "环境数据已刷新。" });
      }
    } catch (loadError) {
      if (!options.silent) {
        pushFeedback({
          level: "critical",
          message: formatRefreshError(loadError),
        });
      }
    } finally {
      if (options.silent) {
        backgroundRefreshing.value = false;
      } else {
        refreshing.value = false;
      }
    }
  }

  /** Port of `_handleRefresh` (in-flight guard + 1s debounce). */
  async function handleRefresh(): Promise<void> {
    if (refreshing.value) {
      pushFeedback({ level: "info", message: "正在刷新环境数据,请稍候。" });
      return;
    }
    const now = Date.now();
    if (lastRefreshAt.value !== null && now - lastRefreshAt.value < REFRESH_DEBOUNCE_MS) {
      pushFeedback({ level: "warning", message: "点击过于频繁,请 1 秒后再试。" });
      return;
    }
    lastRefreshAt.value = now;
    await refreshDashboard({ silent: false });
  }

  /** Dart FutureProvider loads on first watch; the view calls this instead. */
  async function ensureLoaded(): Promise<void> {
    if (everLoaded || loading.value) {
      return;
    }
    try {
      await loadDashboard();
    } catch {
      // Initial failure stays visible via `error` / `notReady`.
    }
  }

  /** Dart `_startAutoRefreshTimer` / `_stopAutoRefreshTimer`. */
  function startAutoRefresh(): void {
    if (autoRefreshTimer !== null) {
      return;
    }
    autoRefreshTimer = window.setInterval(() => {
      void refreshDashboard({ silent: true });
    }, AUTO_REFRESH_INTERVAL_MS);
  }

  function stopAutoRefresh(): void {
    if (autoRefreshTimer !== null) {
      window.clearInterval(autoRefreshTimer);
      autoRefreshTimer = null;
    }
  }

  return {
    loading,
    error,
    notReady,
    snapshot,
    refreshing,
    backgroundRefreshing,
    feedback,
    pushFeedback,
    clearFeedback,
    handleRefresh,
    refreshDashboard,
    ensureLoaded,
    startAutoRefresh,
    stopAutoRefresh,
  };
});
