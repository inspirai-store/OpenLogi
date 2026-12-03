//! Production-panel tests without application state or an IPC connection.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    KeyUpEvent, Keystroke, Modifiers, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div, point, px, size,
};
use gpui_component::{Root, Theme, ThemeMode, ThemeRegistry, input::InputState};
use openlogi_core::macros::{MacroCommand, MacroDefinition, MacroEvent, MacroInput, MacroMode};

use super::{MacroPanel, RecordingTarget};
use crate::state::AppState;
use crate::ui::theme::{self, OPENLOGI_DARK, OPENLOGI_LIGHT};

/// Observe the space actually given to the production panel, without replacing it.
struct WorkspaceHarness {
    panel: Entity<MacroPanel>,
}

impl Render for WorkspaceHarness {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .debug_selector(|| "macro-test-workspace".into())
            .child(self.panel.clone())
            .children(Root::render_dialog_layer(window, cx))
    }
}

fn mount(cx: &mut TestAppContext) -> (Entity<MacroPanel>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        theme::register_builtin_themes(cx);
        let (light, dark) = {
            let themes = ThemeRegistry::global(cx).themes();
            (
                themes.get(OPENLOGI_LIGHT).unwrap().clone(),
                themes.get(OPENLOGI_DARK).unwrap().clone(),
            )
        };
        let theme = Theme::global_mut(cx);
        theme.light_theme = light;
        theme.dark_theme = dark;
        Theme::change(ThemeMode::Light, None, cx);
        assert!(AppState::try_read(cx).is_none());
    });
    let mut panel = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| MacroPanel::new(window, cx));
        panel = Some(view.clone());
        let workspace = cx.new(|_| WorkspaceHarness { panel: view });
        Root::new(workspace, window, cx).bordered(false)
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.update(|window, _| window.activate_window());
    draw(&mut cx);
    (panel.unwrap(), cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    // The workspace measures its available width and defers the layout change.
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

#[gpui::test]
fn switching_saved_macros_waits_until_the_current_panel_update_finishes(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    let mut destination = MacroDefinition::example();
    destination.name = "Another macro".into();
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.load(Some("first".into()), MacroDefinition::example(), window, cx);
            panel.navigate(Some("second".into()), destination.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    panel.read_with(&cx, |panel, _| {
        assert_eq!(panel.selected.as_deref(), Some("second"));
        assert_eq!(panel.editor.definition, destination);
        assert!(!panel.dirty());
    });
}

fn assert_workspace_bounds(cx: &mut VisualTestContext) {
    let viewport = cx.update(|window, _| window.viewport_size());
    let workspace = cx
        .debug_bounds("macro-test-workspace")
        .expect("the production workspace must be painted");
    assert!(workspace.size.width > px(0.) && workspace.size.height > px(0.));
    assert_eq!(workspace, Bounds::new(point(px(0.), px(0.)), viewport));
}

fn edit_input(cx: &mut VisualTestContext, input: &Entity<InputState>, value: &str) {
    cx.update(|window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
    draw(cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    cx.simulate_input(value);
    draw(cx);
}

fn activate_key(cx: &mut VisualTestContext, key: &str) {
    let keystroke = Keystroke::parse(key).unwrap();
    cx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(KeyUpEvent { keystroke });
    draw(cx);
}

fn captured_click() -> Vec<MacroEvent> {
    vec![
        MacroEvent::Down(MacroInput::Left),
        MacroEvent::Delay(23),
        MacroEvent::Up(MacroInput::Left),
    ]
}

fn staged_definition() -> MacroDefinition {
    let mut definition = MacroDefinition::example();
    definition.mode = MacroMode::Repeat(7);
    definition.start = vec![MacroEvent::Delay(11)];
    definition.finish = vec![MacroEvent::Delay(17)];
    definition.interval_ms = 137;
    definition
}

#[gpui::test]
fn default_panel_renders_and_detail_toggle_preserves_all_nineteen_events(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    let (definition, ids) = panel.read_with(&cx, |panel, cx| {
        assert!(
            !panel.visible,
            "headless construction must not start polling"
        );
        assert_eq!(panel.selected, None);
        assert_eq!(panel.name.read(cx).value().as_ref(), "12345");
        assert_eq!(panel.editor.definition, MacroDefinition::example());
        assert_eq!(panel.rows.len(), 5);
        assert_eq!(panel.editor.definition.cycle.len(), 19);
        (panel.editor.definition.clone(), panel.editor.ids.clone())
    });
    assert_workspace_bounds(&mut cx);

    panel.update(&mut cx, |panel, cx| {
        panel.detailed = true;
        panel.refresh_rows();
        cx.notify();
    });
    draw(&mut cx);
    panel.read_with(&cx, |panel, _| {
        assert!(panel.detailed);
        assert_eq!(panel.rows.len(), 19);
        assert_eq!(panel.editor.definition, definition);
        assert_eq!(panel.editor.ids, ids);
        assert!(
            !panel.editor.has_undo(),
            "display changes are not draft edits"
        );
    });

    panel.update(&mut cx, |panel, cx| {
        panel.detailed = false;
        panel.refresh_rows();
        cx.notify();
    });
    draw(&mut cx);
    panel.read_with(&cx, |panel, _| {
        assert!(!panel.detailed);
        assert_eq!(panel.rows.len(), 5);
        assert_eq!(panel.editor.definition, definition);
        assert_eq!(panel.editor.ids, ids);
    });
}

#[gpui::test]
fn production_workspace_renders_at_available_sizes_scales_and_themes(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    let mut definition = MacroDefinition::example();
    let cycle = definition.cycle.clone();
    definition.cycle = (0..30).flat_map(|_| cycle.clone()).collect();
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.load(Some("long".into()), definition.clone(), window, cx);
            panel.test_draft(window, cx);
        });
    });
    draw(&mut cx);

    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        for (width, height) in [(1024., 720.), (720., 540.)] {
            for rem in [16., 20., 24.] {
                cx.simulate_resize(size(px(width), px(height)));
                cx.update(|window, cx| {
                    Theme::change(mode, Some(window), cx);
                    // Root derives window.rem_size from the active theme each paint.
                    Theme::global_mut(cx).font_size = px(rem);
                    window.refresh();
                });
                draw(&mut cx);
                cx.update(|window, _| {
                    assert_eq!(window.viewport_size(), size(px(width), px(height)));
                    assert_eq!(window.rem_size(), px(rem));
                });
                assert_workspace_bounds(&mut cx);
                panel.read_with(&cx, |panel, _| {
                    assert_eq!(panel.editor.definition, definition);
                    assert!(!panel.visible);
                    assert!(panel.test_open);
                    assert!(!panel.locked());
                });
            }
        }
    }
}

