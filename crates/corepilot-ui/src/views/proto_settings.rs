//! Settings + Perf Recorder Targets + Network Repair + Updates & Debug (`PROTOCOLS // 03`).
//!
//! Endfield design system (`design-system/pages/40-protocols.md` P3): four `EfSectionTitle`
//! sections of `EfPlate` rows, a knob block for window opacity, a `motion::expand` drawer for the
//! record-target list, `EfDataBand` diagnostics and `EfConfirmBar` confirmations.
//! Zero UI-thread blocking IO: autostart (`schtasks`), network diagnose/repair (`ipconfig`/`netsh`),
//! file pickers (`rfd`), GitHub update checks (`reqwest`), and debug log exports run strictly off UI thread.

use std::collections::HashSet;
use std::rc::Rc;

use chrono::Local;
use corepilot_core::netfix::{self, NetCheck};
use corepilot_core::overlay_inject;
use corepilot_core::store::{
    self, FxTier as StoreFxTier, ListKind, RecordTarget, SettingsState, UiPersistState,
};
use corepilot_core::updater::{self, Flavor, UpdateInfo};
use corepilot_core::{CoreEvent, StoreSection, debug_log, win_util};
use corepilot_theme::ef::motion;
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfChip, EfConfirmBar, EfDataBand, EfDropdown,
    EfHazardBanner, EfIconButton, EfInput, EfKeyValue, EfPlate, EfReadout, EfSectionTitle,
    EfSegmented, EfSlider, EfTableRow, EfText, EfToggle, EfTone, IconButtonKind, ef_text,
};
use corepilot_theme::{EndfieldIcon, EndfieldMode, Lang, tf, tf_string};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::app_model::{CorePilotGlobal, sync_theme_globals_from_store};

const RELEASES_URL: &str = "https://github.com/SuzumiyaHaruhi719/CorePilot/releases/latest";

/// Record-target list item height (virtual list size and row height).
const REC_ROW_H: f32 = 40.0;
/// Drawer padding-top and gap between the add row and the list.
const REC_DRAWER_GAP: f32 = 8.0;
/// Add row height: the `EfInput` field is the tallest item.
const REC_ADD_ROW_H: f32 = 32.0;
/// Scrollbar gutter right of the record-target rows.
const REC_GUTTER: f32 = 10.0;

struct BgGuard(Option<Box<dyn FnOnce()>>);
impl Drop for BgGuard {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

const REPAIR_ACTIONS: [(&str, &str, &str); 5] = [
    ("flushDns", "刷新 DNS 缓存", "Flush DNS Cache"),
    ("renewDhcp", "重新获取 IP (DHCP)", "Renew DHCP IP"),
    ("resetWinsock", "重置网络接口目录", "Reset Network Sockets"),
    ("resetTcpip", "重置 TCP/IP 网络配置", "Reset TCP/IP Stack"),
    ("resetProxy", "重置系统代理直连", "Reset System Proxy"),
];

const THEME_STYLE_CHOICES: [(&str, &str, &str); 7] = [
    ("endfield", "终末地", "ENDFIELD"),
    ("graphite", "石墨", "GRAPHITE"),
    ("cyberpunk", "赛博", "CYBERPUNK"),
    ("midnight", "午夜", "MIDNIGHT"),
    ("terminal", "终端", "TERMINAL"),
    ("porcelain", "冷瓷", "PORCELAIN"),
    ("sandstone", "砂岩", "SANDSTONE"),
];

pub struct ProtoSettingsView {
    settings: SettingsState,
    ui_prefs: UiPersistState,
    record_targets: Vec<RecordTarget>,

    // Autostart (loaded async via schtasks; `None` while loading, shown as pending)
    autostart: Option<bool>,
    autostart_busy: bool,

    // Collapsible Perf Recorder whitelist/blacklist (virtualized)
    rec_targets_open: bool,
    rec_target_sizes: Rc<Vec<Size<Pixels>>>,
    rec_targets_scroll: VirtualListScrollHandle,
    rec_input: Entity<InputState>,
    rec_picking: bool,
    /// Names appended by the latest add; their rows enter from (0, 8) (G3 insert).
    rec_inserted: HashSet<String>,
    rec_insert_seq: u64,
    /// Swap key of the list; a removal swaps the whole list (G3 remove: parent swap).
    rec_remove_seq: u64,

    // Network diagnostics & repair
    net_diag_busy: bool,
    net_repair_busy: bool,
    net_checks: Vec<NetCheck>,
    net_diag_seq: u64,
    net_repair_results: Vec<NetCheck>,
    net_repair_seq: u64,
    selected_repairs: HashSet<&'static str>,
    confirm_net_repair: bool,
    confirm_amd_unlock: bool,

    // Updates & Debug export (`flavor` is probed off the UI thread; `None` until it arrives)
    flavor: Option<Flavor>,
    update_checking: bool,
    update_info: Option<UpdateInfo>,
    update_msg: Option<(bool, SharedString)>,
    update_msg_seq: u64,
    debug_exporting: bool,
    debug_msg: motion::Lingering<(bool, SharedString)>,
    debug_msg_seq: u64,

    _subs: Vec<Subscription>,
    _event_task: Task<()>,
    _autostart_task: Option<Task<()>>,
    /// Diagnose or repair; both methods refuse to start while either runs, so a running task is never replaced.
    _net_task: Option<Task<()>>,
    _update_task: Option<Task<()>>,
    _debug_task: Option<Task<()>>,
    _picker_task: Option<Task<()>>,
}

impl ProtoSettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let settings = rt.settings();
        let ui_prefs = rt.ui_prefs();
        let record_targets = rt.record_targets().targets;

        let rec_input = cx.new(|cx| InputState::new(window, cx));

