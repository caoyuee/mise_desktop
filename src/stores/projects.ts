/**
 * Pinia port of the Flutter projects feature:
 * - lib/features/projects/application/projects_provider.dart
 *   (projectsProvider / projectCoverageProvider),
 * - lib/repositories/projects_repository.dart (scan-directory CRUD +
 *   coverage snapshot),
 * - the page-level flows in
 *   lib/features/projects/presentation/projects_page.dart (debounced manual
 *   refresh with history entry, scan-directory add/remove/toggle validation,
 *   feedback copy).
 */
import { computed, ref } from "vue";
import { defineStore } from "pinia";
import { miseApi } from "../lib/mise";
import type {
  HistoryEntry,
  ProjectRecord,
  ProjectToolBinding,
  ScanDirectoryRecord,
} from "../lib/mise";

/** Manual-rescan debounce (Dart `_refreshDebounce = Duration(seconds: 1)`). */
const REFRESH_DEBOUNCE_MS = 1000;

/** Port of the Dart `ScanDirectoryRisk` record. */
export interface ScanDirectoryRisk {
  path: string;
  message: string;
}

export type AddDirectoryOutcome =
  | { kind: "added"; message: string }
  | { kind: "duplicate"; message: string }
  | { kind: "covered"; message: string }
  | { kind: "invalid"; message: string }
  | { kind: "risk"; risk: ScanDirectoryRisk };

export interface OverrideRowData {
  projectName: string;
  projectPath: string;
  tool: string;
  projectVersion: string;
  globalVersion: string;
  scanRootPath: string;
  scanRootName: string;
}

/** Port of `_normalizeComparablePath` — backslashes to slashes, no trailing slash. */
export function normalizeComparablePath(path: string): string {
  let normalized = path.replaceAll("\\", "/");
  while (normalized.endsWith("/")) {
    normalized = normalized.slice(0, -1);
  }
  return normalized;
}

/** Port of `_containsPath` — equality or slash-separated descendant. */
export function containsPath(parent: string, child: string): boolean {
  const normalizedParent = normalizeComparablePath(parent);
  const normalizedChild = normalizeComparablePath(child);
  return normalizedChild === normalizedParent || normalizedChild.startsWith(`${normalizedParent}/`);
}

/** Port of `ScanDirectoryRecord.name` / `_OverrideRowData.scanRootName`. */
export function pathBasename(path: string): string {
  const normalized = path.replaceAll("\\", "/");
  const parts = normalized.split("/");
  return parts.length === 0 ? path : (parts[parts.length - 1] ?? path);
}

/** Port of `_normalizeRiskPath` (lowercased, trailing separators stripped). */
function normalizeRiskPath(path: string): string {
  let normalized = path.trim().replaceAll("\\", "/");
  while (normalized.length > 1 && normalized.endsWith("/") && !/^[a-z]:\/$/i.test(normalized)) {
    normalized = normalized.slice(0, -1);
  }
  return normalized.toLowerCase();
}

/** Port of `scanDirectoryRiskForPath` — warns before scanning huge roots. */
export function scanDirectoryRiskForPath(path: string): ScanDirectoryRisk | null {
  const normalized = normalizeRiskPath(path);
  if (!normalized) {
    return null;
  }

  if (/^[a-z]:\/$/.test(normalized)) {
    return { path, message: "你选择的是 Windows 磁盘根目录。" };
  }

  if (/^\/\/[^/]+\/[^/]+$/.test(normalized)) {
    return { path, message: "你选择的是整个网络共享根目录。" };
  }

  if (normalized === "/") {
    return { path, message: "你选择的是系统根目录。" };
  }

  if (normalized === "/volumes" || /^\/volumes\/[^/]+$/.test(normalized)) {
    return { path, message: "你选择的是 macOS 磁盘卷根目录。" };
  }

  if (
    /^\/mnt\/[^/]+$/.test(normalized) ||
    /^\/media\/[^/]+\/[^/]+$/.test(normalized) ||
    /^\/run\/media\/[^/]+\/[^/]+$/.test(normalized)
  ) {
    return { path, message: "你选择的是 Linux 挂载磁盘根目录。" };
  }

  return null;
}

/** Port of `ProjectToolBinding.overridesGlobal`. */
export function bindingOverridesGlobal(binding: ProjectToolBinding): boolean {
  return (
    binding.declaredInProject &&
    binding.declaredInGlobal &&
    binding.projectVersion !== binding.globalVersion
  );
}

/** Port of `ProjectRecord.hasOverrideRisk`. */
export function hasOverrideRisk(project: ProjectRecord): boolean {
  return project.bindings.some(bindingOverridesGlobal);
}

/** Dart `String.compareTo` on lowercased strings (code-unit order). */
export function compareLowercase(left: string, right: string): number {
  const a = left.toLowerCase();
  const b = right.toLowerCase();
  if (a < b) return -1;
  if (a > b) return 1;
  return 0;
}