#[gpui::test]
fn narrow_inspector_keeps_runtime_controls_uncovered(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    cx.simulate_resize(size(px(720.), px(540.)));
    for rem in [16., 20., 24.] {
        cx.update(|window, cx| {
            Theme::global_mut(cx).font_size = px(rem);
            panel.update(cx, |panel, cx| {
                panel.drawer = true;
                cx.notify();
            });
            window.refresh();
        });
        draw(&mut cx);
        // Scrollable's inner content intentionally grows past its clipped viewport.
        let inspector = cx.debug_bounds("macro-inspector-panel").unwrap();
        let runtime = cx.debug_bounds("macro-runtime").unwrap();
        assert!(
            inspector.origin.y + inspector.size.height <= runtime.origin.y,
            "Inspector {inspector:?} must end before runtime controls {runtime:?}"
        );
        assert!(runtime.origin.y + runtime.size.height <= px(540.));
    }
}

#[gpui::test]
fn focused_input_owns_undo_redo_while_workspace_focus_uses_draft_history(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    let baseline = panel.read_with(&cx, |panel, _| panel.editor.definition.clone());
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.insert(vec![MacroEvent::Delay(91)], cx);
            panel.test_draft(window, cx);
        });
    });
    draw(&mut cx);
    let edited = panel.read_with(&cx, |panel, _| panel.editor.definition.clone());
    assert_ne!(edited, baseline);
    cx.simulate_input("text owns history");
    let (undo, redo) = if cfg!(target_os = "macos") {
        ("cmd-z", "cmd-shift-z")
    } else {
        ("ctrl-z", "ctrl-y")
    };

    cx.simulate_keystrokes(undo);
    panel.read_with(&cx, |panel, cx| {
        assert_eq!(panel.test.read(cx).value().as_ref(), "");
        assert_eq!(panel.editor.definition, edited);
    });
    cx.simulate_keystrokes(redo);
    panel.read_with(&cx, |panel, cx| {
        assert_eq!(panel.test.read(cx).value().as_ref(), "text owns history");
        assert_eq!(panel.editor.definition, edited);
    });

    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| window.focus(&panel.focus, cx));
    });
    draw(&mut cx);
    cx.simulate_keystrokes(undo);
    panel.read_with(&cx, |panel, cx| {
        assert_eq!(panel.editor.definition, baseline);
        assert_eq!(panel.test.read(cx).value().as_ref(), "text owns history");
    });
    cx.simulate_keystrokes(redo);
    panel.read_with(&cx, |panel, _| assert_eq!(panel.editor.definition, edited));
}

