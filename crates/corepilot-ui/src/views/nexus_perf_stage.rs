//! The performance page's stage as a view of its own (`design-system/pages/21-perf-stage.md` P3):
//! the lit diorama with its six-unit production line, the light over it, the callouts and the
//! module click targets. It sits under the page's view, which is a cached view, and draws from the
//! `StageFeed` it asks the page for when it renders. While the line runs it asks for every display
//! frame, and such a frame renders this view and not the page.

use std::sync::{Arc, OnceLock};
use std::time::Instant;

use corepilot_core::ui_visibility::{main_hidden, ui_occluded};
use corepilot_theme::ef::motion::{self, SwapDir, dur};
use corepilot_theme::ef::{Ef, EfCallout, EfText, ef_text, shape};
use corepilot_theme::{CubicBezier, Lang};
use gpui_kit::base::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, ContentMask, Context, Corners, ElementId, Entity, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, RenderImage,
    Size, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, canvas,
    div, fill, point, px, size,
};

use super::nexus_perf::{NexusPerfView, SubsystemKind};
use crate::model_assets::{
    ModelAssetId, ModelCacheGlobal, OrbitalAnimMeta, OrbitalBeltMeta, PerfSprite, PerfThemeMeta,
    compute_subrect_bounds, paint_anim_cell, paint_subrect_model, paint_subrect_model_shifted,
    perf_meta, product_bounds, project_uv,
};
use crate::shell::hub_line::{
    self, FrameStats, LINK_DOT, LINK_LOOP_S, Line, LineSpec, MAX_STEP_S, capture_running,
    link_alpha, stats_path,
};

/// Upward shift of a fully lifted unit (and of its callout anchor), px.
const MODULE_LIFT: f32 = 5.0;
/// Distance each unit rises into place on the first reveal, px.
const MODULE_RISE: f32 = 10.0;
/// Width of the diorama as a share of the stage left of the inspector.
const SCENE_SPAN: f32 = 1.28;
/// Canvas `v` that sits on the middle of the stage's height above the bottom bar.
const SCENE_V: f32 = 0.53;
/// Opacity of the cage of a unit that is hovered and not selected.
const CAGE_HOVER: f32 = 0.4;
/// Farthest the pointer moves the scene, px (half of it vertically), and how fast it follows (1/s).
const PARALLAX_PX: f32 = 6.0;
const PARALLAX_RATE: f32 = 8.0;
/// Gap under the stage that the bottom bar takes: its 32 px strip and 8 px of air.
const BAR_H: f32 = 40.0;
/// Callout hit area inset: the block's 2 px hue bar and its 8 px gap.
const CALLOUT_SUB_X: f32 = 10.0;

/// Strict back-to-front paint order for the 6 Blender Cycles radial hardware modules
/// so closer hardware silhouettes naturally occlude further ones.
const DIORAMA_DEPTH_ORDER: [SubsystemKind; 6] = [
    SubsystemKind::Cpu,   // 0: back-left
    SubsystemKind::Disk,  // 3: back-right
    SubsystemKind::Mem,   // 2: mid-left
    SubsystemKind::Power, // 5: mid-right
    SubsystemKind::Gpu,   // 1: front-left
    SubsystemKind::Net,   // 4: front-right
];

/// The units painted before the core (P3.5 step 2).
const BACK: [SubsystemKind; 4] = [
    SubsystemKind::Cpu,
    SubsystemKind::Disk,
    SubsystemKind::Mem,
    SubsystemKind::Power,
];

/// The units painted after everything of the line (P3.5 step 10).
const FRONT: [SubsystemKind; 2] = [SubsystemKind::Gpu, SubsystemKind::Net];

/// Callout block positions on the `1680×1120` canvas, by `SubsystemKind::index()`.
/// The top row (CPU, DISK) stands under the line the inspector key's leader draws across the
/// stage (22-perf-inspector.md Q3); DISK stands far enough left of PWR that the two never meet,
/// so PWR keeps its place above its unit's mast.
const CALLOUT_UV: [[f32; 2]; 6] = [
    [0.270, 0.155], // CPU
    [0.085, 0.800], // GPU
    [0.075, 0.250], // RAM
    [0.500, 0.155], // DISK
    [0.640, 0.830], // NET
    [0.700, 0.205], // PWR
];

/// The stage (P3.1): the line's state, the light's phases, the pointer's pull and the
/// subscriptions that redraw it.
pub(crate) struct PerfStageView {
    perf: WeakEntity<NexusPerfView>,
    line: Line<6>,
    /// Time of the line's last step; `None` while it rests.
    last: Option<Instant>,
    /// How far each unit's link light has run from its mast to the core (0..1), by module index.
    link_phase: [f32; 6],
    /// Phase of the rings over the core (0..1).
    holo_phase: f32,
    /// The pointer's pull on the scene, each axis -1..=1, glided.
    parallax: [f32; 2],
    hovered: Option<SubsystemKind>,
    /// When the base first showed: the units rise into place once from here.
    revealed_at: Option<Instant>,
    /// Running frames counted since the start of the current stats window, and that start (LC5).
    stats: FrameStats,
    /// Whenever the page notifies, its feed may have changed.
    _perf: Subscription,
    /// The line starts again when the window comes back to the front.
    _activation: Subscription,
}

