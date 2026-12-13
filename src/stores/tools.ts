/**
 * Pinia store for the Tools page — port of the Dart tools_provider.dart plus
 * the page state / action flow of tools_page.dart (hydration cache, accordion
 * detail loading, refresh, and the confirm → progress → history action flow).
 */
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import {
  miseApi,
  type HealthLevel,
  type HistoryEntry,
  type HistoryStatus,
  type MiseActionProgressEvent,
  type MiseLockfileCleanupReport,
  type MiseRemoteToolVersionRef,
  type ToolRecord,
} from "../lib/mise";
import { onActionProgress } from "../lib/events";
import { homeDir } from "@tauri-apps/api/path";

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/** Port of the Dart ActionPreviewDialogData. */
export interface ActionPreviewData {
  title: string;
  summary: string;
  command: string;
  level: HealthLevel;
  affectedFiles: string[];
  impactScope: string[];
  riskNotes: string[];
  confirmLabel?: string | null;
}

export function requiresConfirmation(data: ActionPreviewData): boolean {
  return data.confirmLabel != null;
}

/** Port of the Dart _ActionProgressState (running-dialog state machine). */
export interface ActionProgressState {
  title: string;
  script: string;
  totalCommands: number;
  completedCommands: number;
  currentCommandIndex: number;
  currentCommand: string;
  status: string;
  logs: string[];
}

export interface FailureDiagnosis {
  summary: string;
  detail: string;
}

/**
 * The Rust payload also carries the optional lockfile cleanup report on
 * `lockfileCleanup` events; mise.ts's narrower type omits it, so widen here.
 */
type ActionProgressEvent = MiseActionProgressEvent & {
  lockfileCleanupReport?: MiseLockfileCleanupReport | null;
};

// ---------------------------------------------------------------------------
// Progress state machine (port of _ActionProgressState)
// ---------------------------------------------------------------------------

export function createProgressState(title: string, command: string): ActionProgressState {
  const commands = parseProgressCommands(command);
  return {
    title,
    script: command,
    totalCommands: commands.length,
    completedCommands: 0,
    currentCommandIndex: 0,
    currentCommand: commands.length === 0 ? command.trim() : commands[0],
    status: "准备执行",
    logs: [],
  };
}

function parseProgressCommands(command: string): string[] {
  return command
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("#"));
}

function appendLogLines(current: string[], output: string): string[] {
  const nextLines = output
    .replaceAll("\r", "\n")
    .split("\n")
    .map((line) => line.trimEnd())
    .filter((line) => line.length > 0);
  if (nextLines.length === 0) {
    return current;
  }
  const next = [...current, ...nextLines];
  return next.length <= 80 ? next : next.slice(next.length - 80);
}

export function applyProgressEvent(
  state: ActionProgressState,
  rawEvent: MiseActionProgressEvent,
): ActionProgressState {
  const event = rawEvent as ActionProgressEvent;
  switch (event.type) {
    case "commandStarted":
      return {
        ...state,
        currentCommandIndex: event.commandIndex,
        currentCommand: event.command,
        status: `正在执行 ${event.commandIndex}/${event.totalCommands}`,
        logs: appendLogLines(state.logs, `$ ${event.command}`),
      };
    case "output":
      return {
        ...state,
        currentCommandIndex: event.commandIndex,
        currentCommand: event.command,
        status: `正在执行 ${event.commandIndex}/${event.totalCommands}`,
        logs: appendLogLines(state.logs, event.output ?? ""),
      };
    case "commandFinished":
      return {
        ...state,
        completedCommands: event.exitCode === 0 ? event.commandIndex : state.completedCommands,
        currentCommandIndex: event.commandIndex,
        currentCommand: event.command,
        status:
          event.exitCode === 0
            ? `已完成 ${event.commandIndex}/${event.totalCommands}`
            : "执行失败，正在整理结果",
        logs: appendLogLines(state.logs, `exit ${event.exitCode ?? -1}`),
      };
    case "lockfileCleanup":
      return {
        ...state,
        status: "已处理异常状态",
        logs: appendLogLines(
          state.logs,
          formatLockfileCleanupDetail(event.lockfileCleanupReport) ?? "",
        ),
      };
  }
}

