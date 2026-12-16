//! Endfield self-update protocol modal (`UPD-01`).
//!
//! Mounted lazily by [`crate::shell::root_shell::RootShell`] ONLY while
//! [`CorePilotGlobal::is_update_modal_open`] is `true` and while it leaves — zero background
//! cost or event subscriptions once closed.

use std::sync::Arc;

use corepilot_core::events::CoreEvent;
use corepilot_core::updater::{Flavor, Severity, UpdateInfo};
use corepilot_theme::ef::motion::{self, dur};
use corepilot_theme::ef::{
    ButtonKind, ChipKind, Ef, EfButton, EfChip, EfDialog, EfHazardBanner, EfProgress,
    EfSectionTitle, EfTagPair, EfText, EfTone, EfWell, ProgressKind, ef_text,
};
use corepilot_theme::{EndfieldIcon, Lang, endfield_icon, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AsyncApp, Context, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Task, Window, div, px,
};

use crate::app_model::CorePilotGlobal;

/// Maximum height of the release-notes well.
const NOTES_WELL_MAX_H: f32 = 220.0;
/// Scroll area inside the well: its maximum height minus the well's 12 px padding on both sides
/// and its 2 px bottom line.
const NOTES_SCROLL_MAX_H: f32 = NOTES_WELL_MAX_H - 2.0 * 12.0 - 2.0;
/// Gap of the body column.
const BODY_GAP: f32 = 12.0;
/// Height of the progress label row: its tallest text is the `LabelCjk` phase label.
const PROGRESS_ROW_H: f32 = EfText::LabelCjk.size() * EfText::LabelCjk.line_height();
/// Height of the segmented progress cells.
const SEGMENT_H: f32 = 10.0;
/// Default track height of an `EfProgress` `Bar` or `Indeterminate`.
const TRACK_H: f32 = 6.0;
/// Release page shown before a check has returned its own URL.
const RELEASES_FALLBACK_URL: &str = "https://github.com/SuzumiyaHaruhi719/CorePilot/releases/latest";
/// Failure detail when the backend reports a failure without a message.
const FAILED_FALLBACK: &str = "更新失败";

#[derive(Clone, Debug, PartialEq, Eq)]
enum UpdatePhase {
    Idle,
    Checking,
    Downloading,
    Verifying,
    Staging,
    Swapping,
    Ready,
    Failed(SharedString),
}

impl UpdatePhase {
    fn from_backend(phase: &str, error: Option<String>) -> Self {
        match phase {
            "checking" => Self::Checking,
            "downloading" => Self::Downloading,
            "verifying" => Self::Verifying,
            "staging" => Self::Staging,
            "swapping" => Self::Swapping,
            "ready" => Self::Ready,
            "failed" => Self::Failed(
                error.map_or(SharedString::new_static(FAILED_FALLBACK), SharedString::from),
            ),
            _ => Self::Idle,
        }
    }

    fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading | Self::Verifying | Self::Staging | Self::Swapping
        )
    }

    fn is_installing(&self) -> bool {
        matches!(
            self,
            Self::Downloading | Self::Verifying | Self::Staging | Self::Swapping | Self::Ready
        )
    }

    /// Phases that show the progress block (R9#17–19): every busy phase and `Ready`.
    fn shows_progress(&self) -> bool {
        self.is_busy() || matches!(self, Self::Ready)
    }

    /// Position in the update pipeline; keys the one-shot flicker of the phase labels.
    fn rank(&self) -> u64 {
        match self {
            Self::Idle => 0,
            Self::Checking => 1,
            Self::Downloading => 2,
            Self::Verifying => 3,
            Self::Staging => 4,
            Self::Swapping => 5,
            Self::Ready => 6,
            Self::Failed(_) => 7,
        }
    }

    fn label(&self, lang: Lang) -> &'static str {
        match self {
            Self::Idle => tf(lang, "待命", "STANDBY"),
            Self::Checking => tf(lang, "正在检查发布清单...", "CHECKING MANIFEST..."),
            Self::Downloading => tf(lang, "正在下载更新包...", "DOWNLOADING PAYLOAD..."),
            Self::Verifying => tf(lang, "正在校验 Minisign 数字签名...", "VERIFYING MINISIGN..."),
            Self::Staging => tf(lang, "正在解包并准备替换...", "STAGING FILES..."),
            Self::Swapping => tf(lang, "正在原子替换程序文件...", "SWAPPING BINARIES..."),
            Self::Ready => tf(lang, "更新就绪，正在重启...", "READY · RELAUNCHING..."),
            Self::Failed(_) => tf(lang, "更新中断", "UPDATE ABORTED"),
        }
    }
}

