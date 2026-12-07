use serde::Deserialize;

use crate::model::{User, sf};

pub const CREATE_INVITE: u128 = 1;
pub const KICK: u128 = 1 << 1;
pub const BAN: u128 = 1 << 2;
const ADMIN: u128 = 1 << 3;
pub const CHANNELS: u128 = 1 << 4;
pub const GUILD: u128 = 1 << 5;
const VIEW_CHANNEL: u128 = 1 << 10;
pub const MESSAGES: u128 = 1 << 13;
pub const ROLES: u128 = 1 << 28;
pub const TIMEOUT: u128 = 1 << 40;

#[derive(Clone, Debug, Deserialize)]
pub struct Role {
    pub id: String,
    pub name: String,
    pub position: i64,
    pub permissions: String,
    #[serde(default)]
    pub managed: bool,
}

#[derive(Debug, Deserialize)]
pub struct Server {
    pub id: String,
    pub owner_id: String,
    pub name: String,
    pub description: Option<String>,
    pub verification_level: u8,
    pub roles: Vec<Role>,
    pub icon: Option<String>,
    pub banner: Option<String>,
    pub splash: Option<String>,
    pub vanity_url_code: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(flatten)]
    pub boosts: crate::boosts::BoostStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrandImage {
    Icon,
    Banner,
    InviteBackground,
}

impl BrandImage {
    pub const ALL: [Self; 3] = [Self::Icon, Self::Banner, Self::InviteBackground];

    pub fn field(self) -> &'static str {
        match self {
            Self::Icon => "icon",
            Self::Banner => "banner",
            Self::InviteBackground => "splash",
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::Icon => "icons",
            Self::Banner => "banners",
            Self::InviteBackground => "splashes",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Icon => "Server icon",
            Self::Banner => "Server banner",
            Self::InviteBackground => "Invite background",
        }
    }

    pub fn required_feature(self) -> Option<&'static str> {
        match self {
            Self::Icon => None,
            Self::Banner => Some("BANNER"),
            Self::InviteBackground => Some("INVITE_SPLASH"),
        }
    }

    pub fn animated(self, server: &Server) -> bool {
        match self {
            Self::Icon => server.has_feature("ANIMATED_ICON"),
            Self::Banner => server.has_feature("ANIMATED_BANNER"),
            Self::InviteBackground => false,
        }
    }

    pub fn permitted(self, server: &Server) -> bool {
        self.required_feature()
            .is_none_or(|feature| server.has_feature(feature))
    }

    pub fn hash(self, server: &Server) -> Option<&str> {
        match self {
            Self::Icon => server.icon.as_deref(),
            Self::Banner => server.banner.as_deref(),
            Self::InviteBackground => server.splash.as_deref(),
        }
    }

    pub(crate) fn image_data(
        self,
        path: &std::path::Path,
        animated: bool,
    ) -> anyhow::Result<String> {
        use anyhow::{Context, bail};
        use base64::Engine;
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .context("Could not open the selected image")?
            .take(crate::client::MAX_UPLOAD + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > crate::client::MAX_UPLOAD {
            bail!("Choose an image up to 10 MB.");
        }
        let format =
            image::guess_format(&bytes).context("Choose a valid PNG, JPEG, or eligible GIF.")?;
        let mime = match format {
            image::ImageFormat::Png => "image/png",
            image::ImageFormat::Jpeg => "image/jpeg",
            image::ImageFormat::Gif if animated => "image/gif",
            image::ImageFormat::Gif => bail!(
                "This server does not have animated uploads for {}.",
                self.label().to_ascii_lowercase()
            ),
            _ => bail!("Use a PNG or JPEG, or a GIF if Discord enables animation for this image."),
        };
        image::ImageReader::with_format(std::io::Cursor::new(&bytes), format)
            .into_dimensions()
            .context("Discord image could not be read")?;
        Ok(format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ))
    }
}

impl Server {
    pub fn has_feature(&self, feature: &str) -> bool {
        self.features.iter().any(|flag| flag == feature)
    }

    pub fn can_edit_vanity(&self, removing: bool) -> bool {
        self.has_feature("VANITY_URL")
            || (removing && self.has_feature("GUILD_WEB_PAGE_VANITY_URL"))
    }
}

