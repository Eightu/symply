# Symply 桌面预览版 ｜ 界面与排版基准

应用版本 0.1.0 · 视觉稿 0.4 · Windows x64 · Rust + Slint 软件渲染

[设计方向](visual.md) · [后续产品规划](product.md) · [共享样式和组件](../../apps/desktop/ui/system.slint) · [窗口布局](../../apps/desktop/ui/app.slint)

## 界面参考图

下列图片使用应用的 Slint 软件渲染器离屏生成，包含一体化标题栏。窗口尺寸 1080 × 720 逻辑像素，模拟缩放 150%，使用同一组暂停的模拟数据。

| 页面 | 浅色 | 深色 |
|---|---|---|
| 总览 | [![浅色总览](../screenshots/desktop/light-home.png)](../screenshots/desktop/light-home.png) | [![深色总览](../screenshots/desktop/dark-home.png)](../screenshots/desktop/dark-home.png) |
| 稳定性 | [![浅色记录](../screenshots/desktop/light-stability.png)](../screenshots/desktop/light-stability.png) | [![深色记录](../screenshots/desktop/dark-stability.png)](../screenshots/desktop/dark-stability.png) |
| 模拟性能 | [![浅色模拟性能](../screenshots/desktop/light-tuning.png)](../screenshots/desktop/light-tuning.png) | [![深色模拟性能](../screenshots/desktop/dark-tuning.png)](../screenshots/desktop/dark-tuning.png) |
| 性能 | [![浅色性能](../screenshots/desktop/light-performance.png)](../screenshots/desktop/light-performance.png) | [![深色性能](../screenshots/desktop/dark-performance.png)](../screenshots/desktop/dark-performance.png) |
| 本次最高 | [![浅色最高转速](../screenshots/desktop/light-maximum.png)](../screenshots/desktop/light-maximum.png) | [![深色最高转速](../screenshots/desktop/dark-maximum.png)](../screenshots/desktop/dark-maximum.png) |
| 风扇控制 | [![浅色风扇控制](../screenshots/desktop/light-cooling.png)](../screenshots/desktop/light-cooling.png) | [![深色风扇控制](../screenshots/desktop/dark-cooling.png)](../screenshots/desktop/dark-cooling.png) |
| 调度 | [![浅色调度](../screenshots/desktop/light-scheduling.png)](../screenshots/desktop/light-scheduling.png) | [![深色调度](../screenshots/desktop/dark-scheduling.png)](../screenshots/desktop/dark-scheduling.png) |
| 设置 | [![浅色设置](../screenshots/desktop/light-settings.png)](../screenshots/desktop/light-settings.png) | [![深色设置](../screenshots/desktop/dark-settings.png)](../screenshots/desktop/dark-settings.png) |

## 本机监控与模拟演示

Windows 首次运行默认显示本机 WHEA 记录。总览对比过去 24 小时与 7 天，稳定性页可筛选和导出。默认隐藏窗口时暂停订阅，也可选择“本机 + 后台”。详见[数据来源、权限和验证](whea.md)。

本机总览自动读取 [TZ01 固件温度](thermal.md)和 [CPU 封装功耗](rapl.md)，可按需开启 [NVIDIA GPU 温度与功耗](gpu.md)。传感器只在本机总览可见时读取。热区每 5 秒读取一次，功耗和 GPU 与模拟演示共用频率设置。

四项读数使用 36 px 的数字和 16 px 的单位。内容区宽度达到 900 px 时，左侧 64% 等分为四列，右侧放置 GPU 状态及开关。更窄时四列占满整行，GPU 控制区、风扇行和 WHEA 区下移 80 px。读数缺失时保留原列宽。

[实验性风扇转速](fan.md)独占 80 px 高的一行，位于 GPU 和核心负载之间。关闭时显示风险提示和“本次开启”。开启后两路转速与上方前两列左对齐，数字使用 22 px、单位使用 12 px，右侧保留 88 px 的停止按钮。两种本机模式下均只在总览可见时采样。以下为 100% 缩放的合成读数。

| 风扇状态 | 浅色 | 深色 |
|---|---|---|
| 默认关闭 | [浅色](../screenshots/desktop/light-gpu.png) | [深色](../screenshots/desktop/dark-gpu.png) |
| 本次开启 | [浅色](../screenshots/desktop/light-fan.png) | [深色](../screenshots/desktop/dark-fan.png) |

[核心负载](processors.md)位于风扇行与硬件稳定性之间。内容区宽度达到 900 px 时每行最多 32 个逻辑处理器，更窄时每行最多 16 个。每行 112 px，标题和详情合计 88 px，区域随行数增长。每根柱下标出 Windows 逻辑编号。点击选中后查看最新负载、组号、核心索引、同核线程、核类型和 x2APIC ID。选中颜色与 CPU 趋势共用，缺失读数显示“—”，再次点击取消。

