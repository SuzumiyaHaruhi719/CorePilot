//! The production line runs at the display rate. Labels, leaders and hit targets
//! are a cached sibling; only a new hub pose or telemetry update rebuilds them.

use std::sync::{Arc, OnceLock};
use std::time::Instant;

use corepilot_theme::ef::focus::{self, FocusMark};
use corepilot_theme::ef::motion;
use corepilot_theme::ef::{Ef, EfCallout, EfText, ef_text, shape};
use corepilot_theme::{Lang, tf};
use gpui_kit::base::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Corners, CursorStyle, Div, Entity, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, RenderImage, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, canvas, div,
    fill, point, px, size,
};

use super::hub_line::{
    self, FrameStats, HubLine, HubLineSpec, LINK_DOT, LINK_LOOP_S, MAX_STEP_S, capture_running,
    link_alpha, stats_path,
};
use super::orbital_hub::{FocusPrism, OrbitalHubView};
use crate::app_model::CorePilotGlobal;
use crate::model_assets::{
    ModelAssetId, ModelCacheGlobal, OrbitalAnimMeta, OrbitalBeltMeta, OrbitalDioramaMeta,
    compute_subrect_bounds, orbital_meta, paint_anim_cell, paint_subrect_model_shifted,
    product_bounds, project_uv,
};

/// The lens (LC3): the line's state and the subscriptions that redraw it.
pub(super) struct HubLensView {
    hub: WeakEntity<OrbitalHubView>,
    line: HubLine,
    /// Where each relay link's light is on its way from mast to core (0..1), by module index, and
    /// how far the rings over the core have turned through their loop: they move while the line
    /// runs (as on the performance stage).
    link_phase: [f32; hub_line::UNITS],
    holo_phase: f32,
    /// Time of the line's last step; `None` while it rests.
    last: Option<Instant>,
    /// Running frames counted since the start of the current stats window, and that start (LC5).
    stats: FrameStats,
    /// Re-arm on deployment after the previous chamber evicted its textures.
    prefetch: bool,
    /// Whenever the hub notifies, its feed may have changed.
    _hub: Subscription,
    /// The line starts again when the window comes back to the front.
    _activation: Subscription,
}

