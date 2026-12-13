//! Image input for the source editor. The chat has its own attachment queue.
use std::path::Path;

use anyhow::Result;
use draftmux_chat_ui::image_input::{self, Source};
use draftmux_storage::images;
use editor::Editor;
use gpui::{Context, Div, Entity, ExternalPaths, Focusable, prelude::*};

use super::Chrome;

pub(super) fn drop_target(pane: Div, cx: &Context<Chrome>) -> Div {
    pane.on_drag_move::<ExternalPaths>(image_input::drag_move)
        .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
            let sources: Vec<_> = image_input::files(paths).collect();
            if !sources.is_empty() {
                this.editor.focus_handle(cx).focus(window, cx);
                this.insert_images(sources, cx);
            }
        }))
}

pub(super) fn install(editor: &Entity<Editor>, cx: &mut Context<Chrome>) {
    let chrome = cx.weak_entity();
    editor.update(cx, |editor, _| {
        editor.set_paste_handler(move |item, cx| {
            if chrome.upgrade()?.read(cx).image_dir().is_none() {
                return Some(item);
            }
            match image_input::pasted(item) {
                Err(item) => Some(item),
                Ok(sources) => {
                    let chrome = chrome.clone();
                    // Finish the paste action before borrowing the editor.
                    cx.defer(move |cx| {
                        chrome
                            .update(cx, |chrome, cx| chrome.insert_images(sources, cx))
                            .ok();
                    });
                    None
                }
            }
        });
    });
}

impl Chrome {
    pub(super) fn image_dir(&self) -> Option<&Path> {
        let draft = self.session.drafts().current()?;
        crate::drafts::supports_images(draft.meta.target).then_some(&draft.dir)
    }

    fn insert_images(&mut self, sources: Vec<Source>, cx: &mut Context<Self>) {
        let Some(dir) = self.image_dir().map(Path::to_owned) else {
            return;
        };
        let editor = self.editor.read(cx);
        if editor.is_read_only() {
            return;
        }
        let revision = editor.revision();
        let range = editor.selected_range();
        let work = cx.background_executor().spawn(async move {
            let result = markdown(&dir, sources);
            (dir, result)
        });
        cx.spawn(async move |chrome, cx| {
            let (dir, result) = work.await;
            chrome
                .update(cx, |chrome, cx| {
                    if chrome.image_dir() != Some(&dir) {
                        return;
                    }
                    match result {
                        Ok(text) => {
                            let editor = chrome.editor.read(cx);
                            if editor.is_read_only() || editor.revision() != revision {
                                chrome.show_error(
                                    "Draft changed while loading images. Try again.",
                                    cx,
                                );
                                return;
                            }
                            chrome
                                .editor
                                .update(cx, |editor, cx| editor.replace_range(range, &text, cx));
                        }
                        Err(err) => {
                            chrome.show_error(format!("Couldn't insert image: {err:#}"), cx)
                        }
                    }
                })
                .ok();
        })
        .detach();
    }
}

fn markdown(dir: &Path, sources: Vec<Source>) -> Result<String> {
    let mut links = Vec::new();
    for source in sources {
        let (bytes, ext) = source.file_bytes().map_err(anyhow::Error::msg)?;
        let src = images::store(dir, &bytes, ext)?;
        links.push(format!("![Image]({src})"));
    }
    Ok(links.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    #[gpui::test]
    fn image_batch_replaces_the_selection_in_one_undo_step(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAIAAAD8GO2jAAAAKklEQVR42mO4IyJCU8QwasGoBaMWjFowasGoBaMWjFowasGoBaMWDBULAJ3LED19/LmKAAAAAElFTkSuQmCC").unwrap();
        let file = dir.path().join("photo.jpg");
        std::fs::write(&file, &png).unwrap();
        let text = markdown(
            dir.path(),
            vec![Source::Bytes(png.clone()), Source::File(file)],
        )
        .unwrap();
        let sources = markup::github::image_sources(&text);
        assert_eq!(sources.len(), 2);
        assert!(sources[0].ends_with(".png"));
        let paths = images::referenced(dir.path(), &sources).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), png);
        assert!(markdown(dir.path(), vec![Source::Bytes(vec![1])]).is_err());
        cx.update(|cx| {
            let editor = cx.new(|cx| Editor::new("left selection right", cx));
            editor.update(cx, |editor, cx| {
                editor.select_range(5..14, cx);
                editor.replace_range(editor.selected_range(), &text, cx);
                assert_eq!(editor.text(), format!("left {text} right"));
                assert!(editor.undo(cx));
                assert_eq!(editor.text(), "left selection right");
                assert!(paths[0].exists());
            });
        });
    }
}
