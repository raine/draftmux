//! Image files and clipboard screenshots enter the same per-session queue.
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use draftmux_agent::Image;
use draftmux_ui::theme::Palette;
use gpui::{ClipboardEntry, ClipboardItem, Context, ExternalPaths, Task, div, img, prelude::*, px};
use image::ImageFormat;

use super::Chat;

pub(super) enum Source {
    Bytes(Vec<u8>),
    File(PathBuf),
}

fn image_file(path: &Path) -> bool {
    matches!(
        ImageFormat::from_path(path),
        Ok(ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Tiff
            | ImageFormat::Bmp)
    )
}

pub(super) fn files(paths: &ExternalPaths) -> impl Iterator<Item = Source> + '_ {
    paths
        .paths()
        .iter()
        .filter(|p| image_file(p))
        .cloned()
        .map(Source::File)
}

pub(super) fn pasted(item: ClipboardItem) -> Result<Vec<Source>, ClipboardItem> {
    // Finder also puts the file names on the clipboard as text.
    if !item.entries().iter().any(|entry| match entry {
        ClipboardEntry::Image(_) => true,
        ClipboardEntry::ExternalPaths(paths) => files(paths).next().is_some(),
        ClipboardEntry::String(_) => false,
    }) {
        return Err(item);
    }
    let mut sources = Vec::new();
    for entry in item.into_entries() {
        match entry {
            ClipboardEntry::Image(image) => sources.push(Source::Bytes(image.bytes)),
            ClipboardEntry::ExternalPaths(paths) => sources.extend(files(&paths)),
            ClipboardEntry::String(_) => {}
        }
    }
    Ok(sources)
}

pub(super) struct Attachment {
    pub id: usize,
    pub state: State,
}

pub(super) enum State {
    Loading {
        _task: Task<()>,
    },
    Failed(&'static str),
    Ready {
        preview: Arc<gpui::Image>,
        image: Image,
    },
}

impl Chat {
    pub(super) fn add_images(
        &mut self,
        sources: impl IntoIterator<Item = Source>,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = &self.current else { return };
        let session = self.sessions.get_mut(current).unwrap();
        for source in sources {
            // Reserve the position before decoding so large images can't
            // overtake one another or reappear after removal.
            let id = self.next_image;
            self.next_image += 1;
            let key = current.clone();
            let task = cx.spawn(async move |chat, cx| {
                let state = cx
                    .background_executor()
                    .spawn(async move { prepare(source).unwrap_or_else(State::Failed) })
                    .await;
                chat.update(cx, |chat, cx| {
                    if let Some(item) = chat
                        .sessions
                        .get_mut(&key)
                        .and_then(|s| s.images.iter_mut().find(|item| item.id == id))
                    {
                        item.state = state;
                        cx.notify();
                    }
                })
                .ok();
            });
            session.images.push(Attachment {
                id,
                state: State::Loading { _task: task },
            });
            cx.notify();
        }
    }
}

pub(super) fn previews(
    items: &[Attachment],
    palette: &Palette,
    cx: &Context<Chat>,
) -> impl IntoElement + use<> {
    div()
        .id("image-previews")
        .flex()
        .flex_wrap()
        .gap_1()
        .px_2()
        .pt_2()
        .max_h(px(132.))
        .overflow_y_scroll()
        .children(items.iter().map(|item| {
            let id = item.id;
            let preview = match &item.state {
                State::Loading { .. } => div().child("Loading image…").into_any_element(),
                State::Failed(err) => div()
                    .text_color(palette.danger)
                    .child(*err)
                    .into_any_element(),
                State::Ready { preview, .. } => img(preview.clone())
                    .size(px(48.))
                    .object_fit(gpui::ObjectFit::Contain)
                    .into_any_element(),
            };
            let remove = super::close_button(("remove-image", id), "Remove image", palette)
                .debug_selector(|| format!("remove-image-{id}"))
                .on_click(cx.listener(move |chat, _, _, cx| {
                    if let Some(session) = chat
                        .current
                        .as_ref()
                        .and_then(|key| chat.sessions.get_mut(key))
                    {
                        session.images.retain(|item| item.id != id);
                        cx.notify();
                    }
                }));
            div()
                .flex()
                .items_center()
                .gap_1()
                .p_1()
                .rounded_md()
                .bg(palette.control_hover)
                .text_size(px(11.))
                .text_color(palette.muted)
                .child(preview)
                .child(remove)
        }))
}

fn prepare(source: Source) -> Result<State, &'static str> {
    let bytes = match source {
        Source::Bytes(bytes) => bytes,
        Source::File(path) => std::fs::read(path).map_err(|_| "Can't read image")?,
    };
    let format = image::guess_format(&bytes).map_err(|_| "Unsupported image")?;
    let decoded =
        image::load_from_memory_with_format(&bytes, format).map_err(|_| "Can't decode image")?;
    let preview = Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        png(decoded.thumbnail(112, 112))?,
    ));
    // macOS screenshots can be TIFF. Send a lossless PNG for formats
    // outside the agents' common set, retaining the original resolution.
    let (format, bytes) = match format {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif => {
            (format, bytes)
        }
        _ => (ImageFormat::Png, png(decoded)?),
    };
    let image = Image {
        media_type: format.to_mime_type().into(),
        data: STANDARD.encode(bytes),
    };
    Ok(State::Ready { preview, image })
}

fn png(image: image::DynamicImage) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Cursor::new(Vec::new());
    image
        .into_rgba8()
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(|_| "Can't convert image")?;
    Ok(bytes.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiff_screenshot_becomes_a_full_size_png() {
        let pixels = image::RgbaImage::from_pixel(320, 200, image::Rgba([1, 2, 3, 255]));
        let mut bytes = Cursor::new(Vec::new());
        pixels.write_to(&mut bytes, ImageFormat::Tiff).unwrap();
        let item = gpui::Image::from_bytes(gpui::ImageFormat::Tiff, bytes.into_inner());
        let source = pasted(item.into()).ok().unwrap().pop().unwrap();
        let State::Ready { image, .. } = prepare(source).unwrap() else {
            panic!()
        };
        assert_eq!(image.media_type, "image/png");
        let png = STANDARD.decode(image.data).unwrap();
        assert_eq!(
            image::load_from_memory_with_format(&png, ImageFormat::Png)
                .unwrap()
                .into_rgba8(),
            pixels
        );
    }

    #[test]
    fn finder_image_paste_consumes_the_filename_but_other_paths_paste_as_text() {
        let item = |path: &str| ClipboardItem {
            entries: vec![
                ClipboardEntry::ExternalPaths(ExternalPaths(vec![PathBuf::from(path)].into())),
                path.to_string().into(),
            ],
        };
        assert!(matches!(
            pasted(item("photo.JPG")).ok().as_deref(),
            Some([Source::File(_)])
        ));
        assert_eq!(
            pasted(item("notes.md")).err().unwrap().text().unwrap(),
            "notes.md"
        );
    }
}