impl PerfStageView {
    pub(crate) fn new(
        perf: &Entity<NexusPerfView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            perf: perf.downgrade(),
            line: Line::new(),
            last: None,
            link_phase: [0.0; 6],
            holo_phase: 0.0,
            parallax: [0.0; 2],
            hovered: None,
            revealed_at: None,
            stats: FrameStats::default(),
            _perf: cx.observe(perf, |_, _, cx| cx.notify()),
            _activation: cx.observe_window_activation(window, |_, _, cx| cx.notify()),
        }
    }

    fn set_hovered(&mut self, kind: SubsystemKind, hovered: bool, cx: &mut Context<Self>) {
        let next = if hovered {
            Some(kind)
        } else if self.hovered == Some(kind) {
            None
        } else {
            return;
        };
        if self.hovered != next {
            self.hovered = next;
            cx.notify();
        }
    }

    /// Counts a running frame drawn at `now` while `COREPILOT_LINE_STATS` is set; after
    /// `STATS_WINDOW` of running, overwrites that file off the UI thread and starts a new window
    /// (LC5).
    fn count_frame(&mut self, now: Instant, cx: &App) {
        let Some(path) = stats_path() else {
            return;
        };
        if let Some(line) = self.stats.count(now) {
            cx.background_executor()
                .spawn(async move {
                    let _ = std::fs::write(path, line);
                })
                .detach();
        }
    }
}

