//! Draft commands and asynchronous IPC, kept out of render callbacks.
use super::{Editor, InspectorTab, MacroPanel, RecordingTarget, editor::RowKind, events};
use crate::{
    services::ipc::{MacroControl, MacroState},
    state::AppState,
};
use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    ParentElement as _, Styled as _, Task, Window,
};
use gpui_kit::component::{
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
};
use openlogi_core::{
    binding::ButtonId,
    macros::{
        MacroCommand, MacroDefinition, MacroEvent, MacroInput, MacroMode, MacroStatus,
        g604::G604Status,
    },
};
use std::{
    collections::BTreeSet,
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Navigation = Rc<dyn Fn(&mut Window, &mut App)>;

fn field(
    value: impl Into<gpui::SharedString>,
    window: &mut Window,
    cx: &mut Context<MacroPanel>,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(value))
}

impl MacroPanel {
    /// Construct input entities once; retain the last selected macro while navigating.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = AppState::try_read(cx)
            .and_then(|s| s.macro_config().library.first_key_value())
            .map(|(id, def)| (id.clone(), def.clone()));
        let (selected, definition) = initial.map_or_else(
            || (None, MacroDefinition::example()),
            |(id, def)| (Some(id), def),
        );
        let emergency = AppState::try_read(cx).map_or_else(
            || "ctrl+alt+f12".into(),
            |s| s.macro_config().emergency_stop.to_string(),
        );
        let poll = Self::poll_status(window, cx);
        let mut panel = Self {
            name: field(definition.name.clone(), window, cx),
            search: field("", window, cx),
            hold: field("50", window, cx),
            wait: field("50", window, cx),
            uniform_wait: field("50", window, cx),
            interval: field(definition.interval_ms.to_string(), window, cx),
            repeats: field(
                match definition.mode {
                    MacroMode::Repeat(n) => n.to_string(),
                    _ => "3".into(),
                },
                window,
                cx,
            ),
            scan: field("2", window, cx),
            wheel: field("0,120", window, cx),
            emergency: field(emergency, window, cx),
            test: field("", window, cx),
            inline_input: field("50", window, cx),
            inline_target: None,
            invalid_fields: BTreeSet::new(),
            selected,
            editor: Editor::new(definition),
            phase: 1,
            selection: BTreeSet::new(),
            anchor: None,
            rows: vec![],
            detailed: false,
            expanded_phases: false,
            tab: InspectorTab::Macro,
            drawer: false,
            narrow: false,
            focus: cx.focus_handle(),
            library_focus: cx.focus_handle(),
            advanced: false,
            extended: false,
            syncing: false,
            status: MacroStatus::default(),
            g604: G604Status::default(),
            imports: vec![],
            message: None,
            save_failed: false,
            command_pending: false,
            status_revision: 0,
            commands_in_flight: 0,
            draft_revision: 0,
            recording_revision: 0,
            selection_revision: std::sync::Arc::default(),
            recording: None,
            recording_finalized: false,
            recording_uncertain: false,
            test_open: false,
            test_started: None,
            visible: false,
            subscriptions: vec![],
            _poll: poll,
        };
        panel.refresh_rows();
        panel.subscribe_fields(window, cx);
        Self::restore_selection(window, cx);
        panel
    }

    fn poll_status(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |panel, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let pending = panel.update(cx, |p, cx| {
                    if !p.visible || p.command_pending {
                        return None;
                    }
                    if p.test_started.is_some() {
                        cx.notify();
                    }
                    let (reply, rx) = tokio::sync::oneshot::channel();
                    AppState::try_read(cx)
                        .is_some_and(|s| s.macro_request(MacroState { reply }))
                        .then_some((rx, p.status_revision))
                });
                let Ok(pending) = pending else {
                    break;
                };
                if let Some((rx, revision)) = pending
                    && let Ok(result) = rx.await
                    && panel
                        .update_in(cx, |p, window, cx| {
                            if revision != p.status_revision || p.command_pending {
                                return;
                            }
                            match result {
                                Ok((status, hardware)) => {
                                    if !status.recording
                                        && p.recording.is_some()
                                        && !p.recording_uncertain
                                    {
                                        if p.recording_finalized {
                                            if let Some(target) = p.recording.take() {
                                                p.accept_recording(
                                                    target,
                                                    status.recorded.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }
                                            p.recording_finalized = false;
                                        } else {
                                            // The agent finalizes and balances captured input only on StopRecording.
                                            p.command(MacroCommand::StopRecording, window, cx);
                                        }
                                    }
                                    p.status = status;
                                    p.g604 = hardware;
                                }
                                Err(e) => p.message = Some(e),
                            }
                            cx.notify();
                        })
                        .is_err()
                {
                    break;
                }
            }
        })
    }

    fn subscribe_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let inline_focus = self.inline_input.read(cx).focus_handle(cx);
        self.subscriptions
            .push(cx.on_blur(&inline_focus, window, |p, window, cx| {
                if p.commit_inline(cx) {
                    p.sync_action(window, cx);
                }
            }));
        self.subscriptions
            .push(cx.subscribe(&self.search, |_, _, _: &InputEvent, cx| cx.notify()));
        self.subscriptions
            .push(cx.subscribe(&self.name, |p, input, event, cx| {
                if !p.syncing && matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    p.editor.change(|def| def.name = value);
                    p.save_failed = false;
                    cx.notify();
                }
            }));
        self.subscriptions
            .push(cx.subscribe(&self.repeats, |p, input, event, cx| {
                if matches!(event, InputEvent::Change) && !p.syncing && !p.locked() {
                    if let Ok(n) = input.read(cx).value().parse::<u32>()
                        && matches!(p.editor.definition.mode, MacroMode::Repeat(_))
                    {
                        p.editor.change(|def| def.mode = MacroMode::Repeat(n));
                        p.invalid_fields.remove("repeats");
                    } else {
                        p.invalid_fields.insert("repeats");
                    }
                    cx.notify();
                }
            }));
        self.subscriptions
            .push(cx.subscribe(&self.interval, |p, input, event, cx| {
                if matches!(event, InputEvent::Change) && !p.syncing && !p.locked() {
                    if let Ok(ms) = milliseconds(&input, cx) {
                        p.editor.change(|def| def.interval_ms = ms);
                        p.invalid_fields.remove("interval");
                    } else {
                        p.invalid_fields.insert("interval");
                    }
                    cx.notify();
                }
            }));
        self.subscribe_action_timing(cx);
        self.subscribe_action_values(cx);
    }

    fn subscribe_action_timing(&mut self, cx: &mut Context<Self>) {
        for (hold, input) in [(true, self.hold.clone()), (false, self.wait.clone())] {
            self.subscriptions
                .push(cx.subscribe(&input, move |p, input, event, cx| {
                    if p.syncing
                        || p.locked()
                        || p.tab != InspectorTab::Action
                        || p.selection.len() != 1
                        || !matches!(event, InputEvent::Change)
                    {
                        return;
                    }
                    if let Some(row) = p.rows.iter().find(|r| p.selection.contains(&r.id)).cloned()
                    {
                        let result = milliseconds(&input, cx).and_then(|ms| {
                            if hold {
                                p.editor.set_hold(p.phase, &row, ms)
                            } else {
                                p.editor.set_wait(p.phase, &row, ms)
                            }
                        });
                        if result.is_ok() {
                            p.invalid_fields.remove(if hold { "hold" } else { "wait" });
                        } else {
                            p.invalid_fields.insert(if hold { "hold" } else { "wait" });
                        }
                        p.message = result.err();
                        p.refresh_rows();
                        cx.notify();
                    }
                }));
        }
    }

    fn subscribe_action_values(&mut self, cx: &mut Context<Self>) {
        for (key, input) in [(true, self.scan.clone()), (false, self.wheel.clone())] {
            self.subscriptions
                .push(cx.subscribe(&input, move |p, _, event, cx| {
                    if p.syncing
                        || p.locked()
                        || p.tab != InspectorTab::Action
                        || p.selection.len() != 1
                        || !matches!(event, InputEvent::Change)
                    {
                        return;
                    }
                    let applies = p
                        .rows
                        .iter()
                        .find(|r| p.selection.contains(&r.id))
                        .is_some_and(|row| {
                            if key {
                                p.advanced
                                    && matches!(
                                        row.kind,
                                        RowKind::Click {
                                            input: MacroInput::Key { .. },
                                            ..
                                        } | RowKind::Event(
                                            MacroEvent::Down(MacroInput::Key { .. })
                                                | MacroEvent::Up(MacroInput::Key { .. })
                                        )
                                    )
                            } else {
                                matches!(row.kind, RowKind::Event(MacroEvent::Wheel { .. }))
                            }
                        });
                    if applies {
                        let field = if key { "scan" } else { "wheel" };
                        if p.apply_action(cx) {
                            p.invalid_fields.remove(field);
                        } else {
                            p.invalid_fields.insert(field);
                        }
                    }
                }));
        }
    }

    pub(super) fn begin_command(&mut self) -> u64 {
        self.status_revision = self.status_revision.wrapping_add(1);
        self.commands_in_flight += 1;
        self.command_pending = true;
        self.status_revision
    }
    pub(super) fn finish_command(&mut self) {
        self.commands_in_flight = self.commands_in_flight.saturating_sub(1);
        self.command_pending = self.commands_in_flight != 0;
    }

    pub(super) fn dirty(&self) -> bool {
        self.selected.is_none()
            || self.editor.is_dirty()
            || self.inline_target.is_some()
            || !self.invalid_fields.is_empty()
    }
    pub(super) fn locked(&self) -> bool {
        self.recording.is_some() || self.command_pending || self.status.recording
    }
    pub(super) fn refresh_rows(&mut self) {
        self.rows = self.editor.rows(self.phase, self.detailed);
        self.selection
            .retain(|id| self.rows.iter().any(|row| row.id == *id));
    }
    pub(super) fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing = true;
        let def = &self.editor.definition;
        self.name
            .update(cx, |p, cx| p.set_value(def.name.clone(), window, cx));
        self.interval.update(cx, |p, cx| {
            p.set_value(def.interval_ms.to_string(), window, cx);
        });
        if let MacroMode::Repeat(n) = def.mode {
            self.repeats
                .update(cx, |p, cx| p.set_value(n.to_string(), window, cx));
        }
        self.syncing = false;
        self.sync_action(window, cx);
    }
    pub(super) fn load(
        &mut self,
        id: Option<String>,
        definition: MacroDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.draft_revision = self.draft_revision.wrapping_add(1);
        self.selected = id;
        self.remember_selection(cx);
        self.inline_target = None;
        self.invalid_fields.clear();
        self.editor = Editor::new(definition);
        self.phase = 1;
        self.selection.clear();
        self.anchor = None;
        self.refresh_rows();
        self.sync_fields(window, cx);
        self.message = None;
        self.save_failed = false;
        cx.notify();
    }
    pub(super) fn navigate(
        &mut self,
        id: Option<String>,
        def: MacroDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.entity();
        self.request_leave(window, cx, move |window, cx| {
            panel.update(cx, |p, cx| p.load(id.clone(), def.clone(), window, cx));
        });
    }
    /// The shell invokes this before leaving the macro editor.
    pub(crate) fn request_leave(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        next: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        if self.locked() {
            self.message = Some(tr!("macros_ui.finish_capture_first").into());
            cx.notify();
            return;
        }
        if !self.dirty() {
            // The caller may still be updating the shell or this panel.
            // Release both entity borrows before the destination updates them.
            window.defer(cx, next);
            return;
        }
        let next: Navigation = Rc::new(next);
        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let save_panel = panel.clone();
            let save_next = next.clone();
            let discard_next = next.clone();
            let discard_panel = panel.clone();
            let error = panel.read(cx).message.clone();
            dialog
                .title(tr!("macros_ui.unsaved_title"))
                .close_button(false)
                .overlay_closable(false)
                .keyboard(false)
                .child(tr!("macros_ui.unsaved_help"))
                .children(error)
                .footer(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("draft-cancel")
                                .label(tr!("common.cancel"))
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(
                            Button::new("draft-discard")
                                .label(tr!("macros_ui.discard"))
                                .on_click(move |_, w, cx| {
                                    discard_panel.update(cx, |p, cx| {
                                        let baseline = p.editor.baseline.clone();
                                        p.load(p.selected.clone(), baseline, w, cx);
                                    });
                                    w.close_dialog(cx);
                                    discard_next(w, cx);
                                }),
                        )
                        .child(
                            gpui::div()
                                .debug_selector(|| "macro-draft-save".into())
                                .child(
                                    Button::new("draft-save")
                                        .primary()
                                        .label(tr!("common.save"))
                                        .on_click(move |_, w, cx| {
                                            if save_panel.update(cx, super::MacroPanel::save) {
                                                w.close_dialog(cx);
                                                save_next(w, cx);
                                            }
                                        }),
                                ),
                        ),
                )
        });
    }
    pub(super) fn program(&self, cx: &App) -> Result<MacroDefinition, String> {
        if !self.invalid_fields.is_empty() {
            return Err(tr!("macros_ui.invalid_fields").into());
        }
        let mut def = self.editor.definition.clone();
        def.name = self.name.read(cx).value().to_string();
        if matches!(def.mode, MacroMode::Repeat(_)) {
            def.mode = MacroMode::Repeat(
                self.repeats
                    .read(cx)
                    .value()
                    .parse()
                    .map_err(|_| tr!("macros.invalid_count").to_string())?,
            );
        }
        if matches!(
            def.mode,
            MacroMode::WhileHeld | MacroMode::Toggle | MacroMode::Sequence
        ) {
            def.interval_ms = milliseconds(&self.interval, cx)?;
        }
        def.validate().map_err(|e| e.to_string())?;
        Ok(def)
    }
    pub(super) fn id(&self) -> String {
        self.selected.clone().unwrap_or_else(|| {
            format!(
                "macro-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            )
        })
    }
    pub(super) fn save(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.commit_inline(cx) {
            return false;
        }
        let result = self.program(cx).and_then(|def| {
            let id = self.id();
            AppState::update(cx, |s, _| s.commit_macro(id.clone(), def.clone()))?;
            self.editor.change(|draft| *draft = def);
            self.editor.mark_saved();
            self.selected = Some(id);
            self.remember_selection(cx);
            Ok(())
        });
        self.save_failed = result.is_err();
        self.message = result.err();
        cx.notify();
        !self.save_failed
    }
    pub(super) fn bind(&mut self, button: ButtonId, cx: &mut Context<Self>) {
        if !self.commit_inline(cx) {
            return;
        }
        let result = self.program(cx).and_then(|def| {
            let id = self.id();
            AppState::update(cx, |s, cx| {
                s.commit_macro_binding(id.clone(), def.clone(), button)
                    .map(|events| events.emit(cx))
            })?;
            self.editor.change(|draft| *draft = def);
            self.editor.mark_saved();
            self.selected = Some(id);
            self.remember_selection(cx);
            Ok(())
        });
        self.save_failed = result.is_err();
        self.message = Some(result.map_or_else(
            |e| e,
            |()| tr!("macros.bound", button = button.label()).into(),
        ));
        cx.notify();
    }
    pub(super) fn insert(&mut self, values: Vec<MacroEvent>, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let at = self.insertion_point();
        self.editor.insert(self.phase, at, values);
        self.refresh_rows();
        cx.notify();
    }
    pub(super) fn insertion_point(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| self.selection.contains(&r.id))
            .map(|r| r.range.end)
            .max()
            .unwrap_or_else(|| events(&self.editor.definition, self.phase).len())
    }
    pub(super) fn command(
        &mut self,
        command: MacroCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stopping = matches!(command, MacroCommand::StopRecording);
        if stopping && (self.command_pending || self.recording_finalized) {
            return;
        }
        let starting = matches!(command, MacroCommand::Record);
        let target = stopping.then_some(self.recording).flatten();
        let (reply, rx) = tokio::sync::oneshot::channel();
        if !AppState::try_read(cx).is_some_and(|s| {
            s.macro_request(MacroControl {
                command: Box::new(command),
                reply,
            })
        }) {
            self.message = Some(tr!("macros.agent_unavailable").into());
            if starting {
                self.recording = None;
            }
            cx.notify();
            return;
        }
        let revision = self.begin_command();
        let capture_revision = (self.draft_revision, self.recording_revision);
        cx.spawn_in(window, async move |panel, cx| {
            let result = rx.await.unwrap_or_else(|e| Err(e.to_string()));
            let mut recorded = None;
            if result.is_ok() && stopping {
                let (reply, rx) = tokio::sync::oneshot::channel();
                let sent = panel
                    .update(cx, |_, cx| {
                        AppState::try_read(cx)
                            .is_some_and(|s| s.macro_request(MacroState { reply }))
                    })
                    .unwrap_or(false);
                if sent {
                    recorded = Some(rx.await.unwrap_or_else(|e| Err(e.to_string())));
                }
            }
            let _ = panel.update_in(cx, |p, window, cx| {
                p.finish_command();
                let current_capture = capture_revision == (p.draft_revision, p.recording_revision)
                    && p.recording.is_some();
                if revision != p.status_revision && !(current_capture && (starting || stopping)) {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(reply) => {
                        if !reply.imports.is_empty() {
                            p.imports = reply.imports;
                        }
                        p.message = None;
                        if starting {
                            p.status.recording = true;
                        }
                        if let Some(target) = target {
                            p.recording_finalized = true;
                            match recorded {
                                Some(Ok((status, _))) => {
                                    p.recording = None;
                                    p.recording_finalized = false;
                                    p.status = status.clone();
                                    p.accept_recording(target, status.recorded, window, cx);
                                }
                                Some(Err(e)) => p.message = Some(e),
                                None => p.message = Some(tr!("macros.agent_unavailable").into()),
                            }
                        }
                    }
                    Err(e) => {
                        p.message = Some(e);
                        if stopping {
                            // Retrying an unconfirmed stop can erase the agent's completed recording.
                            p.recording_uncertain = true;
                        }
                        if starting {
                            p.recording = None;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn start_recording(
        &mut self,
        replace: bool,
        key_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked() || !self.commit_inline(cx) {
            return;
        }
        self.recording_revision = self.recording_revision.wrapping_add(1);
        self.recording_uncertain = false;
        self.recording_finalized = false;
        self.recording = Some(RecordingTarget {
            phase: self.phase,
            at: self.insertion_point(),
            replace,
            key_only,
        });
        self.command(MacroCommand::Record, window, cx);
    }
    pub(super) fn review_recording(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.recording else {
            return;
        };
        let captured = self.status.recorded.clone();
        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let panel = panel.clone();
            let captured = captured.clone();
            dialog
                .title(tr!("macros_ui.recording_review"))
                .child(
                    gpui_kit::component::v_flex()
                        .id("recovered-events")
                        .max_h(gpui::rems(20.))
                        .overflow_y_scrollbar()
                        .child(tr!("macros_ui.recording_uncertain"))
                        .children(captured.iter().map(|event| {
                            gpui::div()
                                .text_sm()
                                .child(super::timeline::event_label(event))
                        })),
                )
                .on_ok(move |_, window, cx| {
                    panel.update(cx, |p, cx| {
                        p.recording = None;
                        p.recording_uncertain = false;
                        p.recording_finalized = false;
                        p.accept_recording(target, captured.clone(), window, cx);
                        cx.notify();
                    });
                    true
                })
        });
    }
    pub(super) fn accept_recording(
        &mut self,
        target: RecordingTarget,
        mut captured: Vec<MacroEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target.key_only {
            let keys = captured
                .iter()
                .filter_map(|e| {
                    if let MacroEvent::Down(input @ MacroInput::Key { .. }) = e {
                        Some(*input)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            if keys.len() != 1 {
                self.message = Some(tr!("macros_ui.capture_one_key").into());
                return;
            }
            captured = vec![
                MacroEvent::Down(keys[0]),
                MacroEvent::Delay(50),
                MacroEvent::Up(keys[0]),
            ];
        }
        if target.replace {
            self.editor.change(|def| match target.phase {
                0 => def.start = captured,
                1 => def.cycle = captured,
                _ => def.finish = captured,
            });
        } else {
            self.editor.insert(target.phase, target.at, captured);
        }
        self.phase = target.phase;
        self.refresh_rows();
        self.sync_action(window, cx);
    }
    pub(super) fn test_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.commit_inline(cx) {
            return;
        }
        match self.program(cx) {
            Ok(definition) => {
                self.test_open = true;
                self.test_started = Some(std::time::Instant::now());
                self.command(
                    MacroCommand::Play {
                        definition,
                        delay_ms: 1500,
                    },
                    window,
                    cx,
                );
                self.test.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
            }
            Err(e) => {
                self.message = Some(e);
                cx.notify();
            }
        }
    }
    pub(super) fn sync_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self
            .rows
            .iter()
            .find(|r| self.selection.contains(&r.id))
            .cloned()
        else {
            return;
        };
        let (input, hold, wait, wheel) = match row.kind {
            RowKind::Click {
                input,
                hold_ms,
                wait_ms,
            } => (Some(input), Some(hold_ms), wait_ms, None),
            RowKind::Event(MacroEvent::Down(i) | MacroEvent::Up(i)) => (Some(i), None, None, None),
            RowKind::Event(MacroEvent::Delay(ms)) => (None, None, Some(ms), None),
            RowKind::Event(MacroEvent::Wheel { x, y }) => {
                (None, None, None, Some(format!("{x},{y}")))
            }
        };
        self.invalid_fields.remove("hold");
        self.invalid_fields.remove("wait");
        self.invalid_fields.remove("scan");
        self.invalid_fields.remove("wheel");
        self.syncing = true;
        if let Some(MacroInput::Key {
            scan_code,
            extended,
        }) = input
        {
            self.extended = extended;
            self.scan
                .update(cx, |p, cx| p.set_value(scan_code.to_string(), window, cx));
        }
        if let Some(ms) = hold {
            self.hold
                .update(cx, |p, cx| p.set_value(ms.to_string(), window, cx));
        }
        self.wait.update(cx, |p, cx| {
            p.set_value(wait.unwrap_or(0).to_string(), window, cx);
        });
        if let Some(wheel) = wheel {
            self.wheel
                .update(cx, |p, cx| p.set_value(wheel, window, cx));
        }
        self.syncing = false;
    }
    pub(super) fn history(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        if redo {
            self.editor.redo();
        } else {
            self.editor.undo();
        }
        self.invalid_fields.clear();
        self.inline_target = None;
        self.refresh_rows();
        self.sync_fields(window, cx);
        self.save_failed = false;
        cx.notify();
    }
}

pub(super) fn milliseconds(field: &Entity<InputState>, cx: &App) -> Result<u64, String> {
    let ms = field
        .read(cx)
        .value()
        .parse::<u64>()
        .map_err(|_| tr!("macros.invalid_delay").to_string())?;
    if ms > openlogi_core::macros::MAX_DELAY_MS {
        return Err(tr!("macros.invalid_delay").into());
    }
    Ok(ms)
}
