use crate::operations::OperationPreset;
use craft_behavior::IconId;
use eframe::egui;

/// The eye column of the Layers panel's lists.
pub(crate) const EYE_COLUMN: craft_behavior::ColumnKey = craft_behavior::ColumnKey::new("eye");
pub(crate) const LINK_COLUMN: craft_behavior::ColumnKey = craft_behavior::ColumnKey::new("link");
pub(crate) const LOCK_COLUMN: craft_behavior::ColumnKey = craft_behavior::ColumnKey::new("lock");
pub(crate) const NAME_COLUMN: craft_behavior::ColumnKey = craft_behavior::ColumnKey::new("name");

/// Stable key for one row of the geometry tree panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GeoKey {
    /// The ".." row shown while a group is entered.
    Up,
    Group(u64),
    /// A shape leaf (inside a group or under Unassigned).
    Shape(u64),
    /// A placed raster image row (always under Unassigned).
    Image(u64),
    Unassigned,
}

/// Stable key for one row of the operations panel: an operation by its id, so a key keeps
/// naming the same operation when others are added, moved or deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OpKey {
    Op(u64),
    Member { op: u64, shape: u64 },
}

/// One operations tree row: its key, depth and disclosure state.
#[derive(Clone, Copy)]
pub(crate) struct OpRowInfo {
    pub(crate) key: OpKey,
    pub(crate) depth: usize,
    pub(crate) has_children: bool,
    pub(crate) open: bool,
    /// The operation is linked to a profile (the link column's toggle state).
    pub(crate) linked: bool,
}

pub(crate) struct OpSource<'a> {
    pub(crate) rows: &'a [OpRowInfo],
    pub(crate) doc: &'a stencilcraft_doc::Document,
}

impl craft_behavior::DisplayOrder<OpKey> for OpSource<'_> {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, at: usize) -> OpKey {
        self.rows[at].key
    }

    fn index_of(&self, key: &OpKey) -> Option<usize> {
        self.rows.iter().position(|row| row.key == *key)
    }

    fn depth(&self, at: usize) -> usize {
        self.rows[at].depth
    }

    fn has_children(&self, at: usize) -> bool {
        self.rows[at].has_children
    }

    fn open(&self, at: usize) -> bool {
        self.rows[at].open
    }
}

impl craft_behavior::ItemSource<OpKey> for OpSource<'_> {
    fn toggled(&self, at: usize, column: &craft_behavior::ColumnKey) -> bool {
        match self.rows[at].key {
            OpKey::Op(id) => self
                .doc
                .operations
                .iter()
                .find(|op| op.id == id)
                .is_some_and(|op| {
                    if *column == EYE_COLUMN {
                        op.visible
                    } else if *column == LINK_COLUMN {
                        self.rows[at].linked
                    } else if *column == LOCK_COLUMN {
                        op.locked
                    } else {
                        false
                    }
                }),
            OpKey::Member { .. } => false,
        }
    }
}

/// One geometry tree row: its key, depth and disclosure state.
#[derive(Clone, Copy)]
pub(crate) struct GeoRowInfo {
    pub(crate) key: GeoKey,
    pub(crate) depth: usize,
    pub(crate) has_children: bool,
    pub(crate) open: bool,
}

/// The geometry tree as an item source: depth and disclosure come from `GeoRowInfo`.
pub(crate) struct GeoSource<'a> {
    pub(crate) rows: &'a [GeoRowInfo],
}

impl craft_behavior::DisplayOrder<GeoKey> for GeoSource<'_> {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, at: usize) -> GeoKey {
        self.rows[at].key
    }

    fn index_of(&self, key: &GeoKey) -> Option<usize> {
        self.rows.iter().position(|row| row.key == *key)
    }

    fn depth(&self, at: usize) -> usize {
        self.rows[at].depth
    }

    fn has_children(&self, at: usize) -> bool {
        self.rows[at].has_children
    }

    fn open(&self, at: usize) -> bool {
        self.rows[at].open
    }
}

impl craft_behavior::ItemSource<GeoKey> for GeoSource<'_> {}

/// A double-click highlight on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Highlight {
    /// Every member of the operation.
    Operation(u64),
    /// One member shape of an operation.
    Member { op: u64, shape: u64 },
}

/// The geometry a Geometry row drag carries onto an Operations row: the shapes and the
/// placed images its rows selected, in the order the tree listed them.
#[derive(Clone, Debug)]
pub(crate) struct GeometryDrag {
    pub(crate) shapes: Vec<u64>,
    pub(crate) images: Vec<u64>,
}

