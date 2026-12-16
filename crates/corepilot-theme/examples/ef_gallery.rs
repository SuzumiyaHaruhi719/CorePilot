//! Visual test gallery of the `corepilot_theme::ef` design system. Dev-only example, never shipped.
//!
//! `cargo run -p corepilot-theme --example ef_gallery -- --theme dark|light --page 1..=5`
//!
//! Pages: 1 surface + header, 2 nav + button, 3 control + field, 4 data, 5 chart + overlay + flow.
//! Sample data is fixed, every handler is a no-op and selected/on states are constants, so each
//! run renders the same frame.

use std::sync::Arc;

use corepilot_theme::ef::motion::ParallaxTracker;
use corepilot_theme::ef::surface::EfWell;
use corepilot_theme::ef::{
    BadgeKind, ButtonKind, ButtonSize, ChipKind, Ef, EfAvatar, EfAvatarSwitcher, EfBadge,
    EfBracketTitle, EfBreadcrumb, EfButton, EfCallout, EfCells, EfChamberHeader, EfChartFrame,
    EfCheckbox, EfChip, EfColumn, EfConfirmBar, EfCornerBrackets, EfDataBand, EfDialog, EfDivider,
    EfDropdown, EfEmpty, EfFlowLane, EfFlowLink, EfFlowNode, EfGauge, EfGhost, EfHatch,
    EfHazardBanner, EfHeroPlate, EfHue, EfIconButton, EfInput, EfKeyValue, EfKeycap, EfMenu,
    EfMenuItem, EfMicroTag, EfNumeral, EfPager, EfPanel, EfPill, EfPlate, EfProgress, EfRailItem,
    EfReadout, EfScrim, EfSectionTitle, EfSegmented, EfSeries, EfSideRail, EfSlider, EfSparkline,
    EfStage, EfStat, EfStepper, EfSwatch, EfTab, EfTableHead, EfTableRow, EfTabs, EfTagPair,
    EfText, EfTickRing, EfToast, EfToggle, EfTone, EfTooltip, EfTriStrip, FlowState,
    IconButtonKind, PillKind, PlateSize, ProgressKind, RailEdge, StageKind, TabsKind, ef_text,
    tooltip,
};
use corepilot_theme::{
    EndfieldIcon, EndfieldMode, FxTier, Lang, apply_mode, endfield_icon, init_theme,
};
use gpui_kit::base::{ReduceMotionPreference, set_reduce_motion_preference};
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, QuitMode, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, px, size,
};

const PAGES: usize = 5;

const CPU_LOAD: [f32; 24] = [
    32.0, 35.0, 41.0, 38.0, 44.0, 52.0, 48.0, 55.0, 61.0, 58.0, 64.0, 70.0, 66.0, 62.0, 57.0,
    60.0, 68.0, 74.0, 71.0, 65.0, 59.0, 63.0, 67.0, 62.0,
];
const GPU_LOAD: [f32; 24] = [
    78.0, 80.0, 83.0, 81.0, 85.0, 88.0, 86.0, 90.0, 92.0, 89.0, 87.0, 91.0, 94.0, 93.0, 90.0,
    88.0, 86.0, 89.0, 92.0, 95.0, 93.0, 90.0, 91.0, 94.0,
];
const NET_LOAD: [f32; 16] = [
    5.0, 12.0, 8.0, 20.0, 35.0, 28.0, 42.0, 30.0, 22.0, 48.0, 40.0, 55.0, 38.0, 26.0, 18.0, 24.0,
];
const CORE_LOAD: [f32; 16] = [
    0.42, 0.65, 0.18, 0.91, 0.33, 0.57, 0.74, 0.12, 0.86, 0.49, 0.27, 0.68, 0.95, 0.38, 0.52, 0.21,
];
const TABLE: [(&str, &str, &str, &str); 3] = [
    ("4120", "chrome.exe", "12.4", "1.2 GB"),
    ("8836", "cs2.exe", "38.0", "3.4 GB"),
    ("612", "svchost.exe", "0.3", "24 MB"),
];

fn main() {
    let (mode, page) = parse_args();
    gpui_kit::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            // Same order as the app boot in `corepilot-ui/src/main.rs`.
            gpui_kit::init(cx);
            init_theme(cx);
            apply_mode(mode, cx);
            cx.set_global(Lang::Zh);
            cx.set_global(FxTier::Tactical);
            set_reduce_motion_preference(ReduceMotionPreference::Allow, cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(
                    None,
                    size(px(1360.0), px(860.0)),
                    cx,
                )),
                titlebar: Some(TitlebarOptions {
                    title: Some("ef gallery".into()),
                    ..Default::default()
                }),
                window_background: WindowBackgroundAppearance::Opaque,
                ..Default::default()
            };
            if let Err(err) = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Gallery::new(page, window, cx))
            }) {
                eprintln!("ef gallery: cannot open the window: {err:#}");
                cx.quit();
            }
        });
}

/// `--theme dark|light` (also `obsidian|alabaster`) and `--page N`, as `--key value` or `--key=value`.
fn parse_args() -> (EndfieldMode, usize) {
    let mut mode = EndfieldMode::Obsidian;
    let mut page = 1;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((key, value)) => (key.to_owned(), Some(value.to_owned())),
            None => (arg, None),
        };
        match key.as_str() {
            "--theme" => match inline.or_else(|| args.next()).as_deref() {
                Some("light" | "alabaster") => mode = EndfieldMode::Alabaster,
                Some("dark" | "obsidian") => mode = EndfieldMode::Obsidian,
                other => eprintln!("ef gallery: unknown theme {other:?}, using dark"),
            },
            "--page" => {
                page = inline
                    .or_else(|| args.next())
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, PAGES);
            }
            _ => eprintln!("ef gallery: ignoring argument {key}"),
        }
    }
    (mode, page)
}

struct Gallery {
    page: usize,
    search: Entity<InputState>,
    name: Entity<InputState>,
}

impl Gallery {
    fn new(page: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            page,
            search: cx.new(|cx| InputState::new(window, cx)),
            name: cx.new(|cx| InputState::new(window, cx)),
        }
    }
}

impl Render for Gallery {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ef = Ef::of(cx);
        let groups = match self.page {
            1 => page_surface(cx),
            2 => page_nav(cx),
            3 => page_control(&self.search, &self.name, cx),
            4 => page_data(cx),
            _ => page_chart(cx),
        };
        EfStage::new(StageKind::Field)
            .child(ParallaxTracker::new("ef-gallery-parallax"))
            .child(
                div()
                    .id("ef-gallery-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .p(px(24.0))
                            .gap(px(16.0))
                            .text_color(ef.ink)
                            .children(groups),
                    ),
            )
    }
}

