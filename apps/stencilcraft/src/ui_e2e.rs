use crate::StencilApp;
use crate::bulk::{BulkKind, SimilarBy};
use crate::operations;
use crate::rows::{GeoKey, Highlight};
use crate::ui_e2e;
use craft_ui::contract::{Scroll, ShowContainer as _};
use craft_ui::layout_components::{Row, Stack};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;
use stencilcraft_ui_egui::layers::UNASSIGNED_GROUP;

pub(crate) type App = Harness<'static, StencilApp>;

/// Boot the app with the layers panel (geometry + operations) mounted as the
/// only surface. Tall enough that both lists are inside the viewport.
/// A selection of exactly one key, as a click leaves it.
pub(crate) fn one_selection<K: Clone>(key: K) -> craft_behavior::Selection<K> {
    craft_behavior::Selection::new(vec![key.clone()], Some(key.clone()), Some(key))
}

pub(crate) fn boot() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([680.0, 800.0])
        .with_step_dt(0.05)
        .with_max_steps(40)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| {
                        // The split panels each fill the space they are given, so the
                        // harness caps Geometry to keep Operations reachable below it.
                        Stack::new()
                            .room_height(360.0)
                            .show(ui, |ui, _| app.geometry_panel(ui));
                        app.operations_panel(ui);
                        app.operation_overlays(ui);
                    });
            },
            app,
        );
    h.run();
    h
}

/// Boot the app with the inspector panel mounted as the only surface.
pub(crate) fn boot_inspector() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([680.0, 800.0])
        .with_step_dt(0.05)
        .with_max_steps(40)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| app.inspector_panel(ui));
            },
            app,
        );
    h.run();
    h
}

/// Boot the app with the geometry/operations list beside the inspector, so a
/// scenario can click a row on one side and assert the other.
pub(crate) fn boot_workspace() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([980.0, 800.0])
        .with_step_dt(0.05)
        .with_max_steps(40)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Row::new().fill().show(ui, |ui, _| {
                    Stack::new().fill().show(ui, |ui, _| {
                        Stack::new()
                            .room_height(360.0)
                            .scroll(Scroll::vertical())
                            .show(ui, |ui, _| app.geometry_panel(ui));
                        Stack::new()
                            .fill()
                            .scroll(Scroll::vertical())
                            .show(ui, |ui, _| app.operations_panel(ui));
                    });
                    Stack::new()
                        .fill()
                        .scroll(Scroll::vertical())
                        .show(ui, |ui, _| app.inspector_panel(ui));
                });
                app.operation_overlays(ui);
            },
            app,
        );
    h.run();
    h
}

/// Boot the app with the Profiles panel mounted as the only surface.
pub(crate) fn boot_profiles() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([680.0, 800.0])
        .with_step_dt(0.05)
        .with_max_steps(40)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| app.profiles_panel(ui));
                app.operation_overlays(ui);
            },
            app,
        );
    h.run();
    h
}

/// Boot with Operations and Profiles stacked: select an operation, then link
/// it to a profile's defaults from the Profiles panel.
pub(crate) fn boot_ops_profiles() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([680.0, 900.0])
        .with_step_dt(0.05)
        .with_max_steps(40)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| {
                        Stack::new()
                            .room_height(600.0)
                            .show(ui, |ui, _| app.operations_panel(ui));
                        app.profiles_panel(ui);
                        app.operation_overlays(ui);
                    });
            },
            app,
        );
    h.run();
    h
}

/// Boot the app with the menu bar mounted, for menu reachability scenarios.
pub(crate) fn boot_menu() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([980.0, 700.0])
        .with_step_dt(0.05)
        .with_max_steps(40)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                app.top_panel(ui);
            },
            app,
        );
    h.run();
    h
}

pub(crate) fn click(h: &mut App, label: &str) {
    h.get_by_label(label).click();
    h.run();
    h.run();
}

/// Menu entries expose both the host `MenuItem` node and its inner button;
/// click the `MenuItem` so a label shared with a row button is unambiguous.
pub(crate) fn click_menu(h: &mut App, label: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::MenuItem, label)
        .click();
    h.run();
}

