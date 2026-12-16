# Revision 6 · the lint gate

`AGENTS.md` gates the build on `cargo clippy --workspace --exclude corepilot-overlay --no-deps -- -D warnings`.
The build copies of `.tmp/tools/wt.ps1` only ran `check` and `test` until 2026-11-20, so the
gate was never run on the waves of that day. Run then on the main tree, it reports the findings
below. None changes behaviour; each is fixed exactly as written, and nothing else in these files
changes. `wt.ps1 clippy -Name <task> -Package <crate>` now runs the gate in a build copy.

## L1. `corepilot-theme`

| Where | Finding | Fix |
|---|---|---|
| `ef/chart.rs`, the function that moves a cached path to an origin (two lines) | manual assign operation | `vertex.xy_position += origin;` and `out.bounds.origin += origin;` |
| `ef/control.rs`, `capsule_cell` | unnecessary closure with `bool::then` | `.then_some(nearest as usize)` |
| `ef/data.rs`, the local `handler` of the function that takes `handler: ClickFn` | very complex type | a private alias above the function, `type SharedClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;`, used for that local |
| `ef/overlay.rs`, `EfDialog::on_close` | very complex type | a private alias in that file, `type CloseFn = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;`, used for that field (and wherever the same type is spelled out in the file) |
| `ef/surface.rs`, `EfPanel::new`, `EfWell::new`, `EfDivider::new`, `EfHatch::new` | `new` without `Default` | for each: `impl Default for T { fn default() -> Self { Self::new() } }` right after its `impl` block |
| `ef/surface.rs`, `EfPlate::sub` | name of a standard trait method | the name stays (API.md and thirty call sites use it). Directly above the method: `#[expect(clippy::should_implement_trait, reason = "a builder method of API.md: it takes the sublabel's text, not a right-hand side")]`. This is the one sanctioned exception to "no `#[allow]`" |

## L2. `corepilot-ui`

| Where | Finding | Fix |
|---|---|---|
| `views/hw_gpu.rs`, `shown_sensor_values` | very complex type | a private alias above the `impl`, `type ShownSensors = (Option<f32>, Option<f32>, Option<f32>, (Option<u64>, Option<u64>), Option<String>);`, as the return type |
| `views/nexus_reports.rs`, the function that moves a cached path to an origin (two lines) | manual assign operation | as in `ef/chart.rs` |
| `views/nexus_procs.rs` and `views/nexus_services.rs`, `head % 2 == 0`; `views/storage_topo.rs`, `depth % 2 == 0` | manual `is_multiple_of` | `head.is_multiple_of(2)`, `depth.is_multiple_of(2)` |

`shell/watch_chrome_data.rs` is generated data and carries its own allowance in its header (two
measured numbers trip `approx_constant` and `excessive_precision`); it is not part of this task.

## L3. Whatever else the gate reports

Run `wt.ps1 clippy` for `corepilot-theme`, then for `corepilot-ui`, until both exit 0. A finding
that this page does not list (code written after the list was made) is fixed the way clippy's
own help line says when that is a mechanical rewrite with the same behaviour; anything else is
reported under "blocked" with the file, the line and the finding, and left as it is.

## L4. Acceptance

`wt.ps1 clippy`, `check` and `test` exit 0 for both crates with zero warnings. No behaviour, no
text, no layout, no id and no test assertion changes. `views/storage_topo.rs` draws the user's own
storage sprites: only the one expression named above changes in it.
