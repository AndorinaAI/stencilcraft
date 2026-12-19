//! Native settings and data paths, including isolated nightly profiles and portable installs.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// A file with this name next to the executable makes the install portable: settings and data
/// are kept in [`PORTABLE_DATA_DIR`] beside it. The Windows portable zip ships one.
pub(crate) const PORTABLE_MARKER: &str = "portable.txt";
pub(crate) const PORTABLE_DATA_DIR: &str = "StencilCraftData";

/// The settings folder. A Launcher nightly profile replaces every data root at once: settings,
/// persistence, library and recovery all live under it, so the fence in `profile_root` covers the
/// whole of Nightly's user state.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(root) = crate::launch_profile::current().root() {
        return Some(root.to_path_buf());
    }
    config_dir_with(
        std::env::consts::OS,
        |key| std::env::var_os(key),
        executable_dir().as_deref(),
    )
}

/// The data folder for library and recovery stores. Under a nightly profile, this stays inside
/// the validated nightly profile root; `STENCILCRAFT_CONFIG_DIR` and a portable install keep it
/// with the settings, so a portable copy reads no other install's library or recovery files.
#[cfg(not(target_arch = "wasm32"))]
pub fn data_dir() -> Option<PathBuf> {
    if let Some(root) = crate::launch_profile::current().root() {
        return Some(root.to_path_buf());
    }
    data_dir_with(
        |key| std::env::var_os(key),
        executable_dir().as_deref(),
        || craft_settings::paths::data_dir("stencilcraft"),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn data_dir_with(
    env: impl Fn(&str) -> Option<OsString>,
    exe_dir: Option<&Path>,
    platform: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    match root_with(env, exe_dir) {
        // An explicitly empty override keeps nothing on disk, as for settings.
        Some(root) => (!root.is_empty()).then(|| PathBuf::from(root)),
        None => platform(),
    }
}

/// Whether `dir` exists, or can be created, and takes a new file. The nightly profile validator
/// uses this same probe (`profile_root`), so a profile is accepted only where settings can land.
pub(crate) fn ensure_writable(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(format!(".write-test-{}", std::process::id()));
    let result = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map(drop);
    let _ = std::fs::remove_file(&probe);
    result
}

fn config_dir_with(
    os: &str,
    env: impl Fn(&str) -> Option<OsString>,
    exe_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(root) = root_with(&env, exe_dir) {
        // An explicitly empty override must not fall back to the user's profile.
        return (!root.is_empty()).then(|| PathBuf::from(root));
    }
    match os {
        "macos" => {
            env("HOME").map(|p| PathBuf::from(p).join("Library/Application Support/StencilCraft"))
        }
        "windows" => env("APPDATA").map(|p| PathBuf::from(p).join("StencilCraft")),
        _ => env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|p| PathBuf::from(p).join(".config")))
            .map(|p| p.join("stencilcraft")),
    }
}

/// The folder that holds settings instead of the user's profile:
/// `STENCILCRAFT_CONFIG_DIR` (empty: none at all), else a portable install's data folder.
fn root_with(env: impl Fn(&str) -> Option<OsString>, exe_dir: Option<&Path>) -> Option<OsString> {
    env("STENCILCRAFT_CONFIG_DIR")
        .or_else(|| exe_dir.and_then(portable_dir).map(PathBuf::into_os_string))
}

fn portable_dir(exe_dir: &Path) -> Option<PathBuf> {
    marked_data_dir(exe_dir).filter(|data| writable(data))
}

fn marked_data_dir(exe_dir: &Path) -> Option<PathBuf> {
    let dir = app_bundle_parent(exe_dir).unwrap_or(exe_dir);
    dir.join(PORTABLE_MARKER)
        .is_file()
        .then(|| dir.join(PORTABLE_DATA_DIR))
}

fn writable(dir: &Path) -> bool {
    ensure_writable(dir).is_ok()
}

/// The folder holding `X.app` when `exe_dir` is `X.app/Contents/MacOS`.
fn app_bundle_parent(exe_dir: &Path) -> Option<&Path> {
    let contents = exe_dir
        .parent()
        .filter(|_| exe_dir.file_name() == Some("MacOS".as_ref()))?;
    let bundle = contents
        .parent()
        .filter(|_| contents.file_name() == Some("Contents".as_ref()))?;
    bundle
        .extension()
        .filter(|ext| *ext == "app")
        .and(bundle.parent())
}