impl Render for PerfStageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().absolute().inset_0();
        // The page builds the feed when asked (Revision A): this view renders before it, so a feed
        // the page wrote in its own render would reach the stage a frame late. Nothing is notified.
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let viewport = window.viewport_size();
        let Some(feed) = self
            .perf
            .upgrade()
            .map(|perf| perf.update(cx, |page, _| page.stage_feed(lang, viewport)))
        else {
            return root;
        };
        let ef = Ef::of(cx);
        let dark = ef.dark;
        let meta = perf_meta();
        let theme = meta.theme(dark);
        ModelCacheGlobal::prefetch(&ModelAssetId::perf_all_for(dark), window, cx);
        let now = cx.background_executor().now();
        let base = ModelAssetId::Perf(PerfSprite::Base, dark);
        if self.revealed_at.is_none()
            && ModelCacheGlobal::get_or_request(base, window, cx).is_some()
        {
            self.revealed_at = Some(now);
        }

        // The line (P3.4 step 3): while it runs it moves on by the time since its last step (at
        // most `MAX_STEP_S`, 0 on its first running frame), with the link lights, the rings and
        // the pointer's pull, and asks for the next display frame, which redraws this view only;
        // at rest it keeps its place and asks for nothing.
        let motion_on = motion::motion_on(cx);
        let running = hub_line::running(
            motion_on,
            self.revealed_at.is_some(),
            false,
            false,
            window.is_window_active() || capture_running(),
            ui_occluded() || main_hidden(),
        );
        let ran = match line_spec(dark) {
            Some(spec) if running => {
                let dt = self.last.map_or(0.0, |last| {
                    now.saturating_duration_since(last).as_secs_f32().min(MAX_STEP_S)
                });
                self.line.step(dt, feed.loads, spec);
                for (phase, &load) in self.link_phase.iter_mut().zip(&feed.loads) {
                    *phase = (*phase + dt * hub_line::rate(load) / LINK_LOOP_S).fract();
                }
                self.holo_phase = (self.holo_phase + dt / theme.holo.anim.loop_s).fract();
                let pull = pointer_pull(window.mouse_position(), window.viewport_size());
                for (axis, to) in self.parallax.iter_mut().zip(pull) {
                    *axis = glide(*axis, to, dt);
                }
                self.last = Some(now);
                self.count_frame(now, cx);
                window.request_animation_frame();
                true
            }
            _ => {
                self.last = None;
                self.stats.reset();
                // With motion off the scene comes home; at rest for another reason (an inactive
                // or covered window) it keeps its place, so it does not jump when the window
                // comes back (Revision A).
                if !motion_on {
                    self.parallax = [0.0; 2];
                }
                false
            }
        };

        // Motion of the units (P3.4 step 4): lift on hover or focus, the cage, and the reveal
        // cascade once the base shows.
        let hovered = self.hovered;
        let mut active = [false; 6];
        let mut lift = [0.0_f32; 6];
        let mut cage = [0.0_f32; 6];
        let mut cage_rise = [1.0_f32; 6];
        for (i, kind) in SubsystemKind::ALL.into_iter().enumerate() {
            let hot = hovered == Some(kind);
            let focused = kind == feed.focused;
            active[i] = focused || hot;
            lift[i] = motion::toward(("nxs-mod-lift", i), active[i], dur::HOVER_COLOR, window, cx);
            let sel = motion::toward(("nxs-cage-sel", i), focused, dur::SELECT, window, cx);
            let hov = motion::toward(("nxs-cage-hov", i), hot, dur::HOVER_COLOR, window, cx);
            cage[i] = sel.max(CAGE_HOVER * hov);
            if focused {
                cage_rise[i] = sel;
            }
        }
        let reveal = self
            .revealed_at
            .filter(|_| motion_on)
            .map(|t| now.saturating_duration_since(t).as_secs_f32());
        let enter_s = dur::ENTER as f32 / 1000.0;
        let reveal_end =
            motion::stagger_delay(DIORAMA_DEPTH_ORDER.len() - 1) as f32 / 1000.0 + enter_s;
        if reveal.is_some_and(|s| s < reveal_end) {
            window.request_animation_frame();
        }
        let mut shift = [0.0_f32; 6];
        for (order, kind) in DIORAMA_DEPTH_ORDER.into_iter().enumerate() {
            let start = motion::stagger_delay(order) as f32 / 1000.0;
            let risen = match reveal {
                Some(s) => motion::seg(s, start, start + enter_s, CubicBezier::STANDARD),
                None if motion_on => 0.0,
                None => 1.0,
            };
            let i = kind.index();
            shift[i] = (1.0 - risen) * MODULE_RISE - MODULE_LIFT * lift[i];
        }

        let rect = shifted(diorama_rect(feed.page, meta.link_to[0]), self.parallax);

        // Painting, strictly back to front (P3.5). Canvas 1: the base, the back units, the line up
        // to the core's intake hoods.
        let scene = Scene {
            theme,
            dark,
            line: &self.line,
            active,
            shift,
        };
        let mut back = Vec::with_capacity(48);
        back.extend(still(scene.id(PerfSprite::Base), theme.base.rect, window, cx));
        for kind in BACK {
            push_unit(&mut back, kind, &scene, window, cx);
        }
        push_conveyors(&mut back, true, &scene, window, cx);
        let core = &theme.core;
        back.extend(still(scene.id(PerfSprite::Core), core.rect, window, cx));
        let core_motion = scene.id(PerfSprite::CoreAnim);
        back.extend(anim_cell(core_motion, &core.anim, self.line.core_phase, 0, 0.0, window, cx));
        push_conveyors(&mut back, false, &scene, window, cx);
        back.extend(still(scene.id(PerfSprite::CorePorts), core.ports_rect, window, cx));

        // The pulse, an element of its own mounted only while it is lit.
        let pulse = self.line.pulse();
        let lit = if pulse > 0.0 {
            still(scene.id(PerfSprite::CorePulse), core.pulse_rect, window, cx)
        } else {
            None
        };

        // Canvas 2: the front units.
        let mut front = Vec::with_capacity(4);
        for kind in FRONT {
            push_unit(&mut front, kind, &scene, window, cx);
        }

        // The cages, each with its own opacity, growing from the foot while being selected.
        let mut cages = Vec::with_capacity(2);
        for kind in DIORAMA_DEPTH_ORDER {
            let i = kind.index();
            let model = i as u8;
            if cage[i] <= 0.0 {
                continue;
            }
            let Some(sub) = theme.cage_by_index(model).map(|c| c.rect) else {
                continue;
            };
            if let Some(img) =
                ModelCacheGlobal::get_or_request(scene.id(PerfSprite::Cage(model)), window, cx)
            {
                let paint = CagePaint {
                    rect,
                    img,
                    sub,
                    rise: cage_rise[i],
                };
                cages.push(div().absolute().inset_0().opacity(cage[i]).child(cage_canvas(paint)));
            }
        }

        // Canvas 3: the links, their lights while the line runs, the beam and its rings.
        let mut light = Vec::with_capacity(9);
        light.extend(still(scene.id(PerfSprite::Links), theme.links.rect, window, cx));
        if ran {
            for kind in SubsystemKind::ALL {
                let i = kind.index();
                if !feed.enabled[i] {
                    continue;
                }
                let Some(from) = meta.link_from_by_index(i as u8) else {
                    continue;
                };
                let (to, t) = (meta.link_to, self.link_phase[i]);
                let mut color = ef.hue(kind.hue());
                color.a *= link_alpha(t);
                light.push(StageLayer::Light {
                    at: [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t],
                    color,
                });
            }
        }
        let holo = &theme.holo;
        light.extend(still(scene.id(PerfSprite::Holo), holo.rect, window, cx));
        let holo_motion = scene.id(PerfSprite::HoloAnim);
        light.extend(anim_cell(holo_motion, &holo.anim, self.holo_phase, 0, 0.0, window, cx));
        // The key's leader (22-perf-inspector.md Q3), drawn from the key to the selected unit
        // while its cage grows.
        let focus = feed.focused.index();
        if let Some(unit) = theme.module_by_index(focus as u8) {
            let anchor = project_uv(rect, unit.anchor);
            light.push(StageLayer::Leader {
                from: feed.key_port,
                to: point(anchor.x, anchor.y + px(shift[focus])),
                progress: cage_rise[focus],
                line: ef.ink.opacity(0.5),
                mark: ef.yellow,
            });
        }

        let layers = div()
            .absolute()
            .inset_0()
            .child(stage_canvas(StagePaint { rect, layers: back }))
            .when_some(lit, |layers, lit| {
                layers.child(
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(pulse)
                        .child(stage_canvas(StagePaint {
                            rect,
                            layers: vec![lit],
                        })),
                )
            })
            .child(stage_canvas(StagePaint { rect, layers: front }))
            .children(cages)
            .child(stage_canvas(StagePaint { rect, layers: light }));

        // One callout per enabled card, swapped in and out as cards are toggled, plus a hit area
        // over its block carrying the sub line; one click target per unit (P3.6).
        let stage = cx.entity();
        let perf = &self.perf;
        let mut callouts: Vec<AnyElement> = Vec::with_capacity(SubsystemKind::ALL.len());
        let mut hits: Vec<AnyElement> = Vec::with_capacity(SubsystemKind::ALL.len());
        for kind in SubsystemKind::ALL {
            let idx = kind.index();
            let Some(unit) = theme.module_by_index(idx as u8) else {
                continue;
            };
            let anchor = project_uv(rect, unit.anchor);
            let (ax, ay) = (f32::from(anchor.x), f32::from(anchor.y));
            let tag = callout_origin(kind, rect, feed.page);
            let (tx, ty) = (f32::from(tag.x), f32::from(tag.y));
            let (value, sub) = &feed.callout[idx];
            let code = kind.short_code();
            let callout = motion::swap(
                ("nxs-callout", idx),
                u64::from(feed.enabled[idx]),
                SwapDir::None,
                |key, _, cx| {
                    if key != 1 {
                        return None;
                    }
                    let hover_stage = stage.clone();
                    let click_perf = perf.clone();
                    // Invisible copies of the block's label and value size the area to the block.
                    let hit = v_flex()
                        .id(ElementId::from(("nxs-tag", idx)))
                        .absolute()
                        .left(px(tx))
                        .top(px(ty))
                        .pl(px(CALLOUT_SUB_X))
                        .cursor_pointer()
                        .on_hover(move |is_hovered: &bool, _, cx| {
                            hover_stage.update(cx, |this, cx| {
                                this.set_hovered(kind, *is_hovered, cx);
                            });
                        })
                        .on_click(move |_, _, cx| {
                            let _ = click_perf
                                .update(cx, |perf, cx| perf.focus_subsystem(kind, cx));
                        })
                        .child(
                            v_flex()
                                .gap(px(4.))
                                .child(
                                    ef_text(EfText::Label, code, ef.ink_secondary, cx)
                                        .whitespace_nowrap()
                                        .invisible(),
                                )
                                .child(
                                    ef_text(EfText::StatValue, value.clone(), ef.ink, cx)
                                        .whitespace_nowrap()
                                        .invisible(),
                                ),
                        )
                        .child(
                            ef_text(EfText::Label, sub.clone(), ef.ink_secondary, cx)
                                .whitespace_nowrap(),
                        );
                    Some(
                        div()
                            .absolute()
                            .inset_0()
                            .child(
                                EfCallout::new(code, value.clone())
                                    .hue(kind.hue())
                                    .anchor(ax, ay + shift[idx])
                                    .at(tx, ty),
                            )
                            .child(hit)
                            .into_any_element(),
                    )
                },
                window,
                cx,
            );
            callouts.push(div().absolute().inset_0().child(callout).into_any_element());

            let hb = compute_subrect_bounds(rect, unit.hitbox);
            let click_perf = perf.clone();
            hits.push(
                div()
                    .id(ElementId::from(("nxs-mod-hit", idx)))
                    .absolute()
                    .left(hb.origin.x)
                    .top(hb.origin.y)
                    .w(hb.size.width)
                    .h(hb.size.height)
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, is_hovered: &bool, _, cx| {
                        this.set_hovered(kind, *is_hovered, cx);
                    }))
                    .on_click(move |_, _, cx| {
                        let _ = click_perf.update(cx, |perf, cx| perf.focus_subsystem(kind, cx));
                    })
                    .into_any_element(),
            );
        }

        root.child(layers).children(callouts).children(hits)
    }
}