// Handlers: the gallery is static, every interaction is a no-op.

fn on_click_noop(_: &ClickEvent, _: &mut Window, _: &mut App) {}

fn on_index_noop(_: usize, _: &mut Window, _: &mut App) {}

fn on_bool_noop(_: bool, _: &mut Window, _: &mut App) {}

fn on_f32_noop(_: f32, _: &mut Window, _: &mut App) {}

// Layout helpers.

/// Labelled group: section title naming the components, then the samples in a wrapping row.
fn group(
    index: &'static str,
    title: &'static str,
    tag: &'static str,
    items: Vec<AnyElement>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(12.0))
        .child(EfSectionTitle::new(title).tag(tag).index(index))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(16.0))
                .children(items),
        )
        .into_any_element()
}

fn caption(text: &'static str, cx: &App) -> Div {
    ef_text(EfText::Caption, text, Ef::of(cx).ink_secondary, cx)
}

fn body(text: &'static str, cx: &App) -> Div {
    ef_text(EfText::Body, text, Ef::of(cx).ink_body, cx)
}

/// Content-sized specimen with a caption.
fn spec(text: &'static str, el: impl IntoElement, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(6.0))
        .child(caption(text, cx))
        .child(el)
        .into_any_element()
}

/// Fixed-width specimen; the sample stretches to `width`.
fn spec_w(text: &'static str, width: f32, el: impl IntoElement, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .w(px(width))
        .gap(px(6.0))
        .child(caption(text, cx))
        .child(el)
        .into_any_element()
}

/// Full-row specimen.
fn wide(text: &'static str, el: impl IntoElement, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(6.0))
        .child(caption(text, cx))
        .child(el)
        .into_any_element()
}

/// Fixed-size box for samples that fill their parent.
fn sized(w: f32, h: f32) -> Div {
    div().w(px(w)).h(px(h))
}

/// Relative clipped box for absolutely positioned samples.
fn stage_box(w: f32, h: f32) -> Div {
    sized(w, h).relative().overflow_hidden()
}

fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(px(12.0))
}

fn column(gap: f32) -> Div {
    div().flex().flex_col().items_start().gap(px(gap))
}

