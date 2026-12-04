//! Updates from the releases on GitHub. Each time the explorer opens, it asks GitHub for the
//! latest release, and if that is newer it offers to download it and put it in place of the
//! running program, then to restart.

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::App;
use gpui_kit::AppContext as _;
use gpui_kit::Context;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement as _;
use gpui_kit::Render;
use gpui_kit::Styled as _;
use gpui_kit::Task;
use gpui_kit::Window;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::v_flex;
use gpui_kit::div;
use semver::Version;
use serde::Deserialize;

use crate::actions::RestartToUpdate;

const LATEST: &str = "https://api.github.com/repos/Zira3l137/vdfrs/releases/latest";
const RELEASES: &str = "https://github.com/Zira3l137/vdfrs/releases";
/// No release comes near this; a download past it is not one.
const MAX_DOWNLOAD: u64 = 256 << 20;

/// This system's download in a release, named as the release workflow names it.
const ASSET: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some("vdfrs-windows-x64.exe")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("vdfrs-linux-x64")
} else {
    None
};

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub page: String,
    /// The download for this system, if the release has one.
    pub asset: Option<Asset>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    url: String,
    size: u64,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the package version is semver")
}

fn agent(timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(timeout)
        .user_agent(concat!("vdfrs/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// The latest release, if it is newer than this program.
pub fn newer() -> Result<Option<Release>, String> {
    let release: GithubRelease = agent(Some(Duration::from_secs(20)))
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .call()
        .and_then(|mut response| response.body_mut().read_json())
        .map_err(|error| format!("cannot ask GitHub for the latest release: {error}"))?;
    Ok(offer(release, &current()))
}

fn offer(release: GithubRelease, current: &Version) -> Option<Release> {
    let version = Version::parse(release.tag_name.trim_start_matches('v')).ok()?;
    if version <= *current {
        return None;
    }
    let asset = ASSET.and_then(|name| {
        let asset = release.assets.into_iter().find(|asset| asset.name == name)?;
        Some(Asset { url: asset.browser_download_url, size: asset.size })
    });
    Some(Release { version, page: release.html_url, asset })
}

/// Downloads `asset` and puts it in place of the running program, which needs a restart to run
/// it. The download goes beside the program, so that putting it in place is a rename.
pub fn install(asset: &Asset) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| format!("cannot find vdfrs: {error}"))?;
    let download = sibling(&exe, "download");
    let result = fetch(asset, &download).and_then(|()| replace(&exe, &download));
    let _ = fs::remove_file(&download);
    result.map_err(|error| match error.kind() {
        io::ErrorKind::PermissionDenied => format!(
            "cannot write to {}; download the update from the releases page instead",
            exe.parent().unwrap_or(&exe).display()
        ),
        _ => error.to_string(),
    })
}

fn fetch(asset: &Asset, to: &Path) -> io::Result<()> {
    let mut response = agent(None).get(&asset.url).call().map_err(io::Error::other)?;
    let mut body = response.body_mut().with_config().limit(MAX_DOWNLOAD).reader();
    let mut file = fs::File::create(to)?;
    let written = io::copy(&mut body, &mut file)?;
    if written != asset.size {
        return Err(io::Error::other(format!(
            "the download stopped at {written} of {} bytes",
            asset.size
        )));
    }
    file.sync_all()
}

/// Windows does not let a running program be overwritten, but does let it be renamed, so the
/// old one steps aside first, and is deleted the next time vdfrs starts.
#[cfg(windows)]
fn replace(exe: &Path, new: &Path) -> io::Result<()> {
    let old = sibling(exe, "old");
    let _ = fs::remove_file(&old);
    fs::rename(exe, &old)?;
    fs::rename(new, exe).inspect_err(|_| {
        let _ = fs::rename(&old, exe);
    })
}

/// A running program keeps the file it was started from, so the new one can replace it.
#[cfg(not(windows))]
fn replace(exe: &Path, new: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(new, fs::Permissions::from_mode(0o755))?;
    fs::rename(new, exe)
}

fn sibling(exe: &Path, extension: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_owned();
    name.push(".");
    name.push(extension);
    exe.with_file_name(name)
}

/// Deletes what an earlier update left beside the program. The old program may still be
/// closing; then it goes the next time.
pub fn clean_up() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = fs::remove_file(sibling(&exe, "old"));
        let _ = fs::remove_file(sibling(&exe, "download"));
    }
}

/// Starts the program anew with `archives`, for after an update.
pub fn relaunch(archives: Vec<PathBuf>) -> io::Result<()> {
    std::process::Command::new(std::env::current_exe()?).args(archives).spawn().map(drop)
}

/// Asks for a newer release in the background, and offers it in a notification. Only release
/// builds ask: a build of one's own is not replaced by a download.
pub fn check(window: &mut Window, cx: &mut App) {
    if cfg!(debug_assertions) {
        return;
    }
    let handle = window.window_handle();
    let asking = cx.background_spawn(async { newer() });
    cx.spawn(async move |cx| {
        let release = match asking.await {
            Ok(Some(release)) => release,
            Ok(None) => return,
            Err(error) => {
                eprintln!("vdfrs: {error}");
                return;
            }
        };
        let _ = handle.update(cx, |_, window, cx| notify(release, window, cx));
    })
    .detach();
}

