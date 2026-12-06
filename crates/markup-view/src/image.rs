//! Images in a GitHub file's HTML and markdown, sized as GitHub's stylesheet
//! sizes them: their `width` and `height` attributes, or their own size,
//! keeping their aspect ratio and never wider than the text.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Asset, ElementId, ImageFormat, ImageSource, IntoElement, RenderImage,
    Resource, SharedString, SharedUri, Window, div, img, prelude::*, px, relative,
};
use markup::{Dimension, Image, VAlign};

/// Where a file's relative image paths lead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageBase {
    /// The file's directory, which paths are relative to.
    pub dir: PathBuf,
    /// The repository's top directory, which paths starting with `/` are
    /// relative to.
    pub root: PathBuf,
}

impl ImageBase {
    /// The base of `file`'s images, in the repository that holds it, or
    /// its directory outside one.
    pub fn for_file(file: &Path) -> Option<Self> {
        let dir = file.parent()?.to_path_buf();
        let root = dir
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .unwrap_or(&dir)
            .to_path_buf();
        Some(Self { dir, root })
    }

    /// The file `src`, a relative URL, names; `None` when it leaves the
    /// repository.
    fn resolve(&self, src: &str) -> Option<PathBuf> {
        let path = src.split(['?', '#']).next().unwrap_or_default();
        let path = percent_decode(path);
        let (mut resolved, path) = match path.strip_prefix('/') {
            Some(path) => (self.root.clone(), path.to_owned()),
            None => (self.dir.clone(), path),
        };
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if resolved == self.root || !resolved.pop() {
                        return None;
                    }
                }
                part => resolved.push(part),
            }
        }
        Some(resolved)
    }
}

