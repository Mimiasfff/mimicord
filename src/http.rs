//! Discord REST API: loading message history and sending messages.

use std::time::Duration;

use anyhow::{Result, bail};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::{Value, json};

use crate::model::Message;

const API: &str = "https://discord.com/api/v10";
pub const PAGE: usize = 50;

/// Cleans up a pasted token (quotes, spaces, optional "Bot " prefix) and asks
/// Discord what it belongs to. Returns (token, is_bot, username).
pub async fn resolve(raw: &str) -> Result<(String, bool, String)> {
    let raw = raw.trim().trim_matches('"').trim();
    let token = raw.strip_prefix("Bot ").unwrap_or(raw).trim();
    if token.is_empty() {
        bail!("No token entered.");
    }
    let (bot, name) = detect(token).await?;
    Ok((token.to_string(), bot, name))
}

/// Works out whether a token belongs to a bot or a user account by asking
/// Discord who it is. Returns (is_bot, username).
async fn detect(token: &str) -> Result<(bool, String)> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("mimicord/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .build()?;
    for as_bot in [true, false] {
        let auth = if as_bot { format!("Bot {token}") } else { token.to_string() };
        let mut value = HeaderValue::from_str(&auth)?;
        value.set_sensitive(true);
        let res = client.get(format!("{API}/users/@me")).header(AUTHORIZATION, value).send().await?;
        if res.status().is_success() {
            let me: Value = res.json().await?;
            let name = me["username"].as_str().unwrap_or("unknown").to_string();
            return Ok((me["bot"].as_bool().unwrap_or(as_bot), name));
        }
        if res.status().as_u16() != 401 {
            bail!("Discord answered {} while checking the token. Try again in a moment.", res.status());
        }
    }
    bail!("Discord rejected this token. Copy it again, without quotes or extra spaces.")
}

#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
}

impl Http {
    pub fn new(token: &str, bot: bool) -> Result<Self> {
        let auth = if bot { format!("Bot {token}") } else { token.to_string() };
        let mut value = HeaderValue::from_str(&auth)?;
        value.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, value);

