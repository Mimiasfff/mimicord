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
    pub async fn group_dm(&self, action: crate::group_dm::GroupAction) -> Result<crate::group_dm::GroupUpdate> {
        use crate::group_dm::{GroupAction, GroupUpdate, icon_data};

        match action {
            GroupAction::Create(recipients) => {
                let response = self.send(self.client.post(format!("{API}/users/@me/channels"))
                    .json(&json!({ "recipients": recipients }))).await?;
                Ok(GroupUpdate::Created(response.json().await?))
            }
            GroupAction::Rename { channel, name } => {
                let response = self.send(self.client.patch(format!("{API}/channels/{channel}"))
                    .json(&json!({ "name": name }))).await?;
                Ok(GroupUpdate::Edited(response.json().await?))
            }
            GroupAction::Icon { channel, file } => {
                let icon = match file {
                    Some(path) => Some(tokio::task::spawn_blocking(move || icon_data(&path)).await??),
                    None => None,
                };
                let response = self.send(self.client.patch(format!("{API}/channels/{channel}"))
                    .json(&json!({ "icon": icon }))).await?;
                Ok(GroupUpdate::Edited(response.json().await?))
            }
            GroupAction::Add { channel, user } => {
                self.send(self.client.put(format!("{API}/channels/{channel}/recipients/{user}"))
                    .json(&json!({}))).await?;
                Ok(GroupUpdate::Recipient { channel, user, added: true })
            }
            GroupAction::Remove { channel, user } => {
                self.send(self.client.delete(format!("{API}/channels/{channel}/recipients/{user}"))).await?;
                Ok(GroupUpdate::Recipient { channel, user, added: false })
            }
            GroupAction::Leave(channel) => {
                self.send(self.client.delete(format!("{API}/channels/{channel}"))).await?;
                Ok(GroupUpdate::Left(channel))
            }
        }
    }

    pub async fn server_tag_choices(&self) -> Result<Vec<crate::model::ServerTagChoice>> {
        use futures_util::{StreamExt, stream};

        let guilds: Vec<Value> = self.send(self.client.get(format!("{API}/users/@me/guilds?limit=200")))
            .await?.json().await?;
        let eligible: Vec<_> = guilds.into_iter().filter_map(|guild| {
            let id = guild["id"].as_str().filter(|id| crate::model::sf(id) != 0)?;
            let flags = guild["features"].as_array()?;
            flags.iter().any(|f| matches!(f.as_str(), Some("GUILD_TAGS" | "CLAN"))).then(|| {
                (id.to_owned(), guild["name"].as_str().unwrap_or("Server").to_owned())
            })
        }).collect();
        let mut choices: Vec<_> = stream::iter(eligible.into_iter().map(|(id, name)| async move {
            let tag = match self.send(self.client.get(format!("{API}/guilds/{id}/profile"))).await {
                Ok(response) => response.json::<Value>().await.ok().and_then(|profile| {
                    profile["tag"].as_str().filter(|tag| !tag.is_empty() && tag.chars().count() <= 4)
                        .map(str::to_owned)
                }),
                Err(_) => None,
            };
            crate::model::ServerTagChoice { id, name, tag }
        })).buffer_unordered(4).collect().await;
        choices.sort_by_key(|choice| choice.name.to_lowercase());
        Ok(choices)
    }

    pub async fn set_server_identity(&self, guild: Option<&str>) -> Result<Value> {
        let body = if let Some(id) = guild {
            if crate::model::sf(id) == 0 { bail!("Unknown server"); }
            json!({ "identity_enabled": true, "identity_guild_id": id })
        } else {
            json!({ "identity_enabled": false })
        };
        Ok(self.send(self.client.put(format!("{API}/users/@me/clan")).json(&body)).await?.json().await?)
    }

    async fn preloaded_settings(&self) -> Result<Vec<u8>> {
        use base64::Engine;
        let reply: Value = self.send(self.client.get(format!("{API}/users/@me/settings-proto/1"))).await?.json().await?;
        let value = reply["settings"].as_str().ok_or_else(|| anyhow::anyhow!("Discord did not provide account settings"))?;
        Ok(base64::engine::general_purpose::STANDARD.decode(value)?)
    }


    pub async fn spotify_connection(&self) -> Result<Option<(String, bool)>> {
        #[derive(serde::Deserialize)]
        struct Connection {
            #[serde(rename = "type")]
            kind: String,
            name: String,
            #[serde(default)]
            show_activity: bool,
        }
        let connections: Vec<Connection> = self.send(self.client.get(format!("{API}/users/@me/connections")))
            .await?.json().await?;
        Ok(connections.into_iter().find(|connection| connection.kind == "spotify")
            .map(|connection| (connection.name, connection.show_activity)))
    }

    pub async fn guild_boosters(&self, guild: &str) -> Result<Vec<crate::boosts::GuildBooster>> {
        if crate::model::sf(guild) == 0 { bail!("Unknown server."); }
        Ok(self.send(self.client.get(format!("{API}/guilds/{guild}/premium/subscriptions")))
            .await?.json().await?)
    }

    pub async fn boost_slots(&self) -> Result<Vec<crate::boosts::BoostSlot>> {
        Ok(self.send(self.client.get(format!("{API}/users/@me/guilds/premium/subscription-slots")))
            .await?.json().await?)
    }

    pub async fn apply_existing_boost(&self, guild: &str, slot: &str) -> Result<()> {
        if [guild, slot].into_iter().any(|id| crate::model::sf(id) == 0) {
            bail!("Unknown server or boost.");
        }
        if !self.boost_slots().await?.iter().any(|item| item.id == slot && item.available(chrono::Utc::now())) {
            bail!("This boost is no longer available. Refresh your boosts and try again.");
        }
        self.send(self.client.put(format!("{API}/guilds/{guild}/premium/subscriptions"))
            .json(&json!({"user_premium_guild_subscription_slot_ids": [slot]}))).await?;
        Ok(())
    }

    pub async fn guild_powerups(&self, guild: &str) -> Result<Vec<crate::boosts::Powerup>> {
        if crate::model::sf(guild) == 0 { bail!("Unknown server."); }
        let (catalog, applied) = tokio::try_join!(
            self.send(self.client.get(crate::boosts::powerup_url(API, guild))),
            self.send(self.client.get(format!("{API}/guilds/{guild}/powerups"))),
        )?;
        let (catalog, applied): (Vec<Value>, Vec<Value>) = tokio::try_join!(catalog.json(), applied.json())?;
        Ok(crate::boosts::powerups(&catalog, &applied))
    }

    pub async fn change_guild_powerup(&self, guild: &str, actor: &str, sku: &str, cost: u64, remove: Option<&str>) -> Result<()> {
        let (access, perks) = tokio::try_join!(self.server_access(guild, actor), self.guild_powerups(guild))?;
        if !access.allows(crate::server_admin::GUILD) { bail!("Manage Server is required."); }
        let perk = perks.iter().find(|perk| perk.sku == sku && perk.cost == cost)
            .ok_or_else(|| anyhow::anyhow!("This perk changed. Refresh boost perks."))?;
        let url = format!("{API}/guilds/{guild}/skus/{sku}");
        let request = if let Some(id) = remove {
            if !perk.entitlements.iter().any(|entitlement| entitlement == id) {
                bail!("This perk allocation changed. Refresh boost perks.");
            }
            self.client.delete(format!("{url}?entitlement_id={id}"))
        } else {
            if perk.entitlements.len() >= perk.limit { bail!("This perk is already at its limit."); }
            self.client.post(url).json(&json!({}))
        };
        self.send(request).await?;
        Ok(())
    }

    pub async fn remove_existing_boost(&self, slot: &str, guild: &str, subscription: &str) -> Result<()> {
        if [slot, guild, subscription].into_iter().any(|id| crate::model::sf(id) == 0) {
            bail!("Unknown boost or server.");
        }
        if !self.boost_slots().await?.iter().any(|item| {
            item.id == slot && item.removable(chrono::Utc::now()).is_some_and(|boost| {
                boost.guild_id == guild && boost.id.as_deref() == Some(subscription)
            })
        }) {
            bail!("This boost assignment changed or is on cooldown. Refresh your boosts.");
        }
        self.send(self.client.delete(format!("{API}/guilds/{guild}/premium/subscriptions/{subscription}"))).await?;
        Ok(())
    }

    pub async fn server_access(&self, guild: &str, actor: &str) -> Result<crate::server_admin::ServerAccess> {
        use crate::server_admin::{Member, Server, ServerAccess};
        if [guild, actor].into_iter().any(|id| crate::model::sf(id) == 0) {
            bail!("Unknown server or account.");
        }
        let (server, member) = tokio::try_join!(
            self.send(self.client.get(format!("{API}/guilds/{guild}"))),
            self.send(self.client.get(format!("{API}/guilds/{guild}/members/{actor}")))
        )?;
        let server: Server = server.json().await?;
        if server.id != guild { bail!("Discord returned a different server."); }
        let member: Member = member.json().await?;
        Ok(ServerAccess { server, actor: actor.to_owned(), member })
    }

    pub async fn audit_log(&self, guild: &str, before: Option<&str>) -> Result<crate::server_admin::AuditLog> {
        if crate::model::sf(guild) == 0 { bail!("Unknown server."); }
        let mut url = format!("{API}/guilds/{guild}/audit-logs?limit=50");
        if let Some(before) = before.filter(|id| crate::model::sf(id) != 0) {
            url.push_str("&before=");
            url.push_str(before);
        }
        Ok(self.send(self.client.get(url)).await?.json().await?)
    }

    pub async fn server_channels(&self, guild: &str) -> Result<Vec<crate::model::Channel>> {
        if crate::model::sf(guild) == 0 { bail!("Unknown server."); }
        Ok(self.send(self.client.get(format!("{API}/guilds/{guild}/channels"))).await?.json().await?)
    }

    pub async fn server_bans(&self, guild: &str, after: Option<&str>) -> Result<Vec<crate::server_admin::BanEntry>> {
        if crate::model::sf(guild) == 0 { bail!("Unknown server."); }
        let mut url = format!("{API}/guilds/{guild}/bans?limit=50");
        if let Some(after) = after.filter(|id| crate::model::sf(id) != 0) {
            url.push_str("&after=");
            url.push_str(after);
        }
        Ok(self.send(self.client.get(url)).await?.json().await?)
    }

    pub async fn server_action(
        &self, guild: &str, actor: &str, action: crate::server_admin::ServerAction, reason: &str,
    ) -> Result<serde_json::Value> {
        use crate::server_admin::{CHANNELS, MESSAGES, Member, ServerAction};

        let access = self.server_access(guild, actor).await?;
        let permission = action.permission();
        let member_id = match &action {
            ServerAction::Kick { user } | ServerAction::Ban { user, .. } | ServerAction::Timeout { user, .. } => Some(user),
            _ => None,
        };
        if let Some(user) = member_id {
            if crate::model::sf(user) == 0 || !access.allows(permission) || actor == user || access.server.owner_id == *user {
                bail!("You cannot moderate this member.");
            }
            let member: Member = self.send(self.client.get(format!("{API}/guilds/{guild}/members/{user}"))).await?.json().await?;
            if !access.can_moderate(user, &member, permission) { bail!("This member is protected by server ownership, role hierarchy, or administrator permissions."); }
            if matches!(action, ServerAction::Timeout { minutes: None, .. }) && member.communication_disabled_until.is_none() {
                bail!("This member has no timeout to remove.");
            }
        }

        if !matches!(action, ServerAction::DeleteMessage { .. } | ServerAction::RenameChannel { .. } | ServerAction::ChannelOverride { .. })
            && !access.allows(permission)
        {
            bail!("You do not have permission for this server action.");
        }

        let get_channel = |id: String| async move {
            if crate::model::sf(&id) == 0 { bail!("Unknown channel."); }
            let channel: crate::model::Channel = serde_json::from_value(self.linked_channel(&id).await?)?;
            if channel.id != id || channel.guild_id.as_deref() != Some(guild) {
                bail!("This channel does not belong to the selected server.");
            }
            Ok::<_, anyhow::Error>(channel)
        };
        let valid_name = |name: &str, max: usize| !name.trim().is_empty()
            && name.chars().count() <= max && !name.chars().any(char::is_control);
        let request = match action {
            ServerAction::RolePermissions { id, original, value } => {
                let role = access.server.roles.iter().find(|role| role.id == id && access.can_edit_permissions(role))
                    .ok_or_else(|| anyhow::anyhow!("You cannot edit this role."))?;
                let current: u128 = role.permissions.parse()?;
                let changed = original ^ value;
                if changed == 0 || changed & (current ^ original) != 0
                    || !can_change_flags(changed, crate::server_admin::ROLE_FLAGS, |flag| access.allows(flag))
                { bail!("These permissions changed or are outside your authority. Refresh and try again."); }
                let merged = (current & !changed) | (value & changed);
                self.client.patch(format!("{API}/guilds/{guild}/roles/{id}"))
                    .json(&json!({"permissions":merged.to_string()}))
            }
            ServerAction::ChannelOverride { channel, role, original, value } => {
                use crate::server_admin::{CHANNEL_FLAGS, OverwriteBits, ROLES};
                let record = get_channel(channel.clone()).await?;
                let target = access.server.roles.iter().find(|target| target.id == role && !target.managed)
                    .ok_or_else(|| anyhow::anyhow!("This role isn’t editable."))?;
                if !access.channel_allows(&record.permission_overwrites, ROLES)
                    || (target.id != guild && !access.can_edit_role(target))
                { bail!("You cannot edit this channel’s permissions for that role."); }
                let current = OverwriteBits::current(&record, &role);
                let changed = value.changes(original);
                if changed == 0 || changed & current.changes(original) != 0 || value.allow & value.deny != 0
                    || !can_change_flags(changed, CHANNEL_FLAGS, |flag| access.allows(flag) || access.channel_allows(&record.permission_overwrites, flag))
                { bail!("These overrides changed or are outside your authority. Refresh and try again."); }
                let allow = (current.allow & !changed) | (value.allow & changed);
                let deny = (current.deny & !changed) | (value.deny & changed);
                let url = format!("{API}/channels/{channel}/permissions/{role}");
                if allow == 0 && deny == 0 { self.client.delete(url) }
                else { self.client.put(url).json(&json!({"type":0,"allow":allow.to_string(),"deny":deny.to_string()})) }
            }
            ServerAction::BoostHeader { show } => {
                self.client.patch(format!("{API}/guilds/{guild}"))
                    .json(&json!({ "premium_progress_bar_enabled": show }))
            }
            ServerAction::BrandImage { image, file } => {
                if file.is_some() && !image.permitted(&access.server) {
                    bail!("Discord has not enabled {} uploads for this server.", image.label().to_ascii_lowercase());
                }
                let data = if let Some(path) = file {
                    let animated = image.animated(&access.server);
                    Some(tokio::task::spawn_blocking(move || image.image_data(&path, animated)).await??)
                } else {
                    None
                };
                let mut body = serde_json::Map::new();
                body.insert(image.field().to_owned(), json!(data));
                self.client.patch(format!("{API}/guilds/{guild}")).json(&body)
            }
            ServerAction::Vanity { code } => {
                if !access.allows(crate::server_admin::CREATE_INVITE) || !access.server.can_edit_vanity(code.is_none()) {
                    bail!("This server or your role cannot change the vanity invite.");
                }
                let code = match code.as_deref() {
                    Some(input) => Some(crate::server_admin::vanity_code(input)
                        .ok_or_else(|| anyhow::anyhow!("Use 2–25 letters, numbers, or dashes for the vanity code."))?),
                    None => None,
                };
                self.client.patch(format!("{API}/guilds/{guild}/vanity-url")).json(&json!({ "code": code }))
            }
            ServerAction::Overview { name, description, verification } => {
                if !valid_name(&name, 100) || name.chars().count() < 2 || verification > 4
                    || description.as_ref().is_some_and(|text| text.chars().count() > 120)
                { bail!("Enter a server name of 2–100 characters and a description of up to 120 characters."); }
                let mut data = json!({ "name": name, "verification_level": verification });
                if description != access.server.description { data["description"] = json!(description); }
                self.client.patch(format!("{API}/guilds/{guild}")).json(&data)
            }
            ServerAction::CreateChannel { name, kind } => {
                if !valid_name(&name, 100) || !matches!(kind, 0 | 2 | 4) { bail!("Enter a valid channel name."); }
                self.client.post(format!("{API}/guilds/{guild}/channels")).json(&json!({ "name": name, "type": kind }))
            }
            ServerAction::RenameChannel { id, name } => {
                if !valid_name(&name, 100) { bail!("Enter a valid channel name."); }
                let channel = get_channel(id.clone()).await?;
                if !access.channel_allows(&channel.permission_overwrites, CHANNELS) { bail!("You cannot manage this channel."); }
                self.client.patch(format!("{API}/channels/{id}")).json(&json!({ "name": name }))
            }
            ServerAction::CreateRole { name } => {
                if !valid_name(&name, 100) { bail!("Enter a valid role name."); }
                self.client.post(format!("{API}/guilds/{guild}/roles")).json(&json!({ "name": name, "permissions": "0" }))
            }
            ServerAction::RenameRole { id, name } => {
                if !valid_name(&name, 100) || !access.server.roles.iter().any(|role| role.id == id && access.can_edit_role(role)) {
                    bail!("That role cannot be renamed.");
                }
                self.client.patch(format!("{API}/guilds/{guild}/roles/{id}")).json(&json!({ "name": name }))
            }
            ServerAction::Kick { user } => self.client.delete(format!("{API}/guilds/{guild}/members/{user}")),
            ServerAction::Ban { user, delete_seconds } => {
                if delete_seconds > 7 * 86_400 { bail!("A ban can remove up to seven days of messages."); }
                self.client.put(format!("{API}/guilds/{guild}/bans/{user}")).json(&json!({ "delete_message_seconds": delete_seconds }))
            }
            ServerAction::Unban { user } => {
                if crate::model::sf(&user) == 0 { bail!("Unknown user."); }
                self.client.delete(format!("{API}/guilds/{guild}/bans/{user}"))
            }
            ServerAction::Timeout { user, minutes } => {
                if minutes.is_some_and(|minutes| !(1..=40_320).contains(&minutes)) { bail!("Invalid timeout duration."); }
                let until = minutes.map(|minutes| (chrono::Utc::now() + chrono::Duration::minutes(i64::from(minutes))).to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
                self.client.patch(format!("{API}/guilds/{guild}/members/{user}")).json(&json!({ "communication_disabled_until": until }))
            }
            ServerAction::DeleteMessage { channel, message, own } => {
                if crate::model::sf(&message) == 0 { bail!("Unknown message."); }
                let record = get_channel(channel.clone()).await?;
                let parent;
                let overwrites = if matches!(record.kind, 10..=12) {
                    let id = record.parent_id.ok_or_else(|| anyhow::anyhow!("Thread parent is unknown."))?;
                    parent = get_channel(id).await?;
                    &parent.permission_overwrites
                } else {
                    &record.permission_overwrites
                };
                if !own && !access.channel_allows(overwrites, MESSAGES) { bail!("You cannot delete other members’ messages in this channel."); }
                self.client.delete(format!("{API}/channels/{channel}/messages/{message}"))
            }
        };
        let reason = reason.trim();
        let request = if reason.is_empty() { request } else {
            request.header("X-Audit-Log-Reason", percent_encode(&reason.chars().take(512).collect::<String>()))
        };
        let reply = self.send(request).await?;
        if reply.status() == reqwest::StatusCode::NO_CONTENT { return Ok(Value::Null); }
        Ok(reply.json().await?)
    }

    pub async fn read_account_status(&self) -> Result<Option<String>> {
        let settings = self.preloaded_settings().await?;
        let field = settings_status(&settings).and_then(|(_, status)| status)
            .and_then(|status| message_bytes(status, 1).flatten())
            .and_then(|wrapper| message_bytes(wrapper, 1).flatten())
            .and_then(|status| std::str::from_utf8(status).ok());
        Ok(field.filter(|status| valid_status(status)).map(str::to_owned))
    }

    pub async fn write_account_status(&self, status: &str) -> Result<()> {
        use base64::Engine;
        if !valid_status(status) { bail!("Unknown Discord status"); }
        // The API replaces an entire top-level section. Read it first, preserve
        // fields we do not own, then require the exact version that was read.
        let proto = self.preloaded_settings().await?;
        let (version, current) = settings_status(&proto).ok_or_else(|| anyhow::anyhow!("Could not read the Discord settings version"))?;
        let encoded = status_patch(current.unwrap_or_default(), status)
            .ok_or_else(|| anyhow::anyhow!("Could not preserve the existing Discord status settings"))?;
        let mut request = json!({ "settings": base64::engine::general_purpose::STANDARD.encode(encoded) });
        request["required_data_version"] = json!(version);
        let reply: Value = self.send(self.client.patch(format!("{API}/users/@me/settings-proto/1")).json(&request)).await?.json().await?;
        if reply["out_of_date"].as_bool() == Some(true) {
            bail!("Discord settings changed on another device. Choose your status again.");
        }
        Ok(())
    }

    pub async fn linked_channel(&self, channel_id: &str) -> Result<Value> {
        Ok(self.send(self.client.get(format!("{API}/channels/{channel_id}"))).await?.json().await?)
    }

    pub async fn messages_around(&self, channel_id: &str, message: &str) -> Result<Vec<Message>> {
        let url = format!("{API}/channels/{channel_id}/messages?limit={PAGE}&around={message}");
        Ok(self.send(self.client.get(url)).await?.json().await?)
    }

    pub async fn messages(&self, channel_id: &str, before: Option<&str>) -> Result<Vec<Message>> {
        let mut url = format!("{API}/channels/{channel_id}/messages?limit={PAGE}");
        if let Some(b) = before {
            url.push_str("&before=");
            url.push_str(b);
        }
        Ok(self.send(self.client.get(url)).await?.json().await?)
    }

    /// Sends a message, optionally as a reply to `reply_to` (a message id).
    pub async fn create_poll(&self, channel: &str, draft: &crate::model::PollDraft) -> Result<Message> {
        let poll = draft.payload().ok_or_else(|| anyhow::anyhow!("Check the poll question, answers, and duration."))?;
        Ok(self.send(self.client.post(format!("{API}/channels/{channel}/messages"))
            .json(&json!({"poll":poll}))).await?.json().await?)
    }

    pub async fn vote_poll(&self, channel: &str, message: &str, answers: &[u32]) -> Result<()> {
        self.send(self.client.put(format!("{API}/channels/{channel}/polls/{message}/answers/@me"))
            .json(&json!({"answer_ids":answers}))).await?;
        Ok(())
    }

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

    /// Delivers a single click. A timed-out or rejected interaction is surfaced to the UI.
    pub async fn send_interaction(&self, payload: &Value) -> Result<()> {
        let response = self.client.post(format!("{API}/interactions")).json(payload).send().await?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let details = response.json::<Value>().await.unwrap_or_default();
        if !details["captcha_key"].is_null() || !details["captcha_sitekey"].is_null() {
            bail!("Discord requires verification in its official client.");
        }
        let reason: String = details["message"].as_str().unwrap_or("Discord declined the action")
            .chars().take(180).collect();
        bail!("{status}: {reason}");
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
fn can_change_flags(bits: u128, flags: &[(&str, u128)], allowed: impl Fn(u128) -> bool) -> bool {
    let permitted = flags.iter().filter(|(_, flag)| allowed(*flag)).fold(0, |acc, (_, flag)| acc | flag);
    bits & !permitted == 0
}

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

pub(crate) fn valid_status(status: &str) -> bool {
    matches!(status, "online" | "idle" | "dnd" | "invisible")
}

// PreloadedUserSettings { 1: Versions { 3: data_version }, 11: StatusSettings }
// StatusSettings { 1: StringValue { 1: status }, 4: status_expires_at_ms, 5: status_created_at_ms }
fn next_proto_field<'a>(bytes: &'a [u8], pos: &mut usize) -> Option<(u64, Option<&'a [u8]>, Option<u64>)> {
    let tag = read_varint(bytes, pos)?;
    if tag < 8 { return None; }
    match tag & 7 {
        0 => Some((tag >> 3, None, Some(read_varint(bytes, pos)?))),
        1 | 5 => {
            let end = pos.checked_add(if tag & 7 == 1 { 8 } else { 4 })?;
            bytes.get(*pos..end)?;
            *pos = end;
            Some((tag >> 3, None, None))
        }
        2 => {
            let len = usize::try_from(read_varint(bytes, pos)?).ok()?;
            let end = pos.checked_add(len)?;
            let data = bytes.get(*pos..end)?;
            *pos = end;
            Some((tag >> 3, Some(data), None))
        }
        _ => None,
    }
}

fn message_bytes(bytes: &[u8], wanted: u64) -> Option<Option<&[u8]>> {
    let mut pos = 0;
    let mut found = None;
    while pos < bytes.len() {
        let (number, value, _) = next_proto_field(bytes, &mut pos)?;
        if number == wanted { found = Some(value?); }
    }
    Some(found)
}

fn settings_status(settings: &[u8]) -> Option<(u64, Option<&[u8]>)> {
    let versions = message_bytes(settings, 1)??;
    let mut pos = 0;
    let mut version = None;
    while pos < versions.len() {
        let (number, _, value) = next_proto_field(versions, &mut pos)?;
        if number == 3 { version = value; }
    }
    // A zero proto3 scalar is omitted from the wire format.
    Some((version.unwrap_or(0), message_bytes(settings, 11)?))
}

fn put_wire_bytes(field: u64, data: &[u8], out: &mut Vec<u8>) {
    for mut value in [field << 3 | 2, data.len() as u64] {
        while value >= 128 {
            out.push(value as u8 | 128);
            value >>= 7;
        }
        out.push(value as u8);
    }
    out.extend_from_slice(data);
}

fn status_patch(existing: &[u8], status: &str) -> Option<Vec<u8>> {
    let mut child = Vec::new();
    let mut settings = Vec::new();
    let mut pos = 0;
    while pos < existing.len() {
        let from = pos;
        let (number, ..) = next_proto_field(existing, &mut pos)?;
        if !matches!(number, 1 | 4 | 5) {
            settings.extend_from_slice(&existing[from..pos]);
        }
    }
    put_wire_bytes(1, status.as_bytes(), &mut child);
    put_wire_bytes(1, &child, &mut settings);
    let mut patch = Vec::new();
    put_wire_bytes(11, &settings, &mut patch);
    Some(patch)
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
    fn account_presence_patch_preserves_other_status_settings() {
        let mut existing = Vec::new();
        bytes_field(1, b"\x0a\x04idle", &mut existing);
        varint_field(4, 100, &mut existing);
        bytes_field(5, b"revert", &mut existing);
        let preserved_from = existing.len();
        bytes_field(2, b"\x08\x01", &mut existing);
        bytes_field(3, b"custom status", &mut existing);
        varint_field(25, 4, &mut existing);
        let mut snapshot = Vec::new();
        bytes_field(1, b"\x18\x37", &mut snapshot);
        bytes_field(11, &existing, &mut snapshot);

        let (version, status) = settings_status(&snapshot).unwrap();
        assert_eq!(version, 55);
        for label in ["online", "idle", "dnd", "invisible"] {
            let patch = status_patch(status.unwrap(), label).unwrap();
            let updated = message_bytes(&patch, 11).unwrap().unwrap();
            assert!(updated.starts_with(&existing[preserved_from..]));
            let wrapper = message_bytes(updated, 1).unwrap().unwrap();
            assert_eq!(message_bytes(wrapper, 1), Some(Some(label.as_bytes())));
            assert!(fields(updated).iter().all(|(field, _)| !matches!(field, 4 | 5)));
        }
        assert!(status_patch(&[0x1a, 0x7f], "online").is_none());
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
