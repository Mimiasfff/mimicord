//! Rendering. Everything is drawn from `App` state; nothing here does I/O.


use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, Focus};
use mimicord::format::{fmt_time, render_content};
use mimicord::store::{DM_ID, Store};

const NAME_COLORS: [Color; 8] = [
    Color::Cyan,
    Color::Green,
    Color::Yellow,
    Color::Magenta,
    Color::LightBlue,
    Color::LightRed,
    Color::LightCyan,
    Color::LightGreen,
];

fn dim() -> Style {
    Style::new().fg(Color::DarkGray)
}

fn block(title: String, focused: bool) -> Block<'static> {
    let border = if focused { Style::new().fg(Color::Cyan) } else { dim() };
    Block::bordered().title(title).border_style(border)
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let [body, status] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(f.area());
    let [servers, channels, main] = Layout::horizontal([
        Constraint::Length(24),
        Constraint::Length(28),
        Constraint::Min(20),
    ])
    .areas(body);
    let [messages, input] = Layout::vertical([Constraint::Min(3), Constraint::Length(3)]).areas(main);

    draw_servers(f, app, servers);
    draw_channels(f, app, channels);
    draw_messages(f, app, messages);
    draw_input(f, app, input);
    draw_status(f, app, status);
}

fn draw_servers(f: &mut Frame, app: &App, area: Rect) {
    let items: Vec<ListItem> = app
        .client
        .store
        .guilds
        .iter()
        .map(|g| {
            let (unread, mention) = app.client.store.guild_has_unread(g);
            let (marker, marker_style) = match (mention, unread) {
                (true, _) => ("@ ", Style::new().fg(Color::LightRed).add_modifier(Modifier::BOLD)),
                (_, true) => ("• ", Style::new().fg(Color::White)),
                _ => ("  ", Style::new()),
            };
            let name_style = if unread {
                Style::new().fg(Color::White).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(Color::Gray)
            };
            ListItem::new(Line::from(vec![
                Span::styled(marker, marker_style),
                Span::styled(g.name.clone(), name_style),
            ]))
        })
        .collect();

    let b = block(" Servers ".into(), app.focus == Focus::Servers);
    if items.is_empty() {
        f.render_widget(Paragraph::new(Span::styled(" Connecting…", dim())).block(b), area);
        return;
    }
    let list = List::new(items).block(b).highlight_style(Style::new().bg(Color::DarkGray));
    let mut state = ListState::default().with_selected(Some(app.guild_idx));
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_channels(f: &mut Frame, app: &App, area: Rect) {
    let guild = app.client.store.guilds.get(app.guild_idx);
    let is_dm = guild.is_some_and(|g| g.id == DM_ID);
    let title = guild.map(|g| format!(" {} ", g.name)).unwrap_or_else(|| " Channels ".into());

    let items: Vec<ListItem> = app
        .current_channels()
        .iter()
        .map(|c| {
            let unread = app.client.store.unread.contains(&c.id);
            let mention = app.client.store.mentioned.contains(&c.id);
            let is_open = app.client.open.as_deref() == Some(c.id.as_str());
            let mut style = if is_open {
                Style::new().fg(Color::Cyan)
            } else if unread {
                Style::new().fg(Color::White)
            } else {
                Style::new().fg(Color::Gray)
            };
            if unread || is_open {
                style = style.add_modifier(Modifier::BOLD);
            }
            let prefix = if mention {
                Span::styled("@ ", Style::new().fg(Color::LightRed).add_modifier(Modifier::BOLD))
            } else if is_dm {
                Span::raw("  ")
            } else {
                Span::styled("# ", dim())
            };
            ListItem::new(Line::from(vec![prefix, Span::styled(c.label().to_string(), style)]))
        })
        .collect();

    let list = List::new(items)
        .block(block(title, app.focus == Focus::Channels))
        .highlight_style(Style::new().bg(Color::DarkGray));
    let mut state = ListState::default().with_selected(Some(app.channel_idx));
    f.render_stateful_widget(list, area, &mut state);
}

fn channel_title(store: &Store, id: &str) -> String {
    if let Some(dm) = store.guilds.first().and_then(|g| g.channels.iter().find(|c| c.id == id)) {
        return format!(" @{} ", dm.label());
    }
    match store.channel_names.get(id) {
        Some(name) => format!(" #{name} "),
        None => " Messages ".into(),
    }
}

fn draw_messages(f: &mut Frame, app: &mut App, area: Rect) {
    let mut title = match &app.client.open {
        Some(id) => channel_title(&app.client.store, id),
        None => " Messages ".into(),
    };
    if app.scroll > 0 {
        title.push_str("(scrolled, End/PgDn to return) ");
    }
    let b = block(title, app.focus == Focus::Messages);
    let inner = b.inner(area);
    f.render_widget(b, area);

    let width = inner.width as usize;
    let height = inner.height as usize;
    app.page_height = height.saturating_sub(2);

    let Some(cid) = app.client.open.clone() else {
        app.max_scroll = 0;
        let hint = vec![
            Line::default(),
            Line::styled("  Pick a server and channel on the left.", dim()),
            Line::styled("  Tab switches panes, ↑/↓ moves, Enter opens.", dim()),
        ];
        f.render_widget(Paragraph::new(hint), inner);
        return;
    };

    let mut lines = build_lines(app, &cid, width);
    let total = lines.len();
    app.max_scroll = total.saturating_sub(height);
    app.scroll = app.scroll.min(app.max_scroll);
    let end = total - app.scroll;
    let start = end.saturating_sub(height);

    let mut out = vec![Line::default(); height.saturating_sub(end - start)];
    out.extend(lines.drain(start..end));
    f.render_widget(Paragraph::new(out), inner);
}

fn build_lines(app: &App, cid: &str, width: usize) -> Vec<Line<'static>> {
    let store = &app.client.store;
    let loading = app.client.loading.contains(cid);
    let mut lines: Vec<Line<'static>> = Vec::new();

    let Some(msgs) = store.messages.get(cid) else {
        let text = if loading { "  Loading…" } else { "  No messages loaded." };
        lines.push(Line::styled(text, dim()));
        return lines;
    };

    if store.exhausted.contains(cid) {
        lines.push(Line::styled("── start of conversation ──", dim()));
    } else if loading {
        lines.push(Line::styled("  Loading older messages…", dim()));
    } else {
        lines.push(Line::styled("  ↑ scroll up for older messages", dim()));
    }

    let me = store.my_id();
    let mut prev_author: Option<&str> = None;
    let mut wrapped = Vec::new();
    for m in msgs {
        if prev_author != Some(m.author.id.as_str()) {
            lines.push(Line::default());
            let color = if Some(m.author.id.as_str()) == me {
                Color::White
            } else {
                NAME_COLORS[(mimicord::model::sf(&m.author.id) % NAME_COLORS.len() as u64) as usize]
            };
            lines.push(Line::from(vec![
                Span::styled(m.author.display().to_string(), Style::new().fg(color).add_modifier(Modifier::BOLD)),
                Span::styled(format!("  {}", fmt_time(&m.timestamp)), dim()),
            ]));
            prev_author = Some(m.author.id.as_str());
        }

        wrapped.clear();
        wrap_into(&render_content(m, store), width, &mut wrapped);
        lines.extend(wrapped.drain(..).map(Line::from));

        for a in &m.attachments {
            lines.push(Line::styled(format!("[file] {}", a.filename), Style::new().fg(Color::LightBlue)));
        }
        if !m.embeds.is_empty() && m.content.is_empty() {
            lines.push(Line::styled("[embed]", dim()));
        }
        if !m.sticker_items.is_empty() {
            lines.push(Line::styled("[sticker]", dim()));
        }
        if let Some(poll) = &m.poll {
            lines.push(Line::styled(format!("[poll] {}", poll.question.text.as_deref().unwrap_or("Poll")), dim()));
            for answer in &poll.answers {
                lines.push(Line::styled(format!("  • {}", answer.poll_media.text.as_deref().unwrap_or("Emoji answer")), dim()));
            }
        }
    }
    lines
}

