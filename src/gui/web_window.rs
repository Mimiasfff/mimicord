//! Serves the bundled Call Lab page and configures Windows media windows.

use anyhow::Result;
use std::borrow::Cow;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    window::{Window, WindowId},
};
use wry::WebViewBuilderExtWindows;
use wry::{WebViewBuilder, http::{Request, Response, StatusCode}};

const CALL_ORIGIN: &str = "https://mimicord-call.localhost/";
const CALL_URL: &str = "mimicord-call://localhost/";
const CALL_SCRIPT: &[u8] = include_bytes!("call_lab/call.js");
const _: () = assert!(!CALL_SCRIPT.is_empty(), "Call Lab controls must be bundled");

pub fn video(html: String) -> Result<()> {
    let mut app = MediaWindow { html, error: None, view: None, window: None };
    EventLoop::new()?.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

pub fn call_page() -> WebViewBuilder<'static> {
    let builder = WebViewBuilder::new().with_incognito(true);
        let builder = builder.with_https_scheme(true);
    builder
        .with_custom_protocol("mimicord-call".into(), |_, request| call_asset(request))
        .with_url(CALL_URL)
        .with_navigation_handler(|url| match url.as_str() {
            CALL_URL => true,
                        CALL_ORIGIN => true,
            _ => false,
        })
}

pub fn is_call_origin(uri: &wry::http::Uri) -> bool {
    uri.scheme_str() == Some("https") && uri.authority().is_some_and(|origin| origin.as_str() == "mimicord-call.localhost")
}

fn call_asset(request: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let (mime, content): (&str, &[u8]) = match (request.method().as_str(), request.uri().path_and_query().map(|path| path.as_str())) {
        ("GET", Some("/")) => ("text/html; charset=utf-8", include_bytes!("call_lab/index.html")),
        ("GET", Some("/call.css")) => ("text/css; charset=utf-8", include_bytes!("call_lab/call.css")),
        ("GET", Some("/call.js")) => ("application/javascript; charset=utf-8", CALL_SCRIPT),
        ("GET", Some("/network.js")) => ("application/javascript; charset=utf-8", include_bytes!("call_lab/network.js")),
        ("GET", Some("/peer_codes.js")) => ("application/javascript; charset=utf-8", include_bytes!("call_lab/peer_codes.js")),
        _ => return Response::builder().status(StatusCode::NOT_FOUND).body(Cow::Borrowed(b"" as &[u8])).unwrap(),
    };
    Response::builder()
        .header("Content-Type", mime)
        .header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; media-src 'self' blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
        .header("Referrer-Policy", "no-referrer")
        .header("X-Content-Type-Options", "nosniff")
        .body(Cow::Borrowed(content)).unwrap()
}

struct MediaWindow {
    html: String,
    error: Option<anyhow::Error>,
    view: Option<wry::WebView>,
    window: Option<Window>,
}

impl ApplicationHandler for MediaWindow {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let result = (|| -> Result<_> {
            let window = event_loop.create_window(Window::default_attributes()
                .with_title("Mimicord Video")
                .with_inner_size(LogicalSize::new(830, 490)))?;
            let view = WebViewBuilder::new()
                .with_incognito(true)
                .with_html(&self.html)
                .with_navigation_handler(|url| url == "about:blank")
                .build(&window)?;
            Ok((view, window))
        })();
        match result {
            Ok((view, window)) => {
                self.view = Some(view);
                self.window = Some(window);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::CloseRequested) {
            event_loop.exit();
        }
    }
}
