---
trigger: always_on
---

# CorePilot Performance & Zero-Slop Rules

Always follow `.agents/skills/corepilot-performance/SKILL.md` (derived from `dcs-acmi-bridge` performance discipline) for all Rust, GPUI Kit, overlay, and backend changes in CorePilot:

1. **Zero UI cost when closed to tray (`关闭时无占用`)**: Closing to tray MUST destroy the GPUI window (0% GPU, 0% UI CPU, 0 DXGI swap chains, 0 UI timers/subscriptions). Never hide a spinning renderer or detach infinite UI timer loops that outlive the window.
2. **Event-driven 144–240 Hz GPUI rendering (0 FPS idle spin)**: Animate ONLY on explicit transitions/interactions (settle to 0 redraws when static). Gate telemetry UI refreshes on atomic generation counters (`gen != last_gen`) and pre-format `SharedString` only when displayed values change.
3. **Never block the GPUI foreground thread**: Read lock-free `Arc<Snapshot>` from `sampler.rs` only; push all Win32/PDH/NVML/NVAPI/SMU/SCM/MFT/disk/registry work to background executors/workers.
4. **Three-state & worst-case-N discipline**: Verify Disabled (= 0 cost), Idle/Closed (= 0 UI cost, minimal daemon), and Active (<= 0.8 ms CPU typical / <= 2.0 ms ceiling per GPUI frame at 700 procs, 32 cores, 36k perf samples, 500k MFT files). Virtualize all large tables/lists; decimate long time-series to viewport width.
5. **Zero AI slop & zero dead code**: No unused code, no `#[allow(dead_code)]` hiding dead code, no fake/mock sensor values (use `—` when unavailable), no redundant wrappers. Every task/handle/subscription must have a verified cleanup path.
6. **End runtime tasks with a brief Performance Note** covering hot paths/cadence, typical & worst-case cost, closed/idle behavior, and verification.
