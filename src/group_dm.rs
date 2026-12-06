use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use base64::Engine;
use serde_json::Value;

#[derive(Debug)]
pub enum GroupAction {
    Create(Vec<String>),
    Rename { channel: String, name: String },
    Icon { channel: String, file: Option<PathBuf> },
    Add { channel: String, user: String },
    Remove { channel: String, user: String },
    Leave(String),
}

impl GroupAction {
    pub fn channel(&self) -> Option<&str> {
        match self {
            Self::Create(_) => None,
            Self::Rename { channel, .. } | Self::Icon { channel, .. }
            | Self::Add { channel, .. } | Self::Remove { channel, .. } | Self::Leave(channel) => Some(channel),
        }
    }
}

pub enum GroupUpdate {
    Created(Value),
    Edited(Value),
    Recipient { channel: String, user: String, added: bool },
    Left(String),
}

pub(crate) fn icon_data(path: &Path) -> Result<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(crate::client::MAX_UPLOAD + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > crate::client::MAX_UPLOAD {
        bail!("Group icons can be up to 10 MB.");
    }
    let mime = match image::guess_format(&bytes).ok() {
        Some(image::ImageFormat::Png) => "image/png",
        Some(image::ImageFormat::Jpeg) => "image/jpeg",
        Some(image::ImageFormat::WebP) => "image/webp",
        Some(image::ImageFormat::Gif) => "image/gif",
        _ => bail!("Choose a PNG, JPEG, WebP, or GIF for the group icon."),
    };
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}
