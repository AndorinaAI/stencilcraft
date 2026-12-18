use eframe::egui;

use crate::StencilApp;
use crate::operations;
use crate::rows::{GeometryDrag, OpKey};
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;

impl StencilApp {
    /// Change an operation's kind, following the kind with its name when that
    /// name is still the old kind's default. A custom name survives untouched.
    pub(crate) fn set_operation_kind(&mut self, id: u64, kind: stencilcraft_doc::OperationKind) {
        let (current_kind, current_name) =
            match self.engine.doc.operations.iter().find(|op| op.id == id) {
                Some(op) if op.kind != kind => (op.kind, op.name.clone()),
                _ => return,
            };
        if operations::is_default_operation_name(&current_name, current_kind) {
            let name = operations::default_operation_name(kind);
            self.run_command(Command::Document(DocumentCommand::OperationRename {
                id,
                name,
            }));
        }
        self.run_command(Command::Document(DocumentCommand::OperationSetKind {
            id,
            kind,
        }));
    }

    /// Select exactly `ids`, with no widening to groups: what a Geometry or
    /// Operations row names is what gets selected.
    pub fn select_exact(&mut self, ids: impl IntoIterator<Item = u64>) {
        self.operation_highlight = None;
        let mut selected = Vec::new();
        for id in ids {
            let selectable = self
                .engine
                .doc
                .get_shape(id)
                .is_some_and(stencilcraft_ui_egui::is_selectable);
            if selectable && !selected.contains(&id) {
                selected.push(id);
            }
        }
        if !selected.is_empty() {
            // Shapes and a placed image are not picked together.
            self.selected_image = None;
        }
        self.selected_shape = selected.last().copied();
        self.selected_shapes = selected;
    }

