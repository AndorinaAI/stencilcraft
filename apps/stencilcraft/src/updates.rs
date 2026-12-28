//! Help › Check for Updates…: a check the user asks for, shown in the shared update-result
//! dialog of `craft-update`.
//!
//! Nothing here runs at start-up or on a timer, and nothing here installs. A check opens its own
//! thread; the result dialog offers the release page, because this app does not wire the shared
//! installer (it needs the Windows finish hook and a save-first path for unsaved documents).
//! Launcher nightlies report that checks are disabled and make no request.

use craft_ui::contract::ShowContainer as _;
use craft_ui::dialog::{DialogResult, DialogStack, StackDialog as _};
use craft_ui::layout_components::Stack;
use craft_ui::runtime::access::{Politeness, announce};
use craft_ui::runtime::env::ThemeScope;
use craft_update::App;
use craft_update::stack_dialogs::{CheckChoice, UpdateCheckDialog};
use craft_update::updater::{Status, Updater};
use eframe::egui;

use crate::StencilApp;
use crate::build_flavor::{self, BuildFlavor};

/// Who StencilCraft's releases belong to: the repository its release workflow publishes to and
/// the asset stem (`stencilcraft`) its release builds use.
pub static APP: App = App::new(
    "stencilcraft",
    "StencilCraft",
    "Cut preparation for laser, vinyl and blade",
    "storytold/stencilcraft",
);

/// An open Check for Updates dialog and what feeds it.
struct Session {
    version: String,
    presented: bool,
    /// `None` for a build the Launcher keeps current: it asks nothing.
    updater: Option<Updater>,
    dialog: UpdateCheckDialog,
}

/// The app's Check for Updates state: no session until the user asks for one.
#[derive(Default)]
pub struct UpdateCheck {
    session: Option<Session>,
    /// Closing the progress view hides the check. Reopening it follows the
    /// same request until its answer arrives.
    pending: Option<Updater>,
    /// Replaces the built-in request, so tests never reach the network.
    #[cfg(test)]
    pub(crate) updater_for_tests: Option<Updater>,
}

impl UpdateCheck {
    /// Whether the dialog is showing.
    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }

    /// Starts a check for a build of `flavor` running `version`. A second request while the
    /// dialog is open does nothing.
    pub fn open(&mut self, flavor: BuildFlavor, version: &str) {
        if self.session.is_some() {
            return;
        }
        let mut dialog = Self::dialog(version);
        let updater = match flavor {
            BuildFlavor::NightlyV1 => {
                // This build cannot change tracks. Do not offer an inert Check Again.
                dialog.set_status(Status::Off);
                None
            }
            BuildFlavor::Stable if self.pending.is_some() => self.pending.take(),
            BuildFlavor::Stable => {
                #[cfg(test)]
                let mut updater = self
                    .updater_for_tests
                    .take()
                    .expect("offline update fixture");
                #[cfg(not(test))]
                let mut updater = Updater::new(&APP, version);
                updater.check_now();
                Some(updater)
            }
        };
        self.session = Some(Session {
            version: version.to_owned(),
            updater,
            dialog,
            presented: false,
        });
    }

    fn dialog(version: &str) -> UpdateCheckDialog {
        let mut dialog = UpdateCheckDialog::new(version).with_self_updating(false);
        dialog.set_app(&APP);
        dialog
    }

    /// Feeds the dialog the updater's state for this frame.
    fn feed(session: &mut Session, ctx: &egui::Context) {
        let Some(updater) = session.updater.as_mut() else {
            return;
        };
        updater.tick(ctx);
        // Copy release notes and assets once per answer. Both links must stay on the
        // official release page, including the dialog's built-in Release Notes link.
        if !session.presented {
            let result = match updater.status() {
                Status::Idle => updater.available().cloned().map(|mut release| {
                    release.html_url = release_page(&release.html_url);
                    session.dialog.set_available(Some(release));
                    "A StencilCraft update is available."
                }),
                Status::UpToDate => Some("StencilCraft is up to date."),
                Status::Failed(_) => Some("StencilCraft could not check for updates."),
                Status::RateLimited => Some("Too many update requests. Try again later."),
                Status::Managed => Some("The launcher manages StencilCraft updates."),
                _ => None,
            };
            if let Some(message) = result {
                announce(ctx, crate::i18n::t(message), Politeness::Polite);
                session.presented = true;
            }
        }
        session.dialog.set_status(updater.status().clone());
    }
}