        let ua = if bot {
            concat!("DiscordBot (Mimicord, ", env!("CARGO_PKG_VERSION"), ")")
        } else {
            concat!("mimicord/", env!("CARGO_PKG_VERSION"))
        };
        let client = reqwest::Client::builder()
            .user_agent(ua)
            .default_headers(headers)
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { client })
    }

    /// Sends a request, waiting and retrying when Discord rate-limits us.
    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        for _ in 0..4 {
            let Some(attempt) = req.try_clone() else { bail!("request not retryable") };
            let res = attempt.send().await?;
            let status = res.status();
            if status.as_u16() == 429 {
                let body: Value = res.json().await.unwrap_or_default();
                let wait = body["retry_after"].as_f64().unwrap_or(1.0).clamp(0.1, 30.0);
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                continue;
            }
            if !status.is_success() {
                let body = res.text().await.unwrap_or_default();
                let json = serde_json::from_str::<Value>(&body).ok();
                // Discord returns an hCaptcha challenge for clients it flags.
                // We never solve or retry it — the user must verify in Discord.
                if let Some(v) = &json
                    && (!v["captcha_key"].is_null() || !v["captcha_sitekey"].is_null())
                {
                    bail!(
                        "Discord is asking for a captcha. Open Discord (official app or discord.com) \
                         and complete the verification there, then try again. Mimicord will not retry \
                         automatically, to avoid tripping Discord's spam filter."
                    );
                }
                let msg = json.as_ref().and_then(|v| v["message"].as_str().map(str::to_string)).unwrap_or(body);
                // Account verification / restriction: stop, don't hammer it.
                if status.as_u16() == 403 && msg.to_lowercase().contains("verif") {
                    bail!("Discord has restricted this account until you verify it in the official Discord app. {msg}");
                }
                bail!("{} {msg}", status.as_u16());
            }
            return Ok(res);
        }
        bail!("rate limited, try again in a moment")
    }

    /// Up to 50 messages, newest first. `before` loads older pages.
    pub async fn messages(&self, channel_id: &str, before: Option<&str>) -> Result<Vec<Message>> {
        let mut url = format!("{API}/channels/{channel_id}/messages?limit={PAGE}");
        if let Some(b) = before {
            url.push_str("&before=");
            url.push_str(b);
        }
        Ok(self.send(self.client.get(url)).await?.json().await?)
    }

    /// Sends a message, optionally as a reply to `reply_to` (a message id).
    pub async fn send_message(&self, channel_id: &str, content: &str, reply_to: Option<&str>) -> Result<Message> {
        let url = format!("{API}/channels/{channel_id}/messages");
        let mut body = json!({ "content": content });
        if let Some(id) = reply_to {
            body["message_reference"] = json!({ "message_id": id, "fail_if_not_exists": false });
        }
        Ok(self.send(self.client.post(url).json(&body)).await?.json().await?)
    }

    /// Sends a sticker (empty message carrying one sticker id).
    pub async fn send_sticker(&self, channel_id: &str, sticker_id: &str) -> Result<Message> {
        let url = format!("{API}/channels/{channel_id}/messages");
        let body = json!({ "content": "", "sticker_ids": [sticker_id] });
        Ok(self.send(self.client.post(url).json(&body)).await?.json().await?)
    }

    pub async fn edit_message(&self, channel_id: &str, message_id: &str, content: &str) -> Result<Message> {
        let url = format!("{API}/channels/{channel_id}/messages/{message_id}");
        Ok(self.send(self.client.patch(url).json(&json!({ "content": content }))).await?.json().await?)
    }

    pub async fn delete_message(&self, channel_id: &str, message_id: &str) -> Result<()> {
        let url = format!("{API}/channels/{channel_id}/messages/{message_id}");
        self.send(self.client.delete(url)).await?;
        Ok(())
    }

    /// Adds or removes our reaction. `emoji` is a unicode emoji or `name:id`.
    pub async fn react(&self, channel_id: &str, message_id: &str, emoji: &str, add: bool) -> Result<()> {
        let url = format!("{API}/channels/{channel_id}/messages/{message_id}/reactions/{}/@me", percent_encode(emoji));
        let req = if add { self.client.put(url) } else { self.client.delete(url) };
        self.send(req).await?;
        Ok(())
    }

    /// A user's full profile (bio, pronouns, banner, mutual guilds & friends).
    /// User accounts only. Returns the raw JSON for the store to parse.
    pub async fn profile(&self, user_id: &str) -> Result<Value> {
        let url = format!(
            "{API}/users/{user_id}/profile?with_mutual_guilds=true&with_mutual_friends=true&with_mutual_friends_count=true"
        );
        Ok(self.send(self.client.get(url)).await?.json().await?)
    }

    /// The private note saved on a user (user accounts only). None if unset.
    pub async fn note(&self, user_id: &str) -> Result<Option<String>> {
        let res = self.client.get(format!("{API}/users/@me/notes/{user_id}")).send().await?;
        if res.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !res.status().is_success() {
            bail!("{}", res.status());
        }
        let v: Value = res.json().await?;
        Ok(v["note"].as_str().filter(|s| !s.is_empty()).map(str::to_string))
    }

    /// Saves (or clears, with "") the private note on a user.
    pub async fn set_note(&self, user_id: &str, note: &str) -> Result<()> {
        let url = format!("{API}/users/@me/notes/{user_id}");
        self.send(self.client.put(url).json(&json!({ "note": note }))).await?;
        Ok(())
    }

    /// Shows "… is typing" to others for ~10 seconds.
    pub async fn typing(&self, channel_id: &str) -> Result<()> {
        self.send(self.client.post(format!("{API}/channels/{channel_id}/typing"))).await?;
        Ok(())
    }

    /// Sends a message with file attachments (multipart upload).
    pub async fn send_files(
        &self,
        channel_id: &str,
        content: &str,
        files: &[(String, Vec<u8>)],
        reply_to: Option<&str>,
    ) -> Result<Message> {
        let url = format!("{API}/channels/{channel_id}/messages");
        let attachments: Vec<Value> =
            files.iter().enumerate().map(|(i, (name, _))| json!({ "id": i, "filename": name })).collect();
        let mut payload = json!({ "content": content, "attachments": attachments });
        if let Some(id) = reply_to {
            payload["message_reference"] = json!({ "message_id": id, "fail_if_not_exists": false });
        }
        let payload = payload.to_string();
        // Multipart bodies can't be cloned, so rebuild the form for each attempt.
        for _ in 0..3 {
            let mut form = reqwest::multipart::Form::new().text("payload_json", payload.clone());
            for (i, (name, bytes)) in files.iter().enumerate() {
                let part = reqwest::multipart::Part::bytes(bytes.clone()).file_name(name.clone());
                form = form.part(format!("files[{i}]"), part);
            }
            let res = self.client.post(&url).timeout(Duration::from_secs(180)).multipart(form).send().await?;
            let status = res.status();
            if status.as_u16() == 429 {
                let body: Value = res.json().await.unwrap_or_default();
                let wait = body["retry_after"].as_f64().unwrap_or(1.0).clamp(0.1, 30.0);
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                continue;
            }
            if status.as_u16() == 413 {
                bail!("file is too large for Discord");
            }
            if !status.is_success() {
                let body: Value = res.json().await.unwrap_or_default();
                bail!("{} {}", status.as_u16(), body["message"].as_str().unwrap_or("upload failed"));
            }
            return Ok(res.json().await?);
        }
        bail!("rate limited, try again in a moment")
    }

    /// The GIFs saved with the star in Discord (user accounts only).
    pub async fn favorite_gifs(&self) -> Result<Vec<FavoriteGif>> {
        let res = self.send(self.client.get(format!("{API}/users/@me/settings-proto/2"))).await?;
        let body: Value = res.json().await?;
        let Some(encoded) = body["settings"].as_str() else { return Ok(Vec::new()) };
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD.decode(encoded)?;
        let mut gifs = parse_favorite_gifs(&bytes);
        gifs.sort_by_key(|g| std::cmp::Reverse(g.order));
        Ok(gifs)
    }
}

