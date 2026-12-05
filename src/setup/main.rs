//! Mimicord installer / updater.
//!
//! Double-click to install Mimicord for the current user (no admin needed):
//! it downloads the latest build from GitHub Releases into
//! `%LOCALAPPDATA%\Mimicord`, makes Start-menu and desktop shortcuts, and
//! launches the app. Run again any time to update to the newest release.
//!
//! Usage:
//!   mimicord-setup            install or update, then launch
//!   mimicord-setup --update   update in place and relaunch (used by the app)
//!   mimicord-setup --silent   no "press enter to close" prompt
//!   mimicord-setup --uninstall remove the install and shortcuts
//!
//! For a private repo, put a GitHub token (Contents: read) in
//! `%LOCALAPPDATA%\Mimicord\update.token`, or set GITHUB_TOKEN.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use mimicord::update::{self, Asset};

const GUI_EXE: &str = "mimicord-gui.exe";
const CLI_EXE: &str = "mimicord.exe";
const SETUP_EXE: &str = "mimicord-setup.exe";

fn install_dir() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA not set")?;
    Ok(PathBuf::from(base).join("Mimicord"))
}

/// A token for private-repo downloads, from file or env (optional).
fn token() -> Option<String> {
    if let Ok(dir) = install_dir()
        && let Ok(t) = std::fs::read_to_string(dir.join("update.token"))
        && !t.trim().is_empty()
    {
        return Some(t.trim().to_string());
    }
    std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.is_empty())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silent = args.iter().any(|a| a == "--silent");
    let result = run(&args);
    match &result {
        Ok(msg) => println!("\n{msg}"),
        Err(e) => eprintln!("\nSomething went wrong: {e:#}"),
    }
    // Keep the console open when double-clicked, so the user can read it.
    if !silent && !args.iter().any(|a| a == "--update") {
        print!("\nPress Enter to close…");
        let _ = std::io::stdout().flush();
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
    }
    if result.is_err() {
        std::process::exit(1);
    }
}

#[tokio::main(flavor = "current_thread")]
async fn run(args: &[String]) -> Result<String> {
    let dir = install_dir()?;
    if args.iter().any(|a| a == "--uninstall") {
        return uninstall(&dir);
    }
    let update_mode = args.iter().any(|a| a == "--update");

    println!("Mimicord {} — {}", update::current_version(), if update_mode { "updating" } else { "installer" });
    println!("Install folder: {}", dir.display());
    println!("Repo: {}\n", update::repo());

    let token = token();
    if token.is_none() {
        println!("(No token found — this works for a public repo. For a private repo, add one to update.token.)");
    }

    println!("Checking the latest release…");
    let release = update::latest(token.as_deref()).await?;
    println!("Latest release: {}", release.tag);

    let installed = std::fs::read_to_string(dir.join("version.txt")).ok().map(|s| s.trim().to_string());
    if let Some(v) = &installed
        && !update::is_newer(&release.tag, v)
        && dir.join(GUI_EXE).exists()
    {
        // Already current. If asked to update, just relaunch; otherwise done.
        if update_mode {
            launch(&dir)?;
        }
        return Ok(format!("Already up to date (v{v})."));
    }

    let asset = release
        .asset(GUI_EXE)
        .with_context(|| format!("The release has no {GUI_EXE}. Check the release's assets."))?
        .clone();

    std::fs::create_dir_all(&dir).with_context(|| format!("couldn't create {}", dir.display()))?;

    // If updating, give the running app a moment to exit so we can replace it.
    if update_mode {
        wait_for_exit(&dir.join(GUI_EXE));
    }

    println!("Downloading {} ({})…", asset.name, release.tag);
    download_to(&asset, &dir.join(GUI_EXE), token.as_deref()).await?;

    // Optional terminal build, if the release ships it.
    if let Some(cli) = release.asset(CLI_EXE).cloned() {
        println!("Downloading {}…", cli.name);
        let _ = download_to(&cli, &dir.join(CLI_EXE), token.as_deref()).await;
    }

    // Keep a copy of this updater next to the app so the app can self-update.
    copy_self(&dir.join(SETUP_EXE));

    std::fs::write(dir.join("version.txt"), &release.tag).ok();

    if !update_mode {
        make_shortcuts(&dir)?;
        println!("Created Start-menu and desktop shortcuts.");
    }

    launch(&dir)?;
    Ok(format!("Mimicord {} is installed and starting.", release.tag))
}