pub fn vanity_code(input: &str) -> Option<&str> {
    let input = input.trim();
    let code = [
        "https://discord.gg/",
        "discord.gg/",
        "https://discord.com/invite/",
        "discord.com/invite/",
    ]
    .into_iter()
    .find_map(|prefix| input.strip_prefix(prefix))
    .map_or(input, |suffix| suffix.trim_end_matches('/'));
    ((2..=25).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
    .then_some(code)
}

#[derive(Debug, Deserialize)]
pub struct Member {
    pub roles: Vec<String>,
    pub communication_disabled_until: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Overwrite {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: u8,
    pub allow: String,
    pub deny: String,
}

#[derive(Debug, Deserialize)]
pub struct BanEntry {
    pub user: User,
    pub reason: Option<String>,
}

#[derive(Debug)]
pub struct ServerAccess {
    pub server: Server,
    pub actor: String,
    pub member: Member,
}

fn bits(value: &str) -> u128 {
    value.parse().unwrap_or(0)
}

impl ServerAccess {
    fn base(&self, member: &Member) -> u128 {
        self.server
            .roles
            .iter()
            .filter(|role| role.id == self.server.id || member.roles.contains(&role.id))
            .fold(0, |flags, role| flags | bits(&role.permissions))
    }

    pub fn allows(&self, flag: u128) -> bool {
        self.actor == self.server.owner_id || self.base(&self.member) & (ADMIN | flag) != 0
    }

    pub fn channel_allows(&self, overwrites: &[Overwrite], flag: u128) -> bool {
        let mut flags = self.base(&self.member);
        if self.actor == self.server.owner_id || flags & ADMIN != 0 {
            return true;
        }
        if let Some(everyone) = overwrites
            .iter()
            .find(|entry| entry.kind == 0 && entry.id == self.server.id)
        {
            flags = (flags & !bits(&everyone.deny)) | bits(&everyone.allow);
        }
        let (allow, deny) = overwrites
            .iter()
            .filter(|entry| entry.kind == 0 && self.member.roles.contains(&entry.id))
            .fold((0, 0), |(allow, deny), entry| {
                (allow | bits(&entry.allow), deny | bits(&entry.deny))
            });
        flags = (flags & !deny) | allow;
        if let Some(entry) = overwrites
            .iter()
            .find(|entry| entry.kind == 1 && entry.id == self.actor)
        {
            flags = (flags & !bits(&entry.deny)) | bits(&entry.allow);
        }
        flags & VIEW_CHANNEL != 0 && flags & flag == flag
    }

    fn rank(&self, member: &Member) -> (i64, std::cmp::Reverse<u64>) {
        self.server
            .roles
            .iter()
            .filter(|role| member.roles.contains(&role.id))
            .map(|role| (role.position, std::cmp::Reverse(sf(&role.id))))
            .max()
            .unwrap_or((i64::MIN, std::cmp::Reverse(u64::MAX)))
    }

    pub fn can_edit_permissions(&self, role: &Role) -> bool {
        if role.id == self.server.id { self.allows(ROLES) } else { self.can_edit_role(role) }
    }

    pub fn can_edit_role(&self, role: &Role) -> bool {
        self.allows(ROLES)
            && !role.managed
            && role.id != self.server.id
            && (self.actor == self.server.owner_id
                || self.rank(&self.member) > (role.position, std::cmp::Reverse(sf(&role.id))))
    }

    pub fn can_moderate(&self, target: &str, member: &Member, permission: u128) -> bool {
        target != self.actor
            && target != self.server.owner_id
            && self.allows(permission)
            && (permission != TIMEOUT || self.base(member) & ADMIN == 0)
            && (self.actor == self.server.owner_id || self.rank(&self.member) > self.rank(member))
    }
}

#[derive(Debug, Clone)]
pub enum ServerAction {
    RolePermissions { id: String, original: u128, value: u128 },
    ChannelOverride { channel: String, role: String, original: OverwriteBits, value: OverwriteBits },
    BoostHeader {
        show: bool,
    },
    BrandImage {
        image: BrandImage,
        file: Option<std::path::PathBuf>,
    },
    Vanity {
        code: Option<String>,
    },
    Overview {
        name: String,
        description: Option<String>,
        verification: u8,
    },
    CreateChannel {
        name: String,
        kind: u8,
    },
    RenameChannel {
        id: String,
        name: String,
    },
    CreateRole {
        name: String,
    },
    RenameRole {
        id: String,
        name: String,
    },
    Kick {
        user: String,
    },
    Ban {
        user: String,
        delete_seconds: u32,
    },
    Unban {
        user: String,
    },
    Timeout {
        user: String,
        minutes: Option<u32>,
    },
    DeleteMessage {
        channel: String,
        message: String,
        own: bool,
    },
}

impl ServerAction {
    pub fn permission(&self) -> u128 {
        match self {
            Self::Overview { .. }
            | Self::BrandImage { .. }
            | Self::Vanity { .. }
            | Self::BoostHeader { .. } => GUILD,
            Self::CreateChannel { .. } | Self::RenameChannel { .. } => CHANNELS,
            Self::CreateRole { .. } | Self::RenameRole { .. } | Self::RolePermissions { .. } | Self::ChannelOverride { .. } => ROLES,
            Self::Kick { .. } => KICK,
            Self::Ban { .. } | Self::Unban { .. } => BAN,
            Self::Timeout { .. } => TIMEOUT,
            Self::DeleteMessage { .. } => MESSAGES,
        }
    }
}

pub const VIEW_AUDIT_LOG: u128 = 1 << 7;

pub const ROLE_FLAGS: &[(&str, u128)] = &[
    ("View channels", 1 << 10), ("Send messages", 1 << 11), ("Read message history", 1 << 16),
    ("Add reactions", 1 << 6), ("Embed links", 1 << 14), ("Attach files", 1 << 15),
    ("Connect to voice", 1 << 20), ("Speak", 1 << 21), ("Manage messages", MESSAGES),
    ("Manage channels", CHANNELS), ("Manage roles", ROLES), ("View audit log", VIEW_AUDIT_LOG),
    ("Kick members", KICK), ("Ban members", BAN), ("Time out members", TIMEOUT),
    ("Manage server", GUILD), ("Administrator", ADMIN),
];
pub const CHANNEL_FLAGS: &[(&str, u128)] = &[
    ("View channel", 1 << 10), ("Send messages", 1 << 11), ("Read message history", 1 << 16),
    ("Add reactions", 1 << 6), ("Embed links", 1 << 14), ("Attach files", 1 << 15),
    ("Connect to voice", 1 << 20), ("Speak", 1 << 21), ("Manage messages", MESSAGES),
    ("Manage channel", CHANNELS), ("Manage permissions", ROLES),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverwriteBits {
    pub allow: u128,
    pub deny: u128,
}

impl OverwriteBits {
    pub fn current(channel: &crate::model::Channel, role: &str) -> Self {
        channel.permission_overwrites.iter().find(|entry| entry.kind == 0 && entry.id == role)
            .map_or(Self::default(), |entry| Self { allow: bits(&entry.allow), deny: bits(&entry.deny) })
    }

    pub fn changes(self, original: Self) -> u128 {
        (self.allow ^ original.allow) | (self.deny ^ original.deny)
    }
}

#[derive(Debug, Deserialize)]
pub struct AuditLog {
    pub audit_log_entries: Vec<AuditEntry>,
    #[serde(default)]
    pub users: Vec<User>,
}

#[derive(Debug, Deserialize)]
pub struct AuditEntry {
    pub id: String,
    pub action_type: u16,
    pub user_id: Option<String>,
    pub target_id: Option<String>,
    pub reason: Option<String>,
}

impl AuditEntry {
    pub fn label(&self) -> String {
        let action = match self.action_type {
            1 => "Updated server", 10 => "Created channel", 11 => "Updated channel", 12 => "Deleted channel",
            13 => "Created channel override", 14 => "Updated channel override", 15 => "Deleted channel override",
            20 => "Kicked member", 22 => "Banned member", 23 => "Unbanned member", 24 => "Updated member",
            25 => "Updated member roles", 30 => "Created role", 31 => "Updated role", 32 => "Deleted role",
            40 => "Created invite", 41 => "Updated invite", 42 => "Deleted invite",
            72 | 73 => "Deleted messages", 74 => "Pinned message", 75 => "Unpinned message",
            140 => "Created AutoMod rule", 141 => "Updated AutoMod rule", 142 => "Deleted AutoMod rule",
            _ => return format!("Action {}", self.action_type),
        };
        action.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn member(roles: &[&str]) -> Member {
        serde_json::from_value(json!({ "roles": roles })).unwrap()
    }

    fn access() -> ServerAccess {
        ServerAccess {
            server: serde_json::from_value(json!({
                "id":"10", "name":"Fixture", "owner_id":"1", "verification_level":1,
                "roles":[
                    {"id":"10","name":"@everyone","position":0,"permissions":VIEW_CHANNEL.to_string()},
                    {"id":"20","name":"Moderator","position":5,"permissions":(KICK | BAN | TIMEOUT | MESSAGES).to_string()},
                    {"id":"21","name":"Same rank, newer","position":5,"permissions":"0"},
                    {"id":"30","name":"Admin","position":2,"permissions":ADMIN.to_string()},
                    {"id":"40","name":"Higher","position":6,"permissions":"0"}
                ]
            })).unwrap(),
            actor: "2".into(),
            member: member(&["20"]),
        }
    }

    #[test]
    fn branding_respects_feature_flags_and_validates_vanity_links() {
        let mut server = access().server;
        assert!(BrandImage::Icon.permitted(&server));
        assert!(!BrandImage::Banner.permitted(&server));
        assert!(!BrandImage::InviteBackground.animated(&server));
        server.features = vec![
            "BANNER".into(),
            "INVITE_SPLASH".into(),
            "GUILD_WEB_PAGE_VANITY_URL".into(),
        ];
        assert!(BrandImage::Banner.permitted(&server));
        assert!(BrandImage::InviteBackground.permitted(&server));
        assert!(!BrandImage::Banner.animated(&server));
        assert!(!server.can_edit_vanity(false));
        assert!(server.can_edit_vanity(true));
        server
            .features
            .extend(["VANITY_URL".into(), "ANIMATED_BANNER".into()]);
        assert!(server.can_edit_vanity(false));
        assert!(BrandImage::Banner.animated(&server));

        assert_eq!(
            vanity_code(" https://discord.gg/camp-fire/ "),
            Some("camp-fire")
        );
        assert_eq!(
            vanity_code("discord.com/invite/camp-fire"),
            Some("camp-fire")
        );
        assert_eq!(vanity_code("x"), None);
        assert_eq!(vanity_code("bad/code"), None);
        assert_eq!(vanity_code("https://example.com/camp-fire"), None);

        let png = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/arch/icon.png");
        let data = BrandImage::Icon.image_data(&png, false).unwrap();
        assert!(data.starts_with("data:image/png;base64,"));
    }

    #[test]
    fn moderation_checks_ownership_role_order_and_admin_timeout() {
        let mut access = access();
        assert!(access.can_moderate("3", &member(&[]), KICK));
        assert!(access.can_moderate("3", &member(&["21"]), BAN));
        assert!(!access.can_moderate("1", &member(&[]), BAN));
        assert!(!access.can_moderate("2", &member(&[]), KICK));
        assert!(!access.can_moderate("3", &member(&["40"]), KICK));
        assert!(!access.can_moderate("3", &member(&["30"]), TIMEOUT));
        access.actor = "1".into();
        assert!(access.can_moderate("3", &member(&["40"]), BAN));
        assert!(!access.can_moderate("3", &member(&["30"]), TIMEOUT));
    }

    #[test]
    fn message_management_respects_channel_role_and_member_overwrites() {
        let access = access();
        let mut overwrites: Vec<Overwrite> = serde_json::from_value(json!([
            {"id":"10", "type":0, "allow":"0", "deny":MESSAGES.to_string()},
            {"id":"20", "type":0, "allow":MESSAGES.to_string(), "deny":"0"}
        ]))
        .unwrap();
        assert!(access.channel_allows(&overwrites, MESSAGES));
        overwrites.push(Overwrite {
            id: "2".into(),
            kind: 1,
            allow: "0".into(),
            deny: MESSAGES.to_string(),
        });
        assert!(!access.channel_allows(&overwrites, MESSAGES));
        overwrites[2].deny = VIEW_CHANNEL.to_string();
        assert!(!access.channel_allows(&overwrites, MESSAGES));
    }
}
