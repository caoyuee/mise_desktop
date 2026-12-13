# AGENTS.md — mise-desktop 开发与代理协作约束

> 本文件是给人类开发者与 AI 代理的**项目宪法**。改动代码前必读；违反约束的 PR/提交应被拒绝。

## 项目定位

`mise-desktop` 是 [mise_gui](https://github.com/kaisir/mise_gui)(Flutter 版,本地路径 `~/Documents/mise_gui-master`)的 Tauri 2 重写版,**独立仓库、独立发版**。Flutter 仓库仅作为移植对照与功能参照,不进本仓库。

- 技术栈: Tauri 2 + Vue 3 + TypeScript + Pinia + Vue Router + Tailwind CSS 4 + Rust (tokio)
- 包管理: **pnpm**(禁止 npm/yarn;`packageManager` 字段已钉住 pnpm 版本)
- 标识符: `com.kaisir.miseGui` **保持不变** —— 与 Flutter 版共享应用数据目录,历史记录/扫描目录配置无缝延续

## 目录结构

```
src/                 Vue 3 前端(views/components/stores/router/lib)
src-tauri/
  src/
    main.rs          桌面入口(薄壳,只调 mise_desktop_lib::run())
    lib.rs           Tauri Builder:状态管理 + 命令注册
    models.rs        serde 数据模型(与 Dart app_models.dart 逐字段对应)
    version.rs       版本比较器(Dart compareToolVersions 逐行移植)
    shellenv.rs      登录 shell 环境 / 代理 / 失败诊断 / 回退类别
    process.rs       进程执行层(超时终止、流式输出、PATH 解析、环境构建)
    query.rs         mise JSON 输出解析(ls/current/remote/outdated/settings/env/which)
    domain.rs        MiseCliService(hydrate、环境信号、健康度、候选)
    action.rs        动作层(脚本解析、锁文件清理、进度事件)——P2
    history.rs       操作历史持久化(gui_history.json)——P2
    scan_directory.rs 扫描目录持久化(project_scan_directories.json)——P2
    commands/mise.rs Tauri 命令(薄代理:只做 参数→服务→结果)
  capabilities/      Tauri 2 权限声明
docs/tauri-migration.md  完整迁移方案(P0–P7)
```

## 移植纪律(最重要)

1. **逐文件对应**: `lib/services/<x>_service.dart` → `src-tauri/src/<x>.rs`。移植时先读 Dart 源码,再写 Rust;不凭记忆猜语义。
2. **文案逐字一致**: 面向用户的中文文案(detail/notice/诊断)必须与 Dart 版逐字相同,除非确有 bug——发现不一致先对照 Dart 源确认。
3. **测试 1:1**: Dart 服务层测试逐个移植(`/// Port of <Dart test name>` 注释标记),断言语义对齐 Dart,不"改进"断言。
4. **serde 形状对齐**: 前后端契约字段用 `#[serde(rename_all = "camelCase")]`,与 Dart JSON 编码字段名一致(历史记录文件格式必须字节级兼容)。
5. **持久化路径对齐**: 历史与扫描目录的存储路径沿用 Dart 版逻辑(`gui_history.json` / `project_scan_directories.json`),保证 Flutter → Tauri 无缝升级;新增持久化一律走应用数据目录。
6. **吞错要有注释**: Dart 版 best-effort 吞错的地方(历史读写等)Rust 侧保留同样行为并注释 `// best-effort: 与 Dart 一致,失败静默`。

## 代码约束

- **前端**: `pnpm lint`(oxlint,0 error 0 warning)+ `pnpm format`(prettier)。提交前跑 `pnpm format:check`;husky + lint-staged 已挂在 pre-commit。
- **Rust**: `cargo check --workspace --all-targets` **零警告**。确属"后续阶段才挂载"的 API 用 `#[allow(dead_code)] // P<N>: <挂载点>` 标注,不留裸警告。
- **错误处理**: 领域层返回 `Result<T, MiseProcessError>`;Tauri 命令层映射为 `Result<T, String>`(完整错误文本,前端直接展示)。
- **命名**: Rust struct/field snake_case + serde camelCase 出口;前端 TS camelCase;组件 PascalCase 文件。
- **文案**: 全部中文,术语与 Dart 版一致(工具链/活跃项/回退/健康度…)。

## 命令速查

```bash
pnpm install            # 安装依赖(必须用 pnpm)
pnpm dev                # Vite 开发服务器(纯前端调试)
pnpm tauri dev          # 桌面应用开发模式
pnpm build              # vue-tsc 类型检查 + vite 构建
pnpm lint / lint:fix    # oxlint 检查/修复
pnpm format / format:check  # prettier
cargo test              # Rust 全量测试(在 src-tauri/ 下)
cargo check             # Rust 快速编译检查
```

## Tauri 约定

- 新增命令: `commands/mise.rs` 写命令函数 → `lib.rs` 的 `invoke_handler` 注册。命令层**不写业务逻辑**,只做参数透传与错误映射。
- 长任务(install/use 等分钟级动作): 通过 `app.emit("mise-action-progress", event)` 推进度事件,前端 `listen()` 消费;命令本身返回最终结果。
- 权限: 前端需要的能力加进 `capabilities/default.json`,最小化授予。
- 图标: `src-tauri/icons/` 由 `pnpm tauri icon <源图>` 生成,不要手改。

## 提交纪律

- Conventional Commits(`feat:` / `fix:` / `chore:` / `test:` / `docs:`),一次提交一个完整可验证的变更。
- 提交前验证清单(全绿才提交):
  1. `pnpm lint && pnpm format:check`
  2. `pnpm build`
  3. `cargo check --workspace --all-targets`(零警告)
  4. `cargo test`
- 迁移阶段每个 P 阶段(P0–P7)完成时更新 `docs/tauri-migration.md` 的进度表。

## 当前路线图

| 阶段 | 内容                                                       | 状态   |
| ---- | ---------------------------------------------------------- | ------ |
| P0   | 脚手架(Tauri 2 + Vue 3 外壳)                               | ✅     |
| P1   | Rust 核心域(process/query/shellenv/version/domain,36 测试) | ✅     |
| P2   | 动作层 + 历史持久化 + 扫描目录持久化                       | 进行中 |
| P3   | 配置服务(toml_edit diff + notify 监听)                     | 待开始 |
| P4   | 项目扫描(walkdir + 覆盖分析)                               | 待开始 |
| P5   | 前端四页面完整移植                                         | 待开始 |
| P6   | 应用内更新                                                 | 待开始 |
| P7   | 打包与 CI(dmg/nsis/deb)                                    | 待开始 |
