//! Native G604 setup. The dialog owns its entity; the agent owns all device I/O.
use crate::services::ipc::{G604Control, MacroState};
use crate::state::AppState;
use crate::ui::components::control_button;
use crate::ui::theme::{self, Typography as _};
use gpui::{
    App, AppContext as _, Context, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div,
};
use gpui_kit::component::{
    Disableable as _, WindowExt as _, button::ButtonVariants as _, collapsible::Collapsible,
    h_flex, v_flex,
};
use openlogi_core::macros::MacroStatus;
use openlogi_core::macros::g604::{G604Command, G604Status};
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_millis(300);

/// Open one retained standard dialog, with an independent, dialog-scoped poller.
/// Call from the macros feature with `wizard::open(window, cx)`.
pub(super) fn open(window: &mut Window, cx: &mut App) {
    // A modal already owns the window's decision path (including this wizard).
    if window.has_active_dialog(cx) {
        return;
    }
    let wizard = cx.new(G604Wizard::new);
    window.open_dialog(cx, move |dialog, window, _| {
        let cancel = wizard.clone();
        let confirm = wizard.clone();
        // Dialog::w takes Pixels in the installed Kit revision. Resolve the
        // relative width here so zoom and small windows still bound the modal.
        let width =
            (window.rem_size() * 34.0).min(window.viewport_size().width - window.rem_size() * 2.0);
        dialog
            .w(width)
            .max_h(window.viewport_size().height * 0.8)
            .title(tr!("macros_ui.g604_wizard_title"))
            .overlay_closable(false)
            .keyboard(true)
            .footer(div())
            .child(wizard.clone())
            .on_cancel(move |_, window, cx| {
                cancel.update(cx, |wizard, cx| wizard.request_exit(window, cx));
                // Esc and the standard close button request our exit decision;
                // neither may pop the dialog independently of restoration.
                false
            })
            .on_ok(move |_, window, cx| {
                confirm.update(cx, |wizard, cx| wizard.advance(window, cx));
                false
            })
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Backup,
    Calibrate(u8),
    Write,
    Verify(u8),
    Enable,
    Complete,
    Recovery,
}

impl Step {
    fn from_status(status: &G604Status) -> Self {
        // Never infer enablement from prepared, verified, or journal presence.
        if status.enabled {
            return Self::Complete;
        }
        if status.recovery_pending && status.error.is_some() && status.awaiting.is_none() {
            return Self::Recovery;
        }
        if status.prepared {
            return next_button(status.awaiting, |ix| !status.verified[ix])
                .map_or(Self::Enable, Self::Verify);
        }
        if status.recovery_pending {
            return next_button(status.awaiting, |ix| status.slots[ix].is_none())
                .map_or(Self::Write, Self::Calibrate);
        }
        Self::Backup
    }

    fn number(self) -> Option<u8> {
        match self {
            Self::Backup => Some(1),
            Self::Calibrate(ix) => Some(2 + ix),
            Self::Write => Some(8),
            Self::Verify(ix) => Some(9 + ix),
            Self::Enable => Some(15),
            Self::Complete | Self::Recovery => None,
        }
    }

    fn operation(self) -> Option<Operation> {
        match self {
            Self::Backup => Some(Operation::Backup),
            Self::Calibrate(ix) => Some(Operation::Calibrate(ix)),
            Self::Write => Some(Operation::Write),
            Self::Verify(ix) => Some(Operation::Verify(ix)),
            Self::Enable => Some(Operation::Enable),
            Self::Complete | Self::Recovery => None,
        }
    }
}

fn next_button(awaiting: Option<u8>, unfinished: impl Fn(usize) -> bool) -> Option<u8> {
    // Preserve an existing device-attributed capture, including out-of-order
    // work from an earlier UI. Only fall back to the first unfinished button.
    awaiting
        .filter(|ix| *ix < 6 && unfinished(usize::from(*ix)))
        .or_else(|| (0..6).find(|ix| unfinished(usize::from(*ix))))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Backup,
    Calibrate(u8),
    Write,
    Verify(u8),
    Enable,
    Restore,
}

impl Operation {
    fn command(self) -> G604Command {
        match self {
            Self::Backup => G604Command::Begin,
            Self::Calibrate(ix) => G604Command::Calibrate(ix),
            // These IPC names predate the separate user-facing write/enable steps.
            Self::Write => G604Command::Enable,
            Self::Verify(ix) => G604Command::Verify(ix),
            Self::Enable => G604Command::Accept,
            Self::Restore => G604Command::Restore,
        }
    }

    fn label(self) -> SharedString {
        match self {
            Self::Backup => tr!("macros_ui.g604_wizard_backup_action"),
            Self::Calibrate(ix) => tr!(
                "macros_ui.g604_wizard_calibrate_action",
                button = button(ix)
            ),
            Self::Write => tr!("macros_ui.g604_wizard_write_action"),
            Self::Verify(ix) => tr!("macros_ui.g604_wizard_verify_action", button = button(ix)),
            Self::Enable => tr!("macros_ui.g604_wizard_enable_action"),
            Self::Restore => tr!("macros_ui.g604_wizard_restore_action"),
        }
    }
}

fn button(ix: u8) -> String {
    format!("G{}", ix + 4)
}

#[derive(Default)]
enum SyncState {
    #[default]
    Loading,
    Current,
    RefreshRequired,
    Unavailable(String),
}

enum Failure {
    Command(Operation, String),
    RestoreUnconfirmed,
}

/// A coherent cached snapshot plus its request identity. No hardware decisions
/// or journal contents are reconstructed in the frontend.
#[derive(Default)]
struct Session {
    status: Option<G604Status>,
    macros: MacroStatus,
    sync: SyncState,
    pending: Option<Operation>,
    revision: u64,
    failure: Option<Failure>,
}

impl Session {
    fn step(&self) -> Option<Step> {
        self.status.as_ref().map(|status| {
            if self.restore_failed() {
                Step::Recovery
            } else {
                Step::from_status(status)
            }
        })
    }

    fn restore_failed(&self) -> bool {
        matches!(
            self.failure,
            Some(Failure::Command(Operation::Restore, _) | Failure::RestoreUnconfirmed)
        )
    }

    fn ready(&self) -> bool {
        self.pending.is_none() && matches!(self.sync, SyncState::Current)
    }

    fn awaiting_press(&self) -> bool {
        self.status.as_ref().is_some_and(|status| {
            status.awaiting.is_some_and(|ix| ix < 6) && status.error.is_none()
        })
    }

    fn next_operation(&self) -> Option<Operation> {
        if !self.ready() || self.awaiting_press() {
            return None;
        }
        self.step().and_then(Step::operation)
    }

    fn restore_required(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status.recovery_pending || status.prepared || status.enabled)
            || self.restore_failed()
            || self.pending == Some(Operation::Restore)
    }

    fn start(&mut self, operation: Operation) -> Option<u64> {
        if !self.ready()
            || if operation == Operation::Restore {
                !self.restore_required()
            } else {
                self.next_operation() != Some(operation)
            }
        {
            return None;
        }
        self.revision += 1;
        self.pending = Some(operation);
        self.failure = None;
        Some(self.revision)
    }

    fn queried(&mut self, revision: u64, result: Result<(MacroStatus, G604Status), String>) {
        if self.revision != revision || self.pending.is_some() {
            return;
        }
        match result {
            Ok((macros, status)) => {
                self.macros = macros;
                self.status = Some(status);
                self.sync = SyncState::Current;
            }
            Err(error) => self.sync = SyncState::Unavailable(error),
        }
    }

    /// Return true only for an explicitly confirmed successful Restore reply.
    fn finished(&mut self, revision: u64, result: Result<G604Status, String>) -> bool {
        if revision != self.revision {
            return false;
        }
        let Some(operation) = self.pending.take() else {
            return false;
        };
        match result {
            Ok(status) => {
                let restored = operation == Operation::Restore
                    && !status.recovery_pending
                    && !status.prepared
                    && !status.enabled
                    && status.awaiting.is_none()
                    && status.error.is_none();
                self.status = Some(status);
                self.sync = SyncState::Current;
                if operation == Operation::Restore && !restored {
                    self.failure = Some(Failure::RestoreUnconfirmed);
                }
                restored
            }
            Err(error) => {
                // The last good snapshot and recovery affordance survive failure.
                // Reconcile with the agent before offering any repeat command.
                self.failure = Some(Failure::Command(operation, error));
                self.sync = SyncState::RefreshRequired;
                false
            }
        }
    }
}

#[derive(Default, PartialEq, Eq)]
enum Screen {
    #[default]
    Setup,
    Exit,
}

struct G604Wizard {
    session: Session,
    screen: Screen,
    details_open: bool,
    poll_task: Option<gpui::Task<()>>,
    command_task: Option<gpui::Task<()>>,
}

impl G604Wizard {
    fn new(cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |wizard, cx| {
            loop {
                let pending = wizard.update(cx, |wizard, cx| {
                    if wizard.session.pending.is_some() {
                        return None;
                    }
                    let revision = wizard.session.revision;
                    let (reply, rx) = tokio::sync::oneshot::channel();
                    if AppState::try_read(cx)
                        .is_some_and(|state| state.macro_request(MacroState { reply }))
                    {
                        Some((revision, rx))
                    } else {
                        wizard.session.queried(
                            revision,
                            Err(tr!("macros_ui.g604_wizard_agent_unavailable").into()),
                        );
                        cx.notify();
                        None
                    }
                });
                let Ok(pending) = pending else { break };
                if let Some((revision, rx)) = pending {
                    let result = rx.await.unwrap_or_else(|error| Err(error.to_string()));
                    if wizard
                        .update(cx, |wizard, cx| {
                            wizard.session.queried(revision, result);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
            }
        });
        Self {
            session: Session::default(),
            screen: Screen::Setup,
            details_open: false,
            poll_task: Some(poll),
            command_task: None,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll_task = None;
        window.close_dialog(cx);
    }

    fn request_exit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.pending.is_some() {
            return;
        }
        if self.session.ready() && self.session.step() == Some(Step::Complete) {
            self.close(window, cx);
        } else {
            self.screen = Screen::Exit;
            cx.notify();
        }
    }

    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen == Screen::Exit {
            if self.session.ready() {
                if self.session.restore_required() {
                    self.run(Operation::Restore, window, cx);
                } else {
                    // Before Begin (or after agent-confirmed automatic rollback),
                    // there is no changed profile or recovery journal to restore.
                    self.close(window, cx);
                }
            }
        } else if self.session.ready() && self.session.step() == Some(Step::Complete) {
            self.close(window, cx);
        } else if let Some(operation) = self.session.next_operation() {
            self.run(operation, window, cx);
        }
    }

    fn run(&mut self, operation: Operation, window: &mut Window, cx: &mut Context<Self>) {
        if !cfg!(target_os = "windows") {
            return;
        }
        let Some(revision) = self.session.start(operation) else {
            return;
        };
        let (reply, rx) = tokio::sync::oneshot::channel();
        if !AppState::try_read(cx).is_some_and(|state| {
            state.macro_request(G604Control {
                command: operation.command(),
                reply,
            })
        }) {
            self.session.finished(
                revision,
                Err(tr!("macros_ui.g604_wizard_agent_unavailable").into()),
            );
            cx.notify();
            return;
        }
        self.command_task = Some(cx.spawn_in(window, async move |wizard, cx| {
            let result = rx.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = wizard.update_in(cx, |wizard, window, cx| {
                if wizard.session.finished(revision, result) {
                    wizard.close(window, cx);
                } else {
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn render_step(&self, cx: &Context<Self>) -> gpui::AnyElement {
        let pal = theme::palette(cx);
        let (title, help) = match self.session.step() {
            None => (
                tr!("macros_ui.g604_wizard_loading"),
                tr!("macros_ui.g604_wizard_loading_help"),
            ),
            Some(Step::Backup) => (
                tr!("macros_ui.g604_wizard_backup_title"),
                tr!("macros_ui.g604_wizard_backup_help"),
            ),
            Some(Step::Calibrate(ix)) => (
                tr!(
                    "macros_ui.g604_wizard_calibrate_title",
                    button = button(ix),
                    count = ix + 1
                ),
                tr!("macros_ui.g604_wizard_calibrate_help", button = button(ix)),
            ),
            Some(Step::Write) => (
                tr!("macros_ui.g604_wizard_write_title"),
                tr!("macros_ui.g604_wizard_write_help"),
            ),
            Some(Step::Verify(ix)) => (
                tr!(
                    "macros_ui.g604_wizard_verify_title",
                    button = button(ix),
                    count = ix + 1
                ),
                tr!(
                    "macros_ui.g604_wizard_verify_help",
                    button = button(ix),
                    key = format!("F{}", ix + 13)
                ),
            ),
            Some(Step::Enable) => (
                tr!("macros_ui.g604_wizard_enable_title"),
                tr!("macros_ui.g604_wizard_enable_help"),
            ),
            Some(Step::Complete) => (
                tr!("macros_ui.g604_wizard_complete_title"),
                tr!("macros_ui.g604_wizard_complete_help"),
            ),
            Some(Step::Recovery) => (
                tr!("macros_ui.g604_wizard_recovery_title"),
                tr!("macros_ui.g604_wizard_recovery_help"),
            ),
        };
        v_flex()
            .gap_2()
            .children(self.session.step().and_then(Step::number).map(|step| {
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(tr!("macros_ui.g604_wizard_step_count", step = step))
            }))
            .child(div().text_heading().child(title))
            .child(div().text_body().whitespace_normal().child(help))
            .children(self.session.status.as_ref().map(|status| {
                let label = if status.enabled {
                    tr!("macros_ui.g604_wizard_enabled")
                } else if status.prepared && status.verified.iter().all(|verified| *verified) {
                    tr!("macros_ui.g604_wizard_verified_disabled")
                } else if status.prepared {
                    tr!("macros_ui.g604_wizard_prepared_unverified")
                } else if status.recovery_pending {
                    tr!("macros_ui.g604_wizard_recovery_saved")
                } else {
                    tr!("macros_ui.g604_wizard_not_configured")
                };
                div().text_body().whitespace_normal().child(label)
            }))
            .into_any_element()
    }

    fn render_feedback(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let pal = theme::palette(cx);
        let mut feedback = v_flex().gap_2();
        if let Some(operation) = self.session.pending {
            feedback = feedback.child(div().text_body().child(tr!(
                "macros_ui.g604_wizard_busy",
                action = operation.label()
            )));
        } else if let Some(status) = &self.session.status
            && let Some(ix) = status.awaiting.filter(|ix| *ix < 6)
            && status.error.is_none()
        {
            feedback = feedback.child(
                div()
                    .text_body()
                    .child(tr!("macros_ui.g604_wizard_press", button = button(ix))),
            );
        }
        let sync_error = match &self.session.sync {
            SyncState::Unavailable(error) => Some(error.as_str()),
            _ => None,
        };
        let command_error = self.session.failure.as_ref().map(|failure| match failure {
            Failure::Command(_, error) => SharedString::from(error.clone()),
            Failure::RestoreUnconfirmed => tr!("macros_ui.g604_wizard_restore_unconfirmed"),
        });
        let hardware_error = self
            .session
            .status
            .as_ref()
            .and_then(|status| status.error.as_deref());
        if sync_error.is_some() || matches!(self.session.sync, SyncState::RefreshRequired) {
            feedback = feedback.child(
                div()
                    .text_body()
                    .whitespace_normal()
                    .child(tr!("macros_ui.g604_wizard_connection_help")),
            );
        }
        if command_error.is_some() || hardware_error.is_some() {
            feedback = feedback.child(
                div()
                    .text_body()
                    .whitespace_normal()
                    .child(tr!("macros_ui.g604_wizard_error_help")),
            );
        }
        if sync_error.is_some() || command_error.is_some() || hardware_error.is_some() {
            feedback = feedback.child(
                Collapsible::new()
                    .open(self.details_open)
                    .child(
                        control_button("g604-wizard-details")
                            .ghost()
                            .label(if self.details_open {
                                tr!("macros_ui.g604_wizard_hide_details")
                            } else {
                                tr!("macros_ui.g604_wizard_show_details")
                            })
                            .on_click(cx.listener(|wizard, _, _, cx| {
                                wizard.details_open = !wizard.details_open;
                                cx.notify();
                            })),
                    )
                    .content(
                        v_flex()
                            .gap_1()
                            .text_color(pal.text_muted)
                            .child(div().text_body().child(tr!(
                                "macros_ui.g604_wizard_macro_status",
                                running = self.session.macros.running.len(),
                                recording = self.session.macros.recording
                            )))
                            .children(sync_error.map(|error| detail_line(error.to_owned())))
                            .children(command_error.map(detail_line))
                            .children(hardware_error.map(|error| detail_line(error.to_owned()))),
                    ),
            );
        }
        feedback.into_any_element()
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let awaiting = self.session.awaiting_press();
        let label = if self.session.step() == Some(Step::Complete) {
            tr!("macros_ui.g604_wizard_done")
        } else if awaiting {
            tr!("macros_ui.g604_wizard_waiting")
        } else {
            self.session
                .step()
                .and_then(Step::operation)
                .map_or_else(|| tr!("macros_ui.g604_wizard_next"), Operation::label)
        };
        let next_disabled = !self.session.ready()
            || (!matches!(self.session.step(), Some(Step::Complete))
                && self.session.next_operation().is_none())
            || !cfg!(target_os = "windows");
        h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                control_button("g604-wizard-restore")
                    .label(tr!("macros_ui.g604_wizard_restore_action"))
                    .disabled(
                        !self.session.ready()
                            || !self.session.restore_required()
                            || !cfg!(target_os = "windows"),
                    )
                    .on_click(cx.listener(|wizard, _, window, cx| {
                        wizard.run(Operation::Restore, window, cx);
                    })),
            )
            .child(
                control_button("g604-wizard-next")
                    .primary()
                    .label(label)
                    .disabled(next_disabled)
                    .on_click(cx.listener(|wizard, _, window, cx| wizard.advance(window, cx))),
            )
            .into_any_element()
    }

    fn render_exit(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let restore = self.session.restore_required();
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_heading()
                    .child(tr!("macros_ui.g604_wizard_exit_title")),
            )
            .child(div().text_body().whitespace_normal().child(if restore {
                tr!("macros_ui.g604_wizard_exit_restore_help")
            } else if !self.session.ready() {
                tr!("macros_ui.g604_wizard_exit_wait_help")
            } else {
                tr!("macros_ui.g604_wizard_exit_help")
            }))
            .child(self.render_feedback(cx))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        control_button("g604-wizard-continue")
                            .label(tr!("macros_ui.g604_wizard_continue"))
                            .disabled(self.session.pending.is_some())
                            .on_click(cx.listener(|wizard, _, _, cx| {
                                wizard.screen = Screen::Setup;
                                cx.notify();
                            })),
                    )
                    .child(
                        control_button("g604-wizard-exit-restore")
                            .primary()
                            .label(if restore {
                                tr!("macros_ui.g604_wizard_exit_restore")
                            } else {
                                tr!("macros_ui.g604_wizard_exit")
                            })
                            .disabled(
                                !self.session.ready() || (restore && !cfg!(target_os = "windows")),
                            )
                            .on_click(
                                cx.listener(|wizard, _, window, cx| wizard.advance(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for G604Wizard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.screen == Screen::Exit {
            self.render_exit(cx)
        } else {
            v_flex()
                .gap_3()
                .child(self.render_step(cx))
                .children((!cfg!(target_os = "windows")).then(|| {
                    div()
                        .text_body()
                        .whitespace_normal()
                        .child(tr!("macros_ui.g604_wizard_windows_only"))
                }))
                .child(self.render_feedback(cx))
                .child(self.render_actions(cx))
                .into_any_element()
        };
        // The standard Dialog body owns scrolling; do not add a nested viewport.
        v_flex().w_full().min_w_0().gap_3().child(content)
    }
}

fn detail_line(text: impl Into<SharedString>) -> impl IntoElement {
    div().text_body().whitespace_normal().child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(status: G604Status) -> Session {
        let mut session = Session::default();
        session.queried(0, Ok((MacroStatus::default(), status)));
        session
    }

    #[test]
    fn g604_wizard_guides_each_press_before_writing_and_enabling() {
        let mut session = session(G604Status::default());
        assert_eq!(session.next_operation(), Some(Operation::Backup));
        let revision = session.start(Operation::Backup).unwrap();
        assert!(
            session.start(Operation::Backup).is_none(),
            "duplicate command while busy"
        );
        let mut status = G604Status {
            recovery_pending: true,
            ..Default::default()
        };
        assert!(!session.finished(revision, Ok(status.clone())));
        for ix in 0..6 {
            assert_eq!(session.step(), Some(Step::Calibrate(ix)));
            let revision = session.start(Operation::Calibrate(ix)).unwrap();
            status.awaiting = Some(ix);
            assert!(!session.finished(revision, Ok(status.clone())));
            assert!(
                session.next_operation().is_none(),
                "wait for physical capture"
            );
            status.slots[usize::from(ix)] = Some(ix + 3);
            status.awaiting = None;
            session.queried(revision, Ok((MacroStatus::default(), status.clone())));
        }
        assert_eq!(session.step(), Some(Step::Write));
        let revision = session.start(Operation::Write).unwrap();
        status.prepared = true;
        assert!(!session.finished(revision, Ok(status.clone())));
        for ix in 0..6 {
            assert_eq!(session.step(), Some(Step::Verify(ix)));
            assert_ne!(session.step(), Some(Step::Complete));
            let revision = session.start(Operation::Verify(ix)).unwrap();
            status.awaiting = Some(ix);
            assert!(!session.finished(revision, Ok(status.clone())));
            assert!(
                session.start(Operation::Enable).is_none(),
                "no premature activation"
            );
            status.verified[usize::from(ix)] = true;
            status.awaiting = None;
            session.queried(revision, Ok((MacroStatus::default(), status.clone())));
        }
        assert_eq!(session.step(), Some(Step::Enable));
        let revision = session.start(Operation::Enable).unwrap();
        assert!(
            !session.finished(revision, Ok(status.clone())),
            "Accept reply must confirm enabled"
        );
        assert_eq!(session.step(), Some(Step::Enable));
        status.enabled = true;
        session.queried(revision, Ok((MacroStatus::default(), status)));
        assert_eq!(session.step(), Some(Step::Complete));
    }

    #[test]
    fn g604_wizard_resumes_reported_capture_and_never_infers_prepared_from_journal() {
        let mut status = G604Status {
            recovery_pending: true,
            awaiting: Some(4),
            ..Default::default()
        };
        status.slots[0] = Some(3);
        assert_eq!(Step::from_status(&status), Step::Calibrate(4));
        status.awaiting = Some(255);
        assert_eq!(Step::from_status(&status), Step::Calibrate(1));
        status.slots = [Some(3), Some(4), Some(5), Some(6), Some(7), Some(8)];
        assert_eq!(Step::from_status(&status), Step::Write);
        status.awaiting = None;
        status.prepared = true;
        status.verified = [true, false, true, false, false, false];
        assert_eq!(Step::from_status(&status), Step::Verify(1));
        status.error = Some("Recovery journal cannot be read".into());
        assert_eq!(Step::from_status(&status), Step::Recovery);
    }

    #[test]
    fn g604_wizard_rejects_precommand_taskpoll_task_and_offline_repeats() {
        let mut session = session(G604Status::default());
        let revision = session.start(Operation::Backup).unwrap();
        session.queried(0, Err("stale disconnection".into()));
        assert!(matches!(session.sync, SyncState::Current));
        assert!(!session.finished(revision, Err("response lost".into())));
        assert!(
            session.start(Operation::Backup).is_none(),
            "reconcile before retry"
        );
        session.queried(0, Ok((MacroStatus::default(), G604Status::default())));
        assert!(
            session.next_operation().is_none(),
            "stale poll cannot unblock"
        );
        session.queried(
            revision,
            Ok((
                MacroStatus::default(),
                G604Status {
                    recovery_pending: true,
                    ..Default::default()
                },
            )),
        );
        assert_eq!(session.next_operation(), Some(Operation::Calibrate(0)));
    }

    #[test]
    fn g604_wizard_failed_restore_keeps_recovery_and_only_confirmed_reply_closes() {
        let mut session = session(G604Status {
            recovery_pending: true,
            prepared: true,
            ..Default::default()
        });
        let revision = session.start(Operation::Restore).unwrap();
        assert!(!session.finished(revision, Err("reconnect the same mouse".into())));
        assert!(session.restore_required());
        assert!(
            session.status.as_ref().unwrap().prepared,
            "preserve last known device state"
        );
        session.queried(
            revision,
            Ok((
                MacroStatus::default(),
                G604Status {
                    recovery_pending: true,
                    ..Default::default()
                },
            )),
        );
        let revision = session.start(Operation::Restore).unwrap();
        assert!(!session.finished(
            revision,
            Ok(G604Status {
                recovery_pending: true,
                ..Default::default()
            })
        ));
        assert!(
            session.restore_required(),
            "an inconsistent OK is not restoration"
        );
        session.queried(
            revision,
            Ok((
                MacroStatus::default(),
                G604Status {
                    enabled: true,
                    ..Default::default()
                },
            )),
        );
        assert_eq!(
            session.step(),
            Some(Step::Recovery),
            "polling cannot dismiss a failed restoration"
        );
        let revision = session.start(Operation::Restore).unwrap();
        assert!(session.finished(revision, Ok(G604Status::default())));
        assert!(!session.restore_required());
    }
}
