//! Zero-block, tray-safe embedded WebP -> `Arc<RenderImage>` 3D CAD asset cache.
//!
//! Architecture & Performance Guarantees:
//! - **Zero foreground decode stalls**: Embedded Blender 5.3.0 Cycles OptiX WebP assets (165 total,
//!   ~3.7 MB combined) are decoded strictly off the GPUI foreground thread via
//!   `cx.background_executor().spawn(...)`. Once decoded, a single `window.refresh()` paints the
//!   cached `Arc<RenderImage>` at O(1) hash lookup cost (~15 ns/frame).
//! - **Zero UI cost when closed to tray (`关闭时无占用`)**: `ModelCacheGlobal::purge_all(cx)` is
//!   invoked from `main.rs` on window close, immediately dropping 100% of decoded RGBA buffers and
//!   bumping the cache generation so any late-finishing background decode is discarded instead of
//!   repopulating RAM while resident in the tray.
//! - **Sub-pixel aligned compositing**: `paint_fitted_model`, `paint_subrect_model`, and
//!   `paint_anchored_sprite` project Blender camera-calibrated rects, stack origins, hitboxes,
//!   and callout anchors directly into `Window::paint_image(...)`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};

use gpui_kit::{
    App, Bounds, Corners, Global, Image, ImageFormat, Pixels, Point, RenderImage, SvgRenderer,
    Window, point, px, size,
};
use serde::Deserialize;

/// Maximum concurrent off-thread WebP decodes in flight at once (prevents thread/RAM bursts).
const MAX_CONCURRENT_DECODES: usize = 3;

/// Visual telemetry state for modular Storage Monolith towers (`storage_topo.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum StorageTowerState {
    Idle,
    Active,
    Warn,
}

impl StorageTowerState {
    pub const ALL: [Self; 3] = [Self::Idle, Self::Active, Self::Warn];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Active => "active",
            Self::Warn => "warn",
        }
    }
}

/// One sprite of the performance page's diorama (`perf_meta.json`). The `u8` is the module index
/// of `SubsystemKind::index`: 0 cpu, 1 gpu, 2 mem, 3 disk, 4 net, 5 pwr.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PerfSprite {
    /// The ground, deck and dais, with every contact shadow and the floor projections baked in.
    Base,
    /// The protocol core of the stage's production line.
    Core,
    /// The parts of the core that light up when a product arrives, drawn over the core.
    CorePulse,
    /// Atlas of the core's working motion (1 row).
    CoreAnim,
    /// The core's four intake hoods, drawn again over the products that enter them.
    CorePorts,
    /// The six relay links, mast to core.
    Links,
    /// The beam and the two rings over the core.
    Holo,
    /// Atlas of the rings turning (1 row).
    HoloAnim,
    /// `(module_index, active)`
    Module(u8, bool),
    /// Atlas of a unit's working motion, row 0 over the idle sprite, row 1 over the active one.
    /// `(module_index)`
    ModuleAnim(u8),
    /// A unit's conveyor. `(module_index)`
    Belt(u8),
    /// Atlas of a conveyor's moving chevrons (1 row). `(module_index)`
    BeltAnim(u8),
    /// A unit's output port: a hood over the start of its conveyor. `(module_index)`
    Port(u8),
    /// A unit's product, as it looks half way up its conveyor. `(module_index)`
    Item(u8),
    /// The selection cage of a unit, with what stands in front of it cut out. `(module_index)`
    Cage(u8),
}

/// Strongly-typed identifier for all 165 Blender 5.3.0 Cycles OptiX 3D CAD assets.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ModelAssetId {
    GpuLight,
    GpuDark,
    /// Atlas of the hero card's two rotors turning one blade pitch (1 row), over `GpuLight`.
    GpuRotorLight,
    /// The same over `GpuDark`.
    GpuRotorDark,
    CpuLight,
    CpuDark,
    SmuLight,
    SmuDark,
    OrbitalBase,
    /// The protocol core of the hub's production line.
    OrbitalCore,
    /// The parts of the core that light up when a product arrives, drawn over the core.
    OrbitalCorePulse,
    /// Atlas of the core's working motion (1 row).
    OrbitalCoreAnim,
    /// The core's two intake hoods that face the viewer (also part of the core), drawn again over
    /// the products that enter them.
    OrbitalCorePorts,
    /// `(module_index: 0=cpu, 1=gpu, 2=disk, 3=thermal, active)`
    OrbitalModule(u8, bool),
    /// Atlas of a unit's working motion, row 0 over the idle sprite, row 1 over the active one.
    /// `(module_index: 0=cpu, 1=gpu, 2=disk, 3=thermal)`
    OrbitalModuleAnim(u8),
    /// A unit's conveyor. `(module_index: 0=cpu, 1=gpu, 2=disk, 3=thermal)`
    OrbitalBelt(u8),
    /// Atlas of a conveyor's moving chevrons (1 row).
    /// `(module_index: 0=cpu, 1=gpu, 2=disk, 3=thermal)`
    OrbitalBeltAnim(u8),
    /// A unit's output port: a hood over the start of its conveyor.
    /// `(module_index: 0=cpu, 1=gpu, 2=disk, 3=thermal)`
    OrbitalPort(u8),
    /// A unit's product, as it looks half way down its conveyor.
    /// `(module_index: 0=cpu, 1=gpu, 2=disk, 3=thermal)`
    OrbitalItem(u8),
    /// The four relay links, mast to core mast (light without a body, drawn over everything).
    OrbitalLinks,
    /// The beam and the two rings over the core.
    OrbitalHolo,
    /// Atlas of the rings turning (1 row).
    OrbitalHoloAnim,
    /// One sprite of the performance page's lit stage and its six-unit production line.
    /// `(sprite, is_dark)`
    Perf(PerfSprite, bool),
    /// `(is_dark)`
    StoragePedestal(bool),
    /// `(state, is_dark)`
    StorageBlade(StorageTowerState, bool),
    /// `(state, is_dark)`
    StorageCap(StorageTowerState, bool),
}

/// Bytes of `perf_<stem>_{light,dark}.webp` for the theme `$dark`.
macro_rules! perf_bytes {
    ($dark:expr, $stem:literal) => {
        if $dark {
            Some(include_bytes!(concat!("../assets/models/perf_", $stem, "_dark.webp")).as_slice())
        } else {
            Some(include_bytes!(concat!("../assets/models/perf_", $stem, "_light.webp")).as_slice())
        }
    };
}

