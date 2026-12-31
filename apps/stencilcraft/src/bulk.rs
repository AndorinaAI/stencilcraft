use crate::StencilApp;
use crate::operations;
use craft_theme::ControlSize;
use craft_ui::buttons::Button;
use craft_ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft_ui::dialog::Dialog;
use craft_ui::display::{Shade, Text};
use craft_ui::sections::{DialogRole, FooterButton};
use eframe::egui;
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;

/// A bulk "new operation" action waiting for its confirm gate (D-07).
#[derive(Clone, Debug, PartialEq)]
pub struct PendingBulk {
    kind: BulkKind,
    /// The geometry the operations would cover: shapes and the selected image alike.
    geometry: Vec<u64>,
    /// The engine the action was requested in; a replaced document drops the action.
    engine: u64,
    /// The engine's history revision when requested; an edit, undo or redo drops the action,
    /// because it can recycle a shape id the action's snapshot still names.
    revision: u64,
}

/// What "Select similar" matches on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimilarBy {
    Stroke,
    Fill,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BulkKind {
    AllSelected,
    EachSelected,
}

impl BulkKind {
    /// The operations this action creates over the geometry, as (color, members); each is named when it is created.
    fn plan(self, geometry: &[u64]) -> Vec<(Option<String>, Vec<u64>)> {
        match self {
            Self::AllSelected => {
                if geometry.is_empty() {
                    Vec::new()
                } else {
                    vec![(None, geometry.to_vec())]
                }
            }
            Self::EachSelected => geometry.iter().map(|id| (None, vec![*id])).collect(),
        }
    }
}

impl StencilApp {
    /// The geometry's own stroke and fill colours (lower-case hex), independent of any
    /// operation. A shape without one has `None`, and all such shapes look alike.
    fn shape_colours(&self, id: u64) -> (Option<String>, Option<String>) {
        let Some(shape) = self.engine.doc.get_shape(id) else {
            return (None, None);
        };
        let norm = |c: &Option<String>| c.as_ref().map(|c| c.to_ascii_lowercase());
        (
            norm(&shape.production.line_color),
            norm(&shape.production.fill_color),
        )
    }

    /// Select every shape whose own colours match the selected ones: the same stroke,
    /// the same fill, or both. Colours belong to the geometry, not to its operations.
    /// A generic selection action (the selection bar's "Select similar"); creating an
    /// operation from the result is the ordinary "New operation from all selected".
    pub fn select_similar(&mut self, by: SimilarBy) {
        let seeds: Vec<_> = self
            .selected_shapes
            .iter()
            .map(|id| self.shape_colours(*id))
            .collect();
        let matches = |(stroke, fill): &(Option<String>, Option<String>)| {
            seeds.iter().any(|(seed_stroke, seed_fill)| match by {
                SimilarBy::Stroke => seed_stroke == stroke,
                SimilarBy::Fill => seed_fill == fill,
                SimilarBy::Both => seed_stroke == stroke && seed_fill == fill,
            })
        };
        let mut ids: Vec<u64> = self
            .engine
            .doc
            .shapes()
            .filter(|shape| stencilcraft_ui_egui::is_selectable(shape))
            .filter(|shape| matches(&self.shape_colours(shape.id)))
            .map(|shape| shape.id)
            .collect();
        for id in &self.selected_shapes {
            if !ids.contains(id) {
                ids.push(*id);
            }
        }
        let count = ids.len();
        let found_more = count > self.selected_shapes.len();
        self.select_exact(ids);
        self.status = if found_more {
            format!("selected {count} similar shape(s)")
        } else {
            "no other shape looks like the selection".to_string()
        };
    }

    /// Every picked shape and placed image, once each: what an operation takes as geometry.
    pub(crate) fn picked_geometry(&self) -> Vec<u64> {
        let mut ids = self.selected_shapes.clone();
        for image in self
            .selected_images
            .iter()
            .chain(self.selected_image.iter())
        {
            if !ids.contains(image) {
                ids.push(*image);
            }
        }
        ids
    }