/// A raw pointer click at `pos` — list rows and toggle cells only sense real
/// pointer press/release frames, which `Node::click` does not produce.
pub(crate) fn raw_click(h: &mut App, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    h.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.run();
    h.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run();
}

/// A right click on the first row containing `needle`: opens the row's context menu.
pub(crate) fn raw_context_click_row_containing(h: &mut App, needle: &str) {
    let pos = h
        .query_all_by_label_contains(needle)
        .find(|n| is_row(n, |l| l.contains(needle)))
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no row containing {needle:?}"));
    secondary_click(h, pos);
    h.run();
}

fn secondary_click(h: &mut App, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(3);
    }
}

/// Click a list row or toggle cell by its accessible label.
pub(crate) fn raw_click_label(h: &mut App, label: &str) {
    let pos = h.get_by_label(label).rect().center();
    raw_click(h, pos);
}

/// Click the first node with `label`; some composites (a `ColorPopover`)
/// expose the same label on the well and its wrapper group.
pub(crate) fn raw_click_first_label(h: &mut App, label: &str) {
    let pos = h
        .query_all_by_label_contains(label)
        .next()
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no label containing {label:?}"));
    raw_click(h, pos);
}

pub(crate) fn has_label_containing(h: &App, needle: &str) -> bool {
    h.query_all_by_label_contains(needle).next().is_some()
}

/// Double-click the first node whose accessible name contains `needle`.
pub(crate) fn raw_double_click_label_containing(h: &mut App, needle: &str) {
    let pos = h
        .query_all_by_label_contains(needle)
        .next()
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no label containing {needle:?}"));
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run();
    }
}

/// Double-click the first list row (not a chip or button) whose name contains `needle`.
pub(crate) fn raw_double_click_row_containing(h: &mut App, needle: &str) {
    let pos = h
        .query_all_by_label_contains(needle)
        .find(|n| is_row(n, |l| l.contains(needle)))
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no row containing {needle:?}"));
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run();
    }
}

/// Click the first list row whose accessible name contains `needle`.
pub(crate) fn raw_click_row_containing(h: &mut App, needle: &str) {
    let pos = h
        .query_all_by_label_contains(needle)
        .find(|n| is_row(n, |l| l.contains(needle)))
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no row containing {needle:?}"));
    raw_click(h, pos);
}

/// Drag the first row containing `from` onto the first row containing `to`
/// with real pointer events, so the source list starts its `ListDrag`
/// payload and the target panel takes it on release.
pub(crate) fn drag_row_containing(h: &mut App, from: &str, to: &str) {
    drag_row_containing_with(h, from, to, egui::Modifiers::NONE);
}

pub(crate) fn drag_row_containing_with(
    h: &mut App,
    from: &str,
    to: &str,
    modifiers: egui::Modifiers,
) {
    let center = |h: &App, needle: &str| {
        h.query_all_by_label_contains(needle)
            .find(|n| is_row(n, |l| l.contains(needle)))
            .map(|n| n.rect().center())
            .unwrap_or_else(|| panic!("no row containing {needle:?}"))
    };
    let start = center(h, from);
    let end = center(h, to);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    h.event(egui::Event::ModifiersChanged(modifiers));
    h.event(egui::Event::PointerMoved(start));
    h.event(button(start, true));
    h.run();
    h.event(egui::Event::PointerMoved(start + (end - start) * 0.5));
    h.run();
    h.event(egui::Event::PointerMoved(end));
    h.run();
    h.event(button(end, false));
    h.run();
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run();
}

/// `query_by_label` panics on multiple matches, so presence checks go through
/// `query_all`.
pub(crate) fn has(h: &App, label: &str) -> bool {
    h.query_all_by_label(label).next().is_some()
}

/// Rows are `TreeItem` nodes whose accessible name contains the label.
fn is_row(n: &egui_kittest::Node<'_>, matches: impl Fn(&str) -> bool) -> bool {
    let node = n.accesskit_node();
    node.role() == egui::accesskit::Role::TreeItem && node.label().is_some_and(|l| matches(&l))
}

pub(crate) fn has_row_containing(h: &App, needle: &str) -> bool {
    h.query_all_by_label_contains(needle)
        .any(|n| is_row(&n, |l| l.contains(needle)))
}