        let subs = vec![cx.subscribe_in(
            &rec_input,
            window,
            |this, _state, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_manual_record_target(ListKind::White, window, cx);
                }
            },
        )];

        // Listen for external store updates
        let (tx, rx) = async_channel::bounded::<CoreEvent>(32);
        let mut bcast = rt.subscribe_events();
        let bg_handle = rt.spawn_bg(async move {
            loop {
                match bcast.recv().await {
                    Ok(
                        ev @ CoreEvent::StoreChanged(
                            StoreSection::Settings | StoreSection::Ui | StoreSection::RecordTargets,
                        ),
                    ) => {
                        if tx.is_closed() {
                            break;
                        }
                        let _ = tx.try_send(ev);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        if e.to_string().contains("closed") {
                            break;
                        }
                    }
                }
            }
        });
        let guard = BgGuard(Some(Box::new(move || bg_handle.abort())));
        let event_task = cx.spawn_in(window, async move |this, cx| {
            let _keep = guard;
            while let Ok(ev) = rx.recv().await {
                let ok = this.update_in(cx, |view, _, cx| {
                    // Our own writes already refreshed the view; their echo must not re-render.
                    let rt = CorePilotGlobal::runtime(cx);
                    let changed = match ev {
                        CoreEvent::StoreChanged(StoreSection::Settings) => {
                            replace_if_changed(&mut view.settings, rt.settings())
                        }
                        CoreEvent::StoreChanged(StoreSection::Ui) => {
                            replace_if_changed(&mut view.ui_prefs, rt.ui_prefs())
                        }
                        CoreEvent::StoreChanged(StoreSection::RecordTargets) => {
                            let targets = rt.record_targets().targets;
                            let changed = targets != view.record_targets;
                            if changed {
                                view.set_record_targets(targets);
                            }
                            changed
                        }
                        _ => false,
                    };
                    if changed {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        });

        let latest_update = rt.session_state().latest_update;
        let rec_target_sizes = Rc::new(vec![size(px(0.), px(REC_ROW_H)); record_targets.len()]);
        let mut view = Self {
            settings,
            ui_prefs,
            record_targets,
            autostart: None,
            autostart_busy: false,
            rec_targets_open: false,
            rec_target_sizes,
            rec_targets_scroll: VirtualListScrollHandle::new(),
            rec_input,
            rec_picking: false,
            rec_inserted: HashSet::new(),
            rec_insert_seq: 0,
            rec_remove_seq: 0,
            net_diag_busy: false,
            net_repair_busy: false,
            net_checks: Vec::new(),
            net_diag_seq: 0,
            net_repair_results: Vec::new(),
            net_repair_seq: 0,
            selected_repairs: HashSet::from(["flushDns"]),
            confirm_net_repair: false,
            confirm_amd_unlock: false,
            flavor: None,
            update_checking: false,
            update_info: latest_update,
            update_msg: None,
            update_msg_seq: 0,
            debug_exporting: false,
            debug_msg: motion::Lingering::new(),
            debug_msg_seq: 0,
            _subs: subs,
            _event_task: event_task,
            _autostart_task: None,
            _net_task: None,
            _update_task: None,
            _debug_task: None,
            _picker_task: None,
        };
        view.load_startup_state(window, cx);
        view
    }

    fn mutate_settings(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut SettingsState),
        sync_theme: bool,
    ) {
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_settings(f);
        self.settings = rt.settings();
        if sync_theme {
            let snap = rt.store_snapshot();
            sync_theme_globals_from_store(&snap, cx);
        }
        cx.notify();
    }

    fn mutate_ui_prefs(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut UiPersistState)) {
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_ui_prefs(f);
        self.ui_prefs = rt.ui_prefs();
        cx.notify();
    }

    /// Build flavor (`current_exe` + a file stat) and autostart (`schtasks`) both touch the OS,
    /// so both are probed on the background runtime (AGENTS.md rule 2).
    fn load_startup_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let flavor = rt.spawn_bg(async { updater::flavor() });
        let autostart = rt.spawn_bg(win_util::get_autostart());
        let task = cx.spawn_in(window, async move |this, cx| {
            if let Ok(flavor) = flavor.await {
                let _ = this.update_in(cx, |view, _, cx| {
                    view.flavor = Some(flavor);
                    cx.notify();
                });
            }
            if let Ok(enabled) = autostart.await {
                let _ = this.update_in(cx, |view, _, cx| {
                    view.autostart = Some(enabled);
                    cx.notify();
                });
            }
        });
        self._autostart_task = Some(task);
    }

    fn toggle_autostart(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.autostart_busy {
            return;
        }
        self.autostart_busy = true;
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(win_util::set_autostart(next)).await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.autostart_busy = false;
                if let Ok(Ok(())) = res {
                    view.autostart = Some(next);
                }
                cx.notify();
            });
        });
        self._autostart_task = Some(task);
    }

    // =========================================================================
    // Perf Recorder Target Management
    // =========================================================================

    fn add_record_target_names(
        &mut self,
        names: Vec<String>,
        list: ListKind,
        cx: &mut Context<Self>,
    ) {
        if names.is_empty() {
            return;
        }
        let rt = CorePilotGlobal::runtime(cx);
        let mut inserted = HashSet::new();
        rt.update_record_targets(|st| {
            for raw in names {
                let norm = normalize_exe_name(&raw);
                if norm.is_empty() {
                    continue;
                }
                if let Some(ex) = st
                    .targets
                    .iter_mut()
                    .find(|t| t.name.eq_ignore_ascii_case(&norm))
                {
                    ex.list = list;
                } else {
                    inserted.insert(norm.clone());
                    st.targets.push(RecordTarget { name: norm, list });
                }
            }
        });
        if !inserted.is_empty() {
            self.rec_insert_seq = self.rec_insert_seq.wrapping_add(1);
            self.rec_inserted = inserted;
        }
        self.set_record_targets(rt.record_targets().targets);
        cx.notify();
    }

    fn set_record_targets(&mut self, targets: Vec<RecordTarget>) {
        self.rec_target_sizes = Rc::new(vec![size(px(0.), px(REC_ROW_H)); targets.len()]);
        self.record_targets = targets;
    }

    fn add_manual_record_target(
        &mut self,
        list: ListKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.rec_input.read(cx).value().to_string();
        let norm = normalize_exe_name(&raw);
        if norm.is_empty() {
            return;
        }
        self.add_record_target_names(vec![norm], list, cx);
        self.rec_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
    }

    fn pick_record_exe_files(&mut self, list: ListKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.rec_picking {
            return;
        }
        self.rec_picking = true;
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(win_util::pick_exe_files()).await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.rec_picking = false;
                if let Ok(files) = res {
                    view.add_record_target_names(files, list, cx);
                } else {
                    cx.notify();
                }
            });
        });
        self._picker_task = Some(task);
    }

    // =========================================================================
    // Network Diagnostics & Repair
    // =========================================================================

    fn run_network_diagnose(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        if self.net_diag_busy || self.net_repair_busy {
            return;
        }
        self.net_diag_busy = true;
        self.net_repair_results.clear();
        cx.notify();

        let en = lang.is_en();
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(netfix::network_diagnose(en)).await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.net_diag_busy = false;
                if let Ok(checks) = res {
                    // Auto-select recommended repair actions based on failed checks.
                    let mut recommended = HashSet::new();
                    for c in &checks {
                        if !c.ok {
                            match c.id.as_str() {
                                "dns" | "internet" => {
                                    recommended.insert("flushDns");
                                    recommended.insert("resetWinsock");
                                }
                                "adapter" | "gateway" => {
                                    recommended.insert("renewDhcp");
                                    recommended.insert("resetTcpip");
                                }
                                "proxy" => {
                                    recommended.insert("resetProxy");
                                }
                                _ => {}
                            }
                        }
                    }
                    if !recommended.is_empty() {
                        view.selected_repairs = recommended;
                    }
                    view.net_checks = checks;
                    view.net_diag_seq = view.net_diag_seq.wrapping_add(1);
                }
                cx.notify();
            });
        });
        self._net_task = Some(task);
    }

    fn run_network_repair(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        if self.net_repair_busy || self.net_diag_busy || self.selected_repairs.is_empty() {
            return;
        }
        let actions: Vec<String> = REPAIR_ACTIONS
            .iter()
            .filter(|(id, _, _)| self.selected_repairs.contains(id))
            .map(|(id, _, _)| (*id).to_string())
            .collect();
        self.net_repair_busy = true;
        cx.notify();

        let en = lang.is_en();
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(netfix::network_repair(actions, en)).await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.net_repair_busy = false;
                if let Ok(results) = res {
                    view.net_repair_results = results;
                    view.net_repair_seq = view.net_repair_seq.wrapping_add(1);
                }
                cx.notify();
            });
        });
        self._net_task = Some(task);
    }

    // =========================================================================
    // Updates & Debug Export
    // =========================================================================

    fn check_updates(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.update_msg = Some((
            false,
            SharedString::from(tf(
                lang,
                "正在检查最新版本更新…",
                "Checking for latest updates…",
            )),
        ));
        self.update_msg_seq = self.update_msg_seq.wrapping_add(1);
        cx.notify();

        let rt = CorePilotGlobal::runtime(cx);
        let rt_save = rt.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(updater::update_check()).await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.update_checking = false;
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                rt_save.update_settings(|s| s.last_update_check = now_ms);
                view.settings = rt_save.settings();

                match res {
                    Ok(Ok(info)) => {
                        let avail = info.available;
                        let latest = info.latest_version.clone();
                        view.update_info = Some(info);
                        if avail {
                            let ver = latest.unwrap_or_else(|| "new".to_string());
                            view.update_msg = Some((
                                false,
                                tf_string(
                                    lang,
                                    format!("发现新版本 v{ver}（数字签名已校验）— 可点击“打开更新弹窗”安装"),
                                    format!("New version v{ver} available (verified signature) — open Update Modal"),
                                ),
                            ));
                        } else {
                            view.update_msg = Some((
                                false,
                                SharedString::from(tf(
                                    lang,
                                    "当前已是最新版本",
                                    "You are on the latest version",
                                )),
                            ));
                        }
                    }
                    Ok(Err(e)) => {
                        view.update_msg = Some((true, SharedString::from(e)));
                    }
                    Err(e) => {
                        view.update_msg = Some((true, SharedString::from(e.to_string())));
                    }
                }
                view.update_msg_seq = view.update_msg_seq.wrapping_add(1);
                cx.notify();
            });
        });
        self._update_task = Some(task);
    }

    fn export_debug_logs(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug_exporting {
            return;
        }
        self.debug_exporting = true;
        self.debug_msg.set(None);
        cx.notify();

        let folder = Local::now()
            .format("CorePilot_Debug_%Y_%m_%d_%H%M%S")
            .to_string();
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    let path = debug_log::export_debug_logs(folder).await?;
                    let _ = win_util::reveal_in_explorer(path.clone()).await;
                    Ok::<String, corepilot_core::CoreError>(path)
                })
                .await;

            let _ = this.update_in(cx, |view, _, cx| {
                view.debug_exporting = false;
                view.debug_msg.set(match res {
                    Ok(Ok(path)) => Some((
                        false,
                        tf_string(
                            lang,
                            format!("调试日志已导出并定位至资源管理器: {path}"),
                            format!("Debug logs exported & revealed in Explorer: {path}"),
                        ),
                    )),
                    Ok(Err(e)) => Some((true, SharedString::from(e.to_string()))),
                    Err(e) => Some((true, SharedString::from(e.to_string()))),
                });
                view.debug_msg_seq = view.debug_msg_seq.wrapping_add(1);
                cx.notify();
            });
        });
        self._debug_task = Some(task);
    }

    // =========================================================================
    // Rendering
    // =========================================================================

    /// `EfToggle` bound to one boolean settings field through `mutate_settings`.
    fn setting_toggle(
        cx: &Context<Self>,
        id: &'static str,
        on: bool,
        sync_theme: bool,
        set: fn(&mut SettingsState, bool),
    ) -> EfToggle {
        EfToggle::new(id, on).on_change(on_value(cx, move |this: &mut Self, next: bool, _, cx| {
            this.mutate_settings(cx, |s| set(s, next), sync_theme);
        }))
    }

    fn render_section_1_appearance(&self, lang: Lang, cx: &mut Context<Self>) -> impl IntoElement {
        let ef = Ef::of(cx);
        let s = &self.settings;
        let is_en = s.language.eq_ignore_ascii_case("en");

        let fx_ix = match s.fx_tier {
            StoreFxTier::Eco => 0,
            StoreFxTier::Tactical => 1,
            StoreFxTier::Overdrive => 2,
        };
        let tstyle_ix = THEME_STYLE_CHOICES
            .iter()
            .position(|(id, _, _)| s.theme_style.eq_ignore_ascii_case(id))
            .unwrap_or(THEME_STYLE_CHOICES.len());
        let gpu_mode_opts: [&str; 3] = ["full", "auto", "low"];
        let gpu_mode_ix = gpu_mode_opts
            .iter()
            .position(|&m| m.eq_ignore_ascii_case(&s.gpu_mode))
            .unwrap_or(1);
        let poll_ms_opts: [u64; 5] = [500, 1000, 1500, 2000, 3000];
        let poll_ix = poll_ms_opts
            .iter()
            .position(|&m| m == s.poll_ms)
            .unwrap_or(2);

        // Pick handlers of the choice controls; each serves both `on_change` and `on_reselect`.
        let pick_fx = |this: &mut Self, ix: usize, _: &mut Window, cx: &mut Context<Self>| {
            let tier = match ix {
                0 => StoreFxTier::Eco,
                1 => StoreFxTier::Tactical,
                _ => StoreFxTier::Overdrive,
            };
            this.mutate_settings(cx, |s| s.fx_tier = tier, true);
        };
        let pick_tstyle = |this: &mut Self, ix: usize, _: &mut Window, cx: &mut Context<Self>| {
            let Some(&(id, _, _)) = THEME_STYLE_CHOICES.get(ix) else {
                return;
            };
            this.mutate_settings(cx, |s| s.theme_style = id.to_string(), false);
            let _ = overlay_inject::overlay_set_palette(store::osd_row_colors_rgba(id));
        };
        let pick_gpu_mode =
            move |this: &mut Self, ix: usize, _: &mut Window, cx: &mut Context<Self>| {
                let mode = gpu_mode_opts.get(ix).copied().unwrap_or("auto");
                this.mutate_settings(
                    cx,
                    |s| {
                        s.gpu_mode = mode.to_string();
                        s.gpu_render = mode != "low";
                    },
                    true,
                );
            };
        let pick_lang = |this: &mut Self, ix: usize, _: &mut Window, cx: &mut Context<Self>| {
            let next = if ix == 1 { "en" } else { "zh" };
            this.mutate_settings(cx, |s| s.language = next.into(), true);
        };
        let pick_poll =
            move |this: &mut Self, ix: usize, _: &mut Window, cx: &mut Context<Self>| {
                let ms = poll_ms_opts.get(ix).copied().unwrap_or(1500);
                this.mutate_settings(cx, |s| s.poll_ms = ms, false);
            };

        let opacity_slider = EfSlider::new(
            "set-opacity-slider",
            f32::from(s.window_opacity.clamp(30, 100)),
            30.0,
            100.0,
        )
        .step(1.0)
        .ticks(11)
        .on_change(on_value(cx, |this: &mut Self, val: f32, window, cx| {
            let pct = opacity_pct(val);
            this.settings.window_opacity = pct;
            let hwnd = window_hwnd(window);
            if hwnd != 0 {
                let _ = win_util::set_window_opacity(hwnd, pct);
            }
            cx.notify();
        }))
        .on_commit(on_value(cx, |this: &mut Self, val: f32, window, cx| {
            let pct = opacity_pct(val);
            let hwnd = window_hwnd(window);
            if hwnd != 0 {
                let _ = win_util::set_window_opacity(hwnd, pct);
            }
            this.mutate_settings(cx, move |s| s.window_opacity = pct, false);
        }));

        section(tf(lang, "视觉与空间交互", "APPEARANCE & SPATIAL FX"), "01")
            // Spatial Theme Mode (Alabaster Light default vs Obsidian Dark)
            .child(row(
                "set-theme-row",
                tf(lang, "空间材质主题", "Spatial Materiality Theme"),
                tf(
                    lang,
                    "陶瓷浅白 ALABASTER（默认） / 暗黑全息 OBSIDIAN",
                    "Ceramic Alabaster (Default) vs Obsidian Hologram",
                ),
                0,
                EfSegmented::new(
                    "set-theme-seg",
                    vec![
                        tf(lang, "陶瓷浅白 · ALABASTER", "ALABASTER LIGHT").into(),
                        tf(lang, "暗黑全息 · OBSIDIAN", "OBSIDIAN DARK").into(),
                    ],
                    usize::from(ef.dark),
                )
                // The shell dips, swaps and persists the theme.
                .on_change(|ix, _, cx| {
                    CorePilotGlobal::request_theme(
                        cx,
                        if ix == 1 {
                            EndfieldMode::Obsidian
                        } else {
                            EndfieldMode::Alabaster
                        },
                    );
                }),
            ))
            // FX Motion Tier
            .child(row(
                "set-fx-row",
                tf(lang, "动效与全息视差档位", "FX Motion Tier"),
                tf(
                    lang,
                    "静止时自动零刷新省电；ECO 模式关闭所有过渡动画",
                    "Zero redraws while idle in all tiers; ECO disables all UI transitions",
                ),
                1,
                EfSegmented::new(
                    "set-fx-seg",
                    vec![
                        tf(lang, "ECO 零动效", "ECO").into(),
                        tf(lang, "TACTICAL 标准", "TACTICAL").into(),
                        tf(lang, "OVERDRIVE 全息", "OVERDRIVE").into(),
                    ],
                    fx_ix,
                )
                .on_change(on_value(cx, pick_fx))
                .on_reselect(on_value(cx, pick_fx)),
            ))
            // Theme Style Palette (7 styles, synced to OSD & taskbar palette)
            .child(row(
                "set-tstyle-row",
                tf(lang, "数据调色板风格", "Telemetry & OSD Color Style"),
                tf(
                    lang,
                    "同步切换 OSD 与任务栏各硬件分项配色方案",
                    "Switches the color palette for OSD rows and taskbar monitor",
                ),
                2,
                EfDropdown::new(
                    "set-tstyle",
                    THEME_STYLE_CHOICES
                        .into_iter()
                        .map(|(_, zh, en)| SharedString::from(tf(lang, zh, en)))
                        .collect(),
                    tstyle_ix,
                )
                .width(140.0)
                .on_change(on_value(cx, pick_tstyle))
                .on_reselect(on_value(cx, pick_tstyle)),
            ))
            // GPU Rendering Mode (full / auto while gaming / low)
            .child(row(
                "set-gpumode-row",
                tf(lang, "GPU 渲染节能模式", "GPU Rendering Power Mode"),
                tf(
                    lang,
                    "游戏时省电：检测到游戏前台自动降低界面特效；省 GPU：常驻低开销模式",
                    "While Gaming reduces UI effects in-game; Low keeps minimal GPU overhead at all times",
                ),
                3,
                EfSegmented::new(
                    "set-gpumode-seg",
                    vec![
                        tf(lang, "完整", "FULL").into(),
                        tf(lang, "游戏时省电", "WHILE GAMING").into(),
                        tf(lang, "省 GPU", "LOW").into(),
                    ],
                    gpu_mode_ix,
                )
                .on_change(on_value(cx, pick_gpu_mode))
                .on_reselect(on_value(cx, pick_gpu_mode)),
            ))
            // Reduce motion
            .child(row(
                "set-reduce-motion-row",
                tf(lang, "减弱动画", "Reduce Motion"),
                tf(
                    lang,
                    "关闭过渡动画改为即时切换，适合偏好干脆响应或省电场景",
                    "Switch views instantly without animation for crisp response or power saving",
                ),
                4,
                Self::setting_toggle(cx, "set-reduce-motion", s.reduce_motion, true, |s, v| {
                    s.reduce_motion = v
                }),
            ))
            // Follow Windows system reduced-motion setting
            .child(row(
                "set-follow-sys-motion-row",
                tf(lang, "跟随系统动画偏好", "Follow Windows Motion Preference"),
                tf(
                    lang,
                    "自动同步 Windows 辅助功能中的“显示动画效果”系统开关",
                    "Automatically follows the Windows system reduced-motion accessibility setting",
                ),
                5,
                Self::setting_toggle(
                    cx,
                    "set-follow-sys-motion",
                    s.follow_system_motion,
                    true,
                    |s, v| s.follow_system_motion = v,
                ),
            ))
            // Window Opacity (30-100%) live via Win32 SetLayeredWindowAttributes: knob block
            .child(
                v_flex()
                    .child(
                        EfPlate::new("set-opacity", tf(lang, "主窗口不透明度", "Window Opacity"))
                            .sub(tf(
                                lang,
                                "100% 不透明时使用系统原生渲染，界面拖动与滚动更流畅",
                                "Uses native desktop compositing at 100% opacity for smoother motion",
                            ))
                            .cluster(
                                EfReadout::new(format!("{}%", s.window_opacity)).on_plate(true),
                            )
                            .index(6),
                    )
                    .child(motion::enter_staggered(
                        h_flex()
                            .h(px(34.))
                            .px(px(12.))
                            .bg(ef.surface_alt)
                            .child(opacity_slider),
                        "set-opacity-strip",
                        6,
                        (0.0, motion::ENTER_RISE),
                        0,
                        cx,
                    )),
            )
            // Startup mode: Start in Orbital
            .child(row(
                "set-start-orbital-row",
                tf(lang, "启动时默认打开环形中枢", "Open Orbital Hub on Launch"),
                tf(
                    lang,
                    "打开主界面时直接呈现环形中枢总览控制台",
                    "Open directly into the Orbital Command Hub on launch",
                ),
                7,
                Self::setting_toggle(cx, "set-start-orbital", s.start_in_orbital, false, |s, v| {
                    s.start_in_orbital = v
                }),
            ))
            // Language
            .child(row(
                "set-lang-row",
                tf(lang, "界面语言 / Language", "Interface Language"),
                tf(
                    lang,
                    "切换全界面中英文双语文本",
                    "Switch between Chinese and English UI strings",
                ),
                8,
                EfSegmented::new(
                    "set-lang-seg",
                    vec!["中文".into(), "EN".into()],
                    usize::from(is_en),
                )
                .on_change(on_value(cx, pick_lang))
                .on_reselect(on_value(cx, pick_lang)),
            ))
            // Telemetry Poll Interval
            .child(row(
                "set-poll-row",
                tf(lang, "遥测采样刷新间隔", "Telemetry Poll Interval"),
                tf(
                    lang,
                    "数值越大后台唤醒越少；推荐 1.5s 平衡响应与极低 CPU 占用",
                    "Longer intervals reduce background wakeups; 1.5s recommended",
                ),
                9,
                EfSegmented::new(
                    "set-poll-seg",
                    vec![
                        "500ms".into(),
                        "1s".into(),
                        "1.5s".into(),
                        "2s".into(),
                        "3s".into(),
                    ],
                    poll_ix,
                )
                .on_change(on_value(cx, pick_poll))
                .on_reselect(on_value(cx, pick_poll)),
            ))
            // Close to tray (0% UI cost)
            .child(row(
                "set-close-tray-row",
                tf(lang, "关闭窗口时最小化到托盘（零界面占用）", "Close Window to System Tray (Zero UI Cost)"),
                tf(
                    lang,
                    "关闭窗口后完全释放界面与显卡内存，后台静默守护几乎零占用",
                    "Fully releases UI and GPU memory on close while keeping lightweight protection in tray",
                ),
                10,
                Self::setting_toggle(cx, "set-close-tray", s.close_to_tray, false, |s, v| {
                    s.close_to_tray = v
                }),
            ))
            // Autostart (scheduled task, zero-UAC logon)
            .child(row(
                "set-autostart-row",
                tf(lang, "开机自动静默启动", "Start Automatically at Windows Logon"),
                tf(
                    lang,
                    "开机自动在后台静默启动并保持核心调度权限，不再反复弹出确认窗口",
                    "Start silently at Windows logon with full scheduling privileges and no prompt",
                ),
                11,
                EfToggle::new("set-autostart", self.autostart.unwrap_or(false))
                    .disabled(self.autostart_busy || self.autostart.is_none())
                    .on_change(on_value(cx, |this: &mut Self, next: bool, window, cx| {
                        this.toggle_autostart(next, window, cx);
                    })),
            ))
            // Background telemetry ring recording
            .child(row(
                "set-bg-record-row",
                tf(lang, "后台记录 60 秒性能曲线", "Keep 60s Background Performance History"),
                tf(
                    lang,
                    "关闭窗口后继续记录最近 60 秒性能走势，重新打开即可立即查看",
                    "Keeps the last 60 seconds of performance trends ready when you reopen the window",
                ),
                12,
                Self::setting_toggle(cx, "set-bg-record", s.bg_record, false, |s, v| {
                    s.bg_record = v
                }),
            ))
            // Unlock AMD SMU experimental tuning (danger confirm when enabling!)
            .child(row(
                "set-amd-unlock-row",
                tf(lang, "解锁 AMD 处理器进阶调优 (Curve Optimizer / PBO)", "Unlock AMD Advanced Tuning (Curve Optimizer / PBO)"),
                tf(
                    lang,
                    "允许在硬件整备舱调整每核降压曲线与功耗/电流上限",
                    "Enables per-core Curve Optimizer undervolting and power limit adjustments in Hardware Bay",
                ),
                13,
                EfToggle::new("set-amd-unlock", self.ui_prefs.amd_tuning_unlocked).on_change(
                    on_value(cx, |this: &mut Self, next: bool, _, cx| {
                        if next {
                            this.confirm_amd_unlock = true;
                            cx.notify();
                        } else {
                            this.mutate_ui_prefs(cx, |u| u.amd_tuning_unlocked = false);
                        }
                    }),
                ),
            ))
            // Fan autotune allow busy background load
            .child(row(
                "set-tune-busy-row",
                tf(lang, "风扇智能调优允许后台负载", "Allow Background Load During Fan Auto-Tune"),
                tf(
                    lang,
                    "允许在有轻微后台活动时也能运行风扇智能测温与曲线校准",
                    "Allows fan curve calibration to run even with light background activity",
                ),
                14,
                Self::setting_toggle(cx, "set-tune-busy", s.tune_allow_busy, false, |s, v| {
                    s.tune_allow_busy = v
                }),
            ))
    }

    fn render_section_2_recorder(
        &self,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = &self.settings;
        let full = rec_drawer_height(self.record_targets.len());
        let drawer_h = motion::expand("set-rec-drawer", self.rec_targets_open, full, window, cx);

        section(tf(lang, "游戏性能录制", "PERF RECORDER"), "02")
            .child(row(
                "set-perf-rec-row",
                tf(lang, "游戏性能自动录制", "Automatic Game Performance Recording"),
                tf(
                    lang,
                    "检测到游戏启动自动记录帧率、1% Low、温度与功耗，退出后自动保存报告",
                    "Automatically records FPS, 1% low, temps & power during gameplay and saves a report on exit",
                ),
                0,
                Self::setting_toggle(cx, "set-perf-rec", s.perf_recording, false, |s, v| {
                    s.perf_recording = v
                }),
            ))
            .child(row(
                "set-auto-report-row",
                tf(lang, "游戏结束后自动弹出性能简报", "Auto-Show Report After Game Exit"),
                tf(
                    lang,
                    "游戏结束后自动打开主界面展示本局完整帧率与硬件分析报告",
                    "Automatically opens the performance report view when a game session finishes",
                ),
                1,
                Self::setting_toggle(cx, "set-auto-report", s.auto_show_report, false, |s, v| {
                    s.auto_show_report = v
                }),
            ))
            .child(row(
                "set-game-notify-row",
                tf(lang, "游戏检测托盘通知", "Game Detection Notifications"),
                tf(
                    lang,
                    "检测到新游戏开始录制时发送轻量系统通知气泡",
                    "Shows a lightweight tray notification when a game session starts recording",
                ),
                2,
                Self::setting_toggle(cx, "set-game-notify", s.game_notify, false, |s, v| {
                    s.game_notify = v
                }),
            ))
            // Collapsible record_targets whitelist/blacklist
            .child(
                EfPlate::new(
                    "set-rec-targets",
                    tf_string(
                        lang,
                        format!("录制白 / 黑名单目标 ({} 项)", self.record_targets.len()),
                        format!("Recording Whitelist / Blacklist ({})", self.record_targets.len()),
                    ),
                )
                .sub(tf(
                    lang,
                    "强制记录特定非库内程序，或排除启动器/工具程序",
                    "Force-record custom apps or exclude launchers & tools",
                ))
                .cluster(
                    EfButton::new(
                        "set-rec-tgt-toggle",
                        if self.rec_targets_open {
                            tf(lang, "收起名单", "COLLAPSE")
                        } else {
                            tf(lang, "管理名单", "MANAGE")
                        },
                        ButtonKind::Secondary,
                    )
                    .size(ButtonSize::Small)
                    .selected(self.rec_targets_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.rec_targets_open = !this.rec_targets_open;
                        this.rec_inserted.clear();
                        cx.notify();
                    })),
                )
                .index(3),
            )
            .when(drawer_h > 0.0, |col| {
                col.child(self.render_record_drawer(lang, drawer_h, full, window, cx))
            })
    }

    /// Record-target drawer: add row, then the virtualized list. Clipped to `h` while expanding.
    fn render_record_drawer(
        &self,
        lang: Lang,
        h: f32,
        full: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity().clone();
        let sizes = self.rec_target_sizes.clone();
        let scroll = self.rec_targets_scroll.clone();
        let list_key = self.rec_remove_seq;
        // G3 remove: the parent list swaps; the retired generation renders nothing, so only the
        // remaining rows enter.
        let list = (!self.record_targets.is_empty()).then(|| {
            motion::swap(
                "set-rec-list",
                list_key,
                motion::SwapDir::None,
                move |key, _, _| {
                    (key == list_key).then(|| {
                        v_virtual_list(
                            view.clone(),
                            "set-rec-targets-vlist",
                            sizes.clone(),
                            move |view, visible_range, _window, cx| {
                                visible_range
                                    .map(|ix| view.render_record_target_row(ix, lang, cx))
                                    .collect()
                            },
                        )
                        .track_scroll(&scroll)
                        .size_full()
                        .into_any_element()
                    })
                },
                window,
                cx,
            )
        });
        let body = v_flex()
            .w_full()
            .gap(px(REC_DRAWER_GAP))
            .pt(px(REC_DRAWER_GAP))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        EfInput::new("set-rec-input", &self.rec_input)
                            .placeholder("输入进程名如 game.exe…")
                            .width(230.0),
                    )
                    .child(
                        EfButton::new(
                            "set-rec-add-w",
                            tf(lang, "+ 强制记录", "+ FORCE RECORD"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_manual_record_target(ListKind::White, window, cx);
                        })),
                    )
                    .child(
                        EfButton::new(
                            "set-rec-add-b",
                            tf(lang, "+ 从不记录", "+ NEVER RECORD"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_manual_record_target(ListKind::Black, window, cx);
                        })),
                    )
                    .child(
                        EfButton::new(
                            "set-rec-pick-exe",
                            tf(lang, "从文件选择 (.exe)", "PICK .EXE"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .disabled(self.rec_picking)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pick_record_exe_files(ListKind::White, window, cx);
                        })),
                    ),
            )
            .when_some(list, |col, list| {
                col.child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(rec_list_height(self.record_targets.len())))
                        .child(list)
                        .child(Scrollbar::vertical(&self.rec_targets_scroll)),
                )
            });

        div()
            .w_full()
            .flex_none()
            .when(h < full, |d| d.h(px(h)).overflow_hidden())
            .child(motion::enter(
                body,
                "set-rec-drawer-body",
                (0.0, motion::ENTER_RISE),
                0,
                cx,
            ))
    }

    fn render_record_target_row(
        &self,
        ix: usize,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(t) = self.record_targets.get(ix) else {
            return div().h(px(REC_ROW_H)).into_any_element();
        };
        let ef = Ef::of(cx);
        let name = t.name.clone();
        let n_sw = name.clone();
        let n_rm = name.clone();
        let is_w = t.list == ListKind::White;
        // Keyed by name, not index: a removal must not hand a row's hover/press state to its successor.
        let keyed = |part: &'static str| ElementId::from((ElementId::from(part), name.clone()));
        let row = div()
            .w_full()
            .h(px(REC_ROW_H))
            .pr(px(REC_GUTTER))
            .child(
                EfTableRow::new(keyed("rec-tgt-row"))
                    .height(REC_ROW_H)
                    .child(
                        ef_text(EfText::Body, name.clone(), ef.ink, cx)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .ml(px(8.))
                            .gap(px(6.))
                            .child(
                                EfSegmented::new(
                                    keyed("rec-tgt-sw"),
                                    vec![
                                        tf(lang, "强制记录", "FORCE RECORD").into(),
                                        tf(lang, "从不记录", "NEVER RECORD").into(),
                                    ],
                                    usize::from(!is_w),
                                )
                                .on_change(on_value(
                                    cx,
                                    move |this: &mut Self, sel: usize, _, cx| {
                                        if (sel == 0) == is_w {
                                            return;
                                        }
                                        let rt = CorePilotGlobal::runtime(cx);
                                        let target = n_sw.clone();
                                        rt.update_record_targets(|st| {
                                            if let Some(it) =
                                                st.targets.iter_mut().find(|x| x.name == target)
                                            {
                                                it.list = match it.list {
                                                    ListKind::White => ListKind::Black,
                                                    ListKind::Black => ListKind::White,
                                                };
                                            }
                                        });
                                        this.set_record_targets(rt.record_targets().targets);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                EfIconButton::new(
                                    keyed("rec-tgt-rm"),
                                    EndfieldIcon::Trash,
                                    IconButtonKind::Dark,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let rt = CorePilotGlobal::runtime(cx);
                                    let target = n_rm.clone();
                                    rt.update_record_targets(|st| {
                                        st.targets.retain(|x| x.name != target);
                                    });
                                    this.rec_remove_seq = this.rec_remove_seq.wrapping_add(1);
                                    this.rec_inserted.clear();
                                    this.set_record_targets(rt.record_targets().targets);
                                    cx.notify();
                                })),
                            ),
                    ),
            );
        if self.rec_inserted.contains(&name) {
            // G3 insert: the new row enters from (0, 8); the add's seq replays it for a re-add.
            motion::enter(
                row,
                ElementId::from((ElementId::from(("rec-tgt-in", self.rec_insert_seq)), name)),
                (0.0, 8.0),
                0,
                cx,
            )
        } else {
            row.into_any_element()
        }
    }

    fn render_section_3_network(&self, lang: Lang, cx: &mut Context<Self>) -> impl IntoElement {
        section(tf(lang, "网络诊断与一键急救", "NETWORK DIAGNOSTICS & REPAIR"), "03")
            .child(row(
                "net-diag",
                tf(lang, "一键网络链路诊断", "One-Click Network Diagnostics"),
                tf(
                    lang,
                    "依次检测网卡连接、路由器网关、DNS 解析、公网连通性与系统代理状态",
                    "Checks network adapter, router gateway, DNS lookup, internet connectivity & system proxy",
                ),
                0,
                EfButton::new(
                    "net-run-diag",
                    if self.net_diag_busy {
                        tf(lang, "正在检测…", "PROBING…")
                    } else {
                        tf(lang, "一键网络诊断", "DIAGNOSE NOW")
                    },
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .busy(self.net_diag_busy)
                .disabled(!self.net_diag_busy && self.net_repair_busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_network_diagnose(lang, window, cx);
                })),
            ))
            // Diagnostic check results; the seq in the band ids replays the cascade per run
            .when(!self.net_checks.is_empty(), |col| {
                col.child(v_flex().w_full().children(self.net_checks.iter().enumerate().map(
                    |(i, c)| {
                        EfDataBand::new(
                            ElementId::from((
                                ElementId::from(("net-diag", self.net_diag_seq)),
                                c.id.clone(),
                            )),
                            c.label.clone(),
                        )
                        .status(if c.ok { EfTone::Ok } else { EfTone::Danger })
                        .secondary(c.detail.clone())
                        .trailing(EfChip::new(
                            ("net-diag-chip", i),
                            if c.ok { "OK" } else { "FAIL" },
                            ChipKind::Code,
                        ))
                        .index(i)
                    },
                )))
            })
            // Repair Selected behind EfConfirmBar, then the 5 repair action chips
            .child(row(
                "net-repair",
                tf(
                    lang,
                    "网络一键修复项目（诊断异常项已自动勾选）",
                    "Network Repair Actions (auto-checked from failures)",
                ),
                tf(
                    lang,
                    "重置网络接口或 TCP/IP 时会短暂断网几秒，部分项目需重启电脑后完全生效",
                    "Resetting network sockets or TCP/IP briefly drops connectivity and completes after reboot",
                ),
                1,
                EfButton::new(
                    "net-repair-btn",
                    if self.net_repair_busy {
                        tf(lang, "正在修复…", "REPAIRING…")
                    } else {
                        tf(lang, "修复所选", "REPAIR SELECTED")
                    },
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .busy(self.net_repair_busy)
                .disabled(
                    !self.net_repair_busy
                        && (self.selected_repairs.is_empty() || self.net_diag_busy),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.confirm_net_repair = true;
                    cx.notify();
                })),
            ))
            .child(h_flex().flex_wrap().gap(px(6.)).children(
                REPAIR_ACTIONS.into_iter().enumerate().map(|(i, (id, zh, en))| {
                    EfChip::new(("net-fix", i), tf(lang, zh, en), ChipKind::Filter)
                        .selected(self.selected_repairs.contains(id))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.selected_repairs.remove(id) {
                                this.selected_repairs.insert(id);
                            }
                            cx.notify();
                        }))
                }),
            ))
            .when(!self.net_repair_results.is_empty(), |col| {
                col.child(motion::enter(
                    v_flex().w_full().children(
                        self.net_repair_results
                            .iter()
                            .map(|r| EfKeyValue::new(r.label.clone(), r.detail.clone())),
                    ),
                    ("net-rep-res", self.net_repair_seq),
                    (0.0, 8.0),
                    0,
                    cx,
                ))
            })
    }

    /// `dbg_t`: the presence of the debug-export banner `set-dbg-msg`.
    fn render_section_4_updates_debug(
        &self,
        lang: Lang,
        cx: &mut Context<Self>,
        dbg_t: Option<f32>,
    ) -> impl IntoElement {
        let flavor_tag = match self.flavor {
            Some(Flavor::Portable) => tf(lang, "便携版 (Portable)", "Portable"),
            Some(Flavor::Installer) => tf(lang, "安装版 (Installer)", "Installer"),
            None => "—",
        };
        let has_update = self.update_info.as_ref().is_some_and(|u| u.available);

        section(tf(lang, "签名更新与调试诊断", "SIGNED UPDATES & DEBUG"), "04")
            .child(
                EfPlate::new("set-version", tf(lang, "当前版本与发行形态", "Current Version & Flavor"))
                    .sub(tf(
                        lang,
                        "所有更新包均经过内置数字签名校验，确保来源安全可靠",
                        "All updates are verified with an embedded digital signature to ensure authenticity",
                    ))
                    .cluster(EfReadout::new(concat!("v", env!("CARGO_PKG_VERSION"))).on_plate(true))
                    .cluster(EfChip::new("set-flavor", flavor_tag, ChipKind::Code))
                    .index(0),
            )
            .child(row(
                "set-auto-update-row",
                tf(lang, "启动时自动检查更新", "Auto-Check Updates on Startup"),
                tf(
                    lang,
                    "启动 5 秒后后台静默检查（4 小时冷却；游戏中绝不打扰）",
                    "Silently checks 5s after boot (4h cooldown; suppressed while gaming)",
                ),
                1,
                Self::setting_toggle(
                    cx,
                    "set-auto-update",
                    self.settings.auto_check_updates,
                    false,
                    |s, v| s.auto_check_updates = v,
                ),
            ))
            .child(
                EfPlate::new("set-update-ops", tf(lang, "版本更新操作", "Release Update Actions"))
                    .sub(tf(
                        lang,
                        "手动检查是否有新版本、打开更新窗口或访问官方发布页",
                        "Check for new versions, open the update window, or visit the releases page",
                    ))
                    .cluster(
                        EfButton::new(
                            "set-check-update",
                            if self.update_checking {
                                tf(lang, "检查中…", "CHECKING…")
                            } else {
                                tf(lang, "检查更新", "CHECK UPDATES")
                            },
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .busy(self.update_checking)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.check_updates(lang, window, cx);
                        })),
                    )
                    .cluster(
                        EfButton::new(
                            "set-open-update-modal",
                            if has_update {
                                tf(lang, "打开更新弹窗 (有新版)", "OPEN UPDATE MODAL (NEW)")
                            } else {
                                tf(lang, "打开更新弹窗", "UPDATE MODAL")
                            },
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .on_click(|_, _, cx| {
                            CorePilotGlobal::open_update_modal(cx);
                            cx.refresh_windows();
                        }),
                    )
                    .cluster(
                        EfButton::new(
                            "set-open-releases",
                            tf(lang, "打开发布页", "RELEASES PAGE"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        // Fire-and-forget: the opener owns no view state, so it must not share
                        // (and cancel) the update-check task slot.
                        .on_click(|_, _, cx| {
                            drop(
                                CorePilotGlobal::runtime(cx)
                                    .spawn_bg(win_util::open_external_url(RELEASES_URL.to_string())),
                            );
                        }),
                    )
                    .index(2),
            )
            .when_some(self.update_msg.clone(), |col, (is_err, msg)| {
                let tone = if is_err {
                    EfTone::Danger
                } else if self.update_checking {
                    EfTone::Neutral
                } else if has_update {
                    EfTone::Notice
                } else {
                    EfTone::Ok
                };
                col.child(EfHazardBanner::new(("set-upd-msg", self.update_msg_seq), msg).tone(tone))
            })
            .child(row(
                "set-export",
                tf(lang, "导出运行诊断日志", "Export Session Diagnostic Logs"),
                tf(
                    lang,
                    "将本次运行记录与系统环境信息打包到“下载”文件夹，便于排查与反馈问题",
                    "Exports diagnostic logs and system info to your Downloads folder for troubleshooting",
                ),
                3,
                EfButton::new(
                    "set-export-debug",
                    if self.debug_exporting {
                        tf(lang, "正在导出…", "EXPORTING…")
                    } else {
                        tf(lang, "导出调试日志", "EXPORT DEBUG LOGS")
                    },
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .busy(self.debug_exporting)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.export_debug_logs(lang, window, cx);
                })),
            ))
            .when_some(
                dbg_t.zip(self.debug_msg.get().cloned()),
                |col, (t, (is_err, msg))| {
                    col.child(
                        EfHazardBanner::new(("set-dbg-msg", self.debug_msg_seq), msg)
                            .tone(if is_err { EfTone::Danger } else { EfTone::Ok })
                            .presence(t)
                            .collapse(true),
                    )
                },
            )
    }
}

