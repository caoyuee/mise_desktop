# mise Desktop

[mise](https://mise.jdx.dev/) 的跨平台桌面 GUI —— 基于 **Tauri 2 + Vue 3** 重写,前身是 Flutter 版 [mise_gui](https://github.com/kaisir/mise_gui)。用于可视化和管理 mise 开发环境:工具链版本、活跃环境、项目配置与一键安装/切换。

> 重写期间与 Flutter 版**数据兼容**:沿用同一个应用数据目录(`com.kaisir.miseGui`)与历史记录文件格式,可以从 Flutter 版无缝切换。

## 特性

- 环境总览:活跃工具链、PATH 导出、JAVA_HOME、配置来源等健康信号
- 工具管理:已安装版本、远端版本查询、安装/切换/卸载(mise CLI 驱动)
- 项目扫描:目录树中发现 `.mise.toml` / `.tool-versions` 等版本声明
- 动作历史:本地持久化的操作记录(成功/失败/耗时/输出摘要)
- 深浅色主题,跟随系统

## 环境要求

| 依赖    | 版本                         |
| ------- | ---------------------------- |
| Node.js | ≥ 20(开发环境 26 实测)       |
| pnpm    | 12(`packageManager` 已钉住)  |
| Rust    | stable(1.77+)                |
| mise    | 任意近期版本(应用运行时调用) |

## 快速开始

```bash
pnpm install          # 安装依赖
pnpm tauri dev        # 桌面应用开发模式
pnpm build            # 类型检查 + 前端构建
pnpm tauri build      # 打包(dmg/nsis/deb/appimage)
```

仅调试前端(不需要 Rust):`pnpm dev` 后浏览器打开 Vite 地址。

## 测试

```bash
cd src-tauri && cargo test   # Rust 领域层测试(含 Dart 服务层测试的 1:1 移植)
pnpm lint                    # oxlint
pnpm format:check            # prettier
```

## 目录结构

见 [AGENTS.md](AGENTS.md) —— 其中同时定义了移植纪律、代码约束与提交规范,**开发前必读**。

## 迁移状态

| 阶段 | 内容                                               | 状态   |
| ---- | -------------------------------------------------- | ------ |
| P0   | 脚手架(Tauri 2 + Vue 3 外壳)                       | ✅     |
| P1   | Rust 核心域(process/query/shellenv/version/domain) | ✅     |
| P2   | 动作层 + 历史持久化 + 扫描目录持久化               | 进行中 |
| P3   | 配置服务(toml diff + 文件监听)                     | 待开始 |
| P4   | 项目扫描                                           | 待开始 |
| P5   | 前端页面完整移植                                   | 待开始 |
| P6   | 应用内更新                                         | 待开始 |
| P7   | 打包与 CI                                          | 待开始 |

详细方案见 [docs/tauri-migration.md](docs/tauri-migration.md)。

## License

MIT,沿用上游 [mise_gui](https://github.com/kaisir/mise_gui) 的许可(Copyright (c) 2026 likai)。