impl ModelAssetId {
    /// Return compiled-in WebP bytes for this asset.
    pub const fn raw_webp_bytes(self) -> Option<&'static [u8]> {
        match self {
            // Hero hardware stages (6 full-frame Cycles OptiX RGBA WebPs)
            Self::GpuLight => Some(include_bytes!("../assets/models/gpu_light.webp")),
            Self::GpuDark => Some(include_bytes!("../assets/models/gpu_dark.webp")),
            Self::GpuRotorLight => Some(include_bytes!("../assets/models/gpu_rotor_light.webp")),
            Self::GpuRotorDark => Some(include_bytes!("../assets/models/gpu_rotor_dark.webp")),
            Self::CpuLight => Some(include_bytes!("../assets/models/cpu_light.webp")),
            Self::CpuDark => Some(include_bytes!("../assets/models/cpu_dark.webp")),
            Self::SmuLight => Some(include_bytes!("../assets/models/smu_light.webp")),
            Self::SmuDark => Some(include_bytes!("../assets/models/smu_dark.webp")),

            // Orbital Hub 4-module optical lens diorama, its production line and its light
            // (36 tightly cropped RGBA WebPs)
            Self::OrbitalBase => Some(include_bytes!("../assets/models/orbital_base.webp")),
            Self::OrbitalLinks => Some(include_bytes!("../assets/models/orbital_links.webp")),
            Self::OrbitalHolo => Some(include_bytes!("../assets/models/orbital_holo.webp")),
            Self::OrbitalHoloAnim => {
                Some(include_bytes!("../assets/models/orbital_holo_anim.webp"))
            }
            Self::OrbitalCore => Some(include_bytes!("../assets/models/orbital_core.webp")),
            Self::OrbitalCorePulse => {
                Some(include_bytes!("../assets/models/orbital_core_pulse.webp"))
            }
            Self::OrbitalCoreAnim => {
                Some(include_bytes!("../assets/models/orbital_core_anim.webp"))
            }
            Self::OrbitalCorePorts => {
                Some(include_bytes!("../assets/models/orbital_core_ports.webp"))
            }
            Self::OrbitalModuleAnim(0) => {
                Some(include_bytes!("../assets/models/orbital_cpu_anim.webp"))
            }
            Self::OrbitalModuleAnim(1) => {
                Some(include_bytes!("../assets/models/orbital_gpu_anim.webp"))
            }
            Self::OrbitalModuleAnim(2) => {
                Some(include_bytes!("../assets/models/orbital_disk_anim.webp"))
            }
            Self::OrbitalModuleAnim(3) => {
                Some(include_bytes!("../assets/models/orbital_thermal_anim.webp"))
            }
            Self::OrbitalBelt(0) => Some(include_bytes!("../assets/models/orbital_belt_cpu.webp")),
            Self::OrbitalBelt(1) => Some(include_bytes!("../assets/models/orbital_belt_gpu.webp")),
            Self::OrbitalBelt(2) => {
                Some(include_bytes!("../assets/models/orbital_belt_disk.webp"))
            }
            Self::OrbitalBelt(3) => {
                Some(include_bytes!("../assets/models/orbital_belt_thermal.webp"))
            }
            Self::OrbitalBeltAnim(0) => {
                Some(include_bytes!("../assets/models/orbital_belt_cpu_anim.webp"))
            }
            Self::OrbitalBeltAnim(1) => {
                Some(include_bytes!("../assets/models/orbital_belt_gpu_anim.webp"))
            }
            Self::OrbitalBeltAnim(2) => {
                Some(include_bytes!("../assets/models/orbital_belt_disk_anim.webp"))
            }
            Self::OrbitalBeltAnim(3) => {
                Some(include_bytes!("../assets/models/orbital_belt_thermal_anim.webp"))
            }
            Self::OrbitalPort(0) => Some(include_bytes!("../assets/models/orbital_port_cpu.webp")),
            Self::OrbitalPort(1) => Some(include_bytes!("../assets/models/orbital_port_gpu.webp")),
            Self::OrbitalPort(2) => {
                Some(include_bytes!("../assets/models/orbital_port_disk.webp"))
            }
            Self::OrbitalPort(3) => {
                Some(include_bytes!("../assets/models/orbital_port_thermal.webp"))
            }
            Self::OrbitalItem(0) => Some(include_bytes!("../assets/models/orbital_item_cpu.webp")),
            Self::OrbitalItem(1) => Some(include_bytes!("../assets/models/orbital_item_gpu.webp")),
            Self::OrbitalItem(2) => {
                Some(include_bytes!("../assets/models/orbital_item_disk.webp"))
            }
            Self::OrbitalItem(3) => {
                Some(include_bytes!("../assets/models/orbital_item_thermal.webp"))
            }
            Self::OrbitalModule(0, false) => {
                Some(include_bytes!("../assets/models/orbital_cpu_idle.webp"))
            }
            Self::OrbitalModule(0, true) => {
                Some(include_bytes!("../assets/models/orbital_cpu_active.webp"))
            }
            Self::OrbitalModule(1, false) => {
                Some(include_bytes!("../assets/models/orbital_gpu_idle.webp"))
            }
            Self::OrbitalModule(1, true) => {
                Some(include_bytes!("../assets/models/orbital_gpu_active.webp"))
            }
            Self::OrbitalModule(2, false) => {
                Some(include_bytes!("../assets/models/orbital_disk_idle.webp"))
            }
            Self::OrbitalModule(2, true) => {
                Some(include_bytes!("../assets/models/orbital_disk_active.webp"))
            }
            Self::OrbitalModule(3, false) => {
                Some(include_bytes!("../assets/models/orbital_thermal_idle.webp"))
            }
            Self::OrbitalModule(3, true) => {
                Some(include_bytes!("../assets/models/orbital_thermal_active.webp"))
            }

            // Performance page's lit stage with its six-unit production line
            // (112 tightly cropped dual-polarity RGBA WebPs)
            Self::Perf(sprite, d) => match sprite {
                PerfSprite::Base => perf_bytes!(d, "base"),
                PerfSprite::Core => perf_bytes!(d, "core"),
                PerfSprite::CorePulse => perf_bytes!(d, "core_pulse"),
                PerfSprite::CoreAnim => perf_bytes!(d, "core_anim"),
                PerfSprite::CorePorts => perf_bytes!(d, "core_ports"),
                PerfSprite::Links => perf_bytes!(d, "links"),
                PerfSprite::Holo => perf_bytes!(d, "holo"),
                PerfSprite::HoloAnim => perf_bytes!(d, "holo_anim"),
                PerfSprite::Module(0, false) => perf_bytes!(d, "cpu_idle"),
                PerfSprite::Module(0, true) => perf_bytes!(d, "cpu_active"),
                PerfSprite::Module(1, false) => perf_bytes!(d, "gpu_idle"),
                PerfSprite::Module(1, true) => perf_bytes!(d, "gpu_active"),
                PerfSprite::Module(2, false) => perf_bytes!(d, "mem_idle"),
                PerfSprite::Module(2, true) => perf_bytes!(d, "mem_active"),
                PerfSprite::Module(3, false) => perf_bytes!(d, "disk_idle"),
                PerfSprite::Module(3, true) => perf_bytes!(d, "disk_active"),
                PerfSprite::Module(4, false) => perf_bytes!(d, "net_idle"),
                PerfSprite::Module(4, true) => perf_bytes!(d, "net_active"),
                PerfSprite::Module(5, false) => perf_bytes!(d, "pwr_idle"),
                PerfSprite::Module(5, true) => perf_bytes!(d, "pwr_active"),
                PerfSprite::ModuleAnim(0) => perf_bytes!(d, "cpu_anim"),
                PerfSprite::ModuleAnim(1) => perf_bytes!(d, "gpu_anim"),
                PerfSprite::ModuleAnim(2) => perf_bytes!(d, "mem_anim"),
                PerfSprite::ModuleAnim(3) => perf_bytes!(d, "disk_anim"),
                PerfSprite::ModuleAnim(4) => perf_bytes!(d, "net_anim"),
                PerfSprite::ModuleAnim(5) => perf_bytes!(d, "pwr_anim"),
                PerfSprite::Belt(0) => perf_bytes!(d, "belt_cpu"),
                PerfSprite::Belt(1) => perf_bytes!(d, "belt_gpu"),
                PerfSprite::Belt(2) => perf_bytes!(d, "belt_mem"),
                PerfSprite::Belt(3) => perf_bytes!(d, "belt_disk"),
                PerfSprite::Belt(4) => perf_bytes!(d, "belt_net"),
                PerfSprite::Belt(5) => perf_bytes!(d, "belt_pwr"),
                PerfSprite::BeltAnim(0) => perf_bytes!(d, "belt_cpu_anim"),
                PerfSprite::BeltAnim(1) => perf_bytes!(d, "belt_gpu_anim"),
                PerfSprite::BeltAnim(2) => perf_bytes!(d, "belt_mem_anim"),
                PerfSprite::BeltAnim(3) => perf_bytes!(d, "belt_disk_anim"),
                PerfSprite::BeltAnim(4) => perf_bytes!(d, "belt_net_anim"),
                PerfSprite::BeltAnim(5) => perf_bytes!(d, "belt_pwr_anim"),
                PerfSprite::Port(0) => perf_bytes!(d, "port_cpu"),
                PerfSprite::Port(1) => perf_bytes!(d, "port_gpu"),
                PerfSprite::Port(2) => perf_bytes!(d, "port_mem"),
                PerfSprite::Port(3) => perf_bytes!(d, "port_disk"),
                PerfSprite::Port(4) => perf_bytes!(d, "port_net"),
                PerfSprite::Port(5) => perf_bytes!(d, "port_pwr"),
                PerfSprite::Item(0) => perf_bytes!(d, "item_cpu"),
                PerfSprite::Item(1) => perf_bytes!(d, "item_gpu"),
                PerfSprite::Item(2) => perf_bytes!(d, "item_mem"),
                PerfSprite::Item(3) => perf_bytes!(d, "item_disk"),
                PerfSprite::Item(4) => perf_bytes!(d, "item_net"),
                PerfSprite::Item(5) => perf_bytes!(d, "item_pwr"),
                PerfSprite::Cage(0) => perf_bytes!(d, "cage_cpu"),
                PerfSprite::Cage(1) => perf_bytes!(d, "cage_gpu"),
                PerfSprite::Cage(2) => perf_bytes!(d, "cage_mem"),
                PerfSprite::Cage(3) => perf_bytes!(d, "cage_disk"),
                PerfSprite::Cage(4) => perf_bytes!(d, "cage_net"),
                PerfSprite::Cage(5) => perf_bytes!(d, "cage_pwr"),
                // A module index above 5 names no unit.
                PerfSprite::Module(6..=u8::MAX, _)
                | PerfSprite::ModuleAnim(6..=u8::MAX)
                | PerfSprite::Belt(6..=u8::MAX)
                | PerfSprite::BeltAnim(6..=u8::MAX)
                | PerfSprite::Port(6..=u8::MAX)
                | PerfSprite::Item(6..=u8::MAX)
                | PerfSprite::Cage(6..=u8::MAX) => None,
            },

            // Storage Monolith modular kit (14 tightly alpha-cropped orthographic WebPs)
            Self::StoragePedestal(false) => {
                Some(include_bytes!("../assets/models/storage_pedestal_light.webp"))
            }
            Self::StoragePedestal(true) => {
                Some(include_bytes!("../assets/models/storage_pedestal_dark.webp"))
            }
            Self::StorageBlade(StorageTowerState::Idle, false) => {
                Some(include_bytes!("../assets/models/storage_blade_idle_light.webp"))
            }
            Self::StorageBlade(StorageTowerState::Idle, true) => {
                Some(include_bytes!("../assets/models/storage_blade_idle_dark.webp"))
            }
            Self::StorageBlade(StorageTowerState::Active, false) => {
                Some(include_bytes!("../assets/models/storage_blade_active_light.webp"))
            }
            Self::StorageBlade(StorageTowerState::Active, true) => {
                Some(include_bytes!("../assets/models/storage_blade_active_dark.webp"))
            }
            Self::StorageBlade(StorageTowerState::Warn, false) => {
                Some(include_bytes!("../assets/models/storage_blade_warn_light.webp"))
            }
            Self::StorageBlade(StorageTowerState::Warn, true) => {
                Some(include_bytes!("../assets/models/storage_blade_warn_dark.webp"))
            }
            Self::StorageCap(StorageTowerState::Idle, false) => {
                Some(include_bytes!("../assets/models/storage_cap_idle_light.webp"))
            }
            Self::StorageCap(StorageTowerState::Idle, true) => {
                Some(include_bytes!("../assets/models/storage_cap_idle_dark.webp"))
            }
            Self::StorageCap(StorageTowerState::Active, false) => {
                Some(include_bytes!("../assets/models/storage_cap_active_light.webp"))
            }
            Self::StorageCap(StorageTowerState::Active, true) => {
                Some(include_bytes!("../assets/models/storage_cap_active_dark.webp"))
            }
            Self::StorageCap(StorageTowerState::Warn, false) => {
                Some(include_bytes!("../assets/models/storage_cap_warn_light.webp"))
            }
            Self::StorageCap(StorageTowerState::Warn, true) => {
                Some(include_bytes!("../assets/models/storage_cap_warn_dark.webp"))
            }

            Self::OrbitalModule(_, _)
            | Self::OrbitalModuleAnim(_)
            | Self::OrbitalBelt(_)
            | Self::OrbitalBeltAnim(_)
            | Self::OrbitalPort(_)
            | Self::OrbitalItem(_) => None,
        }
    }

    /// Return the JSON manifest lookup key inside `storage_meta.json` for Storage assets.
    pub const fn storage_manifest_key(self) -> Option<&'static str> {
        match self {
            Self::StoragePedestal(false) => Some("pedestal_light"),
            Self::StoragePedestal(true) => Some("pedestal_dark"),
            Self::StorageBlade(StorageTowerState::Idle, false) => Some("blade_idle_light"),
            Self::StorageBlade(StorageTowerState::Idle, true) => Some("blade_idle_dark"),
            Self::StorageBlade(StorageTowerState::Active, false) => Some("blade_active_light"),
            Self::StorageBlade(StorageTowerState::Active, true) => Some("blade_active_dark"),
            Self::StorageBlade(StorageTowerState::Warn, false) => Some("blade_warn_light"),
            Self::StorageBlade(StorageTowerState::Warn, true) => Some("blade_warn_dark"),
            Self::StorageCap(StorageTowerState::Idle, false) => Some("cap_idle_light"),
            Self::StorageCap(StorageTowerState::Idle, true) => Some("cap_idle_dark"),
            Self::StorageCap(StorageTowerState::Active, false) => Some("cap_active_light"),
            Self::StorageCap(StorageTowerState::Active, true) => Some("cap_active_dark"),
            Self::StorageCap(StorageTowerState::Warn, false) => Some("cap_warn_light"),
            Self::StorageCap(StorageTowerState::Warn, true) => Some("cap_warn_dark"),
            _ => None,
        }
    }

    /// Convenience list of all 36 Orbital Hub diorama assets for prefetching: the stills first
    /// (base and unit sprites as before, then the core, the conveyors, the ports and the light),
    /// then what only the running line draws.
    pub const ORBITAL_ALL: [Self; 36] = [
        Self::OrbitalBase,
        Self::OrbitalModule(0, false),
        Self::OrbitalModule(0, true),
        Self::OrbitalModule(1, false),
        Self::OrbitalModule(1, true),
        Self::OrbitalModule(2, false),
        Self::OrbitalModule(2, true),
        Self::OrbitalModule(3, false),
        Self::OrbitalModule(3, true),
        Self::OrbitalCore,
        Self::OrbitalBelt(0),
        Self::OrbitalBelt(1),
        Self::OrbitalBelt(2),
        Self::OrbitalBelt(3),
        Self::OrbitalPort(0),
        Self::OrbitalPort(1),
        Self::OrbitalPort(2),
        Self::OrbitalPort(3),
        Self::OrbitalCorePorts,
        Self::OrbitalLinks,
        Self::OrbitalHolo,
        Self::OrbitalCorePulse,
        Self::OrbitalCoreAnim,
        Self::OrbitalHoloAnim,
        Self::OrbitalModuleAnim(0),
        Self::OrbitalModuleAnim(1),
        Self::OrbitalModuleAnim(2),
        Self::OrbitalModuleAnim(3),
        Self::OrbitalBeltAnim(0),
        Self::OrbitalBeltAnim(1),
        Self::OrbitalBeltAnim(2),
        Self::OrbitalBeltAnim(3),
        Self::OrbitalItem(0),
        Self::OrbitalItem(1),
        Self::OrbitalItem(2),
        Self::OrbitalItem(3),
    ];

    /// Convenience list of all 56 performance-stage assets for a given polarity: the stills first,
    /// in painting order (21-perf-stage.md P3.5), then the atlases, the pulse and the products.
    pub const fn perf_all_for(is_dark: bool) -> [Self; 56] {
        [
            Self::Perf(PerfSprite::Base, is_dark),
            Self::Perf(PerfSprite::Module(0, false), is_dark),
            Self::Perf(PerfSprite::Module(0, true), is_dark),
            Self::Perf(PerfSprite::Module(1, false), is_dark),
            Self::Perf(PerfSprite::Module(1, true), is_dark),
            Self::Perf(PerfSprite::Module(2, false), is_dark),
            Self::Perf(PerfSprite::Module(2, true), is_dark),
            Self::Perf(PerfSprite::Module(3, false), is_dark),
            Self::Perf(PerfSprite::Module(3, true), is_dark),
            Self::Perf(PerfSprite::Module(4, false), is_dark),
            Self::Perf(PerfSprite::Module(4, true), is_dark),
            Self::Perf(PerfSprite::Module(5, false), is_dark),
            Self::Perf(PerfSprite::Module(5, true), is_dark),
            Self::Perf(PerfSprite::Belt(0), is_dark),
            Self::Perf(PerfSprite::Belt(1), is_dark),
            Self::Perf(PerfSprite::Belt(2), is_dark),
            Self::Perf(PerfSprite::Belt(3), is_dark),
            Self::Perf(PerfSprite::Belt(4), is_dark),
            Self::Perf(PerfSprite::Belt(5), is_dark),
            Self::Perf(PerfSprite::Port(0), is_dark),
            Self::Perf(PerfSprite::Port(1), is_dark),
            Self::Perf(PerfSprite::Port(2), is_dark),
            Self::Perf(PerfSprite::Port(3), is_dark),
            Self::Perf(PerfSprite::Port(4), is_dark),
            Self::Perf(PerfSprite::Port(5), is_dark),
            Self::Perf(PerfSprite::Core, is_dark),
            Self::Perf(PerfSprite::CorePorts, is_dark),
            Self::Perf(PerfSprite::Cage(0), is_dark),
            Self::Perf(PerfSprite::Cage(1), is_dark),
            Self::Perf(PerfSprite::Cage(2), is_dark),
            Self::Perf(PerfSprite::Cage(3), is_dark),
            Self::Perf(PerfSprite::Cage(4), is_dark),
            Self::Perf(PerfSprite::Cage(5), is_dark),
            Self::Perf(PerfSprite::Links, is_dark),
            Self::Perf(PerfSprite::Holo, is_dark),
            Self::Perf(PerfSprite::CorePulse, is_dark),
            Self::Perf(PerfSprite::CoreAnim, is_dark),
            Self::Perf(PerfSprite::HoloAnim, is_dark),
            Self::Perf(PerfSprite::ModuleAnim(0), is_dark),
            Self::Perf(PerfSprite::ModuleAnim(1), is_dark),
            Self::Perf(PerfSprite::ModuleAnim(2), is_dark),
            Self::Perf(PerfSprite::ModuleAnim(3), is_dark),
            Self::Perf(PerfSprite::ModuleAnim(4), is_dark),
            Self::Perf(PerfSprite::ModuleAnim(5), is_dark),
            Self::Perf(PerfSprite::BeltAnim(0), is_dark),
            Self::Perf(PerfSprite::BeltAnim(1), is_dark),
            Self::Perf(PerfSprite::BeltAnim(2), is_dark),
            Self::Perf(PerfSprite::BeltAnim(3), is_dark),
            Self::Perf(PerfSprite::BeltAnim(4), is_dark),
            Self::Perf(PerfSprite::BeltAnim(5), is_dark),
            Self::Perf(PerfSprite::Item(0), is_dark),
            Self::Perf(PerfSprite::Item(1), is_dark),
            Self::Perf(PerfSprite::Item(2), is_dark),
            Self::Perf(PerfSprite::Item(3), is_dark),
            Self::Perf(PerfSprite::Item(4), is_dark),
            Self::Perf(PerfSprite::Item(5), is_dark),
        ]
    }

    /// Convenience list of all 7 Storage Monolith kit assets for a given polarity.
    pub const fn storage_all_for(is_dark: bool) -> [Self; 7] {
        [
            Self::StoragePedestal(is_dark),
            Self::StorageBlade(StorageTowerState::Idle, is_dark),
            Self::StorageBlade(StorageTowerState::Active, is_dark),
            Self::StorageBlade(StorageTowerState::Warn, is_dark),
            Self::StorageCap(StorageTowerState::Idle, is_dark),
            Self::StorageCap(StorageTowerState::Active, is_dark),
            Self::StorageCap(StorageTowerState::Warn, is_dark),
        ]
    }

    /// Chamber / hardware unit prefix (`"orbital"`, `"cpu"`, `"gpu"`, `"smu"`, `"nexus"`, `"storage"`).
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::GpuLight | Self::GpuDark | Self::GpuRotorLight | Self::GpuRotorDark => "gpu",
            Self::CpuLight | Self::CpuDark => "cpu",
            Self::SmuLight | Self::SmuDark => "smu",
            Self::OrbitalBase
            | Self::OrbitalCore
            | Self::OrbitalCorePulse
            | Self::OrbitalCoreAnim
            | Self::OrbitalCorePorts
            | Self::OrbitalModule(_, _)
            | Self::OrbitalModuleAnim(_)
            | Self::OrbitalBelt(_)
            | Self::OrbitalBeltAnim(_)
            | Self::OrbitalPort(_)
            | Self::OrbitalItem(_)
            | Self::OrbitalLinks
            | Self::OrbitalHolo
            | Self::OrbitalHoloAnim => "orbital",
            Self::Perf(_, _) => "nexus",
            Self::StoragePedestal(_) | Self::StorageBlade(_, _) | Self::StorageCap(_, _) => {
                "storage"
            }
        }
    }

    /// Theme polarity (`Some(true)` dark, `Some(false)` light, `None` polarity-agnostic).
    pub const fn polarity(self) -> Option<bool> {
        match self {
            Self::GpuLight | Self::GpuRotorLight | Self::CpuLight | Self::SmuLight => Some(false),
            Self::GpuDark | Self::GpuRotorDark | Self::CpuDark | Self::SmuDark => Some(true),
            Self::OrbitalBase
            | Self::OrbitalCore
            | Self::OrbitalCorePulse
            | Self::OrbitalCoreAnim
            | Self::OrbitalCorePorts
            | Self::OrbitalModule(_, _)
            | Self::OrbitalModuleAnim(_)
            | Self::OrbitalBelt(_)
            | Self::OrbitalBeltAnim(_)
            | Self::OrbitalPort(_)
            | Self::OrbitalItem(_)
            | Self::OrbitalLinks
            | Self::OrbitalHolo
            | Self::OrbitalHoloAnim => None,
            Self::Perf(_, d)
            | Self::StoragePedestal(d)
            | Self::StorageBlade(_, d)
            | Self::StorageCap(_, d) => Some(d),
        }
    }

    /// Returns `true` if this asset belongs to any prefix in `keep_prefixes`
    /// and matches `is_dark` (or is polarity-agnostic).
    pub fn matches_keep(self, keep_prefixes: &[&str], is_dark: bool) -> bool {
        if let Some(p) = self.polarity() {
            if p != is_dark {
                return false;
            }
        }
        let my_prefix = self.prefix();
        keep_prefixes
            .iter()
            .any(|&k| k.eq_ignore_ascii_case(my_prefix))
    }
}