/// Downloads an asset to `dest`, writing to a temp file first then renaming,
/// retrying the rename if the old file is briefly still locked.
async fn download_to(asset: &Asset, dest: &Path, token: Option<&str>) -> Result<()> {
    let bytes = update::download(asset, token).await?;
    if bytes.len() < 1024 {
        bail!("downloaded file looks too small ({} bytes)", bytes.len());
    }
    let tmp = dest.with_extension("new");
    std::fs::write(&tmp, &bytes).with_context(|| format!("couldn't write {}", tmp.display()))?;
    for attempt in 0..20 {
        match std::fs::rename(&tmp, dest) {
            Ok(()) => return Ok(()),
            Err(_) if attempt < 19 => std::thread::sleep(Duration::from_millis(400)),
            Err(e) => return Err(e).with_context(|| format!("couldn't replace {}", dest.display())),
        }
    }
    Ok(())
}

/// Waits (up to ~8s) for a running exe to release its file lock.
fn wait_for_exit(exe: &Path) {
    for _ in 0..20 {
        // If we can open it for writing, it's not running.
        if std::fs::OpenOptions::new().write(true).open(exe).is_ok() || !exe.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn launch(dir: &Path) -> Result<()> {
    let exe = dir.join(GUI_EXE);
    std::process::Command::new(&exe)
        .current_dir(dir)
        .spawn()
        .with_context(|| format!("couldn't launch {}", exe.display()))?;
    Ok(())
}

fn copy_self(dest: &Path) {
    if let Ok(me) = std::env::current_exe()
        && me != dest
    {
        let _ = std::fs::copy(&me, dest);
    }
}

/// Creates Start-menu and desktop shortcuts via the Windows Script Host.
fn make_shortcuts(dir: &Path) -> Result<()> {
    let target = dir.join(GUI_EXE);
    let appdata = std::env::var_os("APPDATA").context("APPDATA not set")?;
    let start_menu =
        PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs").join("Mimicord.lnk");
    let desktop = std::env::var_os("USERPROFILE")
        .map(|u| PathBuf::from(u).join("Desktop").join("Mimicord.lnk"));

    for link in [Some(start_menu), desktop].into_iter().flatten() {
        create_shortcut(&link, &target, dir)?;
    }
    Ok(())
}

fn create_shortcut(link: &Path, target: &Path, workdir: &Path) -> Result<()> {
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{link}');\
         $s.TargetPath='{target}';$s.WorkingDirectory='{workdir}';\
         $s.IconLocation='{target},0';$s.Description='Mimicord';$s.Save()",
        link = link.display(),
        target = target.display(),
        workdir = workdir.display(),
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status();
    match status {
        Ok(s) if s.success() => Ok(()),
        _ => {
            // Non-fatal: the app still works without a shortcut.
            eprintln!("(Couldn't create the shortcut at {})", link.display());
            Ok(())
        }
    }
}

fn uninstall(dir: &Path) -> Result<String> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    if let Some(ad) = appdata {
        let _ = std::fs::remove_file(ad.join(r"Microsoft\Windows\Start Menu\Programs\Mimicord.lnk"));
    }
    if let Some(u) = std::env::var_os("USERPROFILE") {
        let _ = std::fs::remove_file(PathBuf::from(u).join("Desktop").join("Mimicord.lnk"));
    }
    // Remove installed exes and version marker, but keep user settings/token.
    for f in [GUI_EXE, CLI_EXE, "version.txt"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    Ok("Removed Mimicord's shortcuts and program files. Your settings were kept.".into())
}
