//! Terminal front-end state, key handling and the main event loop.

use anyhow::Result;
use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use ratatui::DefaultTerminal;
use tokio::sync::mpsc::UnboundedReceiver;

use mimicord::client::{AppEvent, Client};
use mimicord::model::Channel;

use crate::ui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Servers,
    Channels,
    Messages,
    Input,
}

pub struct App {
    pub client: Client,
    pub focus: Focus,
    pub guild_idx: usize,
    pub channel_idx: usize,
    pub input: String,
    /// Cursor position in the input, as a char index.
    pub cursor: usize,
    /// Lines scrolled up from the bottom of the message view.
    pub scroll: usize,
    pub max_scroll: usize,
    pub page_height: usize,
    pub quit: bool,
}

pub async fn run(terminal: &mut DefaultTerminal, client: Client, mut rx: UnboundedReceiver<AppEvent>) -> Result<()> {
    let mut app = App {
        client,
        focus: Focus::Servers,
        guild_idx: 0,
        channel_idx: 0,
        input: String::new(),
        cursor: 0,
        scroll: 0,
        max_scroll: 0,
        page_height: 10,
        quit: false,
    };
    let mut events = EventStream::new();
    terminal.draw(|f| ui::draw(f, &mut app))?;

    loop {
        let dirty = tokio::select! {
            ev = events.next() => match ev {
                Some(Ok(ev)) => app.on_terminal(ev),
                Some(Err(e)) => return Err(e.into()),
                None => break,
            },
            Some(ev) = rx.recv() => {
                // Drain everything that's queued so a burst of events
                // causes a single redraw instead of hundreds.
                let mut dirty = app.on_event(ev);
                while let Ok(ev) = rx.try_recv() {
                    dirty |= app.on_event(ev);
                }
                dirty
            }
        };
        if app.quit {
            break;
        }
        if dirty {
            terminal.draw(|f| ui::draw(f, &mut app))?;
        }
    }
    Ok(())
}

impl App {
    pub fn current_channels(&self) -> &[Channel] {
        self.client.store.guilds.get(self.guild_idx).map(|g| g.channels.as_slice()).unwrap_or(&[])
    }

    fn selection(&self) -> (Option<String>, Option<String>) {
        let g = self.client.store.guilds.get(self.guild_idx).map(|g| g.id.clone());
        let c = self.current_channels().get(self.channel_idx).map(|c| c.id.clone());
        (g, c)
    }

    /// Keep the cursor on the same server/channel when lists re-order.
    fn restore_selection(&mut self, (g, c): (Option<String>, Option<String>)) {
        let guilds = &self.client.store.guilds;
        if let Some(i) = g.and_then(|g| guilds.iter().position(|x| x.id == g)) {
            self.guild_idx = i;
        }
        self.guild_idx = self.guild_idx.min(guilds.len().saturating_sub(1));
        if let Some(i) = c.and_then(|c| self.current_channels().iter().position(|x| x.id == c)) {
            self.channel_idx = i;
        }
        self.channel_idx = self.channel_idx.min(self.current_channels().len().saturating_sub(1));
    }

    fn on_event(&mut self, ev: AppEvent) -> bool {
        let sel = self.selection();
        let dirty = self.client.on_event(ev);
        // The terminal client has no toasts or sounds; don't let them pile up.
        self.client.notifications.clear();
        self.client.alerts.clear();
        if let Some(text) = self.client.restore_input.take()
            && self.input.is_empty()
        {
            self.cursor = text.chars().count();
            self.input = text;
        }
        self.restore_selection(sel);
        dirty
    }

    fn open_selected(&mut self) {
        let Some(id) = self.current_channels().get(self.channel_idx).map(|c| c.id.clone()) else { return };
        self.client.open_channel(&id);
        self.scroll = 0;
        self.focus = Focus::Input;
    }

    fn send(&mut self) {
        if self.client.send(&self.input) {
            self.input.clear();
            self.cursor = 0;
            self.scroll = 0;
        }
    }

    fn scroll_up(&mut self, n: usize) {
        if self.scroll >= self.max_scroll {
            self.client.fetch_older();
        }
        self.scroll = self.scroll.saturating_add(n).min(self.max_scroll);
    }