/** Port of `_buildOverrideRows` — one row per binding that overrides global. */
function buildOverrideRows(projects: ProjectRecord[]): OverrideRowData[] {
  const rows: OverrideRowData[] = [];
  for (const project of projects) {
    for (const binding of project.bindings) {
      if (!bindingOverridesGlobal(binding)) {
        continue;
      }
      rows.push({
        projectName: project.name,
        projectPath: project.path,
        tool: binding.name,
        projectVersion: binding.projectVersion,
        globalVersion: binding.globalVersion,
        scanRootPath: project.scanRootPath,
        scanRootName: pathBasename(project.scanRootPath),
      });
    }
  }

  rows.sort(
    (a, b) => compareLowercase(a.projectName, b.projectName) || compareLowercase(a.tool, b.tool),
  );
  return rows;
}

/** Best-effort port of `_normalizePath`: the backend command
 * (`mise_add_scan_directory`) canonicalizes `~/` and relative segments, so the
 * UI only trims and strips trailing separators (keeping Windows drive roots). */
function normalizeInputPath(path: string): string {
  const trimmed = path.trim();
  if (!trimmed) {
    return "";
  }
  let normalized = trimmed.replaceAll("\\", "/");
  while (normalized.length > 1 && normalized.endsWith("/") && !/^[a-z]:\/$/i.test(normalized)) {
    normalized = normalized.slice(0, -1);
  }
  return normalized;
}

function toErrorMessage(cause: unknown): string {
  if (cause instanceof Error) {
    return cause.message;
  }
  return typeof cause === "string" ? cause : String(cause);
}

/** Port of `isMiseCommandUnavailable` heuristics on the string error surface. */
function isMiseUnavailable(message: string): boolean {
  const normalized = message.toLowerCase();
  return (
    normalized.includes("unable to launch mise") ||
    normalized.includes("no such file or directory") ||
    normalized.includes("cannot find the file specified") ||
    normalized.includes("not found") ||
    normalized.includes("no such file")
  );
}

/** Port of `_formatRefreshError`. */
function formatScanError(message: string): string {
  return isMiseUnavailable(message) ? "扫描失败：未检测到 mise CLI。" : "扫描失败，请稍后重试。";
}

/** Port of `_formatNow` — `HH:mm` timestamp for the history entry. */
function formatClockNow(): string {
  const now = new Date();
  return `${String(now.getHours()).padStart(2, "0")}:${String(now.getMinutes()).padStart(2, "0")}`;
}

async function appendRefreshHistory(): Promise<void> {
  const entry: HistoryEntry = {
    command: "mise ls --json",
    timestamp: formatClockNow(),
    detail: "用户手动刷新了项目覆盖扫描结果。",
    level: "info",
    status: "success",
    exitCode: 0,
    durationMs: null,
    stdout: null,
    stderr: null,
    stdoutSnippet: null,
    stderrSnippet: null,
  };
  await miseApi.appendHistoryEntry(entry);
}