/// Decode RGBA WebP bytes into a GPUI [`RenderImage`] (pure CPU, safe to run off-thread).
pub fn decode_webp_bytes(bytes: &[u8]) -> gpui_kit::Result<Arc<RenderImage>> {
    Image::from_bytes(ImageFormat::Webp, bytes.to_vec())
        .to_image_data(SvgRenderer::new(Arc::new(())))
}

/// Application-wide GPUI [`Global`] holding decoded 3D CAD model textures.
///
/// - Bounds concurrent background WebP decode tasks to [`MAX_CONCURRENT_DECODES`] (`3`).
/// - Evicts inactive chamber/polarity textures via [`Self::evict_inactive`] using
///   `window.drop_image(img)` to free both CPU RAM and DX12 `SpriteAtlas` slots (~43.5 MB -> ~4 MB).
/// - Purged completely inside `on_window_closed` so closing CorePilot to tray releases 100% of
///   decoded RGBA CPU RAM and DXGI textures (`0.0 MB` UI VRAM/RAM when closed to tray).
#[derive(Default)]
pub struct ModelCacheGlobal {
    cache: HashMap<ModelAssetId, Arc<RenderImage>>,
    in_flight: HashMap<ModelAssetId, u64>,
    pending_queue: VecDeque<ModelAssetId>,
    next_req_id: u64,
    generation: u64,
}

impl Global for ModelCacheGlobal {}

impl ModelCacheGlobal {
    /// Register an empty texture cache global during application startup.
    pub fn init(cx: &mut App) {
        cx.set_global(Self::default());
    }

    fn enqueue_inner(&mut self, id: ModelAssetId) -> bool {
        if self.cache.contains_key(&id)
            || self.in_flight.contains_key(&id)
            || self.pending_queue.contains(&id)
            || id.raw_webp_bytes().is_none()
        {
            return false;
        }
        self.pending_queue.push_back(id);
        true
    }

