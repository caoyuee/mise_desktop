/**
 * Config 页面 store — 移植自 Flutter 版 config_provider.dart，并把
 * config_page.dart 中四个编辑对话框（文档编辑 / 运行时设置 / 网络代理 /
 * Java 别名）的"草稿 -> 预览 diff -> 确认保存 + 写历史"状态机一并收拢。
 */
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { onConfigChanged } from "../lib/events";
import { miseApi } from "../lib/mise";
import type {
  ConfigDocumentData,
  ConfigProxySetting,
  ConfigProxySettingsData,
  ConfigRuntimeSetting,
  ConfigRuntimeSettingsData,
  ConfigSavePreview,
  ConfigWorkspaceData,
  HealthLevel,
  HistoryEntry,
  ProjectRecord,
} from "../lib/mise";

// ---------------------------------------------------------------------------
// 编辑器类型
// ---------------------------------------------------------------------------

export type ConfigEditorKind = "document" | "runtime" | "proxy" | "java";

export interface ConfigEditorState {
  kind: ConfigEditorKind;
  /** 当前编辑的目标文档（runtime/proxy 时为其所属 document）。 */
  document: ConfigDocumentData;
  runtimeSettings: ConfigRuntimeSetting[];
  proxySettings: ConfigProxySetting[];
}

/** 从路径取文件名（TS 侧 ConfigDocumentData 没有 Flutter 版的 fileName 字段）。 */
export function configFileName(document: ConfigDocumentData): string {
  const segments = document.path.split(/[\\/]/);
  return segments[segments.length - 1] || document.path;
}

// ---------------------------------------------------------------------------
// Java 别名 TOML 处理（对应 config_page.dart 顶部的纯函数）
// ---------------------------------------------------------------------------

const JAVA_ALIAS_SECTION = "tool_alias.java.versions";

const JAVA_ALIAS_DEFAULTS: Record<string, string> = {
  "8": "corretto-8",
  "11": "corretto-11",
  "17": "corretto-17",
  "18": "corretto-18",
  "19": "corretto-19",
  "20": "corretto-20",
  "21": "corretto-21",
  "22": "corretto-22",
  "23": "corretto-23",
  "24": "corretto-24",
  "25": "corretto-25",
};

function escapeTomlString(value: string): string {
  return value.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
}