/** Port of _ActionProgressState.progressValue. */
export function progressValue(state: ActionProgressState): number | null {
  if (state.totalCommands === 0) {
    return null;
  }
  const runningOffset = state.currentCommandIndex > state.completedCommands ? 0.35 : 0;
  const value = (state.completedCommands + runningOffset) / state.totalCommands;
  return Math.min(1, Math.max(0, value));
}

/** Port of _ActionProgressState.stepLabel. */
export function progressStepLabel(state: ActionProgressState): string {
  if (state.totalCommands === 0) {
    return "准备中";
  }
  const index = state.currentCommandIndex === 0 ? 1 : state.currentCommandIndex;
  return `${index}/${state.totalCommands}`;
}

// ---------------------------------------------------------------------------
// Lockfile cleanup report detail (port of Dart MiseLockfileCleanupReport.detail)
// ---------------------------------------------------------------------------

const SHELL_QUOTE_WRAP = "'\"'\"'";

function shellEscape(value: string): string {
  if (value.length === 0) {
    return "''";
  }
  return `'${value.replaceAll("'", SHELL_QUOTE_WRAP)}'`;
}

export function formatLockfileCleanupDetail(
  report: MiseLockfileCleanupReport | null | undefined,
): string | null {
  if (!report) {
    return null;
  }
  const hasFindings =
    report.removedPaths.length > 0 ||
    report.failedPaths.length > 0 ||
    report.detectedPaths.length > 0;
  if (!hasFindings) {
    return null;
  }

  const parts: string[] = [];
  if (report.removedPaths.length > 0) {
    parts.push(`已自动清理 ${report.removedPaths.length} 个可能残留的 mise 锁文件。`);
    for (const path of report.removedPaths) {
      parts.push(`已清理: ${path}`);
    }
  }
  if (report.failedPaths.length > 0) {
    parts.push(
      `有 ${report.failedPaths.length} 个锁文件未能自动删除，可以确认没有其他 mise 进程后手动删除。`,
    );
    for (const path of report.failedPaths) {
      parts.push(`需手动处理: rm -f ${shellEscape(path)}`);
    }
  }
  for (const path of report.detectedPaths) {
    parts.push(`检测到锁路径: ${path}`);
  }
  return parts.join("\n");
}

// ---------------------------------------------------------------------------
// Failure diagnosis (port of mise_process_service.dart diagnoseMiseCommandFailure)
// ---------------------------------------------------------------------------

export function diagnoseMiseCommandFailure(
  command: string,
  stdout: string | null,
  stderr: string | null,
): FailureDiagnosis | null {
  const combined = [stdout ?? "", stderr ?? ""]
    .filter((item) => item.trim().length > 0)
    .join("\n")
    .toLowerCase();

  if (combined.length === 0) {
    return null;
  }

  if (combined.includes("make: command not found")) {
    return {
      summary: "缺少 make，当前机器还不具备源码编译依赖。",
      detail:
        `${command} 执行失败。错误输出显示系统找不到 \`make\`，这类像 Redis 一样需要本地编译的工具通常还依赖 Xcode Command Line Tools。` +
        " 先执行 `xcode-select --install`，再用 `make --version` 和 `clang --version` 确认命令可用，然后重试。" +
        " 已保留实际 CLI 和原始错误输出。",
    };
  }

  if (
    combined.includes("c compiler") ||
    combined.includes("clang: command not found") ||
    combined.includes("gcc: command not found") ||
    combined.includes("no acceptable c compiler found")
  ) {
    return {
      summary: "缺少 C 编译工具链，当前机器无法完成源码构建。",
      detail:
        `${command} 执行失败。错误输出显示系统缺少可用的 C 编译器。` +
        " 在 macOS 上先安装 Xcode Command Line Tools：`xcode-select --install`，然后确认 `clang --version`、`make --version` 可运行后再重试。" +
        " 已保留实际 CLI 和原始错误输出。",
    };
  }

  return null;
}

