//! Nightly-v1 bootstrap powered by `craft-nightly`. Selected before logging, updates, fonts or
//! saved state. Stable launches retain their original arguments and directory policy. Direct
//! nightly launches self-isolate into `craft_nightly::canonical_profile_root("stencilcraft")`.

use std::ffi::OsString;

pub use craft_nightly::{BuildFlavor, Launch, Profile, ProfileError, StartupOptions};

/// Returns the active process-wide launch profile (defaulting to [`Profile::Stable`] before
/// initialization, such as in unit tests).
pub fn current() -> &'static Profile {
    craft_nightly::current().unwrap_or(&Profile::Stable)
}

/// Parses startup arguments for `flavor`, validates and prepares the isolated profile root when
/// running as [`BuildFlavor::NightlyV1`], and installs the resolved [`Profile`] process-wide.
/// Version queries return without touching the filesystem or installing a profile.
pub fn prepare_launch(
    flavor: BuildFlavor,
    args: impl IntoIterator<Item = OsString>,
) -> Result<Launch, ProfileError> {
    let spec = crate::profile_root::spec();
    craft_nightly::prepare_launch(flavor, &spec, args, &StartupOptions::default())
}

/// Requests made by scripts must report failure without waiting for a dialog.
#[cfg(any(windows, test))]
pub fn is_interactive(args: &[OsString], suppress_dialog: bool) -> bool {
    !suppress_dialog
        && !args.iter().take_while(|arg| *arg != "--").any(|arg| {
            matches!(
                arg.to_str(),
                Some("--help" | "-h" | "--version" | "-V" | "--control")
            )
        })
}

/// Recovery advice for an interactive launch refused before the GUI starts.
#[cfg(any(windows, test))]
pub fn failure_message(error: &ProfileError) -> String {
    let advice = match error {
        ProfileError::PortableModeUnsupported { path, .. } => format!(
            "{}\n{}\n{}",
            crate::i18n::t(
                "StencilCraft Nightly uses a separate settings profile and cannot run in portable mode."
            ),
            crate::i18n::t("Remove this portable marker and restart StencilCraft Nightly:"),
            path.display()
        ),
        _ => {
            crate::i18n::t("StencilCraft could not prepare its launch profile and has not started.")
        }
    };
    format!("{advice}\n\n{} {error}", crate::i18n::t("Details:"))
}

#[cfg(test)]
pub fn parse_startup(
    flavor: BuildFlavor,
    args: impl IntoIterator<Item = OsString>,
) -> Result<Launch, ProfileError> {
    let spec = crate::profile_root::spec();
    craft_nightly::parse_startup(flavor, &spec, args, &StartupOptions::default())
}

