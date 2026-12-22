# NVIDIA GPU 只读采样

## 使用与边界

Windows 的“本机”和“本机 + 后台”模式在总览显示 GPU 温度与功耗。首次默认关闭，点击“开启采样”后在总览可见时读取。点击“停止采样”可关闭。选择写入 `%LOCALAPPDATA%\Symply\gpu.txt`，不保存读数。命令行 `--gpu` 和 `--no-gpu` 仅覆盖新实例的启动选择。读取驱动可能唤醒独立显卡，使用电池时可保持关闭。停止读取不保证显卡马上进入低功耗状态。

目前只读取驱动枚举的第 0 个 NVIDIA 设备。设备索引可能随重启变化。NVML 路径未实现多卡选择、核显、GPU 热点、风扇或硬件写入。支持的机型可独立开启[实验性风扇转速](fan.md)。模拟模式始终使用合成数据。

以下参考图由 Slint 离屏渲染，使用合成数据，不含本机事件。

| 浅色 | 深色 |
|---|---|
| [![浅色总览](../screenshots/desktop/light-gpu.png)](../screenshots/desktop/light-gpu.png) | [![深色总览](../screenshots/desktop/dark-gpu.png)](../screenshots/desktop/dark-gpu.png) |

## 数据与资源

- [NVML 适配器](../../apps/desktop/src/nvml.rs) 仅从 Windows 系统目录加载驱动提供的 nvml.dll。没有打包 NVIDIA 文件，不依赖 CUDA Toolkit，不执行 nvidia-smi。缺少库、接口或设备时显示错误并停止自动尝试，可手动重试。单个传感器失败时显示“—”，另一项继续更新。
- 使用 [NVML 设备查询](https://docs.nvidia.com/deploy/nvml-api/620/api/group__nvmlDeviceQueries.html) 的 nvmlDeviceGetTemperatureV 读取 GPU 核心温度，兼容旧版 nvmlDeviceGetTemperature。nvmlDeviceGetPowerUsage 返回 GPU 及相关电路的毫瓦值，除以 1000，显示一位小数。按 NVIDIA 文档，Ampere（GA100 除外）及更新架构返回约一秒平均值。此数值不代表整机功耗。
- [采集子进程](../../apps/desktop/src/probe.rs) 由同一个 EXE 以无窗口方式启动，只通过父进程创建的匿名管道接收单字节读取请求，返回受限长度的读数或错误。第一次请求才初始化驱动。采样期间复用该进程，停止采样时关闭管道并退出。这样即使驱动库在关闭会话后继续留驻，也可随子进程释放。主窗口仍是单实例，NVML 不进入 UI 进程。
- [采样线程](../../apps/desktop/src/sampling.rs) 在首次需要时启动。每次读取后等待 1 或 2 秒，取决于设置中的采样频率。切换页面、进入演示、最小化或收进托盘时取消等待，结束当前调用后[关闭 NVML 会话](https://docs.nvidia.com/deploy/nvml-api/620/api/group__nvmlInitializationAndCleanup.html)并释放库引用。待命线程阻塞于通道，不做定时轮询。被其他窗口遮挡的总览仍视为可见。
- 由主进程工作线程串行管理采集子进程。单次等待响应上限 5 秒，正在进行的调用可能延迟释放。正常关闭时子进程读到管道结束后自行释放驱动，350 ms 仍未退出时父进程尝试终止该子进程。恢复或重新开启时新建会话，旧代次的结果不得回填。隐藏窗口时不更新绑定到界面的读数。关闭进程时最多等待 500 ms 让采样线程退出。[WHEA](whea.md) 保持原有策略。

## 回归

常规测试使用合成读数，检查授权开关、页面与后台组合、缺失读数、初始化中取消、暂停、重连、错误重试和布局。以下为本机可选验证，可能唤醒独显。

```powershell
cargo test --locked --release -p symply local_gpu -- --ignored --nocapture
cargo test --locked --release -p symply local_probe -- --ignored
nvidia-smi --query-gpu=temperature.gpu,power.draw --format=csv
```

两次调用的采样时刻不同。先核对设备、单位和读数范围，不要求不同时间的功耗完全相等。再用独立的本地偏好目录检查首次关闭、开启、切页、最小化恢复、托盘、重新启动及停止。确认模拟模式和 WHEA 后台订阅都不会启动 GPU 轮询。

将对照版和新版 Release 可执行文件分别复制到本地，确保没有已启动的实例。对比同一桌面、页面与频率，各轮预热 5 秒后测 60 秒。命令使用不同的新结果路径。

```powershell
pwsh -File benchmarks/monitor.ps1 -Exe .artifacts/baseline.exe -Mode live -Overview -OutFile .artifacts/old.csv
pwsh -File benchmarks/monitor.ps1 -Exe target/release/symply.exe -Mode live -Overview -Gpu -OutFile .artifacts/new.csv
```

[测量脚本](../../benchmarks/monitor.ps1) 统计主程序和采集子进程的合计 CPU 时间、私有内存和句柄数，同时记录每轮结束时的采集进程数和该进程是否加载 NVML。模块快照只作辅助证据，其他组件也可能加载驱动。检查总览采样中、停止后和托盘状态。另测 `-Mode watch` 确认两种监控互不影响。进程 CPU 和私有内存不含系统服务、硬件能耗及电池续航。
