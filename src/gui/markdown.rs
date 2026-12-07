#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub spoiler: bool,
    pub heading: u8,
    pub subtext: bool,
    pub quote: bool,
    pub link: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

pub fn spans(source: &str) -> Vec<Span> {
    let mut result = Vec::new();
    let mut fence = None;
    let mut quoted = false;
    for line in source.split_inclusive('\n') {
        let line_start = line.trim_start_matches(' ');
        let ticks = line_start
            .bytes()
            .take_while(|byte| *byte == b'\x60')
            .count();
        if let Some(length) = fence {
            if ticks >= length && line_start[ticks..].trim().is_empty() {
                fence = None;
                continue;
            }
            push(
                &mut result,
                line,
                &Style {
                    code: true,
                    ..Style::default()
                },
            );
            continue;
        }
        if ticks >= 3
            && line_start[ticks..]
                .trim()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+' | b'#'))
        {
            // An opening fence is only treated as a block if the message has a closing fence.
            if source.match_indices("```").count() > 1 {
                fence = Some(ticks);
                continue;
            }
        }

        let mut style = Style::default();
        let mut content = line_start;
        if let Some(rest) = content.strip_prefix(">>> ") {
            quoted = true;
            content = rest;
        }
        if let Some(rest) = content.strip_prefix("> ") {
            style.quote = true;
            content = rest;
        }
        style.quote |= quoted;
        if style.quote {
            push(&mut result, "│ ", &style);
        }
        let heading = content.bytes().take_while(|b| *b == b'#').count();
        if (1..=3).contains(&heading) && content.as_bytes().get(heading) == Some(&b' ') {
            style.heading = heading as u8;
            style.bold = true;
            content = &content[heading + 1..];
        } else if let Some(rest) = content.strip_prefix("-# ") {
            style.subtext = true;
            content = rest;
        } else if let Some(rest) = content
            .strip_prefix("- ")
            .or_else(|| content.strip_prefix("* "))
        {
            let indent = line.len().saturating_sub(line_start.len());
            if indent > 0 {
                push(&mut result, &" ".repeat(indent), &style);
            }
            push(&mut result, "• ", &style);
            content = rest;
        } else if !style.quote {
            content = line;
        }
        inline(content, &style, &mut result, 0);
    }
    result
}

fn push(result: &mut Vec<Span>, text: &str, style: &Style) {
    if text.is_empty() {
        return;
    }
    if let Some(previous) = result.last_mut().filter(|span| span.style == *style) {
        previous.text.push_str(text);
    } else {
        result.push(Span {
            text: text.to_owned(),
            style: style.clone(),
        });
    }
}

fn inline(mut source: &str, style: &Style, output: &mut Vec<Span>, depth: usize) {
    if depth >= 12 {
        push(output, source, style);
        return;
    }
    while !source.is_empty() {
        if style.link.is_none()
            && let Some(url) = bare_link(source)
        {
            let link = Style { link: Some(url.to_owned()), ..style.clone() };
            push(output, url, &link);
            source = &source[url.len()..];
            continue;
        }
        let next = source
            .find(['\\', '<', '[', '*', '_', '~', '|', '`'])
            .into_iter()
            .chain(source.find("https://").filter(|index| *index > 0))
            .chain(source.find("http://").filter(|index| *index > 0))
            .min().unwrap_or(source.len());
        if next > 0 {
            push(output, &source[..next], style);
            source = &source[next..];
            continue;
        }
        if let Some(rest) = source.strip_prefix('\\')
            && let Some(character) = rest.chars().next().filter(|ch| ch.is_ascii_punctuation())
        {
            push(output, &rest[..character.len_utf8()], style);
            source = &rest[character.len_utf8()..];
            continue;
        }
        if source.starts_with('<')
            && let Some(close) = source.find('>')
        {
            let tag = &source[1..close];
            if is_http(tag) {
                let link = Style {
                    link: Some(tag.to_owned()),
                    ..style.clone()
                };
                push(output, tag, &link);
                source = &source[close + 1..];
                continue;
            }
            if ["@", "#", ":", "a:", "t:"]
                .into_iter()
                .any(|prefix| tag.starts_with(prefix))
            {
                push(output, &source[..close + 1], style);
                source = &source[close + 1..];
                continue;
            }
        }
        if let Some(rest) = source.strip_prefix('[')
            && let Some(split) = rest.find("](")
            && let Some(end) = rest[split + 2..].find(')')
        {
            let url = &rest[split + 2..split + 2 + end];
            if is_http(url) {
                let link = Style {
                    link: Some(url.to_owned()),
                    ..style.clone()
                };
                inline(&rest[..split], &link, output, depth + 1);
                source = &rest[split + 3 + end..];
                continue;
            }
        }

        let matched = ["***", "___", "**", "__", "~~", "||", "`", "*", "_"]
            .into_iter()
            .find_map(|delimiter| {
                let rest = source.strip_prefix(delimiter)?;
                let end = matching_end(rest, delimiter)?;
                Some((delimiter, rest, end))
            });
        if let Some((delimiter, rest, end)) = matched {
            let mut nested = style.clone();
            match delimiter {
                "***" => {
                    nested.bold = true;
                    nested.italic = true;
                }
                "___" => {
                    nested.underline = true;
                    nested.italic = true;
                }
                "**" => nested.bold = true,
                "__" => nested.underline = true,
                "~~" => nested.strike = true,
                "||" => nested.spoiler = true,
                "`" => nested.code = true,
                _ => nested.italic = true,
            }
            if nested.code {
                push(output, &rest[..end], &nested);
            } else {
                inline(&rest[..end], &nested, output, depth + 1);
            }
            source = &rest[end + delimiter.len()..];
        } else {
            let count = source.chars().next().unwrap().len_utf8();
            push(output, &source[..count], style);
            source = &source[count..];
        }
    }
}

