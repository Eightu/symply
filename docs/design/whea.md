# 本机 WHEA 监控

## 使用

在设置的“数据来源”中切换。Windows 首次使用默认选“本机”。启动参数只覆盖当前实例，从设置手动切换时才保存到 `%LOCALAPPDATA%\Symply\source.txt`。单实例已存在时，再次启动仅恢复该窗口。

| 模式 | 窗口可见 | 最小化或收进托盘 |
|---|---|---|
| 模拟数据 `--demo` | 离线仪表、虚构事件、模拟调校 | 停止模拟时钟 |
| 本机 `--live` | 只读查询和订阅 WHEA | 取消订阅，恢复时重新读取 |
| 本机 + 后台 `--watch` | 与本机相同 | 保留事件等待，托盘图标悬停可查看状态 |

本机模式读取 [TZ01 固件温度](thermal.md)和 [CPU 封装功耗](rapl.md)，可选读取 [NVIDIA GPU 温度和功耗](gpu.md)。传感器采样和 WHEA 订阅相互独立，隐藏时两种本机模式都停止 CPU 和 GPU 采样。总览显示过去 24 小时和 7 天的已更正、未更正及未分类记录。点击“查看记录”进入同一时间范围。稳定性页面可按时间、来源和等级组合筛选。点击刷新可重新连接。没有管理员权限时仍使用当前登录用户的权限，失败时只显示原因。

## 数据路径

- [模拟源](../../apps/desktop/src/simulation.rs) 独立生成仪表、曲线、模拟事件和固定参考时钟。[本机源](../../apps/desktop/src/whea.rs) 在工作线程调用 Windows Event Log，使用 System 通道的 Microsoft-Windows-WHEA-Logger 提供程序。两条路径共享[事件模型](../../apps/desktop/src/telemetry.rs)及[筛选与导出](../../apps/desktop/src/events.rs)。
- 用 [EvtSubscribe](https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtsubscribe) 订阅未来事件，在订阅句柄上调用 EvtNext 到无更多项，使通知信号进入等待状态。再用 [EvtQuery](https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtquery) 倒序读取近 7 天。读取最早一条系统日志的时间来估计覆盖范围。不会逐秒扫描日志、启动命令行子进程或创建常驻服务。
- 工作线程等待取消信号、事件通知或下一条记录离开时间窗口。新事件按约一秒合并，重新订阅并补读有限时间窗。恢复、系统时间变更或手动刷新时重新建订阅，界面按订阅代次忽略迟到结果。退出后由 Windows 继续保留系统日志。
- 隐藏时不刷新绑定到窗口的状态文字。暂停状态由托盘提示展示。可选的后台订阅只更新内存快照、未读标记和托盘提示，恢复时再更新界面。回归时同时测两种后台模式，单独检查关闭到托盘和最小化路径。
- 单次保留最近 512 条记录，同一快照按系统记录号去重，保留同一时间的不同事件。超限、字段解析失败或日志覆盖不足时显示提示，数量显示下限或“—”。日志若已覆盖或被清除，无法补回已丢失的历史。最早记录时间不能证明期间没有缺口。若订阅失败但历史可读，显示“仅历史”，操作刷新后再尝试订阅。
- 时间以系统事件 UTC 时间计算，在本地时区展示。按提供程序事件 ID 分类，未知等级保留“未分类”。仅使用事件显式提供的 APIC 标识对照当前拓扑，不能推断蓝屏根因。没有解析完整 CPER 二进制记录。
- 默认只在内存保留筛选所需字段。导出预览冻结当前结果，保存前请检查时间、记录号、APIC、MCA Bank、错误类型、当前 CPU 拓扑和匹配依据。不会导出原始 XML、计算机名、用户标识、内存地址或 RawData。真实摘要文件前缀为 `symply-whea-`，模拟摘要为 `symply-demo-`。

## 处理器事件与当前拓扑

在稳定性页选择时间范围、来源和等级。点击“核心分布”按物理核心查看筛选结果，点击一行可查看该核最近一条匹配记录。列表、详情和导出预览使用同一组记录。记录数指筛选后实际读取的记录，覆盖不完整时仍保留提示。线程计数包括参考记录，启动后与参考两列分开计数。

