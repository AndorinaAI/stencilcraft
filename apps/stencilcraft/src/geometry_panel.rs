use crate::StencilApp;
use crate::rows::{
    GeoKey, GeoRowInfo, GeoSource, GeometryDrag, RowVisual, TagTarget, image_of_geo_selection,
    parent_group, push_shape_row, shapes_of_geo_selection,
};
use craft_behavior::{IconId, Selection};
use craft_theme::{ControlSize, Srgba};
use craft_ui::buttons::{Button, IconButton};
use craft_ui::contract::{
    Bind, CollectionEvent, Props as _, Show as _, ShowCollection as _, ShowContainer as _,
};
use craft_ui::list::{List, ListRow, RowEvent, RowInk};
use craft_ui::primitives::IconSpec;
use craft_ui::sections::{Panel, Section};
use eframe::egui;
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;

/// What one Geometry pass shares between drawing the tree and dispatching
/// after it: the rows, the selection, the collected list events and the
/// footer and tag clicks.
struct GeoPass {
    events: Vec<CollectionEvent<GeoKey, RowEvent>>,
    tag_click: std::cell::RefCell<Option<(u64, TagTarget, egui::Response)>>,
    make_group: bool,
    ungroup: bool,
    assign: bool,
    selection: Selection<GeoKey>,
    row_infos: Vec<GeoRowInfo>,
    visuals: Vec<(GeoKey, RowVisual)>,
}

impl StencilApp {
    /// Make the Geometry tree follow the shape selection made elsewhere (the canvas):
    /// select those shapes' rows and open the groups that hold them.
    pub(crate) fn sync_geometry_with_selection(&mut self) {
        use stencilcraft_ui_egui::layers;
        if !self.selected_images.is_empty() {
            self.open_geo_groups.insert(layers::UNASSIGNED_GROUP);
            // The tree lists images after the shapes: a canvas marquee that took both puts
            // its image rows in the tree too.
            let mut keys: Vec<GeoKey> = Vec::with_capacity(self.selected_shapes.len());
            for &id in &self.selected_shapes {
                if self.engine.doc.get_shape(id).is_some() {
                    keys.push(GeoKey::Shape(id));
                }
            }
            for &id in &self.selected_images {
                if self.engine.doc.get_image(id).is_some() {
                    keys.push(GeoKey::Image(id));
                }
            }
            if self.selected_shapes != self.geo_synced || keys != self.geo_selection.items {
                // The tree leaves a group it had entered: image rows live under Unassigned.
                if self.selected_shapes.is_empty() {
                    self.entered_group = None;
                }
                self.geo_selection =
                    Selection::new(keys.clone(), keys.last().copied(), keys.first().copied());
                self.geo_synced = self.selected_shapes.clone();
            }
            return;
        }
        if self.selected_image.is_some() {
            self.open_geo_groups.insert(layers::UNASSIGNED_GROUP);
        }
        if self.selected_shapes == self.geo_synced {
            return;
        }
        let ids = self.selected_shapes.clone();
        let mut keys: Vec<GeoKey> = Vec::with_capacity(ids.len());
        let mut entered_ok = self.entered_group.is_none();
        for &id in &ids {
            if self.engine.doc.get_shape(id).is_none() {
                continue;
            }
            keys.push(GeoKey::Shape(id));
            let chain = self
                .engine
                .doc
                .group_chain(stencilcraft_doc::GroupChild::Shape(id));
            if chain.is_empty() {
                self.open_geo_groups.insert(layers::UNASSIGNED_GROUP);
            }
            for group in chain {
                self.open_geo_groups.insert(group);
                if self.entered_group == Some(group) {
                    entered_ok = true;
                }
            }
        }
        // A selected placed image lives in the Unassigned group's list (opened
        // above); a group the tree had entered no longer holds the selection.
        if self.selected_image.is_some() && keys.is_empty() {
            self.entered_group = None;
        }
        // A selected shape outside the group the tree entered leaves that group.
        if !entered_ok && !keys.is_empty() {
            self.entered_group = None;
        }
        let lead = keys.last().copied();
        let anchor = keys.first().copied();
        self.geo_selection = Selection::new(keys, lead, anchor);
        self.geo_synced = ids;
    }