/// Word-wraps `text` to `width` display columns (handles wide characters).
fn wrap_into(text: &str, width: usize, out: &mut Vec<String>) {
    let width = width.max(1);
    for raw in text.split('\n') {
        let mut cur = String::new();
        let mut cur_w = 0;
        for word in raw.split(' ') {
            let ww = word.width();
            let sep = usize::from(!cur.is_empty());
            if cur_w + sep + ww <= width {
                if sep == 1 {
                    cur.push(' ');
                }
                cur.push_str(word);
                cur_w += sep + ww;
                continue;
            }
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                cur_w = 0;
            }
            if ww <= width {
                cur.push_str(word);
                cur_w = ww;
            } else {
                for ch in word.chars() {
                    let cw = ch.width().unwrap_or(0);
                    if cur_w + cw > width {
                        out.push(std::mem::take(&mut cur));
                        cur_w = 0;
                    }
                    cur.push(ch);
                    cur_w += cw;
                }
            }
        }
        out.push(cur);
    }
}

fn draw_input(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Input;
    let b = block(" Message ".into(), focused);
    let inner = b.inner(area);
    f.render_widget(b, area);

    if app.input.is_empty() && !focused {
        let hint = if app.client.open.is_some() { "Press Tab to move here and type…" } else { "Open a channel to start chatting" };
        f.render_widget(Paragraph::new(Span::styled(hint, dim())), inner);
        return;
    }

    // Show newlines as ↵ and scroll horizontally to keep the cursor visible.
    let display: Vec<char> = app.input.chars().map(|c| if c == '\n' { '↵' } else { c }).collect();
    let w = |cs: &[char]| cs.iter().map(|c| c.width().unwrap_or(0)).sum::<usize>();
    let cursor_col = w(&display[..app.cursor.min(display.len())]);
    let avail = (inner.width as usize).saturating_sub(1);
    let mut skip = 0;
    let mut skipped_w = 0;
    while cursor_col - skipped_w > avail && skip < display.len() {
        skipped_w += display[skip].width().unwrap_or(0);
        skip += 1;
    }
    let visible: String = display[skip..].iter().collect();
    f.render_widget(Paragraph::new(visible), inner);
    if focused {
        f.set_cursor_position((inner.x + (cursor_col - skipped_w) as u16, inner.y));
    }
}

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let conn_color = if app.client.conn.starts_with("Connected") { Color::Green } else { Color::Yellow };
    let mut spans = vec![Span::styled(format!(" {} ", app.client.conn), Style::new().fg(Color::Black).bg(conn_color))];
    if !app.client.status.is_empty() {
        spans.push(Span::raw(format!(" {}", app.client.status)));
    }
    spans.push(Span::styled("  Tab: panes · Enter: open/send · PgUp/PgDn: scroll · Ctrl+C: quit", dim()));
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_words_and_long_runs() {
        let mut out = Vec::new();
        wrap_into("hello world foo", 11, &mut out);
        assert_eq!(out, ["hello world", "foo"]);
        out.clear();
        wrap_into("abcdefghij", 4, &mut out);
        assert_eq!(out, ["abcd", "efgh", "ij"]);
        out.clear();
        wrap_into("a\nb", 10, &mut out);
        assert_eq!(out, ["a", "b"]);
    }
}