impl Render for ProtoSettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let dbg_t = motion::leaving(
            "set-dbg-msg-presence",
            self.debug_msg.shown(),
            motion::dur::LEAVE,
            window,
            cx,
        );
        if dbg_t.is_none() && !self.debug_msg.shown() {
            self.debug_msg.clear();
        }
        let net_repair_t = motion::leaving(
            "settings-net-repair-confirm-presence",
            self.confirm_net_repair,
            motion::dur::BAND_OUT,
            window,
            cx,
        );
        let amd_unlock_t = motion::leaving(
            "settings-amd-unlock-confirm-presence",
            self.confirm_amd_unlock,
            motion::dur::BAND_OUT,
            window,
            cx,
        );

        div()
            .relative()
            .size_full()
            .child(
                div()
                    .size_full()
                    .px(px(28.))
                    .pb(px(28.))
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(920.))
                            .gap(px(20.))
                            .py(px(8.))
                            .child(self.render_section_1_appearance(lang, cx))
                            .child(self.render_section_2_recorder(lang, window, cx))
                            .child(self.render_section_3_network(lang, cx))
                            .child(self.render_section_4_updates_debug(lang, cx, dbg_t)),
                    ),
            )
            // Outside click cancels an open confirmation (the old scrim's cancel; transparent, so
            // the page stays visible). Painted above the page, its click runs before the page's.
            .when(self.confirm_net_repair || self.confirm_amd_unlock, |root| {
                root.child(
                    div()
                        .id("settings-confirm-backdrop")
                        .absolute()
                        .inset_0()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_net_repair = false;
                            this.confirm_amd_unlock = false;
                            cx.notify();
                        })),
                )
            })
            // Network repair confirmation bar
            .when_some(net_repair_t, |root, t| {
                let count = self.selected_repairs.len();
                root.child(
                    EfConfirmBar::new(
                        "settings-net-repair-confirm",
                        tf_string(
                            lang,
                            format!("确认执行所选的 {count} 项网络修复操作？"),
                            format!("Run {count} selected network repair actions?"),
                        ),
                    )
                    .presence(t)
                    .desc(tf(
                        lang,
                        "修复期间网络可能短暂中断 2–5 秒；重置网络接口或 TCP/IP 需在重启电脑后完全生效。",
                        "Network connectivity may pause for 2–5s; socket and TCP/IP resets finish after reboot.",
                    ))
                    .danger(true)
                    .cancel_label(tf(lang, "取消", "CANCEL"))
                    .confirm_label(tf(lang, "立即执行修复", "REPAIR NOW"))
                    .on_cancel(cx.listener(|this, _, _, cx| {
                        this.confirm_net_repair = false;
                        cx.notify();
                    }))
                    .on_confirm(cx.listener(move |this, _, window, cx| {
                        if !this.confirm_net_repair {
                            return;
                        }
                        this.confirm_net_repair = false;
                        this.run_network_repair(lang, window, cx);
                    })),
                )
            })
            // AMD SMU Tuning Danger Confirmation Bar
            .when_some(amd_unlock_t, |root, t| {
                root.child(
                    EfConfirmBar::new(
                        "settings-amd-unlock-confirm",
                        tf(
                            lang,
                            "确认解锁 AMD SMU 底层电压与功耗调校？",
                            "Unlock AMD SMU Low-Level Voltage & Power Tuning?",
                        ),
                    )
                    .presence(t)
                    .desc(tf(
                        lang,
                        "Curve Optimizer 与 PBO 限值直接写入处理器 SMU，过激的负压设置可能导致蓝屏或瞬间重启（重启后自动恢复 BIOS 设定）。",
                        "Curve Optimizer and PBO limits write directly to the CPU SMU; aggressive offsets may cause instant reboot (reboot restores BIOS defaults).",
                    ))
                    .danger(true)
                    .cancel_label(tf(lang, "取消", "CANCEL"))
                    .confirm_label(tf(lang, "确认解锁", "UNLOCK SMU"))
                    .on_cancel(cx.listener(|this, _, _, cx| {
                        this.confirm_amd_unlock = false;
                        cx.notify();
                    }))
                    .on_confirm(cx.listener(|this, _, _, cx| {
                        if !this.confirm_amd_unlock {
                            return;
                        }
                        this.confirm_amd_unlock = false;
                        this.mutate_ui_prefs(cx, |u| u.amd_tuning_unlocked = true);
                    })),
                )
            })
    }
}