[性能](performance-mode.md)与调度为两个一级入口。本机调度页可在「应用规则」与「单次启动」之间切换。已有启用的规则时优先展示规则页。见[规则浅色预览](../screenshots/desktop/light-rules.png)和[规则深色预览](../screenshots/desktop/dark-rules.png)。

本机模式下，进入 **调度 → 核心规避**，先核对同核逻辑 CPU，再选择程序并确认启动。见[进程调度与恢复](scheduling.md)及[浅色](../screenshots/desktop/light-scheduling.png)、[深色](../screenshots/desktop/dark-scheduling.png)预览。

下列仪表和性能示例需在设置中选“模拟数据”，或启动时传入 `--demo`。切换来源将清空模拟草稿、筛选条件和导出预览。

- **总览**　选择温度、功耗或转速读数切换趋势。悬停查看数值，点击固定相对时间位置，再点解除。点负载柱显示逻辑编号和负载，再点取消。右下角暂停或继续模拟时钟。
- **稳定性**　时间、来源、等级三项筛选可组合。示例时钟固定在 15:00，日志与设备无关。可复制单条摘要，或预览筛选结果后保存到本机。事件列表的 CPU 号来自当前拓扑，星号表示仅供参考。点击[核心分布](../screenshots/desktop/dark-distribution.png)查看筛选结果内的物理核心与线程计数，点击一行查看其最新记录。[窄窗口](../screenshots/desktop/compact-association.png)在列表和详情之间切换。
- **调度**　点选示例同核线程预览剩余逻辑 CPU 数，演示不操作进程。
- **性能**　选择预设，进入风扇控制，可分别编辑 CPU、GPU 前四个温度节点。更新模拟草稿后返回。先点击“模拟应用”，再点“确认应用”。恢复上次设置只生成草稿。退出后结束本次模拟。
- **设置**　外观与刷新频率使用分段选项。初次跟随系统，允许指定浅色或深色。可选 1 Hz、0.5 Hz。默认关闭到托盘，也可选择退出应用。偏好保存在 `%LOCALAPPDATA%\Symply\display.txt`，用户主动保存的摘要位于同目录的 `reports` 下。

## Windows 窗口

顶栏整合导航、最小化、最大化或还原、关闭。右上角三个按钮各为 48 × 48 逻辑像素，悬停背景贴顶、关闭按钮贴右，图标与品牌、导航及状态共用距顶边 24 逻辑像素的水平中心线。普通窗口使用 Windows 11 原生圆角。空白区域可拖动，四边及四角可调整尺寸。窗口宽度低于 920 时隐藏顶栏数据来源提示，底部保留模式标识。低于 800 时仅保留标志，导航左移 40，给窗口按钮留出空间。

同一 Windows 会话只运行一个实例。关闭到托盘或最小化时停止模拟计时器，恢复窗口时保留手动暂停。单击托盘图标或再次启动可恢复原窗口，右键菜单可彻底退出。若托盘注册失败，关闭将退出。性能脚本使用 --exit-on-close，测量前请先退出已有实例。

## 字体与排版

下表为默认字号和文字所在区域的高度，单位为逻辑像素。字重 400 用于正文和数字，600 用于分区、当前状态和操作重点，700 仅用于品牌字标。中文优先 Microsoft YaHei UI，读数与单位用 Segoe UI，原始字段用 Consolas。

| 角色 | 字号 | 文字区域高 | 字重 | 使用范围 |
|---|---:|---:|---:|---|
| 主读数 | 48 | 60 | 400 | 四项指标，紧凑布局减为 36 / 48 |
| 单位 | 20 | 26 | 400 | 比数字弱一级，紧凑布局为 16 |
| 页面标题 | 26 | 36 | 600 | 稳定性、模拟性能、设置 |
| 品牌 | 24 | 48 | 700 | 顶栏字标 |
| 分区标题 | 18 | 28 | 600 | 温度趋势、稳定性、核心负载 |
| 导航 | 16 | 36 | 400 / 600 | 当前项加重，辅以透明选中底 |
| 正文 | 14 | 22 | 400 | 表格值、描述和按钮文字 |
| 辅助 | 12 | 22 | 400 | 坐标轴、索引和底部状态 |

读数采用整数温度、整数转速和一位小数功耗。标签与数字左对齐。单位保持独立文字区域，沿数字右边界定位。长说明允许换行。图表靠实线圆点与虚线方点区分，不把色相作为唯一线索。

## 几何基准