impl HubLensView {
    pub(super) fn new(
        hub: &Entity<OrbitalHubView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            hub: hub.downgrade(),
            line: HubLine::new(),
            link_phase: [0.0; hub_line::UNITS],
            holo_phase: 0.0,
            last: None,
            stats: FrameStats::default(),
            prefetch: true,
            _hub: cx.observe(hub, |_, _, cx| cx.notify()),
            _activation: cx.observe_window_activation(window, |_, _, cx| cx.notify()),
        }
    }

    /// The line starts over with the deploy (L4): `HubLine::new()`, no last step.
    pub(super) fn reset_line(&mut self) {
        self.prefetch = true;
        self.line = HubLine::new();
        self.last = None;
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

impl Render for HubLensView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().absolute().inset_0();
        let Some(feed) = self.hub.upgrade().map(|hub| hub.read(cx).lens_feed().clone()) else {
            return root;
        };

        // The line (L4, LC3): while it runs it moves on by the time since its last step (at most
        // `MAX_STEP_S`, 0 on its first running frame) and asks for the next display frame, which
        // redraws this view only; at rest it keeps its place and asks for nothing.
        let running = hub_line::running(
            motion::motion_on(cx),
            feed.deployed,
            feed.retracting,
            feed.overlay_open,
            window.is_window_active() || capture_running(),
            corepilot_core::ui_visibility::ui_occluded(),
        );
        let meta = orbital_meta();
        let ran = match line_spec() {
            Some(spec) if running => {
                let now = cx.background_executor().now();
                let dt = self.last.map_or(0.0, |last| {
                    now.saturating_duration_since(last).as_secs_f32().min(MAX_STEP_S)
                });
                self.line.step(dt, feed.loads, spec);
                for (phase, &load) in self.link_phase.iter_mut().zip(&feed.loads) {
                    *phase = (*phase + dt * hub_line::rate(load) / LINK_LOOP_S).fract();
                }
                self.holo_phase = (self.holo_phase + dt / meta.holo.anim.loop_s).fract();
                self.last = Some(now);
                self.count_frame(now, cx);
                window.request_animation_frame();
                true
            }
            _ => {
                self.last = None;
                self.stats.reset();
                false
            }
        };

        // Prefetch all 36 diorama WebP layers (stills, ports, light, atlases, products) off-thread.
        if std::mem::take(&mut self.prefetch) {
            ModelCacheGlobal::prefetch(&ModelAssetId::ORBITAL_ALL, window, cx);
        }

        // The layers go strictly back to front (LA5): `back` up to the core's intake ports (steps
        // 1–9), the core's pulse (step 10), then `front`: DISK, GPU, the light without a body and
        // the marks (steps 11–13).
        let line = &self.line;
        let mut back = Vec::with_capacity(32);
        let mut front = Vec::with_capacity(12);
        if let Some(img) = ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalBase, window, cx) {
            back.push(LensLayer::Still {
                img,
                rect: meta.base.rect,
                dy: 0.0,
            });
        }
        let mut marks = Vec::with_capacity(4);
        for kind in FocusPrism::PAINTER_ORDER {
            let model = kind.model_index();
            let idx = usize::from(model);
            let Some(mod_meta) = meta.module_by_index(model) else {
                continue;
            };
            let dy = feed.lift[idx];
            // Sprite, then its motion cell on the row of the sprite drawn, with the same lift.
            let units = if kind.behind_core() {
                &mut back
            } else {
                &mut front
            };
            let mut row = 0;
            if let Some((img, used_active)) = module_sprite(model, feed.active[idx], window, cx) {
                let sub = if used_active {
                    mod_meta.active_rect
                } else {
                    mod_meta.idle_rect
                };
                units.push(LensLayer::Still { img, rect: sub, dy });
                row = u32::from(used_active);
            }
            let motion_id = ModelAssetId::OrbitalModuleAnim(model);
            let phase = line.unit_phase[idx];
            units.extend(anim_cell(motion_id, &mod_meta.anim, phase, row, dy, window, cx));
            let hb = compute_subrect_bounds(feed.rect, mod_meta.hitbox);
            marks.push((hb, feed.sel[idx]));
        }
        push_conveyors(&mut back, true, line, window, cx);
        let core = &meta.core;
        if let Some(img) = ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalCore, window, cx) {
            back.push(LensLayer::Still {
                img,
                rect: core.rect,
                dy: 0.0,
            });
        }
        let core_motion = ModelAssetId::OrbitalCoreAnim;
        back.extend(anim_cell(core_motion, &core.anim, line.core_phase, 0, 0.0, window, cx));
        push_conveyors(&mut back, false, line, window, cx);
        // The core's facing intake hoods, over the products that enter them (LA5 step 9).
        if let Some(img) =
            ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalCorePorts, window, cx)
        {
            back.push(LensLayer::Still {
                img,
                rect: core.ports_rect,
                dy: 0.0,
            });
        }
        // The light without a body (LA5 step 12, as on the performance stage): the relay links,
        // their lights while the line runs, the beam over the core and its turning rings. Rendered
        // with everything solid as a holdout, it goes over all of it.
        if let Some(img) = ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalLinks, window, cx)
        {
            front.push(LensLayer::Still {
                img,
                rect: meta.links.rect,
                dy: 0.0,
            });
        }
        if ran {
            let ef = Ef::dark();
            for kind in FocusPrism::PAINTER_ORDER {
                let model = kind.model_index();
                let Some(from) = meta.link_from_by_index(model) else {
                    continue;
                };
                let (to, t) = (meta.link_to, self.link_phase[usize::from(model)]);
                let mut color = ef.hue(kind.hue());
                color.a *= link_alpha(t);
                front.push(LensLayer::Light {
                    at: [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t],
                    color,
                });
            }
        }
        if let Some(img) = ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalHolo, window, cx) {
            front.push(LensLayer::Still {
                img,
                rect: meta.holo.rect,
                dy: 0.0,
            });
        }
        let rings = ModelAssetId::OrbitalHoloAnim;
        front.extend(anim_cell(rings, &meta.holo.anim, self.holo_phase, 0, 0.0, window, cx));

        let mark_color = Ef::of(cx).yellow_line;
        let lens_paint = |layers, marks| LensPaint {
            rect: feed.rect,
            layers,
            marks,
            mark_color,
        };
        // The pulse has an element of its own, mounted only while it is lit (LA5 step 10).
        let pulse = line.pulse();
        let lens_pulse = if pulse > 0.0 {
            ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalCorePulse, window, cx).map(|img| {
                let lit = LensLayer::Still {
                    img,
                    rect: core.pulse_rect,
                    dy: 0.0,
                };
                (lens_paint(vec![lit], Vec::new()), pulse)
            })
        } else {
            None
        };
        let lens_back = lens_paint(back, Vec::new());
        let lens_front = lens_paint(front, marks);

        // Lens content (O3, LA5): the diorama up to the core's intake ports, the core's pulse,
        // DISK and GPU with the module marks.
        root.child(
            div()
                .absolute()
                .inset_0()
                .opacity(feed.alpha)
                .child(lens_canvas(lens_back))
                .when_some(lens_pulse, |lens, (lit, pulse)| {
                    lens.child(
                        div()
                            .absolute()
                            .inset_0()
                            .opacity(pulse)
                            .child(lens_canvas(lit)),
                    )
                })
                .child(lens_canvas(lens_front)),
        )
    }
}

