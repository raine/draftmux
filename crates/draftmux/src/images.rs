//! Loads the web images a preview shows, such as a README's badges, with the
//! system's curl, as updates do, so the app needs no TLS stack of its own.

use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use anyhow::{Context as _, anyhow};
use futures::future::BoxFuture;
use gpui::App;
use gpui::http_client::http::HeaderValue;
use gpui::http_client::{AsyncBody, HttpClient, Request, Response, Url};

const TIMEOUT: Duration = Duration::from_secs(30);
/// Larger images are refused.
const MAX_BYTES: u64 = 25 * 1024 * 1024;
/// Downloads at once; a README can show dozens of badges.
const MAX_RUNNING: usize = 6;

/// Lets image elements load web images. Call once at startup.
pub fn init(cx: &mut App) {
    cx.set_http_client(Arc::new(CurlClient::new()));
}

struct CurlClient {
    user_agent: HeaderValue,
    running: Arc<(Mutex<usize>, Condvar)>,
}

impl CurlClient {
    fn new() -> Self {
        let user_agent = format!("draftmux/{}", env!("CARGO_PKG_VERSION"));
        Self {
            user_agent: HeaderValue::from_str(&user_agent).expect("the version is ASCII"),
            running: Arc::default(),
        }
    }
}

impl HttpClient for CurlClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        request: Request<AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let url = request.uri().to_string();
        let user_agent = self.user_agent.to_str().unwrap_or("draftmux").to_owned();
        let running = self.running.clone();
        let (done, result) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let (count, freed) = &*running;
            let mut slots = freed
                .wait_while(count.lock().unwrap(), |running| *running >= MAX_RUNNING)
                .unwrap();
            *slots += 1;
            drop(slots);
            let response = fetch(&url, &user_agent);
            *count.lock().unwrap() -= 1;
            freed.notify_one();
            done.send(response).ok();
        });
        Box::pin(async move { result.await.context("loading an image")? })
    }
}

/// The body of `url`, an `http` or `https` URL, following redirects.
fn fetch(url: &str, user_agent: &str) -> anyhow::Result<Response<AsyncBody>> {
    let mut command = Command::new(if cfg!(target_os = "macos") {
        "/usr/bin/curl"
    } else {
        "curl"
    });
    command
        // A Markdown destination is one URL, even with brackets or braces.
        .arg("--globoff")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--proto", "=http,https", "--proto-redir", "=http,https"])
        .args(["--connect-timeout", "10"])
        .arg("--max-filesize")
        .arg(MAX_BYTES.to_string())
        .arg("--user-agent")
        .arg(user_agent)
        .arg("--")
        .arg(url);
    let mut body = Vec::new();
    draftmux_process::run_streaming("curl", command, None, TIMEOUT, None, |chunk| {
        body.extend_from_slice(chunk);
        Ok(())
    })
    .map_err(|err| anyhow!(err))
    .with_context(|| format!("loading {url}"))?;
    Ok(Response::builder()
        .status(200)
        .body(AsyncBody::from(body))?)
}
