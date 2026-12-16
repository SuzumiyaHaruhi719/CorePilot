# Page compositions (index)

Every screen, element by element. Read `pages/00-global-shell.md` first: its section G applies to
every page.

| File | Covers | Source files |
|---|---|---|
| [pages/00-global-shell.md](pages/00-global-shell.md) | G global rules, S shell | `shell/root_shell.rs`, `app_model.rs`, `main.rs` |
| [pages/10-hardware.md](pages/10-hardware.md) | H bay container, H1 CPU, H2 GPU, H3 fans, H4 SMU | `views/hardware_bay.rs`, `views/hw_*.rs` |
| [pages/20-nexus.md](pages/20-nexus.md) | N container, N1 perf, N2 processes, N3 reports, N4 services | `views/control_nexus.rs`, `views/nexus_*.rs` |
| [pages/21-perf-stage.md](pages/21-perf-stage.md) | P the performance page's stage: lit diorama, production line, light without a body (wins over 20 N1 "Left stage") | `views/nexus_perf_stage.rs`, `views/nexus_perf.rs`, `model_assets.rs`, `shell/hub_line.rs` |
| [pages/22-perf-inspector.md](pages/22-perf-inspector.md) | Q the performance page's inspector: key, dial, data rows, peak tag, ceramic chips (wins over 20 N1 "Right inspector") | `views/nexus_perf.rs`, `ef/shape.rs` |
| [pages/30-storage.md](pages/30-storage.md) | T storage | `views/storage_topo.rs` |
| [pages/40-protocols.md](pages/40-protocols.md) | P container, P1 OSD, P2 optimize, P3 settings, U updater | `views/protocols_overlay.rs`, `views/proto_*.rs`, `views/updater_modal.rs` |
| [pages/50-hub.md](pages/50-hub.md) | O orbital hub | `shell/orbital_hub.rs`, `model_assets.rs` |
| [pages/51-hub-watch.md](pages/51-hub-watch.md) | W hub chrome generated from the game Watch menu (wins over 50) | `shell/orbital_hub.rs`, `shell/watch_chrome_data.rs` |
| [pages/52-hub-line.md](pages/52-hub-line.md) | L the hub's production line (the pattern 21 follows) | `shell/hub_line.rs`, `shell/hub_lens.rs`, `shell/hub_bake.rs` |
| [pages/60-ingame-hud.md](pages/60-ingame-hud.md) | H in-game HUD: one strip for the injected overlay and the desktop OSD | `corepilot-osd-ipc` (`hud`), `corepilot-overlay`, `corepilot-core` (`overlay_inject.rs`, `desktop_osd.rs`) |

Row references such as `R3#7` point into `.tmp/inventory/<view>.md` (region R3, element row 7).

3D sprites (hub, nexus, hardware heroes, storage towers) are rendered by `assets/blender/model_*.py`
on the shared kit `assets/blender/aic_kit.py` (foundation slabs, ceramic housings, glass with a
cream light line, orange light belts). Views draw them exactly as before: file names and the
`*_meta.json` schemas in `model_assets.rs` are unchanged.