/// One image or light of the stage, placed on its 1680 × 1120 canvas (P3.5).
enum StageLayer {
    /// A still at sub rect `rect`, moved down `dy` px.
    Still {
        img: Arc<RenderImage>,
        rect: [f32; 4],
        dy: f32,
    },
    /// Cell `(frame, row)` of a working-motion atlas at `anim.rect`, moved down `dy` px with the
    /// still under it.
    Cell {
        img: Arc<RenderImage>,
        anim: &'static OrbitalAnimMeta,
        frame: u32,
        row: u32,
        dy: f32,
    },
    /// A product at `t` along `belt`, always at full size.
    Product {
        img: Arc<RenderImage>,
        belt: &'static OrbitalBeltMeta,
        t: f32,
    },
    /// A link light: a filled circle of diameter `LINK_DOT` centred on canvas point `at`.
    Light { at: [f32; 2], color: Hsla },
    /// The key's leader: the first `progress` of the line from `from` across to `to`'s column and
    /// then to `to` (both page-local) in `line`, and at full length a 5 px square in `mark` on `to`.
    Leader {
        from: Point<Pixels>,
        to: Point<Pixels>,
        progress: f32,
        line: Hsla,
        mark: Hsla,
    },
}

/// One canvas of the stage: its layers back to front, laid out in `rect` (page-local).
struct StagePaint {
    rect: Bounds<Pixels>,
    layers: Vec<StageLayer>,
}

fn stage_canvas(paint: StagePaint) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint_stage(window, bounds, &paint),
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn paint_stage(window: &mut Window, bounds: Bounds<Pixels>, paint: &StagePaint) {
    let rect = Bounds::new(paint.rect.origin + bounds.origin, paint.rect.size);
    for layer in &paint.layers {
        match layer {
            StageLayer::Still { img, rect: sub, dy } => {
                paint_subrect_model_shifted(window, rect, *sub, *dy, Arc::clone(img));
            }
            StageLayer::Cell {
                img,
                anim,
                frame,
                row,
                dy,
            } => paint_anim_cell(window, rect, anim, *frame, *row, *dy, Arc::clone(img)),
            StageLayer::Product { img, belt, t } => {
                let b = product_bounds(rect, belt, *t);
                let _ = window.paint_image(b, b, Corners::default(), Arc::clone(img), 0, false);
            }
            StageLayer::Light { at, color } => {
                let c = project_uv(rect, *at);
                let r = LINK_DOT / 2.0;
                let dot = Bounds::new(
                    point(c.x - px(r), c.y - px(r)),
                    size(px(LINK_DOT), px(LINK_DOT)),
                );
                window.paint_quad(fill(dot, *color).corner_radii(Corners::all(px(r))));
            }
            StageLayer::Leader {
                from,
                to,
                progress,
                line,
                mark,
            } => {
                let (from, to) = (*from + bounds.origin, *to + bounds.origin);
                let path = [from, point(to.x, from.y), to];
                shape::paint_ortho_progress(window, &path, 1.0, *progress, *line);
                if *progress >= 1.0 {
                    let square = Bounds::new(
                        point(to.x - px(2.5), to.y - px(2.5)),
                        size(px(5.), px(5.)),
                    );
                    window.paint_quad(fill(square, *mark));
                }
            }
        }
    }
}

