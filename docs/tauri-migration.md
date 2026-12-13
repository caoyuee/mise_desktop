# Tauri 重构迁移方案

> 目标:用 Tauri 2 + Vue 3 重写 Flutter 版 Mise GUI,保留全部业务能力,UI 重新设计。
> Flutter 旧代码(`lib/`、`pubspec.yaml` 等)在迁移完成前保留作对照,基线 commit `4f4886c`。

## 技术栈

| 项       | 选择                                                     |
| -------- | -------------------------------------------------------- |
| 桌面框架 | Tauri 2                                                  |
| 前端     | Vue 3 + TypeScript + Pinia + Vue Router                  |
| 样式     | Tailwind CSS 4(自定义设计令牌,深浅双主题)                |
| 构建     | Vite 7 + vue-tsc                                         |
| Rust 域  | tokio / serde / toml_edit(P3) / notify(P3) / walkdir(P4) |

## 层级映射(Flutter → Tauri)

| Flutter 现状                                                                                                                           | Tauri 对应                                                      | 阶段 |
| -------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------- | ---- |
| `lib/services/mise_process_service.dart`(966 行:可执行文件定位、登录 shell 环境捕获、超时)                                             | Rust `mise::process`(tokio::process + `$SHELL -lc` marker 协议) | P1   |
| `lib/services/mise_query_service.dart`(`ls --json` / `ls-remote --json` / `outdated --json` / `settings ls --json-extended` / `which`) | Rust `mise::query` + serde 强类型                               | P1   |
| `lib/models/app_models.dart`(661 行,HealthLevel 贯穿)                                                                                  | Rust `models` + serde,前端 TS 类型镜像                          | P1   |
| `lib/services/mise_cli_service.dart`(业务聚合、版本比较器、项目影响)                                                                   | Rust `mise::domain`                                             | P1   |
| `lib/services/mise_action_service.dart`(动作执行、锁文件快照、失败清理)                                                                | Rust `mise::actions` + `app.emit()` 事件流                      | P2   |
| `history_service.dart` / `scan_directory_service.dart`(JSON 持久化)                                                                    | Rust 读写 `app_data_dir()`                                      | P2   |
| `config_service.dart`(TOML diff 预览、runtime/proxy 设置)                                                                              | Rust `config`(toml_edit 保格式编辑)                             | P3   |
| `config_watch_service.dart`(文件监听 320ms debounce)                                                                                   | Rust `notify` + 事件推送                                        | P3   |
| `project_scan_service.dart`(BFS 扫描 mise.toml/.tool-versions、覆盖分析)                                                               | Rust `scan`(walkdir + ignore)                                   | P4   |
| `mise_self_update_service.dart`(GitHub API、按来源生成升级命令)                                                                        | Rust `mise::self_update`                                        | P6   |
| `app_update_service.dart`(应用自更)                                                                                                    | `tauri-plugin-updater`                                          | P6   |
| `file_selector`                                                                                                                        | `tauri-plugin-dialog`                                           | P4   |
| `package_info_plus`                                                                                                                    | `tauri::AppHandle.package_info()`                               | P6   |
| MethodChannel `toggleMaximize`                                                                                                         | Tauri window API(自定义标题栏用 data-tauri-drag-region)         | P5   |
| `scripts/` 手写打包(DMG/zip/tar)                                                                                                       | tauri bundler + GitHub Actions                                  | P7   |

## 阶段计划

- **P0 脚手架**(本次):Vite+Vue3+TS+Pinia+Tailwind4、src-tauri 骨架、图标、`mise_version` 冒烟命令、主题外壳。
- **P1 Rust 核心域**:serde 模型对齐 `app_models.dart` → 进程执行(含 shell 环境捕获)→ JSON 查询 → `#[tauri::command]` 暴露;`cargo test` 对照 `test/mise_*_test.dart` 验证。
- **P2 动作+持久化**:install/use/uninstall(事件流推送进度)、历史与扫描目录持久化。
- **P3 配置服务**:toml_edit 编辑+diff 预览、notify 文件监听。
- **P4 项目扫描**:walkdir 扫描 + 覆盖分析 + 目录管理 UI(tauri-plugin-dialog)。
- **P5 前端四页面**:总览/工具/项目/配置完整 UI、响应式侧栏、自定义标题栏、缺 mise 引导页。
- **P6 更新**:tauri-plugin-updater(应用自更)+ mise 自升级。
- **P7 打包/CI**:tauri bundler 配置 + GitHub Actions 三平台矩阵,移除 Flutter 代码。

## 约定

- Rust 命令集中在 `src-tauri/src/commands/`,领域逻辑放 `src-tauri/src/`(commands 只做参数转换与错误映射)。
- 错误返回统一 `Result<T, String>`(P1 起改结构化错误枚举 + serde 序列化)。
- 长任务通过 Tauri 事件(`emit`)推送进度,前端 Pinia store 订阅。
- 持久化路径一律走 Tauri `app_data_dir()`,不再手写平台判断(与 Flutter 版 `~/Library/Application Support/mise_gui/` 等路径等价)。
- bundle id 沿用 `com.kaisir.miseGui`,保证数据路径连续。
- 前端旧打包脚本保留为 `npm run legacy:*`。

## P6 交付备注

- **mise 自升级**:`src-tauri/src/self_update.rs` 移植 `mise_self_update_service.dart`,命令 `mise_check_self_update` / `mise_run_self_update`(复用 action 事件流)。来源检测顺序:homebrew → scoop → winget → npm → cargo → 兜底 `mise self-update --yes`;npm/cargo 为相对 Dart 的新增。版本比较与 Dart `normalizeReleaseVersion`/`compareReleaseVersions` 逐行对齐。
- **应用自更**:`tauri-plugin-updater` + `tauri-plugin-process`(relaunch)。端点在 `src-tauri/tauri.conf.json` 的 `plugins.updater.endpoints`,**发布前把 `{REPO_OWNER}` 占位符替换为实际 GitHub org/user**;签名密钥经 CI 的 `TAURI_SIGNING_PRIVATE_KEY` 注入(`bundle.createUpdaterArtifacts: true`)。
- 前端入口:侧边栏底部"检查应用更新"(stores/appUpdate.ts,支持 available → 下载安装 → 重启)。
- 剩余待办(P7):CI 已就位(`.github/workflows/ci.yml` 质量门禁 + `release.yml` 三平台 tauri-action draft release);Flutter 原仓库 `mise_gui-master` 按用户指示另行处置,未删除。
