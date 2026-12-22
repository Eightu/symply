# Symply 开发与合并规范

Symply 的主程序在 [apps/desktop](apps/desktop)。默认开发环境为 Windows x64、稳定版 Rust MSVC、Visual Studio C++ 生成工具、Windows SDK 和 PowerShell 7.2 以上。用 rustup 安装 `rustfmt` 和 `clippy`。提交时保留 Cargo.lock，避免在功能分支顺手升级无关依赖。

## 从一个小改动开始

```powershell
git fetch origin
git switch -c fix/caption-hover origin/main
cargo run --release --locked -p symply
```

先说明预期行为、复现路径和验收点。一个分支解决一个可独立评审、验证和回退的问题。已有未提交工作时先确认归属，再切换分支。关闭窗口默认会收进托盘，重新构建或测量前请从托盘退出正在使用同一可执行文件的实例。

## 分支、提交与 PR

- `main` 保持可构建。日常使用短期分支 `<type>/<topic>`，主题用小写英文、数字和单连字符，可带编号，例如 `feat/42-event-filter`、`test/header-dpi`。
- 类型统一为 `feat`、`fix`、`refactor`、`perf`、`test`、`docs`、`build`、`ci`、`chore`。选择最能描述交付结果的类型。
- 提交和 PR 标题采用 `<type>(<scope>): <summary>`。范围可省略，常用 `desktop`、`ui`、`windows`、`sim`、`bench`、`repo`。摘要说明具体变化，可用中文或英文。破坏兼容时在冒号前加 `!`，正文写迁移方式。
- 示例为 `fix(ui): keep caption hover flush at 150% scale`。用独立提交分开行为、文档与工具调整，相关回归测试随修复一起提交。提交前用 `git diff --cached` 核对范围，检查作者和提交者身份。
- 个人开发也走 PR。提交者可以自审，使用 [PR 模板](.github/pull_request_template.md) 记录复现、验证和剩余风险。外部贡献由维护者审阅。涉及真实硬件写入、特权、驱动或敏感数据的变更要单独说明授权、失败处理与恢复步骤，由维护者明确确认范围。

## 代码与界面

| 区域 | 约定 |
|---|---|
| Rust | Edition 2024，使用仓库 rustfmt 配置。模块和函数用 snake_case，类型用 UpperCamelCase，常量用 SCREAMING_SNAKE_CASE。可恢复的失败返回 Result 或提供可见降级。给 unsafe 块写明资源所有权、线程或指针的安全前提。 |
| Slint | 每级 4 空格，属性、回调用小写连字符。相关短布局属性可同一行。共用样式集中在 [system.slint](apps/desktop/ui/system.slint)。新增字号、字体、颜色和间距先定义角色，再在页面引用。 |
| Windows | 平台代码放在 Windows 模块，UI 线程拥有窗口。隐藏或最小化时暂停界面刷新，恢复保留手动暂停。优先事件驱动，说明新增后台工作和依赖成本。 |
| 模拟数据 | 桌面演示数据和事件在桌面模块维护。`crates/sim` 是历史对比原型的共享输入。演示、只读诊断、硬件写入要明确区分。 |
| 文件 | UTF-8，遵循 .editorconfig 和 .gitattributes。PowerShell 使用 CRLF，其余文本使用 LF。注释说明意图或约束。英文 README 面向使用者，中文设计文档区分已实现能力与规划。 |

## 提交前验证

在仓库根目录运行以下命令。脚本在第一个失败处停止。

```powershell
cargo fmt --all
pwsh -NoProfile -File scripts/check.ps1 -Branch (git branch --show-current)
git diff --cached --check
```

[统一检查](scripts/check.ps1) 检查文件与文档链接、PowerShell 语法、Slint 缩进、Rust 格式、全工作区 Clippy、全目标测试和桌面发布版构建。日常快速验证可运行 `cargo test --locked --release -p symply`。只想检查文件和命名时使用 `-PolicyOnly`。快速检查不能代替合并前的完整验证。

| 改动 | 还要验证什么 |
|---|---|
| 缺陷修复 | 保留能捕获原问题的回归用例，说明触发条件和预期结果。 |
| UI | 参照[桌面验收标准](docs/design/desktop.md)检查双主题、窄窗、缩放、选中及悬停。用 `cargo test --locked --release -p symply export_design_previews -- --ignored` 导出到 `.artifacts/ui/`，逐张核对后只更新有意变化的参考图。 |
| 事件监控 | 先用合成数据验证过滤、日志覆盖、去重、来源切换和隐私。按[专项说明](docs/design/whea.md)核对本机读取和通知，保留未验证项，禁止诱发硬件故障。 |
| 窗口与托盘 | 实机检查拖动、四边缩放、最大化与还原、重复启动、收进托盘再打开、彻底退出。离屏测试无法覆盖 Windows 合成器。 |
| 性能 | 写明版本、模式、缩放、采样时长和基线。分开报告窗口被发现、首次可交互、托盘恢复与空闲 CPU。参见[测量说明](README.md#reproduce-the-measurements)。 |
| 依赖及构建 | 检查 Cargo.lock 差异、包体和许可。运行全工作区检查，确认各对比程序仍能编译。 |

## 合并和回退

1. 以最新的 main 为基线解决冲突。在待合并的最新提交上确认 Windows 检查通过、讨论已处理、相关实机验证有记录。跳过的项目写明原因与风险。CI 自动检查分支和 PR 标题，提交正文与实机结果由评审者核对。
2. 默认用 **Squash and merge**，合并标题沿用 PR 标题。需要保留独立历史时在 PR 中说明理由。禁止对共享分支强推。合并后核对 main 的构建结果，再清理已合并的短期分支。
3. 回归影响使用时，从 main 新建修复分支，用 `git revert <合并后的提交>` 生成回退提交，补充复现并重新通过验证。标签和发布独立处理。
4. 以上是项目协作约定。远端保护规则和必需检查由维护者单独配置。

## 公开内容

只提交审阅过的合成数据和界面参考图。诊断副本、性能原始结果和临时截图放在 `.artifacts/`，构建产物放在 `target/`。不要提交真实事件、转储、密钥、设备标识、个人目录或公司内部信息。新增资源记录来源和许可。