#[gpui::test]
fn recorded_append_uses_the_captured_phase_and_insertion_point(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    let baseline = staged_definition();
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.load(Some("saved".into()), baseline.clone(), window, cx);
            let target = RecordingTarget {
                phase: 0,
                at: 0,
                replace: false,
                key_only: false,
            };
            panel.phase = 2;
            panel.accept_recording(target, captured_click(), window, cx);
            assert_eq!(panel.phase, 0);
            assert_eq!(
                panel.editor.definition.start,
                [captured_click(), baseline.start.clone()].concat()
            );
            assert_eq!(panel.editor.definition.cycle, baseline.cycle);
            assert_eq!(panel.editor.definition.finish, baseline.finish);
            assert_eq!(panel.editor.definition.mode, baseline.mode);
            assert_eq!(panel.editor.definition.interval_ms, baseline.interval_ms);
            assert!(panel.dirty());
            panel.history(false, window, cx);
            assert_eq!(panel.editor.definition, baseline);
            assert!(!panel.dirty());
            panel.history(true, window, cx);
            assert_eq!(
                panel.editor.definition.start,
                [captured_click(), baseline.start.clone()].concat()
            );
        });
    });
}

#[gpui::test]
fn recording_replace_is_one_undoable_edit_and_preserves_mode_and_other_phases(
    cx: &mut TestAppContext,
) {
    let (panel, mut cx) = mount(cx);
    for mode in [
        MacroMode::Once,
        MacroMode::Repeat(7),
        MacroMode::WhileHeld,
        MacroMode::Toggle,
        MacroMode::Sequence,
    ] {
        let mut baseline = staged_definition();
        baseline.mode = mode;
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                panel.load(Some("saved".into()), baseline.clone(), window, cx);
                let ids = panel.editor.ids.clone();
                let target = RecordingTarget {
                    phase: 1,
                    at: 0,
                    replace: true,
                    key_only: false,
                };
                panel.phase = 0;
                panel.accept_recording(target, captured_click(), window, cx);
                assert_eq!(panel.phase, 1);
                assert_eq!(panel.editor.definition.start, baseline.start);
                assert_eq!(panel.editor.definition.cycle, captured_click());
                assert_eq!(panel.editor.definition.finish, baseline.finish);
                assert_eq!(panel.program(cx).unwrap().mode, mode);
                assert_eq!(panel.program(cx).unwrap().interval_ms, baseline.interval_ms);
                panel.history(false, window, cx);
                assert_eq!(panel.editor.definition, baseline);
                assert_eq!(panel.editor.ids, ids);
                assert!(
                    !panel.editor.has_undo(),
                    "replace must be a single history entry"
                );
                panel.history(true, window, cx);
                assert_eq!(panel.editor.definition.cycle, captured_click());
                assert_eq!(panel.program(cx).unwrap().mode, mode);
            });
        });
    }
}

