//! Compact and raw projections share the same ordered event model.
use super::{InspectorTab, MacroPanel, editor::RowKind};
use crate::ui::{
    components::control_button,
    theme::{self, PressableStyle as _, Typography as _},
};
use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
    uniform_list,
};
use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::{Disableable as _, button::ButtonVariants as _, h_flex, v_flex};
use openlogi_core::macros::{MacroEvent, MacroInput};

#[expect(
    clippy::too_many_lines,
    reason = "Scan code names are a single lookup table"
)]
pub(super) fn input_label(input: MacroInput) -> String {
    match input {
        MacroInput::Key {
            scan_code,
            extended,
        } => {
            let key = if extended {
                match scan_code {
                    28 => "Enter",
                    29 => "Ctrl",
                    53 => "/",
                    56 => "Alt",
                    71 => "Home",
                    72 => "↑",
                    73 => "Page Up",
                    75 => "←",
                    77 => "→",
                    79 => "End",
                    80 => "↓",
                    81 => "Page Down",
                    82 => "Insert",
                    83 => "Delete",
                    91 => "Win",
                    _ => "",
                }
            } else {
                match scan_code {
                    1 => "Esc",
                    2 => "1",
                    3 => "2",
                    4 => "3",
                    5 => "4",
                    6 => "5",
                    7 => "6",
                    8 => "7",
                    9 => "8",
                    10 => "9",
                    11 => "0",
                    12 => "-",
                    13 => "=",
                    14 => "Backspace",
                    15 => "Tab",
                    16 => "Q",
                    17 => "W",
                    18 => "E",
                    19 => "R",
                    20 => "T",
                    21 => "Y",
                    22 => "U",
                    23 => "I",
                    24 => "O",
                    25 => "P",
                    26 => "[",
                    27 => "]",
                    28 => "Enter",
                    29 => "Ctrl",
                    30 => "A",
                    31 => "S",
                    32 => "D",
                    33 => "F",
                    34 => "G",
                    35 => "H",
                    36 => "J",
                    37 => "K",
                    38 => "L",
                    39 => ";",
                    40 => "'",
                    41 => "`",
                    42 | 54 => "Shift",
                    43 => "\\",
                    44 => "Z",
                    45 => "X",
                    46 => "C",
                    47 => "V",
                    48 => "B",
                    49 => "N",
                    50 => "M",
                    51 => ",",
                    52 => ".",
                    53 => "/",
                    56 => "Alt",
                    57 => "Space",
                    59 => "F1",
                    60 => "F2",
                    61 => "F3",
                    62 => "F4",
                    63 => "F5",
                    64 => "F6",
                    65 => "F7",
                    66 => "F8",
                    67 => "F9",
                    68 => "F10",
                    87 => "F11",
                    88 => "F12",
                    _ => "",
                }
            };
            tr!(
                "macros_ui.key_label",
                key = if key.is_empty() {
                    format!("0x{scan_code:02X}")
                } else {
                    key.into()
                }
            )
            .into()
        }
        MacroInput::Left => tr!("macros.left").into(),
        MacroInput::Right => tr!("macros.right").into(),
        MacroInput::Middle => tr!("macros.middle").into(),
        MacroInput::Back => tr!("macros.back").into(),
        MacroInput::Forward => tr!("macros.forward").into(),
    }
}
pub(super) fn event_label(event: &MacroEvent) -> String {
    match event {
        MacroEvent::Down(input) => tr!("macros.down", input = input_label(*input)).into(),
        MacroEvent::Up(input) => tr!("macros.up", input = input_label(*input)).into(),
        MacroEvent::Delay(ms) => tr!("macros.delay_value", ms = ms).into(),
        MacroEvent::Wheel { x, y } => tr!("macros.wheel_value", x = x, y = y).into(),
    }
}
#[derive(Clone)]
struct DragRows {
    ids: Vec<usize>,
    label: String,
}
impl Render for DragRows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .bg(theme::palette(cx).panel)
            .border_1()
            .border_color(theme::palette(cx).border)
            .child(self.label.clone())
    }
}