    /// Select exactly the shapes of operation `op_id`. Group mates outside the operation
    /// stay unselected, and hidden or locked members are skipped.
    pub(crate) fn select_operation_members(&mut self, op_id: u64) {
        let members = self
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == op_id)
            .map(|op| op.members.clone())
            .unwrap_or_default();
        self.select_exact(members);
    }

    pub(crate) fn selected_operation_ids(&self) -> Vec<u64> {
        self.op_selection
            .items
            .iter()
            .map(|key| match key {
                OpKey::Op(id) => *id,
                OpKey::Member { op, .. } => *op,
            })
            .filter(|id| self.operation_index(*id).is_some())
            .collect()
    }

    /// Where operation `id` sits in the pass order.
    pub(crate) fn operation_index(&self, id: u64) -> Option<usize> {
        self.engine.doc.operations.iter().position(|op| op.id == id)
    }

    /// Drop selected operation rows whose operation (or member) no longer exists.
    pub(crate) fn prune_operation_selection(&mut self) {
        let doc = &self.engine.doc;
        let exists = |key: &OpKey| match *key {
            OpKey::Op(id) => doc.operations.iter().any(|op| op.id == id),
            OpKey::Member { op, shape } => doc
                .operations
                .iter()
                .any(|entry| entry.id == op && entry.members.contains(&shape)),
        };
        let selection = &mut self.op_selection;
        selection.items.retain(exists);
        if selection.lead.as_ref().is_some_and(|key| !exists(key)) {
            selection.lead = selection.items.last().copied();
        }
        if selection.anchor.as_ref().is_some_and(|key| !exists(key)) {
            selection.anchor = selection.items.first().copied();
        }
    }

    /// The operation under the operations selection.
    pub(crate) fn current_operation_id(&self) -> Option<u64> {
        let key = self
            .op_selection
            .lead
            .or_else(|| self.op_selection.items.first().copied())?;
        let id = match key {
            OpKey::Op(id) => id,
            OpKey::Member { op, .. } => op,
        };
        self.operation_index(id).map(|_| id)
    }

    /// Add `ids` to operation `id`; the command skips ids already present.
    pub(crate) fn add_shapes_to_operation(&mut self, id: u64, ids: &[u64]) {
        let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == id) else {
            self.status = "the target operation no longer exists".to_string();
            return;
        };
        if op.locked {
            self.status = format!("{} is locked", op.name);
            return;
        }
        if ids.is_empty() {
            self.status = "select geometry to add to the operation".to_string();
            return;
        }
        let name = op.name.clone();
        let what = if op.effective_strategy() == stencilcraft_doc::Strategy::Raster {
            "image"
        } else {
            "shape"
        };
        self.run_command(Command::Document(DocumentCommand::OperationAddMembers {
            id,
            ids: ids.to_vec(),
        }));
        self.status = format!("added {} {what}(s) to {name}", ids.len());
    }

    /// Add a Geometry row drag to operation `id`, the same way for every kind of geometry:
    /// the target takes what it can hold, and turns Raster when it is empty and gets an
    /// image, the way a photo makes a layer raster in a cutting app. What the target cannot
    /// take is reported, and the drop never deletes members it did not receive.
    pub(crate) fn add_geometry_to_operation(&mut self, id: u64, drag: &GeometryDrag) {
        let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == id) else {
            self.status = "the target operation no longer exists".to_string();
            return;
        };
        if op.locked {
            self.status = format!("{} is locked", op.name);
            return;
        }
        let name = op.name.clone();
        let held_shapes = op.members.len();
        let mut raster = op.effective_strategy() == stencilcraft_doc::Strategy::Raster;
        if !raster && !drag.images.is_empty() {
            // The engine cannot hold shapes and images in one operation, so the target
            // becomes the Raster operation the person dropped onto, and the shapes it
            // held move to a sibling that keeps their kind and settings: nothing is
            // deleted, and the photo lands where it was dropped.
            if held_shapes > 0 && !self.hand_shapes_to_a_sibling(id) {
                return;
            }
            self.turn_operation_raster(id);
            raster = true;
        }
        let (taken, skipped) = if raster {
            (&drag.images, drag.shapes.len())
        } else {
            (&drag.shapes, drag.images.len())
        };
        if taken.is_empty() {
            self.status = if raster {
                format!("{name} is a Raster operation: it takes images, not shapes")
            } else {
                format!("{name} is not a Raster operation: drop the image on a Raster one")
            };
            return;
        }
        let left_out = match (skipped, raster) {
            (0, _) => String::new(),
            (count, true) => format!(" (left {count} shape(s) out)"),
            (count, false) => format!(" (left {count} image(s) out: not a Raster operation)"),
        };
        self.add_shapes_to_operation(id, taken);
        let turned = if raster && !drag.images.is_empty() {
            let moved = if held_shapes > 0 {
                format!("; {held_shapes} shape(s) moved to {name} (shapes)")
            } else {
                String::new()
            };
            format!(" (now a Raster operation{moved})")
        } else {
            String::new()
        };
        self.status = format!("{}{left_out}{turned}", self.status);
    }

    /// Move the shapes an operation holds to a sibling operation with the same kind,
    /// settings and colour, so the original can take a dropped image. Returns whether the
    /// shapes have a new home; a refused create leaves the document unchanged.
    fn hand_shapes_to_a_sibling(&mut self, id: u64) -> bool {
        let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == id) else {
            return false;
        };
        let name = op.name.clone();
        let sibling = format!("{name} (shapes)");
        self.run_command_result(Command::Document(DocumentCommand::OperationCreate {
            name: sibling,
            kind: op.kind,
            settings: op.settings.clone(),
            color: op.color.clone(),
            icon: op.icon.clone(),
            members: op.members.clone(),
        }))
        .is_ok()
    }

    /// Make an empty operation raster: Engrave (with its default name following the kind)
    /// and the Raster strategy. Safe because the caller checked it holds no members.
    fn turn_operation_raster(&mut self, id: u64) {
        let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == id) else {
            return;
        };
        let settings = stencilcraft_doc::OperationSettings {
            strategy: Some(stencilcraft_doc::Strategy::Raster),
            raster: Some(stencilcraft_doc::RasterSettings::default()),
            ..op.settings.clone()
        };
        if op.kind != stencilcraft_doc::OperationKind::Engrave {
            self.set_operation_kind(id, stencilcraft_doc::OperationKind::Engrave);
        }
        self.run_command(Command::Document(DocumentCommand::OperationSetSettings {
            id,
            settings,
            drop_incompatible_members: true,
        }));
    }

    /// Add the geometry selection to the current operation. A Raster operation
    /// takes the selected placed image; any other operation takes selected shapes.
    pub(crate) fn add_selected_to_current_operation(&mut self) {
        let Some(id) = self.current_operation_id() else {
            self.status = "select an operation to add the shapes to".to_string();
            return;
        };
        let raster = self
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == id)
            .is_some_and(|op| op.effective_strategy() == stencilcraft_doc::Strategy::Raster);
        if raster {
            let Some(image) = self.selected_image else {
                self.status = "select an image to add to the raster operation".to_string();
                return;
            };
            self.add_shapes_to_operation(id, &[image]);
        } else {
            let ids = self.selected_shapes.clone();
            self.add_shapes_to_operation(id, &ids);
        }
    }

    /// The colour an operation is shown in: its profile's when it is linked to one (the
    /// link is what defines the colour), else its own, else its kind's default.
    pub fn operation_colour(&self, op: &stencilcraft_doc::Operation) -> egui::Color32 {
        if !self.detached_ops.contains(&op.id)
            && let Some(profile) = operations::matching_profile(op, &self.prefs.profiles)
        {
            return operations::profile_color(profile);
        }
        stencilcraft_ui_egui::operation_swatch_color(op, self.theme)
    }

    /// The linked operations' display colours, for the canvas.
    pub(crate) fn linked_operation_colours(&self) -> Vec<(u64, egui::Color32)> {
        self.engine
            .doc
            .operations
            .iter()
            .filter(|op| {
                !self.detached_ops.contains(&op.id)
                    && operations::matching_profile(op, &self.prefs.profiles).is_some()
            })
            .map(|op| (op.id, self.operation_colour(op)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_image_joins_a_raster_operation_and_not_a_cut_one() {
        let mut app = StencilApp::new(None);
        let place = |app: &mut StencilApp, name: &str| {
            let image = stencilcraft_doc::RasterImage {
                id: 0,
                name: name.to_string(),
                x_mm: 0.0,
                y_mm: 0.0,
                width_mm: 10.0,
                height_mm: 10.0,
                width_px: 1,
                height_px: 1,
                png_base64: "x".into(),
                original_png_base64: None,
            };
            match app.engine.run(Command::ImagePlace { image }) {
                Ok(stencilcraft_engine::Effect::ImageAdded { id }) => id,
                other => panic!("image.place: {other:?}"),
            }
        };
        let first = place(&mut app, "first.png");
        let dragged = place(&mut app, "dragged.png");
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let shape = app
            .engine
            .doc
            .shapes()
            .last()
            .map(|shape| shape.id)
            .expect("one shape");
        let create = |app: &mut StencilApp, name: &str, raster: bool, member: u64| {
            app.run_command_result(Command::Document(DocumentCommand::OperationCreate {
                name: name.to_string(),
                kind: if raster {
                    stencilcraft_doc::OperationKind::Engrave
                } else {
                    stencilcraft_doc::OperationKind::Cut
                },
                settings: stencilcraft_doc::OperationSettings {
                    strategy: raster.then_some(stencilcraft_doc::Strategy::Raster),
                    raster: raster.then(Default::default),
                    ..Default::default()
                },
                color: None,
                icon: None,
                members: vec![member],
            }))
            .expect("operation.create");
            app.engine
                .doc
                .operations
                .last()
                .map(|op| op.id)
                .expect("operation created")
        };
        let raster = create(&mut app, "Engrave", true, first);
        let cut = create(&mut app, "Cut", false, shape);
        let drag = GeometryDrag {
            shapes: Vec::new(),
            images: vec![dragged],
        };

        app.add_geometry_to_operation(raster, &drag);

        assert_eq!(
            app.engine
                .doc
                .operations
                .iter()
                .find(|op| op.id == raster)
                .map(|op| op.members.clone()),
            Some(vec![first, dragged]),
            "the dropped image joins the Raster operation"
        );

        app.add_geometry_to_operation(cut, &drag);

        let target = app
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == cut)
            .expect("the drop keeps the target operation");
        assert_eq!(
            target.effective_strategy(),
            stencilcraft_doc::Strategy::Raster,
            "the operation the photo was dropped on becomes the Raster one"
        );
        assert_eq!(
            target.members,
            vec![dragged],
            "the dropped image joins the operation it landed on"
        );
        let sibling = app
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id != cut && op.members == vec![shape])
            .unwrap_or_else(|| panic!("the shapes get their own operation"));
        assert_eq!(
            sibling.kind,
            stencilcraft_doc::OperationKind::Cut,
            "the shapes keep their kind and settings"
        );
        assert!(
            app.status.contains("moved"),
            "status says where the shapes went: {}",
            app.status
        );
    }

    #[test]
    fn an_image_dropped_on_an_empty_cut_operation_turns_it_raster() {
        let mut app = StencilApp::new(None);
        let image = stencilcraft_doc::RasterImage {
            id: 0,
            name: "photo.png".to_string(),
            x_mm: 0.0,
            y_mm: 0.0,
            width_mm: 10.0,
            height_mm: 10.0,
            width_px: 1,
            height_px: 1,
            png_base64: "x".into(),
            original_png_base64: None,
        };
        let image = match app.engine.run(Command::ImagePlace { image }) {
            Ok(stencilcraft_engine::Effect::ImageAdded { id }) => id,
            other => panic!("image.place: {other:?}"),
        };
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let shape = app
            .engine
            .doc
            .shapes()
            .last()
            .map(|shape| shape.id)
            .expect("one shape");
        app.run_command_result(Command::Document(DocumentCommand::OperationCreate {
            name: "Cut".to_string(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            icon: None,
            members: vec![shape],
        }))
        .expect("operation.create");
        let op = app.engine.doc.operations[0].id;
        app.run_command(Command::Document(DocumentCommand::OperationRemoveMembers {
            id: op,
            ids: vec![shape],
        }));
        assert!(app.engine.doc.operations[0].members.is_empty());

        app.add_geometry_to_operation(
            op,
            &GeometryDrag {
                shapes: Vec::new(),
                images: vec![image],
            },
        );

        let op = &app.engine.doc.operations[0];
        assert_eq!(op.members, vec![image], "the dropped photo is a member");
        assert_eq!(
            op.effective_strategy(),
            stencilcraft_doc::Strategy::Raster,
            "an empty operation turns raster to take the photo"
        );
        assert!(
            app.status.contains("Raster"),
            "status says the operation turned raster: {}",
            app.status
        );
    }

    #[test]
    fn raster_operation_takes_the_selected_image() {
        use stencilcraft_engine::Effect;

        let mut app = StencilApp::new(None);
        let place = |app: &mut StencilApp, name: &str| {
            let image = stencilcraft_doc::RasterImage {
                id: 0,
                name: name.to_string(),
                x_mm: 0.0,
                y_mm: 0.0,
                width_mm: 10.0,
                height_mm: 10.0,
                width_px: 1,
                height_px: 1,
                png_base64: "x".into(),
                original_png_base64: None,
            };
            let Effect::ImageAdded { id } = app
                .engine
                .run(Command::ImagePlace { image })
                .expect("image.place")
            else {
                panic!("image.place");
            };
            id
        };
        let first = place(&mut app, "first");
        let second = place(&mut app, "second");
        app.run_command_result(Command::Document(DocumentCommand::OperationCreate {
            name: "raster".to_string(),
            kind: stencilcraft_doc::OperationKind::Engrave,
            settings: stencilcraft_doc::OperationSettings {
                strategy: Some(stencilcraft_doc::Strategy::Raster),
                raster: Some(Default::default()),
                ..Default::default()
            },
            color: None,
            icon: None,
            members: vec![first],
        }))
        .expect("operation.create");
        let op = app
            .engine
            .doc
            .operations
            .last()
            .map(|op| op.id)
            .expect("operation created");
        app.op_selection.lead = Some(OpKey::Op(op));
        app.selected_image = Some(second);
        app.selected_shapes.clear();

        app.add_selected_to_current_operation();

        assert_eq!(
            app.engine
                .doc
                .operations
                .last()
                .map(|op| op.members.clone()),
            Some(vec![first, second]),
            "the selected image becomes a Raster member"
        );
        assert!(
            app.status.contains("image"),
            "status names an image: {}",
            app.status
        );
    }

    #[test]
    fn selecting_members_leaves_group_mates_outside_the_operation_unselected() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 20.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        app.run_command(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![1, 2],
            groups: Vec::new(),
            name: "G".to_string(),
        }));
        app.run_command(Command::Document(DocumentCommand::OperationCreate {
            name: "Cut".to_string(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            icon: None,
            members: vec![1],
        }));
        let op = app
            .engine
            .doc
            .operations
            .last()
            .map(|op| op.id)
            .unwrap_or(0);
        assert_eq!(
            app.engine
                .doc
                .operations
                .last()
                .map(|op| op.members.clone()),
            Some(vec![1])
        );

        app.select_operation_members(op);

        assert_eq!(app.selected_shapes, vec![1]);
    }
}
