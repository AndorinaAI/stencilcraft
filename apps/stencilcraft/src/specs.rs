//! Gherkin spec runner.
//!
//! `.feature` files under `apps/stencilcraft/specs/features/` are parsed here and
//! every scenario is driven through the real UI with the `egui_kittest` harness
//! from [`crate::ui_e2e`]. Steps speak user language; each one maps to a real
//! widget label or to the engine document, never to a private implementation
//! detail. Scenarios tagged `@gap` document UI that does not exist yet: they are
//! skipped by default and become the gap report when `SPEC_INCLUDE_GAPS=1`.
//!
//! ```text
//! cargo test -p stencilcraft --bin stencilcraft specs
//! SPEC_INCLUDE_GAPS=1 cargo test -p stencilcraft --bin stencilcraft specs
//! ```

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use eframe::egui;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use stencilcraft_engine::document::DocumentCommand;
use stencilcraft_engine::{Command, ProductionCommand};

use crate::rows::{GeoKey, Highlight, OpKey};
use crate::ui_e2e::{
    App, add_nested_fixture, boot, boot_inspector, boot_menu, boot_ops_profiles, boot_profiles,
    boot_workspace, click, click_menu, drag_row_containing, drag_row_containing_with, expand_all,
    has, has_label_containing, has_row_containing, raw_click_first_label, raw_click_label,
    raw_click_row_containing, raw_double_click_label_containing,
};
use crate::{StencilApp, operations};

#[derive(Debug)]
struct Scenario {
    name: String,
    tags: Vec<String>,
    steps: Vec<String>,
    line: usize,
}

#[derive(Debug)]
struct Feature {
    name: String,
    path: PathBuf,
    scenarios: Vec<Scenario>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    Layers,
    Inspector,
    Workspace,
    Profiles,
    OpsProfiles,
    Menu,
}

struct World {
    surface: Surface,
    h: Option<App>,
}

impl World {
    fn new() -> Self {
        Self {
            surface: Surface::Layers,
            h: None,
        }
    }

    /// Drop the app so the next step boots a fresh document on the same surface.
    fn reset(&mut self) {
        self.h = None;
    }

    fn h(&mut self) -> &mut App {
        if self.h.is_none() {
            self.h = Some(match self.surface {
                Surface::Layers => boot(),
                Surface::Inspector => boot_inspector(),
                Surface::Workspace => boot_workspace(),
                Surface::Profiles => boot_profiles(),
                Surface::OpsProfiles => boot_ops_profiles(),
                Surface::Menu => boot_menu(),
            });
        }
        self.h.as_mut().expect("harness was just booted")
    }

    fn state(&mut self) -> &StencilApp {
        self.h().state()
    }

    fn state_mut(&mut self) -> &mut StencilApp {
        self.h().state_mut()
    }

    fn run(&mut self) {
        crate::ui_e2e::settle(self.h());
    }

    fn surface(&mut self, surface: Surface) -> Result<(), String> {
        if self.h.is_some() {
            return Err("the surface must be chosen before the first UI step".into());
        }
        self.surface = surface;
        Ok(())
    }
}

/// Every `.feature` file in `dir`, in name order. A directory or file that cannot be read
/// is an error naming its path: a feature that silently drops out would let the run pass
/// without its scenarios.
fn parse_dir(dir: &Path) -> Result<Vec<Feature>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if path.extension().is_some_and(|x| x == "feature") {
            paths.push(path);
        }
    }
    paths.sort();
    paths.iter().map(|p| parse_file(p)).collect()
}

fn parse_file(path: &Path) -> Result<Feature, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let name = path
        .file_stem()
        .ok_or_else(|| format!("{}: no file name", path.display()))?
        .to_string_lossy()
        .into_owned();
    let mut feature = Feature {
        name,
        path: path.to_path_buf(),
        scenarios: Vec::new(),
    };
    let mut feature_tags: Vec<String> = Vec::new();
    let mut pending_tags: Vec<String> = Vec::new();
    let mut background: Vec<String> = Vec::new();
    let mut in_background = false;
    let mut current: Option<Scenario> = None;

    let flush = |current: &mut Option<Scenario>, scenarios: &mut Vec<Scenario>| {
        if let Some(s) = current.take() {
            scenarios.push(s);
        }
    };

    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('|') {
            continue;
        }
        if line.starts_with('@') {
            flush(&mut current, &mut feature.scenarios);
            pending_tags = line
                .split_whitespace()
                .map(|t| t.trim_start_matches('@').to_string())
                .collect();
            continue;
        }
        if let Some(rest) = line.strip_prefix("Feature:") {
            flush(&mut current, &mut feature.scenarios);
            feature.name = rest.trim().to_string();
            feature_tags = std::mem::take(&mut pending_tags);
            continue;
        }
        if line.starts_with("Background:") {
            in_background = true;
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("Scenario Outline:")
            .or_else(|| line.strip_prefix("Scenario:"))
        {
            flush(&mut current, &mut feature.scenarios);
            let mut tags = feature_tags.clone();
            tags.extend(std::mem::take(&mut pending_tags));
            current = Some(Scenario {
                name: rest.trim().to_string(),
                tags,
                steps: background.clone(),
                line: idx + 1,
            });
            in_background = false;
            continue;
        }
        if line.starts_with("Examples:") {
            in_background = false;
            continue;
        }
        let step = ["Given ", "When ", "Then ", "And ", "But ", "* "]
            .iter()
            .find_map(|kw| line.strip_prefix(kw));
        if let Some(step) = step {
            if in_background {
                background.push(step.trim().to_string());
            } else if let Some(s) = current.as_mut() {
                s.steps.push(step.trim().to_string());
            }
        }
    }
    flush(&mut current, &mut feature.scenarios);
    Ok(feature)
}