/// A nested fixture through the public command surface: three rects (the
/// engine's `shape.add-rect` also ensures one Cut operation over them), an
/// "inner" group over shapes 1-2, an "outer" group over inner + shape 3.
pub(crate) fn add_nested_fixture(app: &mut StencilApp) {
    for (x, y) in [(5.0, 5.0), (20.0, 5.0), (40.0, 5.0)] {
        app.run_command(Command::ShapeAddRect {
            x,
            y,
            width: 10.0,
            height: 10.0,
        });
    }
    let inner = match app
        .engine
        .run(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![1, 2],
            groups: vec![],
            name: "inner".to_string(),
        }))
        .expect("group.create inner")
    {
        stencilcraft_engine::Effect::Document(
            stencilcraft_engine::document::DocumentEffect::GroupCreated { id },
        ) => id,
        other => panic!("expected GroupCreated, got {other:?}"),
    };
    let _outer = app
        .engine
        .run(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![3],
            groups: vec![inner],
            name: "outer".to_string(),
        }))
        .expect("group.create outer");
}

/// Expand every group so the nested rows are on screen.
pub(crate) fn expand_all(app: &mut StencilApp) {
    app.open_geo_groups = app
        .engine
        .doc
        .groups
        .iter()
        .map(|g| g.id)
        .chain([UNASSIGNED_GROUP])
        .collect();
}

/// The whole app, dock and all, headless: what the window runs. It repaints
/// continuously, so tests advance a fixed number of frames.
fn boot_app() -> egui_kittest::Harness<'static, StencilApp> {
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(0.05)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_eframe(|_cc| StencilApp::new(None));
    h.run_steps(8);
    h
}

#[test]
fn real_dock_double_click_on_operation_row_highlights() {
    let mut h = boot_app();
    add_nested_fixture(h.state_mut());
    h.state_mut().select_exact([2]);
    h.run_steps(8);
    let name = h.state().engine.doc.operations[0].name.clone();
    let pos = h
        .query_all_by_label_contains(&name)
        .find(|n| is_row(n, |l| l.starts_with(&name)))
        .map(|n| n.rect().center())
        .expect("operation row on screen");
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run_steps(3);
    }
    assert!(
        h.state().operation_highlight.is_some(),
        "highlight after double-click in the real dock"
    );
    assert_eq!(h.state().selected_shapes, vec![2], "selection kept");
}

#[test]
fn real_dock_double_click_on_member_row_highlights_only_that_shape() {
    let mut h = boot_app();
    add_nested_fixture(h.state_mut());
    let op_id = h.state().engine.doc.operations[0].id;
    h.state_mut().open_ops.insert(op_id);
    h.run_steps(8);
    let pos = h
        .query_all_by_label_contains("#2 ·")
        .find(|n| is_row(n, |l| l.starts_with("#2 ·")))
        .map(|n| n.rect().center())
        .expect("member row on screen");
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run_steps(3);
    }
    assert_eq!(
        h.state().operation_highlight,
        Some(Highlight::Member {
            op: op_id,
            shape: 2
        })
    );
    assert!(h.state().selected_shapes.is_empty());
}

#[test]
fn real_dock_exact_selection_is_not_widened_to_the_group_each_frame() {
    let mut h = boot_app();
    add_nested_fixture(h.state_mut());
    h.state_mut().select_exact([2]);
    h.run_steps(10);
    assert_eq!(h.state().selected_shapes, vec![2]);
}