#[gpui::test]
fn action_timing_inputs_edit_the_draft_and_history_restores_fields_and_identity(
    cx: &mut TestAppContext,
) {
    let (panel, mut cx) = mount(cx);
    let baseline = MacroDefinition::example();
    let (hold, wait, ids) = cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.load(Some("saved".into()), baseline.clone(), window, cx);
            let id = panel.rows[0].id;
            panel.select_row(id, false, false, window, cx);
            (
                panel.hold.clone(),
                panel.wait.clone(),
                panel.editor.ids.clone(),
            )
        })
    });
    edit_input(&mut cx, &hold, "83");
    edit_input(&mut cx, &wait, "97");
    let mut edited = baseline.clone();
    edited.cycle[1] = MacroEvent::Delay(83);
    edited.cycle[3] = MacroEvent::Delay(97);
    panel.read_with(&cx, |panel, cx| {
        assert_eq!(panel.program(cx).unwrap(), edited);
        assert_eq!(panel.editor.ids, ids);
        assert!(panel.dirty());
    });

    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            let mut steps = 0;
            while panel.editor.has_undo() {
                panel.history(false, window, cx);
                steps += 1;
            }
            assert!(
                steps >= 2,
                "both timing inputs must produce reversible edits"
            );
            assert_eq!(panel.program(cx).unwrap(), baseline);
            assert_eq!(panel.hold.read(cx).value().as_ref(), "50");
            assert_eq!(panel.wait.read(cx).value().as_ref(), "50");
            assert_eq!(panel.editor.ids, ids);
            assert!(!panel.dirty());
            for _ in 0..steps {
                panel.history(true, window, cx);
            }
            assert_eq!(panel.program(cx).unwrap(), edited);
            assert_eq!(panel.hold.read(cx).value().as_ref(), "83");
            assert_eq!(panel.wait.read(cx).value().as_ref(), "97");
        });
    });
}

#[gpui::test]
fn inline_timing_commit_updates_row_program_and_inspector_on_enter_and_blur(
    cx: &mut TestAppContext,
) {
    let (panel, mut cx) = mount(cx);
    let baseline = MacroDefinition::example();
    for commit in ["enter", "blur"] {
        for hold in [true, false] {
            let (input, focus, ids) = cx.update(|window, cx| {
                panel.update(cx, |panel, cx| {
                    panel.load(Some("saved".into()), baseline.clone(), window, cx);
                    let id = panel.rows[0].id;
                    panel.select_row(id, false, false, window, cx);
                    panel.begin_inline(id, hold, 50, window, cx);
                    (
                        panel.inline_input.clone(),
                        panel.focus.clone(),
                        panel.editor.ids.clone(),
                    )
                })
            });
            edit_input(&mut cx, &input, "75");
            panel.read_with(&cx, |panel, cx| {
                assert!(panel.inline_target.is_some());
                assert_eq!(panel.editor.definition, baseline);
                assert_eq!(panel.hold.read(cx).value().as_ref(), "50");
                assert_eq!(panel.wait.read(cx).value().as_ref(), "50");
            });

            if commit == "enter" {
                cx.simulate_keystrokes("enter");
            } else {
                cx.update(|window, cx| window.focus(&focus, cx));
            }
            draw(&mut cx);
            let mut expected = baseline.clone();
            expected.cycle[if hold { 1 } else { 3 }] = MacroEvent::Delay(75);
            panel.read_with(&cx, |panel, cx| {
                assert!(
                    panel.inline_target.is_none(),
                    "{commit} must commit the inline input"
                );
                assert_eq!(panel.program(cx).unwrap(), expected);
                assert_eq!(panel.editor.ids, ids);
                assert_eq!(
                    panel.hold.read(cx).value().as_ref(),
                    if hold { "75" } else { "50" }
                );
                assert_eq!(
                    panel.wait.read(cx).value().as_ref(),
                    if hold { "50" } else { "75" }
                );
                let super::editor::RowKind::Click {
                    hold_ms, wait_ms, ..
                } = &panel.rows[0].kind
                else {
                    panic!("editing timing must retain the compact click row");
                };
                assert_eq!(*hold_ms, if hold { 75 } else { 50 });
                assert_eq!(*wait_ms, Some(if hold { 50 } else { 75 }));
                assert!(panel.dirty());
            });
            cx.update(|window, cx| {
                panel.update(cx, |panel, cx| {
                    panel.history(false, window, cx);
                    assert_eq!(panel.program(cx).unwrap(), baseline);
                    assert_eq!(panel.hold.read(cx).value().as_ref(), "50");
                    assert_eq!(panel.wait.read(cx).value().as_ref(), "50");
                    assert!(!panel.dirty());
                    assert!(!panel.editor.has_undo(), "inline commit must be one edit");
                    panel.history(true, window, cx);
                    assert_eq!(panel.program(cx).unwrap(), expected);
                    assert_eq!(
                        panel.hold.read(cx).value().as_ref(),
                        if hold { "75" } else { "50" }
                    );
                    assert_eq!(
                        panel.wait.read(cx).value().as_ref(),
                        if hold { "50" } else { "75" }
                    );
                });
            });
        }
    }
}