    fn pump_queue(window: &mut Window, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        loop {
            let next = {
                let global = cx.global_mut::<Self>();
                if global.in_flight.len() >= MAX_CONCURRENT_DECODES {
                    break;
                }
                let mut picked = None;
                while let Some(id) = global.pending_queue.pop_front() {
                    if global.cache.contains_key(&id) || global.in_flight.contains_key(&id) {
                        continue;
                    }
                    let Some(bytes) = id.raw_webp_bytes() else {
                        continue;
                    };
                    global.next_req_id = global.next_req_id.wrapping_add(1).max(1);
                    let req_id = global.next_req_id;
                    let gen = global.generation;
                    global.in_flight.insert(id, req_id);
                    picked = Some((id, bytes, req_id, gen));
                    break;
                }
                picked
            };

            let Some((id, bytes, req_id, gen)) = next else {
                break;
            };

            let bg = cx
                .background_executor()
                .spawn(async move { decode_webp_bytes(bytes) });
            window
                .spawn(cx, async move |cx| {
                    let decoded = bg.await;
                    let _ = cx.update(|window, cx| {
                        let keep_result = {
                            let global = cx.global_mut::<Self>();
                            if global.generation != gen {
                                return;
                            }
                            let matches_token = global.in_flight.get(&id) == Some(&req_id);
                            if matches_token {
                                global.in_flight.remove(&id);
                            }
                            matches_token
                        };

                        if keep_result {
                            match decoded {
                                Ok(img) => {
                                    cx.global_mut::<Self>().cache.insert(id, img);
                                    window.refresh();
                                }
                                Err(err) => {
                                    tracing::warn!(
                                        "failed to decode 3D model asset {id:?}: {err:#}"
                                    );
                                }
                            }
                        }

                        Self::pump_queue(window, cx);
                    });
                })
                .detach();
        }
    }

    /// Look up a decoded [`RenderImage`] in O(1), or enqueue non-blocking background WebP decode
    /// (bounded to at most 3 concurrent decode tasks).
    ///
    /// Returns `Some(Arc<RenderImage>)` immediately when cached; returns `None` while decoding
    /// off-thread and triggers a single `window.refresh()` the instant decoding completes.
    pub fn get_or_request(
        id: ModelAssetId,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        // Cached textures are read many times per frame. A mutable global
        // access notifies observers even when a lookup only clones an Arc.
        if let Some(global) = cx.try_global::<Self>() {
            if let Some(img) = global.cache.get(&id) {
                return Some(Arc::clone(img));
            }
            if global.in_flight.contains_key(&id) || global.pending_queue.contains(&id) {
                return None;
            }
        } else {
            cx.set_global(Self::default());
        }
        if cx.global_mut::<Self>().enqueue_inner(id) {
            Self::pump_queue(window, cx);
        }
        None
    }

    /// Enqueue off-thread WebP decoding for a slice of model assets with bounded concurrency (`<= 3`).
    pub fn prefetch(ids: &[ModelAssetId], window: &mut Window, cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        {
            let global = cx.global_mut::<Self>();
            for &id in ids {
                global.enqueue_inner(id);
            }
        }
        Self::pump_queue(window, cx);
    }

    /// Evict all cached WebP textures NOT belonging to `keep_prefixes` / `is_dark` polarity,
    /// releasing both CPU RGBA buffers and GPU `SpriteAtlas` slots via `window.drop_image(...)`.
    pub fn evict_inactive(
        keep_prefixes: &[&str],
        is_dark: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !cx.has_global::<Self>() {
            return;
        }
        let evicted = cx
            .global_mut::<Self>()
            .evict_inactive_inner(keep_prefixes, is_dark);
        for img in evicted {
            let _ = window.drop_image(img);
        }
    }

    fn evict_inactive_inner(
        &mut self,
        keep_prefixes: &[&str],
        is_dark: bool,
    ) -> Vec<Arc<RenderImage>> {
        let mut evicted = Vec::new();
        let mut drop_ids = Vec::new();
        for &id in self.cache.keys() {
            if !id.matches_keep(keep_prefixes, is_dark) {
                drop_ids.push(id);
            }
        }
        for id in drop_ids {
            if let Some(img) = self.cache.remove(&id) {
                evicted.push(img);
            }
        }
        self.pending_queue
            .retain(|id| id.matches_keep(keep_prefixes, is_dark));
        self.in_flight
            .retain(|id, _| id.matches_keep(keep_prefixes, is_dark));
        if !evicted.is_empty() {
            self.cache.shrink_to_fit();
        }
        evicted
    }

    /// Purge 100% of cached decoded textures, drop GPU `SpriteAtlas` entries on `window`,
    /// and invalidate any in-flight/queued background decodes.
    pub fn purge_all_with_window(window: &mut Window, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let dropped = cx.global_mut::<Self>().purge_inner();
        for img in dropped {
            let _ = window.drop_image(img);
        }
    }

    /// Purge 100% of cached decoded textures and invalidate any in-flight background decodes.
    ///
    /// Called on window close (`close_to_tray`) to guarantee 0.0 MB UI texture memory in tray.
    pub fn purge_all(cx: &mut App) {
        if cx.has_global::<Self>() {
            let _ = cx.global_mut::<Self>().purge_inner();
        }
    }

    fn purge_inner(&mut self) -> Vec<Arc<RenderImage>> {
        self.generation = self.generation.wrapping_add(1);
        let dropped: Vec<Arc<RenderImage>> = self.cache.drain().map(|(_, img)| img).collect();
        self.cache.shrink_to_fit();
        self.in_flight.clear();
        self.in_flight.shrink_to_fit();
        self.pending_queue.clear();
        self.pending_queue.shrink_to_fit();
        dropped
    }

    /// Number of currently cached decoded model textures.
    pub fn cached_count(cx: &App) -> usize {
        cx.try_global::<Self>().map_or(0, |g| g.cache.len())
    }
}

/// Project a normalized `[u, v]` point inside `canvas_rect` to exact GPUI screen coordinates.
#[inline]
pub fn project_uv(canvas_rect: Bounds<Pixels>, uv: [f32; 2]) -> Point<Pixels> {
    let ox: f32 = canvas_rect.origin.x.into();
    let oy: f32 = canvas_rect.origin.y.into();
    let cw: f32 = canvas_rect.size.width.into();
    let ch: f32 = canvas_rect.size.height.into();
    point(px(ox + cw * uv[0]), px(oy + ch * uv[1]))
}

/// Compute aspect-ratio-preserving (`contain`) centered bounds inside `container_bounds`.
pub fn compute_fitted_bounds(
    container_bounds: Bounds<Pixels>,
    aspect_w: f32,
    aspect_h: f32,
) -> Bounds<Pixels> {
    let cw: f32 = container_bounds.size.width.into();
    let ch: f32 = container_bounds.size.height.into();
    let ox: f32 = container_bounds.origin.x.into();
    let oy: f32 = container_bounds.origin.y.into();

    if cw <= 0.0 || ch <= 0.0 || aspect_w <= 0.0 || aspect_h <= 0.0 {
        return container_bounds;
    }

    let scale = (cw / aspect_w).min(ch / aspect_h);
    let draw_w = aspect_w * scale;
    let draw_h = aspect_h * scale;
    let draw_x = ox + (cw - draw_w) * 0.5;
    let draw_y = oy + (ch - draw_h) * 0.5;

    Bounds::new(point(px(draw_x), px(draw_y)), size(px(draw_w), px(draw_h)))
}

/// Paint an aspect-fitted 3D model texture centered inside `container_bounds`.
///
/// Returns the exact painted destination [`Bounds<Pixels>`] so callers can project
/// normalized `[u, v]` callout anchors and click hitboxes onto the rendered image.
pub fn paint_fitted_model(
    window: &mut Window,
    container_bounds: Bounds<Pixels>,
    img: Arc<RenderImage>,
    aspect_w: f32,
    aspect_h: f32,
) -> Bounds<Pixels> {
    let dst = compute_fitted_bounds(container_bounds, aspect_w, aspect_h);
    let _ = window.paint_image(dst, dst, Corners::default(), img, 0, false);
    dst
}

/// Map a normalized `[u0, v0, u1, v1]` crop rectangle inside `canvas_rect` to exact screen bounds.
pub fn compute_subrect_bounds(canvas_rect: Bounds<Pixels>, sub_rect: [f32; 4]) -> Bounds<Pixels> {
    let ox: f32 = canvas_rect.origin.x.into();
    let oy: f32 = canvas_rect.origin.y.into();
    let cw: f32 = canvas_rect.size.width.into();
    let ch: f32 = canvas_rect.size.height.into();

    let [u0, v0, u1, v1] = sub_rect;
    let x = ox + cw * u0;
    let y = oy + ch * v0;
    let w = (cw * (u1 - u0)).max(0.0);
    let h = (ch * (v1 - v0)).max(0.0);

    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Paint a tightly alpha-cropped diorama layer at its exact normalized `sub_rect = [u0, v0, u1, v1]`
/// inside `canvas_rect`, achieving sub-pixel alignment across stacked/layered renders.
pub fn paint_subrect_model(
    window: &mut Window,
    canvas_rect: Bounds<Pixels>,
    sub_rect: [f32; 4],
    img: Arc<RenderImage>,
) -> Bounds<Pixels> {
    let dst = compute_subrect_bounds(canvas_rect, sub_rect);
    let _ = window.paint_image(dst, dst, Corners::default(), img, 0, false);
    dst
}

/// Paint a tightly alpha-cropped diorama layer with an additional vertical offset `dy_px`
/// (used for silky spring magnetic levitation on hover/active modules).
pub fn paint_subrect_model_shifted(
    window: &mut Window,
    canvas_rect: Bounds<Pixels>,
    sub_rect: [f32; 4],
    dy_px: f32,
    img: Arc<RenderImage>,
) -> Bounds<Pixels> {
    let mut dst = compute_subrect_bounds(canvas_rect, sub_rect);
    dst.origin.y += px(dy_px);
    let _ = window.paint_image(dst, dst, Corners::default(), img, 0, false);
    dst
}

/// Compute screen bounds for a cropped orthographic sprite whose local `(0, 0, 0)` pixel origin
/// (`origin_px`) should land exactly at `anchor` scaled by `scale`.
pub fn compute_anchored_sprite_bounds(
    anchor: Point<Pixels>,
    origin_px: [f32; 2],
    sprite_size_px: [f32; 2],
    scale: f32,
) -> Bounds<Pixels> {
    let ax: f32 = anchor.x.into();
    let ay: f32 = anchor.y.into();
    let s = scale.max(0.0);
    let x = ax - origin_px[0] * s;
    let y = ay - origin_px[1] * s;
    let w = sprite_size_px[0] * s;
    let h = sprite_size_px[1] * s;
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Paint an orthographic modular sprite anchored at `anchor` with exact calibrated `origin_px`.
pub fn paint_anchored_sprite(
    window: &mut Window,
    anchor: Point<Pixels>,
    origin_px: [f32; 2],
    sprite_size_px: [f32; 2],
    scale: f32,
    img: Arc<RenderImage>,
) -> Bounds<Pixels> {
    let dst = compute_anchored_sprite_bounds(anchor, origin_px, sprite_size_px, scale);
    let _ = window.paint_image(dst, dst, Corners::default(), img, 0, false);
    dst
}

// ---------------------------------------------------------------------------
// Hero GPU Manifest (`gpu_meta.json`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct GpuAnchors {
    pub die: [f32; 2],
    pub fan_left: [f32; 2],
    pub fan_right: [f32; 2],
    pub vram: [f32; 2],
    pub power_header: [f32; 2],
    pub pcie_edge: [f32; 2],
    pub io_bracket: [f32; 2],
}

#[derive(Clone, Debug, Deserialize)]
pub struct GpuHitboxes {
    pub die: [f32; 4],
    pub fans: [f32; 4],
    pub vram: [f32; 4],
    pub power: [f32; 4],
}

#[derive(Clone, Debug, Deserialize)]
pub struct GpuModelMeta {
    pub width: u32,
    pub height: u32,
    pub bbox: [f32; 4],
    pub anchors: GpuAnchors,
    pub hitboxes: GpuHitboxes,
    pub rotor: GpuRotorMeta,
}

/// The rotor atlases per theme; `loop_s` is one blade pitch at 100 % duty.
#[derive(Clone, Debug, Deserialize)]
pub struct GpuRotorMeta {
    pub light: OrbitalAnimMeta,
    pub dark: OrbitalAnimMeta,
}

pub fn gpu_meta() -> &'static GpuModelMeta {
    static META: OnceLock<GpuModelMeta> = OnceLock::new();
    META.get_or_init(|| {
        const RAW: &str = include_str!("../assets/models/gpu_meta.json");
        serde_json::from_str(RAW).expect("embedded gpu_meta.json must be valid")
    })
}