#[test]
fn real_dock_select_similar_uses_the_geometry_colour_not_the_operation() {
    let mut h = boot_app();
    add_nested_fixture(h.state_mut());
    // Shape 3 sits in a different operation but has the same own colour as shape 1;
    // shape 2 has another colour. Operations play no part in "similar".
    let cut = h.state().engine.doc.operations[0].id;
    h.state_mut()
        .run_command(Command::Document(DocumentCommand::OperationRemoveMembers {
            id: cut,
            ids: vec![3],
        }));
    h.state_mut()
        .run_command(Command::Document(DocumentCommand::OperationCreate {
            name: "engrave".to_string(),
            kind: stencilcraft_doc::OperationKind::Engrave,
            settings: Default::default(),
            color: None,
            icon: None,
            members: vec![3],
        }));
    for (id, hex) in [(1, "#FF0000"), (2, "#00ff00"), (3, "#ff0000")] {
        h.state_mut().run_command(Command::Production(
            stencilcraft_engine::ProductionCommand::SetProduction {
                ids: vec![id],
                operation: None,
                line_color: Some(hex.to_string()),
                fill_color: None,
                material: None,
                send: None,
                clear: Vec::new(),
            },
        ));
    }
    h.state_mut().select_exact([1]);
    h.run_steps(8);
    h.get_by_label("Select similar").click();
    h.run_steps(5);
    h.get_by_role_and_label(egui::accesskit::Role::MenuItem, "Same stroke")
        .click();
    h.run_steps(5);
    let mut picked = h.state().selected_shapes.clone();
    picked.sort_unstable();
    assert_eq!(
        picked,
        vec![1, 3],
        "same own stroke, whatever the operation"
    );

    let before = h.state().engine.doc.operations.len();
    h.get_by_label("New operation from all selected").click();
    h.run_steps(5);
    let ops = &h.state().engine.doc.operations;
    assert_eq!(ops.len(), before + 1);
    let mut members = ops.last().expect("new operation").members.clone();
    members.sort_unstable();
    assert_eq!(members, vec![1, 3]);
}

#[test]
fn select_similar_groups_shapes_without_a_colour_together() {
    let mut app = StencilApp::new(None);
    add_nested_fixture(&mut app);
    app.select_exact([1]);
    app.select_similar(SimilarBy::Stroke);
    let mut picked = app.selected_shapes.clone();
    picked.sort_unstable();
    assert_eq!(picked, vec![1, 2, 3], "no own colour: all alike");
}

#[test]
fn a_new_operation_takes_the_colour_of_the_profile_it_links_to() {
    let mut app = StencilApp::new(None);
    add_nested_fixture(&mut app);
    let cut = app
        .prefs
        .profiles
        .iter()
        .position(|p| p.kind == stencilcraft_doc::OperationKind::Cut)
        .expect("a Cut profile");
    app.prefs.profiles[cut].color = "#ccccff".to_string();
    // No operations left, every shape selected, then a new operation.
    let ids: Vec<u64> = app.engine.doc.operations.iter().map(|op| op.id).collect();
    for id in ids {
        app.run_command(Command::Document(DocumentCommand::OperationDelete { id }));
    }
    app.select_exact([1, 2, 3]);
    app.request_bulk(BulkKind::AllSelected);
    let op = app.engine.doc.operations.last().expect("new operation");
    assert_eq!(op.color.as_deref(), Some("#ccccff"));
    assert!(operations::operation_profile(op, &app.prefs.profiles, &app.detached_ops).is_some());
}

#[test]
fn a_linked_operation_is_shown_in_its_profiles_colour() {
    let mut app = StencilApp::new(None);
    add_nested_fixture(&mut app);
    let cut = app
        .prefs
        .profiles
        .iter()
        .position(|p| p.kind == stencilcraft_doc::OperationKind::Cut)
        .expect("a Cut profile");
    app.prefs.profiles[cut].color = "#ccccff".to_string();
    let lilac = egui::Color32::from_rgb(0xcc, 0xcc, 0xff);
    let op = app.engine.doc.operations[0].clone();
    // The operation carries no colour of its own, yet it is linked to the profile.
    assert!(op.color.is_none());
    assert_eq!(app.operation_colour(&op), lilac);
    assert!(
        app.linked_operation_colours()
            .iter()
            .any(|(id, colour)| *id == op.id && *colour == lilac),
        "the canvas is told to draw it in the profile's colour"
    );
    // Unlinking returns it to its own colour.
    app.detached_ops.insert(op.id);
    assert_ne!(app.operation_colour(&op), lilac);
    assert!(app.linked_operation_colours().is_empty());
}

