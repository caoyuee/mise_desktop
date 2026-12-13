<script setup lang="ts">
import { computed, onMounted } from "vue";
import AsyncStateView from "../components/AsyncStateView.vue";
import StatusBadge from "../components/StatusBadge.vue";
import { configFileName, useConfigStore } from "../stores/config";
import type { ConfigProxySetting, ConfigRuntimeSetting, HealthLevel } from "../lib/mise";

const store = useConfigStore();

onMounted(() => {
  void store.init();
});

// ---------------------------------------------------------------------------
// 展示层辅助
// ---------------------------------------------------------------------------

const LEVEL_COLORS: Record<HealthLevel, string> = {
  healthy: "var(--accent)",
  info: "var(--info)",
  warning: "var(--warning)",
  critical: "var(--danger)",
};

function levelColor(level: HealthLevel): string {
  return LEVEL_COLORS[level] ?? "var(--ink-2)";
}

interface ToolDeclarationEntry {
  tool: string;
  value: string;
}

function parseToolDeclarationLines(content: string): ToolDeclarationEntry[] {
  const entries: ToolDeclarationEntry[] = [];
  for (const line of content.split("\n")) {
    const trimmed = line.trim();
    if (trimmed === "") continue;
    const separatorIndex = trimmed.indexOf(" = ");
    if (separatorIndex === -1) continue;
    const tool = trimmed.slice(0, separatorIndex).trim();
    const value = trimmed.slice(separatorIndex + 3).trim();
    if (tool === "" || value === "") continue;
    entries.push({ tool, value });
  }
  return entries;
}

function isComplexToolValue(value: string): boolean {
  return value.length > 48 || value.includes("{") || value.includes("://");
}

function toolAccent(tool: string): string {
  switch (tool.toLowerCase()) {
    case "flutter":
    case "python":
      return "var(--info)";
    case "java":
      return "var(--warning)";
    case "rust":
      return "var(--danger)";
    default:
      return "var(--accent)";
  }
}

/** Dart 网络代理面板的 hasProxy（TS 侧类型没有该字段，按 settings 推导）。 */
const proxyHasAny = computed(
  () => store.workspace?.proxySettings?.settings.some((setting) => setting.isSet) ?? false,
);

const CODE_PANEL_CLASS =
  "overflow-auto whitespace-pre-wrap break-words rounded-[18px] border border-line bg-bg-soft p-[18px] font-mono text-[13px] leading-relaxed text-ink-1";
const TEXTAREA_CLASS =
  "h-full w-full resize-none rounded-[18px] border border-line bg-bg-soft p-[18px] font-mono text-[13px] leading-relaxed text-ink-1 outline-none focus:border-accent disabled:cursor-not-allowed";
const JAVA_TEXTAREA_CLASS = TEXTAREA_CLASS.replace("h-full ", "");
const BTN_DISABLED = "disabled:cursor-not-allowed disabled:opacity-55";

// ---------------------------------------------------------------------------
// 事件转发（避免在模板里写类型断言）
// ---------------------------------------------------------------------------

function doRefresh(): void {
  void store.refresh();
}

function onSelectProject(event: Event): void {
  const value = (event.target as HTMLSelectElement).value;
  store.selectProject(value === "" ? null : value);
}

function editGlobal(): void {
  const doc = store.globalDocument;
  if (doc) store.openDocumentEditor(doc);
}

function editProjectDoc(): void {
  const doc = store.projectDocument;
  if (doc) store.openDocumentEditor(doc);
}

function editRuntime(): void {
  const data = store.workspace?.runtimeSettings;
  if (data) store.openRuntimeSettingsEditor(data);
}

function editProxy(): void {
  const data = store.workspace?.proxySettings;
  if (data) store.openProxySettingsEditor(data);
}

function editJavaAliases(): void {
  const doc = store.globalDocument;
  if (doc) store.openJavaAliasesEditor(doc);
}