// ---------------------------------------------------------------------------
// Affected tools / files (port of tools_page.dart helpers)
// ---------------------------------------------------------------------------

const AFFECTED_TOOL_PATTERN =
  /mise\s+install\s+([a-zA-Z0-9._-]+)|mise\s+uninstall\s+(?:--all\s+)?([a-zA-Z0-9._-]+)|mise\s+use\s+(?:--global\s+)?(?:--remove\s+)?([a-zA-Z0-9._-]+)/gi;

export function extractAffectedToolIds(command: string): string[] {
  const toolIds = new Set<string>();
  for (const match of command.matchAll(AFFECTED_TOOL_PATTERN)) {
    const toolId = (match[1] ?? match[2] ?? match[3])?.trim();
    if (toolId) {
      toolIds.add(toolId);
    }
  }
  return [...toolIds];
}

let cachedHomeDir: string | null | undefined;

async function resolveHomeDir(): Promise<string | null> {
  if (cachedHomeDir !== undefined) {
    return cachedHomeDir;
  }
  try {
    const value = await homeDir();
    cachedHomeDir = value != null && value.length > 0 ? value : null;
  } catch {
    cachedHomeDir = null;
  }
  return cachedHomeDir;
}

/** Port of tools_page.dart _affectedFilesForToolCommand (async: resolves HOME). */
export async function affectedFilesForToolCommand(command: string): Promise<string[]> {
  const normalized = command.toLowerCase();
  const files: string[] = [];

  if (normalized.includes("mise use --global ")) {
    const home = await resolveHomeDir();
    files.push(home ? `${home}/.config/mise/config.toml` : "~/.config/mise/config.toml");
  } else if (normalized.includes("mise use ")) {
    // Dart uses Directory.current.path; the desktop shell has no cwd seam, so
    // the project-level target stays relative.
    files.push("mise.toml");
  }

  if (normalized.includes("mise install ")) {
    files.push("mise 安装缓存 / 已安装版本");
  }

  if (normalized.includes("mise uninstall ")) {
    files.push("mise 安装缓存 / 已安装版本");
  }

  return files;
}

// ---------------------------------------------------------------------------
// Version comparison + install suggestions
// (port of mise_cli_service.dart compareToolVersions and tools_page.dart
// selectVersionSuggestions)
// ---------------------------------------------------------------------------

type VersionToken = { kind: "numeric"; value: number } | { kind: "text"; value: string };

function parseVersionTokens(input: string): VersionToken[] {
  const tokens: VersionToken[] = [];
  for (const match of input.matchAll(/\d+|[A-Za-z]+/g)) {
    const value = match[0];
    const numeric = Number.parseInt(value, 10);
    tokens.push(
      Number.isNaN(numeric)
        ? { kind: "text", value: value.toLowerCase() }
        : { kind: "numeric", value: numeric },
    );
  }
  return tokens;
}

function compareVersionTokens(left: VersionToken, right: VersionToken): number {
  if (left.kind === "numeric" && right.kind === "numeric") {
    return left.value === right.value ? 0 : left.value < right.value ? -1 : 1;
  }
  if (left.kind === "numeric") {
    return -1;
  }
  if (right.kind === "numeric") {
    return 1;
  }
  return left.value === right.value ? 0 : left.value < right.value ? -1 : 1;
}

function remainingTokenWeight(tokens: VersionToken[], startIndex: number): number {
  for (let index = startIndex; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (token.kind === "numeric" && token.value === 0) {
      continue;
    }
    return 1;
  }
  return 0;
}

export function compareToolVersions(left: string, right: string): number {
  const leftTokens = parseVersionTokens(left);
  const rightTokens = parseVersionTokens(right);
  const limit = Math.max(leftTokens.length, rightTokens.length);

  for (let index = 0; index < limit; index += 1) {
    if (index >= leftTokens.length) {
      return remainingTokenWeight(rightTokens, index) === 0 ? 0 : -1;
    }
    if (index >= rightTokens.length) {
      return remainingTokenWeight(leftTokens, index) === 0 ? 0 : 1;
    }
    const compared = compareVersionTokens(leftTokens[index], rightTokens[index]);
    if (compared !== 0) {
      return compared;
    }
  }
  return 0;
}