#[test]
fn nested_fixture_shows_groups_in_the_geometry_panel() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    expand_all(h.state_mut());
    h.run();

    assert!(
        has_row_containing(&h, "outer"),
        "outer group row is on screen"
    );
    assert!(
        has_row_containing(&h, "inner"),
        "nested group row is on screen"
    );
    assert!(
        has_row_containing(&h, "#1"),
        "member shape row is on screen"
    );
    assert!(
        has_row_containing(&h, "Layer 0"),
        "the Layer 0 leaf is on screen"
    );
    // Groups live only in Document.groups — never as layers or operations.
    assert_eq!(h.state().engine.doc.groups.len(), 2);
}

#[test]
fn clicking_a_shape_row_deep_selects_it_on_the_canvas() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    expand_all(h.state_mut());
    h.run();

    raw_click_label(&mut h, "#2");
    assert_eq!(
        h.state().selected_shapes,
        vec![2],
        "click selects the shape"
    );

    // Clicking a group row deep-selects every shape it holds.
    raw_click_label(&mut h, "inner, 2 shapes");
    let mut selected = h.state().selected_shapes.clone();
    selected.sort_unstable();
    assert_eq!(
        selected,
        vec![1, 2],
        "a group click deep-selects its members"
    );
}

#[test]
fn bulk_over_threshold_asks_first_and_continues() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    h.state_mut().prefs.bulk_confirm_threshold = 2;
    h.state_mut().select_exact([1, 2, 3]);
    h.run();
    let before = h.state().engine.doc.operations.len();

    click(&mut h, "More new operation actions");
    click_menu(&mut h, "New operation: each selected");

    // 3 shapes > threshold 2: the confirm gate is up, nothing created yet.
    assert!(
        has_label_containing(&h, "Create 3 operations?"),
        "the confirm dialog is on screen"
    );
    assert_eq!(
        h.state().engine.doc.operations.len(),
        before,
        "nothing created yet"
    );

    click(&mut h, "Continue");

    let ops = &h.state().engine.doc.operations;
    assert_eq!(
        ops.len(),
        before + 3,
        "each selected shape got its own operation"
    );
    assert_eq!(ops[before].members, vec![1]);
    assert_eq!(ops[before + 1].members, vec![2]);
    assert_eq!(ops[before + 2].members, vec![3]);
}

#[test]
fn bulk_under_threshold_creates_without_asking() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    h.state_mut().select_exact([1, 2]);
    h.run();
    let before = h.state().engine.doc.operations.len();

    click(&mut h, "New operation from all selected");

    assert!(
        !has(&h, "operations?"),
        "no confirm gate under the threshold"
    );
    let ops = &h.state().engine.doc.operations;
    assert_eq!(ops.len(), before + 1);
    assert_eq!(ops.last().expect("new op").members, vec![1, 2]);
}

#[test]
fn double_clicking_a_member_row_highlights_the_shape() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    let op_id = h.state().engine.doc.operations[0].id;
    h.state_mut().open_ops.insert(op_id);
    h.run();
    let pos = h
        .query_all_by_label_contains("#2 ·")
        .next()
        .expect("member row")
        .rect()
        .center();
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run();
    }

    assert!(
        h.state().selected_shapes.is_empty(),
        "a double-click never selects the shape"
    );
    assert_eq!(
        h.state().operation_highlight,
        Some(Highlight::Member {
            op: op_id,
            shape: 2
        }),
        "double-clicking a member row highlights that shape"
    );
}

#[test]
fn group_and_ungroup_dispatch_engine_commands() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    h.state_mut().geo_selection = ui_e2e::one_selection(GeoKey::Group(2));
    h.run();

    click(&mut h, "Ungroup selected");

    let doc = &h.state().engine.doc;
    assert!(
        doc.groups.iter().all(|g| g.id != 2),
        "inner group was dissolved through GroupUngroup"
    );
    assert_eq!(doc.groups.len(), 1);
}

