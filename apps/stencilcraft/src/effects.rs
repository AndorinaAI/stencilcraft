//! The Effect menu's generators as one Effects panel: Rhinestone, Sketch Fill, Stipple,
//! Emboss/Deboss patterns, Warp (Arc, Flag, Bulge, Perspective…), Puzzle, Pop-up Card, Weed
//! Lines and Border and Remove Background. Each effect is an engine command; the panel edits
//! its parameters, previews the result live (the command run on a copy of the document) and
//! Apply runs it for real as one undo step. Effect › Apply Last Effect repeats the last one on
//! the current selection.

use craft_theme::{ControlSize, Variant};
use craft_ui::buttons::Button;
use craft_ui::choice::Checkbox;
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::pickers::Select;
use craft_ui::sections::Panel;
use eframe::egui;
use serde_json::{Map, Value, json};
use stencilcraft_engine::{Command, Engine};
use stencilcraft_geom::BezPath;

use crate::panels::{hint, labelled, number};
use crate::{StencilApp, WorkspacePanel};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectKind {
    Rhinestone,
    SketchFill,
    Stipple,
    EmbossPattern,
    Warp,
    Puzzle,
    PopupCard,
    WeedLines,
    RemoveBackground,
    Bridges,
    ImageEffects,
    Lattice,
    ReduceColours,
    Despeckle,
    Smooth,
    ObjectOnPath,
    AdvancedReplicate,
    LeatherPunch,
    ReleaseEffects,
    Nesting,
}

/// An Effect or Panels menu item that opens the Effects panel on an effect, maybe preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectMenu {
    Rhinestone,
    SketchFill,
    Stipple,
    EmbossPattern,
    WarpArc,
    WarpFlag,
    WarpBulge,
    WarpPerspective,
    WarpConical,
    PopupCard,
    Puzzle,
    WeedLines,
    RemoveBackground,
    Bridges,
    ImageEffects,
    Lattice,
    ReduceColours,
    Despeckle,
    Smooth,
    ObjectOnPath,
    AdvancedReplicate,
    LeatherPunch,
    ReleaseEffects,
    Nesting,
}