// =============================================================================
// Layout helpers
// =============================================================================

/// Section column: `EfSectionTitle` with its running index, rows below with a 6 px gap.
fn section(title: &'static str, index: &'static str) -> Div {
    v_flex()
        .w_full()
        .gap(px(6.))
        .child(EfSectionTitle::new(title).index(index))
}

/// Default settings row: title, description, one control, cascade position `i`.
fn row(
    id: &'static str,
    title: &'static str,
    desc: &'static str,
    i: usize,
    control: impl IntoElement,
) -> EfPlate {
    EfPlate::new(id, title).sub(desc).cluster(control).index(i)
}

/// Record-target list height: one row per target, at least one row, at most six.
fn rec_list_height(n: usize) -> f32 {
    (n as f32 * REC_ROW_H).clamp(REC_ROW_H, 6.0 * REC_ROW_H)
}

/// Natural drawer height: padding-top and the add row, plus gap and list when targets exist.
// ponytail: assumes the add row fits on one line; a wrapped row is only clipped mid-expand.
fn rec_drawer_height(n: usize) -> f32 {
    let base = REC_DRAWER_GAP + REC_ADD_ROW_H;
    if n == 0 {
        base
    } else {
        base + REC_DRAWER_GAP + rec_list_height(n)
    }
}

