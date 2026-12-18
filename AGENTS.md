# Working on Symply

Follow [CONTRIBUTING.md](CONTRIBUTING.md) for branch names, review, style and checks. Apply the user's current scope. A request for analysis alone does not authorize edits.

## Start here

- Check `git status --short --branch`, the current branch, upstream and remotes. Preserve existing work and local evidence. Before a commit check `git var GIT_AUTHOR_IDENT` and `git var GIT_COMMITTER_IDENT` for the intended destination. Keep machine-specific paths and personal identities out of repository policy.
- The Windows app is the default workspace member `symply`. Start in `apps/desktop/src/main.rs` for startup, preferences and refresh. `desktop.rs` owns Win32 integration, `telemetry.rs` owns normalized records and coverage, `events.rs` handles presentation and export, `whea.rs` reads Windows logs on a worker, `sampling.rs` manages visible overview workers, `cpu.rs` schedules `rapl.rs` and `thermal.rs` on one thread via `perflib.rs`, `gpu.rs` manages the optional GPU sampler, `probe.rs` runs the on-demand child, `nvml.rs` isolates NVIDIA driver calls, and `simulation.rs` owns demo data.
- The three programs under `prototypes/` compare frameworks against `crates/sim`. Keep comparison inputs comparable. The production UI lives under `apps/desktop/ui/`.
- [Desktop behavior](docs/design/desktop.md) describes the preview. [Visual design](docs/design/visual.md) and [product plans](docs/design/product.md) also cover future work. Verify current behavior against source.

## Change boundaries

- Use `--demo` for screenshots and benchmarks with simulated data. Run the ignored `local_subscription` and `native_notification` tests only for authorized local log checks. Keep `local_gpu` and `local_probe` opt-in because it can wake a discrete GPU. See [GPU regression checks](docs/design/gpu.md). Run [local_rapl](docs/design/rapl.md) and [local_tz01](docs/design/thermal.md) only on a supported Windows machine. Never generate hardware faults. See [monitoring tests](docs/design/whea.md).
- Keep demo data explicitly labeled. Never use the developer's real events, crash dumps or identifiers as fixtures. Windows and hardware integrations require a scoped request. Do not infer bad cores from APIC IDs.
- Reuse Design and the shared controls in `system.slint`. Keep layout and native hit testing on the same geometry. Preserve the full-height square caption targets, centered glyphs, responsive header and system-managed outer corners.
- Keep the UI thread responsive. Avoid new polling while hidden. Explain the lifetime and ownership assumptions of unsafe code. Keep test-only dependencies in dev-dependencies.
- Use `.artifacts/` for local diagnostics. Do not stage generated binaries, private measurements or unrelated edits. Avoid destructive cleanup and local Git configuration changes.

## Finish

- Add a regression test with the fix. Run `pwsh -NoProfile -File scripts/check.ps1` from the root on Windows. For a focused iteration use `cargo test --locked --release -p symply`. Use the change-specific checklist in CONTRIBUTING.md before claiming full validation.
- Inspect the diff, including the lockfile and reference images. Explain what changed, what ran, what did not run and any remaining risks. Separate local results from hosted CI and manual tests.
- Follow the requested delivery scope for commits, pushes, PRs, merging and releases. Use explicit paths for staging and explicit remote and branch for pushing. Never publish a build or merge a PR merely because CI passed.