impl EffectMenu {
    fn open(self) -> (EffectKind, Vec<(&'static str, Value)>) {
        let warp = |style: &str| (EffectKind::Warp, vec![("style", json!(style))]);
        match self {
            Self::Rhinestone => (EffectKind::Rhinestone, Vec::new()),
            Self::SketchFill => (EffectKind::SketchFill, Vec::new()),
            Self::Stipple => (EffectKind::Stipple, Vec::new()),
            Self::EmbossPattern => (EffectKind::EmbossPattern, Vec::new()),
            Self::WarpArc => warp("arc"),
            Self::WarpFlag => warp("flag"),
            Self::WarpBulge => warp("bulge"),
            Self::WarpConical => warp("conical"),
            Self::WarpPerspective => (
                EffectKind::Warp,
                vec![("style", json!("none")), ("vertical", json!(0.3))],
            ),
            Self::PopupCard => (EffectKind::PopupCard, Vec::new()),
            Self::Puzzle => (EffectKind::Puzzle, Vec::new()),
            Self::WeedLines => (EffectKind::WeedLines, Vec::new()),
            Self::RemoveBackground => (EffectKind::RemoveBackground, Vec::new()),
            Self::Bridges => (EffectKind::Bridges, Vec::new()),
            Self::ImageEffects => (EffectKind::ImageEffects, Vec::new()),
            Self::Lattice => (EffectKind::Lattice, Vec::new()),
            Self::ReduceColours => (EffectKind::ReduceColours, Vec::new()),
            Self::Despeckle => (EffectKind::Despeckle, Vec::new()),
            Self::Smooth => (EffectKind::Smooth, Vec::new()),
            Self::ObjectOnPath => (EffectKind::ObjectOnPath, Vec::new()),
            Self::AdvancedReplicate => (EffectKind::AdvancedReplicate, Vec::new()),
            Self::LeatherPunch => (EffectKind::LeatherPunch, Vec::new()),
            Self::ReleaseEffects => (EffectKind::ReleaseEffects, Vec::new()),
            Self::Nesting => (EffectKind::Nesting, Vec::new()),
        }
    }
}

/// What an effect works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// Every selected shape (`ids`).
    Shapes,
    /// The one selected shape (`id`).
    Shape,
    /// The picked placed image (`id`).
    Image,
    /// Every selected shape and placed image (`ids`), for packing both together.
    Geometry,
    /// Nothing: the effect makes new shapes on the page.
    Page,
    /// Two or more shapes: the largest is the path (`path_id`), the others are copied along
    /// it (`ids`).
    OnPath,
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Num {
        min: f64,
        max: f64,
        unit: &'static str,
    },
    Int {
        min: f64,
        max: f64,
    },
    Bool,
    Choice(&'static [(&'static str, &'static str)]),
}

#[derive(Clone, Copy, Debug)]
struct Field {
    /// A parameter key; dots reach into nested objects (`tool.deboss`).
    key: &'static str,
    label: &'static str,
    kind: Kind,
}

const fn num(
    key: &'static str,
    label: &'static str,
    min: f64,
    max: f64,
    unit: &'static str,
) -> Field {
    Field {
        key,
        label,
        kind: Kind::Num { min, max, unit },
    }
}

const fn int(key: &'static str, label: &'static str, min: f64, max: f64) -> Field {
    Field {
        key,
        label,
        kind: Kind::Int { min, max },
    }
}

const fn choice(
    key: &'static str,
    label: &'static str,
    options: &'static [(&'static str, &'static str)],
) -> Field {
    Field {
        key,
        label,
        kind: Kind::Choice(options),
    }
}

const STONE_SIZES: &[(&str, &str)] = &[
    ("ss6", "SS6"),
    ("ss8", "SS8"),
    ("ss10", "SS10"),
    ("ss12", "SS12"),
    ("ss16", "SS16"),
    ("ss20", "SS20"),
    ("ss30", "SS30"),
];
const STONE_LAYOUTS: &[(&str, &str)] = &[
    ("outline", "Outline"),
    ("fill", "Fill"),
    ("outline-fill", "Outline and fill"),
];
const STONE_PATTERNS: &[(&str, &str)] = &[("hex", "Offset rows"), ("grid", "Grid")];
const SKETCH_PATTERNS: &[(&str, &str)] = &[
    ("lines", "Lines"),
    ("cross-hatch", "Cross-hatch"),
    ("grid", "Grid"),
    ("concentric", "Concentric"),
    ("spiral", "Spiral"),
    ("cross-stitch", "Cross-stitch"),
];
const STIPPLE_PATTERNS: &[(&str, &str)] = &[
    ("stipple-random", "Random dots"),
    ("stipple-grid", "Dot grid"),
];
const WARP_STYLES: &[(&str, &str)] = &[
    ("arc", "Arc"),
    ("arc-lower", "Arc lower"),
    ("arc-upper", "Arc upper"),
    ("arch", "Arch"),
    ("bulge", "Bulge"),
    ("shell-lower", "Shell lower"),
    ("shell-upper", "Shell upper"),
    ("flag", "Flag"),
    ("wave", "Wave"),
    ("fish", "Fish"),
    ("rise", "Rise"),
    ("fisheye", "Fisheye"),
    ("inflate", "Inflate"),
    ("squeeze", "Squeeze"),
    ("twist", "Twist"),
    ("conical", "Conical (cup wrap)"),
    ("none", "Perspective (distort only)"),
];
const LATTICE_HOLES: &[(&str, &str)] = &[
    ("square", "Squares"),
    ("circle", "Circles"),
    ("diamond", "Diamonds"),
    ("hexagon", "Hexagons"),
];
const BRIDGE_DIRECTIONS: &[(&str, &str)] = &[
    ("vertical", "Above and below"),
    ("horizontal", "Left and right"),
    ("both", "All four sides"),
];
const REPLICATE_DIRECTIONS: &[(&str, &str)] = &[
    ("on-top", "On top"),
    ("left", "Left"),
    ("right", "Right"),
    ("above", "Above"),
    ("below", "Below"),
    ("angle", "At an angle"),
];
const WEED_DIRECTIONS: &[(&str, &str)] = &[
    ("vertical", "Vertical"),
    ("horizontal", "Horizontal"),
    ("both", "Both"),
];
const NEST_ALGORITHMS: &[(&str, &str)] = &[
    ("bounding-box", "Bounding boxes"),
    ("voxel", "Voxel (shape-aware)"),
];

struct EffectDef {
    kind: EffectKind,
    title: &'static str,
    command: &'static str,
    target: Target,
    fields: &'static [Field],
}

const EFFECTS: &[EffectDef] = &[
    EffectDef {
        kind: EffectKind::ObjectOnPath,
        title: "Object on Path",
        command: "generate.object-on-path",
        target: Target::OnPath,
        fields: &[
            Field {
                key: "perpendicular",
                label: "Perpendicular",
                kind: Kind::Bool,
            },
            num("start_angle_deg", "Start angle", -360.0, 360.0, "°"),
            num("increment_angle_deg", "Increment angle", -360.0, 360.0, "°"),
            num("start_position_mm", "Start position", 0.0, 100_000.0, "mm"),
            num(
                "section_length_mm",
                "Section length (0 = all)",
                0.0,
                100_000.0,
                "mm",
            ),
            int("count", "Number of repeats", 1.0, 10_000.0),
        ],
    },
    EffectDef {
        kind: EffectKind::AdvancedReplicate,
        title: "Advanced Replicate",
        command: "generate.replicate",
        target: Target::Shapes,
        fields: &[
            int("count", "Number of copies", 1.0, 1000.0),
            choice("direction", "Position each copy", REPLICATE_DIRECTIONS),
            num("angle_deg", "Angle", -360.0, 360.0, "°"),
            num("gap_mm", "Gap", 0.0, 10_000.0, "mm"),
        ],
    },
    EffectDef {
        kind: EffectKind::LeatherPunch,
        title: "Leather Punch",
        command: "generate.punch",
        target: Target::Shapes,
        fields: &[
            num("diameter_mm", "Punch size", 0.5, 50.0, "mm"),
            num("spacing_mm", "Spacing", 0.5, 1000.0, "mm"),
        ],
    },
    EffectDef {
        kind: EffectKind::Nesting,
        title: "Nesting",
        command: "shapes.nest",
        target: Target::Geometry,
        fields: &[
            num("spacing_mm", "Spacing", 0.0, 100.0, "mm"),
            num(
                "rotation_step_deg",
                "Rotation step (0 = upright)",
                0.0,
                180.0,
                "°",
            ),
            choice("algorithm", "Algorithm", NEST_ALGORITHMS),
            num("voxel_mm", "Voxel cell", 0.1, 10.0, "mm"),
        ],
    },
    EffectDef {
        kind: EffectKind::ReleaseEffects,
        title: "Release Effects",
        command: "generate.release",
        target: Target::Shapes,
        fields: &[],
    },
    EffectDef {
        kind: EffectKind::Lattice,
        title: "Lattice",
        command: "generate.lattice",
        target: Target::Shapes,
        fields: &[
            choice("hole", "Holes", LATTICE_HOLES),
            num("hole_mm", "Hole size", 0.2, 500.0, "mm"),
            num("wall_mm", "Wall", 0.1, 500.0, "mm"),
            num("border_mm", "Border", 0.0, 500.0, "mm"),
        ],
    },
    EffectDef {
        kind: EffectKind::ImageEffects,
        title: "Image Effects",
        command: "image.adjust",
        target: Target::Image,
        fields: &[
            num("brightness", "Brightness", -100.0, 100.0, "%"),
            num("contrast", "Contrast", -100.0, 100.0, "%"),
            num("saturation", "Saturation", -100.0, 100.0, "%"),
            Field {
                key: "grayscale",
                label: "Greyscale",
                kind: Kind::Bool,
            },
            Field {
                key: "invert",
                label: "Invert",
                kind: Kind::Bool,
            },
        ],
    },
    EffectDef {
        kind: EffectKind::Bridges,
        title: "Bridges",
        command: "shapes.bridge",
        target: Target::Shapes,
        fields: &[
            num("width_mm", "Bridge width", 0.1, 100.0, "mm"),
            choice("direction", "Bridges", BRIDGE_DIRECTIONS),
        ],
    },
    EffectDef {
        kind: EffectKind::Rhinestone,
        title: "Rhinestone",
        command: "generate.rhinestone",
        target: Target::Shapes,
        fields: &[
            choice("size", "Stone size", STONE_SIZES),
            num("spacing_mm", "Spacing", 0.0, 50.0, "mm"),
            choice("layout", "Layout", STONE_LAYOUTS),
            int("lines", "Outline lines", 1.0, 2.0),
            choice("pattern", "Fill pattern", STONE_PATTERNS),
        ],
    },
    EffectDef {
        kind: EffectKind::SketchFill,
        title: "Sketch Fill",
        command: "generate.fill",
        target: Target::Shapes,
        fields: &[
            choice("pattern", "Pattern", SKETCH_PATTERNS),
            num("spacing_mm", "Spacing", 0.1, 100.0, "mm"),
            num("angle_deg", "Angle", -180.0, 180.0, "°"),
            num("inset_mm", "Inset", 0.0, 100.0, "mm"),
        ],
    },
    EffectDef {
        kind: EffectKind::Stipple,
        title: "Stipple",
        command: "generate.fill",
        target: Target::Shapes,
        fields: &[
            choice("pattern", "Pattern", STIPPLE_PATTERNS),
            num("spacing_mm", "Spacing", 0.1, 100.0, "mm"),
            num("dot_mm", "Dot size", 0.05, 20.0, "mm"),
            num("angle_deg", "Angle", -180.0, 180.0, "°"),
            int("seed", "Variation", 0.0, 1_000_000.0),
        ],
    },
    EffectDef {
        kind: EffectKind::EmbossPattern,
        title: "Emboss / Deboss Patterns",
        command: "generate.tool-lines",
        target: Target::Shapes,
        fields: &[
            Field {
                key: "tool.deboss",
                label: "Deboss",
                kind: Kind::Bool,
            },
            choice("fill.pattern", "Pattern", SKETCH_PATTERNS),
            num("fill.spacing_mm", "Spacing", 0.1, 100.0, "mm"),
            num("fill.angle_deg", "Angle", -180.0, 180.0, "°"),
        ],
    },
    EffectDef {
        kind: EffectKind::Warp,
        title: "Warp",
        command: "generate.warp",
        target: Target::Shapes,
        fields: &[
            choice("style", "Style", WARP_STYLES),
            num("bend", "Bend", -1.0, 1.0, ""),
            num("horizontal", "Horizontal distortion", -1.0, 1.0, ""),
            num("vertical", "Vertical distortion", -1.0, 1.0, ""),
            num("cone_top_mm", "Conical: top diameter", 1.0, 2000.0, "mm"),
            num(
                "cone_bottom_mm",
                "Conical: bottom diameter",
                1.0,
                2000.0,
                "mm",
            ),
            num("cone_slant_mm", "Conical: slant height", 1.0, 2000.0, "mm"),
        ],
    },
    EffectDef {
        kind: EffectKind::Puzzle,
        title: "Puzzle",
        command: "generate.puzzle",
        target: Target::Shape,
        fields: &[
            int("rows", "Rows", 1.0, 50.0),
            int("columns", "Columns", 1.0, 50.0),
            num("tab_size", "Knob size", 0.0, 0.35, ""),
            int("seed", "Variation", 0.0, 1_000_000.0),
        ],
    },
    EffectDef {
        kind: EffectKind::PopupCard,
        title: "Pop-up Card",
        command: "generate.popup",
        target: Target::Page,
        fields: &[
            num("width", "Card width", 20.0, 2000.0, "mm"),
            num("height", "Card height", 20.0, 2000.0, "mm"),
            int("struts", "Struts", 1.0, 50.0),
            num("strut_width_mm", "Strut width", 1.0, 500.0, "mm"),
            num("base_width_pct", "Strut depth", 5.0, 95.0, "%"),
            num("dash_pitch_mm", "Score dashes", 0.0, 50.0, "mm"),
            Field {
                key: "outline",
                label: "Cut the card outline",
                kind: Kind::Bool,
            },
        ],
    },
    EffectDef {
        kind: EffectKind::WeedLines,
        title: "Weed Lines and Border",
        command: "generate.weed",
        target: Target::Shapes,
        fields: &[
            num("margin_mm", "Border margin", 0.0, 1000.0, "mm"),
            num("spacing_mm", "Weed line spacing", 0.0, 1000.0, "mm"),
            choice("direction", "Direction", WEED_DIRECTIONS),
            num("clearance_mm", "Clearance", 0.0, 100.0, "mm"),
        ],
    },
    EffectDef {
        kind: EffectKind::RemoveBackground,
        title: "Remove Background",
        command: "image.remove-background",
        target: Target::Image,
        fields: &[num("tolerance", "Tolerance", 0.0, 100.0, "%")],
    },
    EffectDef {
        kind: EffectKind::ReduceColours,
        title: "Reduce Colours",
        command: "image.reduce-colours",
        target: Target::Image,
        fields: &[int("colours", "Colours", 1.0, 16.0)],
    },
    EffectDef {
        kind: EffectKind::Despeckle,
        title: "Despeckle",
        command: "image.despeckle",
        target: Target::Image,
        fields: &[int("area_px", "Smaller than (pixels)", 1.0, 100_000.0)],
    },
    EffectDef {
        kind: EffectKind::Smooth,
        title: "Smooth",
        command: "image.smooth",
        target: Target::Image,
        fields: &[int("radius_px", "Radius (pixels)", 1.0, 10.0)],
    },
];

fn def(kind: EffectKind) -> Option<&'static EffectDef> {
    EFFECTS.iter().find(|d| d.kind == kind)
}