fn bare_link(source: &str) -> Option<&str> {
    if !(source.starts_with("https://") || source.starts_with("http://")) { return None; }
    let end = source.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`')).unwrap_or(source.len());
    let mut url = &source[..end];
    loop {
        let trimmed = url.trim_end_matches(['.', ',', '!', '?', ';', ':']);
        url = trimmed;
        let Some((open, close)) = [('(', ')'), ('[', ']'), ('{', '}')]
            .into_iter()
            .find(|(_, close)| url.ends_with(*close))
        else { break };
        if url.matches(close).count() <= url.matches(open).count() { break; }
        url = &url[..url.len() - close.len_utf8()];
    }
    is_http(url).then_some(url)
}

fn matching_end(text: &str, marker: &str) -> Option<usize> {
    text.match_indices(marker).find_map(|(at, _)| {
        if at == 0 || text[..at].contains('\n') {
            return None;
        }
        let prefix = &text[..at];
        let escaped = prefix.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1;
        if escaped
            || (!matches!(marker, "`" | "||")
                && (prefix.ends_with(char::is_whitespace) || text.starts_with(char::is_whitespace)))
        {
            None
        } else {
            Some(at)
        }
    })
}

fn is_http(value: &str) -> bool {
    !value.chars().any(char::is_whitespace)
        && reqwest::Url::parse(value)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
                && url.username().is_empty() && url.password().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_links_keep_balanced_parentheses_and_leave_punctuation_as_text() {
        let spans = spans("See (https://example.test/a_(b)). `https://example.test/code`");
        let links: Vec<_> = spans.iter().filter_map(|span| span.style.link.as_deref()).collect();
        assert_eq!(links, ["https://example.test/a_(b)"]);
        assert!(spans.iter().any(|span| span.text.contains("). ")));
        assert!(spans.iter().any(|span| span.style.code && span.text.contains("/code")));
        assert!(bare_link("https://someone@example.test/").is_none());
    }

    #[test]
    fn renders_quotes_lists_and_fences_as_blocks() {
        let parsed = spans("> quote\n- item\n```rs\n**literal**\n```\nplain");
        assert!(
            parsed
                .iter()
                .any(|span| span.text == "│ quote\n" && span.style.quote)
        );
        assert!(parsed.iter().any(|span| span.text.contains("• item\n")));
        assert!(
            parsed
                .iter()
                .any(|span| span.text == "**literal**\n" && span.style.code)
        );
        assert_eq!(parsed.last().unwrap().text, "plain");
    }

    #[test]
    fn preserves_nested_formatting_and_literal_code() {
        let parsed =
            spans("# Title\n__**bold**__ and `**raw**` ||hidden|| [site](https://example.com)");
        assert!(parsed[0].style.heading == 1);
        assert!(
            parsed
                .iter()
                .any(|span| span.text == "bold" && span.style.bold && span.style.underline)
        );
        assert!(
            parsed
                .iter()
                .any(|span| span.text == "**raw**" && span.style.code)
        );
        assert!(
            parsed
                .iter()
                .any(|span| span.text == "hidden" && span.style.spoiler)
        );
        assert!(
            parsed.iter().any(|span| span.text == "site"
                && span.style.link.as_deref() == Some("https://example.com"))
        );
    }
}