/// One unit's cage: its sprite at sub rect `sub` of `rect` (page-local), grown `rise` of its
/// height from the foot.
struct CagePaint {
    rect: Bounds<Pixels>,
    img: Arc<RenderImage>,
    sub: [f32; 4],
    rise: f32,
}

fn cage_canvas(c: CagePaint) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let rect = Bounds::new(c.rect.origin + bounds.origin, c.rect.size);
            let mask = risen_mask(compute_subrect_bounds(rect, c.sub), c.rise);
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                paint_subrect_model(window, rect, c.sub, c.img);
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// What the units and the conveyors of one frame are painted from.
struct Scene<'a> {
    theme: &'static PerfThemeMeta,
    dark: bool,
    line: &'a Line<6>,
    /// By module index: the unit shows its active sprite (selected or hovered).
    active: [bool; 6],
    /// By module index: the unit's vertical offset, px (reveal drop minus lift).
    shift: [f32; 6],
}

impl Scene<'_> {
    fn id(&self, sprite: PerfSprite) -> ModelAssetId {
        ModelAssetId::Perf(sprite, self.dark)
    }
}

/// Still `id` at sub rect `rect`; `None` while it is not decoded.
fn still(
    id: ModelAssetId,
    rect: [f32; 4],
    window: &mut Window,
    cx: &mut App,
) -> Option<StageLayer> {
    ModelCacheGlobal::get_or_request(id, window, cx).map(|img| StageLayer::Still {
        img,
        rect,
        dy: 0.0,
    })
}

/// Cell `(frame(phase, frames), row)` of atlas `id`, moved down `dy` px; `None` at frame 0, which
/// equals the still under it, and while the atlas is not decoded.
fn anim_cell(
    id: ModelAssetId,
    anim: &'static OrbitalAnimMeta,
    phase: f32,
    row: u32,
    dy: f32,
    window: &mut Window,
    cx: &mut App,
) -> Option<StageLayer> {
    let frame = hub_line::frame(phase, anim.frames);
    if frame == 0 {
        return None;
    }
    ModelCacheGlobal::get_or_request(id, window, cx).map(|img| StageLayer::Cell {
        img,
        anim,
        frame,
        row,
        dy,
    })
}