fn executable_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(key: &str) -> Option<OsString> {
        match key {
            "HOME" => Some("/user".into()),
            "APPDATA" => Some("/roaming".into()),
            "XDG_CONFIG_HOME" => Some("/xdg-config".into()),
            _ => None,
        }
    }

    #[test]
    fn isolated_profile_overrides_every_platform() {
        for os in ["macos", "windows", "linux"] {
            let dir = config_dir_with(
                os,
                |key| {
                    if key == "STENCILCRAFT_CONFIG_DIR" {
                        Some("/isolated".into())
                    } else {
                        environment(key)
                    }
                },
                None,
            );
            assert_eq!(dir, Some(PathBuf::from("/isolated")));
        }
    }

    #[test]
    fn empty_override_never_reads_or_writes_the_default_profile() {
        assert_eq!(
            config_dir_with(
                "macos",
                |key| {
                    if key == "STENCILCRAFT_CONFIG_DIR" {
                        Some(OsString::new())
                    } else {
                        environment(key)
                    }
                },
                None,
            ),
            None
        );
    }

    fn install(name: &str, marker: impl FnOnce(&Path)) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "stencilcraft-profile-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        marker(&dir.join(PORTABLE_MARKER));
        dir
    }

    #[test]
    fn portable_marker_keeps_settings_next_to_the_executable() {
        let exe = install("portable", |marker| std::fs::write(marker, "").unwrap());
        for os in ["macos", "windows", "linux"] {
            assert_eq!(
                config_dir_with(os, environment, Some(&exe)),
                Some(exe.join("StencilCraftData"))
            );
        }
        let _ = std::fs::remove_dir_all(&exe);
    }

    #[test]
    fn library_and_recovery_follow_the_settings_root() {
        let platform = || Some(PathBuf::from("/local/stencilcraft"));
        let exe = install("portable-data", |marker| {
            std::fs::write(marker, "").unwrap()
        });
        assert_eq!(
            data_dir_with(environment, Some(&exe), platform),
            Some(exe.join("StencilCraftData"))
        );
        let _ = std::fs::remove_dir_all(&exe);
        let isolated =
            |key: &str| (key == "STENCILCRAFT_CONFIG_DIR").then(|| OsString::from("/isolated"));
        assert_eq!(
            data_dir_with(isolated, None, platform),
            Some(PathBuf::from("/isolated"))
        );
        let empty = |key: &str| (key == "STENCILCRAFT_CONFIG_DIR").then(OsString::new);
        assert_eq!(data_dir_with(empty, None, platform), None);
        assert_eq!(
            data_dir_with(environment, None, platform),
            Some(PathBuf::from("/local/stencilcraft"))
        );
    }

    #[test]
    fn inside_a_macos_bundle_the_marker_sits_next_to_the_app() {
        let folder = install("bundle", |marker| std::fs::write(marker, "").unwrap());
        let exe = folder.join("StencilCraft.app/Contents/MacOS");
        std::fs::create_dir_all(&exe).unwrap();
        assert_eq!(
            config_dir_with("macos", environment, Some(&exe)),
            Some(folder.join("StencilCraftData"))
        );
        std::fs::remove_file(folder.join(PORTABLE_MARKER)).unwrap();
        std::fs::write(exe.join(PORTABLE_MARKER), "").unwrap();
        assert_eq!(
            config_dir_with("macos", environment, Some(&exe)),
            Some("/user/Library/Application Support/StencilCraft".into())
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn unset_override_preserves_existing_platform_paths() {
        assert_eq!(
            config_dir_with("macos", environment, None),
            Some("/user/Library/Application Support/StencilCraft".into())
        );
        assert_eq!(
            config_dir_with("windows", environment, None),
            Some("/roaming/StencilCraft".into())
        );
        assert_eq!(
            config_dir_with("linux", environment, None),
            Some("/xdg-config/stencilcraft".into())
        );
        assert_eq!(
            config_dir_with(
                "linux",
                |key| if key == "HOME" {
                    environment(key)
                } else {
                    None
                },
                None
            ),
            Some("/user/.config/stencilcraft".into())
        );
    }
}
