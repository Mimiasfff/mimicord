use anyhow::{Context, Result};
use reqwest::Url;

pub fn supports_preview(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().rsplit_once('.').is_some_and(|(_, extension)| {
                matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "mp4" | "webm" | "ogv" | "m4v" | "mov"
                )
            })
    })
}

pub fn open(source: &str) -> Result<()> {
    anyhow::ensure!(supports_preview(source), "Unsupported video address");
    std::process::Command::new(std::env::current_exe()?)
        .args(["--video-player", source])
        .env_remove("DISCORD_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .spawn()
        .context("Could not start the video player")?;
    Ok(())
}

fn html(source: &str) -> Result<String> {
    anyhow::ensure!(supports_preview(source), "Unsupported video address");
    let source = source
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Ok(format!(
        r#"<!doctype html>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; media-src https:; style-src 'unsafe-inline'; script-src 'unsafe-inline'">
<meta name="referrer" content="no-referrer">
<title>Mimicord Video</title>
<style>
html, body {{ width: 100%; height: 100%; margin: 0; background: #121216; color: white; font-family: system-ui; }}
body {{ display: grid; place-items: center; }}
video {{ width: 100%; height: 100%; }}
p {{ position: absolute; text-align: center; padding: 16px; background: #222228; }}
</style>
<video controls autoplay playsinline preload="metadata" src="{source}" aria-label="Video player"></video>
<p id="error" hidden>Playback failed. The link may have expired or use an unsupported codec.</p>
<script>
document.querySelector('video').addEventListener('error', () => {{ document.querySelector('#error').hidden = false; }});
</script>"#
    ))
}

#[cfg(windows)]
pub fn run(source: &str) -> Result<()> {
    use winit::{
        application::ApplicationHandler,
        dpi::LogicalSize,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, EventLoop},
        window::{Window, WindowId},
    };

    struct Player {
        html: String,
        error: Option<anyhow::Error>,
        view: Option<wry::WebView>,
        window: Option<Window>,
    }

    impl ApplicationHandler for Player {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.window.is_some() {
                return;
            }
            let result = (|| -> Result<_> {
                let window = event_loop.create_window(
                    Window::default_attributes()
                        .with_title("Mimicord Video")
                        .with_inner_size(LogicalSize::new(830, 490)),
                )?;
                let view = wry::WebViewBuilder::new()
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

    let mut player = Player {
        html: html(source)?,
        error: None,
        view: None,
        window: None,
    };
    EventLoop::new()?.run_app(&mut player)?;
    player.error.map_or(Ok(()), Err)
}

#[cfg(target_os = "linux")]
pub fn run(source: &str) -> Result<()> {
    use gtk::prelude::*;
    use wry::WebViewBuilderExtUnix;

    let html = html(source)?;
    gtk::init().context("Could not initialize the video window")?;
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("Mimicord Video");
    window.set_default_size(830, 490);
    window.connect_delete_event(|_, _| {
        gtk::main_quit();
        gtk::glib::Propagation::Proceed
    });

    let _view = wry::WebViewBuilder::new()
        .with_incognito(true)
        .with_html(&html)
        .with_navigation_handler(|url| url == "about:blank")
        .build_gtk(&window)?;
    window.show_all();
    gtk::main();
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn run(_: &str) -> Result<()> {
    anyhow::bail!("The Mimicord video player is available on Windows and Linux")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_escapes_direct_video_urls() {
        assert!(supports_preview(
            "https://cdn.example.test/clip.WEBM?sig=one&size=2"
        ));
        assert!(!supports_preview(
            "https://user:secret@example.test/clip.mp4"
        ));
        assert!(!supports_preview("file:///c:/users/private.mp4"));
        assert!(!supports_preview("https://example.test/watch?id=video.mp4"));
        assert!(
            html("https://cdn.example.test/clip.mp4?sig=one&size=2")
                .unwrap()
                .contains("sig=one&amp;size=2")
        );
    }
}
