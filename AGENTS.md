# CorePilot — working rules (Pure Rust GPUI Kit + Endfield Spatial Terminal)

Pure native Rust + **GPUI Kit (`gpui-kit 0.10.0` / `gpui-fast`)** system utility & gaming command center styled in *Arknights: Endfield*'s 3D spatial holographic design language: multi-CCD core assignment, task manager, live telemetry + 5 Hz game perf recorder, native Direct2D desktop OSD + injected DX9/11/12/GL overlay DLL + native Win32 taskbar plate, fan curves + closed-loop autotune, NVML/NVAPI GPU OC, AMD SMU tuning, MFT realtime disk space analyzer. Runs elevated, 24/7, on Windows 11.

## Iron rules

1. **Zero UI cost when closed to tray (`关闭时无占用`).** Closing the main GPUI window destroys the `Window` (`QuitMode::Explicit` + `on_window_should_close` returning `true` → `0.0%` GPU, `0.0%` UI CPU, `0` DXGI swap chains, `0` UI timers/subscriptions). `CoreRuntime` stays resident with tray + global hotkeys + all 13 background services; reopening from tray/hotkey creates a fresh GPUI window cleanly.
2. **Never block the GPUI foreground thread.** Read lock-free `Arc<Snapshot>` from `sampler.rs` only, gated by `AtomicU64` generation counters (`metrics_generation`, `sensors_generation`, `proc_generation`). Push all Win32, PDH, NVML, NVAPI, SMU, SCM, MFT, registry, file-dialog, network, and disk IO onto `CoreRuntime::spawn_bg` / `cx.background_executor()`.
3. **0 FPS idle spin (event-driven 120–240 Hz active).** Never schedule infinite animations or unconditional `request_animation_frame()` loops when idle. Use finite `corepilot_theme::{ef_spring, ef_transition}` and settle to 0 redraws when static. The single exception is the hub's production line (`design-system/pages/52-hub-line.md`): it runs only while the hub is in the active window at the display's rate, and redraws only the lens view (the hub around it is a cached view).
4. **Store IO goes through `corepilot_core::persist` & `store.rs` only** (atomic `.tmp` + `fsync` + rename, `.bak` auto-restore, quarantine). Maintain 100% backwards compatibility with `%APPDATA%\com.corepilot.app\corepilot.store.json` (zustand string envelopes + `{"$bigint":"<dec>"}` affinity masks + `perf-sessions/<uuid>.json`).
5. **No per-PID "is a game" decisions from GLOBAL signals.** Detection lives in `fps.rs::foreground_info_now` (library path check + >=20 fps + window-covers-monitor); junk sessions are filtered at finalize in `perf_recorder.rs::should_keep`.
6. **Honest hardware readings & zero dead code.** Unavailable sensors render `—`, never fabricated numbers. Virtualize all large tables (`v_virtual_list` / `DataTable`), decimate 36k-sample perf charts via `decimate_min_max`, prune `<2×2px` MFT treemap blocks. Obey `.agents/skills/corepilot-performance/SKILL.md` and `.agents/rules/performance.md`.
7. **Chinese-first UI**: user-visible strings use `corepilot_theme::tf(lang, zh, en)`.
8. **Clean up disk space when done (iron rule, 2026-12-03, all agents).** Before reporting a task finished, clean up temporary disk bloat created by your work: remove any temporary `git worktree` you created (`git worktree remove` + `git worktree prune`), delete per-task `CARGO_TARGET_DIR`s or obsolete `target/debug` scratch builds, throwaway `.tmp/*` captures/renders, and downloaded archives/installers once processed — while never touching active running `corepilot` binaries (`release/`), `.tmp/` items still referenced or written by other sessions, backups, or uncommitted work.

## Build / verify

- Full elevated release bundle (`release/CorePilot/{corepilot.exe, corepilot_overlay.dll, sensord.exe}`):
  `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1`
- Fast check / test / clippy (set `CARGO_TARGET_DIR=$env:TEMP\cp-ui-target` if Windows Controlled Folder Access blocks build scripts under `Documents`):
  - `cargo check --workspace --exclude corepilot-overlay`
  - `cargo test -p corepilot-core -p corepilot-theme -p corepilot-osd-ipc --lib`
  - `cargo clippy --workspace --exclude corepilot-overlay --no-deps -- -D warnings`