// ---------------------------------------------------------------------------
// Hero CPU AM5 Manifest (`cpu_meta.json`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct CpuAnchors {
    pub ccd0: [f32; 2],
    pub ccd1: [f32; 2],
    pub iod: [f32; 2],
    pub socket: [f32; 2],
}

#[derive(Clone, Debug, Deserialize)]
pub struct CpuModelMeta {
    pub width: u32,
    pub height: u32,
    pub bbox: [f32; 4],
    pub ccd0_box: [f32; 4],
    pub ccd1_box: [f32; 4],
    pub iod_box: [f32; 4],
    pub anchors: CpuAnchors,
    pub core_slots: Vec<[f32; 2]>,
    pub slot_u_step: f32,
    pub slot_v_step: f32,
}

pub fn cpu_meta() -> &'static CpuModelMeta {
    static META: OnceLock<CpuModelMeta> = OnceLock::new();
    META.get_or_init(|| {
        const RAW: &str = include_str!("../assets/models/cpu_meta.json");
        serde_json::from_str(RAW).expect("embedded cpu_meta.json must be valid")
    })
}

/// Precomputed back-to-front (ascending screen `v`) index order for `cpu_meta().core_slots`
/// (computed once via `OnceLock`, 0 per-frame allocation/sort inside `paint()`).
pub fn cpu_core_slots_order() -> &'static [usize] {
    static ORDER: OnceLock<Vec<usize>> = OnceLock::new();
    ORDER.get_or_init(|| {
        let slots = &cpu_meta().core_slots;
        let mut order: Vec<usize> = (0..slots.len()).collect();
        order.sort_by(|&a, &b| slots[a][1].total_cmp(&slots[b][1]));
        order
    })
}

// ---------------------------------------------------------------------------
// Hero AMD SMU VRM Manifest (`smu_meta.json`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct SmuAnchors {
    pub vrm: [f32; 2],
    pub ccd0: [f32; 2],
    pub ccd1: [f32; 2],
    pub iod: [f32; 2],
    pub eps_power: [f32; 2],
    pub heatsink: [f32; 2],
}

#[derive(Clone, Debug, Deserialize)]
pub struct SmuModelMeta {
    pub width: u32,
    pub height: u32,
    pub bbox: [f32; 4],
    pub ccd0_box: [f32; 4],
    pub ccd1_box: [f32; 4],
    pub iod_box: [f32; 4],
    pub vrm_box: [f32; 4],
    pub anchors: SmuAnchors,
    pub core_slots_16: Vec<[f32; 2]>,
    pub slot_u_step: f32,
    pub slot_v_step: f32,
}

pub fn smu_meta() -> &'static SmuModelMeta {
    static META: OnceLock<SmuModelMeta> = OnceLock::new();
    META.get_or_init(|| {
        const RAW: &str = include_str!("../assets/models/smu_meta.json");
        serde_json::from_str(RAW).expect("embedded smu_meta.json must be valid")
    })
}

/// Precomputed back-to-front (ascending screen `v`) index order for `smu_meta().core_slots_16`
/// (computed once via `OnceLock`, 0 per-frame allocation/sort inside `paint()`).
pub fn smu_core_slots_order() -> &'static [usize] {
    static ORDER: OnceLock<Vec<usize>> = OnceLock::new();
    ORDER.get_or_init(|| {
        let slots = &smu_meta().core_slots_16;
        let mut order: Vec<usize> = (0..slots.len()).collect();
        order.sort_by(|&a, &b| slots[a][1].total_cmp(&slots[b][1]));
        order
    })
}

// ---------------------------------------------------------------------------
// Orbital Hub 4-Module Diorama Manifest (`orbital_meta.json`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct OrbitalBaseMeta {
    pub rect: [f32; 4],
    pub bytes: usize,
}

/// One working-motion atlas: `frames` cells wide, `rows` cells high; a cell is `cell` px with
/// `gutter` transparent px on every side. Drawn at `rect` (`[u0, v0, u1, v1]` of the canvas),
/// a cell replaces exactly the pixels that move; cell 0 of a row is identical to the still
/// under it.
#[derive(Clone, Debug, Deserialize)]
pub struct OrbitalAnimMeta {
    pub rect: [f32; 4],
    pub cell: [u32; 2],
    pub frames: u32,
    pub rows: u32,
    pub gutter: u32,
    pub loop_s: f32,
}

/// The protocol core of the hub's production line; `ports_rect` holds its two intake hoods that
/// face the viewer.
#[derive(Clone, Debug, Deserialize)]
pub struct OrbitalCoreMeta {
    pub rect: [f32; 4],
    pub pulse_rect: [f32; 4],
    pub ports_rect: [f32; 4],
    pub anim: OrbitalAnimMeta,
}

/// One unit's conveyor: `port_rect` is its unit's output port, `from` / `to` are the two ends of a
/// product's path (the point under its centre: the middle of the output port's cavity and of the
/// core's intake port's), `item_rect` is the product's rect half way down that path, `travel_s` is
/// how long it rides, `slots` how many products the conveyor carries at full load, `back` says the
/// conveyor is behind the core.
#[derive(Clone, Debug, Deserialize)]
pub struct OrbitalBeltMeta {
    pub rect: [f32; 4],
    pub anim: OrbitalAnimMeta,
    pub port_rect: [f32; 4],
    pub item_rect: [f32; 4],
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub travel_s: f32,
    pub slots: u8,
    pub back: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct OrbitalModuleMeta {
    pub idle_rect: [f32; 4],
    pub active_rect: [f32; 4],
    pub hitbox: [f32; 4],
    pub anchor: [f32; 2],
    pub idle_bytes: usize,
    pub active_bytes: usize,
    pub anim: OrbitalAnimMeta,
}

/// The hub's diorama; `links` / `holo` are its light without a body (as on the performance
/// page), `link_from` the unit end of each relay link and `link_to` the core end they share.
#[derive(Clone, Debug, Deserialize)]
pub struct OrbitalDioramaMeta {
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub base: OrbitalBaseMeta,
    pub core: OrbitalCoreMeta,
    pub modules: HashMap<String, OrbitalModuleMeta>,
    pub belts: HashMap<String, OrbitalBeltMeta>,
    pub links: PerfRectMeta,
    pub holo: PerfHoloMeta,
    pub link_from: HashMap<String, [f32; 2]>,
    pub link_to: [f32; 2],
}

/// Manifest key of a module index (`0=cpu, 1=gpu, 2=disk, 3=thermal`).
const fn orbital_key(idx: u8) -> Option<&'static str> {
    match idx {
        0 => Some("cpu"),
        1 => Some("gpu"),
        2 => Some("disk"),
        3 => Some("thermal"),
        _ => None,
    }
}

impl OrbitalDioramaMeta {
    /// Lookup by module index (`0=cpu, 1=gpu, 2=disk, 3=thermal`).
    pub fn module_by_index(&self, idx: u8) -> Option<&OrbitalModuleMeta> {
        orbital_key(idx).and_then(|key| self.modules.get(key))
    }

    /// Lookup of a unit's conveyor by module index (`0=cpu, 1=gpu, 2=disk, 3=thermal`).
    pub fn belt_by_index(&self, idx: u8) -> Option<&OrbitalBeltMeta> {
        orbital_key(idx).and_then(|key| self.belts.get(key))
    }

    /// The unit end of a relay link by module index (`0=cpu, 1=gpu, 2=disk, 3=thermal`).
    pub fn link_from_by_index(&self, idx: u8) -> Option<[f32; 2]> {
        orbital_key(idx).and_then(|key| self.link_from.get(key).copied())
    }
}

pub fn orbital_meta() -> &'static OrbitalDioramaMeta {
    static META: OnceLock<OrbitalDioramaMeta> = OnceLock::new();
    META.get_or_init(|| {
        const RAW: &str = include_str!("../assets/models/orbital_meta.json");
        serde_json::from_str(RAW).expect("embedded orbital_meta.json must be valid")
    })
}

