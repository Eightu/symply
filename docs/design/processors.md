# 处理器拓扑与实时负载

本机总览在 Windows 上显示每个逻辑处理器在上一采样区间的忙碌时间占比。点击柱子查看所属处理器组、Windows 核心索引、同核线程以及可验证的核类型和 x2APIC ID。首次打开、恢复窗口或更换采样源后需要一个完整区间。短横线表示缺失，0% 表示有有效读数。

## 识别边界

- [拓扑模块](../../apps/desktop/src/topology.rs)用 Windows 的 [CPU Sets](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-system_cpu_set_information) 查询组内逻辑编号、CoreIndex 和效率等级，用 [RelationProcessorCore](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getlogicalprocessorinformationex) 交叉核对同核掩码。CoreIndex 可跳号。当前支持单处理器组、逻辑编号从 0 连续排列的系统。多组、重复、缺失或掩码不一致时仅该区域提示不可用。
- Intel x64 上，进入采样会话时创建一次短生命周期的识别线程。它仅在自身原有亲和性内逐个绑定逻辑处理器，检查执行位置并恢复先前亲和性。失败时退出该线程，保留已核实的 Windows 拓扑。不会修改 UI 线程、采样线程或其他进程的亲和性，不屏蔽任何核心。
- 优先使用 CPUID 叶 0x1F，缺失时尝试 0x0B。硬件 ID 重复时不展示映射。使用 [Intel 核类型](https://www.intel.com/content/www/us/en/developer/articles/guide/12th-gen-intel-core-processor-gamedev-guide.html) 0x1A 判定 P/E，未知类型或同核结果不一致时不猜测。其他平台可显示 Windows 已验证的信息。
- Windows 逻辑编号、物理核索引、x2APIC ID 含义不同。映射只代表当前检测结果。[稳定性页](whea.md)可按相同的识别规则对照 WHEA 记录。历史记录仅能与当前拓扑比对，不能从中推断故障核心。

## 采样与失败处理

[负载模块](../../apps/desktop/src/load.rs)从已加载的 ntdll 动态解析 [NtQuerySystemInformation](https://learn.microsoft.com/en-us/windows/win32/api/winternl/nf-winternl-ntquerysysteminformation)，调用 SystemProcessorPerformanceInformation。Windows 版本兼容性需要持续验证。检查返回状态、字节数和活动处理器数量。按相邻两次累计值的差分计算，结果四舍五入至整数。

```text
总时间 = ΔKernelTime + ΔUserTime
负载百分比 = 100 × (总时间 − ΔIdleTime) / 总时间
```

该口径未按频率加权。分母为零、计数倒退、溢出或空闲时间超出总时间时，仅清空该线程的值。主路径无法初始化、查询失败或连续三次全组无效，则尝试使用一个本地 PDH 查询和每个逻辑编号的英文计数器 `\Processor(i)\% Processor Time`。首帧重新建立基线，单项读取失败不影响其他线程。备用路径失败则停止该项，等待手动重试或重新进入总览。

[CPU 采样线程](../../apps/desktop/src/cpu.rs)统一调度温度、功耗和负载。负载与功耗按设置每 1 或 2 秒更新，温度每 5 秒更新。某一项不可用时其他项继续工作。重试会重建三项。两种本机模式都只在总览可见时采样，切页、最小化或收进托盘后停止轮询。已在执行的调用可完成，过期结果不送入当前界面。隐藏时不改写显示文字，重新显示时清空旧状态再采样。

## 回归

- 常规测试不访问硬件，覆盖拓扑交叉验证、非连续 ID、重复 ID、空闲与满载、计数异常、独立调度、错误清理及不同线程数量的宽窄窗口点击。合成界面参考图见[桌面排版](desktop.md)。
- 经授权在支持 Windows 采样的主机上单独执行 `cargo test --locked --release -p symply --bin symply local_processors -- --ignored --nocapture`，核对实际拓扑、首帧和连续读取。该专项要求原生查询及 PDH 均可用。仅在本机保存输出。
- 按[功耗基准](rapl.md)固定窗口状态、DPI、采样频率和数据源。关闭 GPU 与实验性风扇，记录进程 CPU 时间、私有内存、句柄和可执行文件大小。检查隐藏和最小化期间 rapl 工作线程的周期增量。分别核实首次进入、退出后重开、恢复、切页和待机唤醒。窗口状态意外改变的区间不计入对比。