#[gpui::test]
fn native_mode_picker_clears_hidden_repeat_and_interval_errors(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    for mode in [MacroMode::Repeat(7), MacroMode::WhileHeld] {
        let (input, name, baseline, ids) = cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                let mut baseline = MacroDefinition::example();
                baseline.mode = mode;
                panel.load(Some("saved".into()), baseline.clone(), window, cx);
                panel.drawer = true;
                let input = if matches!(mode, MacroMode::Repeat(_)) {
                    panel.repeats.clone()
                } else {
                    panel.interval.clone()
                };
                (
                    input,
                    panel.name.clone(),
                    baseline,
                    panel.editor.ids.clone(),
                )
            })
        });
        edit_input(&mut cx, &input, "invalid");
        panel.read_with(&cx, |panel, cx| {
            assert!(!panel.invalid_fields.is_empty());
            panel.program(cx).unwrap_err();
        });
        cx.update(|window, cx| name.update(cx, |name, cx| name.focus(window, cx)));
        draw(&mut cx);
        // Mode follows Name in the production form; Down selects its first item, Once.
        cx.simulate_keystrokes("tab");
        activate_key(&mut cx, "enter");
        cx.simulate_keystrokes("down enter");
        draw(&mut cx);
        panel.read_with(&cx, |panel, cx| {
            assert_eq!(panel.editor.definition.mode, MacroMode::Once);
            assert!(panel.invalid_fields.is_empty());
            assert_eq!(panel.program(cx).unwrap(), MacroDefinition::example());
            assert_eq!(panel.editor.ids, ids);
            assert!(panel.dirty());
        });
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                panel.history(false, window, cx);
                assert_eq!(panel.program(cx).unwrap(), baseline);
                assert!(panel.invalid_fields.is_empty());
                assert!(!panel.dirty());
            });
        });
    }
}

#[gpui::test]
fn live_action_values_are_the_canonical_program_without_an_apply_click(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    let baseline = MacroDefinition::example();
    let scan = cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.load(Some("key".into()), baseline.clone(), window, cx);
            panel.advanced = true;
            panel.select_row(panel.rows[0].id, false, false, window, cx);
            panel.scan.clone()
        })
    });
    // Type every digit through the real input: intermediate valid values must
    // not detach the selected action and leave Save using an earlier digit.
    edit_input(&mut cx, &scan, "30");
    let mut expected = baseline.clone();
    let key = MacroInput::Key {
        scan_code: 30,
        extended: false,
    };
    expected.cycle[0] = MacroEvent::Down(key);
    expected.cycle[2] = MacroEvent::Up(key);
    panel.read_with(&cx, |panel, cx| {
        assert_eq!(panel.scan.read(cx).value().as_ref(), "30");
        assert_eq!(panel.editor.definition, expected);
        assert_eq!(panel.program(cx).unwrap(), expected);
        assert!(panel.dirty());
    });

    let mut wheel_baseline = baseline;
    wheel_baseline.cycle = vec![MacroEvent::Wheel { x: 0, y: 120 }, MacroEvent::Delay(23)];
    let wheel = cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.load(Some("wheel".into()), wheel_baseline.clone(), window, cx);
            panel.select_row(panel.rows[0].id, false, false, window, cx);
            panel.wheel.clone()
        })
    });
    edit_input(&mut cx, &wheel, "3,-240");
    let mut expected = wheel_baseline;
    expected.cycle[0] = MacroEvent::Wheel { x: 3, y: -240 };
    panel.read_with(&cx, |panel, cx| {
        assert_eq!(panel.wheel.read(cx).value().as_ref(), "3,-240");
        assert_eq!(panel.editor.definition, expected);
        assert_eq!(panel.program(cx).unwrap(), expected);
        assert!(panel.invalid_fields.is_empty());
        assert!(panel.dirty());
    });
}