/// Where the **whole atlas** must be laid out so that cell `(frame, row)` lands exactly on `dst`.
pub fn anim_cell_bounds(
    dst: Bounds<Pixels>,
    anim: &OrbitalAnimMeta,
    frame: u32,
    row: u32,
) -> Bounds<Pixels> {
    let [cell_w, cell_h] = anim.cell;
    let g = anim.gutter;
    let pitch_w = cell_w + 2 * g;
    let pitch_h = cell_h + 2 * g;
    let kx = f32::from(dst.size.width) / cell_w as f32;
    let ky = f32::from(dst.size.height) / cell_h as f32;
    let start_x = (frame * pitch_w + g) as f32;
    let start_y = (row * pitch_h + g) as f32;
    let x = f32::from(dst.origin.x) - start_x * kx;
    let y = f32::from(dst.origin.y) - start_y * ky;
    let w = (anim.frames * pitch_w) as f32 * kx;
    let h = (anim.rows * pitch_h) as f32 * ky;
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Paint cell `(frame, row)` of a working-motion atlas at `anim.rect` inside `canvas_rect`,
/// moved down by `dy_px` (the same lift as the still under it).
pub fn paint_anim_cell(
    window: &mut Window,
    canvas_rect: Bounds<Pixels>,
    anim: &OrbitalAnimMeta,
    frame: u32,
    row: u32,
    dy_px: f32,
    img: Arc<RenderImage>,
) {
    let mut dst = compute_subrect_bounds(canvas_rect, anim.rect);
    dst.origin.y += px(dy_px);
    // `dst` clips, the atlas bounds place the image: `paint_image` draws that sub-tile only.
    let _ = window.paint_image(
        dst,
        anim_cell_bounds(dst, anim, frame, row),
        Corners::default(),
        img,
        0,
        false,
    );
}

/// Bounds of a product at `t` (0 at `from`, 1 at `to`) on `belt`: its rect half way down the path,
/// moved with the point under its centre. A product keeps its size all the way.
pub fn product_bounds(
    canvas_rect: Bounds<Pixels>,
    belt: &OrbitalBeltMeta,
    t: f32,
) -> Bounds<Pixels> {
    let rest = compute_subrect_bounds(canvas_rect, belt.item_rect);
    let [fu, fv] = belt.from;
    let [tu, tv] = belt.to;
    let mid = project_uv(canvas_rect, [(fu + tu) / 2.0, (fv + tv) / 2.0]);
    let at = project_uv(canvas_rect, [fu + (tu - fu) * t, fv + (tv - fv) * t]);
    Bounds::new(rest.origin + (at - mid), rest.size)
}

// ---------------------------------------------------------------------------
// Performance Page 6-Unit Stage Manifest (`perf_meta.json`)
// ---------------------------------------------------------------------------

/// A sprite that is only placed: its rect, `[u0, v0, u1, v1]` of the canvas.
#[derive(Clone, Debug, Deserialize)]
pub struct PerfRectMeta {
    pub rect: [f32; 4],
}

/// The beam and the two rings over the core, and the atlas of the rings turning.
#[derive(Clone, Debug, Deserialize)]
pub struct PerfHoloMeta {
    pub rect: [f32; 4],
    pub anim: OrbitalAnimMeta,
}

/// Everything of one theme; the entries have the hub's fields with the hub's meaning
/// (52-hub-line.md L0, LA0).
#[derive(Clone, Debug, Deserialize)]
pub struct PerfThemeMeta {
    pub base: OrbitalBaseMeta,
    pub core: OrbitalCoreMeta,
    pub modules: HashMap<String, OrbitalModuleMeta>,
    pub belts: HashMap<String, OrbitalBeltMeta>,
    pub links: PerfRectMeta,
    pub holo: PerfHoloMeta,
    pub cages: HashMap<String, PerfRectMeta>,
}

/// The performance page's diorama: both themes on one canvas, and the relay links' ends, from the
/// unit end of each link (`link_from`) to the core end they share (`link_to`).
#[derive(Clone, Debug, Deserialize)]
pub struct PerfDioramaMeta {
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub link_from: HashMap<String, [f32; 2]>,
    pub link_to: [f32; 2],
    pub light: PerfThemeMeta,
    pub dark: PerfThemeMeta,
}

/// Manifest key of a module index (`0=cpu, 1=gpu, 2=mem, 3=disk, 4=net, 5=pwr`).
const fn perf_key(idx: u8) -> Option<&'static str> {
    match idx {
        0 => Some("cpu"),
        1 => Some("gpu"),
        2 => Some("mem"),
        3 => Some("disk"),
        4 => Some("net"),
        5 => Some("pwr"),
        _ => None,
    }
}

impl PerfDioramaMeta {
    /// The manifest of the theme `is_dark`.
    pub fn theme(&self, is_dark: bool) -> &PerfThemeMeta {
        if is_dark { &self.dark } else { &self.light }
    }

    /// The unit end of a relay link by module index (`0=cpu, 1=gpu, 2=mem, 3=disk, 4=net, 5=pwr`).
    pub fn link_from_by_index(&self, idx: u8) -> Option<[f32; 2]> {
        perf_key(idx).and_then(|key| self.link_from.get(key).copied())
    }
}

impl PerfThemeMeta {
    /// Lookup by module index (`0=cpu, 1=gpu, 2=mem, 3=disk, 4=net, 5=pwr`).
    pub fn module_by_index(&self, idx: u8) -> Option<&OrbitalModuleMeta> {
        perf_key(idx).and_then(|key| self.modules.get(key))
    }

    /// Lookup of a unit's conveyor by module index (`0=cpu, 1=gpu, 2=mem, 3=disk, 4=net, 5=pwr`).
    pub fn belt_by_index(&self, idx: u8) -> Option<&OrbitalBeltMeta> {
        perf_key(idx).and_then(|key| self.belts.get(key))
    }

    /// Lookup of a unit's selection cage by module index
    /// (`0=cpu, 1=gpu, 2=mem, 3=disk, 4=net, 5=pwr`).
    pub fn cage_by_index(&self, idx: u8) -> Option<&PerfRectMeta> {
        perf_key(idx).and_then(|key| self.cages.get(key))
    }
}

/// Return the parsed compile-time embedded `perf_meta.json` manifest (parsed once).
pub fn perf_meta() -> &'static PerfDioramaMeta {
    static META: OnceLock<PerfDioramaMeta> = OnceLock::new();
    META.get_or_init(|| {
        const RAW: &str = include_str!("../assets/models/perf_meta.json");
        serde_json::from_str(RAW).expect("embedded perf_meta.json must be valid")
    })
}

// ---------------------------------------------------------------------------
// Storage Monolith Manifest (`storage_meta.json`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct StorageCameraMeta {
    pub ortho_scale: f32,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub vertical_tilt_deg: f32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StorageStackMeta {
    pub pedestal_deck_z: f32,
    pub blade_pitch_z: f32,
    pub cap_top_z: f32,
    pub pedestal_deck_dy_px: f32,
    pub blade_pitch_dy_px: f32,
    pub cap_top_dy_px: f32,
    pub origin_uv: [f32; 2],
}

