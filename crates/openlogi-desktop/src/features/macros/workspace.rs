//! Fixed workspace chrome with independent library, timeline and inspector overflow.
use super::MacroPanel;
use crate::ui::{
    components::control_button,
    theme::{self, Typography as _},
};
use gpui::{
    Context, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
};
use gpui_component::{
    Disableable as _, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use openlogi_core::macros::{MacroCommand, MacroEvent, MacroInput, MacroMode};

impl MacroPanel {
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = theme::palette(cx);
        let save = if self.save_failed {
            tr!("macros_ui.save_failed")
        } else if self.dirty() {
            tr!("macros_ui.unsaved")
        } else {
            tr!("macros_ui.saved")
        };
        v_flex()
            .flex_shrink_0()
            .px_3()
            .py_3()
            .gap_2()
            .border_b_1()
            .border_color(pal.border)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_subheading()
                            .child(self.editor.definition.name.clone()),
                    )
                    .child(div().text_caption().text_color(pal.text_muted).child(save)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        control_button("macro-record")
                            .label(if self.recording.is_some() || self.status.recording {
                                tr!("macros.stop_recording")
                            } else {
                                tr!("macros.record")
                            })
                            .disabled(
                                self.command_pending
                                    || self.recording_finalized
                                    || !cfg!(target_os = "windows"),
                            )
                            .on_click(cx.listener(|p, _, w, cx| {
                                if p.recording.is_some() || p.status.recording {
                                    p.command(MacroCommand::StopRecording, w, cx);
                                } else {
                                    p.start_recording(false, false, w, cx);
                                }
                            })),
                    )
                    .child(self.add_menu(cx))
                    .child(
                        control_button("macro-play")
                            .label(tr!("macros_ui.test"))
                            .disabled(self.locked() || !cfg!(target_os = "windows"))
                            .on_click(cx.listener(|p, _, w, cx| p.test_draft(w, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        control_button("macro-save")
                            .primary()
                            .label(tr!("common.save"))
                            .disabled(self.locked())
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.save(cx);
                            })),
                    ),
            )
            .when(self.recording_uncertain, |toolbar| {
                toolbar.child(self.recording_recovery(cx))
            })
            .children(self.recording.as_ref().map(|target| {
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(if target.key_only {
                        tr!("macros_ui.capture_key_help")
                    } else {
                        tr!(
                            "macros_ui.recording_count",
                            count = self.status.recorded_events
                        )
                    })
            }))
    }
    fn recording_recovery(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_caption()
                    .child(tr!("macros_ui.recording_uncertain")),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        control_button("review-recording")
                            .label(tr!("macros_ui.recording_review"))
                            .disabled(self.status.recording || self.status.recorded.is_empty())
                            .on_click(cx.listener(|p, _, w, cx| p.review_recording(w, cx))),
                    )
                    .child(
                        control_button("discard-recording")
                            .label(tr!("macros_ui.recording_discard"))
                            .disabled(self.status.recording || self.command_pending)
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.recording = None;
                                p.recording_uncertain = false;
                                p.recording_finalized = false;
                                p.message = None;
                                cx.notify();
                            })),
                    ),
            )
    }
    fn add_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let panel = cx.entity();
        control_button("macro-add")
            .label(tr!("common.add"))
            .icon(gpui_component::IconName::ChevronDown)
            .disabled(self.locked())
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                for (kind, title) in [
                    (0, tr!("macros_ui.capture_key")),
                    (1, tr!("macros.left")),
                    (2, tr!("macros.right")),
                    (3, tr!("macros.middle")),
                    (4, tr!("macros.back")),
                    (5, tr!("macros.forward")),
                    (6, tr!("macros.add_delay")),
                    (7, tr!("macros.add_wheel")),
                    (8, tr!("macros_ui.replace_recording")),
                ] {
                    let panel = panel.clone();
                    menu = menu.item(PopupMenuItem::new(title).on_click(move |_, window, cx| {
                        let panel = panel.clone();
                        window.defer(cx, move |w, cx| {
                            panel.update(cx, |p, cx| match kind {
                                0 => p.start_recording(false, true, w, cx),
                                8 => p.start_recording(true, false, w, cx),
                                6 => p.insert(vec![MacroEvent::Delay(50)], cx),
                                7 => p.insert(vec![MacroEvent::Wheel { x: 0, y: 120 }], cx),
                                _ => {
                                    let input = match kind {
                                        1 => MacroInput::Left,
                                        2 => MacroInput::Right,
                                        3 => MacroInput::Middle,
                                        4 => MacroInput::Back,
                                        _ => MacroInput::Forward,
                                    };
                                    p.insert(
                                        vec![
                                            MacroEvent::Down(input),
                                            MacroEvent::Delay(50),
                                            MacroEvent::Up(input),
                                        ],
                                        cx,
                                    );
                                }
                            });
                        });
                    }));
                }
                menu
            })
    }
    fn render_stages(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let show = self.expanded_phases
            || self.editor.definition.mode == MacroMode::Sequence
            || !self.editor.definition.start.is_empty()
            || !self.editor.definition.finish.is_empty();
        h_flex()
            .px_3()
            .py_2()
            .gap_1()
            .flex_shrink_0()
            .when(show, |bar| {
                bar.children(
                    [
                        tr!("macros.start"),
                        tr!("macros_ui.body"),
                        tr!("macros.finish"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(phase, title)| {
                        control_button(("macro-stage", phase))
                            .ghost()
                            .small()
                            .label(title)
                            .selected(self.phase == phase)
                            .disabled(self.locked())
                            .on_click(cx.listener(move |p, _, _, cx| {
                                p.phase = phase;
                                p.selection.clear();
                                p.refresh_rows();
                                cx.notify();
                            }))
                    }),
                )
            })
            .when(!show, |bar| {
                bar.child(div().text_caption().child(tr!("macros_ui.body")))
            })
            .child(div().flex_1())
            .child(
                control_button("macro-detail-toggle")
                    .ghost()
                    .small()
                    .label(tr!("macros_ui.detailed_events"))
                    .selected(self.detailed)
                    .disabled(self.locked())
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.detailed = !p.detailed;
                        p.refresh_rows();
                        cx.notify();
                    })),
            )
    }
    fn compact_library(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let panel = cx.entity();
        let library = crate::state::AppState::try_read(cx)
            .map(|s| s.macro_config().library.clone())
            .unwrap_or_default();
        h_flex()
            .px_3()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(theme::palette(cx).border)
            .child(
                control_button("compact-library")
                    .label(tr!("macros_ui.library"))
                    .icon(gpui_component::IconName::ChevronDown)
                    .disabled(self.locked())
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu;
                        for (id, def) in &library {
                            let panel = panel.clone();
                            let id = id.clone();
                            let def = def.clone();
                            menu = menu.item(PopupMenuItem::new(def.name.clone()).on_click(
                                move |_, w, cx| {
                                    let panel = panel.clone();
                                    let id = id.clone();
                                    let def = def.clone();
                                    w.defer(cx, move |w, cx| {
                                        panel.update(cx, |p, cx| p.navigate(Some(id), def, w, cx));
                                    });
                                },
                            ));
                        }
                        let panel = panel.clone();
                        menu.separator()
                            .item(PopupMenuItem::new(tr!("macros.new")).on_click(
                                move |_, w, cx| {
                                    let panel = panel.clone();
                                    w.defer(cx, move |w, cx| {
                                        panel.update(cx, |p, cx| p.library_command("new", w, cx));
                                    });
                                },
                            ))
                    }),
            )
            .child(self.library_menu(cx))
            .child(div().flex_1())
            .child(
                control_button("open-inspector")
                    .ghost()
                    .label(tr!("macros_ui.properties"))
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.drawer = !p.drawer;
                        cx.notify();
                    })),
            )
    }
    fn key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if self.inline_target.is_some() {
            if key == "enter" && self.commit_inline(cx) {
                self.sync_action(window, cx);
                window.focus(&self.focus, cx);
                cx.stop_propagation();
                return;
            }
            if key == "escape" {
                self.inline_target = None;
                window.focus(&self.focus, cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }
        if (mods.control || mods.platform) && key == "s" {
            if !self.locked() {
                self.save(cx);
            }
            cx.stop_propagation();
            return;
        }
        let text_focus = [
            &self.name,
            &self.search,
            &self.hold,
            &self.wait,
            &self.uniform_wait,
            &self.interval,
            &self.repeats,
            &self.scan,
            &self.wheel,
            &self.emergency,
            &self.test,
            &self.inline_input,
        ]
        .iter()
        .any(|input| input.read(cx).focus_handle(cx).is_focused(window));
        if text_focus {
            return;
        }
        match key {
            "z" if mods.control || mods.platform => self.history(mods.shift, window, cx),
            "y" if mods.control || mods.platform => self.history(true, window, cx),
            "f2" => self.library_command("rename", window, cx),
            "delete" | "backspace" => {
                if self.library_focus.is_focused(window) {
                    self.library_command("delete", window, cx);
                } else {
                    self.edit_selection(0, cx);
                }
            }
            "c" if mods.control || mods.platform => {
                if self.library_focus.is_focused(window) {
                    self.library_command("copy", window, cx);
                } else {
                    self.edit_selection(1, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for MacroPanel {
    #[expect(
        clippy::too_many_lines,
        reason = "The fixed workspace chrome and responsive drawer share one declarative layout"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::components::localize_placeholder(
            &self.search,
            tr!("macros_ui.search"),
            window,
            cx,
        );
        let pal = theme::palette(cx);
        let panel = cx.entity().downgrade();
        let measure = canvas(
            move |bounds, window, cx| {
                let narrow = bounds.size.width < gpui::rems(52.).to_pixels(window.rem_size());
                if panel.upgrade().is_some_and(|p| p.read(cx).narrow != narrow) {
                    window.defer(cx, move |_, cx| {
                        let _ = panel.update(cx, |p, cx| {
                            p.narrow = narrow;
                            if !narrow {
                                p.drawer = false;
                            }
                            cx.notify();
                        });
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        v_flex()
            .id("macro-workspace")
            .key_context("MacroWorkspace")
            .track_focus(&self.focus)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .h_full()
            .relative()
            .overflow_hidden()
            .text_color(pal.text_primary)
            .capture_key_down(cx.listener(Self::key))
            .child(measure)
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(pal.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_caption()
                            .text_color(pal.text_muted)
                            .child(self.trigger_status()),
                    )
                    .child(
                        control_button("g604-setup-entry")
                            .ghost()
                            .small()
                            .label(tr!("macros_ui.setup_side_keys"))
                            .on_click(|_, w, cx| super::wizard::open(w, cx)),
                    ),
            )
            .when(self.narrow, |workspace| {
                workspace.child(self.compact_library(cx))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .items_stretch()
                    .when(!self.narrow, |body| body.child(self.render_library(cx)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(self.render_toolbar(cx))
                            .child(self.render_stages(cx))
                            .child(self.render_timeline(cx))
                            .when(self.test_open, |center| center.child(self.render_test(cx)))
                            .children(self.message.as_ref().or(self.status.error.as_ref()).map(
                                |e| {
                                    div()
                                        .flex_shrink_0()
                                        .px_3()
                                        .py_2()
                                        .text_caption()
                                        .text_color(pal.text_muted)
                                        .child(e.clone())
                                },
                            )),
                    )
                    .when(!self.narrow, |body| {
                        body.child(self.render_inspector(cx).h_full().flex_shrink_0())
                    }),
            )
            .child(self.render_runtime(cx))
            .when(self.narrow && self.drawer, |workspace| {
                workspace.child(
                    v_flex()
                        .absolute()
                        .right_0()
                        .top(gpui::rems(if self.recording.is_some() { 13. } else { 11. }))
                        .bottom(gpui::rems(3.))
                        .w(gpui::rems(16.))
                        .min_h_0()
                        .overflow_hidden()
                        .bg(pal.panel)
                        .border_l_1()
                        .border_color(pal.border)
                        .child(
                            control_button("close-inspector")
                                .ghost()
                                .label(tr!("common.done"))
                                .on_click(cx.listener(|p, _, _, cx| {
                                    p.drawer = false;
                                    cx.notify();
                                })),
                        )
                        .child(self.render_inspector(cx).flex_1()),
                )
            })
    }
}
