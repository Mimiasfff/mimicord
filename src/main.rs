//! Mimicord: a lightweight terminal Discord client.
//!
//! Reads DISCORD_TOKEN, or asks for the token (hidden) when it isn't set.
//! Bot and user tokens are told apart automatically.

mod app;
mod ui;

use std::io::stdout;

use anyhow::Result;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::execute;
use mimicord::client::{self, Client};
use mimicord::http;

// A single-threaded runtime is plenty for a chat client and keeps the
// thread count and memory footprint minimal.
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let raw = match std::env::var("DISCORD_TOKEN") {
        Ok(t) if !t.trim().is_empty() => t,
        _ => prompt_hidden("Paste your Discord token (it stays hidden) and press Enter: ")?,
    };
    println!("Checking token…");
    let (token, bot, name) = http::resolve(&raw).await?;
    println!("Signing in as {name} ({})…", if bot { "bot" } else { "user account" });

    let (tx, rx) = client::channel(None);
    let client = Client::start(token, bot, tx, tokio::runtime::Handle::current())?;

    let mut terminal = ratatui::init();
    let _ = execute!(stdout(), EnableBracketedPaste);
    let result = app::run(&mut terminal, client, rx).await;
    let _ = execute!(stdout(), DisableBracketedPaste);
    ratatui::restore();
    result
}

/// Reads a line without echoing it, showing a `*` per character instead.
fn prompt_hidden(prompt: &str) -> Result<String> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, read};
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    use std::io::Write;

    let mut out = stdout();
    write!(out, "{prompt}")?;
    out.flush()?;
    enable_raw_mode()?;
    let mut text = String::new();
    let outcome: Result<()> = loop {
        let ev = match read() {
            Ok(ev) => ev,
            Err(e) => break Err(e.into()),
        };
        let typed: String = match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => match k.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    break Err(anyhow::anyhow!("Cancelled."));
                }
                KeyCode::Backspace => {
                    if text.pop().is_some() {
                        let _ = write!(out, "\x08 \x08");
                        let _ = out.flush();
                    }
                    continue;
                }
                KeyCode::Char(c) => c.to_string(),
                _ => continue,
            },
            Event::Paste(s) => s,
            _ => continue,
        };
        let clean: String = typed.chars().filter(|c| !c.is_control()).collect();
        let _ = write!(out, "{}", "*".repeat(clean.chars().count()));
        let _ = out.flush();
        text.push_str(&clean);
    };
    disable_raw_mode()?;
    println!();
    outcome.map(|_| text)
}