- Smoothness is read from the log, not judged by eye: `shell/frame_probe.rs` writes a `frames:` line to `%APPDATA%\com.corepilot.app\logs\corepilot.warn.log` for every 2 s in which an animation of the ACTIVE window dropped frames (frame gap, draw cost, tick-to-draw lag, and how many compositor ticks themselves came a refresh late), and a `late frames:` line naming the UI-thread work behind a late frame. A page is not the cause while its draw stays far under one refresh.
- The autostart task runs at the Task Scheduler's default priority (below-normal CPU, low I/O, low memory priority); `win_util::restore_normal_priority` undoes that first thing in `main`. Keep it first.
- Isolated side-by-side preview (runs cleanly alongside an already-running tray CorePilot):
  `corepilot.exe --preview [--chamber orbital|hardware|nexus|storage|protocols|settings] [--unit cpu|gpu|fans|smu] [--theme dark|light]`

## Workspace map

- `crates/corepilot-core/` — Pure Rust hardware/OS backend & headless 24/7 `CoreRuntime` daemon (`sampler`, `telemetry`, `sensors`, `fps`, `perf_recorder`, `desktop_osd`, `taskbar_mon`, `overlay_inject`, `fan`, `fan_autotune`, `gpu`, `gpu_guard`, `smu`, `disk_scan`, `disk_scan_mft`, `optimize`, `tweaks`, `netfix`, `winsvc`, `persist`, `store`, `runtime`, `updater`, `ui_visibility`).
- `crates/corepilot-osd-ipc/` — Lock-free seqlock shared memory contract with the injected overlay DLL.
- `crates/corepilot-overlay/` — Injectable DX9/11/12/OpenGL in-game ImGui overlay DLL (excluded from default workspace members for fast inner-loop builds).
- `crates/corepilot-theme/` — *Arknights: Endfield* dual-polarity spatial design system (`TALOS-II // OBSIDIAN` & `DIJIANG // ALABASTER`), bundled `HarmonyOS Sans` fonts, finite `CubicBezier`/spring motion, `Camera3D` + 3D cyclorama/volumetric box painters, and bespoke Endfield GPUI primitives.
- `crates/corepilot-ui/` — GPUI Kit application (`main.rs`, `shell/{root_shell, orbital_hub}.rs`, `views/{hardware_bay, hw_*, control_nexus, nexus_*, storage_topo, protocols_overlay, proto_*, updater_modal}.rs`).
- `vendor/gpui-fast-windows/` — `gpui-fast-windows 0.1.17` (Apache-2.0), wired in by `[patch.crates-io]`, with four changes to how a frame gets from the compositor's tick to the screen. Each is marked `CorePilot:` in the source; keep the diff to them.
  - `src/platform.rs`, `begin_vsync_thread`: the frame clock (`PACED_REFRESHES`) keeps waiting on the compositor for a few refreshes after the last requested frame. Upstream waits only on request, and `DwmFlush` serves a wait that starts more than ~2.5 ms after its last tick one refresh late (measured at 165 Hz with `.tmp/tools/dwm_cadence.ps1`), so every frame the UI thread reached that late was skipped.
  - `src/vsync.rs`, `wait_for_vsync`: one compositor wait that returns in under 1 ms is a tick (it began just before one). Upstream took it for a sleeping display and slept a whole interval on top; only a run of three early returns falls back to sleeping now.
  - `src/platform.rs`, `run`: a pending `WM_PAINT` is dispatched right after the message in hand. Windows hands it out only when the queue is empty, so pointer moves and posted tasks kept a frame waiting past its refresh (the `tick to draw` figure of the frame log).
  - `src/platform.rs`, `run_foreground_task`: the budget for queued tasks is 3 ms, not 10.
- `sensord/` & `binaries/` — Clean-room C# `.NET 8` PawnIO/SMU sensor sidecar (**no GPL code in tree**).
- `icons/` — App & native tray icons.
