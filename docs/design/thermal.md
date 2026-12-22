# Windows TZ01 固件温度

## 显示与兼容性

本机总览通过 Windows 的 Thermal Zone Information 计数器读取 ACPI 热区 `\_TZ.TZ01`。温度只用于观察，不能单独用于判断处理器故障、过热保护或调校。没有访问 MSR、发送原厂 WMI 指令、写入 EC 或安装驱动。

| 本机条件 | 总览显示 |
|---|---|
| Hasee Computer、QNLYS Series、BIOS SP161 三项匹配且热区可读 | CPU 温度 (EC) |
| 未验证的机型、BIOS 版本不同或无法读取机型信息，热区可读 | 热区 TZ01 |
| 计数器不存在、拒绝访问或响应与预期不符 | 无有效数值时显示“—”，停止尝试后可重试 |

只使用系统 BIOS 键中的厂商、产品和 BIOS 版本做本地匹配，忽略大小写和首尾空格。匹配不依赖序列号，也不会将识别信息写入配置或诊断报告。

当前机型的 ACPI 固件中，TZ01 的温度方法和处理器热管理路径都引用了 EC 的 RTMP 字段。固件读数可能滞后，特殊状态下可能返回预设值，例如 75 °C。单次有效读数无法区分回退值与相同的真实温度。因此保留 EC 标识，不作 CPU 内部 DTS 精度承诺。其他机型的同名热区可能对应不同传感器。新增白名单前需分别验证机型、固件版本和热区归属，不能仅凭温度与负载相关就扩大匹配范围。

参考 [ACPI 热管理规范](https://uefi.org/specs/ACPI/6.5/11_Thermal_Management.html)和 [Windows 热管理设计指南](https://learn.microsoft.com/en-us/windows-hardware/design/device-experiences/design-guide)。

## 采样与故障处理

- [热区适配器](../../apps/desktop/src/thermal.rs)使用 [PerfLib V2](../../apps/desktop/src/perflib.rs)，只接受指定实例名、实例 ID 0 和 High Precision Temperature 计数器（ID 3）。检查单项状态和 32 位数据宽度，不把填充字节计入读数。不按顺序猜测热区，也不选取最高温的区域。
- 计数器单位为 0.1 K，界面显示整数摄氏度。对传感器原始值应用防错范围 2332 至 3982，约为 −40 至 125 °C。这个范围只用于剔除明显无效的输入，不是硬件温度限值。
- [CPU 采样线程](../../apps/desktop/src/cpu.rs)复用原有的 RAPL 线程与等待机制。总览可见时立即读取温度，以后每 5 秒读取一次。功耗按设置每 1 或 2 秒读取。两种查询分别持有句柄，只执行本轮到期的查询。一次读取耗时会计入实际周期，固件刷新可能慢于查询。未增加后台定时器或常驻进程。
- 初始化失败立即停止对应查询。读取失败时清空旧值，连续三次无效则关闭该查询。另一项可独立继续，[逐线程负载](processors.md)也独立调度。三项均失效时线程阻塞等待。点击任一 CPU 指标的“重试”会重建三个采样源，功耗和负载重新积累一个采样区间。GPU 与 WHEA 不受此操作影响。
- 切页、进入演示、最小化或收进托盘会取消定时等待，在当前读取结束后释放两个查询。两种本机模式都遵循此规则。恢复时不复用旧采样结果。

## 验收

常规测试覆盖机型与 BIOS 匹配、单位、异常响应、独立失败、调度、重试和四列布局。以下专项检查仅适用于提供 TZ01 的 Windows 设备。

```powershell
cargo test --locked --release -p symply local_tz01 -- --ignored --nocapture
Get-Counter '\Thermal Zone Information(\_TZ.TZ01)\High Precision Temperature' -SampleInterval 1 -MaxSamples 13
```

1. 两个终端分别运行，先启动系统计数器。按测试输出的 Unix 毫秒时间戳，检查邻近 Windows 样本。前后值一致时，检查取整后的摄氏度是否等于系统原始值除以 10 再减去 273.15 后的四舍五入值。遇到更新边界时保留前后样本。此对照只能验证软件读取与换算。
2. 用 [RAPL 的测量方法](rapl.md) 对比接入前后的发布版。固定本机总览、1 Hz、关闭 GPU、相同缩放，每一状态预热 5 秒后测量至少 60 秒，三轮取中位数及范围。
3. 在实际窗口另测 0.5 Hz、GPU 开关、切页、最小化、托盘、二次启动和退出。观察共享的 rapl 线程，确认隐藏期间不再周期采样。再核对双主题和最窄布局。真实截图和测量只保存在本机。