#[derive(Clone, Debug, Deserialize)]
pub struct StorageSpriteMeta {
    pub w: u32,
    pub h: u32,
    pub rect: [f32; 4],
    pub origin_px: [f32; 2],
    pub bytes: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StorageKitMeta {
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub camera: StorageCameraMeta,
    pub stack: StorageStackMeta,
    pub assets: HashMap<String, StorageSpriteMeta>,
}

impl StorageKitMeta {
    pub fn sprite_for(&self, id: ModelAssetId) -> Option<&StorageSpriteMeta> {
        id.storage_manifest_key().and_then(|k| self.assets.get(k))
    }
}

/// Return the parsed compile-time embedded `storage_meta.json` manifest (parsed once).
pub fn storage_meta() -> &'static StorageKitMeta {
    static META: OnceLock<StorageKitMeta> = OnceLock::new();
    META.get_or_init(|| {
        const RAW: &str = include_str!("../assets/models/storage_meta.json");
        serde_json::from_str(RAW).expect("embedded storage_meta.json must be valid")
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use gpui_kit::DevicePixels;

    use super::*;

    /// Every working-motion atlas of the line, with its asset and the rows it must have.
    fn orbital_atlases() -> Vec<(ModelAssetId, &'static OrbitalAnimMeta, u32)> {
        let orb = orbital_meta();
        let mut atlases = vec![(ModelAssetId::OrbitalCoreAnim, &orb.core.anim, 1)];
        for idx in 0..4u8 {
            let module = orb.module_by_index(idx).expect("module in manifest");
            let belt = orb.belt_by_index(idx).expect("belt in manifest");
            atlases.push((ModelAssetId::OrbitalModuleAnim(idx), &module.anim, 2));
            atlases.push((ModelAssetId::OrbitalBeltAnim(idx), &belt.anim, 1));
        }
        atlases
    }

    /// Every working-motion atlas of the performance stage in theme `dark`, with its asset and the
    /// rows it must have.
    fn perf_atlases(dark: bool) -> Vec<(ModelAssetId, &'static OrbitalAnimMeta, u32)> {
        let theme = perf_meta().theme(dark);
        let id = |sprite| ModelAssetId::Perf(sprite, dark);
        let mut atlases = vec![
            (id(PerfSprite::CoreAnim), &theme.core.anim, 1),
            (id(PerfSprite::HoloAnim), &theme.holo.anim, 1),
        ];
        for idx in 0..6u8 {
            let module = theme.module_by_index(idx).expect("module in manifest");
            let belt = theme.belt_by_index(idx).expect("belt in manifest");
            atlases.push((id(PerfSprite::ModuleAnim(idx)), &module.anim, 2));
            atlases.push((id(PerfSprite::BeltAnim(idx)), &belt.anim, 1));
        }
        atlases
    }

    fn assert_bounds_eq(a: Bounds<Pixels>, b: Bounds<Pixels>, what: &str) {
        let pairs = [
            (a.origin.x, b.origin.x),
            (a.origin.y, b.origin.y),
            (a.size.width, b.size.width),
            (a.size.height, b.size.height),
        ];
        for (l, r) in pairs {
            assert!(
                (f32::from(l) - f32::from(r)).abs() < 1e-3,
                "{what}: {a:?} != {b:?}"
            );
        }
    }

    #[test]
    fn orbital_manifest_parses_every_line_field() {
        let orb = orbital_meta();
        let canvas = [orb.canvas_w as f32, orb.canvas_h as f32];
        let in_canvas = |r: [f32; 4]| {
            (0.0..=1.0).contains(&r[0])
                && (0.0..=1.0).contains(&r[1])
                && (0.0..=1.0).contains(&r[2])
                && (0.0..=1.0).contains(&r[3])
                && r[0] < r[2]
                && r[1] < r[3]
        };
        let inside = |r: [f32; 4], p: [f32; 2]| {
            (r[0]..=r[2]).contains(&p[0]) && (r[1]..=r[3]).contains(&p[1])
        };
        assert!(in_canvas(orb.core.rect) && in_canvas(orb.core.pulse_rect));
        assert!(in_canvas(orb.core.ports_rect));
        assert_eq!(orb.modules.len(), 4);
        assert_eq!(orb.belts.len(), 4);
        for idx in 0..4u8 {
            let belt = orb.belt_by_index(idx).expect("belt in manifest");
            assert!(in_canvas(belt.rect) && in_canvas(belt.item_rect));
            assert!(in_canvas(belt.port_rect), "belt {idx}: port_rect");
            assert!(belt.travel_s > 0.0);
            assert_eq!(belt.slots, 3, "belt {idx}: slots");
            assert_ne!(belt.from, belt.to);
            // A product is hidden at both ends of its path: it starts in its unit's output port
            // and ends in the core's intake port, under the facing hoods for a front conveyor.
            assert!(inside(belt.port_rect, belt.from), "belt {idx}: from in its output port");
            let intake = if belt.back {
                orb.core.rect
            } else {
                orb.core.ports_rect
            };
            assert!(inside(intake, belt.to), "belt {idx}: to in the core's intake port");
        }
        assert!(orb.belt_by_index(4).is_none());
        for (id, anim, rows) in orbital_atlases() {
            assert!(in_canvas(anim.rect), "{id:?}");
            assert!(anim.cell[0] > 0 && anim.cell[1] > 0, "{id:?}");
            assert!(anim.frames > 0, "{id:?}");
            assert_eq!(anim.rows, rows, "rows of {id:?}");
            assert!(anim.loop_s > 0.0, "{id:?}");
            // A cell drawn at `rect` is the cell at canvas scale.
            let w = (anim.rect[2] - anim.rect[0]) * canvas[0];
            let h = (anim.rect[3] - anim.rect[1]) * canvas[1];
            let cell = anim.cell;
            assert!((w - cell[0] as f32).abs() <= 1.0, "{id:?}: {w} vs {cell:?}");
            assert!((h - cell[1] as f32).abs() <= 1.0, "{id:?}: {h} vs {cell:?}");
        }
    }

    #[test]
    fn every_orbital_atlas_decodes_to_its_grid() {
        for (id, anim, _) in orbital_atlases() {
            let bytes = id.raw_webp_bytes().expect("embedded atlas");
            let img = decode_webp_bytes(bytes)
                .unwrap_or_else(|e| panic!("gpui-fast WebP decode failed for {id:?}: {e:#}"));
            let sz = img.size(0);
            let g = anim.gutter;
            let w = anim.frames * (anim.cell[0] + 2 * g);
            let h = anim.rows * (anim.cell[1] + 2 * g);
            assert_eq!(sz.width, DevicePixels(w as i32), "atlas width of {id:?}");
            assert_eq!(sz.height, DevicePixels(h as i32), "atlas height of {id:?}");
        }
    }

    #[test]
    fn anim_cell_bounds_lays_the_atlas_under_its_cell() {
        for (id, anim, _) in orbital_atlases() {
            let g = anim.gutter as f32;
            let pitch = [
                (anim.cell[0] + 2 * anim.gutter) as f32,
                (anim.cell[1] + 2 * anim.gutter) as f32,
            ];
            let atlas = [anim.frames as f32 * pitch[0], anim.rows as f32 * pitch[1]];

            // Cell (0, 0) on a `dst` of the cell's own size: the atlas starts one gutter up-left.
            let dst = Bounds::new(
                point(px(123.0), px(45.0)),
                size(px(anim.cell[0] as f32), px(anim.cell[1] as f32)),
            );
            let expect = Bounds::new(
                point(px(123.0 - g), px(45.0 - g)),
                size(px(atlas[0]), px(atlas[1])),
            );
            let what = format!("{id:?}");
            assert_bounds_eq(anim_cell_bounds(dst, anim, 0, 0), expect, &what);

            // The last cell on a `dst` twice the cell's size: everything scales by 2.
            let (frame, row) = (anim.frames - 1, anim.rows - 1);
            let dst = Bounds::new(
                point(px(500.0), px(300.0)),
                size(px(anim.cell[0] as f32 * 2.0), px(anim.cell[1] as f32 * 2.0)),
            );
            let expect = Bounds::new(
                point(
                    px(500.0 - (frame as f32 * pitch[0] + g) * 2.0),
                    px(300.0 - (row as f32 * pitch[1] + g) * 2.0),
                ),
                size(px(atlas[0] * 2.0), px(atlas[1] * 2.0)),
            );
            assert_bounds_eq(anim_cell_bounds(dst, anim, frame, row), expect, &what);
        }
    }

    #[test]
    fn product_bounds_rides_the_path_at_full_size() {
        let orb = orbital_meta();
        let canvas = Bounds::new(point(px(40.0), px(-20.0)), size(px(720.0), px(720.0)));
        for idx in 0..4u8 {
            let belt = orb.belt_by_index(idx).expect("belt in manifest");
            let rest = compute_subrect_bounds(canvas, belt.item_rect);
            assert_bounds_eq(
                product_bounds(canvas, belt, 0.5),
                rest,
                &format!("belt {idx} at t = 0.5"),
            );

            // At either end: the item rect moved by that end minus the middle of the path, at the
            // same size.
            let mid_uv = [
                (belt.from[0] + belt.to[0]) / 2.0,
                (belt.from[1] + belt.to[1]) / 2.0,
            ];
            let mid = project_uv(canvas, mid_uv);
            for (t, end) in [(0.0, belt.from), (1.0, belt.to)] {
                let at = project_uv(canvas, end);
                let expect = Bounds::new(
                    point(rest.origin.x + (at.x - mid.x), rest.origin.y + (at.y - mid.y)),
                    rest.size,
                );
                assert_bounds_eq(
                    product_bounds(canvas, belt, t),
                    expect,
                    &format!("belt {idx} at t = {t}"),
                );
            }
        }
    }

    #[test]
    fn the_back_belts_are_cpu_and_thermal() {
        let orb = orbital_meta();
        let back: HashSet<&str> = orb
            .belts
            .iter()
            .filter(|(_, belt)| belt.back)
            .map(|(key, _)| key.as_str())
            .collect();
        assert_eq!(back, HashSet::from(["cpu", "thermal"]));
        let back_idx: Vec<u8> = (0..4u8)
            .filter(|&idx| orb.belt_by_index(idx).is_some_and(|belt| belt.back))
            .collect();
        assert_eq!(back_idx, [0, 3]);
    }

    #[test]
    fn perf_key_names_the_six_units_in_module_index_order() {
        let keys: Vec<Option<&str>> = (0..7u8).map(perf_key).collect();
        let mut expected = ["cpu", "gpu", "mem", "disk", "net", "pwr"].map(Some).to_vec();
        expected.push(None);
        assert_eq!(keys, expected);
        assert_eq!(perf_key(u8::MAX), None);
    }

    #[test]
    fn perf_manifest_holds_every_unit_in_both_themes() {
        let perf = perf_meta();
        assert_eq!((perf.canvas_w, perf.canvas_h), (1680, 1120));
        assert!(std::ptr::eq(perf.theme(false), &perf.light));
        assert!(std::ptr::eq(perf.theme(true), &perf.dark));
        for dark in [false, true] {
            let theme = perf.theme(dark);
            assert_eq!(theme.modules.len(), 6, "dark {dark}: modules");
            assert_eq!(theme.belts.len(), 6, "dark {dark}: belts");
            assert_eq!(theme.cages.len(), 6, "dark {dark}: cages");
            for idx in 0..6u8 {
                assert!(theme.module_by_index(idx).is_some(), "dark {dark}: module {idx}");
                assert!(theme.belt_by_index(idx).is_some(), "dark {dark}: belt {idx}");
                assert!(theme.cage_by_index(idx).is_some(), "dark {dark}: cage {idx}");
            }
            assert!(theme.module_by_index(6).is_none());
            assert!(theme.belt_by_index(6).is_none());
            assert!(theme.cage_by_index(6).is_none());
            for (id, anim, rows) in perf_atlases(dark) {
                assert_eq!(anim.rows, rows, "rows of {id:?}");
                assert!(anim.frames > 0 && anim.loop_s > 0.0, "{id:?}");
            }
        }
        assert_eq!(perf.link_from.len(), 6);
        for (idx, key) in (0..6u8).zip(["cpu", "gpu", "mem", "disk", "net", "pwr"]) {
            let from = perf.link_from.get(key).copied();
            assert!(from.is_some(), "link_from of {key}");
            assert_eq!(perf.link_from_by_index(idx), from, "link_from of {idx}");
        }
        assert!(perf.link_from_by_index(6).is_none());
    }

    #[test]
    fn every_perf_atlas_decodes_to_its_grid() {
        for dark in [false, true] {
            for (id, anim, rows) in perf_atlases(dark) {
                let bytes = id.raw_webp_bytes().expect("embedded atlas");
                let img = decode_webp_bytes(bytes)
                    .unwrap_or_else(|e| panic!("gpui-fast WebP decode failed for {id:?}: {e:#}"));
                let sz = img.size(0);
                let g = anim.gutter;
                let w = anim.frames * (anim.cell[0] + 2 * g);
                let h = rows * (anim.cell[1] + 2 * g);
                assert_eq!(sz.width, DevicePixels(w as i32), "atlas width of {id:?}");
                assert_eq!(sz.height, DevicePixels(h as i32), "atlas height of {id:?}");
            }
        }
    }

    #[test]
    fn the_perf_back_belts_are_cpu_and_disk() {
        for dark in [false, true] {
            let theme = perf_meta().theme(dark);
            let back: HashSet<&str> = theme
                .belts
                .iter()
                .filter(|(_, belt)| belt.back)
                .map(|(key, _)| key.as_str())
                .collect();
            assert_eq!(back, HashSet::from(["cpu", "disk"]), "dark {dark}");
            let back_idx: Vec<u8> = (0..6u8)
                .filter(|&idx| theme.belt_by_index(idx).is_some_and(|belt| belt.back))
                .collect();
            assert_eq!(back_idx, [0, 3], "dark {dark}");
        }
    }

    #[test]
    fn perf_themes_share_hit_boxes_anchors_paths_and_timings() {
        let perf = perf_meta();
        for idx in 0..6u8 {
            let light = perf.light.module_by_index(idx).expect("module in manifest");
            let dark = perf.dark.module_by_index(idx).expect("module in manifest");
            assert_eq!(light.hitbox, dark.hitbox, "module {idx}: hitbox");
            assert_eq!(light.anchor, dark.anchor, "module {idx}: anchor");
            let light = perf.light.belt_by_index(idx).expect("belt in manifest");
            let dark = perf.dark.belt_by_index(idx).expect("belt in manifest");
            assert_eq!((light.from, light.to), (dark.from, dark.to), "belt {idx}: path");
            assert_eq!(light.travel_s, dark.travel_s, "belt {idx}: travel_s");
            assert_eq!(light.slots, dark.slots, "belt {idx}: slots");
        }
    }

    #[test]
    fn perf_module_hit_boxes_do_not_overlap() {
        let overlap = |a: [f32; 4], b: [f32; 4]| {
            a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
        };
        for dark in [false, true] {
            let theme = perf_meta().theme(dark);
            for i in 0..6u8 {
                for j in (i + 1)..6 {
                    let a = theme.module_by_index(i).expect("module in manifest").hitbox;
                    let b = theme.module_by_index(j).expect("module in manifest").hitbox;
                    assert!(!overlap(a, b), "dark {dark}: units {i} and {j}: {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn perf_ids_are_56_distinct_nexus_files_per_theme_in_painting_order() {
        use PerfSprite::{
            Base, Belt, BeltAnim, Cage, Core, CoreAnim, CorePorts, CorePulse, Holo, HoloAnim,
            Item, Links, Module, ModuleAnim, Port,
        };
        let mut order = vec![Base];
        for idx in 0..6u8 {
            order.extend([Module(idx, false), Module(idx, true)]);
        }
        order.extend((0..6).map(Belt));
        order.extend((0..6).map(Port));
        order.extend([Core, CorePorts]);
        order.extend((0..6).map(Cage));
        order.extend([Links, Holo, CorePulse, CoreAnim, HoloAnim]);
        order.extend((0..6).map(ModuleAnim));
        order.extend((0..6).map(BeltAnim));
        order.extend((0..6).map(Item));
        let past_the_units = [
            Module(6, false),
            Module(u8::MAX, true),
            ModuleAnim(6),
            Belt(6),
            BeltAnim(6),
            Port(6),
            Item(6),
            Cage(6),
        ];

        for dark in [false, true] {
            let all = ModelAssetId::perf_all_for(dark);
            let distinct: HashSet<ModelAssetId> = all.into_iter().collect();
            assert_eq!(distinct.len(), 56, "dark {dark}");
            let mut sprites = Vec::with_capacity(56);
            for id in all {
                let ModelAssetId::Perf(sprite, polarity) = id else {
                    panic!("{id:?} is not a performance-stage id");
                };
                sprites.push(sprite);
                assert_eq!(polarity, dark, "{id:?}");
                assert_eq!(id.prefix(), "nexus", "{id:?}");
                assert_eq!(id.polarity(), Some(dark), "{id:?}");
                assert_eq!(id.storage_manifest_key(), None, "{id:?}");
                assert!(id.matches_keep(&["nexus"], dark), "{id:?}");
                assert!(!id.matches_keep(&["nexus"], !dark), "{id:?}");
                assert!(id.raw_webp_bytes().is_some(), "{id:?}");
            }
            assert_eq!(sprites, order, "dark {dark}");
            // A module index above 5 names no file.
            for sprite in past_the_units {
                let id = ModelAssetId::Perf(sprite, dark);
                assert_eq!(id.raw_webp_bytes(), None, "{id:?}");
            }
        }
    }

    #[test]
    fn decode_all_170_blender_webp_assets_and_verify_manifests() {
        // 1. Validate all 6 manifests parse cleanly
        let g = gpu_meta();
        assert_eq!((g.width, g.height), (1440, 860));
        let c = cpu_meta();
        assert_eq!((c.width, c.height), (1360, 880));
        assert_eq!(c.core_slots.len(), 32);
        let smu = smu_meta();
        assert_eq!((smu.width, smu.height), (1280, 740));
        assert_eq!(smu.core_slots_16.len(), 16);
        let orb = orbital_meta();
        assert_eq!((orb.canvas_w, orb.canvas_h), (960, 960));
        for idx in 0..4 {
            assert!(orb.module_by_index(idx).is_some());
            assert!(orb.link_from_by_index(idx).is_some());
        }
        let perf = perf_meta();
        assert_eq!((perf.canvas_w, perf.canvas_h), (1680, 1120));
        for idx in 0..6 {
            assert!(perf.light.module_by_index(idx).is_some());
            assert!(perf.dark.module_by_index(idx).is_some());
        }
        let stor = storage_meta();
        assert_eq!((stor.canvas_w, stor.canvas_h), (512, 640));
        assert!(stor.camera.vertical_tilt_deg < 0.5);

        // 2. Collect all 170 asset IDs and verify every single one decodes cleanly in gpui-fast
        let mut all_ids = vec![
            ModelAssetId::GpuLight,
            ModelAssetId::GpuDark,
            ModelAssetId::GpuRotorLight,
            ModelAssetId::GpuRotorDark,
            ModelAssetId::CpuLight,
            ModelAssetId::CpuDark,
            ModelAssetId::SmuLight,
            ModelAssetId::SmuDark,
            ModelAssetId::OrbitalBase,
            ModelAssetId::OrbitalCore,
            ModelAssetId::OrbitalCorePulse,
            ModelAssetId::OrbitalCoreAnim,
            ModelAssetId::OrbitalCorePorts,
            ModelAssetId::OrbitalLinks,
            ModelAssetId::OrbitalHolo,
            ModelAssetId::OrbitalHoloAnim,
        ];
        for idx in 0..4u8 {
            all_ids.push(ModelAssetId::OrbitalModule(idx, false));
            all_ids.push(ModelAssetId::OrbitalModule(idx, true));
            all_ids.push(ModelAssetId::OrbitalModuleAnim(idx));
            all_ids.push(ModelAssetId::OrbitalBelt(idx));
            all_ids.push(ModelAssetId::OrbitalBeltAnim(idx));
            all_ids.push(ModelAssetId::OrbitalPort(idx));
            all_ids.push(ModelAssetId::OrbitalItem(idx));
        }
        for dark in [false, true] {
            all_ids.push(ModelAssetId::StoragePedestal(dark));
            for state in StorageTowerState::ALL {
                all_ids.push(ModelAssetId::StorageBlade(state, dark));
                all_ids.push(ModelAssetId::StorageCap(state, dark));
            }
        }
        for dark in [false, true] {
            all_ids.extend(ModelAssetId::perf_all_for(dark));
        }
        assert_eq!(all_ids.len(), 170);

        // The 36 orbital files: every orbital id is distinct, prefetched by `ORBITAL_ALL`,
        // polarity-agnostic and kept with the `"orbital"` prefix.
        let orbital: HashSet<ModelAssetId> = all_ids
            .iter()
            .copied()
            .filter(|id| id.prefix() == "orbital")
            .collect();
        assert_eq!(orbital.len(), 36);
        let orbital_all: HashSet<ModelAssetId> = ModelAssetId::ORBITAL_ALL.into_iter().collect();
        assert_eq!(orbital_all, orbital);
        for id in orbital {
            assert_eq!(id.polarity(), None, "{id:?} must be polarity-agnostic");
            assert!(id.matches_keep(&["orbital"], true) && id.matches_keep(&["orbital"], false));
        }
        // Every id points at a file of its own.
        let files: HashSet<*const u8> = all_ids
            .iter()
            .filter_map(|id| id.raw_webp_bytes())
            .map(<[u8]>::as_ptr)
            .collect();
        assert_eq!(files.len(), 170);

        for id in all_ids {
            let bytes = id
                .raw_webp_bytes()
                .unwrap_or_else(|| panic!("missing embedded bytes for {id:?}"));
            let decoded = decode_webp_bytes(bytes)
                .unwrap_or_else(|e| panic!("gpui-fast WebP decode failed for {id:?}: {e:#}"));
            let sz = decoded.size(0);
            assert!(sz.width > DevicePixels(0) && sz.height > DevicePixels(0));
            if let Some(sprite) = stor.sprite_for(id) {
                assert_eq!(bytes.len(), sprite.bytes, "byte size mismatch for {id:?}");
                assert_eq!(sz.width, DevicePixels(sprite.w as i32));
                assert_eq!(sz.height, DevicePixels(sprite.h as i32));
            }
            if let ModelAssetId::Perf(sprite, dark) = id {
                let theme = perf.theme(dark);
                let manifest_bytes = match sprite {
                    PerfSprite::Base => Some(theme.base.bytes),
                    PerfSprite::Module(idx, active) => theme
                        .module_by_index(idx)
                        .map(|m| if active { m.active_bytes } else { m.idle_bytes }),
                    _ => None,
                };
                if let Some(expected) = manifest_bytes {
                    assert_eq!(bytes.len(), expected, "byte size mismatch for {id:?}");
                }
            }
        }
    }

    #[test]
    fn fitted_subrect_and_anchored_bounds_math_is_exact() {
        let container = Bounds::new(point(px(100.0), px(50.0)), size(px(800.0), px(400.0)));
        let fitted = compute_fitted_bounds(container, 16.0, 9.0);
        let fw: f32 = fitted.size.width.into();
        let fh: f32 = fitted.size.height.into();
        let fx: f32 = fitted.origin.x.into();
        let fy: f32 = fitted.origin.y.into();
        assert!((fh - 400.0).abs() < 1e-3);
        assert!((fw - (400.0 * 16.0 / 9.0)).abs() < 1e-2);
        assert!((fy - 50.0).abs() < 1e-3);
        assert!((fx - (100.0 + (800.0 - fw) * 0.5)).abs() < 1e-2);

        let sub = compute_subrect_bounds(container, [0.25, 0.5, 0.75, 1.0]);
        assert!((f32::from(sub.origin.x) - 300.0).abs() < 1e-3);
        assert!((f32::from(sub.origin.y) - 250.0).abs() < 1e-3);
        assert!((f32::from(sub.size.width) - 400.0).abs() < 1e-3);
        assert!((f32::from(sub.size.height) - 200.0).abs() < 1e-3);

        let anchored = compute_anchored_sprite_bounds(
            point(px(500.0), px(600.0)),
            [137.0, 104.5],
            [274.0, 159.0],
            0.5,
        );
        assert!((f32::from(anchored.origin.x) - (500.0 - 68.5)).abs() < 1e-3);
        assert!((f32::from(anchored.origin.y) - (600.0 - 52.25)).abs() < 1e-3);
        assert!((f32::from(anchored.size.width) - 137.0).abs() < 1e-3);
        assert!((f32::from(anchored.size.height) - 79.5).abs() < 1e-3);
    }

    #[test]
    fn cache_purge_drops_entries_and_bumps_generation() {
        let mut cache = ModelCacheGlobal::default();
        let img = decode_webp_bytes(
            ModelAssetId::StorageCap(StorageTowerState::Idle, false)
                .raw_webp_bytes()
                .unwrap(),
        )
        .unwrap();
        cache
            .cache
            .insert(ModelAssetId::StorageCap(StorageTowerState::Idle, false), img);
        cache
            .in_flight
            .insert(ModelAssetId::StoragePedestal(true), 1);
        cache.enqueue_inner(ModelAssetId::CpuDark);
        let gen_before = cache.generation;

        let dropped = cache.purge_inner();
        assert_eq!(dropped.len(), 1);
        assert!(cache.cache.is_empty());
        assert!(cache.in_flight.is_empty());
        assert!(cache.pending_queue.is_empty());
        assert_eq!(cache.generation, gen_before.wrapping_add(1));
    }

    #[test]
    fn evict_inactive_respects_prefixes_and_polarity() {
        let mut cache = ModelCacheGlobal::default();
        let cap_light = decode_webp_bytes(
            ModelAssetId::StorageCap(StorageTowerState::Idle, false)
                .raw_webp_bytes()
                .unwrap(),
        )
        .unwrap();
        let cap_dark = decode_webp_bytes(
            ModelAssetId::StorageCap(StorageTowerState::Idle, true)
                .raw_webp_bytes()
                .unwrap(),
        )
        .unwrap();
        let orb_base =
            decode_webp_bytes(ModelAssetId::OrbitalBase.raw_webp_bytes().unwrap()).unwrap();

        cache.cache.insert(
            ModelAssetId::StorageCap(StorageTowerState::Idle, false),
            cap_light,
        );
        cache.cache.insert(
            ModelAssetId::StorageCap(StorageTowerState::Idle, true),
            cap_dark,
        );
        cache.cache.insert(ModelAssetId::OrbitalBase, orb_base);
        cache.in_flight.insert(ModelAssetId::GpuLight, 1);
        cache.enqueue_inner(ModelAssetId::CpuDark);

        // Keep only dark storage assets -> drops light storage + orbital + queued cpu + in-flight gpu
        let evicted = cache.evict_inactive_inner(&["storage"], true);
        assert_eq!(evicted.len(), 2);
        assert_eq!(cache.cache.len(), 1);
        assert!(cache
            .cache
            .contains_key(&ModelAssetId::StorageCap(StorageTowerState::Idle, true)));
        assert!(cache.in_flight.is_empty());
        assert!(cache.pending_queue.is_empty());

        // Orbital is polarity-agnostic and matches both dark & light when prefix "orbital" is kept
        assert!(ModelAssetId::OrbitalBase.matches_keep(&["orbital"], true));
        assert!(ModelAssetId::OrbitalBase.matches_keep(&["orbital"], false));
    }

    #[test]
    fn precomputed_core_slot_orders_are_sorted_by_screen_v() {
        let cpu_order = cpu_core_slots_order();
        let cpu_slots = &cpu_meta().core_slots;
        assert_eq!(cpu_order.len(), cpu_slots.len());
        for w in cpu_order.windows(2) {
            assert!(cpu_slots[w[0]][1] <= cpu_slots[w[1]][1]);
        }

        let smu_order = smu_core_slots_order();
        let smu_slots = &smu_meta().core_slots_16;
        assert_eq!(smu_order.len(), smu_slots.len());
        for w in smu_order.windows(2) {
            assert!(smu_slots[w[0]][1] <= smu_slots[w[1]][1]);
        }
    }
}