#[gpui::test]
fn loading_another_mode_clears_errors_from_fields_that_become_hidden(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    for (mode, field) in [
        (MacroMode::Repeat(7), "repeats"),
        (MacroMode::WhileHeld, "interval"),
    ] {
        let input = cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                let mut definition = MacroDefinition::example();
                definition.mode = mode;
                panel.load(Some("saved".into()), definition, window, cx);
                panel.drawer = true;
                if field == "repeats" {
                    panel.repeats.clone()
                } else {
                    panel.interval.clone()
                }
            })
        });
        edit_input(&mut cx, &input, "invalid");
        panel.read_with(&cx, |panel, cx| {
            assert!(panel.invalid_fields.contains(field));
            assert!(panel.dirty());
            panel.program(cx).unwrap_err();
        });
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                panel.load(Some("once".into()), MacroDefinition::example(), window, cx);
                assert!(panel.invalid_fields.is_empty());
                assert_eq!(panel.program(cx).unwrap(), MacroDefinition::example());
                assert!(!panel.dirty());
            });
        });
    }
}

#[gpui::test]
fn dirty_navigation_save_failure_keeps_dialog_draft_and_pending_destination(
    cx: &mut TestAppContext,
) {
    let (panel, mut cx) = mount(cx);
    let navigations = Rc::new(Cell::new(0));
    let (draft, ids) = cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.load(Some("saved".into()), staged_definition(), window, cx);
            panel.insert(vec![MacroEvent::Delay(91)], cx);
            panel
                .name
                .update(cx, |input, cx| input.set_value("", window, cx));
            let navigations = navigations.clone();
            panel.request_leave(window, cx, move |_, _| {
                navigations.set(navigations.get() + 1);
            });
            (panel.editor.definition.clone(), panel.editor.ids.clone())
        })
    });
    draw(&mut cx);
    assert!(cx.update(gpui_component::WindowExt::has_active_dialog));
    assert_eq!(navigations.get(), 0);

    // Hit-test the settled modal, after its entrance animation has finished.
    cx.executor()
        .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
    draw(&mut cx);
    let save = cx
        .debug_bounds("macro-draft-save")
        .expect("the production unsaved-draft dialog must paint its Save action");
    assert!(save.size.width > px(0.) && save.size.height > px(0.));
    cx.simulate_click(save.center(), Modifiers::default());
    draw(&mut cx);

    assert!(cx.update(gpui_component::WindowExt::has_active_dialog));
    assert_eq!(navigations.get(), 0, "failed Save must not leave the draft");
    panel.read_with(&cx, |panel, cx| {
        assert!(panel.save_failed, "the dialog's Save action must have run");
        assert_eq!(panel.selected.as_deref(), Some("saved"));
        assert_eq!(panel.editor.definition, draft);
        assert_eq!(panel.editor.ids, ids);
        assert!(panel.editor.has_undo());
        assert!(panel.dirty());
        assert!(AppState::try_read(cx).is_none());
    });
}

#[gpui::test]
fn invalid_save_keeps_the_dirty_draft_selection_and_undo_history_without_global_state(
    cx: &mut TestAppContext,
) {
    let (panel, mut cx) = mount(cx);
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.load(Some("saved".into()), staged_definition(), window, cx);
            panel.insert(vec![MacroEvent::Delay(91)], cx);
        });
    });
    let name = panel.read_with(&cx, |panel, _| panel.name.clone());
    cx.update(|window, cx| name.update(cx, |name, cx| name.set_value("", window, cx)));
    cx.run_until_parked();
    draw(&mut cx);
    let (draft, baseline, ids, error) = panel.read_with(&cx, |panel, cx| {
        assert!(panel.dirty());
        (
            panel.editor.definition.clone(),
            panel.editor.baseline.clone(),
            panel.editor.ids.clone(),
            panel.program(cx).unwrap_err(),
        )
    });

    // Native Save shortcut must reject validation before AppState::update.
    let save = if cfg!(target_os = "macos") {
        "cmd-s"
    } else {
        "ctrl-s"
    };
    cx.update(|window, cx| {
        name.update(cx, |name, cx| name.focus(window, cx));
    });
    draw(&mut cx);
    cx.simulate_keystrokes(save);

    panel.read_with(&cx, |panel, _| {
        assert!(panel.save_failed);
        assert_eq!(panel.message.as_deref(), Some(error.as_str()));
        assert_eq!(panel.selected.as_deref(), Some("saved"));
        assert_eq!(panel.editor.definition, draft);
        assert_eq!(panel.editor.baseline, baseline);
        assert_eq!(panel.editor.ids, ids);
        assert!(panel.editor.has_undo());
        assert!(panel.dirty());
    });
}