fn opts(items: &[&'static str]) -> Vec<SharedString> {
    items.iter().copied().map(SharedString::new_static).collect()
}

fn id(prefix: &str, key: &str) -> SharedString {
    format!("{prefix}-{key}").into()
}

// Page 1: surface + header.

fn page_surface(cx: &App) -> Vec<AnyElement> {
    let ef = Ef::of(cx);
    let header = group(
        "01",
        "EfChamberHeader / EfSectionTitle / EfBracketTitle",
        "HEADER",
        vec![
            wide(
                "EfChamberHeader: crumbs, code, subtitle, counter, back, action",
                EfChamberHeader::new("p1-chamber", "进程总览")
                    .crumbs(["COREPILOT", "NEXUS", "PROCESSES"])
                    .code("NXS-02")
                    .subtitle("PROCESS OVERVIEW")
                    .counter("815")
                    .back(on_click_noop)
                    .action(
                        EfButton::new("p1-chamber-refresh", "刷新", ButtonKind::Secondary)
                            .size(ButtonSize::Small)
                            .icon(EndfieldIcon::Refresh)
                            .on_click(on_click_noop),
                    ),
                cx,
            ),
            spec_w(
                "EfSectionTitle: tag, index, action",
                620.0,
                EfSectionTitle::new("核心频率").tag("CCD0").index("02").action(
                    EfIconButton::new("p1-section-action", EndfieldIcon::Settings, IconButtonKind::Dark)
                        .on_click(on_click_noop),
                ),
                cx,
            ),
            spec_w("EfSectionTitle: plain", 620.0, EfSectionTitle::new("功耗限制"), cx),
            spec("EfBracketTitle", EfBracketTitle::new("SENSORS"), cx),
        ],
    );

    let surface = group(
        "02",
        "EfPanel / EfWell / EfHeroPlate",
        "SURFACE",
        vec![
            spec_w(
                "EfPanel: title + code",
                260.0,
                EfPanel::new()
                    .title("运行状态")
                    .code("SYS-01")
                    .child(body("带标题带的面板。", cx)),
                cx,
            ),
            spec_w(
                "EfPanel: no title band",
                220.0,
                EfPanel::new().child(body("无标题带的面板。", cx)),
                cx,
            ),
            spec_w(
                "EfPanel: title + flush",
                200.0,
                EfPanel::new().title("贴边").flush().child(body("FLUSH BODY", cx)),
                cx,
            ),
            spec_w("EfWell", 200.0, EfWell::new().child(body("凹槽内容。", cx)), cx),
            spec_w(
                "EfHeroPlate: value, unit, tag, child",
                380.0,
                EfHeroPlate::new("p1-hero", "CPU 频率")
                    .value("4.85")
                    .unit("GHz")
                    .tag("BOOST")
                    .child(EfChip::new("p1-hero-chip", "X3D", ChipKind::Code)),
                cx,
            ),
        ],
    );

    let plate = |text: &'static str, el: EfPlate| spec_w(text, 416.0, el, cx);
    let plates = group(
        "03",
        "EfPlate",
        "PLATE",
        vec![
            column(10.0)
                .child(plate(
                    "Standard: sub + EfToggle",
                    EfPlate::new("p1-plate-1", "性能模式")
                        .sub("PERFORMANCE MODE")
                        .cluster(EfToggle::new("p1-plate-1-toggle", true).on_change(on_bool_noop))
                        .index(0),
                ))
                .child(plate(
                    "Compact: micro, leading icon, EfSegmented",
                    EfPlate::new("p1-plate-2", "功耗档位")
                        .size(PlateSize::Compact)
                        .micro("PWR-02")
                        .leading(endfield_icon(EndfieldIcon::Bolt, 16.0, ef.plate_icon))
                        .cluster(
                            EfSegmented::new("p1-plate-2-seg", opts(&["ECO", "BAL", "MAX"]), 1)
                                .on_change(on_index_noop),
                        )
                        .index(1),
                ))
                .child(plate(
                    "Tall: sub, EfButton Secondary, nav",
                    EfPlate::new("p1-plate-3", "风扇校准")
                        .sub("FAN CALIBRATION")
                        .size(PlateSize::Tall)
                        .cluster(
                            EfButton::new("p1-plate-3-btn", "校准", ButtonKind::Secondary)
                                .size(ButtonSize::Small)
                                .on_click(on_click_noop),
                        )
                        .nav(on_click_noop)
                        .index(2),
                ))
                .into_any_element(),
            column(10.0)
                .child(plate(
                    "tone Ok",
                    EfPlate::new("p1-plate-4", "传感器服务")
                        .sub("SENSORD ONLINE")
                        .tone(EfTone::Ok)
                        .index(3),
                ))
                .child(plate(
                    "tone Notice",
                    EfPlate::new("p1-plate-5", "温度偏高")
                        .sub("CPU 86°C")
                        .tone(EfTone::Notice)
                        .index(4),
                ))
                .child(plate(
                    "tone Danger",
                    EfPlate::new("p1-plate-6", "驱动未签名")
                        .sub("PAWNIO BLOCKED")
                        .tone(EfTone::Danger)
                        .index(5),
                ))
                .into_any_element(),
            column(10.0)
                .child(plate(
                    "disabled",
                    EfPlate::new("p1-plate-7", "超频")
                        .sub("LOCKED BY BIOS")
                        .cluster(EfToggle::new("p1-plate-7-toggle", false).disabled(true))
                        .disabled(true)
                        .index(6),
                ))
                .child(plate(
                    "nav only",
                    EfPlate::new("p1-plate-8", "进程列表").nav(on_click_noop).index(7),
                ))
                .child(plate(
                    "two-control cluster",
                    EfPlate::new("p1-plate-9", "曲线偏移")
                        .sub("CURVE OFFSET")
                        .cluster(
                            EfStepper::new("p1-plate-9-step", "-15")
                                .on_dec(on_click_noop)
                                .on_inc(on_click_noop),
                        )
                        .cluster(EfToggle::new("p1-plate-9-toggle", false).on_change(on_bool_noop))
                        .index(8),
                ))
                .into_any_element(),
        ],
    );

    let misc = group(
        "04",
        "EfStage / EfGhost / EfDivider / EfHatch / EfTriStrip / EfMicroTag",
        "MISC",
        vec![
            spec("EfStage Field", sized(180.0, 72.0).child(EfStage::new(StageKind::Field)), cx),
            spec(
                "EfStage Studio + ghost",
                sized(180.0, 72.0).child(EfStage::new(StageKind::Studio).ghost("STU")),
                cx,
            ),
            spec(
                "EfStage Blueprint",
                sized(180.0, 72.0).child(EfStage::new(StageKind::Blueprint)),
                cx,
            ),
            spec(
                "EfStage Contour",
                sized(180.0, 72.0).child(EfStage::new(StageKind::Contour)),
                cx,
            ),
            spec(
                "EfGhost",
                stage_box(360.0, 140.0).bg(ef.surface).child(EfGhost::new("NEXUS")),
                cx,
            ),
            spec_w("EfDivider: horizontal fill", 200.0, EfDivider::new(), cx),
            spec("EfDivider: horizontal length 120", EfDivider::new().length(120.0), cx),
            spec(
                "EfDivider: vertical fill / length 32",
                div()
                    .flex()
                    .h(px(48.0))
                    .gap(px(16.0))
                    .child(EfDivider::new().vertical())
                    .child(EfDivider::new().vertical().length(32.0)),
                cx,
            ),
            spec("EfHatch: light", sized(160.0, 72.0).child(EfHatch::new()), cx),
            spec(
                "EfHatch: dark + child",
                sized(160.0, 72.0).child(
                    EfHatch::new()
                        .dark(true)
                        .child(ef_text(EfText::Label, "RESERVED", ef.ink_secondary, cx)),
                ),
                cx,
            ),
            spec("EfTriStrip", EfTriStrip::new(160.0), cx),
            spec("EfMicroTag", EfMicroTag::new("MOD-01"), cx),
        ],
    );

    vec![header, surface, plates, misc]
}

// Page 2: nav + button.

fn rail_items() -> Vec<EfRailItem> {
    vec![
        EfRailItem::new(EndfieldIcon::Nexus, "总览"),
        EfRailItem::new(EndfieldIcon::Processes, "进程"),
        EfRailItem::new(EndfieldIcon::Fan, "风扇"),
    ]
}

fn button_column(key: &'static str, text: &'static str, kind: ButtonKind, cx: &App) -> AnyElement {
    let bid = |size: &str| id(&format!("p2-btn-{key}"), size);
    spec(
        text,
        column(8.0)
            .child(
                EfButton::new(bid("s"), "小号", kind)
                    .size(ButtonSize::Small)
                    .on_click(on_click_noop),
            )
            .child(EfButton::new(bid("r"), "常规", kind).on_click(on_click_noop))
            .child(
                EfButton::new(bid("l"), "大号", kind)
                    .size(ButtonSize::Large)
                    .on_click(on_click_noop),
            )
            .child(
                EfButton::new(bid("icon"), "刷新", kind)
                    .icon(EndfieldIcon::Refresh)
                    .on_click(on_click_noop),
            )
            .child(EfButton::new(bid("disabled"), "禁用", kind).disabled(true))
            .child(EfButton::new(bid("busy"), "处理中", kind).busy(true)),
        cx,
    )
}

fn icon_button_row(prefix: &'static str, big: bool) -> Div {
    let kinds = [
        (IconButtonKind::Dark, EndfieldIcon::Settings, "dark"),
        (IconButtonKind::On, EndfieldIcon::Power, "on"),
        (IconButtonKind::Light, EndfieldIcon::Sun, "light"),
        (IconButtonKind::Back, EndfieldIcon::ChevronLeft, "back"),
        (IconButtonKind::Close, EndfieldIcon::Close, "close"),
    ];
    row().children(kinds.into_iter().map(|(kind, icon, key)| {
        let button = EfIconButton::new(id(prefix, key), icon, kind).on_click(on_click_noop);
        if big { button.big() } else { button }
    }))
}

fn page_nav(cx: &App) -> Vec<AnyElement> {
    let tabs = group(
        "01",
        "EfTabs / EfTab",
        "TABS",
        vec![
            wide(
                "EfTabs Wedge: icons, badge, disabled tab, keycaps Q / E",
                EfTabs::new(
                    "p2-tabs-wedge",
                    TabsKind::Wedge,
                    vec![
                        EfTab::new("总览").icon(EndfieldIcon::Nexus),
                        EfTab::new("进程").icon(EndfieldIcon::Processes).badge("12"),
                        EfTab::new("服务").icon(EndfieldIcon::Services),
                        EfTab::new("锁定").icon(EndfieldIcon::Lock).disabled(true),
                    ],
                    1,
                )
                .keycaps("Q", "E")
                .on_select(on_index_noop),
                cx,
            ),
            spec(
                "EfTabs Capsule",
                EfTabs::new(
                    "p2-tabs-capsule",
                    TabsKind::Capsule,
                    vec![EfTab::new("全部"), EfTab::new("游戏"), EfTab::new("后台")],
                    0,
                )
                .on_select(on_index_noop),
                cx,
            ),
            spec(
                "EfTabs Block",
                EfTabs::new(
                    "p2-tabs-block",
                    TabsKind::Block,
                    vec![EfTab::new("1H"), EfTab::new("24H"), EfTab::new("7D")],
                    2,
                )
                .on_select(on_index_noop),
                cx,
            ),
        ],
    );

    let nav = group(
        "02",
        "EfAvatarSwitcher / EfSideRail / EfKeycap / EfBreadcrumb / EfPager",
        "NAV",
        vec![
            spec(
                "EfAvatarSwitcher: third locked",
                EfAvatarSwitcher::new(
                    "p2-avatars",
                    vec![
                        EfAvatar::new(EndfieldIcon::Cpu, "C-01", "处理器"),
                        EfAvatar::new(EndfieldIcon::Gpu, "G-02", "显卡"),
                        EfAvatar::new(EndfieldIcon::Smu, "S-03", "SMU").locked(true),
                    ],
                    0,
                )
                .on_select(on_index_noop),
                cx,
            ),
            spec(
                "EfSideRail Left",
                sized(64.0, 200.0).child(
                    EfSideRail::new("p2-rail-left", RailEdge::Left, rail_items(), 1)
                        .on_select(on_index_noop),
                ),
                cx,
            ),
            spec(
                "EfSideRail Right",
                sized(64.0, 200.0).child(
                    EfSideRail::new("p2-rail-right", RailEdge::Right, rail_items(), 0)
                        .on_select(on_index_noop),
                ),
                cx,
            ),
            spec(
                "EfKeycap",
                row()
                    .child(EfKeycap::new("ESC"))
                    .child(EfKeycap::new("TAB"))
                    .child(EfKeycap::new("CTRL"))
                    .child(EfKeycap::new("Q")),
                cx,
            ),
            spec(
                "EfBreadcrumb",
                EfBreadcrumb::new(["COREPILOT", "HARDWARE", "CPU"]),
                cx,
            ),
            spec(
                "EfPager: first / middle / last of 5",
                column(8.0)
                    .child(EfPager::new("p2-pager-first", 0, 5).on_change(on_index_noop))
                    .child(EfPager::new("p2-pager-mid", 2, 5).on_change(on_index_noop))
                    .child(EfPager::new("p2-pager-last", 4, 5).on_change(on_index_noop)),
                cx,
            ),
        ],
    );

    let buttons = group(
        "03",
        "EfButton",
        "BUTTON",
        vec![
            button_column("primary", "Primary: S / R / L / icon / disabled / busy", ButtonKind::Primary, cx),
            button_column("secondary", "Secondary", ButtonKind::Secondary, cx),
            button_column("light", "Light", ButtonKind::Light, cx),
            button_column("danger", "Danger", ButtonKind::Danger, cx),
            button_column("text", "Text", ButtonKind::Text, cx),
            spec_w(
                "full_width",
                320.0,
                EfButton::new("p2-btn-full", "全宽按钮", ButtonKind::Primary)
                    .full_width()
                    .on_click(on_click_noop),
                cx,
            ),
        ],
    );

    let icons = group(
        "04",
        "EfIconButton / EfPill",
        "ICON + PILL",
        vec![
            spec(
                "EfIconButton: Dark / On / Light / Back / Close",
                icon_button_row("p2-icon", false),
                cx,
            ),
            spec("EfIconButton: big", icon_button_row("p2-icon-big", true), cx),
            spec(
                "EfIconButton: disabled / tooltip",
                row()
                    .child(
                        EfIconButton::new("p2-icon-disabled", EndfieldIcon::Trash, IconButtonKind::Dark)
                            .disabled(true),
                    )
                    .child(
                        EfIconButton::new("p2-icon-tooltip", EndfieldIcon::Settings, IconButtonKind::Dark)
                            .tooltip("设置")
                            .on_click(on_click_noop),
                    ),
                cx,
            ),
            spec(
                "EfPill: Confirm / Cancel / Danger",
                row()
                    .child(
                        EfPill::new("p2-pill-confirm", "确认", EndfieldIcon::Check, PillKind::Confirm)
                            .on_click(on_click_noop),
                    )
                    .child(
                        EfPill::new("p2-pill-cancel", "取消", EndfieldIcon::Close, PillKind::Cancel)
                            .on_click(on_click_noop),
                    )
                    .child(
                        EfPill::new("p2-pill-danger", "删除", EndfieldIcon::Trash, PillKind::Danger)
                            .on_click(on_click_noop),
                    ),
                cx,
            ),
        ],
    );

    vec![tabs, nav, buttons, icons]
}

// Page 3: control + field.

fn page_control(
    search: &Entity<InputState>,
    name: &Entity<InputState>,
    cx: &App,
) -> Vec<AnyElement> {
    let ef = Ef::of(cx);
    let toggles = group(
        "01",
        "EfToggle / EfSegmented",
        "SWITCH",
        vec![
            spec(
                "EfToggle: on / off",
                row()
                    .child(EfToggle::new("p3-toggle-on", true).on_change(on_bool_noop))
                    .child(EfToggle::new("p3-toggle-off", false).on_change(on_bool_noop)),
                cx,
            ),
            spec(
                "EfToggle: labels 开 / 关, AUTO / MANUAL",
                row()
                    .child(
                        EfToggle::new("p3-toggle-cjk", true)
                            .labels("开", "关")
                            .on_change(on_bool_noop),
                    )
                    .child(
                        EfToggle::new("p3-toggle-auto", false)
                            .labels("AUTO", "MANUAL")
                            .on_change(on_bool_noop),
                    ),
                cx,
            ),
            spec(
                "EfToggle: disabled on / off",
                row()
                    .child(EfToggle::new("p3-toggle-dis-on", true).disabled(true))
                    .child(EfToggle::new("p3-toggle-dis-off", false).disabled(true)),
                cx,
            ),
            spec(
                "EfSegmented: 2 options",
                EfSegmented::new("p3-seg-2", opts(&["开启", "关闭"]), 0).on_change(on_index_noop),
                cx,
            ),
            spec(
                "EfSegmented: 3 options",
                EfSegmented::new("p3-seg-3", opts(&["ECO", "BAL", "MAX"]), 1)
                    .on_change(on_index_noop),
                cx,
            ),
            spec(
                "EfSegmented: 5 options, width 360",
                EfSegmented::new("p3-seg-5", opts(&["25%", "50%", "75%", "90%", "100%"]), 3)
                    .width(360.0)
                    .on_change(on_index_noop),
                cx,
            ),
            spec(
                "EfSegmented: yellow",
                EfSegmented::new("p3-seg-yellow", opts(&["静音", "平衡", "性能"]), 2)
                    .yellow()
                    .on_change(on_index_noop),
                cx,
            ),
            spec(
                "EfSegmented: disabled",
                EfSegmented::new("p3-seg-disabled", opts(&["ECO", "BAL", "MAX"]), 0).disabled(true),
                cx,
            ),
        ],
    );

    let sliders = group(
        "02",
        "EfSlider",
        "SLIDER",
        vec![
            spec(
                "EfSlider: ticks 11, readout, width 360",
                EfSlider::new("p3-slider", 62.0, 0.0, 100.0)
                    .step(1.0)
                    .ticks(11)
                    .readout("62%")
                    .width(360.0)
                    .on_change(on_f32_noop)
                    .on_commit(on_f32_noop),
                cx,
            ),
            spec_w(
                "EfSlider: on_plate inside an EfPlate",
                520.0,
                EfPlate::new("p3-slider-plate", "风扇偏移")
                    .sub("FAN OFFSET")
                    .cluster(
                        EfSlider::new("p3-slider-on-plate", 40.0, 0.0, 100.0)
                            .readout("40%")
                            .width(220.0)
                            .on_plate(true)
                            .on_change(on_f32_noop),
                    ),
                cx,
            ),
            spec(
                "EfSlider: disabled",
                EfSlider::new("p3-slider-disabled", 25.0, 0.0, 100.0)
                    .width(240.0)
                    .disabled(true),
                cx,
            ),
        ],
    );

    let small = group(
        "03",
        "EfCheckbox / EfStepper / EfSwatch / EfReadout",
        "CONTROL",
        vec![
            spec(
                "EfCheckbox: checked / unchecked / disabled / bare",
                column(8.0)
                    .child(
                        EfCheckbox::new("p3-check-on", true)
                            .label("开机自启")
                            .on_change(on_bool_noop),
                    )
                    .child(
                        EfCheckbox::new("p3-check-off", false)
                            .label("最小化到托盘")
                            .on_change(on_bool_noop),
                    )
                    .child(EfCheckbox::new("p3-check-disabled", true).label("管理员模式").disabled(true))
                    .child(EfCheckbox::new("p3-check-bare", false).on_change(on_bool_noop)),
                cx,
            ),
            spec(
                "EfStepper: active / disabled",
                column(8.0)
                    .child(
                        EfStepper::new("p3-stepper", "1200 RPM")
                            .on_dec(on_click_noop)
                            .on_inc(on_click_noop),
                    )
                    .child(EfStepper::new("p3-stepper-disabled", "—").disabled(true)),
                cx,
            ),
            spec(
                "EfSwatch: selected / not",
                row()
                    .child(EfSwatch::new("p3-swatch-yellow", ef.yellow).selected(true).on_click(on_click_noop))
                    .child(EfSwatch::new("p3-swatch-data", ef.data).on_click(on_click_noop))
                    .child(EfSwatch::new("p3-swatch-ok", ef.ok).on_click(on_click_noop))
                    .child(EfSwatch::new("p3-swatch-notice", ef.notice).on_click(on_click_noop))
                    .child(EfSwatch::new("p3-swatch-magenta", ef.magenta).on_click(on_click_noop)),
                cx,
            ),
            spec(
                "EfReadout: ink / danger parent color",
                row()
                    .child(div().text_color(ef.ink).child(EfReadout::new("100%")))
                    .child(div().text_color(ef.danger).child(EfReadout::new("OVER"))),
                cx,
            ),
        ],
    );

    let fields = group(
        "04",
        "EfInput / EfDropdown / EfMenu / EfMenuItem",
        "FIELD",
        vec![
            spec(
                "EfInput: placeholder + leading icon",
                EfInput::new("p3-input-search", search)
                    .placeholder("搜索进程")
                    .leading(EndfieldIcon::Crosshair)
                    .width(280.0),
                cx,
            ),
            spec(
                "EfInput: placeholder only",
                EfInput::new("p3-input-name", name).placeholder("NAME").width(220.0),
                cx,
            ),
            spec(
                "EfDropdown: enabled / disabled",
                column(8.0)
                    .child(
                        EfDropdown::new("p3-dropdown", opts(&["平衡", "性能", "静音"]), 0)
                            .width(180.0)
                            .on_change(on_index_noop),
                    )
                    .child(
                        EfDropdown::new("p3-dropdown-disabled", opts(&["自动"]), 0)
                            .disabled(true),
                    ),
                cx,
            ),
            spec(
                "EfMenu: label, heading, icons, shortcut, checked, separator, disabled, danger",
                EfMenu::new(
                    "p3-menu",
                    vec![
                        EfMenuItem::heading("进程"),
                        EfMenuItem::new("打开文件位置")
                            .icon(EndfieldIcon::Folder)
                            .shortcut("CTRL+O"),
                        EfMenuItem::new("置顶显示").icon(EndfieldIcon::Pin).checked(true),
                        EfMenuItem::new("导出报告")
                            .icon(EndfieldIcon::Export)
                            .shortcut("CTRL+E"),
                        EfMenuItem::separator(),
                        EfMenuItem::new("调试").disabled(true),
                        EfMenuItem::new("结束进程")
                            .icon(EndfieldIcon::Trash)
                            .shortcut("DEL")
                            .danger(true),
                    ],
                )
                .label("ACTION")
                .width(240.0)
                .on_pick(on_index_noop),
                cx,
            ),
        ],
    );

    vec![toggles, sliders, small, fields]
}

// Page 4: data.

fn page_data(cx: &App) -> Vec<AnyElement> {
    let ef = Ef::of(cx);
    let stats = group(
        "01",
        "EfStat / EfNumeral / EfTagPair",
        "READING",
        vec![
            spec(
                "EfStat: plain / unit / Ok / Notice / Danger / delta / glide",
                row()
                    .gap(px(24.0))
                    .child(EfStat::new("PROCESSES", "215"))
                    .child(EfStat::new("CPU", "4.85").unit("GHz"))
                    .child(EfStat::new("STATUS", "正常").tone(EfTone::Ok))
                    .child(EfStat::new("TEMP", "86").unit("°C").tone(EfTone::Notice))
                    .child(EfStat::new("PPT", "212").unit("W").tone(EfTone::Danger))
                    .child(EfStat::new("FPS", "144").delta("+12"))
                    .child(EfStat::new("LOAD", "42").unit("%").glide("p4-stat-glide")),
                cx,
            ),
            spec(
                "EfNumeral: label + unit + underline / plain / Danger",
                row()
                    .gap(px(32.0))
                    .child(EfNumeral::new("4.85").unit("GHz").label("CPU CLOCK").underline(true))
                    .child(EfNumeral::new("62").unit("%"))
                    .child(
                        EfNumeral::new("97")
                            .unit("°C")
                            .label("TJMAX")
                            .tone(EfTone::Danger),
                    ),
                cx,
            ),
            spec(
                "EfTagPair: plain / emphasis",
                row()
                    .child(EfTagPair::new("TDP", "120W"))
                    .child(EfTagPair::new("MODE", "MAX").emphasis(true)),
                cx,
            ),
        ],
    );

    let chips = group(
        "02",
        "EfChip / EfBadge / EfProgress",
        "STATUS",
        vec![
            spec(
                "EfChip: Filter selected / not, Resource, Status tones, Gain, Code",
                row()
                    .child(
                        EfChip::new("p4-chip-all", "全部", ChipKind::Filter)
                            .selected(true)
                            .on_click(on_click_noop),
                    )
                    .child(EfChip::new("p4-chip-games", "游戏", ChipKind::Filter).on_click(on_click_noop))
                    .child(EfChip::new("p4-chip-cpu", "CPU", ChipKind::Resource).icon(EndfieldIcon::Cpu))
                    .child(EfChip::new("p4-chip-idle", "空闲", ChipKind::Status))
                    .child(EfChip::new("p4-chip-run", "运行中", ChipKind::Status).tone(EfTone::Ok))
                    .child(EfChip::new("p4-chip-warn", "警告", ChipKind::Status).tone(EfTone::Notice))
                    .child(EfChip::new("p4-chip-fail", "失败", ChipKind::Status).tone(EfTone::Danger))
                    .child(EfChip::new("p4-chip-gain", "+8%", ChipKind::Gain))
                    .child(EfChip::new("p4-chip-code", "PID 4120", ChipKind::Code)),
                cx,
            ),
            spec(
                "EfBadge: Count / Count 128 / Dot / New / clickable",
                row()
                    .child(EfBadge::new(BadgeKind::Count).count(3))
                    .child(EfBadge::new(BadgeKind::Count).count(128))
                    .child(EfBadge::new(BadgeKind::Dot))
                    .child(EfBadge::new(BadgeKind::New).label("NEW"))
                    .child(EfBadge::new(BadgeKind::Count).count(7).on_click(on_click_noop)),
                cx,
            ),
            spec_w(
                "EfProgress Bar 0.35",
                240.0,
                EfProgress::new("p4-progress-bar", 0.35, ProgressKind::Bar),
                cx,
            ),
            spec_w(
                "EfProgress Bar Danger, height 8",
                240.0,
                EfProgress::new("p4-progress-danger", 0.9, ProgressKind::Bar)
                    .tone(EfTone::Danger)
                    .height(8.0),
                cx,
            ),
            spec_w(
                "EfProgress Segmented(24) 0.9, warn 0.6, danger 0.85",
                360.0,
                EfProgress::new("p4-progress-seg", 0.9, ProgressKind::Segmented(24))
                    .warn_at(0.6)
                    .danger_at(0.85),
                cx,
            ),
            spec_w(
                "EfProgress Indeterminate",
                240.0,
                EfProgress::new("p4-progress-indet", 0.0, ProgressKind::Indeterminate),
                cx,
            ),
        ],
    );

    let table = div()
        .flex()
        .flex_col()
        .child(
            EfTableHead::new(vec![
                EfColumn::fixed("PID", 64.0).sortable(),
                EfColumn::flex("名称", 1.0).sortable(),
                EfColumn::fixed("CPU", 64.0).right().sortable(),
                EfColumn::fixed("内存", 88.0).right(),
            ])
            .sorted(2, false)
            .on_sort(on_index_noop),
        )
        .children(TABLE.iter().enumerate().map(|(index, (pid, name, cpu, mem))| {
            EfTableRow::new(id("p4-row", &index.to_string()))
                .selected(index == 1)
                .on_click(on_click_noop)
                .child(div().flex_none().w(px(64.0)).child(*pid))
                .child(div().flex_1().min_w_0().child(*name))
                .child(div().flex_none().w(px(64.0)).flex().justify_end().child(*cpu))
                .child(div().flex_none().w(px(88.0)).flex().justify_end().child(*mem))
        }));

    let bands = group(
        "03",
        "EfDataBand / EfTableHead / EfTableRow / EfColumn",
        "ROWS",
        vec![
            spec_w(
                "EfDataBand: hue, status, value, secondary, spark, meter, selected, trailing, bar",
                640.0,
                div().flex().flex_col().children([
                    EfDataBand::new("p4-band-cpu", "CPU")
                        .hue(EfHue::Cpu)
                        .status(EfTone::Ok)
                        .value("42%")
                        .secondary("4.85 GHz")
                        .spark(
                            EfSparkline::new("p4-band-cpu-spark", Arc::from(CPU_LOAD), EfHue::Cpu)
                                .range(0.0, 100.0)
                                .size(96.0, 20.0),
                        )
                        .meter(0.42)
                        .on_click(on_click_noop)
                        .index(0),
                    EfDataBand::new("p4-band-gpu", "GPU")
                        .hue(EfHue::Gpu)
                        .status(EfTone::Notice)
                        .value("89%")
                        .secondary("2.61 GHz")
                        .meter(0.89)
                        .selected(true)
                        .trailing(EfChip::new("p4-band-gpu-chip", "DGPU", ChipKind::Code))
                        .on_click(on_click_noop)
                        .index(1),
                    EfDataBand::new("p4-band-eco", "节能")
                        .bar(ef.powersave)
                        .value("—")
                        .secondary("ECO")
                        .index(2),
                    EfDataBand::new("p4-band-temp", "温度")
                        .hue(EfHue::Temp)
                        .status(EfTone::Danger)
                        .value("92°C")
                        .meter(0.92)
                        .index(3),
                ]),
                cx,
            ),
            spec_w(
                "EfTableHead sorted CPU desc + 3 EfTableRow, middle selected",
                560.0,
                table,
                cx,
            ),
        ],
    );

    let misc = group(
        "04",
        "EfCallout / EfEmpty / EfKeyValue / EfCornerBrackets",
        "ANNOTATE",
        vec![
            spec(
                "EfCallout",
                stage_box(300.0, 120.0).bg(ef.band).child(
                    EfCallout::new("TJMAX", "95°C")
                        .hue(EfHue::Temp)
                        .anchor(70.0, 92.0)
                        .at(150.0, 18.0),
                ),
                cx,
            ),
            spec(
                "EfEmpty: desc + action",
                sized(360.0, 150.0).child(
                    EfEmpty::new("暂无会话")
                        .desc("NO SESSIONS RECORDED")
                        .action(
                            EfButton::new("p4-empty-action", "开始记录", ButtonKind::Secondary)
                                .size(ButtonSize::Small)
                                .on_click(on_click_noop),
                        ),
                ),
                cx,
            ),
            spec_w(
                "EfKeyValue",
                280.0,
                div()
                    .flex()
                    .flex_col()
                    .child(EfKeyValue::new("PID", "4120"))
                    .child(EfKeyValue::new("路径", "C:/GAMES/CS2.EXE"))
                    .child(EfKeyValue::new("会话", "—")),
                cx,
            ),
            spec(
                "EfCornerBrackets: active / inactive",
                row()
                    .child(
                        stage_box(160.0, 64.0)
                            .bg(ef.surface)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(body("ACTIVE", cx))
                            .child(EfCornerBrackets::new("p4-brackets-on", true)),
                    )
                    .child(
                        stage_box(160.0, 64.0)
                            .bg(ef.surface)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(body("INACTIVE", cx))
                            .child(EfCornerBrackets::new("p4-brackets-off", false)),
                    ),
                cx,
            ),
        ],
    );

    vec![stats, chips, bands, misc]
}

// Page 5: chart + overlay + flow.

fn page_chart(cx: &App) -> Vec<AnyElement> {
    let ef = Ef::of(cx);
    let cell_labels: Arc<[SharedString]> =
        (0..CORE_LOAD.len()).map(|i| SharedString::from(format!("C{i}"))).collect();
    let cell_values: Arc<[SharedString]> = CORE_LOAD
        .iter()
        .map(|f| SharedString::from(format!("{:.0}", f * 100.0)))
        .collect();
    let cell_selected: Arc<[bool]> = (0..CORE_LOAD.len()).map(|i| i == 3 || i == 12).collect();

    let charts = group(
        "01",
        "EfChartFrame / EfSeries / EfSparkline / EfGauge / EfTickRing / EfCells",
        "CHART",
        vec![
            spec_w(
                "EfChartFrame: 2 series, range, y + x labels, overlay",
                400.0,
                EfChartFrame::new(
                    "p5-chart",
                    vec![
                        EfSeries::new(Arc::from(CPU_LOAD), EfHue::Cpu, "CPU"),
                        EfSeries::new(Arc::from(GPU_LOAD), EfHue::Gpu, "GPU"),
                    ],
                )
                .range(0.0, 100.0)
                .y_labels(["100%", "50%", "0%"])
                .x_labels(["-60S", "-30S", "NOW"])
                .height(170.0)
                .overlay(
                    EfCallout::new("PEAK", "95%")
                        .hue(EfHue::Gpu)
                        .anchor(300.0, 40.0)
                        .at(200.0, 16.0),
                ),
                cx,
            ),
            spec(
                "EfSparkline: area / line / single point",
                column(8.0)
                    .p(px(8.0))
                    .bg(ef.band)
                    .child(
                        EfSparkline::new("p5-spark-area", Arc::from(NET_LOAD), EfHue::Net)
                            .range(0.0, 60.0),
                    )
                    .child(
                        EfSparkline::new("p5-spark-line", Arc::from(CPU_LOAD), EfHue::Power)
                            .range(0.0, 100.0)
                            .size(160.0, 32.0)
                            .area(false),
                    )
                    .child(EfSparkline::new("p5-spark-one", Arc::from([50.0_f32]), EfHue::Disk)),
                cx,
            ),
            spec(
                "EfGauge: default / size 96 Danger",
                row()
                    .p(px(8.0))
                    .bg(ef.band)
                    .child(EfGauge::new("p5-gauge-cpu", 0.64).label("CPU").value("64%"))
                    .child(
                        EfGauge::new("p5-gauge-temp", 0.93)
                            .size(96.0)
                            .label("TEMP")
                            .value("93°C")
                            .tone(EfTone::Danger),
                    ),
                cx,
            ),
            spec(
                "EfTickRing + center",
                div().p(px(8.0)).bg(ef.band).child(
                    EfTickRing::new(120.0)
                        .center(ef_text(EfText::Readout, "[ 72% ]", ef.on_dark, cx)),
                ),
                cx,
            ),
            spec(
                "EfCells: 4 columns, labels, values, 2 selected",
                EfCells::new("p5-cells", Arc::from(CORE_LOAD), EfHue::VCache)
                    .columns(4)
                    .labels(cell_labels)
                    .values(cell_values)
                    .selected(cell_selected)
                    .on_click(on_index_noop),
                cx,
            ),
        ],
    );

    let toast = |key: &'static str, text: &'static str, tone: EfTone| {
        stage_box(320.0, 72.0)
            .bg(ef.surface)
            .child(EfToast::new(id("p5-toast", key), text).tone(tone))
    };
    let overlays = group(
        "02",
        "EfDialog / EfScrim / EfHazardBanner / EfToast / EfTooltip",
        "OVERLAY",
        vec![
            spec(
                "EfDialog: code, width 460, body, 2 footers (in 700 x 360)",
                stage_box(700.0, 360.0).child(
                    EfDialog::new("p5-dialog", "重置风扇曲线")
                        .code("FAN-07")
                        .width(460.0)
                        .on_close(on_click_noop)
                        .body(
                            column(8.0)
                                .child(body("将风扇曲线恢复为出厂设置，此操作不可撤销。", cx))
                                .child(EfKeyValue::new("PROFILE", "SILENT-02")),
                        )
                        .footer(
                            EfButton::new("p5-dialog-cancel", "取消", ButtonKind::Light)
                                .on_click(on_click_noop),
                        )
                        .footer(
                            EfButton::new("p5-dialog-ok", "重置", ButtonKind::Primary)
                                .on_click(on_click_noop),
                        ),
                ),
                cx,
            ),
            spec(
                "EfScrim + child",
                stage_box(240.0, 120.0)
                    .bg(ef.surface)
                    .child(body("SCRIM BACKDROP", cx))
                    .child(
                        EfScrim::new("p5-scrim")
                            .on_click(on_click_noop)
                            .child(ef_text(EfText::Label, "SCRIM", ef.on_dark, cx)),
                    ),
                cx,
            ),
            spec_w(
                "EfHazardBanner: Neutral / Ok / Notice (action + dismiss) / Danger",
                520.0,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        EfHazardBanner::new("p5-hazard-neutral", "维护模式")
                            .desc("MAINTENANCE 02:00-04:00"),
                    )
                    .child(
                        EfHazardBanner::new("p5-hazard-ok", "校准完成")
                            .desc("FAN CURVE SAVED")
                            .tone(EfTone::Ok),
                    )
                    .child(
                        EfHazardBanner::new("p5-hazard-notice", "温度接近上限")
                            .desc("CPU 92°C / TJMAX 95°C")
                            .tone(EfTone::Notice)
                            .action(
                                EfButton::new("p5-hazard-action", "降频", ButtonKind::Secondary)
                                    .size(ButtonSize::Small)
                                    .on_click(on_click_noop),
                            )
                            .on_dismiss(on_click_noop),
                    )
                    .child(
                        EfHazardBanner::new("p5-hazard-danger", "传感器离线")
                            .desc("SENSORD EXITED (CODE 3)")
                            .tone(EfTone::Danger),
                    ),
                cx,
            ),
            spec(
                "EfToast: Ok / Notice / Danger",
                column(8.0)
                    .child(toast("ok", "配置已保存", EfTone::Ok))
                    .child(toast("notice", "风扇转速受限", EfTone::Notice))
                    .child(toast("danger", "写入失败", EfTone::Danger)),
                cx,
            ),
            spec(
                "EfTooltip: text / detail + hint / hover via tooltip()",
                column(8.0)
                    .child(EfTooltip::new("CPU 封装功耗"))
                    .child(
                        EfTooltip::new("PPT")
                            .detail("142 W / 200 W")
                            .hint("CLICK TO PIN"),
                    )
                    .child(
                        div()
                            .id("p5-tooltip-host")
                            .px(px(12.0))
                            .py(px(6.0))
                            .bg(ef.surface)
                            .child(body("悬停查看提示", cx))
                            .tooltip(tooltip("悬停提示")),
                    ),
                cx,
            ),
        ],
    );

    let confirm = group(
        "03",
        "EfConfirmBar",
        "CONFIRM",
        vec![
            spec(
                "EfConfirmBar: danger, desc, countdown 5, labels (in 900 x 90)",
                stage_box(900.0, 90.0).bg(ef.surface).child(
                    EfConfirmBar::new("p5-confirm-danger", "结束进程 cs2.exe?")
                        .desc("未保存的数据将丢失")
                        .countdown(5)
                        .danger(true)
                        .on_confirm(on_click_noop)
                        .on_cancel(on_click_noop)
                        .confirm_label("结束")
                        .cancel_label("取消"),
                ),
                cx,
            ),
            spec(
                "EfConfirmBar: neutral, desc, labels",
                stage_box(900.0, 90.0).bg(ef.surface).child(
                    EfConfirmBar::new("p5-confirm-neutral", "应用新的功耗档位?")
                        .desc("PPT 142 W -> 160 W")
                        .on_confirm(on_click_noop)
                        .on_cancel(on_click_noop)
                        .confirm_label("应用")
                        .cancel_label("取消"),
                ),
                cx,
            ),
        ],
    );

    // Nodes 132 x 56 at x = 16 + i * 196, y = 16; links join their mid-heights (y = 44).
    let nodes = [
        ("SCN", "扫描", FlowState::Done, "OK"),
        ("PRS", "解析", FlowState::Failed, "ERR 3"),
        ("FLT", "过滤", FlowState::Running, "62%"),
        ("WRT", "写入", FlowState::Idle, "—"),
        ("UPL", "上传", FlowState::Skipped, "OFF"),
    ];
    let node_x = |i: usize| 16.0 + i as f32 * 196.0;
    let links = (0..nodes.len() - 1).map(|i| {
        let link = EfFlowLink::new(
            id("p5-flow-link", &i.to_string()),
            vec![(node_x(i) + 132.0, 44.0), (node_x(i + 1), 44.0)],
        )
        .chevrons(true);
        match i {
            0 | 1 => link.progress(1.0),
            2 => link.active(true).progress(0.6),
            _ => link,
        }
    });
    let flow_nodes = nodes.iter().enumerate().map(|(i, (code, label, state, detail))| {
        div().absolute().left(px(node_x(i))).top(px(16.0)).child(
            EfFlowNode::new(id("p5-flow-node", code), *code, *label)
                .state(*state)
                .detail(*detail)
                .on_click(on_click_noop),
        )
    });
    let flow = group(
        "04",
        "EfFlowLane / EfFlowNode / EfFlowLink",
        "FLOW",
        vec![wide(
            "EfFlowLane: Done / Failed / Running / Idle / Skipped, links with chevrons, one active at 0.6",
            EfFlowLane::new("04").title("会话管线 / SESSION PIPELINE").child(
                div()
                    .relative()
                    .w(px(1000.0))
                    .h(px(88.0))
                    .children(links)
                    .children(flow_nodes),
            ),
            cx,
        )],
    );

    vec![charts, overlays, confirm, flow]
}
