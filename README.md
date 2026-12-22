# Symply

A lightweight Windows laptop control center and hardware diagnostics project in Rust.

The [desktop app](apps/desktop) uses Rust and Slint's software renderer. On Windows, the Chinese-language preview reads local WHEA hardware error events from the System log. It works offline and installs no drivers or services. The live overview shows firmware temperature and CPU package power on supported Windows systems and can read NVIDIA GPU temperature and power from the installed driver. An experimental fan speed reader is available on one verified firmware configuration. The live **调度** page supports one-off launches and optional exact-path CPU scheduling rules. On verified Hasee QNLYS Series SP161 firmware, **性能** can apply three OEM power modes. Each mode has a local fan plan with automatic, maximum and manual CPU/GPU curves. Saving a plan never applies it. The [temporary full-speed session](docs/design/fan.md) requires a separate confirmation. Manual curves remain previews.

| Light | Dark |
|---|---|
| [![Light overview](docs/screenshots/desktop/light-home.png)](docs/screenshots/desktop/light-home.png) | [![Dark overview](docs/screenshots/desktop/dark-home.png)](docs/screenshots/desktop/dark-home.png) |

[Interface guide and screenshots](docs/design/desktop.md) · [Visual specification](docs/design/visual.md) · [Product roadmap](docs/design/product.md)

## Run the desktop preview on Windows

Use a stable Rust MSVC toolchain and the Windows SDK. From the workspace root, run

```powershell
cargo run --release --locked -p symply
cargo test --release --locked -p symply
```

The executable is `target/release/symply.exe`. Optional switches select the initial appearance (`--light`, `--dark`, `--system`), page (`--stability`, `--performance`, `--scheduling`, `--settings`), or a frozen starting sample (`--paused`). The legacy `--tuning` opens scheduling for live sources and performance for the demo. Without overrides the app uses locally saved display preferences, initially system appearance and 1 Hz.

Choose a source under **设置 → 数据来源**. A command-line switch overrides the saved source for one launch.

| Source | Switch | While hidden or minimized |
|---|---|---|
| 本机 (default on Windows) | `--live` | Release the subscription. Reload the last seven days when restored. |
| 本机 + 后台 | `--watch` | Keep the WHEA event subscription and update the tray tooltip. |
| 模拟数据 | `--demo` | Stop the simulation timer. No Windows logs are read. |

The live overview reads ACPI thermal zone TZ01 every five seconds. **CPU 温度 (EC)** identifies the firmware reading on the matched Hasee QNLYS Series with BIOS SP161. Other systems show **热区 TZ01** if available. Firmware readings may lag behind the CPU's internal sensors. Leaving the overview or hiding the window suspends both CPU queries. [Temperature and compatibility](docs/design/thermal.md)

On the live overview, **CPU 封装功耗** shows the average power of CPU package 0 over the last sampling interval. The Windows Energy Meter must expose `RAPL_Package0_PKG`. Wait one interval for the first reading. If the counter is unavailable, the app shows a dash and offers a retry. Leaving the overview, minimizing or hiding the window stops CPU sampling in both live modes. [RAPL monitoring and tests](docs/design/rapl.md)

**核心负载** shows the busy time of each logical processor. Select a bar to see its Windows group, core index, sibling threads and, where available, Intel core type and x2APIC ID. A dash means no valid interval yet. The first version supports a single Windows processor group. The overview never applies scheduling changes. [CPU topology, sampling and tests](docs/design/processors.md)

GPU sampling is off on first use because it can wake a discrete GPU. Choose **总览 → 开启采样** to enable it and **停止采样** to turn it off. The preference is stored in `%LOCALAPPDATA%\Symply\gpu.txt`. Use `--gpu` or `--no-gpu` to override it on launch. Sampling runs only while the live overview is visible, even in WHEA watch mode. One additional windowless Symply process hosts the driver while sampling and exits when sampling stops. [NVIDIA monitoring and tests](docs/design/gpu.md)

**Experimental fan RPM is off on every launch.** On Hasee QNLYS Series with BIOS SP161, choose **总览 → 风扇转速 → 本次开启** for this session only. A status request can set the firmware's OMCC flag. Avoid concurrent fan utilities. The RPM reader sends no speed, curve or mode commands. Leaving the overview suspends sampling. **停止采样** stops requests without attempting to reset firmware state. [Safety limits and verification](docs/design/fan.md)

Local monitoring displays up to 512 recent WHEA records. Coverage gaps and access failures are shown explicitly. No event XML is saved. On **稳定性 → 核心分布**, Symply compares processor events 18 and 19 with verified x2APIC IDs. An asterisk marks a comparison across kernel starts or an unknown start boundary. The counts identify reporting processors and cannot establish a root cause. Export previews include the filtered core distribution, mapping basis, local timestamps, event IDs, record numbers and selected numeric diagnostics. Review before sharing. [Monitoring design and verification](docs/design/whea.md)

| Page | Try it |
|---|---|
| 总览 | Inspect logical CPU load and topology, compare WHEA counts over 24 hours and seven days, or explore simulated charts in demo mode. |
| 稳定性 | Filter by time, source and severity. Select a physical core to inspect its newest matching event or preview a report. |
| 性能 | Open [性能模式](docs/design/performance-mode.md) to read a snapshot and explicitly confirm 节能, 平衡 or 高性能 on supported AC power. This changes the active Windows power plan and firmware mode. Closing the app does not undo it. **风扇控制 → 最高 → 本次最高 → 确认全速** requests full speed on both fans for the current AC profile. Choose **恢复自动** to hand back control. Avoid other controllers. A crash or firmware failure can prevent recovery. |
| 调度 | For a one-off launch, choose one physical core, select a trusted EXE or use Command Prompt, then press **规避并启动**. Demo mode previews an example exclusion without launching a process. |
| 设置 | Choose the appearance, close behavior and refresh rate. Changes persist across launches. |