export const useProjectsStore = defineStore("projects", () => {
  const directories = ref<ScanDirectoryRecord[]>([]);
  const projects = ref<ProjectRecord[]>([]);
  const loading = ref(false);
  const error = ref<string | null>(null);
  const scanning = ref(false);
  const feedback = ref<string | null>(null);
  const homeConfigPath = ref<string | null>(null);

  let lastRefreshAt = 0;

  const overrideRows = computed<OverrideRowData[]>(() => buildOverrideRows(projects.value));
  const projectCount = computed(() => projects.value.length);
  const overrideProjectCount = computed(() => projects.value.filter(hasOverrideRisk).length);

  /** Port of `_watchPaths` — global config plus every project config file. */
  const watchPaths = computed<string[]>(() => {
    const paths = new Set<string>();
    if (homeConfigPath.value) {
      paths.add(homeConfigPath.value);
    }
    for (const project of projects.value) {
      paths.add(project.configPath);
      for (const configPath of project.configPaths) {
        paths.add(configPath);
      }
    }
    return [...paths].toSorted();
  });

  function setFeedback(message: string | null): void {
    feedback.value = message;
  }

  /** Best-effort `$HOME/.config/mise/config.toml` discovery. Dart reads
   * `Platform.environment['HOME']` directly; the web layer has no env command,
   * so fall back to `mise env` output and skip the global path when absent. */
  async function discoverHomeConfigPath(): Promise<void> {
    try {
      const environment = await miseApi.environment();
      const home = environment["HOME"];
      if (home) {
        homeConfigPath.value = `${home}/.config/mise/config.toml`;
      }
    } catch {
      // Watcher target only — safe to skip when mise env is unavailable.
    }
  }

  /** Loads directories + projects (port of `loadCoverageSnapshot`); throws so
   * `refresh` can mirror the Dart error flow. */
  async function fetchCoverage(): Promise<void> {
    const nextDirectories = await miseApi.fetchScanDirectories();
    const nextProjects = await miseApi.fetchProjects(nextDirectories);
    directories.value = nextDirectories;
    projects.value = nextProjects;
    error.value = null;
    if (!homeConfigPath.value) {
      void discoverHomeConfigPath();
    }
  }

  /** Initial / silent coverage load. Silent failures keep the last snapshot
   * visible and surface the error through the feedback bar instead. */
  async function loadCoverage(options: { silent?: boolean } = {}): Promise<void> {
    const silent = options.silent ?? false;
    if (!silent) {
      loading.value = true;
    }
    try {
      await fetchCoverage();
    } catch (cause) {
      const message = toErrorMessage(cause);
      if (silent) {
        setFeedback(formatScanError(message));
      } else {
        error.value = message;
      }
    } finally {
      if (!silent) {
        loading.value = false;
      }
    }
  }

  /** Port of `_handleRefresh` — guarded, debounced manual rescan. */
  async function refresh(): Promise<boolean> {
    if (scanning.value) {
      setFeedback("正在扫描目录，请稍候。");
      return false;
    }
    const now = Date.now();
    if (lastRefreshAt !== 0 && now - lastRefreshAt < REFRESH_DEBOUNCE_MS) {
      setFeedback("点击过于频繁，请 1 秒后再试。");
      return false;
    }
    lastRefreshAt = now;
    scanning.value = true;
    try {
      await fetchCoverage();
      await appendRefreshHistory();
      setFeedback("扫描结果已刷新。");
      return true;
    } catch (cause) {
      setFeedback(formatScanError(toErrorMessage(cause)));
      return false;
    } finally {
      scanning.value = false;
    }
  }

  /** Port of `_handleAddDirectory` — validation, risk-confirm handshake and
   * post-add feedback. The view renders the dialogs; the store owns the flow.
   * Note: the Dart version additionally refuses paths that do not exist on
   * disk; the web layer has no filesystem command for that check (flagged for
   * the shared layer). */
  async function submitDirectory(
    rawPath: string,
    options: { riskConfirmed?: boolean } = {},
  ): Promise<AddDirectoryOutcome> {
    const inputPath = normalizeInputPath(rawPath);
    if (!inputPath) {
      return { kind: "invalid", message: "" };
    }

    const existing = directories.value;
    const duplicate = existing.find(
      (directory) => normalizeComparablePath(directory.path) === normalizeComparablePath(inputPath),
    );
    if (duplicate && duplicate.enabled) {
      setFeedback("这个扫描目录已经存在。");
      return { kind: "duplicate", message: "这个扫描目录已经存在。" };
    }

    const coveredByAncestor = existing.find(
      (directory) =>
        directory.enabled &&
        directory.path !== inputPath &&
        containsPath(directory.path, inputPath),
    );
    if (coveredByAncestor) {
      const message = `这个目录已经被 ${coveredByAncestor.path} 包含，不再重复添加。`;
      setFeedback(message);
      return { kind: "covered", message };
    }

    const risk = scanDirectoryRiskForPath(inputPath);
    if (risk && !options.riskConfirmed) {
      return { kind: "risk", risk };
    }

    const before = directories.value;
    directories.value = await miseApi.addScanDirectory(inputPath);
    await loadCoverage({ silent: true });

    const reEnabled = before.some(
      (directory) =>
        !directory.enabled &&
        directories.value.some((next) => next.path === directory.path && next.enabled),
    );
    if (reEnabled) {
      setFeedback("已重新启用扫描目录。");
      return { kind: "added", message: "已重新启用扫描目录。" };
    }

    const coveredChildren = before.filter(
      (directory) =>
        directory.enabled && !directories.value.some((next) => next.path === directory.path),
    ).length;
    if (coveredChildren > 0) {
      const message = `已添加扫描目录，并自动去重 ${coveredChildren} 个被包含的子目录。`;
      setFeedback(message);
      return { kind: "added", message };
    }

    setFeedback("已添加扫描目录。");
    return { kind: "added", message: "已添加扫描目录。" };
  }

  /** Port of `_handleRemoveDirectory` (confirm dialog handled by the view). */
  async function removeDirectory(directory: ScanDirectoryRecord): Promise<void> {
    directories.value = await miseApi.removeScanDirectory(directory.path);
    await loadCoverage({ silent: true });
    setFeedback("扫描目录已删除。");
  }

  /** Port of `_handleToggleDirectory`. */
  async function toggleDirectory(directory: ScanDirectoryRecord, enabled: boolean): Promise<void> {
    directories.value = await miseApi.setScanDirectoryEnabled(directory.path, enabled);
    await loadCoverage({ silent: true });
  }

  return {
    directories,
    projects,
    loading,
    error,
    scanning,
    feedback,
    homeConfigPath,
    overrideRows,
    projectCount,
    overrideProjectCount,
    watchPaths,
    setFeedback,
    loadCoverage,
    refresh,
    submitDirectory,
    removeDirectory,
    toggleDirectory,
  };
});
