//! Runs the bundled Call Lab in an isolated Chromium app window on Linux.

use std::process::{Child, Command};

use anyhow::{Context, Result};
use tempfile::TempDir;

#[derive(Default)]
pub struct CallWindow(Option<CallSession>);

struct CallSession {
    browser: Child,
    _files: TempDir,
}

impl CallWindow {
    pub fn open(&mut self) {
        if let Err(error) = self.start() {
            show_error(&error);
        }
    }

    fn start(&mut self) -> Result<()> {
        if let Some(session) = &mut self.0
            && session.browser.try_wait()?.is_none()
        {
            return Ok(());
        }

        let files = tempfile::Builder::new().prefix("mimicord-call-").tempdir()?;
        let page = files.path().join("call.html");
        std::fs::write(&page, call_page())?;
        let url = url::Url::from_file_path(page)
            .map_err(|_| anyhow::anyhow!("Invalid path for the bundled call page"))?;
        let mut profile = std::ffi::OsString::from("--user-data-dir=");
        profile.push(files.path().join("chromium"));
        let browser = Command::new("chromium")
            .arg(format!("--app={url}"))
            .arg(profile)
            .args(["--no-first-run", "--no-default-browser-check", "--disable-background-mode"])
            .env_remove("DISCORD_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .spawn()
            .context("Could not launch Chromium for the Linux Call Lab")?;
        self.0 = Some(CallSession { browser, _files: files });
        Ok(())
    }

    pub fn close(&mut self) {
        if let Some(mut session) = self.0.take() {
            let _ = session.browser.kill();
            let _ = session.browser.wait();
        }
    }
}

impl Drop for CallWindow {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn run() {
    let result = (|| -> Result<()> {
        let mut window = CallWindow::default();
        window.start()?;
        if let Some(session) = &mut window.0 {
            let status = session.browser.wait()?;
            anyhow::ensure!(status.success(), "The call window exited with {status}");
        }
        Ok(())
    })();
    if let Err(error) = result {
        show_error(&error);
    }
}

fn show_error(error: &anyhow::Error) {
    eprintln!("Could not open the Call Lab: {error:#}");
    rfd::MessageDialog::new()
        .set_title("Mimicord Call Lab")
        .set_description(format!("Could not open the Call Lab. {error:#}"))
        .show();
}

fn call_page() -> String {
    let mut page = include_str!("call_lab/index.html").replace(
        r#"<link rel="stylesheet" href="call.css">"#,
        concat!(
            r#"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-mimicord-call'; style-src 'nonce-mimicord-call'; media-src blob:; base-uri 'none'; form-action 'none'">"#,
            r#"<style nonce="mimicord-call">"#,
            include_str!("call_lab/call.css"),
            "</style>"
        ),
    );
    // Run the same scripts after parsing the controls, in their original order.
    for (source, script) in [
        ("network.js", include_str!("call_lab/network.js")),
        ("peer_codes.js", include_str!("call_lab/peer_codes.js")),
        ("call.js", include_str!("call_lab/call.js")),
    ] {
        page = page.replacen(&format!(r#"<script src="{source}" defer></script>"#), "", 1);
        page = page.replacen("</body>", &format!("<script nonce=\"mimicord-call\">\n{script}\n</script>\n</body>"), 1);
    }
    page
}
