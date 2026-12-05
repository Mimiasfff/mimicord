//! Stores only credentials explicitly entered into Mimicord, through Secret Service.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

const ATTRIBUTES: [&str; 4] = ["application", "com.mimicord.desktop", "kind", "discord-login"];

pub fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let helper_exists = std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|dir| dir.join("secret-tool").is_file())
        });
        helper_exists && (bus_query("NameHasOwner", &["org.freedesktop.secrets"])
            .is_some_and(|response| response.starts_with("(true,"))
            || bus_query("ListActivatableNames", &[])
                .is_some_and(|response| response.contains("'org.freedesktop.secrets'")))
    })
}

fn bus_query(method: &str, args: &[&str]) -> Option<String> {
    let output = Command::new("gdbus")
        .args([
            "call", "--session", "--timeout", "2", "--dest", "org.freedesktop.DBus",
            "--object-path", "/org/freedesktop/DBus", "--method",
            &format!("org.freedesktop.DBus.{method}"),
        ])
        .args(args)
        .output()
        .ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn storage_note() -> &'static str {
    if available() {
        "Mimicord uses your desktop keyring to store your token."
    } else {
        "A Secret Service keyring is required to stay signed in on Linux."
    }
}

fn keyring(action: &str) -> Command {
    let mut command = Command::new("secret-tool");
    command.arg(action).env_remove("DISCORD_TOKEN").env_remove("GITHUB_TOKEN");
    command
}

pub fn save(token: &str) {
    if !available() {
        return;
    }
    let Ok(mut child) = keyring("store")
        .arg("--label=Mimicord sign-in")
        .args(ATTRIBUTES)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
    else {
        return;
    };
    let written = child.stdin.take().is_some_and(|mut input| input.write_all(token.as_bytes()).is_ok());
    if !written {
        let _ = child.kill();
    }
    let _ = child.wait();
}

pub fn load() -> Option<String> {
    if !available() {
        return None;
    }
    let output = keyring("lookup").args(ATTRIBUTES).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
        .map(|token| token.trim_end_matches(['\r', '\n']).to_owned())
        .filter(|token| !token.is_empty())
}

pub fn clear() {
    if available() {
        let _ = keyring("clear").args(ATTRIBUTES).output();
    }
}