    /// The picked shapes' and images' joint bounds in millimetres.
    pub(crate) fn picked_bounds(&self) -> Option<stencilcraft_geom::Rect> {
        let shapes =
            stencilcraft_ui_egui::selected_world_bounds(&self.engine.doc, &self.selected_shapes);
        self.selected_images
            .iter()
            .chain(self.selected_image.iter())
            .filter_map(|id| self.engine.doc.get_image(*id))
            .flat_map(|image| image.corners())
            .fold(shapes, |bounds, p| {
                let point = stencilcraft_geom::Rect::new(p.x, p.y, p.x, p.y);
                Some(bounds.map_or(point, |b| b.union(point)))
            })
    }

    /// Bulk "new operation" actions: confirm first when the affected object
    /// count exceeds `UserPrefs.bulk_confirm_threshold` (D-07). The selection is taken as
    /// it is — shapes and the selected image alike — because creating an operation is the
    /// person's action, not a reaction to the kind of geometry selected.
    pub(crate) fn request_bulk(&mut self, kind: BulkKind) {
        let geometry = self.picked_geometry();
        if geometry.is_empty() {
            self.status = "select geometry first".to_string();
            return;
        }
        if geometry.len() as u32 > self.prefs.bulk_confirm_threshold {
            self.pending_bulk = Some(PendingBulk {
                kind,
                geometry,
                engine: self.engine.instance_id(),
                revision: self.engine.revision(),
            });
            self.bulk_dialog_open = true;
        } else {
            self.run_bulk(kind, &geometry);
        }
    }

    fn run_bulk(&mut self, kind: BulkKind, geometry: &[u64]) {
        let plans = kind.plan(geometry);
        let mut created = 0usize;
        let mut failed = 0usize;
        let mut first_error: Option<String> = None;
        for (color, members) in plans {
            let name = operations::next_operation_name(
                self.engine.doc.operations.iter().map(|op| op.name.as_str()),
            );
            let result =
                self.run_command_result(Command::Document(DocumentCommand::OperationCreate {
                    name,
                    kind: stencilcraft_doc::OperationKind::Cut,
                    settings: Default::default(),
                    color,
                    icon: Some(operations::OperationPreset::Cut.icon_name().to_string()),
                    members,
                }));
            match result {
                Ok(_) => {
                    created += 1;
                    self.adopt_profile_colour_of_last_operation();
                }
                Err(error) => {
                    failed += 1;
                    if first_error.is_none() {
                        first_error = Some(error.to_string());
                    }
                }
            }
        }
        self.status = if failed == 0 {
            format!("created {created} operation(s)")
        } else {
            let first = first_error.unwrap_or_default();
            format!("created {created} operation(s); {failed} failed: {first}")
        };
    }

    /// A new operation that matches a profile (its kind and settings) is linked to it, so
    /// it takes the profile's colour and the canvas, swatch and chips agree with the link.
    /// An operation created with a colour of its own keeps it.
    fn adopt_profile_colour_of_last_operation(&mut self) {
        let Some(op) = self.engine.doc.operations.last() else {
            return;
        };
        if op.color.is_some() {
            return;
        }
        let Some(profile) = operations::matching_profile(op, &self.prefs.profiles) else {
            return;
        };
        let (id, color) = (op.id, profile.color.clone());
        self.run_command(Command::Document(DocumentCommand::OperationSetColor {
            id,
            color: Some(color.clone()),
        }));
        self.mark_profile_colour_op(id, &color);
    }