function onEditorInput(event: Event): void {
  store.setEditorContent((event.target as HTMLTextAreaElement).value);
}

function onRuntimeInput(setting: ConfigRuntimeSetting, event: Event): void {
  store.setRuntimeValue(setting.key, (event.target as HTMLInputElement).value);
}

function onProxyInput(setting: ConfigProxySetting, event: Event): void {
  store.setProxyValue(setting.key, (event.target as HTMLInputElement).value);
}

function onJavaToggle(event: Event): void {
  store.setJavaEnabled((event.target as HTMLInputElement).checked);
}

function generatePreview(): void {
  void store.generateEditorPreview();
}

function confirmSave(): void {
  void store.confirmEditorSave();
}
</script>

<template>
  <section class="mx-auto flex w-full max-w-[1180px] flex-col gap-[18px]">
    <div class="app-hero p-6">
      <h2 class="app-heading text-2xl text-ink-1">配置管理</h2>
      <p class="mt-1.5 text-sm leading-relaxed text-ink-2">
        管理全局和项目配置，保存前先查看差异。
      </p>
    </div>

    <AsyncStateView :loading="store.loading" :error="store.loadError">
      <div class="flex flex-col gap-[18px]">
        <!-- 配置文件（文档切换区） -->
        <div class="app-panel p-6">
          <div class="flex flex-wrap items-center justify-between gap-4">
            <h3 class="app-heading text-xl text-ink-1">配置文件</h3>
            <button
              class="app-button-secondary flex items-center gap-2 !px-3 !py-2 text-xs"
              :class="BTN_DISABLED"
              :disabled="store.refreshing"
              @click="doRefresh"
            >
              <span
                v-if="store.refreshing"
                class="h-3.5 w-3.5 animate-spin rounded-full border-2 border-line-strong border-t-accent"
              />
              <span v-else aria-hidden="true">⟳</span>
              {{ store.refreshing ? "刷新中..." : "刷新" }}
            </button>
          </div>
          <p class="mt-2 text-sm leading-relaxed text-ink-2">
            先确认当前有哪些配置文件，再选择要查看的项目配置。
          </p>

          <template v-if="store.globalDocument">
            <div class="mt-[18px] flex flex-wrap items-start justify-between gap-4">
              <div class="min-w-0 max-w-[760px]">
                <h4 class="text-base font-bold text-ink-1">全局默认配置</h4>
                <p class="mt-1.5 text-sm leading-relaxed text-ink-2">
                  这里定义项目默认继承的基线版本和基础设置。
                </p>
                <code
                  class="mt-3 block break-all rounded-xl border border-line bg-bg-soft px-3 py-1.5 font-mono text-xs leading-relaxed text-ink-2"
                  >{{ store.globalDocument.path }}</code
                >
              </div>
              <button class="app-button-secondary" @click="editGlobal">
                {{ store.globalDocument.exists ? "编辑全局" : "创建全局" }}
              </button>
            </div>
            <div
              v-if="store.projects.length > 0 || store.projectDocument"
              class="my-[18px] h-px bg-line"
            />
          </template>

          <div v-if="store.projects.length > 0">
            <h4 class="text-base font-bold text-ink-1">当前配置项目</h4>
            <select
              class="app-input mt-2 w-full max-w-[360px]"
              :value="store.selectedProjectPath ?? store.resolvedProject?.path ?? ''"
              @change="onSelectProject"
            >
              <option value="" disabled>选择要查看的项目配置</option>
              <option v-for="project in store.projects" :key="project.path" :value="project.path">
                {{ project.name }}
              </option>
            </select>
            <p v-if="store.resolvedProject" class="mt-1.5 text-xs leading-relaxed text-ink-2">
              {{ store.resolvedProject.path }}
            </p>
            <div v-if="store.projectDocument" class="my-[18px] h-px bg-line" />
          </div>

          <div
            v-if="store.projectDocument"
            :class="store.globalDocument ? 'mt-[18px]' : ''"
            class="max-w-[760px]"
          >
            <StatusBadge v-if="!store.projectDocument.exists" label="待创建" level="info" />
            <h4
              class="app-heading text-2xl text-ink-1"
              :class="store.projectDocument.exists ? '' : 'mt-3'"
            >
              {{ store.projectDocument.title }}
            </h4>
            <p class="mt-1.5 text-sm leading-relaxed text-ink-2">
              {{ store.projectDocument.description }}
            </p>
            <code
              class="mt-3 block break-all rounded-xl border border-line bg-bg-soft px-3 py-1.5 font-mono text-xs leading-relaxed text-ink-2"
              >{{ store.projectDocument.path }}</code
            >
            <button class="app-button-secondary mt-3.5" @click="editProjectDoc">
              {{ store.projectDocument.exists ? "编辑项目配置" : "创建项目配置" }}
            </button>
          </div>
        </div>

        <!-- 运行时设置 -->
        <div v-if="store.workspace?.runtimeSettings" class="app-panel p-6">
          <div class="flex flex-wrap items-start justify-between gap-4">
            <div class="min-w-0">
              <h3 class="app-heading text-xl text-ink-1">运行时设置</h3>
              <p class="mt-1.5 text-sm leading-relaxed text-ink-2">
                常用 mise settings 写入
                {{ configFileName(store.workspace.runtimeSettings.document) }}。
              </p>
            </div>
            <button class="app-button-secondary" @click="editRuntime">调整设置</button>
          </div>
          <div class="mt-4 grid gap-3 sm:grid-cols-2 min-[920px]:grid-cols-3">
            <div
              v-for="setting in store.workspace.runtimeSettings.settings"
              :key="setting.key"
              class="rounded-xl border border-line bg-panel-muted p-3.5"
            >
              <p class="text-sm font-bold text-ink-1">{{ setting.label }}</p>
              <p
                class="mt-2 truncate font-bold"
                :style="{ color: setting.isSet ? 'var(--accent)' : 'var(--ink-2)' }"
              >
                {{ setting.isSet ? setting.value : `默认 ${setting.defaultValue}` }}
              </p>
              <p class="mt-1.5 line-clamp-2 text-xs leading-snug text-ink-2">
                {{ setting.detail }}
              </p>
            </div>
          </div>
        </div>

        <!-- 网络代理 -->
        <div v-if="store.workspace?.proxySettings" class="app-panel p-6">
          <div class="flex flex-wrap items-start justify-between gap-4">
            <div class="min-w-0">
              <h3 class="app-heading text-xl text-ink-1">网络代理</h3>
              <p class="mt-1.5 text-sm leading-relaxed text-ink-2">
                写入 {{ configFileName(store.workspace.proxySettings.document) }} 的 [env]，GUI
                发起的 mise 命令也会读取这些代理变量。
              </p>
            </div>
            <button class="app-button-secondary" @click="editProxy">
              {{ proxyHasAny ? "调整代理" : "设置代理" }}
            </button>
          </div>
          <div class="mt-4 grid gap-3 sm:grid-cols-2 min-[920px]:grid-cols-4">
            <div
              v-for="setting in store.workspace.proxySettings.settings"
              :key="setting.key"
              class="rounded-xl border border-line bg-panel-muted p-3.5"
            >
              <p class="text-sm font-bold text-ink-1">{{ setting.label }}</p>
              <p
                class="mt-2 truncate font-bold"
                :style="{ color: setting.isSet ? 'var(--warning)' : 'var(--ink-2)' }"
              >
                {{ setting.isSet ? setting.value : "未设置" }}
              </p>
              <p class="mt-1.5 truncate text-xs leading-snug text-ink-2">{{ setting.key }}</p>
            </div>
          </div>
        </div>

        <!-- 配置分区 -->
        <div
          v-for="section in store.workspace?.sections ?? []"
          :key="section.title"
          class="app-panel p-6"
        >
          <div class="flex flex-wrap items-start justify-between gap-4">
            <div class="min-w-0">
              <h3 class="app-heading text-2xl text-ink-1">{{ section.title }}</h3>
              <p class="mt-2.5 text-sm leading-relaxed text-ink-2">{{ section.description }}</p>
            </div>
            <button
              v-if="section.title === 'Java 别名' && store.globalDocument"
              class="app-button-secondary"
              @click="editJavaAliases"
            >
              配置别名
            </button>
          </div>

          <div class="mt-4">
            <template v-for="(item, index) in section.items" :key="`${item.label}-${index}`">
              <div class="flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between">
                <div class="min-w-0 flex-1">
                  <p class="text-[15px] font-bold text-ink-1">{{ item.label }}</p>
                  <div class="mt-1.5">
                    <div
                      v-if="item.label === '已声明工具' && item.detail.includes(' = ')"
                      class="grid gap-3 sm:grid-cols-2 min-[1060px]:grid-cols-3"
                    >
                      <div
                        v-for="entry in parseToolDeclarationLines(item.detail)"
                        :key="entry.tool"
                        class="min-h-[104px] rounded-2xl border border-line p-3.5"
                        :style="{
                          backgroundColor:
                            'color-mix(in srgb, var(--panel-raised) 72%, transparent)',
                        }"
                        :aria-label="`${entry.tool} 已声明版本 ${entry.value}`"
                      >
                        <div class="flex items-center gap-2.5">
                          <span
                            class="flex h-[34px] w-[34px] shrink-0 items-center justify-center rounded-[10px] font-mono text-sm font-bold"
                            :style="{
                              color: toolAccent(entry.tool),
                              backgroundColor: `color-mix(in srgb, ${toolAccent(entry.tool)} 12%, transparent)`,
                              border: `1px solid color-mix(in srgb, ${toolAccent(entry.tool)} 22%, transparent)`,
                            }"
                            >{{ entry.tool.slice(0, 1).toUpperCase() }}</span
                          >
                          <span
                            class="min-w-0 flex-1 truncate font-mono text-sm font-extrabold text-ink-1"
                            >{{ entry.tool }}</span
                          >
                          <span
                            class="shrink-0 rounded-full px-2 py-1 text-[11px] font-bold"
                            :style="
                              isComplexToolValue(entry.value)
                                ? {
                                    color: 'var(--info)',
                                    backgroundColor:
                                      'color-mix(in srgb, var(--info) 10%, transparent)',
                                  }
                                : {
                                    color: 'var(--accent)',
                                    backgroundColor:
                                      'color-mix(in srgb, var(--accent) 10%, transparent)',
                                  }
                            "
                          >
                            {{ isComplexToolValue(entry.value) ? "自定义" : "版本" }}
                          </span>
                        </div>
                        <template v-if="isComplexToolValue(entry.value)">
                          <p class="mt-3 text-sm font-bold text-ink-1">自定义下载源配置</p>
                          <p
                            class="mt-1.5 line-clamp-3 font-mono text-[11px] font-medium leading-snug text-ink-2"
                          >
                            {{ entry.value }}
                          </p>
                        </template>
                        <p
                          v-else
                          class="mt-3 line-clamp-2 font-mono text-[22px] font-extrabold leading-tight text-ink-1"
                        >
                          {{ entry.value }}
                        </p>
                      </div>
                    </div>
                    <p v-else class="text-sm leading-relaxed text-ink-2">{{ item.detail }}</p>
                  </div>
                </div>
                <div class="shrink-0 sm:max-w-[260px] sm:text-right">
                  <p class="text-sm font-bold" :style="{ color: levelColor(item.level) }">
                    {{ item.value }}
                  </p>
                  <button
                    v-if="item.label === '代理环境变量' && store.workspace?.proxySettings"
                    class="app-button-secondary mt-2 !px-3 !py-2 text-xs"
                    @click="editProxy"
                  >
                    {{ item.value === "未配置" ? "设置代理" : "调整代理" }}
                  </button>
                </div>
              </div>
              <div v-if="index !== section.items.length - 1" class="my-3.5 h-px bg-line" />
            </template>
          </div>

          <details class="group mt-3.5">
            <summary class="cursor-pointer list-none">
              <div class="flex items-center gap-2">
                <span class="text-sm font-bold text-ink-1">原始配置</span>
                <span
                  class="text-xs text-ink-2 transition-transform group-open:rotate-90"
                  aria-hidden="true"
                  >▸</span
                >
              </div>
              <p class="mt-1 text-xs text-ink-2">展开查看这一组对应的 TOML 内容</p>
            </summary>
            <div class="mt-3">
              <p class="font-mono text-[17px] font-bold text-ink-1">TOML</p>
              <pre :class="CODE_PANEL_CLASS" class="mt-3 max-h-[320px]">{{
                section.rawSnippet
              }}</pre>
            </div>
          </details>
        </div>
      </div>
    </AsyncStateView>

    <!-- 文档编辑对话框 -->
    <div
      v-if="store.editing?.kind === 'document'"
      class="fixed inset-0 z-50 flex items-center justify-center overflow-y-auto p-7"
      style="background: color-mix(in srgb, var(--bg-deep) 62%, transparent)"
    >
      <div
        class="app-panel flex h-[82vh] w-full max-w-[980px] flex-col border-line-strong p-[22px] shadow-2xl"
      >
        <h3 class="app-heading text-2xl text-ink-1">
          {{
            store.preview
              ? `确认保存 ${store.editing?.document.title}`
              : `编辑 ${store.editing?.document.title}`
          }}
        </h3>
        <p v-if="!store.preview" class="mt-2.5 text-sm leading-relaxed text-ink-2">
          正在编辑 {{ store.editing?.document.path }}
        </p>
        <div class="mt-[18px] rounded-2xl border border-line bg-bg-soft p-3.5">
          <code class="block break-all font-mono text-xs leading-relaxed text-ink-1">{{
            store.editing?.document.path
          }}</code>
        </div>
        <div class="mt-[18px] min-h-0 flex-1">
          <textarea
            v-if="!store.preview"
            :class="TEXTAREA_CLASS"
            :value="store.editorContent"
            spellcheck="false"
            placeholder="# 在这里编辑 TOML"
            @input="onEditorInput"
          />
          <div v-else class="flex h-full min-h-0 flex-col">
            <p class="font-mono text-[17px] font-bold text-ink-1">差异预览</p>
            <pre :class="CODE_PANEL_CLASS" class="mt-3 min-h-0 flex-1">{{
              store.preview.diffPreview
            }}</pre>
          </div>
        </div>
        <p v-if="store.editorError" class="mt-3 text-sm font-bold" style="color: var(--danger)">
          {{ store.editorError }}
        </p>
        <div class="mt-[18px] flex flex-wrap justify-end gap-3">
          <button
            v-if="store.preview"
            class="app-button-secondary"
            :class="BTN_DISABLED"
            :disabled="store.saving"
            @click="store.invalidatePreview()"
          >
            返回编辑
          </button>
          <button
            class="app-button-secondary"
            :class="BTN_DISABLED"
            :disabled="store.previewLoading || store.saving"
            @click="store.closeEditor()"
          >
            取消
          </button>
          <button
            v-if="!store.preview"
            class="app-button"
            :class="BTN_DISABLED"
            :disabled="store.previewLoading || !store.editorHasChanges"
            @click="generatePreview"
          >
            {{ store.previewLoading ? "预览中..." : "预览变更" }}
          </button>
          <button
            v-if="store.preview"
            class="app-button"
            :class="BTN_DISABLED"
            :disabled="store.saving"
            @click="confirmSave"
          >
            {{ store.saving ? "保存中..." : "保存更改" }}
          </button>
        </div>
      </div>
    </div>

    <!-- 运行时设置对话框 -->
    <div
      v-else-if="store.editing?.kind === 'runtime'"
      class="fixed inset-0 z-50 flex items-center justify-center overflow-y-auto p-7"
      style="background: color-mix(in srgb, var(--bg-deep) 62%, transparent)"
    >
      <div
        class="app-panel flex max-h-[82vh] w-full max-w-[880px] flex-col border-line-strong p-[22px] shadow-2xl"
      >
        <h3 class="app-heading text-2xl text-ink-1">
          {{ store.preview ? "确认保存运行时设置" : "调整运行时设置" }}
        </h3>
        <code class="mt-2 block break-all font-mono text-xs text-ink-2">{{
          store.editing?.document.path
        }}</code>
        <div class="mt-[18px] min-h-0 flex-1 overflow-y-auto">
          <template v-if="!store.preview">
            <div
              v-for="setting in store.editing?.runtimeSettings ?? []"
              :key="setting.key"
              class="flex flex-col gap-3 border-b border-line py-4 last:border-b-0 sm:flex-row sm:items-start"
            >
              <div class="min-w-0 flex-1">
                <p class="text-sm font-bold text-ink-1">{{ setting.label }}</p>
                <p class="mt-1.5 text-sm leading-relaxed text-ink-2">{{ setting.detail }}</p>
                <p class="mt-1 text-xs text-ink-2">默认 {{ setting.defaultValue }}</p>
              </div>
              <div class="w-full sm:w-[240px]">
                <select
                  v-if="setting.type === 'boolean'"
                  class="app-input w-full"
                  :value="store.runtimeValues[setting.key] ?? ''"
                  @change="onRuntimeInput(setting, $event)"
                >
                  <option value="">未设置</option>
                  <option value="true">true</option>
                  <option value="false">false</option>
                </select>
                <input
                  v-else
                  class="app-input w-full"
                  :inputmode="setting.type === 'integer' ? 'numeric' : 'text'"
                  :placeholder="setting.isSet ? '' : setting.defaultValue"
                  :value="store.runtimeValues[setting.key] ?? ''"
                  @input="onRuntimeInput(setting, $event)"
                />
              </div>
            </div>
          </template>
          <div v-else class="flex h-full min-h-0 flex-col">
            <p class="font-mono text-[17px] font-bold text-ink-1">差异预览</p>
            <pre :class="CODE_PANEL_CLASS" class="mt-3 min-h-0 flex-1">{{
              store.preview.diffPreview
            }}</pre>
          </div>
        </div>
        <p v-if="store.editorError" class="mt-3 text-sm font-bold" style="color: var(--danger)">
          {{ store.editorError }}
        </p>
        <div class="mt-[18px] flex flex-wrap justify-end gap-3">
          <button
            v-if="store.preview"
            class="app-button-secondary"
            :class="BTN_DISABLED"
            :disabled="store.saving"
            @click="store.invalidatePreview()"
          >
            返回编辑
          </button>
          <button
            class="app-button-secondary"
            :class="BTN_DISABLED"
            :disabled="store.previewLoading || store.saving"
            @click="store.closeEditor()"
          >
            取消
          </button>
          <button
            v-if="!store.preview"
            class="app-button"
            :class="BTN_DISABLED"
            :disabled="store.previewLoading || !store.editorHasChanges"
            @click="generatePreview"
          >
            {{ store.previewLoading ? "预览中..." : "预览变更" }}
          </button>
          <button
            v-if="store.preview"
            class="app-button"
            :class="BTN_DISABLED"
            :disabled="store.saving"
            @click="confirmSave"
          >
            {{ store.saving ? "保存中..." : "保存设置" }}
          </button>
        </div>
      </div>
    </div>

    <!-- 网络代理对话框 -->
    <div
      v-else-if="store.editing?.kind === 'proxy'"
      class="fixed inset-0 z-50 flex items-center justify-center overflow-y-auto p-7"
      style="background: color-mix(in srgb, var(--bg-deep) 62%, transparent)"
    >
      <div
        class="app-panel flex max-h-[82vh] w-full max-w-[880px] flex-col border-line-strong p-[22px] shadow-2xl"
      >
        <h3 class="app-heading text-2xl text-ink-1">
          {{ store.preview ? "确认保存网络代理" : "设置网络代理" }}
        </h3>
        <code class="mt-2 block break-all font-mono text-xs text-ink-2">{{
          store.editing?.document.path
        }}</code>
        <div class="mt-[18px] min-h-0 flex-1 overflow-y-auto">
          <template v-if="!store.preview">
            <div
              v-for="setting in store.editing?.proxySettings ?? []"
              :key="setting.key"
              class="flex flex-col gap-3 border-b border-line py-4 last:border-b-0 sm:flex-row sm:items-start"
            >
              <div class="min-w-0 flex-1">
                <p class="text-sm font-bold text-ink-1">{{ setting.label }}</p>
                <p class="mt-1.5 text-sm leading-relaxed text-ink-2">{{ setting.detail }}</p>
                <p class="mt-1 text-xs text-ink-2">{{ setting.key }}</p>
              </div>
              <div class="w-full sm:w-[320px]">
                <input
                  class="app-input w-full"
                  :placeholder="setting.placeholder"
                  :value="store.proxyValues[setting.key] ?? ''"
                  @input="onProxyInput(setting, $event)"
                />
                <p
                  v-if="store.proxyFieldErrors[setting.key]"
                  class="mt-1.5 text-xs font-bold"
                  style="color: var(--danger)"
                >
                  {{ store.proxyFieldErrors[setting.key] }}
                </p>
              </div>
            </div>
          </template>
          <div v-else class="flex h-full min-h-0 flex-col">
            <p class="font-mono text-[17px] font-bold text-ink-1">差异预览</p>
            <pre :class="CODE_PANEL_CLASS" class="mt-3 min-h-0 flex-1">{{
              store.preview.diffPreview
            }}</pre>
          </div>
        </div>
        <p v-if="store.editorError" class="mt-3 text-sm font-bold" style="color: var(--danger)">
          {{ store.editorError }}
        </p>
        <div class="mt-[18px] flex flex-wrap justify-end gap-3">
          <button
            v-if="store.preview"
            class="app-button-secondary"
            :class="BTN_DISABLED"
            :disabled="store.saving"
            @click="store.invalidatePreview()"
          >
            返回编辑
          </button>
          <button
            class="app-button-secondary"
            :class="BTN_DISABLED"
            :disabled="store.previewLoading || store.saving"
            @click="store.closeEditor()"
          >
            取消
          </button>
          <button
            v-if="!store.preview"
            class="app-button"
            :class="BTN_DISABLED"
            :disabled="store.previewLoading || !store.editorHasChanges"
            @click="generatePreview"
          >
            {{ store.previewLoading ? "预览中..." : "预览变更" }}
          </button>
          <button
            v-if="store.preview"
            class="app-button"
            :class="BTN_DISABLED"
            :disabled="store.saving"
            @click="confirmSave"
          >
            {{ store.saving ? "保存中..." : "保存代理" }}
          </button>
        </div>
      </div>
    </div>

    <!-- Java 别名对话框 -->
    <div
      v-else-if="store.editing?.kind === 'java'"
      class="fixed inset-0 z-50 flex items-center justify-center overflow-y-auto p-7"
      style="background: color-mix(in srgb, var(--bg-deep) 62%, transparent)"
    >
      <div
        class="app-panel flex max-h-[82vh] w-full max-w-[880px] flex-col border-line-strong p-[22px] shadow-2xl"
      >
        <h3 class="app-heading text-2xl text-ink-1">
          {{ store.preview ? "确认保存 Java 别名" : "配置 Java 别名" }}
        </h3>
        <code class="mt-2 block break-all font-mono text-xs text-ink-2">{{
          store.editing?.document.path
        }}</code>
        <div class="mt-[18px] flex min-h-0 flex-1 flex-col overflow-y-auto">
          <template v-if="!store.preview">
            <label class="flex items-start gap-3">
              <input
                type="checkbox"
                class="mt-1 h-5 w-5"
                style="accent-color: var(--accent)"
                :checked="store.javaEnabled"
                @change="onJavaToggle"
              />
              <span>
                <span class="block text-sm font-bold text-ink-1">启用 Java 默认别名</span>
                <span class="mt-1 block text-sm leading-snug text-ink-2">
                  关闭时不会写入 [tool_alias.java.versions]；打开后可以编辑具体映射。
                </span>
              </span>
            </label>
            <div class="mt-3 flex items-center justify-between gap-4">
              <p class="text-sm leading-relaxed text-ink-2">
                每行一个映射，例如 21 = "corretto-21"。
              </p>
              <button
                class="app-button-secondary shrink-0"
                :class="BTN_DISABLED"
                :disabled="!store.javaEnabled"
                @click="store.resetJavaDefaults()"
              >
                重置默认值
              </button>
            </div>
            <textarea
              class="mt-3.5 min-h-[180px] flex-1"
              :class="JAVA_TEXTAREA_CLASS"
              :value="store.editorContent"
              :disabled="!store.javaEnabled"
              :style="store.javaEnabled ? {} : { opacity: 0.55 }"
              spellcheck="false"
              placeholder='21 = "corretto-21"'
              @input="onEditorInput"
            />
          </template>
          <div v-else class="flex h-full min-h-0 flex-col">
            <p class="font-mono text-[17px] font-bold text-ink-1">差异预览</p>
            <pre :class="CODE_PANEL_CLASS" class="mt-3 min-h-0 flex-1">{{
              store.preview.diffPreview
            }}</pre>
          </div>
        </div>
        <p v-if="store.editorError" class="mt-3 text-sm font-bold" style="color: var(--danger)">
          {{ store.editorError }}
        </p>
        <div class="mt-[18px] flex flex-wrap justify-end gap-3">
          <button
            v-if="store.preview"
            class="app-button-secondary"
            :class="BTN_DISABLED"
            :disabled="store.saving"
            @click="store.invalidatePreview()"
          >
            返回编辑
          </button>
          <button
            class="app-button-secondary"
            :class="BTN_DISABLED"
            :disabled="store.previewLoading || store.saving"
            @click="store.closeEditor()"
          >
            取消
          </button>
          <button
            v-if="!store.preview"
            class="app-button"
            :class="BTN_DISABLED"
            :disabled="store.previewLoading || !store.editorHasChanges"
            @click="generatePreview"
          >
            {{ store.previewLoading ? "预览中..." : "预览变更" }}
          </button>
          <button
            v-if="store.preview"
            class="app-button"
            :class="BTN_DISABLED"
            :disabled="store.saving"
            @click="confirmSave"
          >
            {{ store.saving ? "保存中..." : "保存别名" }}
          </button>
        </div>
      </div>
    </div>

    <!-- 反馈提示（SnackBar 替代） -->
    <div class="pointer-events-none fixed bottom-8 left-1/2 z-[60] -translate-x-1/2">
      <Transition name="toast">
        <div
          v-if="store.feedback"
          :key="store.feedback.id"
          class="app-panel px-5 py-3 text-sm font-medium text-ink-1 shadow-xl"
        >
          {{ store.feedback.message }}
        </div>
      </Transition>
    </div>
  </section>
</template>

<style scoped>
.toast-enter-active,
.toast-leave-active {
  transition:
    opacity 160ms ease,
    transform 160ms ease;
}
.toast-enter-from,
.toast-leave-to {
  opacity: 0;
  transform: translateY(8px);
}
</style>