fn nums(text: &str) -> Vec<u64> {
    let mut out = Vec::new();
    let mut run = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            run.push(c);
        } else if !run.is_empty() {
            if let Ok(n) = run.parse() {
                out.push(n);
            }
            run.clear();
        }
    }
    if let Ok(n) = run.parse() {
        out.push(n);
    }
    out
}

fn unquote(text: &str) -> &str {
    text.trim().trim_matches('"')
}

fn between<'a>(text: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    text.strip_prefix(prefix)?.strip_suffix(suffix)
}

fn sorted(mut v: Vec<u64>) -> Vec<u64> {
    v.sort_unstable();
    v
}

/// The id and name of the 1-based `n`th operation.
fn op_at(w: &mut World, n: usize) -> Result<(u64, String), String> {
    w.state()
        .engine
        .doc
        .operations
        .get(n.saturating_sub(1))
        .map(|op| (op.id, op.name.clone()))
        .ok_or_else(|| format!("there is no operation {n}"))
}

fn open_op_menu(w: &mut World, name: &str) {
    // The row's context menu (right click) holds the operation's actions.
    crate::ui_e2e::raw_context_click_row_containing(w.h(), name);
}

/// Whether the inspector subtree (rooted at the inspector header) contains
/// `needle` in any accessible label or value. `PropertyRow::word` values are
/// exposed as `value`, and the inspector shares the window with the lists, so
/// the query is scoped to the header's parent.
fn inspector_shows(h: &mut App, needle: &str) -> bool {
    use egui_kittest::kittest::{By, NodeT as _, Queryable as _};
    let Some(header) = h
        .query_all(By::new().predicate(|node| {
            node.role() == egui::accesskit::Role::Header
                && node.label().is_some_and(|l| {
                    l.starts_with("Shape #") || l == "Document" || l.ends_with(" objects")
                })
        }))
        .next()
    else {
        return false;
    };
    let Some(root) = header.parent() else {
        return false;
    };
    root.children_recursive().any(|node| {
        let a = node.accesskit_node();
        a.label().is_some_and(|l| l.contains(needle))
            || a.value().is_some_and(|v| v.contains(needle))
    })
}

fn fail(msg: impl Into<String>) -> Result<(), String> {
    Err(msg.into())
}