#[test]
fn tag_overflow_removes_membership() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    expand_all(h.state_mut());
    h.state_mut().set_selection([1, 2, 3]);
    h.run();
    // Create a second operation from the plus button, not a geometry hammer.
    click(&mut h, "New operation from all selected");
    let op = h.state().engine.doc.operations.last().expect("op").clone();

    click(&mut h, &format!("{} operation on #1", op.name));
    click_menu(&mut h, &format!("Remove #1 from {}", op.name));

    let doc = &h.state().engine.doc;
    let mut members = doc.operations.last().unwrap().members.clone();
    members.sort_unstable();
    assert_eq!(
        members,
        vec![2, 3],
        "membership removed via the overflow menu"
    );
}

fn boot_starter() -> egui_kittest::Harness<'static, StencilApp> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/starter.stencilcraft"
    );
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(0.05)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_eframe(|_cc| StencilApp::new(Some(path)));
    h.run_steps(8);
    h
}

#[test]
fn text_tool_requests_a_text_cursor_only_over_the_canvas() {
    let mut h = boot_starter();
    h.state_mut().active_tool = crate::ActiveTool::Text;
    h.event(egui::Event::PointerMoved(egui::pos2(450.0, 350.0)));
    h.run_steps(3);
    assert_eq!(
        h.output().platform_output.cursor_icon,
        egui::CursorIcon::Text
    );

    h.event(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
    h.run_steps(3);
    assert_ne!(
        h.output().platform_output.cursor_icon,
        egui::CursorIcon::Text
    );
}

#[test]
fn real_dock_gcode_preview_shows_legend_rows_and_overlay_paths() {
    let mut h = boot_starter();
    h.state_mut()
        .show_panel(crate::WorkspacePanel::GcodePreview);
    h.run_steps(12);
    assert!(
        h.query_all_by_label_contains("G-code Preview").count() >= 1,
        "preview panel mounted"
    );
    assert!(
        h.query_all_by_label_contains("Laser (Line)").count() >= 1,
        "legend row for the cut operation"
    );
    let overlay = h.state().gcode_preview_overlay(&h.state().engine.doc);
    assert!(!overlay.is_empty(), "overlay builder yields paths");
    assert!(
        !overlay.iter().all(|path| path.points.len() < 2),
        "overlay paths have drawable points"
    );
    let painted = h
        .output()
        .shapes
        .iter()
        .filter(|clipped| matches!(clipped.shape, egui::Shape::Path(_)))
        .count();
    assert!(painted > 0, "the canvas paints path shapes");
    let scrim = h
        .output()
        .shapes
        .iter()
        .any(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) => {
                rect.fill.a() > 0 && rect.fill.a() < 255 && rect.rect.width() > 800.0
            }
            _ => false,
        });
    assert!(scrim, "an open preview dims the document with a scrim");

    let action = craft_behavior::dock::Action::close(crate::WorkspacePanel::GcodePreview);
    let _ = std::sync::Arc::make_mut(&mut h.state_mut().workspace).apply(
        action,
        false,
        crate::panel_permissions,
    );
    h.run_steps(12);
    let scrim_after = h
        .output()
        .shapes
        .iter()
        .any(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) => {
                rect.fill.a() > 0 && rect.fill.a() < 255 && rect.rect.width() > 800.0
            }
            _ => false,
        });
    assert!(!scrim_after, "closing the preview removes the dim scrim");
}

#[test]
fn canvas_context_menus_follow_the_tool_and_close_after_activation_or_escape() {
    use egui::accesskit::Role;
    let mut h = boot_starter();
    let at = h
        .state()
        .view
        .world_to_screen(stencilcraft_geom::Point::new(5., 5.));
    secondary_click(&mut h, at);
    h.run_steps(4);
    h.get_by_role_and_label(Role::MenuItem, "Select All")
        .click();
    h.run_steps(5);
    assert_eq!(h.state().selected_shapes.len(), 3);
    assert!(
        h.query_by_role_and_label(Role::MenuItem, "Select All")
            .is_none()
    );
    h.state_mut().select_exact([1]);
    h.state_mut().active_tool = crate::ActiveTool::DirectSelect;
    h.run_steps(5);
    secondary_click(&mut h, at);
    h.run_steps(4);
    let delete = h.get_by_role_and_label(Role::MenuItem, "Delete Point");
    assert!(delete.accesskit_node().is_disabled());
    assert!(
        h.query_by_role_and_label(Role::MenuItem, "Paste in Back")
            .is_none(),
        "the shape menu would cover the point menu"
    );
    h.key_press(egui::Key::Escape);
    h.run_steps(10);
    assert!(
        h.query_by_role_and_label(Role::MenuItem, "Delete Point")
            .is_none()
    );
}