#[cfg(test)]
mod tests {
    use super::{BuildFlavor, Profile, current, parse_startup};
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn absolute() -> &'static str {
        if cfg!(windows) {
            r"C:\NightlyData\profiles\stencilcraft"
        } else {
            "/nightly-data/profiles/stencilcraft"
        }
    }

    #[test]
    fn refused_nightly_launch_explains_how_to_recover() {
        let folder = Path::new(absolute());
        let error = super::ProfileError::PortableModeUnsupported {
            marker: "portable.txt",
            path: folder.join("portable.txt"),
        };
        let message = super::failure_message(&error);
        assert!(message.contains("cannot run in portable mode"), "{message}");
        assert!(
            message.contains(&folder.join("portable.txt").display().to_string()),
            "{message}"
        );
        assert!(message.ends_with(&error.to_string()), "{message}");
        let other = super::ProfileError::NightlyFlagsInStableBuild;
        assert!(super::failure_message(&other).ends_with(&other.to_string()));
    }

    #[test]
    fn startup_error_dialog_is_for_interactive_launches_only() {
        assert!(super::is_interactive(&args(&[]), false));
        assert!(!super::is_interactive(
            &args(&["cut sheet.stencilcraft"]),
            true
        ));
        for flag in ["--help", "-h", "--version", "-V", "--control"] {
            assert!(!super::is_interactive(&args(&[flag]), false));
            assert!(
                super::is_interactive(
                    &craft_nightly::launch_arguments(Path::new(absolute()), &args(&[flag])),
                    false
                ),
                "{flag} is a literal file after the Launcher separator"
            );
        }
    }

    #[test]
    fn stable_arguments_and_directory_policy_are_unchanged() {
        assert_eq!(current(), &Profile::Stable);
        for argv in [
            args(&[]),
            args(&["a.stencilcraft"]),
            args(&["--", "--launch-profile", "file.stencilcraft"]),
        ] {
            let launch = parse_startup(BuildFlavor::Stable, argv.clone()).unwrap();
            assert_eq!(launch.profile, Profile::Stable);
            assert_eq!(launch.passthrough_args, argv);
            assert!(!launch.has_launcher_separator());
        }
    }

    #[test]
    fn direct_nightly_launch_self_isolates_and_preserves_user_arguments() {
        let expected = craft_nightly::canonical_profile_root(crate::profile_root::APP_ID).unwrap();
        let launch =
            parse_startup(BuildFlavor::NightlyV1, args(&["cut-sheet.stencilcraft"])).unwrap();
        assert_eq!(launch.profile, Profile::NightlyV1(expected));
        assert_eq!(launch.passthrough_args, args(&["cut-sheet.stencilcraft"]));
        assert!(!launch.has_launcher_separator());
    }

    #[test]
    fn launcher_arguments_round_trip_without_reinterpreting_file_names() {
        let argv = craft_nightly::launch_arguments(
            Path::new(absolute()),
            &args(&["--profile-root", "cut with spaces.stencilcraft"]),
        );
        let launch = parse_startup(BuildFlavor::NightlyV1, argv).unwrap();
        assert_eq!(
            launch.profile,
            Profile::NightlyV1(PathBuf::from(absolute()))
        );
        assert_eq!(
            launch.passthrough_args,
            args(&["--profile-root", "cut with spaces.stencilcraft"])
        );
        assert!(launch.has_launcher_separator());
        assert_eq!(
            launch.passthrough_args_with_launcher_separator(),
            args(&["--", "--profile-root", "cut with spaces.stencilcraft"])
        );
    }

    #[test]
    fn missing_duplicate_unknown_and_misplaced_profile_arguments_are_refused() {
        let ver = craft_nightly::NIGHTLY_V1_CONTRACT;
        for argv in [
            args(&["--launch-profile", ver]),
            args(&["--profile-root", absolute()]),
            args(&[
                "--launch-profile",
                "future-v2",
                "--profile-root",
                absolute(),
                "--",
            ]),
            args(&[
                "--launch-profile",
                ver,
                "--launch-profile",
                ver,
                "--profile-root",
                absolute(),
                "--",
            ]),
            args(&[
                "--launch-profile",
                ver,
                "--profile-root",
                absolute(),
                "--profile-root",
                absolute(),
                "--",
            ]),
            args(&["--launch-profile", ver, "--profile-root", "", "--"]),
            args(&[
                "file.stencilcraft",
                "--launch-profile",
                ver,
                "--profile-root",
                absolute(),
            ]),
        ] {
            assert!(
                parse_startup(BuildFlavor::NightlyV1, argv.clone()).is_err(),
                "{argv:?}"
            );
        }
    }

    #[test]
    fn version_queries_are_recognized_for_plain_and_launcher_invocations() {
        let ver = craft_nightly::NIGHTLY_V1_CONTRACT;
        for flag in ["--version", "-V"] {
            assert!(
                parse_startup(BuildFlavor::NightlyV1, args(&[flag]))
                    .unwrap()
                    .is_version_query()
            );
            assert!(
                parse_startup(
                    BuildFlavor::NightlyV1,
                    args(&["--launch-profile", ver, "--profile-root", absolute(), flag]),
                )
                .unwrap()
                .is_version_query()
            );
            assert!(
                parse_startup(
                    BuildFlavor::NightlyV1,
                    args(&["--profile-root", absolute(), "--launch-profile", ver, flag]),
                )
                .unwrap()
                .is_version_query()
            );
        }
        assert!(
            !parse_startup(BuildFlavor::NightlyV1, args(&["--", "--version"]))
                .unwrap()
                .is_version_query()
        );
        assert!(
            !parse_startup(
                BuildFlavor::NightlyV1,
                args(&["--version", "cut.stencilcraft"]),
            )
            .unwrap()
            .is_version_query()
        );
        assert!(
            !parse_startup(BuildFlavor::NightlyV1, args(&[]))
                .unwrap()
                .is_version_query()
        );
        assert!(
            parse_startup(
                BuildFlavor::NightlyV1,
                args(&["--launch-profile", ver, "--version"]),
            )
            .is_err()
        );
    }
}