fn notify(release: Release, window: &mut Window, cx: &mut App) {
    let message = format!("vdfrs {} is out; this is {}.", release.version, current());
    let note =
        Notification::info(message).title("An update is available").action(move |_, _, cx| {
            let release = release.clone();
            Button::new("update").primary().small().label("Update…").on_click(cx.listener(
                move |note, _, window, cx| {
                    note.dismiss(window, cx);
                    open(release.clone(), window, cx);
                },
            ))
        });
    window.push_notification(note, cx);
}

enum Stage {
    Offered,
    Installing,
    Installed,
    Failed(String),
}

pub struct UpdateForm {
    release: Release,
    stage: Stage,
    _task: Option<Task<()>>,
}

impl UpdateForm {
    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(asset) = self.release.asset.clone() else { return };
        self.stage = Stage::Installing;
        let installing = cx.background_spawn(async move { install(&asset) });
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = installing.await;
            let _ = this.update(cx, |this, cx| {
                this.stage = match result {
                    Ok(()) => Stage::Installed,
                    Err(reason) => Stage::Failed(reason),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for UpdateForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let status = match &self.stage {
            Stage::Offered if self.release.asset.is_none() => {
                "There is no download for this system; the releases page has the source.".into()
            }
            Stage::Offered => String::new(),
            Stage::Installing => "Downloading and installing…".into(),
            Stage::Installed => "Installed. vdfrs runs the new version once it restarts.".into(),
            Stage::Failed(reason) => format!("The update failed: {reason}"),
        };
        let color = match self.stage {
            Stage::Failed(_) => theme.danger,
            _ => theme.muted_foreground,
        };
        v_flex()
            .gap_2()
            .child(format!("vdfrs {} is out. This is {}.", self.release.version, current()))
            .child(div().text_sm().text_color(color).child(status))
    }
}

pub fn open(release: Release, window: &mut Window, cx: &mut App) {
    let page = release.page.clone();
    let form = cx.new(|_| UpdateForm { release, stage: Stage::Offered, _task: None });
    window.open_dialog(cx, move |dialog, _, cx| {
        let dialog = dialog.bg(crate::appearance::dialog_fill(cx));
        let page = page.clone();
        let form_for_click = form.clone();
        let footer = DialogFooter::new().child(
            Button::new("notes").label("What's new").on_click(move |_, _, cx| cx.open_url(&page)),
        );
        let footer = match &form.read(cx).stage {
            Stage::Offered if form.read(cx).release.asset.is_some() => footer
                .child(Button::new("later").label("Later").on_click(|_, window, cx| {
                    window.close_dialog(cx);
                }))
                .child(Button::new("install").primary().label("Download and install").on_click(
                    move |_, window, cx| {
                        form_for_click.update(cx, |form, cx| form.install(window, cx));
                    },
                )),
            Stage::Installing => footer
                .child(Button::new("installing").primary().label("Installing…").disabled(true)),
            Stage::Installed => footer
                .child(Button::new("later").label("Later").on_click(|_, window, cx| {
                    window.close_dialog(cx);
                }))
                .child(Button::new("restart").primary().label("Restart now").on_click(
                    |_, window, cx| {
                        window.close_dialog(cx);
                        window.dispatch_action(Box::new(RestartToUpdate), cx);
                    },
                )),
            Stage::Offered | Stage::Failed(_) => footer
                .child(Button::new("releases").label("Releases page").on_click(|_, _, cx| {
                    cx.open_url(RELEASES);
                }))
                .child(Button::new("close").primary().label("Close").on_click(|_, window, cx| {
                    window.close_dialog(cx);
                })),
        };
        dialog.title("Update vdfrs").w(gpui_kit::px(440.)).child(form.clone()).footer(footer)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, assets: &[&str]) -> GithubRelease {
        GithubRelease {
            tag_name: tag.into(),
            html_url: format!("{RELEASES}/tag/{tag}"),
            assets: assets
                .iter()
                .map(|name| GithubAsset {
                    name: (*name).into(),
                    browser_download_url: format!("{RELEASES}/download/{tag}/{name}"),
                    size: 42,
                })
                .collect(),
        }
    }

    #[test]
    fn offers_only_newer_releases() {
        let current = Version::new(0, 1, 6);
        assert_eq!(offer(release("v0.1.6", &[]), &current), None);
        assert_eq!(offer(release("v0.1.5", &[]), &current), None);
        assert_eq!(offer(release("not a version", &[]), &current), None);
        let offered = offer(release("v0.2.0", &[]), &current).unwrap();
        assert_eq!(offered.version, Version::new(0, 2, 0));
        assert!(offered.page.ends_with("/tag/v0.2.0"));
    }

    #[test]
    fn picks_this_systems_download() {
        let current = Version::new(0, 1, 6);
        let assets = ["vdfrs-windows-x64.exe", "vdfrs-linux-x64"];
        let offered = offer(release("v0.1.7", &assets), &current).unwrap();
        match ASSET {
            Some(name) => {
                let asset = offered.asset.unwrap();
                assert!(asset.url.ends_with(name), "{}", asset.url);
                assert_eq!(asset.size, 42);
            }
            None => assert_eq!(offered.asset, None),
        }
        assert_eq!(offer(release("v0.1.7", &[]), &current).unwrap().asset, None);
    }

    #[test]
    fn names_files_beside_the_program() {
        let exe = Path::new("dir").join("vdfrs.exe");
        assert_eq!(sibling(&exe, "old"), Path::new("dir").join("vdfrs.exe.old"));
    }
}