impl GeometryDrag {
    pub(crate) fn is_empty(&self) -> bool {
        self.shapes.is_empty() && self.images.is_empty()
    }
}

/// The `(operation, shape)` members an Operations member-row drag carries onto
/// another operation row.
#[derive(Clone, Debug)]
pub(crate) struct MembersDrag {
    pub(crate) members: Vec<(u64, u64)>,
    /// The row the pointer grabbed: a Shift drag copies just this one, since Shift
    /// on the press also extends the selection.
    pub(crate) grabbed: Option<(u64, u64)>,
}

/// An operation row drag that reorders it in the pass order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OpReorderDrag {
    pub(crate) id: u64,
}

/// What an Operations row drag carries: member rows move members, operation rows reorder.
#[derive(Clone, Debug)]
pub(crate) enum OpsDrag {
    Members(MembersDrag),
    Reorder(OpReorderDrag),
}

/// Which operation-tag control opened the geometry tag menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagTarget {
    /// A specific operation pill: only that operation's actions.
    Operation(u64),
    /// The overflow button: one submenu per operation after the first three.
    Overflow,
}

/// Pre-built display data for one tree row; the panel never reads the doc mid-pass.
pub(crate) struct RowVisual {
    pub(crate) label: String,
    pub(crate) detail: String,
    pub(crate) icon: Option<IconId>,
    pub(crate) swatch: Option<egui::Color32>,
    pub(crate) dimmed: bool,
}

/// The icon an operation row shows: the preset catalogue's icon where the kind
/// matches a preset, the stored icon name's slot otherwise.
pub(crate) fn operation_icon(op: &stencilcraft_doc::Operation) -> IconId {
    if let Some(preset) = operation_preset(op) {
        return preset.icon();
    }
    match op.icon.as_deref() {
        Some("scissors") => IconId::new("scissors"),
        Some("flame") => IconId::new("flame"),
        Some("spline") => IconId::new("spline"),
        Some("ruler") => IconId::new("ruler"),
        _ => IconId::new("settings"),
    }
}

/// The built-in preset whose kind equals `op`'s, if any.
fn operation_preset(op: &stencilcraft_doc::Operation) -> Option<OperationPreset> {
    OperationPreset::ALL
        .iter()
        .copied()
        .find(|preset| preset.kind() == op.kind)
}

/// The shapes a geometry-panel selection stands for: a group deep-selects to
/// every shape it holds, nested groups included (D-08).
pub(crate) fn shapes_of_geo_selection(
    doc: &stencilcraft_doc::Document,
    keys: &[GeoKey],
) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    for key in keys {
        match key {
            GeoKey::Group(id) => {
                for shape in stencilcraft_ui_egui::layers::group_member_shapes(doc, *id) {
                    if !out.contains(&shape) {
                        out.push(shape);
                    }
                }
            }
            GeoKey::Shape(id) => {
                if !out.contains(id) {
                    out.push(*id);
                }
            }
            GeoKey::Up | GeoKey::Unassigned | GeoKey::Image(_) => {}
        }
    }
    out
}

/// The placed image a geometry selection names: every key must be an image row
/// (images are never selected together with shapes). The lead image is returned.
pub(crate) fn image_of_geo_selection(keys: &[GeoKey]) -> Option<u64> {
    let mut image = None;
    for key in keys {
        match key {
            GeoKey::Image(id) => image = Some(*id),
            _ => return None,
        }
    }
    image
}

/// The group that directly contains `id`, if any (for the ".." navigation row).
pub(crate) fn parent_group(doc: &stencilcraft_doc::Document, id: u64) -> Option<u64> {
    doc.groups.iter().find_map(|g| {
        g.children
            .iter()
            .any(|c| matches!(c, stencilcraft_doc::GroupChild::Group(inner) if *inner == id))
            .then_some(g.id)
    })
}

/// Append one geometry shape row, with its operation tags as the row detail:
/// `#id #id …` chips (D-09).
pub(crate) fn push_shape_row(
    doc: &stencilcraft_doc::Document,
    row_infos: &mut Vec<GeoRowInfo>,
    visuals: &mut Vec<(GeoKey, RowVisual)>,
    id: u64,
    depth: usize,
) {
    use stencilcraft_ui_egui::layers;
    let key = GeoKey::Shape(id);
    let tags = layers::operation_tags(doc, id);
    row_infos.push(GeoRowInfo {
        key,
        depth,
        has_children: false,
        open: false,
    });
    visuals.push((
        key,
        RowVisual {
            label: format!("#{id}"),
            detail: String::new(),
            icon: Some(IconId::new("spline")),
            swatch: None,
            dimmed: tags.is_empty(),
        },
    ));
}