/// `path` with `%XX` escapes decoded, as a browser requests it.
fn percent_decode(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut ix = 0;
    while ix < bytes.len() {
        let hex = bytes
            .get(ix + 1..ix + 3)
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[ix], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                ix += 3;
            }
            (byte, _) => {
                out.push(byte);
                ix += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What `src` loads from: a web address, or a file under `base`.
pub(crate) fn resource(src: &str, base: Option<&ImageBase>) -> Option<Resource> {
    let scheme = src
        .split_once(':')
        .map(|(scheme, _)| scheme.to_ascii_lowercase());
    match scheme.as_deref() {
        Some("http" | "https") => Some(Resource::Uri(SharedUri::from(src.to_owned()))),
        Some(scheme) if !scheme.contains('/') && scheme.len() > 1 => None,
        _ => Some(Resource::Path(base?.resolve(src)?.into())),
    }
}

/// What stands in for a picture that can't load: its alt text, or the
/// file name its `src` ends with, so the picture never vanishes.
pub(crate) fn fallback_text(alt: &str, src: &str) -> String {
    if !alt.trim().is_empty() {
        return alt.to_owned();
    }
    let path = src.split(['?', '#']).next().unwrap_or_default();
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    match name.is_empty() {
        true => src.to_owned(),
        false => percent_decode(name),
    }
}

thread_local! {
    static LOADING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `layout`, and says whether an image in it was still loading, and so
/// had no size yet.
pub(crate) fn while_loading<T>(layout: impl FnOnce() -> T) -> (T, bool) {
    let outer = LOADING.replace(false);
    let result = layout();
    let loading = LOADING.replace(outer || LOADING.get());
    (result, loading)
}

/// A decoded image and how many of its pixels make a point.
#[derive(Clone)]
pub(crate) struct Picture {
    image: Arc<RenderImage>,
    density: f32,
}

impl Picture {
    /// Its own size, in points.
    fn size(&self) -> (f32, f32) {
        let size = self.image.size(0);
        (
            size.width.0 as f32 / self.density,
            size.height.0 as f32 / self.density,
        )
    }
}

/// Loads an image from a file or, with the app's HTTP client, the web.
pub(crate) enum PictureLoader {}

impl Asset for PictureLoader {
    type Source = Resource;
    type Output = Result<Picture, SharedString>;

    fn load(source: Resource, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let client = cx.http_client();
        let svg_renderer = cx.svg_renderer();
        async move {
            let bytes = match &source {
                Resource::Path(path) => std::fs::read(path).map_err(|err| err.to_string())?,
                Resource::Uri(uri) => {
                    use futures::AsyncReadExt as _;
                    let mut response = client
                        .get(uri.as_ref(), ().into(), true)
                        .await
                        .map_err(|err| err.to_string())?;
                    if !response.status().is_success() {
                        return Err(format!("{uri}: {}", response.status()).into());
                    }
                    let mut body = Vec::new();
                    response
                        .body_mut()
                        .read_to_end(&mut body)
                        .await
                        .map_err(|err| err.to_string())?;
                    body
                }
                Resource::Embedded(_) => return Err("not a file or web image".into()),
            };
            let picture = match raster_format(&bytes) {
                Some(format) => Picture {
                    image: gpui::Image::from_bytes(format, bytes)
                        .to_image_data(svg_renderer)
                        .map_err(|err| err.to_string())?,
                    density: 1.,
                },
                None => Picture {
                    image: svg_renderer
                        .render_single_frame(&bytes, 1.)
                        .map_err(|err| err.to_string())?,
                    // The renderer draws SVGs at this many pixels per
                    // point, sharp on high density displays.
                    density: gpui::SMOOTH_SVG_SCALE_FACTOR,
                },
            };
            Ok(picture)
        }
    }
}

/// The raster format `bytes` start like; `None` for anything else, which
/// may be an SVG.
fn raster_format(bytes: &[u8]) -> Option<ImageFormat> {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    Some(match () {
        _ if starts(b"\x89PNG") => ImageFormat::Png,
        _ if starts(b"\xFF\xD8\xFF") => ImageFormat::Jpeg,
        _ if starts(b"GIF8") => ImageFormat::Gif,
        _ if starts(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => ImageFormat::Webp,
        _ if starts(b"BM") => ImageFormat::Bmp,
        _ if starts(b"II*\0") || starts(b"MM\0*") => ImageFormat::Tiff,
        _ if starts(b"\0\0\x01\0") => ImageFormat::Ico,
        _ => return None,
    })
}

/// An image span drawn as its picture, with its alt text in its place
/// when the picture can't load.
#[derive(IntoElement)]
pub(crate) struct HtmlImage {
    pub id: ElementId,
    pub resource: Option<Resource>,
    pub image: Image,
    /// Shown when the picture can't load ([`fallback_text`]).
    pub alt: SharedString,
    /// Opened on click.
    pub link: Option<SharedString>,
    pub zoom: f32,
    pub alt_color: gpui::Hsla,
    /// Space below a picture on the text's baseline.
    pub baseline_gap: gpui::Pixels,
}

impl RenderOnce for HtmlImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let loaded = match &self.resource {
            Some(resource) => window.use_asset::<PictureLoader>(resource, cx),
            None => Some(Err("no file to load".into())),
        };
        let zoom = self.zoom;
        let points = |dimension: Option<Dimension>| match dimension {
            Some(Dimension::Pixels(pixels)) => Some(px(pixels as f32 * zoom)),
            _ => None,
        };
        let (width, height) = (points(self.image.width), points(self.image.height));
        let percent = match self.image.width {
            Some(Dimension::Percent(percent)) => Some(percent as f32 / 100.),
            _ => None,
        };
        let body: AnyElement = match loaded {
            None => {
                LOADING.set(true);
                // Holds the space the attributes give until it loads.
                div()
                    .when_some(width, |this, width| this.w(width))
                    .when_some(height, |this, height| this.h(height))
                    .max_w_full()
                    .into_any_element()
            }
            Some(Err(_)) => div()
                .text_color(self.alt_color)
                .child(self.alt.clone())
                .into_any_element(),
            Some(Ok(picture)) => {
                let (own_width, own_height) = picture.size();
                let ratio = match (width, height) {
                    (Some(width), Some(height)) if height > px(0.) => width / height,
                    _ if own_height > 0. => own_width / own_height,
                    _ => 1.,
                };
                let box_width: gpui::DefiniteLength = match (percent, width, height) {
                    (Some(percent), _, _) => relative(percent),
                    (None, Some(width), _) => width.into(),
                    (None, None, Some(height)) => (height * ratio).into(),
                    (None, None, None) => px(own_width * zoom).into(),
                };
                // The box's padding, a fraction of its width, gives it the
                // picture's height when a narrow parent shrinks it.
                div()
                    .w(box_width)
                    .max_w_full()
                    .flex_none()
                    .child(
                        div().relative().w_full().pb(relative(1. / ratio)).child(
                            img(ImageSource::Render(picture.image))
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                        ),
                    )
                    .into_any_element()
            }
        };
        let body = div()
            .id(self.id)
            .flex_none()
            .max_w_full()
            .when_some(percent, |this, percent| this.w(relative(percent)))
            .map(|this| match self.image.align {
                VAlign::Top => this.self_start(),
                VAlign::Middle => this.self_center(),
                VAlign::Bottom => this.self_end(),
                VAlign::Baseline => this.self_end().mb(self.baseline_gap),
            })
            .child(body);
        match self.link {
            Some(link) => body
                .cursor_pointer()
                .on_click(move |_, _, cx| cx.open_url(&link))
                .into_any_element(),
            None => body.into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_paths_in_the_repository() {
        let base = ImageBase {
            dir: PathBuf::from("/repo/docs"),
            root: PathBuf::from("/repo"),
        };
        let path = |src| base.resolve(src);
        assert_eq!(path("a.png"), Some("/repo/docs/a.png".into()));
        assert_eq!(
            path("./img/a%20b.png?raw=true"),
            Some("/repo/docs/img/a b.png".into())
        );
        assert_eq!(path("../logo.svg"), Some("/repo/logo.svg".into()));
        assert_eq!(
            path("/assets/x.png#dark"),
            Some("/repo/assets/x.png".into())
        );
        assert_eq!(path("../../etc/passwd"), None);
    }

    #[test]
    fn loads_web_images_and_files_only() {
        let base = ImageBase {
            dir: PathBuf::from("/repo"),
            root: PathBuf::from("/repo"),
        };
        assert!(matches!(
            resource("https://img.shields.io/x.svg", Some(&base)),
            Some(Resource::Uri(_))
        ));
        assert!(matches!(
            resource("x.png", Some(&base)),
            Some(Resource::Path(_))
        ));
        assert_eq!(resource("x.png", None), None);
        assert_eq!(resource("data:image/png;base64,AA", Some(&base)), None);
        assert_eq!(resource("file:///etc/x.png", Some(&base)), None);
    }

    #[test]
    fn falls_back_to_the_alt_text_or_file_name() {
        assert_eq!(fallback_text("Logo", "a/logo.png"), "Logo");
        assert_eq!(
            fallback_text("", "docs/shot%201.png?raw=true"),
            "shot 1.png"
        );
        assert_eq!(fallback_text(" ", "https://x.io/badge/"), "badge");
    }

    #[test]
    fn tells_raster_images_from_svg() {
        assert_eq!(raster_format(b"\x89PNG\r\n"), Some(ImageFormat::Png));
        assert_eq!(
            raster_format(b"RIFF\0\0\0\0WEBPVP8"),
            Some(ImageFormat::Webp)
        );
        assert_eq!(raster_format(b"<svg xmlns=\"\"/>"), None);
    }
}