    /// The Geometry panel: `Document.groups` walked recursively, plus the
    /// derived Unassigned leaf list. Double-click enters a group, click
    /// (shift/marquee deep-)selects, group/ungroup dispatch GroupCreate /
    /// GroupUngroup after the UI pass (D-08).
    pub fn geometry_panel(&mut self, ui: &mut egui::Ui) {
        self.sync_geometry_with_selection();
        // Snapshot the document into plain rows first: the UI pass never touches
        // self.engine.doc, and commands dispatch only after show() returns.
        let (row_infos, visuals, entered_parent) = self.geometry_row_model();
        let mut pass = GeoPass {
            events: Vec::new(),
            // Tag "…" click: the shape row whose operation tags overflow.
            tag_click: std::cell::RefCell::new(None),
            make_group: false,
            ungroup: false,
            assign: false,
            selection: std::mem::take(&mut self.geo_selection),
            row_infos,
            visuals,
        };

        let keys_before = pass.selection.items.clone();
        self.geometry_tree(ui, &mut pass);
        let tree_changed = pass.selection.items != keys_before;

        let GeoPass {
            events,
            tag_click,
            make_group,
            ungroup,
            assign,
            selection,
            ..
        } = pass;
        self.geo_selection = selection;

        if assign {
            self.assign_dialog = true;
        }

        self.follow_geometry_selection(tree_changed);
        self.apply_geometry_events(events, entered_parent);

        if make_group {
            self.group_geometry_selection();
        }
        if ungroup {
            self.ungroup_geometry_selection();
        }
        if let Some((shape, target, anchor)) = tag_click.into_inner() {
            self.tag_popup = Some((shape, target, anchor));
            self.tag_popup_open = true;
        }
    }

    /// Plain row data for the current tree: the list rows, how each is drawn,
    /// and the group the up row returns to.
    fn geometry_row_model(&self) -> (Vec<GeoRowInfo>, Vec<(GeoKey, RowVisual)>, Option<u64>) {
        use stencilcraft_ui_egui::layers::{self, GeoRow};

        let (geo_rows, entered_parent) = {
            let doc = &self.engine.doc;
            let rows = layers::build_geometry_rows(doc, &self.open_geo_groups, self.entered_group);
            let parent = self.entered_group.and_then(|id| parent_group(doc, id));
            (rows, parent)
        };
        let doc = &self.engine.doc;
        let mut row_infos: Vec<GeoRowInfo> = Vec::with_capacity(geo_rows.len());
        let mut visuals: Vec<(GeoKey, RowVisual)> = Vec::with_capacity(geo_rows.len());
        for row in &geo_rows {
            match *row {
                GeoRow::Up => {
                    row_infos.push(GeoRowInfo {
                        key: GeoKey::Up,
                        depth: 0,
                        has_children: false,
                        open: false,
                    });
                    visuals.push((
                        GeoKey::Up,
                        RowVisual {
                            label: "..".to_string(),
                            detail: String::new(),
                            icon: Some(IconId::new("layers")),
                            swatch: None,
                            dimmed: false,
                        },
                    ));
                }
                GeoRow::Group { id, depth } => {
                    let Some(group) = doc.groups.iter().find(|g| g.id == id) else {
                        continue;
                    };
                    let label = if group.name.is_empty() {
                        format!("Group {id}")
                    } else {
                        group.name.clone()
                    };
                    let members = layers::group_member_shapes(doc, id);
                    row_infos.push(GeoRowInfo {
                        key: GeoKey::Group(id),
                        depth,
                        has_children: true,
                        open: self.open_geo_groups.contains(&id),
                    });
                    visuals.push((
                        GeoKey::Group(id),
                        RowVisual {
                            detail: format!("{} shapes", members.len()),
                            label,
                            icon: Some(IconId::new("layers")),
                            swatch: None,
                            dimmed: false,
                        },
                    ));
                }
                GeoRow::Shape { id, depth } => {
                    push_shape_row(doc, &mut row_infos, &mut visuals, id, depth);
                }
                GeoRow::UnassignedShape { id } => {
                    push_shape_row(doc, &mut row_infos, &mut visuals, id, 1);
                }
                GeoRow::UnassignedGroup => {
                    row_infos.push(GeoRowInfo {
                        key: GeoKey::Unassigned,
                        depth: 0,
                        has_children: true,
                        open: self.open_geo_groups.contains(&layers::UNASSIGNED_GROUP),
                    });
                    visuals.push((
                        GeoKey::Unassigned,
                        RowVisual {
                            label: "Layer 0".to_string(),
                            detail: String::new(),
                            icon: Some(IconId::new("layers")),
                            swatch: None,
                            dimmed: false,
                        },
                    ));
                }
                GeoRow::Image { id } => {
                    let Some(image) = doc.images.iter().find(|image| image.id == id) else {
                        continue;
                    };
                    row_infos.push(GeoRowInfo {
                        key: GeoKey::Image(id),
                        depth: 1,
                        has_children: false,
                        open: false,
                    });
                    visuals.push((
                        GeoKey::Image(id),
                        RowVisual {
                            label: image.name.clone(),
                            detail: format!("{:.1} × {:.1} mm", image.width_mm, image.height_mm),
                            icon: Some(IconId::new("image")),
                            swatch: None,
                            // Like a shape row: dim until an operation holds it.
                            dimmed: stencilcraft_ui_egui::layers::operation_tags(doc, id)
                                .is_empty(),
                        },
                    ));
                }
            }
        }
        (row_infos, visuals, entered_parent)
    }