/// The page to open for `release`: its own page when that is a web link inside StencilCraft's
/// repository, else the repository's releases page.
pub fn release_page(release_url: &str) -> String {
    let own = format!("{}/tag/", APP.releases_url());
    if release_url.strip_prefix(&own).is_some_and(|tag| {
        craft_update::version::parse(tag).is_some()
            && tag
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-+".contains(&byte))
    }) {
        release_url.to_owned()
    } else {
        APP.releases_url()
    }
}

impl StencilApp {
    /// Help › Check for Updates…
    pub fn check_for_updates(&mut self) {
        self.update_check
            .open(build_flavor::COMPILED, build_flavor::VERSION);
    }

    /// Draws the Check for Updates dialog while a session is open.
    pub fn update_check_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut session) = self.update_check.session.take() else {
            if let Some(updater) = &mut self.update_check.pending {
                updater.tick(ui.ctx());
                if !matches!(updater.status(), Status::Checking) {
                    self.update_check.pending = None;
                }
            }
            return;
        };
        UpdateCheck::feed(&mut session, ui.ctx());
        let stack = DialogStack::default();
        let mut keep = true;
        let mut again = false;
        let mut page = None;
        // Use the shared high-contrast palette so the status text stays legible
        // on the floating surface in both editor themes.
        let scope = ThemeScope::new().contrast(craft_theme::Contrast::High);
        let mut result = None;
        Stack::new().theme(scope).show(ui, |ui, _| {
            // Neutral dialog buttons keep the inset focus ring on a plain
            // surface, including when the default action has focus.
            result = craft_ui::runtime::env::with_values(
                ui,
                |values| {
                    values.set(craft_ui::sections::DialogFooterLook::Start);
                },
                |ui| session.dialog.show(ui, &stack),
            );
        });
        match result {
            None => {}
            Some(DialogResult::Cancel) => keep = false,
            Some(DialogResult::Ok(choice)) => match choice {
                CheckChoice::CheckAgain | CheckChoice::CheckNow => again = true,
                CheckChoice::Download => {
                    page = session
                        .updater
                        .as_ref()
                        .and_then(|u| u.available())
                        .map(|release| release_page(&release.html_url));
                    keep = false;
                }
                // The result dialog never offers an install here.
                CheckChoice::Update | CheckChoice::RestartToUpdate => {}
                _ => keep = false,
            },
            Some(_) => keep = false,
        }
        if again && let Some(updater) = session.updater.as_mut() {
            // The previous button click closed the bound dialog.
            session.dialog = UpdateCheck::dialog(&session.version);
            session.presented = false;
            updater.check_now();
        }
        if let Some(url) = page {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        if keep {
            self.update_check.session = Some(session);
        } else {
            self.update_check.pending = session
                .updater
                .filter(|u| matches!(u.status(), Status::Checking));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_e2e::{MAX_SETTLE_STEPS, settle};
    use craft_update::pins::{Pins, VersionTrack};
    use craft_update::release::Release;
    use craft_update::updater::CheckSource;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const RUNNING: &str = "0.1.1";

    fn release(tag: &str, url: &str) -> Release {
        let version = tag.trim_start_matches('v');
        serde_json::from_value(serde_json::json!({
            "tag": tag,
            "version": version,
            "name": format!("StencilCraft {tag}"),
            "published_at": null,
            "html_url": url,
            "notes": "",
            "prerelease": false,
            "assets": [],
            "repo": APP.repo,
        }))
        .expect("synthetic release")
    }

    /// A pins file in a folder of its own, so a test never reads the machine's Launcher choice.
    fn pins_file(name: &str, track: Option<VersionTrack>) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "stencilcraft-updates-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("versions.json");
        let mut pins = Pins::default();
        if let Some(track) = track {
            pins.set(APP.id, &track);
        }
        pins.save(&path).expect("write pins");
        path
    }

    fn updater(name: &str, source: CheckSource, track: Option<VersionTrack>) -> Updater {
        Updater::new(&APP, RUNNING)
            .with_source(source)
            .with_pins_path(pins_file(name, track))
    }

    fn counted(
        answer: Result<Option<Release>, craft_update::CheckError>,
    ) -> (CheckSource, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let source: CheckSource = Arc::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
            answer.clone()
        });
        (source, calls)
    }

    fn harness(app: StencilApp) -> Harness<'static, StencilApp> {
        Harness::builder()
            .with_size([760.0, 560.0])
            .with_step_dt(0.05)
            .with_max_steps(MAX_SETTLE_STEPS)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.update_check_dialog(ui), app)
    }

    // The live region can also contain focus announcements from this frame.
    fn announced(h: &Harness<'static, StencilApp>, message: &str) -> bool {
        h.query_all_by_label_contains(message)
            .any(|node| node.accesskit_node().role() == egui::accesskit::Role::Status)
    }

    /// Runs frames until `label` shows, since the check answers from its own thread.
    fn wait_for(h: &mut Harness<'static, StencilApp>, label: &str) {
        for _ in 0..200 {
            h.run_steps(2);
            if h.query_by_label(label).is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        settle(h);
        let _ = h.get_by_label(label);
    }

    #[test]
    fn nothing_asks_the_network_until_the_user_chooses_the_menu_item() {
        let (source, calls) = counted(Ok(None));
        let mut app = StencilApp::new(None);
        app.update_check.updater_for_tests = Some(updater("idle", source, None));
        let mut h = harness(app);
        settle(&mut h);
        assert_eq!(calls.load(Ordering::SeqCst), 0, "no check at start");
        assert!(!h.state().update_check.is_open());
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        wait_for(&mut h, "Check Again");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn tab_cycles_inside_the_result_and_escape_returns_to_the_window() {
        let url = format!("https://github.com/{}/releases/tag/v9.9.9", APP.repo);
        for (name, answer, controls) in [
            (
                "current-keys",
                Ok(None),
                &["OK", "Close", "Check Again"][..],
            ),
            (
                "release-keys",
                Ok(Some(release("v9.9.9", &url))),
                &["Download", "Close", "Release Notes", "Check Again"][..],
            ),
            (
                "offline-keys",
                Err("offline fixture".into()),
                &[
                    "OK",
                    "Close",
                    "https://github.com/storytold/stencilcraft/releases",
                    "Check Again",
                ][..],
            ),
        ] {
            let (source, _) = counted(answer);
            let mut app = StencilApp::new(None);
            app.update_check.updater_for_tests = Some(updater(name, source, None));
            let mut h = harness(app);
            h.run_steps(3);
            assert!(h.root().is_focused());
            h.state_mut()
                .update_check
                .open(BuildFlavor::Stable, RUNNING);
            wait_for(&mut h, controls[2]);
            h.run_steps(4);
            for label in controls.iter().chain(controls.first()) {
                assert!(
                    h.get_by_label(label).is_focused(),
                    "{name} expected {label}"
                );
                h.key_press(egui::Key::Tab);
                h.run_steps(3);
            }
            h.key_press(egui::Key::Escape);
            h.run_steps(4);
            assert!(!h.state().modal_open());
            assert!(h.root().is_focused());
        }
    }

    #[test]
    fn a_current_copy_is_told_it_has_the_newest_version() {
        let (source, _) = counted(Ok(None));
        let mut app = StencilApp::new(None);
        app.update_check.updater_for_tests = Some(updater("current", source, None));
        let mut h = harness(app);
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        wait_for(&mut h, "Check Again");
        assert!(h.query_by_label_contains("newest version").is_some());
        assert!(h.query_by_label("Download").is_none());

        assert!(announced(&h, "StencilCraft is up to date."));
        h.run_steps(10);
        assert!(!announced(&h, "StencilCraft is up to date."));
    }

    #[test]
    fn a_newer_release_offers_its_page_and_never_an_install() {
        let url = format!("https://github.com/{}/releases/tag/v9.9.9", APP.repo);
        let (source, _) = counted(Ok(Some(release("v9.9.9", &url))));
        let mut app = StencilApp::new(None);
        app.update_check.updater_for_tests = Some(updater("newer", source, None));
        let mut h = harness(app);
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        wait_for(&mut h, "Download");
        assert!(announced(&h, "A StencilCraft update is available."));
        assert!(h.query_by_label_contains("Update and Restart").is_none());
        assert!(h.query_by_label_contains("Restart to Update").is_none());
        h.get_by_label("Download").click();
        let mut opened = Vec::new();
        for _ in 0..8 {
            h.run_steps(1);
            for command in &h.output().platform_output.commands {
                if let egui::OutputCommand::OpenUrl(page) = command {
                    opened.push(page.url.clone());
                }
            }
        }
        assert_eq!(opened, [url]);
        assert!(
            !h.state().update_check.is_open(),
            "Download closes the dialog"
        );
    }

    #[test]
    fn a_failed_check_says_so_and_can_be_dismissed() {
        let (source, _) = counted(Err("offline fixture: no route".into()));
        let mut app = StencilApp::new(None);
        app.update_check.updater_for_tests = Some(updater("failed", source, None));
        let mut h = harness(app);
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        wait_for(&mut h, "Check Again");
        assert!(h.query_by_label_contains("offline fixture").is_some());
        assert!(announced(&h, "StencilCraft could not check for updates."));
        assert!(h.state().modal_open());
        h.get_by_label("OK").click();
        settle(&mut h);
        assert!(!h.state().update_check.is_open());
    }

    #[test]
    fn a_launcher_choice_keeps_the_copy_off_this_check() {
        let (source, calls) = counted(Ok(Some(release("v9.9.9", "https://example.invalid/"))));
        let mut app = StencilApp::new(None);
        app.update_check.updater_for_tests = Some(updater(
            "managed",
            source,
            Some(VersionTrack::Pinned("v0.1.0".into())),
        ));
        let mut h = harness(app);
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        wait_for(&mut h, "Check Again");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "the Launcher's choice is read first"
        );
        assert!(
            h.query_by_label_contains("version chosen in the launcher")
                .is_some()
        );
        assert!(h.query_by_label("Download").is_none());
    }

    #[test]
    fn a_launcher_nightly_asks_nothing_and_has_no_retry() {
        let mut check = UpdateCheck::default();
        check.open(
            BuildFlavor::NightlyV1,
            "0.1.1-nightly.20261226.1.1.g0123456789ab",
        );
        assert!(check.is_open());
        assert!(check.session.as_ref().is_some_and(|s| s.updater.is_none()));
        let mut app = StencilApp::new(None);
        app.update_check = check;
        let mut h = harness(app);
        settle(&mut h);
        assert!(h.query_by_label("Check Again").is_none());
        assert!(h.query_by_label_contains("turned off").is_some());
    }

    #[test]
    fn a_second_request_while_open_does_not_start_another_check() {
        let (source, calls) = counted(Ok(None));
        let mut app = StencilApp::new(None);
        app.update_check.updater_for_tests = Some(updater("twice", source, None));
        let mut h = harness(app);
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        wait_for(&mut h, "Check Again");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn reopening_a_pending_check_reuses_the_same_request() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let rx = std::sync::Mutex::new(rx);
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let source: CheckSource = Arc::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
            rx.lock()
                .expect("channel")
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("response");
            Ok(None)
        });
        let mut app = StencilApp::new(None);
        app.update_check.updater_for_tests = Some(updater("pending", source, None));
        let mut h = harness(app);
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        h.run_steps(4);
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        assert!(!h.state().modal_open());
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        h.run_steps(4);
        assert!(h.state().modal_open());
        assert!(h.query_by_label("Check Again").is_none());
        tx.send(()).expect("complete check");
        wait_for(&mut h, "Check Again");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn check_again_asks_once_more() {
        let (source, calls) = counted(Ok(None));
        let mut app = StencilApp::new(None);
        app.update_check.updater_for_tests = Some(updater("again", source, None));
        let mut h = harness(app);
        h.state_mut()
            .update_check
            .open(BuildFlavor::Stable, RUNNING);
        wait_for(&mut h, "Check Again");
        h.run_steps(10);
        h.get_by_label("Check Again").click();
        for _ in 0..100 {
            h.run_steps(2);
            if calls.load(Ordering::SeqCst) == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        wait_for(&mut h, "Check Again");
        assert!(h.state().modal_open());
        assert!(
            h.query_by_label_contains(&format!("{RUNNING} is the newest version"))
                .is_some()
        );
        assert!(announced(&h, "StencilCraft is up to date."));
    }

    #[test]
    fn only_a_release_page_inside_the_repository_is_opened() {
        let own = format!("https://github.com/{}/releases/tag/v1.0.0", APP.repo);
        assert_eq!(release_page(&own), own);
        for other in [
            "https://example.invalid/storytold/stencilcraft/",
            "http://github.com/storytold/stencilcraft/releases",
            "https://github.com/someone-else/stencilcraft/releases/tag/v1",
            "https://github.com/storytold/stencilcraft/issues",
            "https://github.com/storytold/stencilcraft/releases/tag/../../../other",
            "file:///etc/passwd",
            "",
        ] {
            assert_eq!(release_page(other), APP.releases_url(), "{other}");
        }
    }

    #[test]
    fn the_menu_lists_check_for_updates_in_help() {
        let app = StencilApp::new(None);
        let menus = crate::menus::build(&app);
        let help = menus.last().expect("Help menu");
        assert_eq!(help.label().to_string(), "Help");
        assert!(
            help.children()
                .expect("Help items")
                .iter()
                .filter_map(|entry| entry.item())
                .any(|item| {
                    item.is_enabled()
                        && item.label() == "Check for Updates…"
                        && item.command() == Some(&crate::TopMenuAction::HelpCheckForUpdates)
                })
        );
    }
}