    fn scroll_down(&mut self, n: usize) {
        self.scroll = self.scroll.saturating_sub(n);
    }

    // ----------------------------------------------------------------- input

    fn on_terminal(&mut self, ev: Event) -> bool {
        match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.on_key(k),
            Event::Paste(text) => {
                self.focus = Focus::Input;
                for ch in text.chars().filter(|c| *c != '\r') {
                    self.insert_char(ch);
                }
            }
            Event::Resize(..) => {}
            _ => return false,
        }
        true
    }

    fn insert_char(&mut self, ch: char) {
        let byte = self.byte_at(self.cursor);
        self.input.insert(byte, ch);
        self.cursor += 1;
    }

    fn byte_at(&self, char_idx: usize) -> usize {
        self.input.char_indices().nth(char_idx).map(|(b, _)| b).unwrap_or(self.input.len())
    }

    fn on_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(k.code, KeyCode::Char('c') | KeyCode::Char('q')) {
            self.quit = true;
            return;
        }
        match k.code {
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Focus::Servers => Focus::Channels,
                    Focus::Channels => Focus::Messages,
                    Focus::Messages => Focus::Input,
                    Focus::Input => Focus::Servers,
                };
                return;
            }
            KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Servers => Focus::Input,
                    Focus::Channels => Focus::Servers,
                    Focus::Messages => Focus::Channels,
                    Focus::Input => Focus::Messages,
                };
                return;
            }
            KeyCode::PageUp => return self.scroll_up(self.page_height.max(1)),
            KeyCode::PageDown => return self.scroll_down(self.page_height.max(1)),
            _ => {}
        }

        match self.focus {
            Focus::Servers => match k.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.guild_idx = self.guild_idx.saturating_sub(1);
                    self.channel_idx = 0;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.guild_idx + 1 < self.client.store.guilds.len() {
                        self.guild_idx += 1;
                        self.channel_idx = 0;
                    }
                }
                KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.focus = Focus::Channels,
                _ => {}
            },
            Focus::Channels => match k.code {
                KeyCode::Up | KeyCode::Char('k') => self.channel_idx = self.channel_idx.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.channel_idx + 1 < self.current_channels().len() {
                        self.channel_idx += 1;
                    }
                }
                KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.open_selected(),
                KeyCode::Left | KeyCode::Char('h') | KeyCode::Esc => self.focus = Focus::Servers,
                _ => {}
            },
            Focus::Messages => match k.code {
                KeyCode::Up | KeyCode::Char('k') => self.scroll_up(1),
                KeyCode::Down | KeyCode::Char('j') => self.scroll_down(1),
                KeyCode::Home | KeyCode::Char('g') => self.scroll_up(usize::MAX / 2),
                KeyCode::End | KeyCode::Char('G') => self.scroll = 0,
                KeyCode::Esc => self.focus = Focus::Channels,
                KeyCode::Enter | KeyCode::Char('i') => self.focus = Focus::Input,
                _ => {}
            },
            Focus::Input => match k.code {
                KeyCode::Enter if k.modifiers.contains(KeyModifiers::SHIFT) => self.insert_char('\n'),
                KeyCode::Enter => self.send(),
                KeyCode::Esc => self.focus = Focus::Channels,
                KeyCode::Backspace if self.cursor > 0 => {
                    self.cursor -= 1;
                    let b = self.byte_at(self.cursor);
                    self.input.remove(b);
                }
                KeyCode::Delete if self.cursor < self.input.chars().count() => {
                    let b = self.byte_at(self.cursor);
                    self.input.remove(b);
                }
                KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
                KeyCode::Right => self.cursor = (self.cursor + 1).min(self.input.chars().count()),
                KeyCode::Home => self.cursor = 0,
                KeyCode::End => self.cursor = self.input.chars().count(),
                KeyCode::Up => self.scroll_up(1),
                KeyCode::Down => self.scroll_down(1),
                KeyCode::Char('u') if ctrl => {
                    self.input.clear();
                    self.cursor = 0;
                }
                KeyCode::Char(c) if !ctrl => self.insert_char(c),
                _ => {}
            },
        }
    }
}