/// Percent-encodes everything except unreserved URL characters (for emoji in paths).
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct FavoriteGif {
    /// What gets sent as the message (usually the Tenor/Giphy page URL).
    pub url: String,
    /// The media file (often .mp4, sometimes .gif).
    pub src: String,
    pub width: u32,
    pub height: u32,
    pub order: u32,
}

// --- Minimal protobuf reader for Discord's "frecency" settings blob. -------
// FrecencyUserSettings { 2: FavoriteGIFs { 1: map<string url, FavoriteGIF> } }
// FavoriteGIF { 1: format, 2: src, 3: width, 4: height, 5: order }

enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn read_varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut out = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*i)?;
        *i += 1;
        out |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(out);
        }
    }
    None
}

/// Splits a protobuf message into (field number, value) pairs. Stops quietly
/// at anything unexpected so a format change can't crash the app.
fn fields(b: &[u8]) -> Vec<(u64, Field<'_>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let Some(key) = read_varint(b, &mut i) else { break };
        let (num, wire) = (key >> 3, key & 7);
        match wire {
            0 => match read_varint(b, &mut i) {
                Some(v) => out.push((num, Field::Varint(v))),
                None => break,
            },
            1 => i += 8,
            2 => {
                let Some(len) = read_varint(b, &mut i) else { break };
                let end = i.saturating_add(len as usize);
                if end > b.len() {
                    break;
                }
                out.push((num, Field::Bytes(&b[i..end])));
                i = end;
            }
            5 => i += 4,
            _ => break,
        }
    }
    out
}

fn parse_favorite_gifs(settings: &[u8]) -> Vec<FavoriteGif> {
    let mut gifs = Vec::new();
    for (num, f) in fields(settings) {
        let (2, Field::Bytes(favorites)) = (num, f) else { continue };
        for (num, f) in fields(favorites) {
            let (1, Field::Bytes(entry)) = (num, f) else { continue };
            let mut url = String::new();
            let mut gif = FavoriteGif { url: String::new(), src: String::new(), width: 0, height: 0, order: 0 };
            for (num, f) in fields(entry) {
                match (num, f) {
                    (1, Field::Bytes(k)) => url = String::from_utf8_lossy(k).into_owned(),
                    (2, Field::Bytes(v)) => {
                        for (num, f) in fields(v) {
                            match (num, f) {
                                (2, Field::Bytes(s)) => gif.src = String::from_utf8_lossy(s).into_owned(),
                                (3, Field::Varint(w)) => gif.width = w as u32,
                                (4, Field::Varint(h)) => gif.height = h as u32,
                                (5, Field::Varint(o)) => gif.order = o as u32,
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !url.is_empty() {
                gif.url = url;
                gifs.push(gif);
            }
        }
    }
    gifs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                break;
            }
            out.push(b | 0x80);
        }
    }
    fn bytes_field(num: u64, data: &[u8], out: &mut Vec<u8>) {
        varint(num << 3 | 2, out);
        varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }
    fn varint_field(num: u64, v: u64, out: &mut Vec<u8>) {
        varint(num << 3, out);
        varint(v, out);
    }

    #[test]
    fn parses_favorite_gifs_blob() {
        let mut gif = Vec::new();
        varint_field(1, 1, &mut gif);
        bytes_field(2, b"https://media.tenor.com/abcAAAPo/cat.mp4", &mut gif);
        varint_field(3, 220, &mut gif);
        varint_field(4, 180, &mut gif);
        varint_field(5, 7, &mut gif);
        let mut entry = Vec::new();
        bytes_field(1, b"https://tenor.com/view/cat-123", &mut entry);
        bytes_field(2, &gif, &mut entry);
        let mut favorites = Vec::new();
        bytes_field(1, &entry, &mut favorites);
        let mut settings = Vec::new();
        bytes_field(1, b"\x08\x01", &mut settings); // versions (ignored)
        bytes_field(2, &favorites, &mut settings);

        let gifs = parse_favorite_gifs(&settings);
        assert_eq!(gifs.len(), 1);
        assert_eq!(gifs[0].url, "https://tenor.com/view/cat-123");
        assert_eq!(gifs[0].src, "https://media.tenor.com/abcAAAPo/cat.mp4");
        assert_eq!((gifs[0].width, gifs[0].height, gifs[0].order), (220, 180, 7));
        // Garbage must not panic.
        assert!(parse_favorite_gifs(&[0xff, 0xff, 0x02, 0x99]).is_empty());
    }
}