function majorVersionKey(input: string): string {
  const match = /(\d+)/.exec(input);
  return match ? match[1] : input;
}

function isJavaRuntimeOnlySuggestion(version: string): boolean {
  const normalized = version.toLowerCase();
  return normalized.includes("-jre") || normalized.includes("+jre");
}

export function selectVersionSuggestions(versions: MiseRemoteToolVersionRef[]): string[] {
  const stableVersions = versions.filter(
    (version) =>
      !version.rolling &&
      !(version.tool === "java" && isJavaRuntimeOnlySuggestion(version.version)),
  );
  const source = stableVersions.length > 0 ? stableVersions : versions;
  if (source.length === 0) {
    return [];
  }

  const latestByMajor = new Map<string, string>();
  for (const version of source) {
    const value = version.version.trim();
    if (value.length === 0) {
      continue;
    }
    const majorKey = majorVersionKey(value);
    const current = latestByMajor.get(majorKey);
    if (current === undefined || compareToolVersions(value, current) > 0) {
      latestByMajor.set(majorKey, value);
    }
  }

  return [...latestByMajor.values()]
    .toSorted((left, right) => compareToolVersions(right, left))
    .slice(0, 5);
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

function formatTimestamp(): string {
  const now = new Date();
  const hours = String(now.getHours()).padStart(2, "0");
  const minutes = String(now.getMinutes()).padStart(2, "0");
  return `${hours}:${minutes}`;
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

async function fetchRemoteVersionSuggestions(tool: string): Promise<string[]> {
  const versions = await miseApi.lsRemote(tool);
  return selectVersionSuggestions(versions);
}

function buildHistoryEntry(input: {
  command: string;
  detail: string;
  level: HealthLevel;
  status: HistoryStatus;
  exitCode?: number | null;
  durationMs?: number | null;
  stdout?: string | null;
  stderr?: string | null;
  stdoutSnippet?: string | null;
  stderrSnippet?: string | null;
}): HistoryEntry {
  return {
    command: input.command,
    timestamp: formatTimestamp(),
    detail: input.detail,
    level: input.level,
    status: input.status,
    exitCode: input.exitCode ?? null,
    durationMs: input.durationMs ?? null,
    stdout: input.stdout ?? null,
    stderr: input.stderr ?? null,
    stdoutSnippet: input.stdoutSnippet ?? null,
    stderrSnippet: input.stderrSnippet ?? null,
  };
}

async function appendHistoryEntry(entry: HistoryEntry) {
  try {
    await miseApi.appendHistoryEntry(entry);
  } catch {
    // History persistence is best-effort; never block the action flow on it.
  }
}

function recordActionCancellation(data: ActionPreviewData) {
  if (!requiresConfirmation(data)) {
    return;
  }
  const entry = buildHistoryEntry({
    command: data.command,
    detail: `用户取消了 ${data.title}。`,
    level: "info",
    status: "canceled",
  });
  void appendHistoryEntry(entry);
}

export const useToolsStore = defineStore("tools", () => {
  const tools = ref<ToolRecord[]>([]);
  const toolsLoading = ref(false);
  const toolsError = ref<string | null>(null);

  // Accordion detail state (port of the Dart page-level sets/map).
  const selectedToolId = ref<string | null>(null);
  const requestedToolIds = ref(new Set<string>());
  const loadingToolIds = ref(new Set<string>());
  const failedToolIds = ref(new Set<string>());
  const hydratedTools = ref<Record<string, ToolRecord>>({});
  const refreshing = ref(false);

  // Action flow state (running dialog + failure dialog + snackbar feedback).
  const activeAction = ref<ActionProgressState | null>(null);
  const failureEntry = ref<HistoryEntry | null>(null);
  const feedback = ref<string | null>(null);

  let feedbackTimer: ReturnType<typeof setTimeout> | null = null;

  const displayTools = computed(() =>
    tools.value.map((tool) => hydratedTools.value[tool.id] ?? tool),
  );

  function showFeedback(message: string) {
    feedback.value = message;
    if (feedbackTimer !== null) {
      clearTimeout(feedbackTimer);
    }
    feedbackTimer = setTimeout(() => {
      feedback.value = null;
      feedbackTimer = null;
    }, 4000);
  }

  function clearFeedback() {
    if (feedbackTimer !== null) {
      clearTimeout(feedbackTimer);
      feedbackTimer = null;
    }
    feedback.value = null;
  }

  async function loadTools() {
    toolsLoading.value = true;
    toolsError.value = null;
    try {
      tools.value = await miseApi.fetchTools();
    } catch (error) {
      toolsError.value = errorMessage(error);
    } finally {
      toolsLoading.value = false;
    }
  }

  function invalidateHydration(toolIds: string[]) {
    if (toolIds.length === 0) {
      hydratedTools.value = {};
      requestedToolIds.value = new Set();
      loadingToolIds.value = new Set();
      failedToolIds.value = new Set();
      return;
    }
    const hydrated = { ...hydratedTools.value };
    const requested = new Set(requestedToolIds.value);
    const loading = new Set(loadingToolIds.value);
    const failed = new Set(failedToolIds.value);
    for (const toolId of toolIds) {
      delete hydrated[toolId];
      requested.delete(toolId);
      loading.delete(toolId);
      failed.delete(toolId);
    }
    hydratedTools.value = hydrated;
    requestedToolIds.value = requested;
    loadingToolIds.value = loading;
    failedToolIds.value = failed;
  }

  /** Port of _loadToolDetail (hydration is always fetched fresh, i.e. force). */
  async function loadToolDetail(toolId: string) {
    if (loadingToolIds.value.has(toolId)) {
      return;
    }

    requestedToolIds.value = new Set([...requestedToolIds.value, toolId]);
    loadingToolIds.value = new Set([...loadingToolIds.value, toolId]);
    const failed = new Set(failedToolIds.value);
    failed.delete(toolId);
    failedToolIds.value = failed;

    try {
      const baseTool = tools.value.find((tool) => tool.id === toolId);
      if (!baseTool) {
        throw new Error(`tool not found: ${toolId}`);
      }
      const detail = await miseApi.hydrateTool(baseTool);
      hydratedTools.value = { ...hydratedTools.value, [toolId]: detail };
      const nextFailed = new Set(failedToolIds.value);
      nextFailed.delete(toolId);
      failedToolIds.value = nextFailed;
    } catch {
      showFeedback("读取版本详情失败，请稍后重试。");
      failedToolIds.value = new Set([...failedToolIds.value, toolId]);
    } finally {
      const loading = new Set(loadingToolIds.value);
      loading.delete(toolId);
      loadingToolIds.value = loading;
    }
  }

  /** Port of _selectTool: tap toggles the accordion and lazily loads detail. */
  function selectTool(toolId: string) {
    if (selectedToolId.value === toolId) {
      selectedToolId.value = null;
      return;
    }

    selectedToolId.value = toolId;
    requestedToolIds.value = new Set([...requestedToolIds.value, toolId]);

    if (
      !loadingToolIds.value.has(toolId) &&
      !(toolId in hydratedTools.value) &&
      !failedToolIds.value.has(toolId)
    ) {
      void loadToolDetail(toolId);
    }
  }

  function retryToolDetail(toolId: string) {
    void loadToolDetail(toolId);
  }

  /** Port of _refreshTools. */
  async function refreshTools() {
    if (refreshing.value) {
      showFeedback("工具数据正在刷新，请稍候。");
      return;
    }

    refreshing.value = true;
    invalidateHydration([]);

    try {
      await loadTools();
      const selectedId = selectedToolId.value;
      if (selectedId != null) {
        await loadToolDetail(selectedId);
      }
      showFeedback("工具状态已刷新。");
    } catch {
      showFeedback("刷新工具状态失败，请稍后重试。");
    } finally {
      refreshing.value = false;
    }
  }

  /** Called when the user dismisses a confirmation dialog (Dart: canceled entry). */

  /**
   * Port of _openToolActionPreview's execution half: run the script while the
   * view renders the progress dialog from `activeAction`, then append a
   * history entry, refresh data, and surface feedback / the failure dialog.
   */
  async function executeAction(data: ActionPreviewData) {
    activeAction.value = createProgressState(data.title, data.command);

    let snackMessage: string | null = null;
    try {
      const result = await miseApi.runActionScript(data.command);
      const success = result.isSuccess;
      const cleanupDetail = formatLockfileCleanupDetail(result.lockfileCleanupReport);
      const diagnosis = success
        ? null
        : diagnoseMiseCommandFailure(data.command, result.stdout, result.stderr);

      const entry = buildHistoryEntry({
        command: data.command,
        detail: success
          ? `已通过界面执行 ${data.title}。`
          : appendLockfileCleanupDetail(
              diagnosis?.detail ?? `${data.title} 执行失败，已保留实际 CLI 和错误输出。`,
              cleanupDetail,
            ),
        level: success ? data.level : "warning",
        status: success ? "success" : "failure",
        exitCode: result.exitCode,
        durationMs: result.durationMs,
        stdout: result.stdout,
        stderr: result.stderr,
        stdoutSnippet: result.stdoutSnippet,
        stderrSnippet: result.stderrSnippet,
      });
      await appendHistoryEntry(entry);

      if (success) {
        const affectedToolIds = extractAffectedToolIds(data.command);
        invalidateHydration(affectedToolIds);
        await loadTools();
        for (const toolId of affectedToolIds) {
          if (toolId === selectedToolId.value) {
            void loadToolDetail(toolId);
          }
        }
        snackMessage = `${data.title} 已执行完成。`;
      } else {
        const cleanedLockfiles = result.lockfileCleanupReport.removedPaths.length > 0;
        snackMessage = cleanedLockfiles
          ? `${data.title} 执行失败，已清理残留锁文件。`
          : diagnosis
            ? `${data.title} 执行失败：${diagnosis.summary}`
            : `${data.title} 执行失败，已打开错误详情。`;
        failureEntry.value = entry;
      }
    } catch (error) {
      const message = errorMessage(error);
      const entry = buildHistoryEntry({
        command: data.command,
        detail: `${data.title} 执行异常，界面已拦截并保留错误信息。`,
        level: "warning",
        status: "failure",
        exitCode: -1,
        stderr: message,
        stderrSnippet: message,
      });
      await appendHistoryEntry(entry);
      failureEntry.value = entry;
      snackMessage = `${data.title} 执行异常，已打开错误详情。`;
    } finally {
      activeAction.value = null;
    }

    showFeedback(snackMessage);
  }

  function dismissFailureEntry() {
    failureEntry.value = null;
  }

  // The Rust backend emits `mise-action-progress` on the window; route events
  // into the running action's state (registered once for the app lifetime).
  void onActionProgress((event: MiseActionProgressEvent) => {
    if (activeAction.value != null) {
      activeAction.value = applyProgressEvent(activeAction.value, event);
    }
  });

  return {
    tools,
    toolsLoading,
    toolsError,
    selectedToolId,
    requestedToolIds,
    loadingToolIds,
    failedToolIds,
    hydratedTools,
    refreshing,
    activeAction,
    failureEntry,
    feedback,
    displayTools,
    showFeedback,
    clearFeedback,
    loadTools,
    loadToolDetail,
    selectTool,
    retryToolDetail,
    refreshTools,
    fetchRemoteVersionSuggestions,
    recordActionCancellation,
    executeAction,
    dismissFailureEntry,
  };
});

function appendLockfileCleanupDetail(detail: string, cleanupDetail: string | null): string {
  const value = cleanupDetail?.trim();
  if (value == null || value.length === 0) {
    return detail;
  }
  return `${detail}\n\n${value}`;
}
