//! Test field and runtime controls stay outside the scrolling action list.
use super::MacroPanel;
use crate::{
    state::AppState,
    ui::{
        components::{control_button, control_input},
        theme::{self, Typography as _},
    },
};
use gpui::{Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div};
use gpui_kit::component::{
    Disableable as _, Sizable as _, button::ButtonVariants as _, h_flex, v_flex,
};
use openlogi_core::macros::MacroCommand;

impl MacroPanel {
    pub(super) fn render_test(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = theme::palette(cx);
        let remaining = self
            .test_started
            .map_or(0., |start| 1.5 - start.elapsed().as_secs_f32());
        let caption = if remaining > 0. {
            tr!("macros_ui.countdown", seconds = format!("{remaining:.1}"))
        } else {
            tr!("macros.test_input")
        };
        v_flex()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .gap_2()
            .border_t_1()
            .border_color(pal.border)
            .bg(pal.panel)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_caption().child(caption))
                    .child(div().flex_1())
                    .child(
                        control_button("test-release")
                            .small()
                            .label(tr!("macros.release"))
                            .disabled(self.command_pending)
                            .on_click(cx.listener(|p, _, w, cx| {
                                p.command(MacroCommand::Release("preview".into()), w, cx);
                            })),
                    )
                    .child(
                        control_button("test-collapse")
                            .small()
                            .ghost()
                            .label(tr!("macros_ui.collapse_test"))
                            .disabled(self.status.running.contains_key("preview"))
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.test_open = false;
                                p.test_started = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(control_input(&self.test))
    }
    pub(super) fn render_runtime(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = theme::palette(cx);
        let app = self
            .status
            .application
            .as_deref()
            .unwrap_or("—")
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("—");
        let names = self
            .status
            .running
            .values()
            .map(|id| {
                AppState::try_read(cx)
                    .and_then(|s| s.macro_config().library.get(id))
                    .map_or_else(
                        || self.editor.definition.name.clone(),
                        |def| def.name.clone(),
                    )
            })
            .collect::<Vec<_>>()
            .join(", ");
        h_flex()
            .debug_selector(|| "macro-runtime".into())
            .w_full()
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(pal.border)
            .bg(pal.panel)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(tr!(
                        "macros_ui.runtime",
                        app = app,
                        count = self.status.running.len(),
                        names = names
                    )),
            )
            .child(
                control_button("macro-stop-all")
                    .label(tr!("macros.stop_all"))
                    .on_click(cx.listener(|p, _, w, cx| {
                        p.test_started = None;
                        p.command(MacroCommand::StopAll, w, cx);
                    })),
            )
            .child(
                control_button("emergency-menu")
                    .ghost()
                    .small()
                    .label(
                        self.emergency
                            .read(cx)
                            .value()
                            .replace("control", "Ctrl")
                            .replace("option", "Alt")
                            .replace("command", "Win")
                            .replace("shift", "Shift")
                            .replace("f12", "F12"),
                    )
                    .on_click(cx.listener(|p, _, w, cx| p.library_command("emergency", w, cx))),
            )
    }
}