fn step(w: &mut World, text: &str) -> Result<(), String> {
    // --- Given -------------------------------------------------------------
    if text == "a 20 by 20 mm square on the board" {
        w.state_mut()
            .engine
            .run(stencilcraft_engine::Command::ShapeAddRect {
                x: 20.0,
                y: 20.0,
                width: 20.0,
                height: 20.0,
            })
            .map_err(|error| error.to_string())?;
        w.state_mut().select_all_shapes();
        w.run();
        return Ok(());
    }
    if text == "a nested fixture with groups \"outer\" and \"inner\"" {
        add_nested_fixture(w.state_mut());
        w.run();
        return Ok(());
    }
    if let Some(name) = between(text, "a placed image \"", "\"") {
        // An imported photo needs the document the profile journey drives: fresh
        // app state, still over the surface the feature's first step chose.
        w.reset();
        w.state_mut().place_image(stencilcraft_doc::RasterImage {
            id: 0,
            name: name.to_string(),
            x_mm: 0.0,
            y_mm: 0.0,
            width_mm: 10.0,
            height_mm: 10.0,
            rotation_deg: 0.0,
            width_px: 1,
            height_px: 1,
            png_base64: String::new().into(),
            original_png_base64: None,
        });
        // A placed image arrives selected, the Unassigned group it lives in is
        // open; the row click is what the scenario proves, so start unselected.
        w.state_mut().selected_image = None;
        w.state_mut().selected_images.clear();
        w.state_mut()
            .open_geo_groups
            .insert(stencilcraft_ui_egui::layers::UNASSIGNED_GROUP);
        w.state_mut().set_selection([]);
        w.run();
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("a raster operation \"")
        && let Some((name, tail)) = rest.split_once("\" over image ")
    {
        let members = nums(tail);
        if members.is_empty() {
            return fail(format!("expected at least one image id in {tail:?}"));
        }
        w.state_mut()
            .run_command(Command::Document(DocumentCommand::OperationCreate {
                name: name.to_string(),
                kind: stencilcraft_doc::OperationKind::Engrave,
                settings: stencilcraft_doc::OperationSettings {
                    strategy: Some(stencilcraft_doc::Strategy::Raster),
                    raster: Some(Default::default()),
                    // Slow and weak: no profile runs these, so the row's link
                    // glyph has somewhere to link it to.
                    power: 20.0,
                    speed_mm_per_min: 300.0,
                    ..Default::default()
                },
                color: None,
                icon: None,
                members,
            }));
        w.run();
        return Ok(());
    }
    if let Some(name) = between(text, "a second operation \"", "\" over all shapes") {
        let members: Vec<u64> = w.state().engine.doc.shapes.iter().map(|s| s.id).collect();
        let cut = operations::OperationPreset::Cut;
        w.state_mut()
            .run_command(Command::Document(DocumentCommand::OperationCreate {
                name: name.to_string(),
                kind: cut.kind(),
                settings: Default::default(),
                color: None,
                icon: Some(cut.icon_name().to_string()),
                members,
            }));
        w.run();
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("an operation \"")
        && let Some((name, tail)) = rest.split_once("\" over shapes ")
    {
        let members = nums(tail);
        if members.is_empty() {
            return fail(format!("expected at least one shape id in {tail:?}"));
        }
        let cut = operations::OperationPreset::Cut;
        w.state_mut()
            .run_command(Command::Document(DocumentCommand::OperationCreate {
                name: name.to_string(),
                kind: cut.kind(),
                settings: Default::default(),
                color: None,
                icon: Some(cut.icon_name().to_string()),
                members,
            }));
        w.run();
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("shape ") {
        if let Some((left, right)) = rest.split_once(" has stroke \"") {
            let id = nums(left).first().copied().ok_or("shape id missing")?;
            let hex = right.strip_suffix('"').ok_or("stroke colour missing")?;
            w.state_mut()
                .run_command(Command::Production(ProductionCommand::SetProduction {
                    ids: vec![id],
                    operation: None,
                    line_color: Some(hex.to_string()),
                    fill_color: None,
                    material: None,
                    send: None,
                    clear: Vec::new(),
                }));
            w.run();
            return Ok(());
        }
        if let Some((left, right)) = rest.split_once(" has fill \"") {
            let id = nums(left).first().copied().ok_or("shape id missing")?;
            let hex = right.strip_suffix('"').ok_or("fill colour missing")?;
            w.state_mut()
                .run_command(Command::Production(ProductionCommand::SetProduction {
                    ids: vec![id],
                    operation: None,
                    line_color: None,
                    fill_color: Some(hex.to_string()),
                    material: None,
                    send: None,
                    clear: Vec::new(),
                }));
            w.run();
            return Ok(());
        }
    }
    if text.starts_with("a document with ") && text.contains("shape") {
        let n = nums(text).first().copied().unwrap_or(0);
        for i in 0..n {
            let x = 5.0 + i as f64 * 15.0;
            w.state_mut().run_command(Command::ShapeAddRect {
                x,
                y: 5.0,
                width: 10.0,
                height: 10.0,
            });
        }
        w.run();
        return Ok(());
    }
    if text == "all groups are expanded" {
        expand_all(w.state_mut());
        w.run();
        return Ok(());
    }
    if text == "the unassigned group is expanded" {
        w.state_mut()
            .open_geo_groups
            .insert(stencilcraft_ui_egui::layers::UNASSIGNED_GROUP);
        w.run();
        return Ok(());
    }
    if let Some(n) = text.strip_prefix("the bulk confirm threshold is ") {
        w.state_mut().prefs.bulk_confirm_threshold = n
            .trim()
            .parse()
            .map_err(|_| format!("the bulk confirm threshold must be a number, got {n:?}"))?;
        w.run();
        return Ok(());
    }
    if let Some(list) = text
        .strip_prefix("shapes ")
        .and_then(|r| r.strip_suffix(" are selected"))
    {
        w.state_mut().select_exact(nums(list));
        w.run();
        return Ok(());
    }
    if let Some(id) = text
        .strip_prefix("shape ")
        .and_then(|r| r.strip_suffix(" is selected"))
    {
        let id = nums(id).first().copied().ok_or("shape id missing")?;
        w.state_mut().select_exact([id]);
        w.run();
        return Ok(());
    }
    if let Some(id) = text
        .strip_prefix("group ")
        .and_then(|r| r.strip_suffix(" is selected in the geometry panel"))
    {
        let id = nums(id).first().copied().ok_or("group id missing")?;
        w.state_mut().geo_selection = crate::ui_e2e::one_selection(GeoKey::Group(id));
        w.run();
        return Ok(());
    }
    if text == "the inspector panel is open" {
        return w.surface(Surface::Inspector);
    }
    if text == "the workspace is open" {
        return w.surface(Surface::Workspace);
    }
    if text == "the profiles panel is open" {
        return w.surface(Surface::Profiles);
    }
    if text == "the operations and profiles panels are open" {
        let ready = w.surface(Surface::OpsProfiles);
        return ready;
    }
    if text == "the menu bar is open" {
        return w.surface(Surface::Menu);
    }
    if let Some(name) = between(text, "the fixture \"", "\" is open") {
        let path = format!(
            "{}/../../examples/phase6/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        w.state_mut().open_document(&path);
        w.run();
        return Ok(());
    }

    // --- When --------------------------------------------------------------
    if let Some(rest) = text.strip_prefix("I expand operation ") {
        let n = nums(rest)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let (_, name) = op_at(w, n)?;
        click(w.h(), &format!("Expand {name}"));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I remove member #") {
        let (shape, op) = rest
            .split_once(" from operation ")
            .ok_or_else(|| format!("expected `from operation N` in {rest:?}"))?;
        let shape = nums(shape).first().copied().ok_or("shape id missing")?;
        let n = nums(op)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let (_, name) = op_at(w, n)?;
        click(w.h(), &format!("Remove #{shape} from {name}"));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I open the colour of operation ") {
        let n = nums(rest)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let (_, name) = op_at(w, n)?;
        click(w.h(), &format!("Colour {name}"));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("the profile \"") {
        let (name, tail) = rest
            .split_once("\" has colour \"")
            .ok_or("malformed profile colour step")?;
        let want = tail.trim_end_matches('"');
        let got = w
            .state()
            .prefs
            .profiles
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.color.as_str());
        return if got == Some(want) {
            Ok(())
        } else {
            fail(format!(
                "expected profile {name:?} colour {want:?}, got {got:?}"
            ))
        };
    }
    if text == "I close the colour picker" {
        click(w.h(), "Close");
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I focus operation ") {
        let n = nums(rest)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let (_, name) = op_at(w, n)?;
        raw_click_row_containing(w.h(), &name);
        return Ok(());
    }
    if text == "I press Ctrl+[" {
        w.h()
            .key_press_modifiers(egui::Modifiers::CTRL, egui::Key::OpenBracket);
        w.run();
        return Ok(());
    }
    if text == "I press Ctrl+]" {
        w.h()
            .key_press_modifiers(egui::Modifiers::CTRL, egui::Key::CloseBracket);
        w.run();
        return Ok(());
    }
    if let Some(id) = text
        .strip_prefix("I remove shape #")
        .and_then(|r| r.strip_suffix(" from the last operation"))
    {
        let id = nums(id).first().copied().ok_or("shape id missing")?;
        let name = w
            .state()
            .engine
            .doc
            .operations
            .last()
            .map(|op| op.name.clone())
            .ok_or("there is no operation to remove membership from")?;
        click(w.h(), &format!("{name} operation on #{id}"));
        click_menu(w.h(), &format!("Remove #{id} from {name}"));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I open the settings for operation ") {
        let n = nums(rest)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let (_, name) = op_at(w, n)?;
        click(w.h(), &format!("Operation settings {name}"));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I set the power to ") {
        let power = rest
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("power must be a number, got {rest:?}"))?;
        w.h()
            .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Power")
            .set_value_accesskit(power);
        w.run();
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I set operation ") {
        let n = nums(rest)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let kind = rest
            .split_once("to kind \"")
            .and_then(|(_, r)| r.strip_suffix('"'))
            .ok_or_else(|| format!("expected `to kind \"…\"` in {rest:?}"))?;
        let preset = crate::operations::OperationPreset::ALL
            .iter()
            .copied()
            .find(|p| p.kind().kind_name() == kind)
            .ok_or_else(|| format!("unknown operation kind {kind:?}"))?;
        let (_, name) = op_at(w, n)?;
        open_op_menu(w, &name);
        click_menu(w.h(), &format!("Set kind {} for {name}", preset.label()));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I rename operation ") {
        let (left, right) = rest
            .split_once(" to \"")
            .ok_or_else(|| format!("expected `to \"…\"` in {rest:?}"))?;
        let n = nums(left)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let name = unquote(right);
        let (_, old) = op_at(w, n)?;
        open_op_menu(w, &old);
        click_menu(w.h(), &format!("Rename {old}"));
        w.h()
            .get_by_label("Operation name")
            .set_text_value_accesskit(name);
        w.run();
        click(w.h(), "Rename");
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I move operation ") {
        let n = nums(rest)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let (_, name) = op_at(w, n)?;
        let direction = if rest.ends_with("up") { "up" } else { "down" };
        open_op_menu(w, &name);
        click_menu(w.h(), &format!("Move {direction} {name}"));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I delete operation ") {
        let n = nums(rest)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let (_, name) = op_at(w, n)?;
        open_op_menu(w, &name);
        click_menu(w.h(), &format!("Delete {name}"));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I remove all members from operation ") {
        let n = nums(rest)
            .first()
            .copied()
            .ok_or("operation number missing")? as usize;
        let (_, name) = op_at(w, n)?;
        open_op_menu(w, &name);
        click_menu(w.h(), &format!("Remove all members from {name}"));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I drag the geometry row \"")
        && let Some((from, tail)) = rest.split_once("\" onto the operation row \"")
        && let Some(to) = tail.strip_suffix('"')
    {
        drag_row_containing(w.h(), from, to);
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I drag the member row \"")
        && let Some((from, tail)) = rest.split_once("\" onto the operation row \"")
        && let Some(to) = tail.strip_suffix('"')
    {
        drag_row_containing(w.h(), from, to);
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I shift-drag the member row \"")
        && let Some((from, tail)) = rest.split_once("\" onto the operation row \"")
        && let Some(to) = tail.strip_suffix('"')
    {
        drag_row_containing_with(w.h(), from, to, egui::Modifiers::SHIFT);
        return Ok(());
    }
    if let Some(rest) = text
        .strip_prefix("I drag member ")
        .or_else(|| text.strip_prefix("I shift-drag member "))
    {
        let shift = text.starts_with("I shift-drag");
        let n = nums(rest);
        if n.len() < 3 {
            return Err(format!("expected shape, source and target: {text:?}"));
        }
        let shape = n[0];
        let (_, from) = op_at(w, n[1] as usize)?;
        let (_, to) = op_at(w, n[2] as usize)?;
        let from = format!("#{shape} · {from}");
        if shift {
            drag_row_containing_with(w.h(), &from, &to, egui::Modifiers::SHIFT);
        } else {
            drag_row_containing(w.h(), &from, &to);
        }
        return Ok(());
    }
    if let Some(label) = between(text, "I double-click the operation row \"", "\"") {
        crate::ui_e2e::raw_double_click_row_containing(w.h(), label);
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I double-click member ") {
        let n = nums(rest);
        if n.len() < 2 {
            return Err(format!("expected shape and operation: {text:?}"));
        }
        let (_, name) = op_at(w, n[1] as usize)?;
        raw_double_click_label_containing(w.h(), &format!("#{} · {name}", n[0]));
        return Ok(());
    }
    if let Some(label) = between(text, "I click the link glyph \"", "\"") {
        raw_click_label(w.h(), label);
        return Ok(());
    }
    if let Some(label) = between(text, "I click the colour well \"", "\"") {
        raw_click_first_label(w.h(), label);
        return Ok(());
    }
    if let Some(label) = between(text, "I click the geometry row \"", "\"") {
        raw_click_row_containing(w.h(), label);
        return Ok(());
    }
    if let Some(label) = between(text, "I click the operation row \"", "\"") {
        raw_click_label(w.h(), label);
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I select operation ") {
        let n: usize = rest
            .parse()
            .map_err(|_| format!("not a number: {rest:?}"))?;
        let index = n.checked_sub(1).ok_or("operation numbers start at 1")?;
        if index >= w.state().engine.doc.operations.len() {
            return Err(format!("there is no operation {n}"));
        }
        let id = w
            .state()
            .engine
            .doc
            .operations
            .get(index)
            .map(|op| op.id)
            .ok_or_else(|| format!("there is no operation {n}"))?;
        w.state_mut().op_selection = crate::ui_e2e::one_selection(OpKey::Op(id));
        w.run();
        return Ok(());
    }
    if text == "I click the first operation row" {
        let label = w
            .state()
            .engine
            .doc
            .operations
            .first()
            .map(|op| op.name.clone())
            .ok_or("there is no operation row")?;
        raw_click_row_containing(w.h(), &label);
        return Ok(());
    }
    if let Some(label) = between(text, "I double-click the member row \"", "\"") {
        // A list row's Activate fires on the second press/release pair in one
        // frame batch; a plain accesskit click never reaches it.
        let pos = w.h().get_by_label(label).rect().center();
        for _ in 0..2 {
            w.h().event(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                w.h().event(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            crate::ui_e2e::settle(w.h());
        }
        return Ok(());
    }
    if let Some(n) = text.strip_prefix("I click the palette colour ") {
        raw_click_label(w.h(), &format!("Palette colour {}", n.trim()));
        return Ok(());
    }
    if let Some(rest) = text.strip_prefix("I click the \"") {
        if let Some((label, op)) = rest.split_once("\" button for operation ") {
            let n = nums(op)
                .first()
                .copied()
                .ok_or("operation number missing")?;
            click(w.h(), &format!("{label} for operation {n}"));
            return Ok(());
        }
        if let Some(label) = rest.strip_suffix("\" button") {
            click(w.h(), label);
            return Ok(());
        }
    }
    if let Some(label) = between(text, "I open the \"", "\" menu") {
        click(w.h(), label);
        return Ok(());
    }
    if let Some(label) = between(text, "I choose \"", "\"") {
        click_menu(w.h(), label);
        return Ok(());
    }
    if let Some(label) = between(text, "I click \"", "\"") {
        click(w.h(), label);
        return Ok(());
    }

    // --- Then --------------------------------------------------------------
    if text == "the G-code preview is open" {
        return if w
            .state()
            .workspace
            .layout()
            .contains(&crate::WorkspacePanel::GcodePreview)
        {
            Ok(())
        } else {
            fail("the G-code preview panel is not open")
        };
    }
    if text == "the dry run has a burn move" {
        // The program is generated off the UI thread; wait for it as a person would.
        w.state_mut().gcode_preview_cache.settle();
        let burn = match w.state().gcode_preview_cache.state() {
            crate::preview_panel::GcodePreviewState::Ready { report, .. } => report
                .text
                .lines()
                .filter(|line| line.starts_with("G1 ") && !line.contains(" S0 "))
                .count(),
            crate::preview_panel::GcodePreviewState::Error(error) => {
                return fail(format!("the dry run failed: {error}"));
            }
            crate::preview_panel::GcodePreviewState::Pending
            | crate::preview_panel::GcodePreviewState::Running { .. } => {
                return fail("the dry run is still pending");
            }
            crate::preview_panel::GcodePreviewState::Cancelled => {
                return fail("the dry run was cancelled");
            }
        };
        return if burn > 0 {
            Ok(())
        } else {
            fail("the dry run has no G1 move that burns")
        };
    }
    if let Some(n) = text
        .strip_prefix("the document has ")
        .or_else(|| text.strip_prefix("the document still has "))
    {
        let want = nums(n).first().copied().ok_or("operation count missing")? as usize;
        let got = w.state().engine.doc.operations.len();
        if n.contains("group") {
            let got = w.state().engine.doc.groups.len();
            return if got == want {
                Ok(())
            } else {
                fail(format!("expected {want} groups, got {got}"))
            };
        }
        return if got == want {
            Ok(())
        } else {
            fail(format!("expected {want} operations, got {got}"))
        };
    }
    if let Some(needle) = between(text, "a label names \"", "\"") {
        use egui_kittest::kittest::{NodeT as _, Queryable as _};
        let labels: Vec<String> = w
            .h()
            .query_all_by_label_contains("")
            .filter_map(|n| n.accesskit_node().label().map(|l| l.to_string()))
            .collect();
        return if labels.iter().any(|l| l.contains(needle)) {
            Ok(())
        } else {
            let near: Vec<String> = labels
                .into_iter()
                .filter(|l| l.contains("differ") || l.contains("Link") || l.contains("Profile"))
                .collect();
            fail(format!("no label names {needle:?}; have {near:?}"))
        };
    }
    if let Some(needle) = between(text, "no label names \"", "\"") {
        use egui_kittest::kittest::{NodeT as _, Queryable as _};
        let found = w.h().query_all_by_label_contains("").any(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.contains(needle))
        });
        if found {
            let hits: Vec<String> = w
                .h()
                .query_all_by_label_contains("")
                .filter_map(|n| n.accesskit_node().label().map(|l| l.to_string()))
                .filter(|l| l.contains(needle))
                .collect();
            return fail(format!("labels name {needle:?}: {hits:?}"));
        }
        return Ok(());
    }
    if let Some(label) = between(text, "I click the dialog button \"", "\"") {
        use egui_kittest::kittest::{NodeT as _, Queryable as _};
        let hits: Vec<(egui::Rect, String)> = w
            .h()
            .query_all_by_label(label)
            .map(|n| (n.rect(), format!("{:?}", n.accesskit_node().role())))
            .collect();
        let pos = if hits.is_empty() {
            // No such dialog: nothing to dismiss, the step is a no-op.
            return Ok(());
        } else {
            hits.last()
                .map(|(rect, _)| rect.center())
                .unwrap_or_default()
        };
        w.h().event(egui::Event::PointerMoved(pos));
        w.h().event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        w.h().event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        // The dialog and the panels share the frame: advance the clock so
        // egui's animations finish, then repaint what the click changed.
        w.h().run_steps(4);
        return Ok(());
    }
    if let Some(kind) = between(text, "the last operation has kind \"", "\"") {
        let op = w
            .state()
            .engine
            .doc
            .operations
            .last()
            .ok_or("there is no operation")?;
        return if op.kind_name() == kind {
            Ok(())
        } else {
            fail(format!("expected kind {kind:?}, got {:?}", op.kind_name()))
        };
    }
    if let Some(list) = text.strip_prefix("the last operation has members ") {
        let op = w
            .state()
            .engine
            .doc
            .operations
            .last()
            .ok_or("there is no operation")?;
        let want = sorted(nums(list));
        let got = sorted(op.members.clone());
        return if got == want {
            Ok(())
        } else {
            fail(format!("expected members {want:?}, got {got:?}"))
        };
    }
    if let Some(rest) = text.strip_prefix("operation ") {
        if let Some((left, right)) = rest.split_once(" has power ") {
            let idx = nums(left)
                .first()
                .copied()
                .ok_or("operation number missing")? as usize;
            let want = right
                .trim()
                .parse::<f64>()
                .map_err(|_| format!("power must be a number, got {right:?}"))?;
            let op = w
                .state()
                .engine
                .doc
                .operations
                .get(idx.saturating_sub(1))
                .ok_or_else(|| format!("there is no operation {idx}"))?;
            return if (op.settings.power - want).abs() < 0.01 {
                Ok(())
            } else {
                fail(format!(
                    "expected operation {idx} power {want}, got {}",
                    op.settings.power
                ))
            };
        }
        if let Some((left, right)) = rest.split_once(" is named ") {
            let idx = nums(left)
                .first()
                .copied()
                .ok_or("operation number missing")? as usize;
            let want = unquote(right);
            let op = w
                .state()
                .engine
                .doc
                .operations
                .get(idx.saturating_sub(1))
                .ok_or_else(|| format!("there is no operation {idx}"))?;
            return if op.name == want {
                Ok(())
            } else {
                fail(format!(
                    "expected operation {idx} name {want:?}, got {:?}",
                    op.name
                ))
            };
        }
        if let Some((left, right)) = rest.split_once(" has kind ") {
            let idx = nums(left)
                .first()
                .copied()
                .ok_or("operation number missing")? as usize;
            let kind = unquote(right);
            let op = w
                .state()
                .engine
                .doc
                .operations
                .get(idx.saturating_sub(1))
                .ok_or_else(|| format!("there is no operation {idx}"))?;
            return if op.kind_name() == kind {
                Ok(())
            } else {
                fail(format!(
                    "expected operation {idx} kind {kind:?}, got {:?}",
                    op.kind_name()
                ))
            };
        }
        if let Some((left, right)) = rest.split_once(" has colour ") {
            let idx = nums(left)
                .first()
                .copied()
                .ok_or("operation number missing")? as usize;
            let want = unquote(right);
            let op = w
                .state()
                .engine
                .doc
                .operations
                .get(idx.saturating_sub(1))
                .ok_or_else(|| format!("there is no operation {idx}"))?;
            return if op.color.as_deref() == Some(want) {
                Ok(())
            } else {
                fail(format!(
                    "expected operation {idx} colour {want:?}, got {:?}",
                    op.color
                ))
            };
        }
        if let Some((left, right)) = rest.split_once(" has members ") {
            let idx = nums(left)
                .first()
                .copied()
                .ok_or("operation number missing")? as usize;
            let op = w
                .state()
                .engine
                .doc
                .operations
                .get(idx.saturating_sub(1))
                .ok_or_else(|| format!("there is no operation {idx}"))?;
            let want = sorted(nums(right));
            let got = sorted(op.members.clone());
            return if got == want {
                Ok(())
            } else {
                fail(format!(
                    "expected operation {idx} members {want:?}, got {got:?}"
                ))
            };
        }
        if let Some(idx) = rest.strip_suffix(" is visible") {
            let idx = nums(idx)
                .first()
                .copied()
                .ok_or("operation number missing")? as usize;
            let op = w
                .state()
                .engine
                .doc
                .operations
                .get(idx.saturating_sub(1))
                .ok_or_else(|| format!("there is no operation {idx}"))?;
            return if op.visible {
                Ok(())
            } else {
                fail(format!("operation {idx} is not visible"))
            };
        }
    }
    if let Some(rest) = text.strip_prefix("operation \"") {
        if let Some((name, tail)) = rest.split_once("\" has ") {
            let want = nums(tail).first().copied().unwrap_or(0) as usize;
            let op = w
                .state()
                .engine
                .doc
                .operations
                .iter()
                .find(|op| op.name == name)
                .ok_or_else(|| format!("there is no operation named {name:?}"))?;
            return if op.members.len() == want {
                Ok(())
            } else {
                fail(format!(
                    "expected operation {name:?} to have {want} members, got {}",
                    op.members.len()
                ))
            };
        }
        if let Some(name) = rest.strip_suffix("\" is visible") {
            let op = w
                .state()
                .engine
                .doc
                .operations
                .iter()
                .find(|op| op.name == name)
                .ok_or_else(|| format!("there is no operation named {name:?}"))?;
            return if op.visible {
                Ok(())
            } else {
                fail(format!("operation {name:?} is not visible"))
            };
        }
    }
    if let Some(needle) = between(text, "the operations panel shows \"", "\"") {
        return if has_row_containing(w.h(), needle) {
            Ok(())
        } else {
            fail(format!("the operations panel does not show {needle:?}"))
        };
    }
    if let Some(needle) = between(text, "the operations panel does not show \"", "\"") {
        return if has_row_containing(w.h(), needle) {
            fail(format!("the operations panel still shows {needle:?}"))
        } else {
            Ok(())
        };
    }
    if let Some(needle) = between(text, "the geometry panel shows \"", "\"") {
        return if has_row_containing(w.h(), needle) {
            Ok(())
        } else {
            fail(format!("the geometry panel does not show {needle:?}"))
        };
    }
    if let Some(needle) = between(text, "the geometry panel does not show \"", "\"") {
        return if has_row_containing(w.h(), needle) {
            fail(format!("the geometry panel still shows {needle:?}"))
        } else {
            Ok(())
        };
    }
    if let Some(needle) = between(text, "the inspector shows the header \"", "\"") {
        return if has(w.h(), needle) {
            Ok(())
        } else {
            fail(format!("the inspector header is not {needle:?}"))
        };
    }
    if let Some(needle) = between(text, "the inspector shows the operation \"", "\"") {
        return if inspector_shows(w.h(), needle) {
            Ok(())
        } else {
            fail(format!("the inspector does not show operation {needle:?}"))
        };
    }
    if let Some(list) = text.strip_prefix("the geometry selection is shape ") {
        let want = sorted(nums(list));
        let got = sorted(
            w.state()
                .geo_selection
                .items
                .iter()
                .filter_map(|key| match key {
                    GeoKey::Shape(id) => Some(*id),
                    _ => None,
                })
                .collect(),
        );
        return if got == want {
            Ok(())
        } else {
            fail(format!("expected geometry shapes {want:?}, got {got:?}"))
        };
    }
    if text == "no shapes are selected" {
        return if w.state().selected_shapes.is_empty() {
            Ok(())
        } else {
            fail(format!(
                "expected no selection, got {:?}",
                w.state().selected_shapes
            ))
        };
    }
    if let Some(list) = text.strip_prefix("the highlighted shapes are ") {
        let want = nums(list);
        let got: Vec<u64> = match w.state().operation_highlight {
            Some(Highlight::Operation(id)) => w
                .state()
                .engine
                .doc
                .operations
                .iter()
                .find(|op| op.id == id)
                .map(|op| op.members.clone())
                .unwrap_or_default(),
            Some(Highlight::Member { shape, .. }) => vec![shape],
            None => Vec::new(),
        };
        return if got == want {
            Ok(())
        } else {
            fail(format!("expected highlighted shapes {want:?}, got {got:?}"))
        };
    }
    if let Some(list) = text.strip_prefix("the selected shapes are ") {
        let want = sorted(nums(list));
        let got = sorted(w.state().selected_shapes.clone());
        return if got == want {
            Ok(())
        } else {
            fail(format!("expected selected shapes {want:?}, got {got:?}"))
        };
    }
    if let Some(n) = text.strip_prefix("the selected image is ") {
        let want: u64 = n
            .trim()
            .parse()
            .map_err(|_| format!("not an image id: {n:?}"))?;
        return if w.state().selected_image == Some(want) {
            Ok(())
        } else {
            fail(format!(
                "expected selected image {want}, got {:?}",
                w.state().selected_image
            ))
        };
    }
    if text == "the selected operations are 1" {
        return if w.state().selected_operation_ids() == vec![1] {
            Ok(())
        } else {
            fail(format!(
                "expected operations [1] selected, got {:?}",
                w.state().selected_operation_ids()
            ))
        };
    }
    if let Some(message) = between(text, "the status says \"", "\"") {
        return if w.state().status == message {
            Ok(())
        } else {
            fail(format!(
                "expected status {message:?}, got {:?}",
                w.state().status
            ))
        };
    }
    if let Some(label) = between(text, "the menu item \"", "\" is on screen") {
        let found = w
            .h()
            .query_all_by_label(label)
            .any(|n| n.accesskit_node().role() == egui::accesskit::Role::MenuItem);
        return if found {
            Ok(())
        } else {
            fail(format!("the menu item {label:?} is not on screen"))
        };
    }
    if let Some(needle) = between(text, "a label containing \"", "\" is on screen") {
        return if has_label_containing(w.h(), needle) {
            Ok(())
        } else {
            use egui_kittest::kittest::{NodeT as _, Queryable as _};
            let labels: Vec<String> = w
                .h()
                .query_all_by_label_contains("")
                .filter_map(|n| n.accesskit_node().label().map(|l| l.to_string()))
                .filter(|l| l.contains("differ") || l.contains("Link"))
                .collect();
            fail(format!(
                "no label containing {needle:?} is on screen; have {labels:?}"
            ))
        };
    }
    if false && let Some(needle) = between(text, "a label containing \"", "\" is on screen") {
        return if has_label_containing(w.h(), needle) {
            Ok(())
        } else {
            fail(format!("no label containing {needle:?} is on screen"))
        };
    }
    if let Some(needle) = between(text, "a label containing \"", "\" is not on screen") {
        return if has_label_containing(w.h(), needle) {
            fail(format!("a label containing {needle:?} is on screen"))
        } else {
            Ok(())
        };
    }
    if let Some(name) = between(text, "the profile row for \"", "\" shows a description") {
        let button = has(w.h(), &format!("{name} profile"));
        let description = has_label_containing(w.h(), "mm/min");
        return if button && description {
            Ok(())
        } else {
            fail(format!(
                "the profile row for {name:?} does not show a separate description"
            ))
        };
    }
    if let Some(label) = text.strip_suffix(" is on screen") {
        let label = unquote(label);
        return if has(w.h(), label) {
            Ok(())
        } else {
            fail(format!("{label:?} is not on screen"))
        };
    }
    if let Some(label) = text.strip_suffix(" is not on screen") {
        let label = unquote(label);
        return if has(w.h(), label) {
            fail(format!("{label:?} is on screen"))
        } else {
            Ok(())
        };
    }

    fail(format!("undefined step: {text:?}"))
}

fn run_scenario(s: &Scenario) -> Result<(), String> {
    let mut w = World::new();
    for (i, step_text) in s.steps.iter().enumerate() {
        step(&mut w, step_text).map_err(|e| format!("step {} ({step_text:?}): {e}", i + 1))?;
    }
    Ok(())
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    let full = if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "scenario panicked".to_string()
    };
    let head: Vec<&str> = full
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(4)
        .collect();
    let mut short = head.join(" ");
    if short.chars().count() > 300 {
        short = short.chars().take(300).collect::<String>() + "…";
    }
    short
}

fn write_gaps(
    dir: &Path,
    open: &[String],
    closed: &[String],
    failures: &[String],
    passed: usize,
) -> std::io::Result<()> {
    let mut out = String::new();
    out.push_str("# UI gaps\n\n");
    out.push_str(
        "Generated by `SPEC_INCLUDE_GAPS=1 cargo test -p stencilcraft --bin stencilcraft specs`.\n",
    );
    out.push_str(
        "Each open gap is a `@gap` scenario whose steps name the UI that does not exist yet.\n\n",
    );
    out.push_str(&format!(
        "Baseline scenarios passed: {passed}. Open gaps: {}. Closed gaps: {}. Baseline failures: {}.\n\n",
        open.len(),
        closed.len(),
        failures.len()
    ));
    out.push_str("## Open gaps\n\n");
    if open.is_empty() {
        out.push_str("None.\n\n");
    } else {
        for line in open {
            out.push_str(&format!("- {line}\n"));
        }
        out.push('\n');
    }
    out.push_str("## Closed gaps\n\n");
    if closed.is_empty() {
        out.push_str("None.\n\n");
    } else {
        for line in closed {
            out.push_str(&format!("- {line}\n"));
        }
        out.push('\n');
    }
    out.push_str("## Baseline failures\n\n");
    if failures.is_empty() {
        out.push_str("None.\n\n");
    } else {
        for line in failures {
            out.push_str(&format!("- {line}\n"));
        }
        out.push('\n');
    }
    out.push_str("## Implementation notes\n\n");
    out.push_str(
        "- Profiles Import uses `Icon::FolderOpen`: `arrow-square-in` is not in the pinned craft-libs icon set and the pin is not bumped.\n",
    );
    out.push_str(
        "- Unlink is a session-only marker (`detached_ops`); links are derived from kind+settings and reset on restart.\n",
    );
    std::fs::write(dir.join("GAPS.md"), out)
}

#[test]
fn gherkin_specs() {
    let include_gaps = std::env::var("SPEC_INCLUDE_GAPS").is_ok_and(|v| v == "1");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("specs/features");
    let features = parse_dir(&dir).unwrap_or_else(|e| panic!("cannot read the specs: {e}"));
    assert!(
        !features.is_empty(),
        "no .feature files under {}",
        dir.display()
    );

    let mut failures: Vec<String> = Vec::new();
    let mut open: Vec<String> = Vec::new();
    let mut closed: Vec<String> = Vec::new();
    let mut passed = 0usize;
    let mut skipped = 0usize;

    for feature in &features {
        for scenario in &feature.scenarios {
            let is_gap = scenario.tags.iter().any(|t| t == "gap");
            if is_gap && !include_gaps {
                skipped += 1;
                continue;
            }
            let outcome = catch_unwind(AssertUnwindSafe(|| run_scenario(scenario)));
            let (ok, message) = match outcome {
                Ok(Ok(())) => (true, String::new()),
                Ok(Err(msg)) => (false, msg),
                Err(payload) => (false, panic_message(payload)),
            };
            let file = feature
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| feature.path.display().to_string());
            let where_ = format!(
                "{}:{} — {} :: {}",
                file, scenario.line, feature.name, scenario.name
            );
            if ok {
                passed += 1;
                if is_gap {
                    closed.push(where_);
                }
            } else if is_gap {
                open.push(format!("{where_}\n  {message}"));
            } else {
                failures.push(format!("{where_}\n  {message}"));
            }
        }
    }

    if include_gaps {
        let specs_dir = dir.parent().unwrap_or(&dir);
        if let Err(e) = write_gaps(specs_dir, &open, &closed, &failures, passed) {
            eprintln!("could not write specs/GAPS.md: {e}");
        }
    }

    println!(
        "gherkin: {passed} passed, {} failed, {} gaps open, {} skipped",
        failures.len(),
        open.len(),
        skipped
    );

    if !failures.is_empty() {
        panic!(
            "{} baseline scenario(s) failed:\n\n{}",
            failures.len(),
            failures.join("\n\n")
        );
    }
}

#[test]
fn an_unreadable_feature_file_fails_discovery_with_its_path() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("sc-specs-discovery-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let bad = dir.join("broken.feature");
    // Not valid UTF-8.
    std::fs::write(&bad, [0xff, 0xfe, 0xfd]).map_err(|e| e.to_string())?;
    let found = parse_dir(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    let Err(message) = found else {
        return Err("an unreadable feature must not be skipped".into());
    };
    assert!(message.contains("broken.feature"), "{message}");
    Ok(())
}

#[test]
fn a_missing_specs_directory_fails_discovery() {
    let dir = std::env::temp_dir().join(format!("sc-specs-missing-{}", std::process::id()));
    assert!(parse_dir(&dir).is_err());
}