function stripTomlQuotes(value: string): string {
  const trimmed = value.trim();
  if (trimmed.length < 2) return trimmed;
  const quote = trimmed[0];
  if ((quote !== '"' && quote !== "'") || trimmed[trimmed.length - 1] !== quote) {
    return trimmed;
  }
  return trimmed.slice(1, -1).replace(/\\"/g, '"');
}

function findTomlSectionStart(lines: string[], sectionName: string): number {
  const header = `[${sectionName}]`;
  return lines.findIndex((line) => line.trim() === header);
}

function findTomlSectionEnd(lines: string[], sectionStart: number): number {
  for (let index = sectionStart + 1; index < lines.length; index += 1) {
    const trimmed = lines[index].trim();
    if (trimmed.startsWith("[") && trimmed.endsWith("]")) return index;
  }
  return lines.length;
}

function extractTomlSection(content: string, sectionName: string): string | null {
  const normalized = normalizeEditorContent(content);
  if (normalized === "") return null;
  const lines = normalized.split("\n");
  const sectionStart = findTomlSectionStart(lines, sectionName);
  if (sectionStart === -1) return null;
  const sectionEnd = findTomlSectionEnd(lines, sectionStart);
  return lines.slice(sectionStart, sectionEnd).join("\n");
}

function parseJavaAliasAssignments(content: string): Record<string, string> {
  const result: Record<string, string> = {};
  for (const line of content.split("\n")) {
    const trimmed = line.trim();
    if (trimmed === "" || trimmed.startsWith("#") || trimmed.startsWith("[")) {
      continue;
    }
    const separatorIndex = trimmed.indexOf("=");
    if (separatorIndex === -1) continue;
    const key = trimmed.slice(0, separatorIndex).trim().replace(/"/g, "");
    const value = stripTomlQuotes(trimmed.slice(separatorIndex + 1));
    if (key === "" || value === "") continue;
    result[key] = value;
  }
  return result;
}

function formatJavaAliasAssignments(aliases: Record<string, string>): string {
  return Object.entries(aliases)
    .map(([key, value]) => `${key} = "${escapeTomlString(value)}"`)
    .join("\n");
}

function buildJavaAliasesConfigContent(params: {
  currentContent: string;
  enabled: boolean;
  aliases: Record<string, string>;
}): string {
  const { currentContent, enabled, aliases } = params;
  const normalized = normalizeEditorContent(currentContent);
  const lines = normalized === "" ? [] : normalized.split("\n");
  const sectionStart = findTomlSectionStart(lines, JAVA_ALIAS_SECTION);
  let nextLines: string[];
  if (sectionStart === -1) {
    nextLines = [...lines];
  } else {
    const sectionEnd = findTomlSectionEnd(lines, sectionStart);
    nextLines = [...lines.slice(0, sectionStart), ...lines.slice(sectionEnd)];
  }

  if (enabled && Object.keys(aliases).length > 0) {
    while (nextLines.length > 0 && nextLines[nextLines.length - 1].trim() === "") {
      nextLines.pop();
    }
    if (nextLines.length > 0) nextLines.push("");
    nextLines.push(`[${JAVA_ALIAS_SECTION}]`);
    for (const [key, value] of Object.entries(aliases)) {
      nextLines.push(`${key} = "${escapeTomlString(value)}"`);
    }
  }

  return normalizeEditorContent(nextLines.join("\n"));
}

/** 写入/构建内容时的归一化（Dart _normalizeEditorContent 顶层版本）。 */
function normalizeEditorContent(value: string): string {
  const normalized = value.replace(/\r\n/g, "\n").trimEnd();
  return normalized === "" ? "" : `${normalized}\n`;
}

/** 文档编辑器"是否有未保存修改"的比较归一化（Dart 对话框内版本）。 */
function normalizeForCompare(value: string): string {
  const normalized = value.replace(/\r\n/g, "\n");
  if (normalized.trim() === "") return "";
  return normalized.endsWith("\n") ? normalized : `${normalized}\n`;
}

const REFRESH_DEBOUNCE_MS = 1000;
const EXTERNAL_RELOAD_DEBOUNCE_MS = 400;
const PROXY_URI_PATTERN = /^[A-Za-z][A-Za-z0-9+.-]*:\/\/\S+$/;

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function formatClockNow(): string {
  const now = new Date();
  return `${String(now.getHours()).padStart(2, "0")}:${String(now.getMinutes()).padStart(2, "0")}`;
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

export const useConfigStore = defineStore("config", () => {
  // -- workspace 数据 -------------------------------------------------------
  const workspace = ref<ConfigWorkspaceData | null>(null);
  const loading = ref(false);
  const loadError = ref<string | null>(null);
  /** 手动刷新按钮的进行中状态（首次加载用 loading）。 */
  const refreshing = ref(false);
  const lastRefreshAt = ref(0);

  // -- 项目选择（对应 selectedConfigProjectProvider） ------------------------
  const projects = ref<ProjectRecord[]>([]);
  const selectedProjectPath = ref<string | null>(null);

  const globalDocument = computed<ConfigDocumentData | null>(
    () => workspace.value?.documents.find((doc) => doc.id === "global") ?? null,
  );
  const projectDocument = computed<ConfigDocumentData | null>(
    () => workspace.value?.documents.find((doc) => doc.id === "workspace") ?? null,
  );
  /** Dart 语义：请求的项目有效则用之，否则回退第一个项目（无前端 CWD 概念，省略 Directory.current 匹配）。 */
  const resolvedProject = computed<ProjectRecord | null>(() => {
    const requested = selectedProjectPath.value;
    if (requested) {
      const hit = projects.value.find((project) => project.path === requested);
      if (hit) return hit;
    }
    return projects.value[0] ?? null;
  });

  // -- 编辑对话框状态 --------------------------------------------------------
  const editing = ref<ConfigEditorState | null>(null);
  /** document/java 编辑器的文本内容（java 时是"每行一个映射"的别名文本）。 */
  const editorContent = ref("");
  const runtimeValues = ref<Record<string, string>>({});
  const proxyValues = ref<Record<string, string>>({});
  const javaEnabled = ref(false);
  /** 预览（diffPreview/hasChanges/createsFile/commandPreview 都在里面）。 */
  const preview = ref<ConfigSavePreview | null>(null);
  const previewLoading = ref(false);
  const saving = ref(false);
  /** 运行时/Java 的单条校验错误（Dart 用 SnackBar，这里就地展示）。 */
  const editorError = ref<string | null>(null);
  /** 代理表单的逐字段校验错误（对应 Dart 的 per-field validator）。 */
  const proxyFieldErrors = ref<Record<string, string>>({});

  // -- 反馈提示（SnackBar 的替代品） ----------------------------------------
  const feedback = ref<{ id: number; message: string } | null>(null);

  let feedbackTimer: ReturnType<typeof setTimeout> | null = null;
  let feedbackSeq = 0;
  let unlistenConfigChanged: (() => void) | null = null;
  let externalReloadTimer: ReturnType<typeof setTimeout> | null = null;
  let initialized = false;
  let lastSaveAt = 0;

  function notify(message: string): void {
    feedbackSeq += 1;
    feedback.value = { id: feedbackSeq, message };
    if (feedbackTimer) clearTimeout(feedbackTimer);
    feedbackTimer = setTimeout(() => {
      feedback.value = null;
      feedbackTimer = null;
    }, 3200);
  }

  // -- workspace 加载 --------------------------------------------------------

  async function loadProjects(): Promise<void> {
    try {
      const directories = await miseApi.fetchScanDirectories();
      const enabled = directories.filter((directory) => directory.enabled);
      projects.value = enabled.length > 0 ? await miseApi.fetchProjects(enabled) : [];
    } catch {
      // 项目列表失败不阻塞配置页，退化为仅全局配置。
      projects.value = [];
    }
  }

  async function registerConfigWatch(): Promise<void> {
    const paths = workspace.value?.documents.map((doc) => doc.path) ?? [];
    if (paths.length === 0) return;
    try {
      await miseApi.watchConfigPaths(paths);
    } catch {
      // 文件监听是增强能力，失败不影响页面。
    }
  }

  async function loadWorkspace(options?: { silent?: boolean }): Promise<boolean> {
    const project = resolvedProject.value;
    if (!workspace.value) loading.value = true;
    else if (!options?.silent) refreshing.value = true;
    try {
      workspace.value = await miseApi.fetchConfigWorkspace(
        project?.path ?? null,
        project?.configPath ?? null,
        project?.name ?? null,
        project != null,
      );
      loadError.value = null;
      void registerConfigWatch();
      return true;
    } catch (error) {
      if (!workspace.value) loadError.value = errorText(error);
      else notify("配置加载失败，请稍后重试。");
      return false;
    } finally {
      loading.value = false;
      refreshing.value = false;
    }
  }

  async function ensureConfigListener(): Promise<void> {
    if (unlistenConfigChanged) return;
    unlistenConfigChanged = await onConfigChanged(() => {
      if (externalReloadTimer) clearTimeout(externalReloadTimer);
      externalReloadTimer = setTimeout(() => {
        externalReloadTimer = null;
        void loadWorkspace({ silent: true }).then((ok) => {
          // 保存刚触发的事件不重复播报；对话框打开时也保持安静。
          if (ok && editing.value === null && Date.now() - lastSaveAt > 2500) {
            notify("检测到配置文件变化，已自动刷新。");
          }
        });
      }, EXTERNAL_RELOAD_DEBOUNCE_MS);
    });
  }

  async function init(): Promise<void> {
    if (initialized) return;
    initialized = true;
    loading.value = true;
    try {
      await ensureConfigListener();
      await loadProjects();
      await loadWorkspace();
    } finally {
      loading.value = false;
    }
  }

  /** 手动刷新（对应 Dart _handleRefresh 的防抖语义与提示文案）。 */
  async function refresh(): Promise<void> {
    if (refreshing.value) {
      notify("正在刷新配置，请稍候。");
      return;
    }
    const now = Date.now();
    if (now - lastRefreshAt.value < REFRESH_DEBOUNCE_MS) {
      notify("点击过于频繁，请 1 秒后再试。");
      return;
    }
    lastRefreshAt.value = now;
    const ok = await loadWorkspace();
    notify(ok ? "配置数据已刷新。" : "刷新失败，请稍后重试。");
  }

  function selectProject(path: string | null): void {
    if (selectedProjectPath.value === path) return;
    selectedProjectPath.value = path;
    void loadWorkspace({ silent: true });
  }

  // -- 编辑对话框 ------------------------------------------------------------

  function resetEditorDraft(): void {
    preview.value = null;
    editorError.value = null;
    proxyFieldErrors.value = {};
    previewLoading.value = false;
    saving.value = false;
  }

  function openDocumentEditor(document: ConfigDocumentData): void {
    editing.value = { kind: "document", document, runtimeSettings: [], proxySettings: [] };
    editorContent.value = document.content;
    resetEditorDraft();
  }

  function openRuntimeSettingsEditor(data: ConfigRuntimeSettingsData): void {
    editing.value = {
      kind: "runtime",
      document: data.document,
      runtimeSettings: data.settings,
      proxySettings: [],
    };
    runtimeValues.value = Object.fromEntries(
      data.settings.map((setting) => [
        setting.key,
        setting.type === "boolean" ? (setting.isSet ? setting.value : "") : setting.value,
      ]),
    );
    resetEditorDraft();
  }

  function openProxySettingsEditor(data: ConfigProxySettingsData): void {
    editing.value = {
      kind: "proxy",
      document: data.document,
      runtimeSettings: [],
      proxySettings: data.settings,
    };
    proxyValues.value = Object.fromEntries(
      data.settings.map((setting) => [setting.key, setting.isSet ? setting.value : ""]),
    );
    resetEditorDraft();
  }

  function openJavaAliasesEditor(document: ConfigDocumentData): void {
    const section = extractTomlSection(document.content, JAVA_ALIAS_SECTION);
    const aliases = parseJavaAliasAssignments(section ?? "");
    editing.value = { kind: "java", document, runtimeSettings: [], proxySettings: [] };
    javaEnabled.value = section != null;
    editorContent.value = formatJavaAliasAssignments(
      Object.keys(aliases).length > 0 ? aliases : JAVA_ALIAS_DEFAULTS,
    );
    resetEditorDraft();
  }

  function invalidatePreview(): void {
    preview.value = null;
    editorError.value = null;
    proxyFieldErrors.value = {};
  }

  function setEditorContent(value: string): void {
    editorContent.value = value;
    invalidatePreview();
  }

  function setRuntimeValue(key: string, value: string): void {
    runtimeValues.value[key] = value;
    invalidatePreview();
  }

  function setProxyValue(key: string, value: string): void {
    proxyValues.value[key] = value;
    invalidatePreview();
  }

  function setJavaEnabled(enabled: boolean): void {
    javaEnabled.value = enabled;
    invalidatePreview();
    if (enabled && editorContent.value.trim() === "") {
      editorContent.value = formatJavaAliasAssignments(JAVA_ALIAS_DEFAULTS);
    }
  }

  function resetJavaDefaults(): void {
    if (!javaEnabled.value) return;
    editorContent.value = formatJavaAliasAssignments(JAVA_ALIAS_DEFAULTS);
    invalidatePreview();
  }

  function closeEditor(): void {
    editing.value = null;
    invalidatePreview();
  }

  /** 当前草稿相对原文档是否有变化（控制"预览变更"按钮可用性）。 */
  const editorHasChanges = computed<boolean>(() => {
    const state = editing.value;
    if (!state) return false;
    switch (state.kind) {
      case "document":
        return (
          normalizeForCompare(editorContent.value) !== normalizeForCompare(state.document.content)
        );
      case "runtime": {
        return state.runtimeSettings.some((setting) => {
          const original = setting.isSet ? setting.value : "";
          return (runtimeValues.value[setting.key] ?? "") !== original;
        });
      }
      case "proxy": {
        return state.proxySettings.some((setting) => {
          const original = setting.isSet ? setting.value : "";
          return (proxyValues.value[setting.key] ?? "").trim() !== original;
        });
      }
      case "java": {
        const aliases = javaEnabled.value ? parseJavaAliasAssignments(editorContent.value) : {};
        const nextContent = buildJavaAliasesConfigContent({
          currentContent: state.document.content,
          enabled: javaEnabled.value,
          aliases,
        });
        return normalizeForCompare(nextContent) !== normalizeForCompare(state.document.content);
      }
    }
  });

  function collectRuntimeValues(): Record<string, string | null> | null {
    const state = editing.value;
    if (!state) return null;
    const values: Record<string, string | null> = {};
    for (const setting of state.runtimeSettings) {
      if (setting.type === "boolean") {
        const raw = runtimeValues.value[setting.key] ?? "";
        values[setting.key] = raw === "" ? null : raw;
        continue;
      }
      const value = (runtimeValues.value[setting.key] ?? "").trim();
      if (value === "") {
        values[setting.key] = null;
        continue;
      }
      if (setting.type === "integer") {
        if (!/^[+-]?\d+$/.test(value)) {
          editorError.value = `${setting.label} 需要填写整数。`;
          return null;
        }
        if (Number.parseInt(value, 10) < 0) {
          editorError.value = `${setting.label} 不能小于 0。`;
          return null;
        }
      }
      if (setting.type === "string" && /\s/.test(value)) {
        editorError.value = `${setting.label} 不能包含空白字符。`;
        return null;
      }
      values[setting.key] = value;
    }
    return values;
  }

  function collectProxyValues(): Record<string, string | null> | null {
    const state = editing.value;
    if (!state) return null;
    const values: Record<string, string | null> = {};
    const fieldErrors: Record<string, string> = {};
    for (const setting of state.proxySettings) {
      const value = (proxyValues.value[setting.key] ?? "").trim();
      if (value !== "") {
        if (/\s/.test(value)) fieldErrors[setting.key] = "不能包含空白字符";
        else if (setting.requiresUri && !PROXY_URI_PATTERN.test(value)) {
          fieldErrors[setting.key] = `需要包含协议，例如 ${setting.placeholder}`;
        }
      }
      values[setting.key] = value === "" ? null : value;
    }
    if (Object.keys(fieldErrors).length > 0) {
      proxyFieldErrors.value = fieldErrors;
      return null;
    }
    return values;
  }

  /** 生成 diff 预览；无变更或校验失败时保持表单态并给出提示。 */
  async function generateEditorPreview(): Promise<void> {
    const state = editing.value;
    if (!state || previewLoading.value || saving.value) return;
    editorError.value = null;
    proxyFieldErrors.value = {};

    let request: Promise<ConfigSavePreview>;
    if (state.kind === "document") {
      request = miseApi.previewConfigDocumentSave(state.document, editorContent.value);
    } else if (state.kind === "runtime") {
      const values = collectRuntimeValues();
      if (!values) return;
      request = miseApi.previewRuntimeSettingsSave(state.document, values);
    } else if (state.kind === "proxy") {
      const values = collectProxyValues();
      if (!values) return;
      request = miseApi.previewProxySettingsSave(state.document, values);
    } else {
      const aliases = javaEnabled.value ? parseJavaAliasAssignments(editorContent.value) : {};
      if (javaEnabled.value && Object.keys(aliases).length === 0) {
        editorError.value = "启用后至少需要保留一个 Java 别名。";
        return;
      }
      const nextContent = buildJavaAliasesConfigContent({
        currentContent: state.document.content,
        enabled: javaEnabled.value,
        aliases,
      });
      request = miseApi.previewConfigDocumentSave(state.document, nextContent);
    }

    previewLoading.value = true;
    try {
      const result = await request;
      if (!result.hasChanges) {
        notify("没有变更，无需预览。");
        return;
      }
      preview.value = result;
    } catch (error) {
      editorError.value = errorText(error);
    } finally {
      previewLoading.value = false;
    }
  }

  function saveDetail(state: ConfigEditorState, previewData: ConfigSavePreview): string {
    const fileName = configFileName(state.document);
    switch (state.kind) {
      case "document":
        return previewData.createsFile
          ? `已通过界面创建并写入 ${fileName}。`
          : `已通过界面直接编辑并写回 ${fileName}。`;
      case "runtime":
        return "已通过界面调整 mise 运行时设置。";
      case "proxy":
        return "已通过界面调整 mise 代理设置。";
      case "java":
        return javaEnabled.value ? "已启用并写回 Java 别名。" : "已关闭 Java 别名配置。";
    }
  }

  function saveLevel(state: ConfigEditorState, previewData: ConfigSavePreview): HealthLevel {
    if (state.kind === "document") return previewData.createsFile ? "info" : "warning";
    return "info";
  }

  function saveFeedbackMessage(state: ConfigEditorState): string {
    const fileName = configFileName(state.document);
    switch (state.kind) {
      case "document":
        return `${state.document.title} 已写回 ${fileName}`;
      case "runtime":
        return "运行时设置已写回全局配置。";
      case "proxy":
        return "代理设置已写回全局配置。";
      case "java":
        return "Java 别名已写回全局配置。";
    }
  }

  /** 确认保存：写回文档 -> 追加历史 -> 关闭对话框 -> 刷新 workspace -> 提示。 */
  async function confirmEditorSave(): Promise<void> {
    const state = editing.value;
    const current = preview.value;
    if (!state || !current || !current.hasChanges || saving.value) return;
    saving.value = true;
    const startedAt = Date.now();
    try {
      await miseApi.saveConfigDocument(current.document, current.nextContent);
      const durationMs = Date.now() - startedAt;
      const entry: HistoryEntry = {
        command: current.commandPreview,
        timestamp: formatClockNow(),
        detail: saveDetail(state, current),
        level: saveLevel(state, current),
        status: "success",
        exitCode: 0,
        durationMs,
        stdout: state.document.path,
        stderr: null,
        stdoutSnippet: state.document.path,
        stderrSnippet: null,
      };
      try {
        await miseApi.appendHistoryEntry(entry);
      } catch {
        // 历史记录失败不影响保存本身。
      }
      lastSaveAt = Date.now();
      const message = saveFeedbackMessage(state);
      closeEditor();
      await loadWorkspace({ silent: true });
      notify(message);
    } catch (error) {
      editorError.value = `保存失败：${errorText(error)}`;
    } finally {
      saving.value = false;
    }
  }

  return {
    // 数据
    workspace,
    loading,
    loadError,
    refreshing,
    projects,
    selectedProjectPath,
    globalDocument,
    projectDocument,
    resolvedProject,
    // 编辑状态
    editing,
    editorContent,
    runtimeValues,
    proxyValues,
    javaEnabled,
    preview,
    previewLoading,
    saving,
    editorError,
    proxyFieldErrors,
    editorHasChanges,
    // 反馈
    feedback,
    // 动作
    init,
    refresh,
    selectProject,
    openDocumentEditor,
    openRuntimeSettingsEditor,
    openProxySettingsEditor,
    openJavaAliasesEditor,
    setEditorContent,
    setRuntimeValue,
    setProxyValue,
    setJavaEnabled,
    resetJavaDefaults,
    invalidatePreview,
    closeEditor,
    generateEditorPreview,
    confirmEditorSave,
  };
});
