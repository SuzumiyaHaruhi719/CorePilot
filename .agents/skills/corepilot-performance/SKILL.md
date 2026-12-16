---
name: corepilot-performance
description: Use when writing, changing, profiling, or reviewing any CorePilot code — the GPUI Kit Endfield UI (`corepilot-ui`, custom Canvas/Elements, animations, virtualized tables/lists, charts, treemaps), the native Win32/D2D overlays (`taskbar_mon`, desktop HUD/OSD), the injected overlay DLL (`corepilot-overlay` + `corepilot-osd-ipc`), or the 24/7 resident backend daemons (`sampler`, `telemetry`, `fps` ETW, `perf_recorder`, `fan`, `smu`/`sensord`, `disk_scan_mft`, `affinity`, `gpu`, `persist`) — and whenever optimizing frame rate, CPU core/CCD impact, GPU usage, RAM footprint, background throttling, or auditing dead code / AI slop.
---

# Performance & Engineering Discipline for CorePilot

> Extracted and adapted from `dcs-acmi-bridge` performance discipline (`mod-performance` / `performance.md`) for CorePilot's 24/7 elevated Windows 11 native Rust + GPUI Kit architecture.

Project: **CorePilot** — 24/7 elevated Windows 11 system control & gaming telemetry utility built on **pure native Rust + GPUI Kit (`gpui-kit` / `gpui-fast`)**, backed by single-owner hardware sampling (`sampler.rs`), ETW Present FPS (`fps.rs`), in-game injected DLL OSD (`corepilot-overlay` + SHM `corepilot-osd-ipc`), native Win32/D2D taskbar plate (`taskbar_mon.rs`), motherboard fan engine (`fan.rs`), AMD SMU/PawnIO (`smu.rs` / `sensord`), NVML/NVAPI GPU tuning (`gpu.rs` / `nvapi_oc.rs`), MFT disk scanner (`disk_scan_mft.rs`), and crash-safe persistence (`persist.rs`).

**Target Rates & Budgets**:
- **GPUI UI Active (Window Visible & Animating)**: **120–240 FPS** native monitor refresh (`4.16 ms` at 240 Hz, `6.94 ms` at 144 Hz, `8.33 ms` at 120 Hz). UI thread CPU **≤ 0.8 ms typical, ≤ 2.0 ms hard ceiling** per frame; GPU frame **≤ 1.5 ms**; zero frame drops on transitions, orbital morphs, scrolling 700-row process tables, dragging fan curves, or zooming MFT disk treemaps.
- **GPUI UI Idle (Window Visible, No Animation / Static Telemetry)**: **Event-driven redraws ONLY** — 0 FPS render spin when nothing changes! Redraw only on dirty telemetry generation counter (`1 Hz`–`2 Hz` on standard views, `5 Hz` only on live oscilloscope/core graphs when visible) or user pointer/keyboard input. **0% continuous GPU spin.**
- **Window Closed to Tray (`关闭时无占用`)**: **LITERALLY ZERO UI CPU & ZERO UI GPU** — destroy the GPUI `Window` (freeing its DXGI swap chain, D3D/Blade surfaces, element trees, icon textures, and UI subscriptions/timers!). Zero WebView2 processes. Background services only!
- **Resident Daemon Background (Closed to Tray / While Gaming)**:
  - **Idle Desktop (no game running, tray only)**: **< 0.08% total CPU** (`< 0.02` core), **0.0% GPU**, **`sensord` idle cadence**, zero PDH/process/disk sweeps!
  - **Gaming Active (game in foreground, OSD + Perf Recorder + Affinity Enforcer active)**: **< 0.35% total CPU** (`< 0.1` core), **0.0% extra GPU** (in-game overlay draws inside game Present via `corepilot-overlay.dll` reading lock-free SHM; zero competing DWM overlay swap chains; never elevate GPU scheduling priority!).
  - **Memory**: Lean working set (`< 45 MB` tray daemon, `< 90 MB` with full GPUI window open — a 4x–6x reduction vs WebView2!).

---

## Why This Matters

CorePilot runs 24/7 alongside latency-sensitive games (DCS World, competitive shooters, 144–240 Hz displays, X3D multi-CCD CPUs). Every millisecond stolen from a game's frame, every unnecessary kernel call (`CreateToolhelp32Snapshot`, `\GPU Engine(*)` PDH collect, `NVML` query, `sensord` poll), and every competing GPU swap chain shows up directly in 1% lows and frame-time spikes.

Users judge by the **worst frame** and by **background overhead while closed**, never the average. A flashy animation that spikes frametimes to 25 ms, or an idle window that burns 5% GPU spinning an infinite shader/pulse, is a bug. **Treat performance as part of correctness.**

---

## Before Writing Any Code

Do this 6-point analysis first and note it briefly before implementing any runtime path (skip only for docs/renames/comments):