/// Keep the labels and keyboard/pointer targets together so the hit regions
/// follow the same projected frame as the text throughout deployment and sway.
pub(super) struct LensLabels {
    hub: WeakEntity<OrbitalHubView>,
    _hub: Subscription,
}

impl LensLabels {
    pub(super) fn new(hub: &Entity<OrbitalHubView>, cx: &mut Context<Self>) -> Self {
        Self {
            hub: hub.downgrade(),
            _hub: cx.observe(hub, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for LensLabels {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().absolute().inset_0();
        let Some(feed) = self.hub.upgrade().map(|hub| hub.read(cx).lens_feed().clone()) else {
            return root;
        };
        let meta = orbital_meta();
        let mut callouts = Vec::with_capacity(4);
        let mut module_hits = Vec::with_capacity(4);
        let mut callout_hits = Vec::with_capacity(4);
        for kind in FocusPrism::PAINTER_ORDER {
            let model = kind.model_index();
            let idx = usize::from(model);
            let Some(mod_meta) = meta.module_by_index(model) else {
                continue;
            };
            let dy = feed.lift[idx];
            let hb = compute_subrect_bounds(feed.rect, mod_meta.hitbox);
            let (anchor, block) = (feed.callout_anchor[idx], feed.callout_block[idx]);
            callouts.push(
                EfCallout::new(kind.title(), feed.callout_value[idx].clone())
                    .dark(true)
                    .hue(kind.hue())
                    .anchor(f32::from(anchor.x), f32::from(anchor.y) + dy)
                    .at(f32::from(block.origin.x), f32::from(block.origin.y)),
            );
            let (hit_id, callout_id) = kind.ids();
            module_hits.push(prism_target(hit_id, kind, hb, &self.hub, false, window, cx));
            callout_hits.push(prism_target(callout_id, kind, block, &self.hub, true, window, cx));
        }
        // What sits on the lens disc keeps the dark palette (W2 Revision C).
        let pinned = Ef::dark();
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let title = v_flex()
            .absolute()
            .left(px(0.0))
            .top(px(0.0))
            .w(px(2.0 * feed.title[0]))
            .h(px(2.0 * feed.title[1]))
            .items_center()
            .justify_center()
            .gap(px(2.0))
            .child(
                ef_text(
                    EfText::Section,
                    tf(lang, "COREPILOT 空间中枢", "COREPILOT HUB"),
                    pinned.ink,
                    cx,
                )
                .text_size(px(EfText::Section.size() * feed.title_k))
                .whitespace_nowrap(),
            )
            .child(
                ef_text(EfText::Label, feed.status.clone(), pinned.ink_secondary, cx)
                    .text_size(px(EfText::Label.size() * feed.title_k))
                    .whitespace_nowrap(),
            );

        root.child(
            div()
                .absolute()
                .inset_0()
                .opacity(feed.label_alpha)
                .children(callouts)
                .child(title),
        )
        .children(module_hits)
        .children(callout_hits)
    }
}

/// One image of the lens diorama, placed on its 960 × 960 canvas (52-hub-line.md LA5).
enum LensLayer {
    /// A still at sub rect `rect`, lifted `dy` px.
    Still {
        img: Arc<RenderImage>,
        rect: [f32; 4],
        dy: f32,
    },
    /// Cell `(frame, row)` of a working-motion atlas at `anim.rect`, lifted `dy` px with the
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
}

/// One canvas of the lens: its layers back to front, then the module corner marks (R1#24, #25,
/// #28; LA5).
struct LensPaint {
    rect: Bounds<Pixels>,
    layers: Vec<LensLayer>,
    /// (module hit box, selection amount).
    marks: Vec<(Bounds<Pixels>, f32)>,
    mark_color: Hsla,
}

fn lens_canvas(l: LensPaint) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint_lens(window, bounds, &l),
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn paint_lens(window: &mut Window, bounds: Bounds<Pixels>, l: &LensPaint) {
    let o = bounds.origin;
    let at = |b: Bounds<Pixels>| Bounds::new(b.origin + o, b.size);
    let rect = at(l.rect);
    for layer in &l.layers {
        match layer {
            LensLayer::Still { img, rect: sub, dy } => {
                paint_subrect_model_shifted(window, rect, *sub, *dy, Arc::clone(img));
            }
            LensLayer::Cell {
                img,
                anim,
                frame,
                row,
                dy,
            } => paint_anim_cell(window, rect, anim, *frame, *row, *dy, Arc::clone(img)),
            LensLayer::Product { img, belt, t } => {
                let b = product_bounds(rect, belt, *t);
                let _ = window.paint_image(b, b, Corners::default(), Arc::clone(img), 0, false);
            }
            LensLayer::Light { at, color } => {
                let c = project_uv(rect, *at);
                let r = LINK_DOT / 2.0;
                let dot = Bounds::new(
                    point(c.x - px(r), c.y - px(r)),
                    size(px(LINK_DOT), px(LINK_DOT)),
                );
                window.paint_quad(fill(dot, *color).corner_radii(Corners::all(px(r))));
            }
        }
    }
    for &(hb, t) in &l.marks {
        if t > 0.0 {
            shape::paint_corner_marks(window, at(hb), 10.0, 1.5, 12.0 - 8.0 * t, l.mark_color);
        }
    }
}

/// Sprite of module `model` and whether it is the active one: the active sprite when the module
/// is `active` and that sprite is decoded, else the idle one (W6).
fn module_sprite(
    model: u8,
    active: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<(Arc<RenderImage>, bool)> {
    let mut sprite = |active| {
        ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalModule(model, active), window, cx)
            .map(|img| (img, active))
    };
    if active {
        sprite(true).or_else(|| sprite(false))
    } else {
        sprite(false)
    }
}

/// Cell `(frame(phase, frames), row)` of atlas `id`, lifted `dy` px; `None` at frame 0, which
/// equals the still under it, and while the atlas is not decoded (L5, LA5).
fn anim_cell(
    id: ModelAssetId,
    anim: &'static OrbitalAnimMeta,
    phase: f32,
    row: u32,
    dy: f32,
    window: &mut Window,
    cx: &mut App,
) -> Option<LensLayer> {
    let frame = hub_line::frame(phase, anim.frames);
    if frame == 0 {
        return None;
    }
    ModelCacheGlobal::get_or_request(id, window, cx).map(|img| LensLayer::Cell {
        img,
        anim,
        frame,
        row,
        dy,
    })
}

/// True when a product further along `belt` stands nearer the viewer: its path runs down the
/// canvas (larger `v` is nearer, as in `PAINTER_ORDER`).
fn runs_toward_viewer(belt: &OrbitalBeltMeta) -> bool {
    belt.to[1] > belt.from[1]
}

/// The conveyors on one side of the core, each with its chevron cell, then the products riding
/// them, each conveyor's farthest first, then the conveyors' output ports (LA5 steps 3–5 when
/// `back`, 7–9 otherwise: strictly back to front, and products on one conveyor overlap). Products
/// keep their full size; neither they nor the ports are lifted.
fn push_conveyors(
    layers: &mut Vec<LensLayer>,
    back: bool,
    line: &HubLine,
    window: &mut Window,
    cx: &mut App,
) {
    let meta = orbital_meta();
    let belts = FocusPrism::PAINTER_ORDER.into_iter().filter_map(|kind| {
        let u = kind.model_index();
        meta.belt_by_index(u)
            .filter(|belt| belt.back == back)
            .map(|belt| (u, belt))
    });
    for (u, belt) in belts.clone() {
        if let Some(img) = ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalBelt(u), window, cx)
        {
            layers.push(LensLayer::Still {
                img,
                rect: belt.rect,
                dy: 0.0,
            });
        }
        let chevrons = ModelAssetId::OrbitalBeltAnim(u);
        layers.extend(anim_cell(chevrons, &belt.anim, line.belt_phase, 0, 0.0, window, cx));
    }
    for (u, belt) in belts.clone() {
        let mut riding = line.products(usize::from(u), belt.slots).peekable();
        if riding.peek().is_none() {
            continue;
        }
        if let Some(img) = ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalItem(u), window, cx)
        {
            // `products` gives the oldest (largest `t`) first: the farthest first unless the path
            // runs toward the viewer, where the newest is the farthest.
            let first = layers.len();
            layers.extend(riding.map(|t| LensLayer::Product {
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
        if let Some(img) = ModelCacheGlobal::get_or_request(ModelAssetId::OrbitalPort(u), window, cx)
        {
            layers.push(LensLayer::Still {
                img,
                rect: belt.port_rect,
                dy: 0.0,
            });
        }
    }
}

/// Transparent click target for a diorama module or its callout (R4, R6): hover lifts the module
/// through the hub, a click navigates as the module's key does. With `tab_stop` it is also a tab
/// stop with the `Inside` mark whose `Enter` / `Space` navigates the same way (R5 B15: one per
/// prism, its callout; the module targets stay pointer only).
fn prism_target(
    id: &'static str,
    kind: FocusPrism,
    b: Bounds<Pixels>,
    hub: &WeakEntity<OrbitalHubView>,
    tab_stop: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let hub = hub.clone();
    let target = div()
        .id(id)
        .absolute()
        .left(b.origin.x)
        .top(b.origin.y)
        .w(b.size.width)
        .h(b.size.height)
        .cursor(CursorStyle::PointingHand)
        .on_hover(move |hovered: &bool, _, cx| {
            let _ = hub.update(cx, |hub, cx| hub.hover_prism(kind, *hovered, cx));
        })
        .on_click(move |_, _, cx| {
            CorePilotGlobal::navigate(cx, kind.nav_target());
        });
    if !tab_stop {
        return target;
    }
    focus::focusable_with(
        target,
        id,
        true,
        FocusMark::Inside,
        move |_, cx| CorePilotGlobal::navigate(cx, kind.nav_target()),
        window,
        cx,
    )
}

/// The line's timings from the manifest, or `None` when it lacks a unit or a conveyor. One chevron
/// loop drives all four conveyors: the conveyor of unit 0 gives it.
fn build_line_spec(meta: &OrbitalDioramaMeta) -> Option<HubLineSpec> {
    let mut spec = HubLineSpec {
        belt_loop_s: meta.belt_by_index(0)?.anim.loop_s,
        core_loop_s: meta.core.anim.loop_s,
        unit_loop_s: [0.0; hub_line::UNITS],
        travel_s: [0.0; hub_line::UNITS],
        slots: [0; hub_line::UNITS],
    };
    let per_unit = spec
        .unit_loop_s
        .iter_mut()
        .zip(spec.travel_s.iter_mut())
        .zip(spec.slots.iter_mut());
    for (idx, ((loop_s, travel_s), slots)) in (0u8..).zip(per_unit) {
        let belt = meta.belt_by_index(idx)?;
        *loop_s = meta.module_by_index(idx)?.anim.loop_s;
        *travel_s = belt.travel_s;
        *slots = belt.slots;
    }
    Some(spec)
}

/// The line's timings, built once from the embedded manifest (L4).
fn line_spec() -> Option<&'static HubLineSpec> {
    static SPEC: OnceLock<Option<HubLineSpec>> = OnceLock::new();
    SPEC.get_or_init(|| build_line_spec(orbital_meta())).as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbital_hub_line_spec_comes_from_the_manifest() {
        let meta = orbital_meta();
        let Some(spec) = build_line_spec(meta) else {
            panic!("orbital_meta.json lacks a unit or a conveyor of the line");
        };
        assert_eq!(spec.core_loop_s, meta.core.anim.loop_s);
        let per_unit = spec.unit_loop_s.iter().zip(&spec.travel_s).zip(&spec.slots);
        for (idx, ((&loop_s, &travel_s), &slots)) in (0u8..).zip(per_unit) {
            let (Some(module), Some(belt)) = (meta.module_by_index(idx), meta.belt_by_index(idx))
            else {
                panic!("unit {idx} missing from orbital_meta.json");
            };
            assert_eq!(loop_s, module.anim.loop_s, "unit {idx}");
            assert_eq!((travel_s, slots), (belt.travel_s, belt.slots), "unit {idx}");
            // One chevron loop drives every conveyor.
            assert_eq!(belt.anim.loop_s, spec.belt_loop_s, "unit {idx}");
        }
        assert!(line_spec().is_some(), "the line has its timings");
    }

    #[test]
    fn orbital_hub_products_on_a_conveyor_paint_far_to_near() {
        let meta = orbital_meta();
        let Some(spec) = build_line_spec(meta) else {
            panic!("orbital_meta.json lacks a unit or a conveyor of the line");
        };
        let mut line = HubLine::new();
        let mut toward = [false; 2];
        let mut pairs = 0;
        for _ in 0..600 {
            line.step(1.0 / 60.0, [1.0; hub_line::UNITS], &spec);
            for kind in FocusPrism::PAINTER_ORDER {
                let u = kind.model_index();
                let Some(belt) = meta.belt_by_index(u) else {
                    panic!("{} has no conveyor in orbital_meta.json", kind.title());
                };
                let near = runs_toward_viewer(belt);
                toward[usize::from(near)] = true;
                // Paint order of `push_conveyors`: `products` order, reversed toward the viewer.
                let mut ts: Vec<f32> = line.products(usize::from(u), belt.slots).collect();
                if near {
                    ts.reverse();
                }
                let v = |t: f32| belt.from[1] + (belt.to[1] - belt.from[1]) * t;
                assert!(ts.windows(2).all(|w| v(w[0]) <= v(w[1])), "{} {ts:?}", kind.title());
                pairs += ts.len().saturating_sub(1);
            }
        }
        assert!(pairs > 0, "products share a conveyor");
        assert_eq!(toward, [true, true], "conveyors run both toward and away from the viewer");
    }
}