/// Window opacity percent from a slider value, clamped to the 30-100 range.
fn opacity_pct(val: f32) -> u8 {
    (val.round() as u8).clamp(30, 100)
}

/// Stores `next` in `slot` only when it differs; true when it did (the caller re-renders).
fn replace_if_changed<T: PartialEq>(slot: &mut T, next: T) -> bool {
    let changed = *slot != next;
    if changed {
        *slot = next;
    }
    changed
}

fn normalize_exe_name(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return String::new();
    }
    let base = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .to_lowercase();
    if base.ends_with(".exe") {
        base
    } else {
        format!("{base}.exe")
    }
}

/// Adapts a view method to a component value handler (`EfToggle`, `EfSegmented`, `EfSlider`…).
fn on_value<V: 'static, T: 'static>(
    cx: &Context<V>,
    f: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let view = cx.entity();
    move |val, window, cx| {
        view.update(cx, |this, cx| f(this, val, window, cx));
    }
}

fn window_hwnd(window: &Window) -> isize {
    HasWindowHandle::window_handle(window)
        .ok()
        .and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
            _ => None,
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_pct_rounds_and_clamps() {
        assert_eq!(opacity_pct(85.4), 85);
        assert_eq!(opacity_pct(85.6), 86);
        assert_eq!(opacity_pct(12.0), 30);
        assert_eq!(opacity_pct(-5.0), 30);
        assert_eq!(opacity_pct(400.0), 100);
    }

    #[test]
    fn rec_list_height_clamps_to_one_to_six_rows() {
        assert_eq!(rec_list_height(0), 40.0);
        assert_eq!(rec_list_height(1), 40.0);
        assert_eq!(rec_list_height(3), 120.0);
        assert_eq!(rec_list_height(50), 240.0);
    }

    #[test]
    fn rec_drawer_height_adds_list_only_when_targets_exist() {
        assert_eq!(rec_drawer_height(0), 40.0);
        assert_eq!(rec_drawer_height(3), 8.0 + 32.0 + 8.0 + 120.0);
        assert_eq!(rec_drawer_height(50), 8.0 + 32.0 + 8.0 + 240.0);
    }

    #[test]
    fn replace_if_changed_skips_equal_values() {
        let mut slot = 5;
        assert!(!replace_if_changed(&mut slot, 5));
        assert!(replace_if_changed(&mut slot, 7));
        assert_eq!(slot, 7);
    }

    #[test]
    fn normalize_exe_name_strips_path_quotes_and_appends_exe() {
        assert_eq!(normalize_exe_name("  \"C:\\Games\\Foo.EXE\" "), "foo.exe");
        assert_eq!(normalize_exe_name("a/b/game"), "game.exe");
        assert_eq!(normalize_exe_name("Bar.exe"), "bar.exe");
        assert_eq!(normalize_exe_name("   "), "");
    }
}