    /// Draw the panel: the tree and its footer buttons. Records the clicks and
    /// list events in `pass`; nothing is dispatched here.
    fn geometry_tree(&self, ui: &mut egui::Ui, pass: &mut GeoPass) {
        let selected_keys: Vec<GeoKey> = pass.selection.items.clone();
        let source = GeoSource {
            rows: &pass.row_infos,
        };

        Panel::new("Geometry")
            .footer(|ui, _| {
                craft_ui::layout_components::Row::new()
                    .fill_width()
                    .align(craft_ui::layout::RowAlign::End)
                    .show(ui, |ui, _| {
                        // Each footer action has its own drawing: a cube split apart, a cube in its frame, a list
                        // gaining an entry. Operations keeps the plus-square and the link.
                        if IconButton::new(IconId::new("split_cross"))
                            .label("Ungroup selected")
                            .enabled(!selected_keys.is_empty())
                            .show(ui)
                            .clicked()
                        {
                            pass.ungroup = true;
                        }
                        if IconButton::new(IconId::new("cube_focus"))
                            .label("Group selection")
                            .enabled(!selected_keys.is_empty())
                            .show(ui)
                            .clicked()
                        {
                            pass.make_group = true;
                        }
                        if IconButton::new(IconId::new("list_plus"))
                            .label("Add shape to operation")
                            .show(ui)
                            .clicked()
                        {
                            pass.assign = true;
                        }
                    });
            })
            .show(ui, |ui, _| {
                let _ = Section::fixed("Geometry")
                    .id_salt("geometry-tree-header")
                    .show(ui, |ui, _| {
                        let out = List::new("Geometry")
                            .id_salt("geometry-tree")
                            .tree(true)
                            // Shape and image rows drag onto an Operations row; the list
                            // never reorders.
                            .drag_payload(|drag: &craft_ui::contract::ListDrag<GeoKey>| {
                                let mut payload = GeometryDrag {
                                    shapes: Vec::new(),
                                    images: Vec::new(),
                                };
                                for key in &drag.keys {
                                    match key {
                                        GeoKey::Shape(id) => payload.shapes.push(*id),
                                        GeoKey::Image(id) => payload.images.push(*id),
                                        _ => {}
                                    }
                                }
                                (!payload.is_empty()).then_some(payload)
                            })
                            .natural_height(true)
                            .selection(Bind::bound(&mut pass.selection))
                            .show_items(ui, &source, &mut |key, icx| {
                                let row_key = *key;
                                let visual = pass
                                    .visuals
                                    .iter()
                                    .find(|(k, _)| *k == row_key)
                                    .map(|(_, v)| v);
                                let mut row = ListRow::new(
                                    visual.map(|v| v.label.clone()).unwrap_or_default(),
                                )
                                .cells(icx.cells());
                                // Depth and disclosure are the host's to declare.
                                if let Some(info) = pass.row_infos.iter().find(|r| r.key == row_key)
                                {
                                    row = row.depth(info.depth);
                                    if info.has_children {
                                        row = row.group(info.open);
                                    }
                                }
                                if let Some(v) = visual {
                                    if !v.detail.is_empty() {
                                        row = row.detail(v.detail.clone());
                                    }
                                    if let Some(icon) = &v.icon {
                                        row = row.icon(IconSpec::svg(icon.clone()));
                                    }
                                    // Contextual operation pills on a shape or image row:
                                    // images are operation members like shapes.
                                    if let GeoKey::Shape(id) | GeoKey::Image(id) = row_key {
                                        row = self.with_operation_tags(
                                            row,
                                            id,
                                            &v.label,
                                            &pass.tag_click,
                                        );
                                    }
                                    if v.dimmed {
                                        row = row.ink(RowInk::Dimmed);
                                    }
                                }
                                row
                            });
                        pass.events.extend(out.events);
                    });
            });
    }

