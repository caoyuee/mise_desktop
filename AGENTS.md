# AGENTS.md — mise-desktop 开发与代理协作约束

> 本文件是给人类开发者与 AI 代理的**项目宪法**。改动代码前必读；违反约束的 PR/提交应被拒绝。

## 项目定位

`mise-desktop` 是 [mise](https://mise.jdx.dev/) 的跨平台桌面 GUI,**独立仓库、独立发版**。

- 技术栈: Tauri 2 + Vue 3 + TypeScript + Pinia + Vue Router + Tailwind CSS 4 + Rust (tokio)
- 包管理: **pnpm**(禁止 npm/yarn;`packageManager` 字段已钉住 pnpm 版本)
- 标识符: `com.kaisir.mise-desktop`

## 目录结构

```
src/                 Vue 3 前端(views/components/stores/router/lib)
src-tauri/
  src/
    main.rs          桌面入口(薄壳,只调 mise_desktop_lib::run())
    lib.rs           Tauri Builder:状态管理 + 插件 + 命令注册
    models.rs        serde 数据模型(前后端契约的单一事实来源)
    version.rs       版本比较器(语义化版本/预览通道排序)
    shellenv.rs      登录 shell 环境 / 代理 / 失败诊断 / 回退类别
    process.rs       进程执行层(超时终止、流式输出、PATH 解析、环境构建)
    query.rs         mise JSON 输出解析(ls/current/remote/outdated/settings/env/which)
    domain.rs        MiseCliService(hydrate、环境信号、健康度、候选)
    action.rs        动作层(脚本解析、锁文件清理、进度事件)
    history.rs       操作历史持久化(gui_history.json)
    scan_directory.rs 扫描目录持久化(project_scan_directories.json)
    config.rs        配置文档解析 + 保存 diff 预览
    config_watch.rs  配置文件监听(notify 防抖)
    project_scan.rs  项目扫描 + 覆盖分析
    self_update.rs   mise 本体自升级(来源检测 + 版本比较)
    commands/mise.rs Tauri 命令(薄代理:只做 参数→服务→结果)
  capabilities/      Tauri 2 权限声明
```

## 代码约束

- **前端**: `pnpm lint`(oxlint,0 error 0 warning)+ `pnpm format`(prettier)。提交前跑 `pnpm format:check`;husky + lint-staged 已挂在 pre-commit。
- **Rust**: `cargo clippy --all-targets` **零警告**(`cargo check` 零警告是底线)。确属"后续阶段才挂载"的 API 用 `#[allow(dead_code)] // <挂载点>` 标注,不留裸警告。
- **错误处理**: 领域层返回 `Result<T, MiseProcessError>`;Tauri 命令层映射为 `Result<T, String>`(完整错误文本,前端直接展示)。
- **命名**: Rust struct/field snake_case + serde camelCase 出口;前端 TS camelCase;组件 PascalCase 文件。
- **文案**: 全部中文,术语统一(工具链/活跃项/回退/健康度…)。
- **serde 形状对齐**: 前后端契约字段用 `#[serde(rename_all = "camelCase")]`,与 `src/lib/mise.ts` 的 TS 类型一一对应。
- **吞错要有注释**: best-effort 吞错的地方(历史读写等)保留同样行为并注释 `// best-effort: 失败静默`。

## 命令速查

```bash
pnpm install            # 安装依赖(必须用 pnpm)
pnpm dev                # Vite 开发服务器(纯前端调试)
pnpm tauri dev          # 桌面应用开发模式
pnpm build              # vue-tsc 类型检查 + vite 构建
pnpm lint / lint:fix    # oxlint 检查/修复
pnpm format / format:check  # prettier
cargo test              # Rust 全量测试(在 src-tauri/ 下)
cargo clippy            # Rust lint(提交前必须零警告)
```

## Tauri 约定

- 新增命令: `commands/mise.rs` 写命令函数 → `lib.rs` 的 `invoke_handler` 注册。命令层**不写业务逻辑**,只做参数透传与错误映射。
- 长任务(install/use 等分钟级动作): 通过 `app.emit("mise-action-progress", event)` 推进度事件,前端 `listen()` 消费;命令本身返回最终结果。
- 配置变更: `app.emit("mise-config-changed", payload)`,前端刷新受影响页面。
- 权限: 前端需要的能力加进 `capabilities/default.json`,最小化授予。
- 图标: `src-tauri/icons/` 由 `pnpm tauri icon <源图>` 生成,不要手改。
- 发版: 推 `v*` tag 触发 `release.yml`(三平台 draft release);应用自更依赖 updater 签名密钥与 `tauri.conf.json` 的 updater 端点。

## 提交纪律

- Conventional Commits(`feat:` / `fix:` / `chore:` / `test:` / `docs:`),一次提交一个完整可验证的变更。
- 提交前验证清单(全绿才提交):
  1. `pnpm lint && pnpm format:check`
  2. `pnpm build`
  3. `cargo clippy --all-targets`(零警告)
  4. `cargo test`