1. **Frequency**: Which thread runs it and how often?
   - Per GPUI frame (`120–240 Hz` ONLY during active animations/drag/scroll — NEVER when idle!)
   - Per telemetry tick (`1 Hz`–`2 Hz` standard UI, `5 Hz` live recorder/charts when visible, `0 Hz` when closed/hidden)
   - Per input event (pointer move/hover/click, key press, sort/filter)
   - Per background daemon tick (sampler, fan loop `0.5 Hz`, ETW event callback, affinity enforcer)
   - Once at startup / lazily on first tab visit
2. **Scale (Worst-Case N)**: Never size for an empty test box. Size for:
   - **700+ OS processes** in Task Manager & Affinity Enforcer
   - **32+ logical CPU threads across 2+ CCDs** (e.g., 9950X3D)
   - **500,000+ files / 50,000+ folders** in MFT Disk Space Analyzer
   - **36,000+ samples** (2-hour 5 Hz game session) in Perf History / Report charts
   - **16+ fan / sensor channels** and **100+ Windows services / startup entries**
3. **Cost**: `frequency × per-call cost × N`. Verify worst-case cost fits the budgets below.
4. **Avoidance**: The fastest code is code that does not run. Skip hidden tabs, skip unchanged telemetry values via generation counters, virtualize large lists/tables, decimate/LTTB-downsample long charts to viewport pixel width (`<= 2 × width_px` points!).
5. **Trigger**: Prefer events, generation counters (`AtomicU64`), dirty flags, and `cx.observe` / channel wakeups over blind polling timers.
6. **Three States**: Explicitly list what executes when **Disabled**, **Closed/Idle**, and **Active**.

---

## Budgets

| Code Path | Budget |
|---|---|
| **GPUI `render` / `prepaint` / `paint` (during 144–240 Hz animation/scroll)** | **≤ 0.8 ms CPU typical, ≤ 2.0 ms hard ceiling**; zero blocking locks, zero disk/Win32/NVML calls, zero allocations for static geometry |
| **GPUI Canvas custom drawings (Orbital rings, charts, fan curve, MFT treemap)** | **≤ 0.4 ms CPU**; cap polyline points to viewport width (LTTB / min-max bucket decimation), skip off-screen primitives, snap coordinates |
| **GPUI Idle (visible window, no motion/input)** | **0 redraws/sec** except dirty telemetry generation ticks (`1–2 Hz`); **0 continuous idle animations / 0 GPU spin** |
| **Window Closed to Tray** | **0.0 ms UI CPU, 0.0% UI GPU, 0 UI timers, 0 swap chains** (GPUI `Window` destroyed cleanly; only headless Rust daemons + native Win32 tray + hotkey survive) |
| **User-triggered actions (open HUD from tray, switch module, sort 700 procs, click apply)** | **< 4 ms UI thread** (heavy Win32/SMU/NVAPI/disk/registry calls MUST run on background executor / blocking thread!) |
| **Single-owner Sampler (`sampler.rs`) & Telemetry (`telemetry.rs`)** | Read-only lock-free `Arc<Snapshot>` handoff (`< 50 ns` UI read); pause/backoff heavy probes (process list, GPU engines, `sensord`) when UI is closed and no consumer needs them |
| **In-game Overlay (`corepilot-overlay.dll`) & Taskbar Plate (`taskbar_mon.rs`)** | `<= 0.1 ms` per Present / cached GDI/D2D objects only, rebuild rows only on SHM generation change, **zero** per-frame heap allocs |
| **Disabled feature (OSD off, Fan manual off, Taskbar monitor off, Recorder off)** | **Literally ZERO** (no timers, no hooks, no threads woken, no buffers allocated) |

Any main/UI-thread stall over **8 ms** (or blocking hardware/disk/registry IO on the GPUI main thread) is a bug.

---

## Every Feature Has Three States

### 1. Disabled: Cost MUST Be Zero
- Gate where registered, NOT inside a hot callback.
- Disabling Taskbar Monitor, Game OSD, Perf Recorder, Affinity Enforcer, Fan Engine auto-mode, or any animation FX MUST stop its timers/subscriptions/threads and release buffers immediately.
- Cache settings in plain Rust fields / `Atomic*` updated on write; never read `corepilot.store.json` or parse JSON in any hot loop.

### 2. Closed-to-Tray & Idle (`后台策略`): Near-Zero Daemon, Literally Zero UI
- **Closed to Tray**:
  - **Destroy the GPUI `Window`** rather than hiding a live rendering surface! Re-opening from tray/hotkey constructs the window fresh from retained lightweight Rust `AppCore` state (`< 60 ms` instant summon, 0% GPU while closed!).
  - Cancel ALL UI subscriptions, animation tasks, telemetry view pollers, process-icon caches, and chart layout caches when the window closes (`Entity` drop cancels `Task`s automatically — never `.detach()` an infinite UI loop without storing or bounding it by window/entity lifetime!).
  - Flip `ui_visibility::set_main_hidden(true)` immediately so `sampler.rs`, `telemetry.rs`, and `sensord` drop to minimum idle cadence (or zero when neither OSD nor fan control needs that sensor!).