    /// Add the operation pills (up to three, then an overflow button) to a shape
    /// row; their clicks are recorded in `tag_click`.
    fn with_operation_tags<'a>(
        &self,
        mut row: ListRow<'a>,
        id: u64,
        label: &str,
        tag_click: &'a std::cell::RefCell<Option<(u64, TagTarget, egui::Response)>>,
    ) -> ListRow<'a> {
        use stencilcraft_ui_egui::layers;

        let doc = &self.engine.doc;
        let tags = layers::operation_tags(doc, id);
        for op in tags.iter().filter_map(|i| doc.operations.get(*i)).take(3) {
            let hit = tag_click;
            let name = op.name.clone();
            let op_id = op.id;
            // A compact chip in the operation's colour; the ink
            // (white or black) is picked for contrast.
            // The colour the canvas paints this operation in, which
            // is also its swatch in the Operations panel.
            let tint = craft_theme::Rgba::from(Srgba::from(self.operation_colour(op)));
            // Paints just the name; the full phrase stays the
            // accessible name.
            row = row.trailing_field(
                Button::new(format!("{name} operation on {label}"))
                    .painted(name.clone())
                    .size(ControlSize::Sm)
                    .tint(tint),
                move |out| {
                    if out.clicked() {
                        *hit.borrow_mut() = Some((id, TagTarget::Operation(op_id), out.response));
                    }
                },
            );
        }
        if tags.len() > 3 {
            let hit = tag_click;
            row = row.trailing_field(
                IconButton::new(IconId::new("more"))
                    .label(format!("More operations for {label}"))
                    .size(ControlSize::Sm),
                move |out| {
                    if out.clicked() {
                        *hit.borrow_mut() = Some((id, TagTarget::Overflow, out.response));
                    }
                },
            );
        }
        row
    }

    /// Deep-select: a selected group stands for every shape it holds. A tree selection
    /// the user just changed is followed even when it is now empty, so deselecting the
    /// last row clears the canvas. An empty tree selection the user did not touch comes
    /// from the canvas (stale ids the tree skipped) and leaves the canvas alone.
    fn follow_geometry_selection(&mut self, tree_changed: bool) {
        let shapes = {
            let doc = &self.engine.doc;
            shapes_of_geo_selection(doc, &self.geo_selection.items)
        };
        if (tree_changed || !shapes.is_empty()) && shapes != self.selected_shapes {
            self.select_exact(shapes);
        }
        // An image row stands for the placed image, never for a shape: shapes and an
        // image are not selected together.
        if tree_changed && self.selected_shapes.is_empty() {
            self.selected_image = image_of_geo_selection(&self.geo_selection.items);
        }
        // The tree itself made (or left) this selection: nothing to follow.
        self.geo_synced = self.selected_shapes.clone();
    }

    /// Apply the list's open/close and double-click events to the tree state.
    fn apply_geometry_events(
        &mut self,
        events: Vec<CollectionEvent<GeoKey, RowEvent>>,
        entered_parent: Option<u64>,
    ) {
        use stencilcraft_ui_egui::layers;

        for ev in events {
            match ev {
                CollectionEvent::Open(change) => match change.key {
                    GeoKey::Group(id) => {
                        if change.open {
                            self.open_geo_groups.insert(id);
                        } else {
                            self.open_geo_groups.remove(&id);
                        }
                    }
                    GeoKey::Unassigned => {
                        if change.open {
                            self.open_geo_groups.insert(layers::UNASSIGNED_GROUP);
                        } else {
                            self.open_geo_groups.remove(&layers::UNASSIGNED_GROUP);
                        }
                    }
                    _ => {}
                },
                // Double-click enters a group; on the ".." row it goes back up.
                CollectionEvent::Activate(GeoKey::Group(id)) => {
                    self.entered_group = Some(id);
                    self.open_geo_groups.insert(id);
                }
                CollectionEvent::Activate(GeoKey::Up) => {
                    self.entered_group = entered_parent;
                }
                _ => {}
            }
        }
    }

    /// Group the selected shapes and groups (needs at least two).
    fn group_geometry_selection(&mut self) {
        let mut ids = Vec::new();
        let mut groups = Vec::new();
        for key in &self.geo_selection.items {
            match key {
                GeoKey::Shape(id) => ids.push(*id),
                GeoKey::Group(id) => groups.push(*id),
                GeoKey::Up | GeoKey::Unassigned | GeoKey::Image(_) => {}
            }
        }
        if ids.len() + groups.len() >= 2 {
            let name = format!("Group {}", self.engine.doc.groups.len() + 1);
            self.run_command(Command::Document(DocumentCommand::GroupCreate {
                ids,
                groups,
                name,
            }));
        } else {
            self.status = "select two or more shapes or groups to group".to_string();
        }
    }

    /// Ungroup every selected group, then drop those group keys from the tree
    /// selection: the groups are gone, and a repeated action must not resubmit them.
    fn ungroup_geometry_selection(&mut self) {
        let is_group = |key: &GeoKey| matches!(key, GeoKey::Group(_));
        for key in self.geo_selection.items.clone() {
            if let GeoKey::Group(id) = key {
                self.run_command(Command::Document(DocumentCommand::GroupUngroup { id }));
            }
        }
        let selection = &mut self.geo_selection;
        selection.items.retain(|key| !is_group(key));
        if selection.lead.as_ref().is_some_and(is_group) {
            selection.lead = selection.items.last().copied();
        }
        if selection.anchor.as_ref().is_some_and(is_group) {
            selection.anchor = selection.items.first().copied();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_two_rects() -> StencilApp {
        let mut app = StencilApp::new(None);
        for x in [0.0, 20.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        app
    }

    #[test]
    fn deselecting_the_last_tree_row_clears_the_canvas_selection() {
        let mut app = app_with_two_rects();
        app.set_selection([1]);
        app.geo_selection = Selection::default();

        // The empty tree selection came from the canvas side: leave the shape selected.
        app.follow_geometry_selection(false);
        assert_eq!(app.selected_shapes, vec![1]);

        // The user emptied the tree: the shapes it represented are deselected.
        app.follow_geometry_selection(true);
        assert!(app.selected_shapes.is_empty());
        assert!(app.geo_synced.is_empty());
    }

    #[test]
    fn ungrouping_drops_the_group_keys_from_the_tree_selection() {
        let mut app = app_with_two_rects();
        app.run_command(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![1, 2],
            groups: Vec::new(),
            name: "G".to_string(),
        }));
        let group = app.engine.doc.groups[0].id;
        app.geo_selection = Selection::new(
            vec![GeoKey::Group(group), GeoKey::Shape(1)],
            Some(GeoKey::Group(group)),
            Some(GeoKey::Group(group)),
        );

        app.ungroup_geometry_selection();

        assert!(app.engine.doc.groups.is_empty());
        assert_eq!(app.geo_selection.items, vec![GeoKey::Shape(1)]);
        assert_eq!(app.geo_selection.lead, Some(GeoKey::Shape(1)));
        assert_eq!(app.geo_selection.anchor, Some(GeoKey::Shape(1)));
        // A repeated ungroup finds nothing left to submit.
        app.status.clear();
        app.ungroup_geometry_selection();
        assert!(app.status.is_empty(), "{}", app.status);
    }
}
