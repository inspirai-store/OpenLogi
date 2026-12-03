//! Optional local editor preference; macro IDs and configuration remain unchanged.
use super::MacroPanel;
use crate::state::AppState;
use gpui::{Context, Window};
use std::sync::{Mutex, atomic::Ordering};

static WRITE_LOCK: Mutex<()> = Mutex::new(());

fn preference_path() -> Option<std::path::PathBuf> {
    openlogi_core::paths::data_dir()
        .ok()
        .map(|dir| dir.join("macro-editor-selection.json"))
}

impl MacroPanel {
    pub(super) fn restore_selection(window: &mut Window, cx: &mut Context<Self>) {
        if AppState::try_read(cx).is_none() {
            return;
        }
        cx.spawn_in(window, async move |panel, cx| {
            let selected = cx
                .background_executor()
                .spawn(async move {
                    let path = preference_path()?;
                    let bytes = std::fs::read(path).ok()?;
                    if bytes.len() > 4096 {
                        return None;
                    }
                    serde_json::from_slice::<String>(&bytes).ok()
                })
                .await;
            let Some(id) = selected else {
                return;
            };
            let _ = panel.update_in(cx, |panel, window, cx| {
                if panel.selection_revision.load(Ordering::Acquire) != 0
                    || panel.editor.is_dirty()
                    || panel.locked()
                {
                    return;
                }
                let definition = AppState::try_read(cx)
                    .and_then(|state| state.macro_config().library.get(&id))
                    .cloned();
                if let Some(definition) = definition {
                    panel.load(Some(id), definition, window, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn remember_selection(&self, cx: &mut Context<Self>) {
        if AppState::try_read(cx).is_none() {
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        let revision = self.selection_revision.clone();
        let current = revision.fetch_add(1, Ordering::AcqRel) + 1;
        cx.background_executor()
            .spawn(async move {
                let Ok(_guard) = WRITE_LOCK.lock() else {
                    return;
                };
                if revision.load(Ordering::Acquire) != current {
                    return;
                }
                let Some(path) = preference_path() else {
                    return;
                };
                let result = (|| {
                    let directory = path
                        .parent()
                        .ok_or_else(|| std::io::Error::other("Missing preference directory"))?;
                    std::fs::create_dir_all(directory)?;
                    let bytes = serde_json::to_vec(&id).map_err(std::io::Error::other)?;
                    std::fs::write(path, bytes)
                })();
                if let Err(error) = result {
                    tracing::warn!(%error, "could not remember the selected macro");
                }
            })
            .detach();
    }
}
