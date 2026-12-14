//! Macro workspace. The editor owns drafts; the agent owns capture and playback.
mod controller;
mod editor;
mod inspector;
mod library;
mod selection;
mod test_panel;
#[cfg(test)]
mod tests;
mod timeline;
mod wizard;
mod workspace;

use editor::{Editor, EventRow};
use gpui::{Context, Entity, FocusHandle, Subscription, Task};
use gpui_kit::component::input::InputState;
use openlogi_core::macros::{MacroDefinition, MacroImport, MacroStatus, g604::G604Status};
use std::{collections::BTreeSet, time::Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
enum InspectorTab {
    Macro,
    Action,
    Bindings,
}

#[derive(Clone, Copy)]
struct RecordingTarget {
    phase: usize,
    at: usize,
    replace: bool,
    key_only: bool,
}

/// Retained native editor, shared by the device detail workspace.
#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent editor disclosures, capture and save state are not mutually exclusive"
)]
pub struct MacroPanel {
    selected: Option<String>,
    editor: Editor,
    phase: usize,
    selection: BTreeSet<usize>,
    anchor: Option<usize>,
    rows: Vec<EventRow>,
    detailed: bool,
    expanded_phases: bool,
    tab: InspectorTab,
    drawer: bool,
    narrow: bool,
    focus: FocusHandle,
    library_focus: FocusHandle,
    name: Entity<InputState>,
    search: Entity<InputState>,
    hold: Entity<InputState>,
    wait: Entity<InputState>,
    uniform_wait: Entity<InputState>,
    interval: Entity<InputState>,
    repeats: Entity<InputState>,
    scan: Entity<InputState>,
    wheel: Entity<InputState>,
    emergency: Entity<InputState>,
    test: Entity<InputState>,
    inline_input: Entity<InputState>,
    inline_target: Option<(usize, usize, bool)>,
    invalid_fields: BTreeSet<&'static str>,
    advanced: bool,
    extended: bool,
    syncing: bool,
    status: MacroStatus,
    g604: G604Status,
    imports: Vec<MacroImport>,
    message: Option<String>,
    save_failed: bool,
    command_pending: bool,
    status_revision: u64,
    commands_in_flight: usize,
    draft_revision: u64,
    recording_revision: u64,
    selection_revision: std::sync::Arc<std::sync::atomic::AtomicU64>,
    recording: Option<RecordingTarget>,
    recording_finalized: bool,
    recording_uncertain: bool,
    test_open: bool,
    test_started: Option<Instant>,
    visible: bool,
    subscriptions: Vec<Subscription>,
    _poll: Task<()>,
}

fn events(def: &MacroDefinition, phase: usize) -> &Vec<openlogi_core::macros::MacroEvent> {
    match phase {
        0 => &def.start,
        1 => &def.cycle,
        _ => &def.finish,
    }
}

impl MacroPanel {
    pub(crate) fn has_unsaved_draft(&self) -> bool {
        self.visible && (self.dirty() || self.locked())
    }
    /// Visibility gates background polling. Application-profile changes do not reset the draft.
    pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            cx.notify();
        }
    }
}