/// Sprite of unit `model` and whether it is the active one: the active sprite when the unit is
/// `active` and that sprite is decoded, else the idle one.
fn module_sprite(
    model: u8,
    active: bool,
    dark: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<(Arc<RenderImage>, bool)> {
    let mut sprite = |active| {
        let id = ModelAssetId::Perf(PerfSprite::Module(model, active), dark);
        ModelCacheGlobal::get_or_request(id, window, cx).map(|img| (img, active))
    };
    if active {
        sprite(true).or_else(|| sprite(false))
    } else {
        sprite(false)
    }
}

/// Unit `kind`: its sprite moved down by its shift, then its motion cell on the row of the sprite
/// drawn, moved the same.
fn push_unit(
    layers: &mut Vec<StageLayer>,
    kind: SubsystemKind,
    scene: &Scene,
    window: &mut Window,
    cx: &mut App,
) {
    let i = kind.index();
    let model = i as u8;
    let Some(unit) = scene.theme.module_by_index(model) else {
        return;
    };
    let dy = scene.shift[i];
    let mut row = 0;
    if let Some((img, used_active)) = module_sprite(model, scene.active[i], scene.dark, window, cx)
    {
        let rect = if used_active {
            unit.active_rect
        } else {
            unit.idle_rect
        };
        layers.push(StageLayer::Still { img, rect, dy });
        row = u32::from(used_active);
    }
    let motion_id = scene.id(PerfSprite::ModuleAnim(model));
    let phase = scene.line.unit_phase[i];
    layers.extend(anim_cell(motion_id, &unit.anim, phase, row, dy, window, cx));
}

/// True when a product further along `belt` stands nearer the viewer: its path runs down the
/// canvas (larger `v` is nearer).
fn runs_toward_viewer(belt: &OrbitalBeltMeta) -> bool {
    belt.to[1] > belt.from[1]
}

/// The conveyors on one side of the core (`back`: behind it), each with its chevron cell, then the
/// products riding them, each conveyor's farthest first, then the conveyors' output ports (P3.5
/// steps 3–5 when `back`, 7–9 otherwise). Products keep their full size; nothing here is shifted.
fn push_conveyors(
    layers: &mut Vec<StageLayer>,
    back: bool,
    scene: &Scene,
    window: &mut Window,
    cx: &mut App,
) {
    let theme = scene.theme;
    let belts = DIORAMA_DEPTH_ORDER.into_iter().filter_map(|kind| {
        let u = kind.index() as u8;
        theme
            .belt_by_index(u)
            .filter(|belt| belt.back == back)
            .map(|belt| (u, belt))
    });
    for (u, belt) in belts.clone() {
        layers.extend(still(scene.id(PerfSprite::Belt(u)), belt.rect, window, cx));
        let chevrons = scene.id(PerfSprite::BeltAnim(u));
        layers.extend(anim_cell(chevrons, &belt.anim, scene.line.belt_phase, 0, 0.0, window, cx));
    }
    for (u, belt) in belts.clone() {
        let mut riding = scene.line.products(usize::from(u), belt.slots).peekable();
        if riding.peek().is_none() {
            continue;
        }
        let item = scene.id(PerfSprite::Item(u));
        if let Some(img) = ModelCacheGlobal::get_or_request(item, window, cx) {
            // `products` gives the oldest (largest `t`) first: the farthest first unless the path
            // runs toward the viewer, where the newest is the farthest.
            let first = layers.len();
            layers.extend(riding.map(|t| StageLayer::Product {
                img: Arc::clone(&img),
                belt,
                t,
            }));
            if runs_toward_viewer(belt) {
                layers[first..].reverse();
            }
        }
    }
    for (u, belt) in belts {
        layers.extend(still(scene.id(PerfSprite::Port(u)), belt.port_rect, window, cx));
    }
}

/// Width of the inspector column of a page `page_w` px wide (P4).
pub(super) fn inspector_w(page_w: f32) -> f32 {
    (page_w * 0.40).clamp(360.0, 480.0)
}

/// Width and height of the free stage: left of the inspector and its 16 px gap, above the bottom
/// bar; at least 32 px each.
fn free_stage(page: Size<Pixels>) -> (f32, f32) {
    let (w, h) = (f32::from(page.width), f32::from(page.height));
    ((w - inspector_w(w) - 16.0).max(32.0), (h - BAR_H).max(32.0))
}

/// The diorama's rect in the page (page-local): `SCENE_SPAN` of the free stage wide (at most 1.1
/// of its height high), with canvas point `(core_u, SCENE_V)` on the middle of the free stage.
fn diorama_rect(page: Size<Pixels>, core_u: f32) -> Bounds<Pixels> {
    let (free_w, free_h) = free_stage(page);
    let mut dw = free_w * SCENE_SPAN;
    let mut dh = dw * 1120.0 / 1680.0;
    if dh > free_h * 1.10 {
        dh = free_h * 1.10;
        dw = dh * 1680.0 / 1120.0;
    }
    Bounds::new(
        point(px(free_w * 0.5 - dw * core_u), px(free_h * 0.5 - dh * SCENE_V)),
        size(px(dw), px(dh)),
    )
}

/// `rect` moved against the pointer's pull.
fn shifted(rect: Bounds<Pixels>, parallax: [f32; 2]) -> Bounds<Pixels> {
    let by = point(
        px(-parallax[0] * PARALLAX_PX),
        px(-parallax[1] * PARALLAX_PX * 0.5),
    );
    Bounds::new(rect.origin + by, rect.size)
}

/// Top-left of `kind`'s callout block: its `CALLOUT_UV` point of `rect`, kept on the free stage.
fn callout_origin(kind: SubsystemKind, rect: Bounds<Pixels>, page: Size<Pixels>) -> Point<Pixels> {
    let raw = project_uv(rect, CALLOUT_UV[kind.index()]);
    let (free_w, _) = free_stage(page);
    let max_x = (free_w - 134.0).max(6.0);
    let max_y = (f32::from(page.height) - BAR_H - 90.0).max(4.0);
    point(
        px(f32::from(raw.x).clamp(6.0, max_x)),
        px(f32::from(raw.y).clamp(4.0, max_y)),
    )
}

/// `from` moved toward `to` over `dt` seconds at `PARALLAX_RATE`.
fn glide(from: f32, to: f32, dt: f32) -> f32 {
    from + (to - from) * (dt * PARALLAX_RATE).min(1.0)
}

/// The pointer's pull: per axis its offset from the middle of the viewport as a share of half the
/// viewport, -1..=1; none when a side of the viewport is not above 0.
fn pointer_pull(pointer: Point<Pixels>, viewport: Size<Pixels>) -> [f32; 2] {
    let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
    let above = vw > 0.0 && vh > 0.0;
    if !above {
        return [0.0; 2];
    }
    let pull = |p: Pixels, v: f32| ((f32::from(p) - v / 2.0) / (v / 2.0)).clamp(-1.0, 1.0);
    [pull(pointer.x, vw), pull(pointer.y, vh)]
}

/// `cage` with its top edge lowered by `(1 - rise)` of its height: the part a growing cage shows.
fn risen_mask(cage: Bounds<Pixels>, rise: f32) -> Bounds<Pixels> {
    let h = f32::from(cage.size.height);
    let cut = h * (1.0 - rise);
    Bounds::new(
        point(cage.origin.x, cage.origin.y + px(cut)),
        size(cage.size.width, px(h - cut)),
    )
}

/// The line's timings from one theme of the manifest, or `None` when it lacks a unit or a
/// conveyor. One chevron loop drives all six conveyors: the conveyor of unit 0 gives it.
fn build_line_spec(theme: &PerfThemeMeta) -> Option<LineSpec<6>> {
    let mut spec = LineSpec {
        belt_loop_s: theme.belt_by_index(0)?.anim.loop_s,
        core_loop_s: theme.core.anim.loop_s,
        unit_loop_s: [0.0; 6],
        travel_s: [0.0; 6],
        slots: [0; 6],
    };
    let per_unit = spec
        .unit_loop_s
        .iter_mut()
        .zip(spec.travel_s.iter_mut())
        .zip(spec.slots.iter_mut());
    for (idx, ((loop_s, travel_s), slots)) in (0u8..).zip(per_unit) {
        let belt = theme.belt_by_index(idx)?;
        *loop_s = theme.module_by_index(idx)?.anim.loop_s;
        *travel_s = belt.travel_s;
        *slots = belt.slots;
    }
    Some(spec)
}

/// The line's timings for the theme, built once per theme from the embedded manifest.
fn line_spec(dark: bool) -> Option<&'static LineSpec<6>> {
    static SPECS: OnceLock<[Option<LineSpec<6>>; 2]> = OnceLock::new();
    SPECS.get_or_init(|| [false, true].map(|dark| build_line_spec(perf_meta().theme(dark))))
        [usize::from(dark)]
    .as_ref()
}