#[gpui::test]
fn overlapping_commands_remain_locked_until_both_callbacks_finish(cx: &mut TestAppContext) {
    let (panel, mut cx) = mount(cx);
    panel.update(&mut cx, |panel, _| {
        let draft = panel.editor.definition.clone();
        let first = panel.begin_command();
        let second = panel.begin_command();
        assert_ne!(
            first, second,
            "a later command must invalidate earlier status replies"
        );
        assert_eq!(panel.commands_in_flight, 2);
        assert!(panel.command_pending);
        assert!(panel.locked());

        panel.finish_command();
        assert_eq!(panel.commands_in_flight, 1);
        assert!(
            panel.command_pending,
            "the other callback still owns a pending command"
        );
        assert!(panel.locked());
        panel.finish_command();
        assert_eq!(panel.commands_in_flight, 0);
        assert!(!panel.command_pending);
        assert!(!panel.locked());
        assert_eq!(panel.editor.definition, draft);

        let next = panel.begin_command();
        assert_ne!(next, second);
        panel.finish_command();
        assert!(!panel.locked());
    });
}

#[gpui::test]
fn invalid_scan_and_wheel_keep_the_draft_and_block_program_until_corrected(
    cx: &mut TestAppContext,
) {
    let (panel, mut cx) = mount(cx);
    for (field, invalid, correction) in [("scan", "0", "30"), ("wheel", "invalid", "3,-240")] {
        let mut baseline = MacroDefinition::example();
        if field == "wheel" {
            baseline.cycle = vec![MacroEvent::Wheel { x: 0, y: 120 }, MacroEvent::Delay(23)];
        }
        let input = cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                panel.load(Some("saved".into()), baseline.clone(), window, cx);
                panel.advanced = true;
                panel.select_row(panel.rows[0].id, false, false, window, cx);
                if field == "scan" {
                    panel.scan.clone()
                } else {
                    panel.wheel.clone()
                }
            })
        });
        edit_input(&mut cx, &input, invalid);
        panel.read_with(&cx, |panel, cx| {
            assert!(panel.invalid_fields.contains(field));
            assert_eq!(panel.editor.definition, baseline);
            assert!(
                !panel.editor.has_undo(),
                "invalid values must not enter draft history"
            );
            assert!(
                panel.dirty(),
                "the unsaved invalid input must block navigation"
            );
            panel.program(cx).unwrap_err();
        });

        edit_input(&mut cx, &input, correction);
        let mut expected = baseline.clone();
        if field == "scan" {
            let key = MacroInput::Key {
                scan_code: 30,
                extended: false,
            };
            expected.cycle[0] = MacroEvent::Down(key);
            expected.cycle[2] = MacroEvent::Up(key);
        } else {
            expected.cycle[0] = MacroEvent::Wheel { x: 3, y: -240 };
        }
        panel.read_with(&cx, |panel, cx| {
            assert!(panel.invalid_fields.is_empty());
            assert_eq!(panel.program(cx).unwrap(), expected);
            assert!(panel.dirty());
        });
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                while panel.editor.has_undo() {
                    panel.history(false, window, cx);
                }
                assert_eq!(panel.program(cx).unwrap(), baseline);
                assert!(!panel.dirty());
            });
        });
    }
}

#[gpui::test]
fn missing_agent_rejects_recording_and_stop_all_without_locking_or_changing_draft(
    cx: &mut TestAppContext,
) {
    let (panel, mut cx) = mount(cx);
    let draft = panel.read_with(&cx, |panel, _| panel.editor.definition.clone());
    cx.update(|window, cx| {
        assert!(AppState::try_read(cx).is_none());
        panel.update(cx, |panel, cx| {
            panel.start_recording(false, false, window, cx);
            assert!(panel.recording.is_none());
            assert!(!panel.command_pending);
            assert!(!panel.locked());
            assert!(
                panel
                    .message
                    .as_ref()
                    .is_some_and(|message| !message.is_empty())
            );
            panel.command(MacroCommand::StopAll, window, cx);
            assert!(!panel.command_pending);
            assert_eq!(panel.editor.definition, draft);
        });
    });
    draw(&mut cx);
    panel.read_with(&cx, |panel, _| {
        assert!(!panel.locked());
        assert_eq!(panel.editor.definition, draft);
        assert!(
            panel
                .message
                .as_ref()
                .is_some_and(|message| !message.is_empty())
        );
    });
}