/// Known completion of the running update step, or `None` while it cannot be measured
/// (checking the manifest, or downloading before the size is known).
fn progress_fraction(phase: &UpdatePhase, downloaded: u64, total: Option<u64>) -> Option<f32> {
    match (phase, total) {
        (UpdatePhase::Downloading, Some(total)) if total > 0 => {
            Some((downloaded as f32 / total as f32).clamp(0.0, 1.0))
        }
        (UpdatePhase::Verifying, _) => Some(0.88),
        (UpdatePhase::Staging, _) => Some(0.94),
        (UpdatePhase::Swapping | UpdatePhase::Ready, _) => Some(1.0),
        _ => None,
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Download counter (R9#18): the bytes and percent of the glided bar `pct` (0..=100) when the
/// size is known, else the raw byte count.
fn progress_detail(downloaded: u64, total: Option<u64>, pct: f32) -> SharedString {
    match total.filter(|&t| t > 0) {
        Some(total) => {
            let shown = (total as f64 * f64::from(pct) / 100.0).round() as u64;
            let pct = pct.round() as u32;
            format!("{} / {} ({pct}%)", format_bytes(shown), format_bytes(total)).into()
        }
        None => format_bytes(downloaded).into(),
    }
}

/// Display text of one release-notes line: leading `#` markers removed and trimmed; an empty
/// result keeps the row as a single space.
fn note_line(raw: &str) -> SharedString {
    let clean = raw.trim_start_matches('#').trim();
    if clean.is_empty() {
        SharedString::new_static(" ")
    } else {
        SharedString::from(clean.to_string())
    }
}

/// What the dialog shows of a check result, derived once per result instead of on every frame.
struct Release {
    available: bool,
    /// The running version with its `v` prefix.
    current: SharedString,
    /// The newest published version: as written to `skipped_version`, and with its `v` prefix.
    latest: Option<(SharedString, SharedString)>,
    /// Publish date: the part before the first `T`.
    pub_date: Option<SharedString>,
    flavor: Flavor,
    releases_url: &'static str,
    blockers: Vec<(Severity, SharedString)>,
    notes: Vec<SharedString>,
}

impl Release {
    /// Before a check result: the running version and the flavor of this process, read once.
    fn local() -> Self {
        Self {
            available: false,
            current: SharedString::new_static(concat!("v", env!("CARGO_PKG_VERSION"))),
            latest: None,
            pub_date: None,
            flavor: corepilot_core::updater::flavor(),
            releases_url: RELEASES_FALLBACK_URL,
            blockers: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn from_info(info: UpdateInfo) -> Self {
        Self {
            available: info.available,
            current: format!("v{}", info.current_version).into(),
            latest: info.latest_version.map(|ver| {
                let tag = SharedString::from(format!("v{ver}"));
                (SharedString::from(ver), tag)
            }),
            pub_date: info
                .pub_date
                .as_deref()
                .map(|s| s.split('T').next().unwrap_or(s).to_string().into()),
            flavor: info.flavor,
            releases_url: info.releases_url,
            blockers: info
                .blockers
                .into_iter()
                .map(|b| (b.severity, SharedString::from(b.message)))
                .collect(),
            notes: info
                .notes
                .as_deref()
                .map(|body| body.lines().take(120).map(note_line).collect())
                .unwrap_or_default(),
        }
    }
}

/// Aborts a background Tokio task immediately when the owning GPUI view drops
/// (closing the modal or closing the main window to tray).
struct AbortOnDrop(Option<Box<dyn FnOnce()>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

/// Endfield update modal overlay.
pub struct UpdaterModalView {
    release: Release,
    phase: UpdatePhase,
    /// What the progress block shows: the current phase while it is open, the last phase that
    /// showed it while it collapses.
    progress_phase: UpdatePhase,
    /// What the failure banner `upd-failed` shows: the failure while the phase is `Failed`, the
    /// last one while the banner leaves (R5 A1).
    failure_shown: motion::Lingering<SharedString>,
    /// What the blocker banners `upd-blocker` show: the release's blockers while it has any, the
    /// last ones while the banners leave (R5 A1).
    blockers_shown: motion::Lingering<Vec<(Severity, SharedString)>>,
    downloaded: u64,
    total: Option<u64>,
    focus_handle: FocusHandle,
    _bridge_guard: AbortOnDrop,
    _event_task: Task<()>,
    _op_task: Option<Task<()>>,
}

impl UpdaterModalView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let initial_info = rt.session_state().latest_update;
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        // Bridge CoreRuntime's Tokio broadcast events into GPUI via async_channel.
        // `_bridge_guard` aborts this Tokio task immediately when the view drops
        // (zero leaked parked tasks or broadcast receivers on modal/window close).
        let (ev_tx, ev_rx) = async_channel::bounded::<CoreEvent>(64);
        let mut broadcast_rx = rt.subscribe_events();
        let bridge_handle = rt.tokio_handle().spawn(async move {
            loop {
                match broadcast_rx.recv().await {
                    Ok(
                        ev @ (CoreEvent::UpdateProgress { .. } | CoreEvent::UpdateState { .. }),
                    ) => {
                        if ev_tx.send(ev).await.is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(corepilot_core::events::RecvError::Lagged(_)) => {}
                    Err(corepilot_core::events::RecvError::Closed) => break,
                }
            }
        });
        let _bridge_guard = AbortOnDrop(Some(Box::new(move || {
            bridge_handle.abort();
        })));

        let _event_task = cx.spawn(async move |this, cx: &mut AsyncApp| {
            while let Ok(ev) = ev_rx.recv().await {
                let alive = this
                    .update(cx, |view, cx| match ev {
                        CoreEvent::UpdateProgress { downloaded, total } => {
                            if view.downloaded != downloaded || view.total != total {
                                view.downloaded = downloaded;
                                view.total = total;
                                // Only the Downloading step shows these values.
                                if view.phase == UpdatePhase::Downloading {
                                    cx.notify();
                                }
                            }
                        }
                        CoreEvent::UpdateState { phase, error } => {
                            let next = UpdatePhase::from_backend(&phase, error);
                            if view.phase != next {
                                view.set_phase(next);
                                cx.notify();
                            }
                        }
                        _ => {}
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        });

        // A modal opened while an install runs shows it, with INSTALL disabled, and starts no
        // check (R4-CAPABILITIES.md section 8); the next `UpdateState` event corrects the phase.
        let installing = CorePilotGlobal::update_installing(cx);
        let needs_check = initial_info.is_none() && !installing;
        let first_phase = if installing {
            UpdatePhase::Downloading
        } else {
            UpdatePhase::Idle
        };
        let mut view = Self {
            release: initial_info.map_or_else(Release::local, Release::from_info),
            phase: first_phase.clone(),
            progress_phase: first_phase,
            failure_shown: motion::Lingering::new(),
            blockers_shown: motion::Lingering::new(),
            downloaded: 0,
            total: None,
            focus_handle,
            _bridge_guard,
            _event_task,
            _op_task: None,
        };

        if needs_check {
            view.trigger_check(cx);
        }

        view
    }

    fn set_phase(&mut self, next: UpdatePhase) {
        if next.shows_progress() {
            self.progress_phase = next.clone();
        }
        self.phase = next;
    }

    /// The operation's task ended without a result (its sender dropped): leave the busy phase so
    /// its sweeps unmount.
    fn abandon(&mut self, cx: &mut Context<Self>) {
        if self.phase.is_busy() {
            self.set_phase(UpdatePhase::Failed(SharedString::new_static(FAILED_FALLBACK)));
            cx.notify();
        }
    }

    fn trigger_check(&mut self, cx: &mut Context<Self>) {
        // A leaving modal does nothing (R5 A1.3).
        if !CorePilotGlobal::is_update_modal_open(cx) {
            return;
        }
        if self.phase.is_busy() {
            return;
        }
        let rt = CorePilotGlobal::runtime(cx);
        self.set_phase(UpdatePhase::Checking);
        self.downloaded = 0;
        self.total = None;
        cx.notify();

        let (tx, rx) = async_channel::bounded::<Result<UpdateInfo, String>>(1);
        rt.tokio_handle().spawn(async move {
            let res = corepilot_core::updater::update_check().await;
            let _ = tx.send(res).await;
        });

        self._op_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let res = rx.recv().await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Ok(info)) => {
                    view.release = Release::from_info(info);
                    view.set_phase(UpdatePhase::Idle);
                    cx.notify();
                }
                Ok(Err(err)) => {
                    view.set_phase(UpdatePhase::Failed(err.into()));
                    cx.notify();
                }
                Err(_) => view.abandon(cx),
            });
        }));
    }

    fn trigger_install(&mut self, cx: &mut Context<Self>) {
        // A leaving modal does nothing (R5 A1.3).
        if !CorePilotGlobal::is_update_modal_open(cx) {
            return;
        }
        if self.phase.is_busy() {
            return;
        }
        // The install cannot be orphaned (R4-CAPABILITIES.md section 8): the flag holds the modal
        // open and is cleared however the install ends, by a task that outlives the modal.
        CorePilotGlobal::set_update_installing(cx, true);
        let rt = CorePilotGlobal::runtime(cx);
        self.set_phase(UpdatePhase::Downloading);
        self.downloaded = 0;
        self.total = None;
        cx.notify();

        let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
        rt.tokio_handle().spawn(async move {
            let res = corepilot_core::updater::update_install().await;
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let failure = match rx.recv().await {
                // The app is about to restart: the flag stays set.
                Ok(Ok(())) => return,
                Ok(Err(err)) => Some(SharedString::from(err)),
                Err(_) => None,
            };
            let _ = this.update(cx, |view, cx| match failure {
                Some(err) => {
                    view.set_phase(UpdatePhase::Failed(err));
                    cx.notify();
                }
                None => view.abandon(cx),
            });
            cx.update(|cx| {
                CorePilotGlobal::set_update_installing(cx, false);
                cx.refresh_windows();
            });
        })
        .detach();
    }

    fn close_modal(window: &mut Window, cx: &mut App) {
        CorePilotGlobal::close_update_modal(cx);
        window.refresh();
    }

    /// Progress block (R9#17–19) while open or collapsing; `t` is its expanded share (0..=1).
    fn progress_block(
        &self,
        open: bool,
        t: f32,
        lang: Lang,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let step = &self.progress_phase;
        let fraction = progress_fraction(step, self.downloaded, self.total);
        // Glided in percent: the spring's settle tolerance is absolute. While no fraction is known
        // it rests at 0, so the cells fill in when the segmented bar takes over.
        let pct = motion::glide("upd-progress-glide", fraction.unwrap_or(0.0) * 100.0, window, cx)
            .clamp(0.0, 100.0);
        let detail = (*step == UpdatePhase::Downloading)
            .then(|| progress_detail(self.downloaded, self.total, pct));
        let (bar, bar_h) = match fraction {
            Some(_) => (
                EfProgress::new("upd-progress", pct / 100.0, ProgressKind::Segmented(40))
                    .height(SEGMENT_H),
                SEGMENT_H,
            ),
            None if open => (
                EfProgress::new("upd-progress-wait", 0.0, ProgressKind::Indeterminate),
                TRACK_H,
            ),
            // The operation ended: the sweep stops and only its track collapses.
            None => (
                EfProgress::new("upd-progress-wait", 0.0, ProgressKind::Bar),
                TRACK_H,
            ),
        };
        let content = v_flex()
            .pt(px(BODY_GAP))
            .gap(px(BODY_GAP))
            .child(
                h_flex()
                    .child(motion::flicker(
                        ef_text(EfText::LabelCjk, step.label(lang), ef.ink_secondary, cx),
                        ("upd-step", step.rank()),
                        2,
                        0,
                        cx,
                    ))
                    .child(div().flex_1())
                    .when_some(detail, |row, detail| {
                        row.child(ef_text(EfText::Counter, detail, ef.ink, cx))
                    }),
            )
            .child(bar);
        // The negative margin cancels the body gap above, which the clip carries as its top
        // padding, so the block grows from and shrinks to nothing.
        let full = BODY_GAP + PROGRESS_ROW_H + BODY_GAP + bar_h;
        div()
            .mt(px(-BODY_GAP))
            .overflow_hidden()
            .when(t < 1.0, |clip| clip.h(px(full * t)))
            .when(!open, |clip| clip.opacity(t))
            .child(motion::enter(
                content,
                "upd-progress-in",
                (0.0, motion::ENTER_RISE),
                0,
                cx,
            ))
            .into_any_element()
    }
}

impl Render for UpdaterModalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Still installing while the flag is clear: this view has lost its install (it ended
        // while another view or none listened). No `notify`: it is rendering.
        if self.phase.is_installing() && !CorePilotGlobal::update_installing(cx) {
            self.set_phase(UpdatePhase::Failed(SharedString::new_static(FAILED_FALLBACK)));
        }
        // The failure and blocker banners leave with motion (R5 A1).
        self.failure_shown.set(match &self.phase {
            UpdatePhase::Failed(err) => Some(err.clone()),
            _ => None,
        });
        self.blockers_shown
            .set((!self.release.blockers.is_empty()).then(|| self.release.blockers.clone()));
        let failure_t = motion::leaving(
            "upd-failed-presence",
            self.failure_shown.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if failure_t.is_none() && !self.failure_shown.shown() {
            self.failure_shown.clear();
        }
        let blockers_t = motion::leaving(
            "upd-blocker-presence",
            self.blockers_shown.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if blockers_t.is_none() && !self.blockers_shown.shown() {
            self.blockers_shown.clear();
        }
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let rt = CorePilotGlobal::runtime(cx);
        let release = &self.release;

        let is_installing = self.phase.is_installing();
        let is_busy = self.phase.is_busy();
        let is_checking = matches!(self.phase, UpdatePhase::Checking);
        let available = release.available;
        let has_hard_blocker = release
            .blockers
            .iter()
            .any(|(severity, _)| *severity == Severity::Block);
        let can_install = available && !has_hard_blocker && !is_busy;
        let flavor_tag = match release.flavor {
            Flavor::Portable => tf(lang, "便携版 · PORTABLE", "PORTABLE"),
            Flavor::Installer => tf(lang, "安装版 · INSTALLER", "INSTALLER"),
        };
        let failure = failure_t.zip(self.failure_shown.get().cloned());

        // 1. Version row.
        let (slot_key, latest_or_state) = match &release.latest {
            Some((_, tag)) => (
                2_u64,
                EfTagPair::new("LATEST", tag.clone())
                    .emphasis(true)
                    .into_any_element(),
            ),
            None => (
                u64::from(!is_checking),
                EfChip::new(
                    "upd-state",
                    if is_checking {
                        tf(lang, "检查中...", "CHECKING...")
                    } else {
                        tf(lang, "已是最新", "UP TO DATE")
                    },
                    ChipKind::Status,
                )
                .into_any_element(),
            ),
        };
        let version_row = h_flex()
            .gap(px(8.0))
            .child(EfTagPair::new("CURRENT", release.current.clone()))
            .child(endfield_icon(EndfieldIcon::ChevronRight, 14.0, ef.ink_secondary))
            .child(motion::flicker(
                div().child(latest_or_state),
                ("upd-latest", slot_key),
                2,
                0,
                cx,
            ))
            .child(EfChip::new("upd-flavor", flavor_tag, ChipKind::Code))
            .child(div().flex_1())
            .when_some(release.pub_date.clone(), |row, date| {
                row.child(motion::flicker(
                    ef_text(EfText::Caption, date, ef.ink_secondary, cx),
                    "upd-date",
                    2,
                    0,
                    cx,
                ))
            });

        // 2. Trust row.
        let trust_row = h_flex()
            .gap(px(6.0))
            .child(endfield_icon(EndfieldIcon::Shield, 14.0, ef.ok))
            .child(ef_text(
                EfText::Label,
                "ED25519 · MINISIGN VERIFIED",
                ef.ink_secondary,
                cx,
            ))
            .child(div().flex_1())
            .child(motion::flicker(
                ef_text(EfText::Caption, self.phase.label(lang), ef.ink_body, cx),
                ("upd-phase", self.phase.rank()),
                2,
                0,
                cx,
            ));

        // 3. Blockers and failure.
        let blocker_banners = blockers_t
            .zip(self.blockers_shown.get())
            .into_iter()
            .flat_map(|(t, blockers)| blockers.iter().enumerate().map(move |entry| (t, entry)))
            .map(|(t, (i, (severity, message)))| {
                let (title, tone) = match severity {
                    Severity::Block => (
                        tf(
                            lang,
                            "阻塞条件 · 必须先解除方可安装",
                            "INSTALL BLOCKED · RESOLVE BEFORE UPDATING",
                        ),
                        EfTone::Danger,
                    ),
                    Severity::Warn => (
                        tf(
                            lang,
                            "风险提示 · 安装将中断以下任务",
                            "CAUTION · ACTIVE WORK WILL BE INTERRUPTED",
                        ),
                        EfTone::Notice,
                    ),
                };
                EfHazardBanner::new(("upd-blocker", i), title)
                    .desc(message.clone())
                    .tone(tone)
                    .presence(t)
                    .collapse(true)
            });

        // 4. Progress: expands when its operation starts, collapses after it ends.
        let progress_open = self.phase.shows_progress();
        let progress_t = motion::expand("upd-progress-block", progress_open, 1.0, window, cx);
        let progress_block = (progress_open || progress_t > 0.0)
            .then(|| self.progress_block(progress_open, progress_t, lang, window, cx));

        // 5. Release notes.
        let notes_empty = release.notes.is_empty().then(|| {
            let (key, text) = if is_checking {
                (
                    0_u64,
                    tf(
                        lang,
                        "正在从 GitHub Releases 拉取更新说明...",
                        "Fetching release manifest from GitHub Releases...",
                    ),
                )
            } else if available {
                (
                    1,
                    tf(
                        lang,
                        "该版本未提供附加说明。",
                        "No release notes provided for this build.",
                    ),
                )
            } else {
                (
                    2,
                    tf(
                        lang,
                        "当前运行的 CorePilot 已是最新正式版本。",
                        "You are running the latest CorePilot release.",
                    ),
                )
            };
            motion::flicker(
                ef_text(EfText::Caption, text, ef.ink_secondary, cx),
                ("upd-notes-empty", key),
                2,
                0,
                cx,
            )
        });
        let notes_well = EfWell::new().child(
            v_flex()
                .w_full()
                .max_h(px(NOTES_SCROLL_MAX_H))
                .gap(px(4.0))
                .overflow_y_scrollbar()
                .children(notes_empty)
                .children(release.notes.iter().enumerate().map(|(i, line)| {
                    motion::enter_staggered(
                        ef_text(EfText::Body, line.clone(), ef.ink_body, cx),
                        ("upd-note", i),
                        i,
                        (0.0, 8.0),
                        0,
                        cx,
                    )
                })),
        );

        let body = v_flex()
            .gap(px(BODY_GAP))
            .child(version_row)
            .child(trust_row)
            .children(blocker_banners)
            .when_some(failure, |col, (t, err)| {
                col.child(
                    EfHazardBanner::new(
                        "upd-failed",
                        tf(lang, "更新执行失败 · UPDATE ERROR", "UPDATE FAILED"),
                    )
                    .desc(err)
                    .tone(EfTone::Danger)
                    .presence(t)
                    .collapse(true),
                )
            })
            .children(progress_block)
            .child(EfSectionTitle::new(tf(
                lang,
                "版本更新日志 · RELEASE NOTES",
                "RELEASE NOTES",
            )))
            .child(notes_well);

        // Footer.
        let skip = release
            .latest
            .as_ref()
            .filter(|_| available)
            .map(|(ver, _)| {
                let rt_s = Arc::clone(&rt);
                let ver = ver.clone();
                motion::enter(
                    div().child(
                        EfButton::new("upd-skip", tf(lang, "跳过此版本", "SKIP"), ButtonKind::Text)
                            .disabled(is_installing)
                            .on_click(move |_, window, cx| {
                                if !CorePilotGlobal::is_update_modal_open(cx) {
                                    return;
                                }
                                let v = ver.to_string();
                                rt_s.update_settings(|s| {
                                    s.skipped_version = Some(v);
                                });
                                Self::close_modal(window, cx);
                            }),
                    ),
                    "upd-skip-in",
                    (0.0, motion::ENTER_RISE),
                    0,
                    cx,
                )
            });
        let releases_url = release.releases_url;
        let releases = EfButton::new(
            "upd-releases",
            tf(lang, "打开发布页", "RELEASES"),
            ButtonKind::Text,
        )
        .on_click(move |_, _, cx| {
            if !CorePilotGlobal::is_update_modal_open(cx) {
                return;
            }
            let url = releases_url.to_string();
            rt.tokio_handle().spawn(async move {
                let _ = corepilot_core::win_util::open_external_url(url).await;
            });
        });
        let recheck = EfButton::new(
            "upd-recheck",
            tf(lang, "重新检查", "RECHECK"),
            ButtonKind::Secondary,
        )
        .disabled(is_busy)
        .on_click(cx.listener(|this, _, _, cx| {
            this.trigger_check(cx);
        }));
        let later = EfButton::new("upd-later", tf(lang, "稍后提醒", "LATER"), ButtonKind::Light)
            .disabled(is_installing)
            .on_click(|_, window, cx| {
                Self::close_modal(window, cx);
            });
        let install = EfButton::new(
            "upd-install",
            if is_installing {
                tf(lang, "正在更新", "UPDATING")
            } else {
                tf(lang, "立即更新", "INSTALL NOW")
            },
            ButtonKind::Primary,
        )
        .busy(is_installing)
        .disabled(!can_install)
        .on_click(cx.listener(|this, _, _, cx| {
            this.trigger_install(cx);
        }));

        // The shell keeps this view mounted while it leaves and drops it once the same amount,
        // kept by the shell under the same id, is gone (R5 B13).
        let presence = motion::leaving(
            "updater-modal-presence",
            CorePilotGlobal::is_update_modal_open(cx),
            dur::LEAVE,
            window,
            cx,
        );
        div()
            .track_focus(&self.focus_handle)
            .absolute()
            .inset_0()
            .child(
                EfDialog::new("updater-modal", tf(lang, "系统更新", "SYSTEM UPDATE"))
                    .presence(presence.unwrap_or(0.0))
                    .code("COREPILOT")
                    .width(640.0)
                    .on_close(move |_, window, cx| {
                        if !is_installing {
                            Self::close_modal(window, cx);
                        }
                    })
                    .dismiss_on_scrim(true)
                    .body(body)
                    .when_some(skip, |dialog, skip| dialog.footer(skip))
                    .footer(releases)
                    .footer(recheck)
                    .footer(later)
                    .footer(install),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_fraction_is_known_only_for_measurable_steps() {
        assert_eq!(progress_fraction(&UpdatePhase::Checking, 0, None), None);
        assert_eq!(progress_fraction(&UpdatePhase::Downloading, 512, None), None);
        assert_eq!(progress_fraction(&UpdatePhase::Downloading, 512, Some(0)), None);
        assert_eq!(
            progress_fraction(&UpdatePhase::Downloading, 50, Some(100)),
            Some(0.5)
        );
        assert_eq!(
            progress_fraction(&UpdatePhase::Downloading, 150, Some(100)),
            Some(1.0)
        );
        assert_eq!(progress_fraction(&UpdatePhase::Verifying, 0, None), Some(0.88));
        assert_eq!(progress_fraction(&UpdatePhase::Staging, 0, None), Some(0.94));
        assert_eq!(progress_fraction(&UpdatePhase::Swapping, 0, None), Some(1.0));
        assert_eq!(progress_fraction(&UpdatePhase::Ready, 0, None), Some(1.0));
        assert_eq!(progress_fraction(&UpdatePhase::Idle, 0, Some(100)), None);
        assert_eq!(
            progress_fraction(&UpdatePhase::Failed("x".into()), 50, Some(100)),
            None
        );
    }

    #[test]
    fn progress_detail_follows_the_glided_percent_or_counts_raw_bytes() {
        let mb = 1024 * 1024;
        assert_eq!(
            progress_detail(mb, Some(2 * mb), 50.0).as_ref(),
            "1.0 MB / 2.0 MB (50%)"
        );
        assert_eq!(
            progress_detail(2 * mb, Some(2 * mb), 25.0).as_ref(),
            "512 KB / 2.0 MB (25%)"
        );
        assert_eq!(progress_detail(3 * 1024, None, 0.0).as_ref(), "3 KB");
        assert_eq!(progress_detail(700, Some(0), 0.0).as_ref(), "700 B");
    }

    #[test]
    fn progress_block_follows_busy_phases_and_ready() {
        for phase in [
            UpdatePhase::Checking,
            UpdatePhase::Downloading,
            UpdatePhase::Verifying,
            UpdatePhase::Staging,
            UpdatePhase::Swapping,
            UpdatePhase::Ready,
        ] {
            assert!(phase.shows_progress(), "{phase:?}");
        }
        assert!(!UpdatePhase::Idle.shows_progress());
        assert!(!UpdatePhase::Failed("x".into()).shows_progress());
    }

    #[test]
    fn backend_failure_without_message_uses_the_fallback() {
        assert_eq!(
            UpdatePhase::from_backend("failed", None),
            UpdatePhase::Failed(SharedString::new_static(FAILED_FALLBACK))
        );
        assert_eq!(
            UpdatePhase::from_backend("failed", Some("boom".into())),
            UpdatePhase::Failed("boom".into())
        );
        assert_eq!(UpdatePhase::from_backend("idle", None), UpdatePhase::Idle);
    }

    #[test]
    fn note_line_strips_heading_markers_and_keeps_blank_rows() {
        assert_eq!(note_line("## Fixes").as_ref(), "Fixes");
        assert_eq!(note_line("#Title  ").as_ref(), "Title");
        assert_eq!(note_line("  - item ").as_ref(), "- item");
        assert_eq!(note_line("").as_ref(), " ");
        assert_eq!(note_line("###").as_ref(), " ");
        assert_eq!(note_line("修复 # 号").as_ref(), "修复 # 号");
    }
}
