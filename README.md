# Symply

A lightweight Windows laptop control center and hardware diagnostics project in Rust.

Symply starts with three desktop prototypes built on **egui**, **Iced**, and **Slint**. They share a simulated workload, layout, and controls so we can compare appearance and resource use before choosing a GUI framework.

This stage uses mock data only. No sensor access, firmware commands, driver installation, or changes to power and processor settings.

![Symply mock dashboard in Iced](docs/screenshots/iced.png)

**Compare the same frame** at 150% Windows scaling · [egui](docs/screenshots/egui.png) · [Iced](docs/screenshots/iced.png) · [Slint](docs/screenshots/slint.png)

## Run on Windows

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