#[cfg(test)]
mod tests {
    use super::super::nexus_perf::KEY_YC;
    use super::*;

    fn rects_overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
        let (ax0, ay0) = (f32::from(a.origin.x), f32::from(a.origin.y));
        let (ax1, ay1) = (ax0 + f32::from(a.size.width), ay0 + f32::from(a.size.height));
        let (bx0, by0) = (f32::from(b.origin.x), f32::from(b.origin.y));
        let (bx1, by1) = (bx0 + f32::from(b.size.width), by0 + f32::from(b.size.height));
        ax0 < bx1 && ax1 > bx0 && ay0 < by1 && ay1 > by0
    }

    #[test]
    fn diorama_rect_centres_the_core_and_keeps_three_to_two() {
        let core_u = perf_meta().link_to[0];
        // A wide page (the height caps the diorama) and a tall one (the width sets it).
        for (w, h, capped) in [(2400.0, 700.0, true), (942.0, 1300.0, false)] {
            let page = size(px(w), px(h));
            let (free_w, free_h) = free_stage(page);
            let r = diorama_rect(page, core_u);
            let c = project_uv(r, [core_u, SCENE_V]);
            assert!((f32::from(c.x) - free_w / 2.0).abs() < 1e-3, "{w}x{h}");
            assert!((f32::from(c.y) - free_h / 2.0).abs() < 1e-3, "{w}x{h}");
            let (dw, dh) = (f32::from(r.size.width), f32::from(r.size.height));
            assert!((dw / dh - 1.5).abs() < 1e-4, "{w}x{h}");
            if capped {
                assert!((dh - free_h * 1.10).abs() < 1e-3, "{w}x{h}");
            } else {
                assert!((dw - free_w * SCENE_SPAN).abs() < 1e-3, "{w}x{h}");
            }
        }
    }

    #[test]
    fn callout_hit_areas_clear_the_units_each_other_and_the_bar() {
        // Widest and tallest callout hit area: label, value and sub line.
        let (hit_w, hit_h) = (120.0_f32, 46.0_f32);
        let meta = perf_meta();
        let pages = [
            (942.0, 528.0),
            (1127.0, 580.0),
            (1293.0, 680.0),
            (1616.0, 740.0),
            (1720.0, 1000.0),
            (2400.0, 1300.0),
        ];
        for dark in [false, true] {
            let theme = meta.theme(dark);
            for (w, h) in pages {
                let page = size(px(w), px(h));
                let rect = diorama_rect(page, meta.link_to[0]);
                let units = SubsystemKind::ALL.map(|kind| {
                    let Some(unit) = theme.module_by_index(kind.index() as u8) else {
                        panic!("{} missing from perf_meta.json", kind.short_code());
                    };
                    compute_subrect_bounds(rect, unit.hitbox)
                });
                let areas = SubsystemKind::ALL.map(|kind| {
                    Bounds::new(callout_origin(kind, rect, page), size(px(hit_w), px(hit_h)))
                });
                for (ai, &area) in areas.iter().enumerate() {
                    let bottom = f32::from(area.origin.y) + hit_h;
                    assert!(bottom < h - BAR_H, "callout {ai} reaches the bar at {w}x{h}");
                    // The key's leader runs across the stage at `KEY_YC`: no callout touches it.
                    assert!(
                        f32::from(area.origin.y) >= KEY_YC + 6.0,
                        "callout {ai} stands in the leader's line at {w}x{h}"
                    );
                    for (ui, &unit) in units.iter().enumerate() {
                        assert!(
                            !rects_overlap(area, unit),
                            "callout {ai} overlaps unit {ui} at {w}x{h} (dark {dark})"
                        );
                    }
                    for (aj, &other) in areas.iter().enumerate().skip(ai + 1) {
                        assert!(
                            !rects_overlap(area, other),
                            "callouts {ai} and {aj} overlap at {w}x{h} (dark {dark})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn free_stage_leaves_the_inspector_and_the_bar() {
        assert_eq!(free_stage(size(px(1000.0), px(500.0))), (584.0, 460.0));
        assert_eq!(free_stage(size(px(100.0), px(50.0))), (32.0, 32.0));
    }

    #[test]
    fn link_light_fades_at_both_ends() {
        assert_eq!(link_alpha(0.0), 0.0);
        assert_eq!(link_alpha(1.0), 0.0);
        let edge = hub_line::LINK_EDGE;
        for phase in [edge, 0.3, 0.5, 0.7, 1.0 - edge] {
            assert!((link_alpha(phase) - 1.0).abs() < 1e-5, "{phase}");
        }
        assert!(link_alpha(edge / 2.0) < 1.0);
    }

    #[test]
    fn glide_reaches_its_target_and_holds_at_zero_dt() {
        assert_eq!(glide(0.0, 1.0, 1.0 / PARALLAX_RATE), 1.0);
        assert_eq!(glide(-0.5, 0.25, 2.0), 0.25);
        assert_eq!(glide(0.3, 1.0, 0.0), 0.3);
        let half = glide(0.0, 1.0, 0.5 / PARALLAX_RATE);
        assert!((half - 0.5).abs() < 1e-6);
    }

    #[test]
    fn pointer_pull_is_zero_at_the_middle_and_clamps_at_the_edges() {
        let viewport = size(px(1000.0), px(800.0));
        assert_eq!(pointer_pull(point(px(500.0), px(400.0)), viewport), [0.0, 0.0]);
        assert_eq!(pointer_pull(point(px(0.0), px(0.0)), viewport), [-1.0, -1.0]);
        assert_eq!(pointer_pull(point(px(1000.0), px(800.0)), viewport), [1.0, 1.0]);
        assert_eq!(pointer_pull(point(px(3000.0), px(-900.0)), viewport), [1.0, -1.0]);
        assert_eq!(pointer_pull(point(px(750.0), px(200.0)), viewport), [0.5, -0.5]);
        let flat = size(px(1000.0), px(0.0));
        assert_eq!(pointer_pull(point(px(10.0), px(10.0)), flat), [0.0, 0.0]);
    }

    #[test]
    fn shifted_moves_by_at_most_the_parallax_reach() {
        let rect = Bounds::new(point(px(10.0), px(20.0)), size(px(300.0), px(200.0)));
        let moved = shifted(rect, [1.0, 1.0]);
        assert_eq!(moved.origin, point(px(10.0 - PARALLAX_PX), px(20.0 - PARALLAX_PX * 0.5)));
        assert_eq!(moved.size, rect.size);
        assert_eq!(shifted(rect, [0.0, 0.0]), rect);
        for (x, y) in [(-1.0, -1.0), (0.5, -0.25), (-1.0, 1.0)] {
            let m = shifted(rect, [x, y]);
            let dx = f32::from(m.origin.x) - 10.0;
            let dy = f32::from(m.origin.y) - 20.0;
            assert!(dx.abs() <= PARALLAX_PX && dy.abs() <= PARALLAX_PX * 0.5);
        }
    }

    #[test]
    fn risen_mask_grows_from_the_foot() {
        let cage = Bounds::new(point(px(10.0), px(20.0)), size(px(40.0), px(100.0)));
        assert_eq!(risen_mask(cage, 1.0), cage);
        let grown = risen_mask(cage, 0.25);
        assert_eq!(grown.origin, point(px(10.0), px(95.0)));
        assert_eq!(grown.size, size(px(40.0), px(25.0)));
        let none = risen_mask(cage, 0.0);
        assert_eq!(f32::from(none.size.height), 0.0);
        assert_eq!(f32::from(none.origin.y), 120.0);
    }

    #[test]
    fn perf_line_spec_comes_from_the_manifest_in_both_themes() {
        for dark in [false, true] {
            let theme = perf_meta().theme(dark);
            let Some(spec) = build_line_spec(theme) else {
                panic!("perf_meta.json lacks a unit or a conveyor of the line (dark {dark})");
            };
            assert_eq!(spec.core_loop_s, theme.core.anim.loop_s);
            let per_unit = spec.unit_loop_s.iter().zip(&spec.travel_s).zip(&spec.slots);
            for (idx, ((&loop_s, &travel_s), &slots)) in (0u8..).zip(per_unit) {
                let unit = theme.module_by_index(idx);
                let (Some(unit), Some(belt)) = (unit, theme.belt_by_index(idx)) else {
                    panic!("unit {idx} missing from perf_meta.json");
                };
                assert_eq!(loop_s, unit.anim.loop_s, "unit {idx}");
                assert_eq!((travel_s, slots), (belt.travel_s, belt.slots), "unit {idx}");
                // One chevron loop drives every conveyor.
                assert_eq!(belt.anim.loop_s, spec.belt_loop_s, "unit {idx}");
            }
            assert!(line_spec(dark).is_some(), "the line has its timings (dark {dark})");
        }
    }

    #[test]
    fn perf_products_on_a_conveyor_paint_far_to_near() {
        let theme = perf_meta().theme(false);
        let Some(spec) = build_line_spec(theme) else {
            panic!("perf_meta.json lacks a unit or a conveyor of the line");
        };
        let mut line = Line::<6>::new();
        let mut toward = [false; 2];
        let mut pairs = 0;
        for _ in 0..600 {
            line.step(1.0 / 60.0, [1.0; 6], &spec);
            for kind in DIORAMA_DEPTH_ORDER {
                let u = kind.index() as u8;
                let Some(belt) = theme.belt_by_index(u) else {
                    panic!("{} has no conveyor in perf_meta.json", kind.short_code());
                };
                let near = runs_toward_viewer(belt);
                toward[usize::from(near)] = true;
                // Paint order of `push_conveyors`: `products` order, reversed toward the viewer.
                let mut ts: Vec<f32> = line.products(usize::from(u), belt.slots).collect();
                if near {
                    ts.reverse();
                }
                let v = |t: f32| belt.from[1] + (belt.to[1] - belt.from[1]) * t;
                assert!(ts.windows(2).all(|w| v(w[0]) <= v(w[1])), "{} {ts:?}", kind.short_code());
                pairs += ts.len().saturating_sub(1);
            }
        }
        assert!(pairs > 0, "products share a conveyor");
        assert_eq!(toward, [true, true], "conveyors run both toward and away from the viewer");
    }

    #[test]
    fn back_and_front_units_split_the_depth_order_and_conveyors_split_at_the_core() {
        let joined: Vec<SubsystemKind> = BACK.into_iter().chain(FRONT).collect();
        assert_eq!(joined, DIORAMA_DEPTH_ORDER);
        for dark in [false, true] {
            let theme = perf_meta().theme(dark);
            let side = |back: bool| -> Vec<SubsystemKind> {
                DIORAMA_DEPTH_ORDER
                    .into_iter()
                    .filter(|kind| {
                        theme
                            .belt_by_index(kind.index() as u8)
                            .is_some_and(|belt| belt.back == back)
                    })
                    .collect()
            };
            assert_eq!(side(true), [SubsystemKind::Cpu, SubsystemKind::Disk]);
            assert_eq!(
                side(false),
                [
                    SubsystemKind::Mem,
                    SubsystemKind::Power,
                    SubsystemKind::Gpu,
                    SubsystemKind::Net
                ]
            );
        }
    }
}
