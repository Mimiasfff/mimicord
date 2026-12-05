//! Checking for and downloading new versions from GitHub Releases. Shared by
//! the desktop app (which notices updates) and the installer/updater (which
//! applies them).
//!
//! Works with a public repo without any token. For a private repo, pass a
//! token (a fine-grained PAT with "Contents: read" on the repo); the installer
//! reads one from `%LOCALAPPDATA%\Mimicord\update.token` or `$GITHUB_TOKEN`.

use std::time::Duration;

use anyhow::{Result, bail};
use serde::Deserialize;

/// The GitHub repo releases are pulled from. Set at build time; override at
/// run time with the `MIMICORD_REPO` env var ("owner/name").
pub const DEFAULT_REPO: &str = "Mimiasfff/mimicord";

pub fn repo() -> String {
    std::env::var("MIMICORD_REPO").unwrap_or_else(|_| DEFAULT_REPO.to_string())
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Debug, Clone)]
pub struct Asset {
    pub name: String,
    pub id: u64,
    pub browser_download_url: String,
}

#[derive(Debug, Clone)]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub assets: Vec<Asset>,
    /// Release notes (Markdown), possibly empty.
    pub notes: String,
    /// The release's page on GitHub.
    pub url: String,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    id: u64,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("Mimicord-Updater/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()?)
}

fn auth(req: reqwest::RequestBuilder, token: Option<&str>) -> reqwest::RequestBuilder {
    match token {
        Some(t) if !t.is_empty() => req.header("Authorization", format!("Bearer {t}")),
        _ => req,
    }
}

/// Fetches the latest non-draft release.
pub async fn latest(token: Option<&str>) -> Result<Release> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", repo());
    let client = client()?;
    let res = auth(client.get(&url).header("Accept", "application/vnd.github+json"), token).send().await?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        bail!("No releases found for {} yet.", repo());
    }
    if res.status() == reqwest::StatusCode::UNAUTHORIZED || res.status() == reqwest::StatusCode::FORBIDDEN {
        bail!("GitHub denied access ({}). For a private repo, a read token is needed.", res.status());
    }
    if !res.status().is_success() {
        bail!("GitHub returned {} checking for updates.", res.status());
    }
    let r: ApiRelease = res.json().await?;
    if r.draft {
        bail!("The latest release is still a draft.");
    }
    let version = r.tag_name.trim_start_matches('v').to_string();
    Ok(Release {
        tag: r.tag_name,
        version,
        assets: r
            .assets
            .into_iter()
            .map(|a| Asset { name: a.name, id: a.id, browser_download_url: a.browser_download_url })
            .collect(),
        notes: r.body.unwrap_or_default(),
        url: r.html_url,
    })
}

/// Downloads an asset's bytes (works for private repos when `token` is set).
pub async fn download(asset: &Asset, token: Option<&str>) -> Result<Vec<u8>> {
    let client = client()?;
    // The asset API endpoint streams the file and honours the token for
    // private repos; the browser URL works for public ones.
    let url = format!("https://api.github.com/repos/{}/releases/assets/{}", repo(), asset.id);
    let res = auth(client.get(&url).header("Accept", "application/octet-stream"), token).send().await;
    let res = match res {
        Ok(r) if r.status().is_success() => r,
        _ => auth(client.get(&asset.browser_download_url), token).send().await?,
    };
    if !res.status().is_success() {
        bail!("Download failed with {}.", res.status());
    }
    Ok(res.bytes().await?.to_vec())
}

/// True if `tag` (e.g. "v1.2.3") is a newer version than `current` ("1.2.3").
pub fn is_newer(tag: &str, current: &str) -> bool {
    parse(tag).map(|t| parse(current).map(|c| t > c).unwrap_or(true)).unwrap_or(false)
}

fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().trim_start_matches('v');
    let mut it = v.split(['.', '-', '+']);
    let a = it.next()?.parse().ok()?;
    let b = it.next().unwrap_or("0").parse().ok()?;
    let c = it.next().unwrap_or("0").parse().ok()?;
    Some((a, b, c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison() {
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.2.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }
}