- **Visible but Minimized / Occluded / Inactive Tab**:
  - Pause all non-essential animations when window is minimized or occluded (`ui_visibility::is_occluded()`).
  - Inactive modules/tabs MUST NOT run process-list sorting, treemap layout, icon extraction, or chart decimation. Only the currently mounted active module subscribes to the data it renders!
  - **No continuous idle decorative animations**: No 60/144Hz endlessly rotating radar sweeps, infinite scanline scrolls, or continuous pulsing glows when the UI is idle! Animations run ONLY in response to state changes (window summon/morph, tab transition, hover/press, value change, active alert/recording blink capped at low frequency or discrete state), then settle completely to **0 FPS** until the next event!

### 3. Active: Silky 144–240 FPS Within Budget at Worst-Case N
- **Direct In-Process Shared Snapshots (Zero IPC)**:
  - Read `sampler::metrics_snapshot()` / `sampler::sensors_snapshot()` / `sampler::processes_snapshot()` via `Arc` + `AtomicU64` generation counter. If `gen == self.last_gen`, **skip `cx.notify()` completely!**
- **Zero Per-Frame Formatting & Allocation Churn**:
  - Pre-format display strings (`SharedString`) ONLY when the underlying numeric value changes at displayed precision (e.g. `42.3°C` unchanged → reuse `SharedString`).
  - Never allocate fresh `Vec`s, sort 700 processes, or rebuild static `Path` geometry inside `render()`/`paint()`. Compute in model update on generation change and cache!
- **Virtualization Mandatory for Large Collections**:
  - Process list (700+ rows), Details table, Services, Startup items, Perf Session list MUST use `gpui_kit::component::table::DataTable` or `v_virtual_list` — NEVER render 700 `div()` rows into a scroll container!
- **Chart & Treemap Decimation**:
  - Long Perf Report time-series (36,000 samples) MUST be downsampled (min-max bucket or LTTB) to `<= 2 × viewport_width_px` points on session load / resize — NEVER emit 36,000 path segments per frame!
  - Disk Space Treemap MUST prune sub-pixel rectangles (`w < 2.0 || h < 2.0`) during layout/paint and cache squarified layout rects keyed by `(root_node_id, snapshot_gen, bounds_px)`.
- **Off-UI-Thread Hardware & System I/O**:
  - Every `sysinfo`, PDH, NVML, NVAPI, SMU, WMI/Registry, SCM service control, file-dialog, MFT scan, and `persist.rs` disk write runs on `cx.background_executor()` / dedicated worker thread — NEVER on the GPUI foreground thread!
- **CPU Topology Respect**:
  - Keep CorePilot's own background threads low-impact and never fight the user's affinity profiles or starve X3D V-cache CCD0 during gaming.
- **Bounded Memory**:
  - Every cache (process icon RGBA cache, metrics ring buffer, perf session cache, treemap layout cache) MUST have an explicit max entry/byte cap and clear transient UI caches on window close!

---

## Zero AI Slop & Zero Dead Code Rule

Every file written or modified MUST pass a strict anti-slop audit:
- **Zero dead code**: No unused functions, structs, fields, imports, theme tokens, or leftover Tauri/React/WebView2 compatibility stubs once migrated. Never silence real dead code with `#[allow(dead_code)]`!
- **Zero boilerplate filler**: No single-line pass-through wrappers, no comments restating obvious code, no dummy/mock data paths mixed into live hardware panels (unavailable hardware sensors display clean `—` per real backend state, never fabricated numbers!).
- **Strict ownership & cleanup**: Every `Task`, `Subscription`, `Timer`, Win32 handle, tray icon, global hotkey, and background thread MUST have an explicit drop/shutdown path verified on close-to-tray and process exit.
- **Compiler & lint clean**: `cargo check`, `cargo test --lib`, and `cargo clippy` with zero warnings in touched crates.

---

## Post-Change Profiler Checklist & Mandatory Performance Note

Before finishing ANY task (coordinator AND every subagent), review every changed file like a profiler:
1. **Three States**: What executes when **Disabled**, **Closed-to-Tray / Idle**, and **Active**?
2. **Lifetimes**: Does EVERY GPUI `Task` / `Subscription` / timer stop when its view or window drops (no orphaned `.detach()` infinite loops)?
3. **Hot Paths**: Any lock contention, hardware/disk/registry IO, unbounded `Vec` clone, unvirtualized list, or redundant `cx.notify()` on the GPUI foreground thread?
4. **Worst-Case N**: Tested/analyzed for 700 processes, 32 CPU threads, 36k perf samples, 500k disk entries?
5. **Anti-Slop**: Any dead code, unused symbols, mock fallbacks, or compiler warnings?

End every implementation/review report with a concise **Performance Note**:
1. **Hot paths & cadence** (thread + frequency)
2. **Estimated/measured cost** (typical & worst-case N)
3. **Disabled & Closed-to-Tray / Idle behavior** (proving 0% UI GPU/CPU when closed)
4. **Remaining risk / verification command**