impl MacroPanel {
    pub(super) fn render_timeline(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = theme::palette(cx);
        let row_count = self.rows.len();
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(div().flex_1().child(tr!("macros_ui.action_column")))
                    .child(div().w(gpui::rems(5.5)).child(tr!("macros_ui.hold_column")))
                    .child(div().w(gpui::rems(6.5)).child(tr!("macros_ui.wait_column"))),
            )
            .child(
                uniform_list(
                    "macro-event-list",
                    row_count,
                    cx.processor(|p, range: std::ops::Range<usize>, _, cx| {
                        range.map(|ix| p.timeline_row(ix, cx)).collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0()
                .w_full(),
            )
            .when(row_count == 0, |list| {
                list.child(
                    div()
                        .p_4()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child(tr!("macros_ui.empty_actions")),
                )
            })
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .border_t_1()
                    .border_color(pal.border)
                    .children(
                        [
                            (0, tr!("macros.delete")),
                            (1, tr!("common.copy")),
                            (2, tr!("common.up")),
                            (3, tr!("common.down")),
                        ]
                        .into_iter()
                        .map(|(command, title)| {
                            control_button(("timeline-edit", command))
                                .ghost()
                                .label(title)
                                .disabled(self.selection.is_empty() || self.locked())
                                .on_click(
                                    cx.listener(move |p, _, _, cx| p.edit_selection(command, cx)),
                                )
                        }),
                    )
                    .child(div().flex_1())
                    .child(div().text_caption().text_color(pal.text_muted).child(tr!(
                        "macros_ui.row_count",
                        rows = row_count,
                        events = super::events(&self.editor.definition, self.phase).len()
                    ))),
            )
    }
    fn timeline_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let row = self.rows[ix].clone();
        let id = row.id;
        let pal = theme::palette(cx);
        let selected = self.selection.contains(&id);
        let (label, hold, wait) = match &row.kind {
            RowKind::Click {
                input,
                hold_ms,
                wait_ms,
            } => (input_label(*input), Some(*hold_ms), *wait_ms),
            RowKind::Event(event) => (event_label(event), None, None),
        };
        let drag = DragRows {
            ids: if selected {
                self.selection.iter().copied().collect()
            } else {
                vec![id]
            },
            label: label.clone(),
        };
        div()
            .h(gpui::rems(2.75))
            .w_full()
            .child(
                BaseButton::new(("macro-event", id))
                    .w_full()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_start()
                    .gap_2()
                    .px_3()
                    .border_l_2()
                    .border_color(if selected { theme::accent() } else { pal.page })
                    .when(selected, |r| r.bg(theme::accent_tint()))
                    .pressable_fill(selected, pal)
                    .accessibility_label(label.clone())
                    .child(
                        div()
                            .w(gpui::rems(1.5))
                            .text_caption()
                            .text_color(pal.text_muted)
                            .child((ix + 1).to_string()),
                    )
                    .child(div().flex_1().min_w_0().truncate().text_body().child(label))
                    .child(self.timing_cell(id, true, hold, cx))
                    .child(self.timing_cell(id, false, wait, cx))
                    .on_click(cx.listener(move |p, event: &gpui::ClickEvent, w, cx| {
                        let mods = event.modifiers();
                        p.select_row(id, mods.control || mods.platform, mods.shift, w, cx);
                        w.focus(&p.focus, cx);
                    }))
                    .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .on_drop(cx.listener(move |p, drag: &DragRows, _, cx| {
                        if p.locked() {
                            return;
                        }
                        let ranges = p
                            .rows
                            .iter()
                            .filter(|r| drag.ids.contains(&r.id))
                            .map(|r| r.range.clone())
                            .collect::<Vec<_>>();
                        p.editor.move_ranges(p.phase, &ranges, row.range.start);
                        p.refresh_rows();
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
    fn timing_cell(
        &self,
        id: usize,
        hold: bool,
        ms: Option<u64>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let pal = theme::palette(cx);
        if self.inline_target == Some((self.phase, id, hold)) {
            return div()
                .w(gpui::rems(if hold { 5.5 } else { 6.5 }))
                .child(crate::ui::components::control_input(&self.inline_input))
                .into_any_element();
        }
        BaseButton::new((if hold { "hold-cell" } else { "wait-cell" }, id))
            .w(gpui::rems(if hold { 5.5 } else { 6.5 }))
            .h_full()
            .flex()
            .items_center()
            .justify_start()
            .text_caption()
            .text_color(pal.text_muted)
            .child(ms.map_or_else(|| "—".into(), |ms| format!("{ms} ms")))
            .on_click(cx.listener(move |p, event: &gpui::ClickEvent, window, cx| {
                p.select_row(id, false, false, window, cx);
                if event.click_count() >= 2
                    && (ms.is_some()
                        || matches!(
                            p.rows.iter().find(|r| r.id == id).map(|r| &r.kind),
                            Some(RowKind::Click { .. })
                        ))
                {
                    p.begin_inline(id, hold, ms.unwrap_or(0), window, cx);
                }
                cx.stop_propagation();
            }))
            .into_any_element()
    }

    pub(super) fn begin_inline(
        &mut self,
        id: usize,
        hold: bool,
        ms: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked() {
            return;
        }
        self.inline_target = Some((self.phase, id, hold));
        self.inline_input.update(cx, |input, cx| {
            input.set_value(ms.to_string(), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn commit_inline(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((phase, id, hold)) = self.inline_target else {
            return true;
        };
        let Some(row) = self
            .editor
            .rows(phase, self.detailed)
            .into_iter()
            .find(|r| r.id == id)
        else {
            self.inline_target = None;
            return true;
        };
        let result = super::controller::milliseconds(&self.inline_input, cx).and_then(|ms| {
            if hold {
                self.editor.set_hold(phase, &row, ms)
            } else {
                self.editor.set_wait(phase, &row, ms)
            }
        });
        let ok = result.is_ok();
        self.message = result.err();
        if ok {
            self.inline_target = None;
            self.refresh_rows();
        }
        cx.notify();
        ok
    }
    pub(super) fn select_row(
        &mut self,
        id: usize,
        toggle: bool,
        range: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range && let Some(anchor) = self.anchor {
            let a = self.rows.iter().position(|r| r.id == anchor).unwrap_or(0);
            let b = self.rows.iter().position(|r| r.id == id).unwrap_or(0);
            self.selection = self.rows[a.min(b)..=a.max(b)]
                .iter()
                .map(|r| r.id)
                .collect();
        } else if toggle {
            if !self.selection.remove(&id) {
                self.selection.insert(id);
            }
            self.anchor = Some(id);
        } else {
            self.selection.clear();
            self.selection.insert(id);
            self.anchor = Some(id);
        }
        self.tab = InspectorTab::Action;
        self.drawer = self.narrow;
        self.sync_action(window, cx);
        cx.notify();
    }
    pub(super) fn edit_selection(&mut self, command: usize, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let ranges = self
            .rows
            .iter()
            .filter(|r| self.selection.contains(&r.id))
            .map(|r| r.range.clone())
            .collect::<Vec<_>>();
        if ranges.is_empty() {
            return;
        }
        match command {
            0 => {
                self.editor.delete_ranges(self.phase, &ranges);
            }
            1 => {
                self.editor
                    .copy_ranges(self.phase, &ranges, self.insertion_point());
            }
            2 => {
                let first = self
                    .rows
                    .iter()
                    .position(|r| self.selection.contains(&r.id))
                    .unwrap_or(0);
                if first > 0 {
                    self.editor
                        .move_ranges(self.phase, &ranges, self.rows[first - 1].range.start);
                }
            }
            3 => {
                let last = self
                    .rows
                    .iter()
                    .rposition(|r| self.selection.contains(&r.id))
                    .unwrap_or(0);
                if last + 1 < self.rows.len() {
                    self.editor
                        .move_ranges(self.phase, &ranges, self.rows[last + 1].range.end);
                }
            }
            _ => {}
        }
        self.refresh_rows();
        cx.notify();
    }
}
