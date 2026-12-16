//! CorePilot industrial-spatial Design System & GPUI Kit primitives.
//!
//! Provides:
//! - Dual materiality theme tokens (`CorePilot Alabaster` default & `CorePilot Obsidian`) synced with `gpui-kit`
//!   plus reusable floating elevation, recessed optical well, and selective bloom shadow presets
//! - Bundled `HarmonyOS Sans` typography with crisp static `Microsoft YaHei UI` CJK fallback + `tnum`
//! - Curated monochrome geometric raster + 24×24 CAD vector icon engine (`EndfieldIcon`, `endfield_icon`, `paint_endfield_icon`)
//! - Zero-idle-cost Topographic Contour Isoline Engine (`TopoStyle`, `TopographicBackdrop`,
//!   `paint_topographic_contours`, `paint_hatched_zone`)
//! - Bilingual Chinese-first helpers (`Lang`, `tf`, `tf_string`)
//! - Zero-idle-spin mechanical motion curves (`CubicBezier`, `damped_rebound`, `decode_technical_text`, `FxTier`)
//! - NaN-safe GPU `PathBuilder` geometry & O(N) min-max chart decimation
//! - Spatial & matte industrial `RenderOnce` primitives (`HologramPanel`, `CeramicPlate`,
//!   `HudModuleHeader`, `HudTabs`, `HudButton`, `HudIconButton`, `HudStatPlate`, `HudBigNumeral`,
//!   `EndfieldMicroTag`, `HudHazardBanner`, `HudHazardTag`, `HudOpticalStrip`, `HudCells`,
//!   `HudConfirmBar`, `SparklineCanvas`, `DualSparklineCanvas`).

pub mod ef;
pub mod fonts;
pub mod geometry;
pub mod i18n;
pub mod icons;
pub mod motion;
pub mod primitives;
pub mod spatial3d;
pub mod tokens;
pub mod topo;

pub use fonts::{EndfieldFonts, HARMONY_SANS_FAMILY, init_fonts, resolve_font_stack, tabular_nums};
pub use geometry::{
    CornerCuts, PerspectiveQuad, arc_stroke_path, bottom_sector_blade_path,
    bottom_sector_blade_stroke_path, chamfered_rect_path, chamfered_rect_path_corners,
    chamfered_stroke_path, chamfered_stroke_path_corners, curved_annular_band_path,
    curved_annular_band_stroke_path, decimate_min_max, diagonal_glass_sheen_path,
    diagonal_hatch_filled_path, diagonal_hatch_path, diagonal_hatch_paths, l_bracket_paths,
    leader_callout_path, offset_bounds, perspective_chamfered_quad_path,
    perspective_chamfered_stroke_path, perspective_quad_path, perspective_quad_stroke_path,
    rounded_slanted_plate_path, rounded_slanted_plate_stroke_path, top_left_l_bracket_path,
    triangle_path,
};
pub use i18n::{Lang, tf, tf_string};
pub use icons::{EndfieldIcon, endfield_icon, paint_endfield_icon, purge_icon_caches};
pub use motion::{
    ClickPulseState, CubicBezier, FxTier, damped_rebound, decode_technical_text,
    decode_technical_text_with_tier, ef_active_sweep, ef_click_pulse, ef_click_pulse_state,
    ef_click_recoil_px, ef_enter_slide, ef_spring, ef_stagger_enter, ef_stagger_progress,
    ef_transition, ef_transition_policy, orbital_spring, segment_spring, snap_spring,
    telemetry_spring, toggle_spring,
};
pub use primitives::{
    CeramicPlate, DualSparklineCanvas, EndfieldMicroTag, HologramPanel, HudBigNumeral, HudButton,
    HudButtonSize, HudButtonVariant, HudCells, HudConfirmBar, HudHazardBanner, HudHazardTag,
    HudIconButton, HudIconButtonStyle, HudModuleHeader, HudOpticalStrip, HudSegmentedControl,
    HudStatPlate, HudTabItem, HudTabs, SparklineCanvas, SparklineData, paint_hud_slider_ticks,
};
pub use spatial3d::{
    Camera3D, CycloramaBackdrop, CycloramaStyle, EndfieldCapsuleToggle, EndfieldPillButton,
    PillVariant, Vec3, paint_cyclorama_stage, paint_dotted_leader, paint_perspective_arc,
    paint_perspective_ellipse, paint_volumetric_box,
};
/// Ergonomic EndfieldHUD-named alias for the sharp `[ OFF | ON ]` segmented toggle.
pub type HudToggle = EndfieldCapsuleToggle;
pub use tokens::{
    ActiveEndfield, ENDFIELD_DARK_THEME_NAME, ENDFIELD_LIGHT_THEME_NAME, ENDFIELD_THEMES_JSON,
    EndfieldMode, EndfieldTokens, apply_mode, init_theme,
};
pub use topo::{TopoStyle, TopographicBackdrop, paint_hatched_zone, paint_topographic_contours};
