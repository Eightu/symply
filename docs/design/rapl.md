# Windows RAPL 封装功耗

## 使用范围

Windows 的“本机”和“本机 + 后台”总览自动显示第 0 个 CPU 封装在最近一个采样区间的平均功耗，单位 W，保留一位小数。该值不能代表整机、单个核心或独显的功耗。GPU 开关只控制 NVIDIA 读数。[固件温度](thermal.md)与功耗独立查询，[实验性风扇转速](fan.md)需单独开启。

首次进入总览或恢复后先显示“采集中”。需要两个有效计量点才能计算功耗。设置中的“功耗与 GPU 采样频率”支持每 1 秒或 2 秒读取一次。切页、最小化、进入托盘或切到模拟数据都会停止采样，后台监听选项只影响 WHEA。应用不保存功耗历史。

## 计量与资源

- [采集实现](../../apps/desktop/src/rapl.rs) 通过 Windows [PerfLib 查询](https://learn.microsoft.com/en-us/windows/win32/api/perflib/nf-perflib-perfquerycounterdata)读取 Energy Meter。使用已有 windows-sys 的 Performance 绑定，无需安装驱动、启动服务或以管理员权限运行。应用不访问 MSR、EC，也不启动命令行工具。
- 当前只支持已验证的 Energy Meter 计数器集布局。要求实例名称为 `RAPL_Package0_PKG` 且实例 ID 为 0。按 [计数器标识](https://learn.microsoft.com/en-us/windows/win32/api/perflib/ns-perflib-perf_counter_identifier) 注册 Time（1，毫秒）和 Energy（2，皮瓦时），核对返回顺序、单值类型、长度和状态。不使用 PP0、PP1、DRAM 或合计值补位。
- 两次采样先做整数差分，再计算 `平均功耗 (W) = ΔEnergy (pWh) × 0.0000036 ÷ ΔTime (ms)`。使用计量时间，避免用标称刷新间隔引入误差。计数回退、零增量和无效响应都会清空显示。查询失败时丢弃旧基线，避免跨越数据缺口。
- [CPU 调度](../../apps/desktop/src/cpu.rs)与热区共享一个按需启动的线程，每个活跃会话复用一个查询。取消时唤醒等待，当前调用结束后关闭查询。空闲线程阻塞在消息接收上，无定时轮询。恢复时重新建基线，忽略旧会话迟到的结果。
- 建立查询失败，或连续三次无法取得有效差分（建立基线不计入），显示“不可用”并停止自动采样。可点击“重试”或重新进入本机总览，两种操作都会重建 CPU 功耗、热区和[逐线程负载](processors.md)查询。机器没有该计数器或布局不匹配时，WHEA 和 GPU 仍可独立使用。

## 本地验收

常规测试使用合成数据。以下命令仅用于具备相应计数器的 Windows 机器。

```powershell
cargo test --locked --release -p symply local_rapl -- --ignored --nocapture
Get-Counter '\Energy Meter(RAPL_Package0_PKG)\*' -SampleInterval 1 -MaxSamples 11
```

1. 同一组 Get-Counter 样本中，用 Energy 和 Time 的 RawValue 差分计算 W，与当前 Power 的 CookedValue 除以 1000 对照。不同进程的读取时刻可能不同。这项检查验证单位和区间算法，不能校准硬件。
2. 从关闭 GPU 的本机总览启动，核对读数和首个区间。切换 GPU、切页、最小化、收进托盘并二次启动恢复，确认恢复后重新计量。分别检查 1 Hz 和 0.5 Hz，另查“本机 + 后台”隐藏时只保留 WHEA 订阅。
3. 用相同的发布构建选项、显示缩放和 1 Hz 偏好对比改动前后的程序。关闭其他 Symply 实例，在两次运行间更换 EXE 和输出文件名。

```powershell
pwsh -File benchmarks/monitor.ps1 -Exe target/release/symply.exe -Mode live -Overview -Rounds 3 -Seconds 60 -OutFile .artifacts/rapl-live.csv
```

每轮先测总览再隐藏同一窗口，各预热 5 秒后测量。核对没有 GPU 子进程，报告各状态下进程私有内存、按逻辑处理器总数归一的 CPU 占用、范围和可执行文件大小。原始数据、真实界面截图及设备信息只留在本机。