#[test]
fn right_clicking_a_corner_can_delete_the_point() {
    use egui::accesskit::Role;
    let mut h = boot_starter();
    h.state_mut().select_exact([1]);
    h.state_mut().active_tool = crate::ActiveTool::DirectSelect;
    h.run_steps(5);
    // A menu item in the accessibility tree can still be hidden under another popup.
    // Activate the visible item with a pointer and check the resulting geometry.
    let corner = h
        .state()
        .view
        .world_to_screen(stencilcraft_geom::Point::new(10., 10.));
    secondary_click(&mut h, corner);
    h.run_steps(4);
    let delete = h.get_by_role_and_label(Role::MenuItem, "Delete Point");
    assert!(!delete.accesskit_node().is_disabled());
    delete.click();
    h.run_steps(5);
    let path = &h.state().engine.doc.get_shape(1).unwrap().path;
    assert_eq!(
        stencilcraft_ui_egui::bezpath_to_edit_subpaths(path)[0]
            .knots
            .len(),
        3
    );
}

/// Paint a single overlay without the document underneath it.
fn overlay_paths(
    mut paint: impl FnMut(
        &egui::Ui,
        &crate::framework::CanvasInput,
        &craft_ui::primitives::ContentPainterCx<'_>,
    ),
) -> Vec<egui::epaint::PathShape> {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx).unwrap();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let gesture = crate::framework::CanvasInput::new(
            &ui.response(),
            craft_ui::runtime::pointer::frame(ui.ctx()),
            None,
            false,
        );
        let env = craft_ui::runtime::env::Env::of(ui);
        let painter = craft_ui::primitives::ContentPainterCx::new(
            ui.painter().clone(),
            &env,
            craft_ui::style::Ink::OnPanel,
        );
        paint(ui, &gesture, &painter);
    });
    output.textures_delta.clear();
    output
        .shapes
        .into_iter()
        .filter_map(|shape| match shape.shape {
            egui::Shape::Path(path) => Some(path),
            _ => None,
        })
        .collect()
}

#[test]
fn pixscan_connects_picked_corners_and_closes_only_after_the_fourth() {
    use stencilcraft_geom::Point;
    let mut app = StencilApp::new(None);
    let mut screen = Vec::new();
    for point in [
        Point::new(5., 4.),
        Point::new(80., 7.),
        Point::new(78., 60.),
        Point::new(2., 58.),
    ] {
        app.pixscan.corners.push(point);
        screen.push(app.view.world_to_screen(point));
        let paths = overlay_paths(|ui, gesture, painter| {
            app.pixscan_canvas(ui, gesture, painter);
        });
        if screen.len() == 1 {
            assert!(paths.is_empty());
        } else {
            let outline = paths
                .iter()
                .find(|path| path.points == screen)
                .expect("outline through the picked corners");
            assert_eq!(outline.closed, screen.len() == 4);
        }
    }
}

#[test]
fn brush_preview_tracks_the_diameter_at_the_current_zoom() {
    use stencilcraft_geom::Point;
    let mut app = StencilApp::new(None);
    let points = vec![
        Point::new(4., 5.),
        Point::new(20., 7.),
        Point::new(22., 14.),
    ];
    app.erase_colour.picking = true;
    app.erase_colour.brush = true;
    app.erase_colour.stroke = Some((1, points.clone()));
    for zoom in [2., 5.] {
        app.view.zoom = zoom;
        let screen: Vec<_> = points
            .iter()
            .map(|&p| app.view.world_to_screen(p))
            .collect();
        let paths = overlay_paths(|ui, gesture, painter| {
            app.erase_colour_canvas(ui, gesture, painter);
        });
        let brush = paths
            .iter()
            .find(|path| path.points == screen)
            .expect("brush stroke");
        assert!(!brush.closed);
        assert_eq!(brush.stroke.width, app.erase_colour.brush_mm as f32 * zoom);
    }
}