- [解析器](../../apps/desktop/src/whea.rs)只读取 EventData 下唯一的数字字段，支持十进制和十六进制。当前只对处理器事件 18、19 的 ApicId 做完整数值匹配。零有效。缺失、重复、溢出、全 1 标识和其他事件类型均不参与分组。不能用 Windows 逻辑编号代替 APIC ID。
- [关联模块](../../apps/desktop/src/association.rs)按[拓扑识别规则](processors.md)建立当前单组映射。映射缺失或冲突时仍可浏览原始事件。无匹配的 ID 不计入任何核心。核类型未知时只显示核心索引。WHEA 分析不还原旧拓扑，也不会触发[进程调度规则](scheduling.md)。
- 启动边界取 System 通道最近一条 Microsoft-Windows-Kernel-General 事件 12。事件时间不早于边界且记录号更大时计入“启动后”。早于边界或时间与记录号不一致，或启动记录缺失时，仅按当前映射给出带星号的参考。日志截断、时钟调整和拓扑变化会限制可信度。报告事件的处理器未必是故障源。
- 仅在稳定性页可见且近七天存在候选记录时异步识别。每次订阅会话按需读取一次，筛选和新事件复用结果。手动刷新、恢复和来源切换时失效。识别失败时等待下一次刷新。完成后按订阅代次丢弃过期结果。隐藏时不发起识别，不新增轮询或常驻线程。
- 模拟模式使用虚构的同核线程与启动边界，不读取设备。复制单条记录包含该条的匹配依据。导出预览另含筛选后的核心分布，预览内容不随后续事件改变。

## 验证

常规回归使用合成样例。经授权在 Windows 本机运行下列专项测试，检查订阅创建、历史查询、取消和线程退出。不会生成硬件错误。

```powershell
cargo test --locked --release -p symply local_subscription -- --ignored --nocapture
```

要独立验证未来事件通知，可在已启用 Windows PowerShell 经典日志的本机运行 `cargo test --locked --release -p symply native_notification -- --ignored`。它通过相同的订阅函数等待一次 Windows PowerShell 启动事件（ID 400），执行一次无配置的 Get-Date，不读取命令正文。该测试和本机日志测试都不进入常规 CI。

同时获准读取本机处理器拓扑及系统日志时，分别执行以下命令。第一项输出近 7 天的对照结果，第二项单独初始化 Slint 测试事件循环，检查异步关联、筛选、汇总与预览。输出仅留在本机。

```powershell
cargo test --locked --release -p symply --bin symply local_association -- --ignored --nocapture
cargo test --locked --release -p symply --bin symply local_mapping_ui -- --ignored --nocapture
```

用事件查看器的相同时间窗口与提供程序核对计数。实机另查窗口关闭到托盘、单实例唤醒、最小化恢复、切换来源、退出与休眠恢复。截图、测试 CSV 和真实日志留在本地。

## 性能复现

从同一工具链的 Release 构建各复制一份 EXE 到本地 `.artifacts`，退出已有实例后运行。每个 CSV 路径须未被使用。

```powershell
pwsh -File benchmarks/monitor.ps1 -Exe .artifacts/baseline.exe -Mode demo -OutFile .artifacts/base.csv
pwsh -File benchmarks/monitor.ps1 -Exe target/release/symply.exe -Mode live -OutFile .artifacts/live.csv
pwsh -File benchmarks/monitor.ps1 -Exe target/release/symply.exe -Mode watch -HiddenOnly -OutFile .artifacts/watch.csv
```

[测量脚本](../../benchmarks/monitor.ps1) 固定深色稳定性页。每种状态预热 5 秒，默认每轮至少 60 秒，共三轮。每秒记录一次进程私有字节，取轮内平均值。CPU 指标为进程累计 CPU 时间增量除以实际时长及逻辑处理器数。可见指窗口未隐藏或最小化，允许被其他窗口遮挡。隐藏用 WM_SHOWWINDOW 对应的系统路径，不改变关闭偏好。脚本只关闭自己启动的进程。比较时报告中位数和范围，零 CPU 时间表示未达到计时分辨率。系统日志服务和整机功耗不含在进程统计中。

需要避开工作区时可在基线和候选版本上分别使用 `-OffscreenOnly -Seconds 60`，仅测窗口保持显示且移至桌面外的情况。与 `-HiddenOnly` 互斥。测量途中若窗口被最小化或进程退出，该轮作废。不同桌面或系统环境的结果应分组比较。该数据适合比较空闲时的进程开销，不能用来推断实际屏幕上的重绘、交互或合成成本。
