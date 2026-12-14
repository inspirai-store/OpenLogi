//! Contextual macro, action and application binding properties.
use super::{
    InspectorTab, MacroPanel, controller::milliseconds, editor::RowKind, timeline::input_label,
};
use crate::{
    state::AppState,
    ui::{
        components::{control_button, control_input},
        theme::{self, Typography as _},
    },
};
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _,
};
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    v_flex,
};
use openlogi_core::{
    binding::{Action, ButtonId},
    macros::{MacroEvent, MacroInput, MacroMode, g604::BUTTONS},
};

fn label(text: gpui::SharedString, cx: &gpui::App) -> impl IntoElement + use<> {
    div()
        .text_caption()
        .text_color(theme::palette(cx).text_muted)
        .child(text)
}

impl MacroPanel {
    pub(super) fn render_inspector(&self, cx: &mut Context<Self>) -> gpui::Div {
        let pal = theme::palette(cx);
        v_flex()
            .debug_selector(|| "macro-inspector-panel".into())
            .w(gpui::rems(16.))
            .max_w_full()
            .min_h_0()
            .bg(pal.panel)
            .border_l_1()
            .border_color(pal.border)
            .child(
                h_flex().px_2().py_2().gap_1().children(
                    [
                        (InspectorTab::Macro, tr!("macros_ui.macro_tab")),
                        (InspectorTab::Action, tr!("macros_ui.action_tab")),
                        (InspectorTab::Bindings, tr!("macros_ui.binding_tab")),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (tab, title))| {
                        control_button(("macro-inspector-tab", ix))
                            .ghost()
                            .small()
                            .label(title)
                            .selected(self.tab == tab)
                            .on_click(cx.listener(move |p, _, _, cx| {
                                p.tab = tab;
                                cx.notify();
                            }))
                    }),
                ),
            )
            .child(
                v_flex()
                    .id("macro-inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p_3()
                    .gap_3()
                    .child(match self.tab {
                        InspectorTab::Macro => self.macro_properties(cx),
                        InspectorTab::Action => self.action_properties(cx),
                        InspectorTab::Bindings => self.binding_properties(cx),
                    }),
            )
    }
    #[expect(
        clippy::too_many_lines,
        reason = "Mode-dependent fields form a single contextual settings layout"
    )]
    fn macro_properties(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mode = self.editor.definition.mode;
        let panel = cx.entity();
        let help = match mode {
            MacroMode::Once => tr!("macros_ui.once_help"),
            MacroMode::Repeat(_) => tr!("macros_ui.repeat_help"),
            MacroMode::WhileHeld => tr!("macros_ui.held_help"),
            MacroMode::Toggle => tr!("macros_ui.toggle_help"),
            MacroMode::Sequence => tr!("macros_ui.sequence_help"),
        };
        v_flex()
            .gap_3()
            .child(label(tr!("macros.name"), cx))
            .child(control_input(&self.name))
            .child(label(tr!("macros_ui.execution_mode"), cx))
            .child(
                control_button("mode-picker")
                    .label(super::library::mode_label(mode))
                    .icon(gpui_kit::component::IconName::ChevronDown)
                    .disabled(self.locked())
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu;
                        for (ix, mode) in [
                            MacroMode::Once,
                            MacroMode::Repeat(3),
                            MacroMode::WhileHeld,
                            MacroMode::Toggle,
                            MacroMode::Sequence,
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let panel = panel.clone();
                            menu = menu.item(
                                PopupMenuItem::new(super::library::mode_label(mode)).on_click(
                                    move |_, window, cx| {
                                        panel.update(cx, |p, cx| {
                                            p.editor.change(|def| def.mode = mode);
                                            p.invalid_fields.remove("repeats");
                                            p.invalid_fields.remove("interval");
                                            p.sync_fields(window, cx);
                                            if ix == 4 {
                                                p.expanded_phases = true;
                                            }
                                            p.refresh_rows();
                                            cx.notify();
                                        });
                                    },
                                ),
                            );
                        }
                        menu
                    }),
            )
            .child(
                div()
                    .text_caption()
                    .text_color(theme::palette(cx).text_muted)
                    .child(help),
            )
            .when(matches!(mode, MacroMode::Repeat(_)), |form| {
                form.child(label(tr!("macros.repeat_count"), cx))
                    .child(control_input(&self.repeats))
            })
            .when(
                matches!(
                    mode,
                    MacroMode::WhileHeld | MacroMode::Toggle | MacroMode::Sequence
                ),
                |form| {
                    form.child(label(tr!("macros_ui.loop_interval"), cx))
                        .child(control_input(&self.interval))
                },
            )
            .child(
                control_button("apply-macro-settings")
                    .label(tr!("macros_ui.apply_settings"))
                    .disabled(self.locked())
                    .on_click(cx.listener(|p, _, _, cx| {
                        match p.program(cx) {
                            Ok(def) => {
                                p.editor.change(|draft| *draft = def);
                                p.message = None;
                            }
                            Err(e) => p.message = Some(e),
                        }
                        cx.notify();
                    })),
            )
            .child(
                control_button("show-stages")
                    .ghost()
                    .label(tr!("macros_ui.show_stages"))
                    .disabled(self.locked())
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.expanded_phases = !p.expanded_phases;
                        cx.notify();
                    })),
            )
            .child(label(tr!("macros_ui.uniform_wait"), cx))
            .child(control_input(&self.uniform_wait))
            .child(
                control_button("uniform-wait")
                    .label(tr!("macros_ui.apply_uniform_wait"))
                    .disabled(self.locked())
                    .on_click(cx.listener(|p, _, _, cx| {
                        match milliseconds(&p.uniform_wait, cx) {
                            Ok(ms) => {
                                p.message = p.editor.set_uniform_wait(ms).err();
                                p.refresh_rows();
                            }
                            Err(e) => p.message = Some(e),
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
    #[expect(
        clippy::too_many_lines,
        reason = "Only the applicable fields of one action are rendered together"
    )]
    fn action_properties(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(row) = self.rows.iter().find(|r| self.selection.contains(&r.id)) else {
            return div()
                .text_caption()
                .text_color(theme::palette(cx).text_muted)
                .child(tr!("macros.select_event"))
                .into_any_element();
        };
        if self.selection.len() > 1 {
            return div()
                .text_body()
                .child(tr!(
                    "macros_ui.selection_count",
                    count = self.selection.len()
                ))
                .into_any_element();
        }
        let (title, key, hold, wait, wheel) = match row.kind.clone() {
            RowKind::Click { input, .. } => (input_label(input), Some(input), true, true, false),
            RowKind::Event(event @ (MacroEvent::Down(input) | MacroEvent::Up(input))) => (
                super::timeline::event_label(&event),
                Some(input),
                false,
                false,
                false,
            ),
            RowKind::Event(MacroEvent::Delay(_)) => (
                tr!("macros_ui.wait_column").into(),
                None,
                false,
                true,
                false,
            ),
            RowKind::Event(MacroEvent::Wheel { .. }) => {
                (tr!("macros.add_wheel").into(), None, false, false, true)
            }
        };
        v_flex()
            .gap_3()
            .child(div().text_subheading().child(title))
            .when(hold, |form| {
                form.child(label(tr!("macros_ui.hold_ms"), cx))
                    .child(control_input(&self.hold))
            })
            .when(wait, |form| {
                form.child(label(tr!("macros_ui.wait_ms"), cx))
                    .child(control_input(&self.wait))
                    .child(
                        control_button("clear-event-wait")
                            .ghost()
                            .label(tr!("common.clear"))
                            .disabled(self.locked())
                            .on_click(cx.listener(|p, _, w, cx| {
                                if let Some(row) =
                                    p.rows.iter().find(|r| p.selection.contains(&r.id)).cloned()
                                {
                                    p.message = p.editor.clear_wait(p.phase, &row).err();
                                    p.refresh_rows();
                                    p.sync_action(w, cx);
                                    cx.notify();
                                }
                            })),
                    )
            })
            .when(wheel, |form| {
                form.child(label(tr!("macros.wheel"), cx))
                    .child(control_input(&self.wheel))
            })
            .when(key.is_some(), |form| {
                form.child(
                    control_button("advanced-toggle")
                        .ghost()
                        .label(tr!("macros_ui.advanced"))
                        .on_click(cx.listener(|p, _, _, cx| {
                            p.advanced = !p.advanced;
                            cx.notify();
                        })),
                )
            })
            .when(
                self.advanced && matches!(key, Some(MacroInput::Key { .. })),
                |form| {
                    form.child(label(tr!("macros.scan_code"), cx))
                        .child(control_input(&self.scan))
                        .child(
                            control_button("extended-key")
                                .label("E0")
                                .selected(self.extended)
                                .disabled(self.locked())
                                .on_click(cx.listener(|p, _, _, cx| {
                                    p.extended = !p.extended;
                                    p.apply_action(cx);
                                    cx.notify();
                                })),
                        )
                },
            )
            .child(
                control_button("apply-action")
                    .label(tr!("macros_ui.apply_action"))
                    .disabled(self.locked())
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.apply_action(cx);
                    })),
            )
            .into_any_element()
    }
    pub(super) fn apply_action(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(row) = self
            .rows
            .iter()
            .find(|r| self.selection.contains(&r.id))
            .cloned()
        else {
            return true;
        };
        let result = (|| {
            match row.kind.clone() {
                RowKind::Click { input, wait_ms, .. } => {
                    let input = self.edited_key(input, cx)?;
                    let hold = milliseconds(&self.hold, cx)?;
                    let wait = milliseconds(&self.wait, cx)?;
                    let original =
                        &super::events(&self.editor.definition, self.phase)[row.range.clone()];
                    let has_hold = matches!(original.get(1), Some(MacroEvent::Delay(_)));
                    let mut values = vec![MacroEvent::Down(input)];
                    if has_hold || hold > 0 {
                        values.push(MacroEvent::Delay(hold));
                    }
                    values.push(MacroEvent::Up(input));
                    if wait_ms.is_some() || wait > 0 {
                        values.push(MacroEvent::Delay(wait));
                    }
                    self.editor.replace_range(self.phase, row.range, values);
                }
                RowKind::Event(event) => {
                    let event = match event {
                        MacroEvent::Down(i) => MacroEvent::Down(self.edited_key(i, cx)?),
                        MacroEvent::Up(i) => MacroEvent::Up(self.edited_key(i, cx)?),
                        MacroEvent::Delay(_) => MacroEvent::Delay(milliseconds(&self.wait, cx)?),
                        MacroEvent::Wheel { .. } => {
                            let value = self.wheel.read(cx).value();
                            let (x, y) = value
                                .split_once(',')
                                .ok_or_else(|| tr!("macros.invalid_wheel").to_string())?;
                            MacroEvent::Wheel {
                                x: x.trim()
                                    .parse()
                                    .map_err(|_| tr!("macros.invalid_wheel").to_string())?,
                                y: y.trim()
                                    .parse()
                                    .map_err(|_| tr!("macros.invalid_wheel").to_string())?,
                            }
                        }
                    };
                    self.editor
                        .replace_range(self.phase, row.range, vec![event]);
                }
            }
            Ok::<_, String>(())
        })();
        let ok = result.is_ok();
        self.message = result.err();
        self.refresh_rows();
        cx.notify();
        ok
    }
    fn edited_key(&self, original: MacroInput, cx: &gpui::App) -> Result<MacroInput, String> {
        if !self.advanced || !matches!(original, MacroInput::Key { .. }) {
            return Ok(original);
        }
        let scan_code = self
            .scan
            .read(cx)
            .value()
            .parse()
            .map_err(|_| tr!("macros.invalid_key").to_string())?;
        if !(1..=255).contains(&scan_code) {
            return Err(tr!("macros.invalid_key").into());
        }
        Ok(MacroInput::Key {
            scan_code,
            extended: self.extended,
        })
    }
    fn binding_properties(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let pal = theme::palette(cx);
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(tr!("macros.bindings")),
            )
            .children(
                BUTTONS
                    .into_iter()
                    .map(|button| self.binding_row(button, cx)),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(pal.border)
                    .pt_3()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(self.trigger_status()),
            )
            .child(
                control_button("binding-setup")
                    .label(tr!("macros_ui.setup_side_keys"))
                    .on_click(|_, w, cx| super::wizard::open(w, cx)),
            )
            .into_any_element()
    }
    fn binding_row(&self, button: ButtonId, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let action = AppState::try_read(cx)
            .and_then(|s| s.current_button_action(button))
            .cloned();
        let current = match &action {
            Some(Action::RunMacro(id)) => AppState::try_read(cx)
                .and_then(|s| s.macro_config().library.get(id))
                .map_or_else(|| id.clone(), |d| d.name.clone()),
            Some(Action::None) | None => tr!("macros_ui.unassigned").into(),
            Some(_) => tr!("macros_ui.other_action").into(),
        };
        let assigned =
            matches!(&action, Some(Action::RunMacro(id)) if Some(id) == self.selected.as_ref());
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_subheading().child(button.label()))
                    .child(div().flex_1().truncate().text_caption().child(current)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        control_button(gpui::SharedString::from(format!("bind-{button:?}")))
                            .small()
                            .label(if self.dirty() {
                                tr!("macros_ui.save_bind")
                            } else if assigned {
                                tr!("macros_ui.bound")
                            } else {
                                tr!("macros_ui.assign")
                            })
                            .disabled(self.locked() || (assigned && !self.dirty()))
                            .on_click(cx.listener(move |p, _, _, cx| p.bind(button, cx))),
                    )
                    .when(
                        action.is_some() && !matches!(action, Some(Action::None)),
                        |row| {
                            row.child(
                                control_button(gpui::SharedString::from(format!(
                                    "unbind-{button:?}"
                                )))
                                .small()
                                .ghost()
                                .label(tr!("macros_ui.unbind"))
                                .disabled(self.locked())
                                .on_click(cx.listener(
                                    move |p, _, _, cx| {
                                        let result = AppState::update(cx, |s, cx| {
                                            s.unbind_macro(button).map(|events| events.emit(cx))
                                        });
                                        p.message = result.err();
                                        cx.notify();
                                    },
                                )),
                            )
                        },
                    ),
            )
    }
    pub(super) fn trigger_status(&self) -> gpui::SharedString {
        if self.g604.enabled {
            tr!("macros_ui.side_keys_enabled")
        } else if self.g604.prepared {
            tr!("macros_ui.written_unverified")
        } else if self.g604.recovery_pending {
            tr!("macros_ui.setup_incomplete")
        } else {
            tr!("macros_ui.side_keys_disabled")
        }
    }
}