In **调度 → 应用规则**, add a trusted executable to watch for new instances while Symply is running. The first entry enables monitoring. This experiment targets logical CPUs 4 and 5 only when verified as one physical core with stable APIC IDs. One-second snapshots may miss short-lived tasks. Pause to stop detection and attempt restoration. Rules persist locally. WHEA counts are system-wide.

[Manual process scheduling](docs/design/scheduling.md) is opt-in and session-only. Launch with `--live --scheduling`. **刷新状态** checks the retained process handle. **恢复主进程** restores that process alone. Existing descendants may keep their masks after restore or exit. No system-wide exclusion, boost change or crash prevention is implied.

On Windows, drag the empty area of the integrated header to move the window. By default, Close hides Symply in the notification area. Click the tray icon or launch Symply again to restore the same window. Right-click the icon and choose **退出 Symply** to quit. Set **设置 → 关闭窗口 → 退出应用** to exit on close, or pass `--exit-on-close` for a single run. The preview stops its simulation timer while minimized or hidden. Manual pause survives a restore. Command-line display overrides apply to the first instance only.

The app stores the selected source in `%LOCALAPPDATA%\Symply\source.txt` and writes display preferences to `%LOCALAPPDATA%\Symply\display.txt` on changes. Explicit exports create text files in `%LOCALAPPDATA%\Symply\reports`. Profiles only live until exit. To measure the offline demo, use `pwsh -File benchmarks/measure.ps1 -Framework desktop -Rounds 1 -Seconds 20 -OutDir .artifacts/desktop1` with a fresh output directory.

## Contributing

Read the [development and review guide](CONTRIBUTING.md) for branch names, coding conventions, regression tests and the merge checklist. [AGENTS.md](AGENTS.md) covers the repository layout and instructions for coding agents.

Run the [workspace checks](scripts/check.ps1) in PowerShell 7.2 or later with the Rust `rustfmt` and `clippy` components installed.

```powershell
pwsh -NoProfile -File scripts/check.ps1 -Branch (git branch --show-current)
```

The checks cover repository files, formatting, Clippy, tests across all workspace members and a release build of the desktop app. The [Windows workflow](.github/workflows/windows.yml) runs the same script on pull requests targeting `main` and on pushes to `main`. Window management and tray behavior also need a Windows desktop session for manual verification.

## Original framework studies

These matching prototypes remain available for comparisons. Their layout and controls differ from the desktop preview.

**Compare the same frame** at 150% Windows scaling · [egui](docs/screenshots/egui.png) · [Iced](docs/screenshots/iced.png) · [Slint](docs/screenshots/slint.png)

Use a recent stable Rust MSVC toolchain with the Windows SDK. Each program runs in a separate process and has one 1000 × 676 logical-pixel window.

```powershell
cargo build --locked --release --workspace
cargo test --locked --release -p symply-sim
.\target\release\symply-egui.exe
.\target\release\symply-iced.exe
.\target\release\symply-slint.exe
```

Append `--paused` to open at the same initial sample. Otherwise the mock values advance once per second. The three windows use Chinese labels and system fonts.

| Control | Effect inside the demo |
| --- | --- |
| 静音 / 均衡 / 性能 | Choose a quiet, balanced, or performance simulation and load its curve |
| 暂停 / 继续 | Freeze or resume the simulated clock |
| 风扇曲线 | Drag any of the five nodes vertically. The resulting curve stays monotonic. |
| 重置 | Restore the selected preset's fan curve |
| 核心负载 | Click a bar to mark a simulated logical processor. Click again to clear it. |

## How the comparison works

[The simulator](crates/sim/src) owns the deterministic workload, layout and hit testing. Each frontend renders the same geometry with its own graphics and text APIs. This compares custom dashboards, not each toolkit's default control library.

| Frontend | Rendering path |
| --- | --- |
| [egui](prototypes/egui) | eframe + Glow (OpenGL) |
| [Iced](prototypes/iced) | Canvas + tiny-skia (software) |
| [Slint](prototypes/slint) | Winit + Slint software renderer |

### Reproduce the measurements

Run in PowerShell 7 on a quiet Windows desktop with the pointer outside the demo windows. The script launches and closes only the demos it starts. Each run needs a new output directory.

```powershell
pwsh -File benchmarks/measure.ps1 -Rounds 3 -Seconds 20 -Capture -OutDir .artifacts/run1
```

The script rotates the launch order, uses a three-second warm-up, and samples each visible process once a second. It records process private bytes (committed memory), working set (resident pages, including shared pages), and processor time. Window detection measures the wait for a titled window, not first paint. GPU usage, power, tray residency and long-term stability are outside this comparison. The backends differ, so the results apply to these builds, not to all applications using the frameworks.

## License

Symply's original source is [MIT](LICENSE). Dependencies retain their own licenses. The Slint desktop demo uses the [Slint Royalty-free license](https://github.com/slint-ui/slint/blob/v1.19.1/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md). Keep the required attribution if distributing it.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/v1.19.1/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev/)