| 对象 | 规则 |
|---|---|
| 间距 | 基数 4，常用 8 / 12 / 16 / 24 / 32。小于 4 的修正限于图标、分隔线和光学对齐 |
| 窗口 | 首选 1080 × 720，最小 640 × 480。顶栏 48，底栏 40，主画布两侧 12，窄窗 8，画布圆角 14 |
| 分区 | 默认上方读数带高 132。趋势与摘要之间留 32，左右可用宽度约 2∶1。设置页内容居中，最大宽度 760 |
| 交互 | 常规按钮高 36，圆角 7，焦点描边 2。事件行高 44。负载柱宽为单元的四分之一，最多 8，点击覆盖整格 |
| 缩放 | [800 × 600](../screenshots/desktop/medium-home.png) 将事件摘要放在图下。[640 × 480](../screenshots/desktop/compact-home.png) 读数改为两列，处理器分两行。中间区可以滚动，顶栏和底栏固定 |

样式由 Design、Label、Head、Small、Hit、Action、Choices 统一。新增页面优先复用上述组件。所有图表数据坐标和端点共用绘图区，调整纵横比后复核最左与最右两个采样点。

## 设计标准与自动检查

[system.slint](../../apps/desktop/ui/system.slint) 中的 Design 统一定义字体、字号、字重、间距、交互状态色、分区边距和关键控件尺寸。页面优先使用 Label、Small、Head、Hit、Action、Choices。修改公共样式时，同步更新这里的数值、[视觉回归测试](../../apps/desktop/src/visual_tests.rs)和受影响的参考图。

- 间距以 4 为基数。页签水平间隔 8，内容外边距 12，组间 16，分区内距 24，跨栏 32。页面专用图表坐标、图标路径和细线可单独定义。
- 顶栏高度、三个按钮的宽和高共用同一值 48。按钮组从右边界向左排布，顶边与客户区重合。每个图标为 12 × 12，中心距顶边 24。导航高 36，上下各留 6，不能把这段留白套用到窗口按钮。
- 浅色和深色共用布局。普通窗口按钮悬停复用选中底色，关闭悬停固定为 #E81123 配白色图标。浅色画布 #FFFFFF，深色画布 #181817，环境渐变只出现在画布外。完整色表见[视觉规范](visual.md)。
- 文本与画布的对比度下限为 4.5∶1，数据图形、焦点和必要边界为 3∶1。对比度按 sRGB 相对亮度计算。

在项目根目录运行 `cargo test --locked --release -p symply -p symply-sim`。常规测试无需打开桌面窗口，也不会写入用户偏好或覆盖截图。

| 检查 | 验收标准 |
|---|---|
| 设计值 | 间距、字号、字重、字体族、行高、控件尺寸和圆角匹配本表。两种主题均检查对比度以及悬停、选中、按下的透明度顺序 |
| 页面样式 | 扫描 ui 目录下的页面声明，检查直接写入的十六进制色值和本地字号、字重、字体。新样式先在 Design 中定义 |
| 渲染像素 | 使用 Slint 软件渲染器比较悬停前后发生变化的像素。矩形必须贴住顶边，关闭按钮同时贴住右边。检查标志、当前页签、状态圆点和按钮图标中心，允许字形与栅格造成最多约 1.5 逻辑像素的偏差 |
| 响应式与缩放 | 深浅主题均覆盖宽度与缩放组合 640 / 100%、800 / 125%、920 / 100%、1080 / 150%、1080 / 200%，并采样内容左侧边界 |
| 交互 | 检查点击分发、最大化命中区、边缘缩放、切页、暂停、调整和撤销、窄窗记录详情。Windows 实机另查原生圆角、贴靠和拖动 |

运行 `cargo test --locked --release -p symply export_design_previews -- --ignored` 可将五页双主题、关闭悬停和两档窄窗 PNG 输出到 `.artifacts/ui/`。确认变化符合预期后再更新 `docs/screenshots/desktop/`。该导出操作独立于测试断言。

[浅色关闭悬停](../screenshots/desktop/light-close-hover.png) · [深色关闭悬停](../screenshots/desktop/dark-close-hover.png)

## 验证边界

离屏渲染只覆盖客户区，系统圆角、窗口阴影、真实多显示器切换与系统缩放需要在 Windows 上核对。常规测试和截图使用合成数据。本机模式读取 WHEA、TZ01 和 CPU 封装功耗，可选读取 NVIDIA GPU 温度与功耗。单独开启风扇采样会向原厂接口提交状态查询，可能改变 OMCC。本机[最高转速](fan.md)需另行确认，手动曲线仅供预览，不安装后台服务或设置开机启动。