/// Each effect's starting parameters: the generator's own defaults.
fn defaults(kind: EffectKind) -> Map<String, Value> {
    let value = match kind {
        EffectKind::Rhinestone => {
            serde_json::to_value(stencilcraft_generate::rhinestone::RhinestoneParams::default())
        }
        EffectKind::SketchFill => {
            serde_json::to_value(stencilcraft_generate::fill::FillParams::default())
        }
        EffectKind::Stipple => {
            serde_json::to_value(stencilcraft_generate::fill::FillParams::default()).map(|mut v| {
                v["pattern"] = json!("stipple-random");
                v
            })
        }
        EffectKind::EmbossPattern => {
            serde_json::to_value(stencilcraft_generate::fill::FillParams::default())
                .map(|fill| json!({"tool": {"op": "emboss", "deboss": false}, "fill": fill}))
        }
        EffectKind::Warp => {
            serde_json::to_value(stencilcraft_generate::warp::WarpParams::default())
        }
        EffectKind::Puzzle => {
            serde_json::to_value(stencilcraft_generate::puzzle::PuzzleParams::default())
        }
        EffectKind::PopupCard => {
            serde_json::to_value(stencilcraft_generate::popup::PopupParams::default())
        }
        EffectKind::WeedLines => {
            serde_json::to_value(stencilcraft_generate::weed::WeedParams::default())
        }
        EffectKind::RemoveBackground => Ok(json!({"tolerance": 10.0})),
        EffectKind::ReduceColours => Ok(json!({"colours": 4})),
        EffectKind::Despeckle => Ok(json!({"area_px": 20})),
        EffectKind::Smooth => Ok(json!({"radius_px": 1})),
        EffectKind::Bridges => Ok(json!({"width_mm": 1.5, "direction": "vertical"})),
        EffectKind::Lattice => {
            Ok(json!({"hole": "square", "hole_mm": 5.0, "wall_mm": 1.5, "border_mm": 3.0}))
        }
        EffectKind::ImageEffects => serde_json::to_value(stencilcraft_raster::Adjust::default()),
        EffectKind::ObjectOnPath => {
            serde_json::to_value(stencilcraft_generate::along::AlongParams::default())
        }
        // Silhouette's Advanced Replicate opens at one copy to the right; its Leather Punch
        // at a 3 mm (0.118 in) punch every 3.5 mm (0.138 in).
        EffectKind::AdvancedReplicate => {
            Ok(json!({"count": 1, "direction": "right", "angle_deg": 0.0, "gap_mm": 0.0}))
        }
        EffectKind::LeatherPunch => Ok(json!({"diameter_mm": 3.0, "spacing_mm": 3.5})),
        EffectKind::ReleaseEffects => Ok(json!({})),
        EffectKind::Nesting => Ok(json!({
            "spacing_mm": 2.0,
            "rotation_step_deg": 90.0,
            "algorithm": "voxel",
            "voxel_mm": 1.0
        })),
    };
    match value {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn get<'a>(params: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    let mut parts = key.split('.');
    let first = parts.next()?;
    parts.try_fold(params.get(first)?, |value, part| value.get(part))
}

/// The voxel cell only applies to the voxel algorithm.
fn field_visible(params: &Map<String, Value>, field: &Field) -> bool {
    field.key != "voxel_mm" || get(params, "algorithm").and_then(Value::as_str) == Some("voxel")
}

fn set(params: &mut Map<String, Value>, key: &str, new: Value) {
    let mut parts: Vec<&str> = key.split('.').collect();
    let Some(last) = parts.pop() else {
        return;
    };
    let mut map = params;
    for part in parts {
        let entry = map
            .entry(part.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let Some(next) = entry.as_object_mut() else {
            return;
        };
        map = next;
    }
    map.insert(last.to_string(), new);
}

/// The Effects panel's state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EffectsState {
    pub kind: Option<EffectKind>,
    params: std::collections::HashMap<EffectKind, Map<String, Value>>,
    /// The last effect applied, for Apply Last Effect.
    pub last: Option<(EffectKind, Map<String, Value>)>,
    /// The canvas paints the preview only in a frame the panel was drawn in.
    pub shown: bool,
}

impl EffectsState {
    fn params(&mut self, kind: EffectKind) -> &mut Map<String, Value> {
        self.params.entry(kind).or_insert_with(|| defaults(kind))
    }

    /// Choose `kind`, optionally setting some of its parameters (a menu preset).
    pub fn choose(&mut self, kind: EffectKind, preset: &[(&str, Value)]) {
        self.kind = Some(kind);
        let params = self.params(kind);
        for (key, value) in preset {
            set(params, key, value.clone());
        }
    }
}

/// The live preview and what it was made from.
pub struct EffectPreview {
    kind: EffectKind,
    params: Map<String, Value>,
    selected_shapes: Vec<u64>,
    selected_images: Vec<u64>,
    selected_image: Option<u64>,
    source_doc: stencilcraft_doc::Document,
    pen_draft: Option<craft_draw::ui::pen::EditSubpath>,
    pen_resumed: Option<crate::PenResumedPath>,
    #[cfg(test)]
    pub(crate) command: Value,
    #[cfg(test)]
    pub(crate) doc: stencilcraft_doc::Document,
    pub result: Result<Vec<BezPath>, String>,
    /// A note about the preview, such as a packer falling back to bounding boxes.
    pub note: Option<String>,
}

impl StencilApp {
    fn selected_shapes_in_doc(&self, doc: &stencilcraft_doc::Document) -> Vec<u64> {
        self.selected_shapes
            .iter()
            .copied()
            .filter(|id| {
                doc.get_shape(*id)
                    .is_some_and(stencilcraft_ui_egui::is_selectable)
            })
            .collect()
    }

    /// Object on Path's two parts of the selection: the shape with the largest bounds is the
    /// path, the others are the objects copied along it.
    fn object_and_path(&self, doc: &stencilcraft_doc::Document) -> Result<(u64, Vec<u64>), String> {
        let selected_shapes = self.selected_shapes_in_doc(doc);
        if selected_shapes.len() < 2 {
            return Err("Select the objects and the path to place them on.".into());
        }
        let area = |id: &u64| {
            doc.get_shape(*id).map_or(0.0, |s| {
                let b = stencilcraft_geom::Shape::bounding_box(&s.path);
                b.width() * b.height()
            })
        };
        let path = selected_shapes
            .iter()
            .copied()
            .max_by(|a, b| area(a).total_cmp(&area(b)))
            .ok_or("Select the objects and the path to place them on.")?;
        let ids = selected_shapes
            .into_iter()
            .filter(|id| *id != path)
            .collect();
        Ok((path, ids))
    }

    /// The command for `kind` with `params` on the current selection, as JSON.
    fn effect_command(
        &self,
        kind: EffectKind,
        params: &Map<String, Value>,
    ) -> Result<Value, String> {
        self.effect_command_in_doc(&self.engine.doc, kind, params)
    }

    fn effect_command_in_doc(
        &self,
        doc: &stencilcraft_doc::Document,
        kind: EffectKind,
        params: &Map<String, Value>,
    ) -> Result<Value, String> {
        let d = def(kind).ok_or("unknown effect")?;
        let selected_shapes = self.selected_shapes_in_doc(doc);
        let mut params = params.clone();
        match d.target {
            Target::Shapes => {
                if selected_shapes.is_empty() {
                    return Err("Select shapes first.".into());
                }
                params.insert("ids".into(), json!(selected_shapes));
            }
            Target::Shape => {
                let [id] = selected_shapes.as_slice() else {
                    return Err("Select one shape.".into());
                };
                params.insert("id".into(), json!(id));
            }
            Target::Image => {
                let id = self
                    .selected_image
                    .filter(|id| doc.get_image(*id).is_some())
                    .ok_or("Select a placed image.")?;
                params.insert("id".into(), json!(id));
            }
            Target::Geometry => {
                let mut ids = selected_shapes;
                for id in &self.selected_images {
                    if doc.get_image(*id).is_some() && !ids.contains(id) {
                        ids.push(*id);
                    }
                }
                if ids.is_empty() {
                    return Err("Select shapes or placed images first.".into());
                }
                // One piece has nowhere to go: nesting it just moves it to the page corner,
                // which reads as "the packer did nothing". Say what is missing instead.
                if d.kind == EffectKind::Nesting && ids.len() < 2 {
                    return Err("Select at least two shapes or placed images to nest.".into());
                }
                params.insert("ids".into(), json!(ids));
            }
            Target::OnPath => {
                let (path_id, ids) = self.object_and_path(doc)?;
                params.insert("path_id".into(), json!(path_id));
                params.insert("ids".into(), json!(ids));
            }
            Target::Page => {
                if d.kind == EffectKind::PopupCard {
                    // Centre the card on the page.
                    let (w, h) = (
                        params.get("width").and_then(Value::as_f64).unwrap_or(200.0),
                        params
                            .get("height")
                            .and_then(Value::as_f64)
                            .unwrap_or(140.0),
                    );
                    let board = &doc.board;
                    params.insert("x".into(), json!((board.width_mm - w) / 2.0));
                    params.insert("y".into(), json!((board.height_mm - h) / 2.0));
                }
            }
        }
        Ok(json!({"command": d.command, "params": params}))
    }

    fn effect_engine_command(command: &Value) -> Result<Command, String> {
        serde_json::from_value(command.clone()).map_err(|e| format!("bad settings: {e}"))
    }

    /// Rebuild the preview when the command or the document changed.
    pub(crate) fn refresh_effect_preview(&mut self, kind: EffectKind) {
        let params = self.effects.params(kind).clone();
        if self.effect_preview.as_ref().is_some_and(|p| {
            p.kind == kind
                && p.params == params
                && p.selected_shapes == self.selected_shapes
                && p.selected_images == self.selected_images
                && p.selected_image == self.selected_image
                && p.source_doc == self.engine.doc
                && p.pen_draft == self.pen_draft
                && p.pen_resumed == self.pen_resumed
        }) {
            return;
        }
        let doc = self.preview_document_with_live_pen_draft();
        let command = match self.effect_command_in_doc(&doc, kind, &params) {
            Ok(command) => command,
            Err(e) => {
                self.effect_preview = Some(EffectPreview {
                    kind,
                    params,
                    selected_shapes: self.selected_shapes.clone(),
                    selected_images: self.selected_images.clone(),
                    selected_image: self.selected_image,
                    source_doc: self.engine.doc.clone(),
                    pen_draft: self.pen_draft.clone(),
                    pen_resumed: self.pen_resumed.clone(),
                    #[cfg(test)]
                    command: Value::Null,
                    #[cfg(test)]
                    doc,
                    result: Err(e),
                    note: None,
                });
                return;
            }
        };
        let mut note = None;
        let result = Self::effect_engine_command(&command).and_then(|cmd| {
            let mut scratch = Engine::new(doc.clone());
            let effect = scratch.run(cmd).map_err(|e| e.to_string())?;
            if let stencilcraft_engine::Effect::ShapesNested { algorithm, .. } = effect
                && params.get("algorithm").and_then(Value::as_str) == Some("voxel")
                && algorithm != stencilcraft_engine::NestAlgorithm::Voxel
            {
                note = Some(
                    "Voxel could not place every piece; the preview uses bounding boxes."
                        .to_string(),
                );
            }
            // Shapes that are new or changed are what the effect makes.
            Ok(scratch
                .doc
                .shapes()
                .filter(|s| doc.get_shape(s.id).is_none_or(|old| old.path != s.path))
                .map(|s| s.path.clone())
                .collect())
        });
        if note.is_none() && kind == EffectKind::Nesting && !self.selected_images.is_empty() {
            note = Some(
                "Placed images move on Apply; the blue lines preview shapes only.".to_string(),
            );
        }
        self.effect_preview = Some(EffectPreview {
            kind,
            params,
            selected_shapes: self.selected_shapes.clone(),
            selected_images: self.selected_images.clone(),
            selected_image: self.selected_image,
            source_doc: self.engine.doc.clone(),
            pen_draft: self.pen_draft.clone(),
            pen_resumed: self.pen_resumed.clone(),
            #[cfg(test)]
            command,
            #[cfg(test)]
            doc,
            result,
            note,
        });
    }

    /// Run `kind` with its panel parameters on the selection (one undo step).
    pub fn apply_effect(&mut self, kind: EffectKind) {
        if self.pen_resumed.is_some() && !self.commit_live_pen_draft() {
            return;
        }
        let params = self.effects.params(kind).clone();
        let command = self
            .effect_command(kind, &params)
            .and_then(|c| Self::effect_engine_command(&c));
        match command {
            Ok(command) => {
                let title = def(kind).map_or("effect", |d| d.title);
                match self.engine.run(command) {
                    Ok(stencilcraft_engine::Effect::ShapesAdded { ids }) => {
                        self.set_selection(ids);
                        self.status = format!("{title} applied");
                    }
                    Ok(stencilcraft_engine::Effect::ShapesNested { ids, algorithm }) => {
                        // Images and shapes share the result: pick the shapes, then the images,
                        // because a shape selection clears the image one.
                        let (shapes, images): (Vec<u64>, Vec<u64>) = ids
                            .into_iter()
                            .partition(|id| self.engine.doc.get_image(*id).is_none());
                        self.set_selection(shapes);
                        self.selected_images = images;
                        self.selected_image = self.selected_images.last().copied();
                        self.status = if algorithm != stencilcraft_engine::NestAlgorithm::Voxel
                            && params.get("algorithm").and_then(Value::as_str) == Some("voxel")
                        {
                            "Nesting applied with bounding boxes; voxel could not place every piece"
                                .to_string()
                        } else {
                            format!("{title} applied")
                        };
                    }
                    Ok(_) => self.status = format!("{title} applied"),
                    Err(e) => {
                        self.status = e.to_string();
                        return;
                    }
                }
                self.effects.last = Some((kind, params));
                self.effect_preview = None;
            }
            Err(e) => self.status = e,
        }
    }

    /// Effect › Apply Last Effect.
    pub fn apply_last_effect(&mut self) {
        match self.effects.last.clone() {
            Some((kind, params)) => {
                *self.effects.params(kind) = params;
                self.apply_effect(kind);
            }
            None => self.status = "no effect applied yet".to_string(),
        }
    }

    /// A menu item: show the Effects panel on its effect and preset.
    pub fn open_effect(&mut self, menu: EffectMenu) {
        let (kind, preset) = menu.open();
        self.effects.choose(kind, &preset);
        self.pending_panel = Some(WorkspacePanel::Effects);
    }

    /// Paint the effect preview, only while the Effects panel is on screen.
    pub fn paint_effect_preview(&mut self, painter: &craft_ui::primitives::ContentPainterCx<'_>) {
        if !std::mem::take(&mut self.effects.shown) {
            return;
        }
        if let Some(Ok(paths)) = self.effect_preview.as_ref().map(|p| &p.result) {
            let colour = stencilcraft_ui_egui::Palette::for_theme(self.theme).kerf_line;
            stencilcraft_ui_egui::paint_preview_paths(painter, &self.view, paths, colour);
        }
    }

    pub fn effects_panel(&mut self, ui: &mut egui::Ui) {
        self.effects.shown = true;
        let numbers = self.locale_numbers.clone();
        let mut kind = self.effects.kind.unwrap_or(EffectKind::Rhinestone);
        let before = kind;
        let mut apply = false;
        let error = self
            .effect_preview
            .as_ref()
            .and_then(|p| p.result.as_ref().err().cloned());
        let note = self.effect_preview.as_ref().and_then(|p| p.note.as_deref());
        let params = self.effects.params(kind);
        let mut changed: Vec<(&'static str, Value)> = Vec::new();
        let kind_entries: Vec<Entry<EffectKind>> = EFFECTS
            .iter()
            .map(|d| Entry::new(d.kind, d.title))
            .collect();
        let _ = Panel::new("Effects")
            .id_salt("stencilcraft-effects-panel")
            .footer(|ui, _| {
                // The primary action lives in the footer, not under the fields: the Operations
                // dock is short (the default window gives it about 220 points) and a long effect
                // pushed Apply one scroll below the fold, where it could not be clicked at all.
                apply = Button::new("Apply")
                    .variant(Variant::PRIMARY)
                    .size(ControlSize::Sm)
                    .enabled(error.is_none())
                    .show(ui)
                    .clicked();
            })
            .show(ui, |ui, _| {
                let _ = Select::new("Effect", Bind::bound(&mut kind), &kind_entries)
                    .id_salt("effect-kind")
                    .show(ui);
                if let Some(d) = def(before) {
                    for field in d.fields {
                        if !field_visible(params, field) {
                            continue;
                        }
                        let current = get(params, field.key).cloned().unwrap_or(Value::Null);
                        match field.kind {
                            Kind::Num { min, max, .. } | Kind::Int { min, max } => {
                                let mut value = current.as_f64().unwrap_or(min);
                                let format = match field.kind {
                                    Kind::Num { unit, .. } if !unit.is_empty() => {
                                        format!("{{n}} {unit}")
                                    }
                                    _ => "{n}".to_string(),
                                };
                                labelled(ui, field.label, |ui| {
                                    number(
                                        ui,
                                        &format!("effect-{}", field.key),
                                        field.label,
                                        &mut value,
                                        min..=max,
                                        &format,
                                        &numbers,
                                    );
                                });
                                let value = value.clamp(min, max);
                                let new = if matches!(field.kind, Kind::Int { .. }) {
                                    // Clamped to the field's range, so the cast is exact.
                                    json!(value.round() as i64)
                                } else {
                                    json!(value)
                                };
                                if current.as_f64() != new.as_f64() && value.is_finite() {
                                    changed.push((field.key, new));
                                }
                            }
                            Kind::Bool => {
                                let mut on = current.as_bool().unwrap_or(false);
                                let _ = Checkbox::new(Bind::bound(&mut on))
                                    .label(field.label)
                                    .id_salt(("effect", field.key))
                                    .show(ui);
                                if Some(on) != current.as_bool() {
                                    changed.push((field.key, json!(on)));
                                }
                            }
                            Kind::Choice(options) => {
                                let mut value = current.as_str().unwrap_or("").to_string();
                                labelled(ui, field.label, |ui| {
                                    let entries: Vec<Entry<String>> = options
                                        .iter()
                                        .map(|(v, label)| Entry::new((*v).to_string(), *label))
                                        .collect();
                                    let _ =
                                        Select::new(field.label, Bind::bound(&mut value), &entries)
                                            .id_salt(format!("effect-{}", field.key))
                                            .show(ui);
                                });
                                if Some(value.as_str()) != current.as_str() && !value.is_empty() {
                                    changed.push((field.key, json!(value)));
                                }
                            }
                        }
                    }
                }
                if let Some(error) = &error {
                    hint(ui, error);
                } else if let Some(note) = note {
                    hint(ui, note);
                } else {
                    hint(ui, "The blue lines preview the effect; Apply adds it.");
                }
            });
        for (key, value) in changed {
            set(params, key, value);
        }
        self.effects.kind = Some(kind);
        if apply {
            self.apply_effect(kind);
        }
        self.refresh_effect_preview(kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_on_path_copies_the_small_shapes_along_the_largest() {
        let mut app = StencilApp::new(None);
        for (x, y, w, h) in [(0.0, 0.0, 100.0, 60.0), (10.0, 10.0, 4.0, 4.0)] {
            app.run_command(Command::ShapeAddRect {
                x,
                y,
                width: w,
                height: h,
            });
        }
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.set_selection(ids.clone());
        let (path, objects) = app.object_and_path(&app.engine.doc).expect("two shapes");
        assert_eq!(path, ids[0], "the larger rectangle is the path");
        assert_eq!(objects, vec![ids[1]]);
        let mut params = defaults(EffectKind::ObjectOnPath);
        params.insert("count".into(), json!(8));
        app.effects.params.insert(EffectKind::ObjectOnPath, params);
        app.apply_effect(EffectKind::ObjectOnPath);
        assert!(
            app.engine.doc.shapes().count() >= 2 + 8 - 1,
            "copies along the path"
        );
        app.set_selection([ids[0]]);
        assert!(
            app.object_and_path(&app.engine.doc).is_err(),
            "one shape is not enough"
        );
    }

    #[test]
    fn every_effect_default_builds_a_valid_command() {
        for d in EFFECTS {
            let mut params = defaults(d.kind);
            assert!(!params.is_empty() || d.fields.is_empty(), "{}", d.title);
            for field in d.fields {
                assert!(
                    get(&params, field.key).is_some(),
                    "{} {}",
                    d.title,
                    field.key
                );
            }
            match d.target {
                Target::Shapes => {
                    params.insert("ids".into(), json!([1]));
                }
                Target::Shape | Target::Image => {
                    params.insert("id".into(), json!(1));
                }
                Target::Geometry => {
                    params.insert("ids".into(), json!([1]));
                }
                Target::OnPath => {
                    params.insert("ids".into(), json!([1]));
                    params.insert("path_id".into(), json!(2));
                }
                Target::Page => {}
            }
            let command = json!({"command": d.command, "params": params});
            assert!(
                StencilApp::effect_engine_command(&command).is_ok(),
                "{}: {command}",
                d.title
            );
        }
    }

    #[test]
    fn nesting_shows_the_voxel_cell_only_for_voxel() {
        let fields = def(EffectKind::Nesting).expect("nesting").fields;
        let voxel = fields
            .iter()
            .find(|f| f.key == "voxel_mm")
            .expect("voxel field");
        let mut params = defaults(EffectKind::Nesting);
        assert!(field_visible(&params, voxel));
        set(&mut params, "algorithm", json!("bounding-box"));
        assert!(!field_visible(&params, voxel));
        assert!(
            fields
                .iter()
                .filter(|f| f.key != "voxel_mm")
                .all(|f| field_visible(&params, f))
        );
    }

    #[test]
    fn nesting_needs_at_least_two_pieces() {
        let mut app = StencilApp::new(None);
        app.run_command(stencilcraft_engine::Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.set_selection(ids.clone());
        let params = defaults(EffectKind::Nesting);
        let one = app.effect_command(EffectKind::Nesting, &params);
        assert!(one.is_err(), "one piece has nothing to pack: {one:?}");
        app.run_command(stencilcraft_engine::Command::ShapeAddRect {
            x: 30.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        app.set_selection(app.engine.doc.shapes().map(|s| s.id).collect::<Vec<_>>());
        assert!(app.effect_command(EffectKind::Nesting, &params).is_ok());
    }

    #[test]
    fn dotted_keys_reach_nested_params() {
        let mut params = defaults(EffectKind::EmbossPattern);
        set(&mut params, "tool.deboss", json!(true));
        assert_eq!(get(&params, "tool.deboss"), Some(&json!(true)));
        set(&mut params, "new.deep.key", json!(1));
        assert_eq!(get(&params, "new.deep.key"), Some(&json!(1)));
    }
}

#[cfg(test)]
mod app_tests {
    use super::*;

    #[test]
    fn effects_apply_to_the_selection_and_repeat() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 60.0,
            height: 40.0,
        });
        let rect = app.engine.doc.shapes().map(|s| s.id).next().expect("rect");
        app.set_selection([rect]);
        app.open_effect(EffectMenu::WarpArc);
        assert_eq!(app.effects.kind, Some(EffectKind::Warp));
        app.refresh_effect_preview(EffectKind::Warp);
        assert!(
            app.effect_preview
                .as_ref()
                .is_some_and(|p| p.result.as_ref().is_ok_and(|v| !v.is_empty())),
            "the warp previews"
        );
        let before = app.engine.doc.get_shape(rect).map(|s| s.path.clone());
        app.apply_effect(EffectKind::Warp);
        assert_ne!(
            app.engine.doc.get_shape(rect).map(|s| s.path.clone()),
            before
        );
        assert!(app.engine.undo(), "one undo step");
        assert_eq!(
            app.engine.doc.get_shape(rect).map(|s| s.path.clone()),
            before
        );
        app.set_selection([rect]);
        app.apply_last_effect();
        assert_ne!(
            app.engine.doc.get_shape(rect).map(|s| s.path.clone()),
            before
        );
        // Rhinestones add stones; Puzzle needs exactly one shape.
        app.set_selection([rect]);
        app.open_effect(EffectMenu::Rhinestone);
        let count = app.engine.doc.shapes().count();
        app.apply_effect(EffectKind::Rhinestone);
        assert!(app.engine.doc.shapes().count() > count, "{}", app.status);
        app.set_selection([]);
        app.apply_effect(EffectKind::Puzzle);
        assert!(app.status.contains("Select one shape"));
    }
}
