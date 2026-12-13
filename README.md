# mise Desktop

[mise](https://mise.jdx.dev/) 的跨平台桌面 GUI —— 基于 **Tauri 2 + Vue 3**。用于可视化和管理 mise 开发环境:工具链版本、活跃环境、项目配置与一键安装/切换。

## 特性

- 环境总览:活跃工具链、PATH 导出、JAVA_HOME、配置来源等健康信号
- 工具管理:已安装版本、远端版本查询、安装/切换/卸载(mise CLI 驱动)
- 项目扫描:目录树中发现 `.mise.toml` / `.tool-versions` 等版本声明,分析项目级锁定与全局配置的差异
- 配置编辑:文档/运行时设置/网络代理/Java 别名的"草稿 → 预览 diff → 确认保存"编辑流,配置变更实时监听
- 动作历史:本地持久化的操作记录(成功/失败/耗时/输出摘要)
- 应用自更:应用内检查/下载/重启升级(mise 本体升级同样内置)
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
cd src-tauri && cargo test   # Rust 领域层测试
pnpm lint                    # oxlint
pnpm format:check            # prettier
```

## 目录结构

见 [AGENTS.md](AGENTS.md) —— 其中定义了模块职责、代码约束与提交规范,**开发前必读**。

## License

MIT © 2026 likai
