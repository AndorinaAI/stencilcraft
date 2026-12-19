//! Runs the `@weston` scenarios of `apps/stencilcraft/specs/weston` on a headless Weston.
//! `cargo xtask e2e` sets `E2E_WESTON=1` (and `E2E_REQUIRE=1`, so a machine
//! without Weston fails the gate instead of passing it). Ordinary test runs check the scenario inventory.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use stencilcraft_e2e::gherkin;
use stencilcraft_e2e::session::{Session, Unavailable};
use stencilcraft_e2e::steps::World;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn weston_scenarios() -> ExitCode {
    let require = std::env::var_os("E2E_REQUIRE").is_some();
    let root = root();
    let features = match gherkin::load_dir(&root.join("apps/stencilcraft/specs/weston")) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("weston e2e: {e}");
            return ExitCode::FAILURE;
        }
    };
    if std::env::var_os("E2E_WESTON").is_none() {
        assert!(
            features
                .iter()
                .flat_map(|f| &f.scenarios)
                .any(|s| s.tags.iter().any(|t| t == "weston")),
            "no @weston scenarios found"
        );
        println!("Weston scenarios loaded. Run cargo xtask e2e to drive the window.");
        return ExitCode::SUCCESS;
    }
    let bin = std::env::var_os("STENCILCRAFT_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
                || root.join("target"),
                |dir| {
                    // `cargo xtask e2e` may hand a relative one down; resolve it against the
                    // repository, not against whatever directory the test was started in.
                    let dir = PathBuf::from(dir);
                    if dir.is_absolute() {
                        dir
                    } else {
                        root.join(dir)
                    }
                },
            );
            target.join("debug/stencilcraft")
        });
    let artifacts = root.join("target/e2e-artifacts");
    let _ = std::fs::create_dir_all(&artifacts);
    let (mut passed, mut failed) = (0, 0);
    for feature in &features {
        for scenario in feature
            .scenarios
            .iter()
            .filter(|s| s.tags.iter().any(|t| t == "weston"))
        {
            let label = format!("{} :: {}", feature.name, scenario.name);
            // Each scenario names its document in its first step: `Given the app shows "<path>"`.
            let file = scenario
                .steps
                .first()
                .and_then(|s| s.strip_prefix("the app shows \""))
                .and_then(|s| s.strip_suffix('"'));
            let Some(file) = file else {
                println!("FAILED {label}: the first step must be `Given the app shows \"<file>\"`");
                failed += 1;
                continue;
            };
            let session = match Session::start(&bin, &root.join(file)) {
                Ok(s) => s,
                Err(Unavailable::Missing(why)) if !require => {
                    println!("skipped {label}: {why}");
                    continue;
                }
                Err(Unavailable::Missing(why) | Unavailable::Failed(why)) => {
                    println!("FAILED {label}: {why}");
                    failed += 1;
                    continue;
                }
            };
            let mut world = World::default();
            let outcome = scenario.steps.iter().skip(1).try_for_each(|step| {
                world
                    .run(&session, step)
                    .map_err(|e| format!("`{step}`: {e}"))
            });
            match outcome {
                Ok(()) => {
                    println!("ok     {label}");
                    passed += 1;
                }
                Err(why) => {
                    let shot = artifacts.join(format!(
                        "{}.png",
                        scenario.name.replace(|c: char| !c.is_alphanumeric(), "-")
                    ));
                    match session.screenshot(&shot) {
                        Ok(()) => {
                            println!("FAILED {label}: {why} (screenshot: {})", shot.display());
                        }
                        Err(e) => println!("FAILED {label}: {why} (screenshot failed: {e})"),
                    }
                    failed += 1;
                }
            }
        }
    }
    println!("weston e2e: {passed} passed, {failed} failed");
    if failed > 0 || (require && passed == 0) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
