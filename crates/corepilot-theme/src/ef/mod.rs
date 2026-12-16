//! Endfield design system v2 (`design-system/MASTER.md`, API contract in `design-system/API.md`).
//!
//! Layering: `tokens` and `typo` are the law; `motion`, `shape` and `focus` build on them; every
//! component module builds only on those five. A component may use a component of another module
//! only where COMPONENTS.md names it.

pub mod button;
pub mod chart;
pub mod control;
pub mod data;
pub mod field;
pub mod flow;
pub mod focus;
pub mod header;
pub mod motion;
pub mod nav;
pub mod overlay;
pub mod shape;
pub mod surface;
pub mod tokens;
pub mod typo;

pub use button::{
    ButtonKind, ButtonSize, EfButton, EfIconButton, EfPill, IconButtonKind, PillKind,
};
pub use chart::{EfCells, EfChartFrame, EfGauge, EfSeries, EfSparkline, EfTickRing};
pub use control::{
    EfCheckbox, EfReadout, EfSegmented, EfSlider, EfStepper, EfSwatch, EfToggle,
};
pub use data::{
    BadgeKind, ChipKind, EfBadge, EfCallout, EfChip, EfColumn, EfCornerBrackets, EfDataBand,
    EfEmpty, EfKeyValue, EfNumeral, EfProgress, EfStat, EfTableHead, EfTableRow, EfTagPair,
    ProgressKind,
};
pub use field::{EfDropdown, EfInput, EfMenu, EfMenuItem, MenuItemKind};
pub use flow::{EfFlowLane, EfFlowLink, EfFlowNode, FlowState};
pub use focus::{FocusMark, active_trap, focusable, focusable_with, focused, handle, trap};
pub use header::{EfBracketTitle, EfChamberHeader, EfSectionTitle};
pub use nav::{
    EfAvatar, EfAvatarSwitcher, EfBreadcrumb, EfKeycap, EfPager, EfRailItem, EfSideRail, EfTab,
    EfTabs, RailEdge, TabsKind, WEDGE_ROW_H,
};
pub use overlay::{EfConfirmBar, EfDialog, EfHazardBanner, EfScrim, EfToast, EfTooltip};
pub use overlay::tooltip;
pub use surface::{
    EfDivider, EfGhost, EfHatch, EfHeroPlate, EfMicroTag, EfPanel, EfPlate, EfStage, EfTriStrip,
    EfWell, PlateSize, StageKind,
};
pub use tokens::{Ef, EfHue, EfTone};
pub use typo::{EfText, EfTextExt, ef_text, spaced};
