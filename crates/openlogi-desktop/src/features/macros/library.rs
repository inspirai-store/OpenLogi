//! Searchable macro library and secondary commands.
use super::MacroPanel;
use crate::{
    state::AppState,
    ui::{
        components::{control_button, control_input},
        theme::{self, Typography as _},
    },
};
use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_base::Button as BaseButton;
use gpui_component::{
    Disableable as _, WindowExt as _,
    button::ButtonVariants as _,
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    v_flex,
};
use openlogi_core::macros::{MacroCommand, MacroDefinition, MacroMode, g604::BUTTONS};

pub(super) fn mode_label(mode: MacroMode) -> SharedString {
    match mode {
        MacroMode::Once => tr!("macros.once"),
        MacroMode::Repeat(_) => tr!("macros.repeat"),
        MacroMode::WhileHeld => tr!("macros.while_held"),
        MacroMode::Toggle => tr!("macros.toggle"),
        MacroMode::Sequence => tr!("macros.sequence"),
    }
}

impl MacroPanel {
    #[expect(
        clippy::too_many_lines,
        reason = "The fixed library header and compact list form one declarative layout"
    )]
    pub(super) fn render_library(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let pal = theme::palette(cx);
        let query = self.search.read(cx).value().to_lowercase();
        let library = AppState::try_read(cx)
            .map(|s| {
                s.macro_config()
                    .library
                    .iter()
                    .map(|(id, def)| {
                        let bound = BUTTONS
                            .iter()
                            .filter(|&&button| s.macro_binding(button) == Some(id.as_str()))
                            .map(|button| button.label())
                            .collect::<Vec<_>>()
                            .join(", ");
                        (id.clone(), def.clone(), bound)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let empty = library.is_empty();
        let rows = library
            .into_iter()
            .filter(|(_, def, _)| def.name.to_lowercase().contains(&query))
            .map(|(id, def, bound)| {
                let selected = self.selected.as_ref() == Some(&id);
                BaseButton::new(SharedString::from(format!("macro-library:{id}")))
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_start()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .border_l_2()
                    .border_color(if selected { theme::accent() } else { pal.panel })
                    .when(selected, |row| row.bg(theme::accent_tint()))
                    .hover(move |row| row.bg(pal.control_hover))
                    .disabled(self.locked())
                    .accessibility_label(def.name.clone())
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_subheading()
                            .child(def.name.clone()),
                    )
                    .child(div().text_caption().text_color(pal.text_muted).child(
                        if bound.is_empty() {
                            mode_label(def.mode).to_string()
                        } else {
                            format!("{} · {bound}", mode_label(def.mode))
                        },
                    ))
                    .on_click(cx.listener(move |p, _, window, cx| {
                        window.focus(&p.library_focus, cx);
                        p.navigate(Some(id.clone()), def.clone(), window, cx);
                    }))
            })
            .collect::<Vec<_>>();
        v_flex()
            .id("macro-library")
            .track_focus(&self.library_focus)
            .w(gpui::rems(12.))
            .flex_shrink_0()
            .min_h_0()
            .border_r_1()
            .border_color(pal.border)
            .bg(pal.panel)
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .child(div().text_subheading().child(tr!("macros_ui.library")))
                    .child(control_input(&self.search))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                control_button("macro-new")
                                    .icon(gpui_component::IconName::Plus)
                                    .label(tr!("macros.new"))
                                    .disabled(self.locked())
                                    .on_click(
                                        cx.listener(|p, _, w, cx| p.library_command("new", w, cx)),
                                    ),
                            )
                            .child(self.library_menu(cx)),
                    ),
            )
            .child(
                v_flex()
                    .id("macro-library-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .children(rows)
                    .when(empty, |list| {
                        list.child(
                            v_flex()
                                .p_3()
                                .gap_3()
                                .child(div().text_caption().child(tr!("macros_ui.empty_library")))
                                .child(
                                    control_button("open-example")
                                        .label(tr!("macros_ui.open_example"))
                                        .on_click(cx.listener(|p, _, w, cx| {
                                            p.navigate(None, MacroDefinition::example(), w, cx);
                                        })),
                                ),
                        )
                    })
                    .children(self.imports.iter().enumerate().map(|(ix, item)| {
                        control_button(("ghub-preview", ix))
                            .label(item.definition.name.clone())
                            .on_click(cx.listener(move |p, _, w, cx| p.preview_import(ix, w, cx)))
                    })),
            )
            .into_any_element()
    }
    pub(super) fn library_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let panel = cx.entity();
        let disabled = self.locked();
        let saved = self.selected.is_some();
        let undo = self.editor.has_undo();
        let redo = self.editor.has_redo();
        control_button("macro-more")
            .ghost()
            .label("⋯")
            .tooltip(tr!("macros_ui.more"))
            .disabled(disabled)
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                for (command, title) in [
                    ("copy", tr!("common.copy")),
                    ("rename", tr!("common.rename_dialog")),
                    ("delete", tr!("macros.delete")),
                    ("import", tr!("macros.import_file")),
                    ("export", tr!("macros.export_file")),
                    ("ghub", tr!("macros.import_ghub")),
                    ("emergency", tr!("macros.emergency")),
                    ("undo", tr!("common.undo")),
                    ("redo", tr!("common.redo")),
                ] {
                    let panel = panel.clone();
                    menu = menu.item(
                        PopupMenuItem::new(title)
                            .disabled(
                                (command == "delete" && !saved)
                                    || (command == "undo" && !undo)
                                    || (command == "redo" && !redo),
                            )
                            .on_click(move |_, window, cx| {
                                let panel = panel.clone();
                                window.defer(cx, move |w, cx| {
                                    panel.update(cx, |p, cx| p.library_command(command, w, cx));
                                });
                            }),
                    );
                }
                menu
            })
    }
    pub(super) fn library_command(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked() {
            return;
        }
        match command {
            "new" => {
                let mut def = MacroDefinition::example();
                def.name = Self::unique_name(tr!("macros.new").to_string(), cx);
                def.cycle.clear();
                self.navigate(None, def, window, cx);
            }
            "copy" => {
                let mut def = self.editor.definition.clone();
                def.name =
                    Self::unique_name(tr!("macros.copy_name", name = def.name).to_string(), cx);
                self.navigate(None, def, window, cx);
            }
            "rename" => self.rename(window, cx),
            "delete" => self.delete_macro(window, cx),
            "import" => self.file(false, window, cx),
            "export" => self.file(true, window, cx),
            "ghub" => self.command(MacroCommand::ImportGhub, window, cx),
            "emergency" => self.emergency_dialog(window, cx),
            "undo" => self.history(false, window, cx),
            "redo" => self.history(true, window, cx),
            _ => {}
        }
    }
    fn unique_name(base: String, cx: &gpui::App) -> String {
        let contains = |name: &str| {
            AppState::try_read(cx).is_some_and(|s| {
                s.macro_config()
                    .library
                    .values()
                    .any(|def| def.name == name)
            })
        };
        if !contains(&base) {
            return base;
        }
        let mut count = 2;
        loop {
            let name = format!("{base} {count}");
            if !contains(&name) {
                return name;
            }
            count += 1;
        }
    }
    fn rename(&self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.entity();
        let input = cx.new(|cx| {
            gpui_component::input::InputState::new(window, cx)
                .default_value(self.editor.definition.name.clone())
        });
        window.open_dialog(cx, move |dialog, _, _| {
            let panel = panel.clone();
            let value = input.clone();
            dialog
                .title(tr!("common.rename"))
                .child(control_input(&input))
                .on_ok(move |_, w, cx| {
                    let name = value.read(cx).value().to_string();
                    if name.trim().is_empty() {
                        return false;
                    }
                    panel.update(cx, |p, cx| {
                        p.editor.change(|def| def.name = name);
                        p.sync_fields(w, cx);
                        cx.notify();
                    });
                    true
                })
        });
    }
    fn delete_macro(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let panel = panel.clone();
            let id = id.clone();
            dialog
                .title(tr!("macros_ui.delete_title"))
                .child(tr!("macros_ui.delete_help"))
                .on_ok(move |_, w, cx| {
                    panel.update(cx, |p, cx| {
                        match AppState::update(cx, |s, _| s.delete_macro(&id)) {
                            Ok(()) => {
                                let next = AppState::try_read(cx)
                                    .and_then(|s| s.macro_config().library.first_key_value())
                                    .map_or_else(
                                        || (None, MacroDefinition::example()),
                                        |(id, def)| (Some(id.clone()), def.clone()),
                                    );
                                p.load(next.0, next.1, w, cx);
                                true
                            }
                            Err(e) => {
                                p.message = Some(e);
                                cx.notify();
                                false
                            }
                        }
                    })
                })
        });
    }
    fn emergency_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.entity();
        let input = cx.new(|cx| {
            gpui_component::input::InputState::new(window, cx)
                .default_value(self.emergency.read(cx).value())
        });
        window.open_dialog(cx, move |dialog, _, _| {
            let input = input.clone();
            let panel = panel.clone();
            dialog
                .title(tr!("macros.emergency"))
                .child(control_input(&input))
                .on_ok(move |_, w, cx| {
                    let result = input
                        .read(cx)
                        .value()
                        .parse::<openlogi_core::config::KeyTrigger>()
                        .map_err(|e| e.to_string())
                        .and_then(|chord| {
                            AppState::update(cx, |s, _| s.commit_macro_emergency(chord))
                        });
                    panel.update(cx, |p, cx| {
                        let ok = result.is_ok();
                        if ok {
                            p.emergency.update(cx, |state, cx| {
                                state.set_value(input.read(cx).value(), w, cx);
                            });
                        }
                        p.message = result.err();
                        cx.notify();
                        ok
                    })
                })
        });
    }
    fn preview_import(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.imports.get(ix).cloned() else {
            return;
        };
        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let definition = item.definition.clone();
            let panel = panel.clone();
            dialog
                .title(item.definition.name.clone())
                .child(
                    v_flex()
                        .id("import-preview")
                        .max_h(gpui::rems(20.))
                        .overflow_y_scrollbar()
                        .children(
                            item.unsupported
                                .iter()
                                .map(|a| div().child(tr!("macros.unsupported_action", action = a))),
                        )
                        .children(
                            item.definition
                                .start
                                .iter()
                                .chain(&item.definition.cycle)
                                .chain(&item.definition.finish)
                                .map(|event| {
                                    div()
                                        .text_caption()
                                        .child(super::timeline::event_label(event))
                                }),
                        ),
                )
                .on_ok(move |_, w, cx| {
                    let panel = panel.clone();
                    let definition = definition.clone();
                    w.defer(cx, move |w, cx| {
                        panel.update(cx, |p, cx| p.navigate(None, definition, w, cx));
                    });
                    true
                })
        });
    }
    fn file(&mut self, export: bool, window: &mut Window, cx: &mut Context<Self>) {
        if export {
            let program = match self.program(cx) {
                Ok(p) => p,
                Err(e) => {
                    self.message = Some(e);
                    cx.notify();
                    return;
                }
            };
            let directory = std::env::var_os("USERPROFILE")
                .map_or_else(|| ".".into(), std::path::PathBuf::from);
            let prompt = cx.prompt_for_new_path(&directory, Some("macro.json"));
            cx.spawn(async move |panel, cx| {
                if let Ok(Ok(Some(path))) = prompt.await {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            serde_json::to_vec_pretty(&program)
                                .map_err(|e| e.to_string())
                                .and_then(|bytes| {
                                    std::fs::write(path, bytes).map_err(|e| e.to_string())
                                })
                        })
                        .await;
                    let _ = panel.update(cx, |p, cx| {
                        p.message = result.err();
                        cx.notify();
                    });
                }
            })
            .detach();
        } else {
            let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(tr!("macros.import_file")),
            });
            cx.spawn_in(window, async move |panel, cx| {
                if let Ok(Ok(Some(paths))) = prompt.await
                    && let Some(path) = paths.into_iter().next()
                {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            if std::fs::metadata(&path).map_err(|e| e.to_string())?.len()
                                > 16_000_000
                            {
                                return Err("Macro file exceeds 16 MB".into());
                            }
                            let def: MacroDefinition = serde_json::from_slice(
                                &std::fs::read(path).map_err(|e| e.to_string())?,
                            )
                            .map_err(|e| e.to_string())?;
                            def.validate().map_err(|e| e.to_string())?;
                            Ok::<_, String>(def)
                        })
                        .await;
                    let _ = panel.update_in(cx, |p, w, cx| match result {
                        Ok(def) => p.navigate(None, def, w, cx),
                        Err(e) => {
                            p.message = Some(e);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }
}