    /// The "Choose an operation" dialog (OP-07).
    pub(crate) fn assign_operation_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.assign_dialog {
            return;
        }
        let ops: Vec<(u64, String, bool)> = self
            .engine
            .doc
            .operations
            .iter()
            .map(|op| (op.id, op.name.clone(), op.locked))
            .collect();
        let mut chosen = None;
        let mut open = self.assign_dialog;
        let shown = Dialog::new("Choose an operation")
            .opened(Bind::bound(&mut open))
            .buttons([FooterButton::new("Cancel", DialogRole::Cancel)])
            .show(ui, |ui, _| {
                let _ = Text::new("Choose an operation").show(ui);
                for (id, name, locked) in &ops {
                    if !*locked
                        && Button::new(format!("Add to {name}"))
                            .size(ControlSize::Sm)
                            .show(ui)
                            .clicked()
                    {
                        chosen = Some(*id);
                    }
                }
            });
        self.assign_dialog = open;
        if let Some(id) = chosen {
            let ids = self.picked_geometry();
            self.run_command(Command::Document(DocumentCommand::OperationAddMembers {
                id,
                ids,
            }));
            self.assign_dialog = false;
        } else if shown.output.closed.is_some() {
            self.assign_dialog = false;
        }
    }

    /// The pending bulk action, unless the document it was requested in has been replaced
    /// or its history moved on meanwhile: then it is dropped, because its shape ids now
    /// name other shapes. A change of selection alone keeps the action as requested.
    fn live_pending_bulk(&mut self) -> Option<PendingBulk> {
        let pending = self.pending_bulk.clone()?;
        if pending.engine == self.engine.instance_id() && pending.revision == self.engine.revision()
        {
            return Some(pending);
        }
        self.pending_bulk = None;
        self.bulk_dialog_open = false;
        self.status = "the document changed; the pending bulk action was cancelled".to_string();
        None
    }

    /// The confirm gate for bulk creation over the threshold: "Create N
    /// operations? Continue?" (D-07).
    pub(crate) fn bulk_confirm_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(pending) = self.live_pending_bulk() else {
            return;
        };
        let n = pending.kind.plan(&pending.geometry).len();
        let count = pending.geometry.len();
        let mut open = self.bulk_dialog_open;
        let shown = Dialog::new(format!("Create {n} operations?"))
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Continue", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                Text::new(format!(
                    "Create {n} operations over {count} item(s)? Continue?"
                ))
                .shade(Shade::Muted)
                .show(ui);
            });
        self.bulk_dialog_open = open;
        if shown.output.picked == Some(0) {
            let kind = pending.kind;
            let geometry = pending.geometry.clone();
            self.pending_bulk = None;
            self.run_bulk(kind, &geometry);
        } else if shown.output.closed.is_some() {
            self.pending_bulk = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_selection_gets_the_same_default_operation() {
        let mut app = StencilApp::new(None);
        app.place_image(stencilcraft_doc::RasterImage {
            id: 0,
            name: "cat-photo.png".to_string(),
            x_mm: 0.0,
            y_mm: 0.0,
            width_mm: 10.0,
            height_mm: 10.0,
            rotation_deg: 0.0,
            width_px: 120,
            height_px: 144,
            png_base64: String::new().into(),
            original_png_base64: None,
        });
        let image = app.engine.doc.images[0].id;
        assert!(app.selected_shapes.is_empty());
        app.request_bulk(BulkKind::AllSelected);
        let op = app.engine.doc.operations.first().expect("one operation");
        assert_eq!(
            op.members,
            vec![image],
            "the operation is created over whatever is selected, image included"
        );
        assert_eq!(
            op.effective_strategy(),
            stencilcraft_doc::OperationKind::Cut.strategy(),
            "creation does not pick the strategy from the object"
        );
        assert!(app.status.contains("created"), "status: {}", app.status);
    }

    fn app_with_shapes(count: u32) -> StencilApp {
        let mut app = StencilApp::new(None);
        for i in 0..count {
            app.run_command(Command::ShapeAddRect {
                x: f64::from(i) * 12.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        app
    }

    #[test]
    fn a_pending_bulk_action_does_not_survive_a_replaced_document() {
        let mut app = app_with_shapes(3);
        app.prefs.bulk_confirm_threshold = 1;
        app.select_all_shapes();
        app.request_bulk(BulkKind::EachSelected);
        assert!(app.live_pending_bulk().is_some());

        // The same ids exist in the document that replaces the first.
        let other = app_with_shapes(3);
        app.engine = other.engine;

        assert!(app.live_pending_bulk().is_none());
        assert!(app.pending_bulk.is_none());
        assert!(!app.bulk_dialog_open);
    }

    #[test]
    fn a_pending_bulk_action_keeps_its_snapshot_when_only_the_selection_changes() {
        let mut app = app_with_shapes(3);
        app.prefs.bulk_confirm_threshold = 1;
        app.select_all_shapes();
        app.request_bulk(BulkKind::EachSelected);
        app.set_selection([1]);

        let pending = app.live_pending_bulk();

        assert_eq!(pending.map(|p| p.geometry), Some(vec![1, 2, 3]));
    }

    #[test]
    fn a_pending_bulk_action_does_not_survive_a_history_change_that_recycles_ids() {
        let mut app = app_with_shapes(2);
        app.prefs.bulk_confirm_threshold = 1;
        app.select_all_shapes();
        app.request_bulk(BulkKind::EachSelected);
        assert!(app.live_pending_bulk().is_some());

        // Undo the second shape, then add a replacement that reuses its id.
        app.run_command(Command::Undo);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        assert_eq!(
            app.engine.doc.shapes().last().map(|s| s.id),
            Some(2),
            "the replacement reuses the undone id"
        );

        assert!(app.live_pending_bulk().is_none());
        assert!(app.pending_bulk.is_none());
        assert!(!app.bulk_dialog_open);
    }

    #[test]
    fn bulk_operations_are_born_as_numbered_operations_that_never_collide() {
        let mut app = app_with_shapes(2);
        let before = app.engine.doc.operations.len();
        app.run_bulk(BulkKind::EachSelected, &[1, 2]);
        app.run_bulk(BulkKind::AllSelected, &[1, 2]);
        let names: Vec<String> = app.engine.doc.operations[before..]
            .iter()
            .map(|op| op.name.clone())
            .collect();
        assert_eq!(names.len(), 3);
        assert!(
            names.iter().all(|n| n.starts_with("Operation ")),
            "{names:?}"
        );
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 3, "no two share a name: {names:?}");
    }

    #[test]
    fn a_failed_bulk_creation_reports_the_created_and_failed_counts() {
        let mut app = app_with_shapes(3);
        // A shape can disappear between the request and the run (e.g. deleted from the
        // control channel while the confirm dialog is open). Clear the auto-created Cut
        // operation first so the document stays valid with one of its shapes gone.
        let cut = app.engine.doc.operations[0].id;
        app.run_command(Command::Document(DocumentCommand::OperationDelete {
            id: cut,
        }));
        app.run_command(Command::ShapeRemove { id: 2 });

        app.run_bulk(BulkKind::EachSelected, &[1, 2, 3]);

        assert!(app.status.contains("created 2"), "status: {}", app.status);
        assert!(app.status.contains("1 failed"), "status: {}", app.status);
        let bulk_ops: Vec<_> = app
            .engine
            .doc
            .operations
            .iter()
            .filter(|op| op.name.starts_with("Operation "))
            .collect();
        assert_eq!(
            bulk_ops.len(),
            2,
            "only the surviving shapes got a bulk operation"
        );
        let members: Vec<u64> = bulk_ops
            .iter()
            .flat_map(|op| op.members.iter().copied())
            .collect();
        assert_eq!(members, vec![1, 3]);
        assert!(
            !app.engine
                .doc
                .operations
                .iter()
                .any(|op| op.members.contains(&2)),
            "the deleted shape got no operation"
        );
    }
}
