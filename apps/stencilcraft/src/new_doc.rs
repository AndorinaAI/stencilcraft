//! File › New: the New Document dialog. Category tabs (Recent, Cut Mats, Vinyl, Paper &
//! Card, Print & Cut, Laser, Stamps) over a grid of preset cards drawn in code, and a Preset Details
//! column (name, width, height, units, orientation, mat, machine, kerf) with Create and Close.
//! The layout follows the suite's New Document (craft-ui `NewDocumentDialog`: same card and
//! width tokens); that dialog's details are raster settings (ppi, colour mode, depth), so this
//! one keeps the shape and swaps the fields for cutting ones. Create runs `document.new` and
//! `kerf.set` through the engine; mat and machine are app state, as on the Send tab.

use craft_behavior::IconId;
use craft_theme::{ControlSize, TypeRole};
use craft_ui::buttons::Button;
use craft_ui::choice::Segmented;
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::dialog::Dialog;
use craft_ui::display::{Divider, Shade, Text};
use craft_ui::pickers::Select;
use craft_ui::sections::{DialogRole, FooterButton};
use craft_ui::text::{NumberField, TextField};
use eframe::egui::{
    self, Align, Color32, Id, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use stencilcraft_engine::Command;
use stencilcraft_geom::{inches_to_mm, mm_to_inches};
use stencilcraft_machine::{Mat, Model};

/// The greatest board side the dialog creates, millimetres (a 10 m roll).
pub const MAX_SIDE_MM: f64 = 10_000.0;
/// Recent sizes remembered across runs.
pub const MAX_RECENT: usize = 8;
/// Saved presets kept.
pub const MAX_SAVED: usize = 40;
/// The mark starter uses the desktop cutter registration layout.
fn mark_starter_available(model: &str) -> bool {
    model == crate::machine_catalog::DESIGN_ONLY
        || crate::machine_catalog::caps(model).is_some_and(|c| {
            c.regmarks && c.stock_surface == stencilcraft_machine::StockSurface::RollerCarrier
        })
}

/// Greatest kerf the dialog sets, millimetres (the options bar's range).
const MAX_KERF_MM: f64 = 2.0;

/// The small drawing on a card, painted in code (no artwork files).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thumb {
    Blank,
    /// A cutting mat: inch grid.
    Mat,
    /// Vinyl: a peeled corner.
    Vinyl,
    /// Heat-transfer: a mirrored "R" stand-in (two arrows facing apart).
    Transfer,
    /// A folding card: dashed centre score line.
    Card,
    /// A tag: punched hole near the top.
    Tag,
    /// Print & Cut: registration marks in three corners.
    PrintCut,
    /// A stencil: a cut-out window.
    Stencil,
    /// Laser sheet: a crosshair.
    Laser,
}

/// What a new document starts with besides the page (Silhouette's project starters).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Starter {
    #[default]
    Nothing,
    /// A folding card: a score line across the middle of the longer side.
    FoldScore,
    /// A gift tag: a punched hole near the top.
    TagHole,
    /// A Print & Cut sheet: registration marks on.
    PrintMarks,
}

/// Starters offered in the details, with their labels.
pub const STARTERS: &[(Starter, &str)] = &[
    (Starter::Nothing, "Blank"),
    (Starter::FoldScore, "Fold score line"),
    (Starter::TagHole, "Tag hole"),
    (Starter::PrintMarks, "Print & Cut marks"),
];

/// A tag's hole, millimetres (a quarter inch).
const TAG_HOLE_MM: f64 = 6.35;

impl Starter {
    /// The starter a card's kind implies.
    pub fn for_thumb(thumb: Thumb) -> Self {
        match thumb {
            Thumb::Card => Starter::FoldScore,
            Thumb::Tag => Starter::TagHole,
            Thumb::PrintCut => Starter::PrintMarks,
            _ => Starter::Nothing,
        }
    }

    /// The shapes it adds to a `width` × `height` page (Print & Cut marks are a view setting,
    /// so none).
    pub fn commands(self, width: f64, height: f64) -> Vec<Command> {
        match self {
            Starter::FoldScore => {
                let mut path = stencilcraft_geom::BezPath::new();
                if width >= height {
                    path.move_to((width / 2.0, 0.0));
                    path.line_to((width / 2.0, height));
                } else {
                    path.move_to((0.0, height / 2.0));
                    path.line_to((width, height / 2.0));
                }
                vec![Command::ShapeAddPath {
                    path,
                    style: stencilcraft_doc::CutStyle::Engrave,
                }]
            }
            Starter::TagHole => {
                let d = TAG_HOLE_MM.min(width / 4.0).min(height / 4.0);
                let cy = (d + 4.0).min(height / 2.0);
                vec![Command::ShapeAddEllipse {
                    x: width / 2.0 - d / 2.0,
                    y: cy - d / 2.0,
                    width: d,
                    height: d,
                }]
            }
            Starter::Nothing | Starter::PrintMarks => Vec::new(),
        }
    }
}

/// One built-in card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub width_mm: f64,
    pub height_mm: f64,
    pub mat: Mat,
    pub thumb: Thumb,
    /// Kerf the preset sets (laser presets); `None` keeps the current kerf.
    pub kerf_mm: Option<f64>,
}

const fn inches(
    id: &'static str,
    name: &'static str,
    w: f64,
    h: f64,
    mat: Mat,
    thumb: Thumb,
) -> Preset {
    Preset {
        id,
        name,
        width_mm: inches_to_mm(w),
        height_mm: inches_to_mm(h),
        mat,
        thumb,
        kerf_mm: None,
    }
}

const fn mm(
    id: &'static str,
    name: &'static str,
    w: f64,
    h: f64,
    mat: Mat,
    thumb: Thumb,
) -> Preset {
    Preset {
        id,
        name,
        width_mm: w,
        height_mm: h,
        mat,
        thumb,
        kerf_mm: None,
    }
}

const fn laser(id: &'static str, name: &'static str, w: f64, h: f64, kerf: f64) -> Preset {
    Preset {
        kerf_mm: Some(kerf),
        ..mm(id, name, w, h, Mat::None, Thumb::Laser)
    }
}

/// A category tab and its cards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Category {
    pub id: &'static str,
    pub title: &'static str,
    pub presets: &'static [Preset],
}

/// Built-in tabs after Recent. Mat sizes are the machine crate's `Mat` extents; the project
/// kinds follow the starters in docs/observations/silhouette-studio.md (our own names and sizes).
/// Stamp blank sizes come from Silhouette's public blank-size table:
/// https://silhouetteamerica.freshdesk.com/support/solutions/articles/35000209824-about-the-silhouette-mint-
pub const CATEGORIES: &[Category] = &[
    Category {
        id: "mats",
        title: "Cut Mats",
        presets: &[
            inches(
                "mat-12x12",
                "12 × 12 in Mat",
                12.0,
                12.0,
                Mat::Cameo12x12,
                Thumb::Mat,
            ),
            inches(
                "mat-12x24",
                "12 × 24 in Mat",
                12.0,
                24.0,
                Mat::Cameo12x24,
                Thumb::Mat,
            ),
            inches(
                "mat-15x15",
                "15 × 15 in Plus Mat",
                15.0,
                15.0,
                Mat::CameoPlus15x15,
                Thumb::Mat,
            ),
            inches(
                "mat-24x24",
                "24 × 24 in Pro Mat",
                24.0,
                24.0,
                Mat::CameoPro24x24,
                Thumb::Mat,
            ),
            inches(
                "mat-8x12",
                "8 × 12 in Portrait Mat",
                8.0,
                12.0,
                Mat::Portrait8x12,
                Thumb::Mat,
            ),
            inches(
                "mat-8.5x12",
                "8.5 × 12 in Portrait Mat",
                8.5,
                12.0,
                Mat::Portrait8_5x12,
                Thumb::Mat,
            ),
        ],
    },
    Category {
        id: "vinyl",
        title: "Vinyl",
        presets: &[
            inches(
                "vinyl-sticker",
                "Vinyl Sticker",
                4.0,
                4.0,
                Mat::Cameo12x12,
                Thumb::Vinyl,
            ),
            inches(
                "vinyl-decal",
                "Wall Decal",
                12.0,
                12.0,
                Mat::Cameo12x12,
                Thumb::Vinyl,
            ),
            inches(
                "vinyl-roll",
                "Vinyl Roll Banner",
                12.0,
                48.0,
                Mat::None,
                Thumb::Vinyl,
            ),
            inches(
                "htv-shirt",
                "Heat Transfer T-Shirt",
                10.0,
                12.0,
                Mat::Cameo12x12,
                Thumb::Transfer,
            ),
            inches(
                "vinyl-stencil",
                "Stencil",
                8.5,
                11.0,
                Mat::Cameo12x12,
                Thumb::Stencil,
            ),
        ],
    },
    Category {
        id: "paper",
        title: "Paper & Card",
        presets: &[
            inches(
                "card-folded",
                "Folded Card",
                10.0,
                7.0,
                Mat::Cameo12x12,
                Thumb::Card,
            ),
            inches(
                "gift-tag",
                "Gift Tag",
                2.5,
                4.0,
                Mat::Cameo12x12,
                Thumb::Tag,
            ),
            inches("letter", "Letter", 8.5, 11.0, Mat::Cameo12x12, Thumb::Blank),
            mm("a4", "A4", 210.0, 297.0, Mat::Cameo12x12, Thumb::Blank),
            mm("a5", "A5", 148.0, 210.0, Mat::Portrait8_5x12, Thumb::Blank),
            inches(
                "cardstock-12",
                "Cardstock 12 × 12",
                12.0,
                12.0,
                Mat::Cameo12x12,
                Thumb::Blank,
            ),
        ],
    },
    Category {
        id: "print-cut",
        title: "Print & Cut",
        presets: &[
            inches(
                "pc-letter",
                "Sticker Sheet, Letter",
                8.5,
                11.0,
                Mat::Cameo12x12,
                Thumb::PrintCut,
            ),
            mm(
                "pc-a4",
                "Sticker Sheet, A4",
                210.0,
                297.0,
                Mat::Cameo12x12,
                Thumb::PrintCut,
            ),
            inches(
                "pc-labels",
                "Labels, Letter",
                8.5,
                11.0,
                Mat::Portrait8_5x12,
                Thumb::PrintCut,
            ),
        ],
    },
    Category {
        id: "laser",
        title: "Laser",
        presets: &[
            laser("laser-300x300", "Plywood 300 × 300", 300.0, 300.0, 0.15),
            laser("laser-400x300", "Acrylic 400 × 300", 400.0, 300.0, 0.10),
            laser("laser-600x400", "Bed 600 × 400", 600.0, 400.0, 0.15),
            laser("laser-a4", "Engraved Plaque A4", 297.0, 210.0, 0.10),
        ],
    },
    Category {
        id: "stamps",
        title: "Stamps",
        presets: &[
            mm(
                "stamp-15x15",
                "15 × 15 mm",
                15.0,
                15.0,
                Mat::None,
                Thumb::Blank,
            ),
            mm(
                "stamp-30x15",
                "30 × 15 mm",
                30.0,
                15.0,
                Mat::None,
                Thumb::Blank,
            ),
            mm(
                "stamp-60x15",
                "60 × 15 mm",
                60.0,
                15.0,
                Mat::None,
                Thumb::Blank,
            ),
            mm(
                "stamp-30x30",
                "30 × 30 mm",
                30.0,
                30.0,
                Mat::None,
                Thumb::Blank,
            ),
            mm(
                "stamp-60x30",
                "60 × 30 mm",
                60.0,
                30.0,
                Mat::None,
                Thumb::Blank,
            ),
            mm(
                "stamp-45x45",
                "45 × 45 mm",
                45.0,
                45.0,
                Mat::None,
                Thumb::Blank,
            ),
            mm(
                "stamp-90x45",
                "90 × 45 mm",
                90.0,
                45.0,
                Mat::None,
                Thumb::Blank,
            ),
        ],
    },
];

/// Portable stock sizes, independent of a carrier mat or a machine's travel.
const STOCK: &[Preset] = &[
    mm(
        "stock-a4",
        "A4 sheet",
        210.0,
        297.0,
        Mat::None,
        Thumb::Blank,
    ),
    mm(
        "stock-a3",
        "A3 sheet",
        297.0,
        420.0,
        Mat::None,
        Thumb::Blank,
    ),
    mm(
        "stock-square",
        "Square sheet",
        300.0,
        300.0,
        Mat::None,
        Thumb::Blank,
    ),
];

/// Recent's fallback cards when nothing has been created yet.
const RECENT_DEFAULTS: &[Preset] = &[
    inches(
        "mat-12x12",
        "12 × 12 in Mat",
        12.0,
        12.0,
        Mat::Cameo12x12,
        Thumb::Mat,
    ),
    inches("letter", "Letter", 8.5, 11.0, Mat::Cameo12x12, Thumb::Blank),
    mm(
        "default",
        "Default 100 × 150 mm",
        100.0,
        150.0,
        Mat::CameoPro24x24,
        Thumb::Blank,
    ),
];

/// A size the user created, remembered in the settings file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecentDoc {
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
    pub mat: Mat,
    #[serde(default)]
    pub starter: Starter,
    #[serde(default)]
    pub kerf_mm: Option<f64>,
    #[serde(default)]
    pub preparation_surface: String,
}

/// The unit Width and Height show; the document is always millimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Units {
    #[default]
    Millimetres,
    Inches,
}

impl Units {
    fn display_value(self, value: f64) -> f64 {
        match self {
            Units::Millimetres => value,
            Units::Inches => mm_to_inches(value),
        }
    }
    fn document_value(self, value: f64) -> f64 {
        match self {
            Units::Millimetres => value,
            Units::Inches => inches_to_mm(value),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Units::Millimetres => "Millimetres",
            Units::Inches => "Inches",
        }
    }
    fn suffix(self) -> &'static str {
        match self {
            Units::Millimetres => "{n} mm",
            Units::Inches => "{n} in",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Orientation {
    Portrait,
    Landscape,
}

/// What a card sets.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub title: String,
    pub preparation_mat: Option<String>,
    pub width_mm: f64,
    pub height_mm: f64,
    pub mat: Mat,
    pub thumb: Thumb,
    pub kerf_mm: Option<f64>,
    pub starter: Starter,
}

impl From<&Preset> for Card {
    fn from(p: &Preset) -> Self {
        Card {
            preparation_mat: None,
            title: crate::i18n::t(p.name),
            width_mm: p.width_mm,
            height_mm: p.height_mm,
            mat: p.mat,
            thumb: p.thumb,
            kerf_mm: p.kerf_mm,
            starter: Starter::for_thumb(p.thumb),
        }
    }
}

impl From<&RecentDoc> for Card {
    fn from(r: &RecentDoc) -> Self {
        Card {
            preparation_mat: (!r.preparation_surface.is_empty())
                .then(|| r.preparation_surface.clone()),
            title: r.name.clone(),
            width_mm: r.width_mm,
            height_mm: r.height_mm,
            mat: r.mat,
            thumb: match r.starter {
                Starter::FoldScore => Thumb::Card,
                Starter::TagHole => Thumb::Tag,
                Starter::PrintMarks => Thumb::PrintCut,
                Starter::Nothing if r.mat == Mat::None => Thumb::Blank,
                Starter::Nothing => Thumb::Mat,
            },
            kerf_mm: r.kerf_mm,
            starter: r.starter,
        }
    }
}

/// The details column: everything Create makes the document from.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
    pub units: Units,
    pub mat: Mat,
    pub model: &'static str,
    pub preparation_surface: String,
    pub kerf_mm: f64,
    pub starter: Starter,
}

impl Default for Choice {
    fn default() -> Self {
        Choice {
            name: "Untitled-1".to_string(),
            width_mm: 100.0,
            height_mm: 150.0,
            units: Units::Millimetres,
            mat: Mat::CameoPro24x24,
            model: Model::Cameo4Pro.id(),
            preparation_surface: String::new(),
            kerf_mm: 0.0,
            starter: Starter::Nothing,
        }
    }
}

impl Choice {
    pub fn orientation(&self) -> Orientation {
        if self.width_mm > self.height_mm {
            Orientation::Landscape
        } else {
            Orientation::Portrait
        }
    }

    /// Turns the page: swaps width and height when it stands the other way. A square stays.
    pub fn set_orientation(&mut self, orientation: Orientation) {
        if self.width_mm != self.height_mm && self.orientation() != orientation {
            std::mem::swap(&mut self.width_mm, &mut self.height_mm);
        }
    }

    fn side_ok(side: f64) -> bool {
        side.is_finite() && side > 0.0 && side <= MAX_SIDE_MM
    }

    /// Whether Create can run: finite positive sides within the cap, a sane kerf, a name.
    pub fn is_valid(&self) -> bool {
        Self::side_ok(self.width_mm)
            && Self::side_ok(self.height_mm)
            && self.kerf_mm.is_finite()
            && (0.0..=MAX_KERF_MM).contains(&self.kerf_mm)
            && !self.name.trim().is_empty()
    }

    /// The engine commands Create runs, in order.
    pub fn commands(&self) -> Vec<Command> {
        let mut commands = vec![
            Command::DocumentNew {
                width_mm: self.width_mm,
                height_mm: self.height_mm,
            },
            Command::KerfSet {
                width_mm: self.kerf_mm,
            },
        ];
        commands.extend(self.starter.commands(self.width_mm, self.height_mm));
        commands
    }

    pub fn recent(&self) -> RecentDoc {
        RecentDoc {
            name: self.name.trim().to_string(),
            width_mm: self.width_mm,
            height_mm: self.height_mm,
            mat: self.mat,
            starter: self.starter,
            kerf_mm: Some(self.kerf_mm),
            preparation_surface: self.preparation_surface.clone(),
        }
    }
}

/// Puts `doc` first in `recent`, dropping an entry of the same size, mat and preparation surface,
/// keeping `max`.
pub fn push_recent(recent: &mut Vec<RecentDoc>, doc: RecentDoc, max: usize) {
    recent.retain(|r| {
        (
            r.width_mm,
            r.height_mm,
            r.mat,
            r.preparation_surface.as_str(),
        ) != (
            doc.width_mm,
            doc.height_mm,
            doc.mat,
            doc.preparation_surface.as_str(),
        )
    });
    recent.insert(0, doc);
    recent.truncate(max);
}

/// The New Document layout. The pin's theme has no New Document tokens, so these are the values
/// of the old `component.new_document` tokens (craft-libs 8504e84, `theme/src/values.rs`).
struct NewDocMetrics {
    card: [f32; 2],
    card_columns: usize,
    card_rows: usize,
    page_icon: f32,
    page_box: f32,
    card_icon_center: f32,
    card_title_center: f32,
    card_line_center: f32,
    scroll_room: f32,
    details_width: f32,
}

const ND: NewDocMetrics = NewDocMetrics {
    card: [164.0, 112.0],
    card_columns: 3,
    card_rows: 3,
    page_icon: 30.0,
    page_box: 40.0,
    card_icon_center: 34.0,
    card_title_center: 70.0,
    card_line_center: 97.0,
    scroll_room: 16.0,
    // Roughly one third of the two-column layout, like the shared New Document dialog.
    details_width: 280.0,
};

/// The old `Gap::Row`, `Gap::Section`, `Pad::Control` and `Corner::Control` measures.
const GAP_ROW: f32 = 8.0;
const GAP_SECTION: f32 = 16.0;
const PAD_CONTROL: f32 = 6.0;
const RADIUS_CONTROL: f32 = 4.0;

/// A text format of the old `Text::format(role, content)`: `role` picks the egui text style.
fn text_format(ui: &Ui, role: TypeRole, color: Color32) -> egui::TextFormat {
    let style = match role {
        TypeRole::Caption => egui::TextStyle::Small,
        _ => egui::TextStyle::Body,
    };
    egui::TextFormat::simple(style.resolve(ui.style()), color)
}

/// The accent ink (the old `Content::Accent`): the theme's selection stroke as installed into egui.
fn accent(ui: &Ui) -> Color32 {
    ui.visuals().selection.stroke.color
}

/// The dialog's state between frames.
#[derive(Debug, Default)]
pub struct NewDocState {
    pub open: bool,
    /// 0 is Recent; `i` is `CATEGORIES[i - 1]`.
    pub tab: usize,
    pub selected: Option<usize>,
    pub choice: Choice,
    /// A double-click on a card asked for Create.
    create_now: bool,
    /// The person's saved presets (from the preferences), listed first under Recent.
    pub saved: Vec<RecentDoc>,
    /// Save as Preset was pressed: the app stores the details as a saved preset.
    pub save_requested: bool,
    /// A saved preset's Delete was pressed: the app removes the preset with this name.
    pub delete_saved: Option<String>,
}

impl NewDocState {
    /// Opens on `tab` with the current kerf, machine and mat.
    pub fn open(&mut self, tab: usize, kerf_mm: f64, mat: Mat, model: &'static str) {
        self.open = true;
        self.tab = tab.min(CATEGORIES.len());
        self.selected = None;
        self.choice.kerf_mm = if kerf_mm.is_finite() {
            kerf_mm.clamp(0.0, MAX_KERF_MM)
        } else {
            0.0
        };
        self.choice.mat = crate::machine_catalog::compatible_mat(model, mat);
        self.choice.model = model;
    }

    /// The open tab's cards. Recent lists remembered sizes (the valid ones), then the defaults.
    pub fn cards(&self, recent: &[RecentDoc]) -> Vec<Card> {
        if let Some(category) = self.tab.checked_sub(1).and_then(|i| CATEGORIES.get(i)) {
            if category.id == "mats" {
                let mats = crate::machine_catalog::preparation_mats(self.choice.model);
                if !mats.is_empty() {
                    return mats
                        .iter()
                        .map(|m| Card {
                            title: size_line(
                                m.nominal_width_mm,
                                m.nominal_length_mm,
                                Units::Inches,
                            ),
                            width_mm: m.width_mm,
                            height_mm: m.length_mm,
                            mat: Mat::None,
                            preparation_mat: Some(m.name.clone()),
                            thumb: Thumb::Blank,
                            kerf_mm: None,
                            starter: Starter::Nothing,
                        })
                        .collect();
                }
                if !crate::machine_catalog::has_mats(self.choice.model) {
                    return STOCK.iter().map(Card::from).collect();
                }
                return category
                    .presets
                    .iter()
                    .filter(|preset| {
                        crate::mat_supported(
                            crate::machine_catalog::caps(self.choice.model),
                            preset.mat,
                        )
                    })
                    .map(Card::from)
                    .collect();
            }
            return category.presets.iter().map(Card::from).collect();
        }
        let ok = |r: &&RecentDoc| Choice::side_ok(r.width_mm) && Choice::side_ok(r.height_mm);
        let mut cards: Vec<Card> = self.saved.iter().filter(ok).map(Card::from).collect();
        cards.extend(recent.iter().filter(ok).map(|r| Card {
            // Recent sizes keep the current kerf.
            kerf_mm: None,
            ..Card::from(r)
        }));
        let defaults = if crate::machine_catalog::has_mats(self.choice.model) {
            RECENT_DEFAULTS
        } else {
            STOCK
        };
        cards.extend(
            defaults
                .iter()
                .filter(|p| {
                    !matches!(p.thumb, Thumb::Mat)
                        || crate::mat_supported(
                            crate::machine_catalog::caps(self.choice.model),
                            p.mat,
                        )
                })
                .map(Card::from),
        );
        cards
    }

    /// A card was clicked: the details take its size, mat and kerf; the name stays.
    pub fn pick(&mut self, index: usize, card: &Card) {
        self.selected = Some(index);
        self.choice.width_mm = card.width_mm;
        self.choice.height_mm = card.height_mm;
        self.choice.mat = crate::machine_catalog::compatible_mat(self.choice.model, card.mat);
        if let Some(mat) = card.preparation_mat.as_deref()
            && let Some(resolved) =
                crate::machine_catalog::compatible_prep_surface(self.choice.model, mat)
        {
            self.choice.preparation_surface = resolved.to_string();
        } else {
            self.choice.preparation_surface.clear();
        }
        self.choice.starter = card.starter;
        if let Some(kerf) = card.kerf_mm.filter(|k| k.is_finite()) {
            self.choice.kerf_mm = kerf.clamp(0.0, MAX_KERF_MM);
        }
    }

    /// One frame. Returns the choice when the user pressed Create (or double-clicked a card)
    /// with valid details.
    /// Shown from `parent`: the dialog is a container of the framework's overlay host. OK
    /// (Create) is the first footer button, as the old footer's OK.
    pub fn show(&mut self, parent: &mut Ui, recent: &[RecentDoc]) -> Option<Choice> {
        if !self.open {
            return None;
        }
        let valid = self.choice.is_valid();
        let mut open = true;
        let shown = Dialog::new("New Document")
            .id_salt("new-document")
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Create", DialogRole::Accept).enabled(valid),
                FooterButton::new("Close", DialogRole::Cancel),
            ])
            .show(parent, |ui, _| self.body(ui, recent));
        let create = shown.output.picked == Some(0)
            || (std::mem::take(&mut self.create_now) && self.choice.is_valid());
        if !open || shown.output.closed.is_some() || create {
            self.open = false;
        }
        (create && self.choice.is_valid()).then(|| self.choice.clone())
    }

    fn body(&mut self, ui: &mut Ui, recent: &[RecentDoc]) {
        let previous = self.choice.model;
        caption(ui, "Machine");
        let model_entries = crate::machine_catalog::entries();
        let _ = Select::new(
            "Machine",
            Bind::bound(&mut self.choice.model),
            &model_entries,
        )
        .id_salt("new-document-machine")
        .show(ui);
        if previous != self.choice.model {
            self.choice.mat =
                crate::machine_catalog::compatible_mat(self.choice.model, self.choice.mat);
            self.choice.preparation_surface.clear();
            self.selected = None;
        }
        let nd = &ND;
        let row = GAP_ROW;
        let grid_width = nd.card_columns as f32 * nd.card[0]
            + nd.card_columns.saturating_sub(1) as f32 * row
            + nd.scroll_room;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(grid_width);
                self.tab_strip(ui);
                ui.add_space(row);
                let _ = Divider::horizontal().show(ui);
                ui.add_space(row);
                self.card_grid(ui, recent);
            });
            ui.add_space(GAP_SECTION);
            ui.vertical(|ui| {
                // The dialog measures its body before choosing its final size. Consuming the
                // entire available width here makes it grow to the viewport instead of its content.
                ui.set_width(nd.details_width);
                self.details(ui);
            });
        });
    }

    /// The category tabs. The old `Interactive` roving stop is gone at the pin, so each tab is
    /// a plain focusable egui response (Tab moves between them; no arrow-key roving).
    fn tab_strip(&mut self, ui: &mut Ui) {
        let hidden_tab = CATEGORIES
            .iter()
            .position(|c| c.id == "print-cut")
            .map(|i| i + 1)
            .filter(|_| !mark_starter_available(self.choice.model));
        if hidden_tab == Some(self.tab) {
            self.tab = 0;
            self.selected = None;
        }
        let titles: Vec<&str> = std::iter::once("Recent")
            .chain(CATEGORIES.iter().map(|c| {
                if c.id == "mats"
                    && !crate::machine_catalog::has_mats(self.choice.model)
                    && crate::machine_catalog::preparation_mats(self.choice.model).is_empty()
                {
                    "Stock sizes"
                } else {
                    c.title
                }
            }))
            .collect();
        let ids: Vec<Id> = (0..titles.len())
            .map(|i| ui.scope_id().with(("new-document-tab", i)))
            .collect();
        let pad = PAD_CONTROL;
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = GAP_SECTION;
            for (i, (title, id)) in titles.iter().zip(&ids).enumerate() {
                if hidden_tab == Some(i) {
                    continue;
                }
                let on = i == self.tab;
                let color = if on {
                    ui.visuals().text_color()
                } else {
                    ui.visuals().weak_text_color()
                };
                let format = text_format(ui, TypeRole::Label, color);
                let title = crate::i18n::t(title);
                let galley = ui
                    .painter()
                    .layout_job(egui::text::LayoutJob::single_section(
                        title.clone(),
                        format.clone(),
                    ));
                let (_, rect) =
                    ui.allocate_space(vec2(galley.size().x, galley.size().y + 2.0 * pad));
                if ui.is_sizing_pass() || craft_ui::runtime::measure::active(ui.ctx()) {
                    continue;
                }
                let response = ui.interact(rect, *id, Sense::click());
                response
                    .widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, &title));
                if ui.is_rect_visible(rect) {
                    ui.painter()
                        .galley(pos2(rect.left(), rect.top() + pad), galley, format.color);
                    if on {
                        let y = rect.bottom();
                        ui.painter().line_segment(
                            [pos2(rect.left(), y), pos2(rect.right(), y)],
                            Stroke::new(2.0, accent(ui)),
                        );
                    }
                }
                if response.clicked() || response.gained_focus() {
                    picked = Some(i);
                }
            }
        });
        if let Some(i) = picked.filter(|i| *i != self.tab) {
            self.tab = i;
            self.selected = None;
        }
    }

    fn card_grid(&mut self, ui: &mut Ui, recent: &[RecentDoc]) {
        let cards = self.cards(recent);
        let count = cards.len().to_string();
        let heading = crate::i18n::fill(
            if self.tab == 0 {
                "Recent ({count})"
            } else {
                "Blank Document Presets ({count})"
            },
            &[("count", &count)],
        );
        let _ = Text::new(heading)
            .role(TypeRole::Label)
            .shade(Shade::Muted)
            .show(ui);
        let gap = GAP_ROW;
        ui.add_space(gap);
        let nd = &ND;
        let card_size = Vec2::from(nd.card);
        let columns = nd.card_columns.max(1);
        let rows = cards.len().div_ceil(columns);
        let width = columns as f32 * card_size.x + (columns - 1) as f32 * gap;
        let height = rows as f32 * card_size.y + rows.saturating_sub(1) as f32 * gap;
        let max_height =
            nd.card_rows as f32 * card_size.y + nd.card_rows.saturating_sub(1) as f32 * gap;
        // Match the visible scroll area's measure without registering its persistent id
        // or card interactions in the framework's invisible measurement sweep.
        if ui.is_sizing_pass() || craft_ui::runtime::measure::active(ui.ctx()) {
            ui.allocate_space(vec2(width + nd.scroll_room, height.min(max_height)));
            return;
        }
        let inset = PAD_CONTROL;
        let title_format = text_format(ui, TypeRole::Body, ui.visuals().text_color());
        let faint = ui.visuals().weak_text_color().gamma_multiply(0.8);
        let line_format = text_format(ui, TypeRole::Caption, faint);
        let outline = ui.visuals().weak_text_color();
        let accent = accent(ui);
        let surface = ui.visuals().faint_bg_color;
        let hovered_surface = ui.visuals().widgets.hovered.weak_bg_fill;
        let ids: Vec<Id> = (0..cards.len())
            .map(|i| ui.scope_id().with(("new-document-card", self.tab, i)))
            .collect();
        let mut clicked = None;
        let mut double = false;
        let units = self.choice.units;
        ScrollArea::vertical()
            .id_salt(("new-document-cards", self.tab))
            .max_height(max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let (_, area) = ui.allocate_space(vec2(width, height));
                for (i, (card, id)) in cards.iter().zip(&ids).enumerate() {
                    let (r, c) = (i / columns, i % columns);
                    let rect = Rect::from_min_size(
                        area.min
                            + vec2(
                                c as f32 * (card_size.x + gap),
                                r as f32 * (card_size.y + gap),
                            ),
                        card_size,
                    );
                    let on = self.selected == Some(i);
                    let line = size_line(card.width_mm, card.height_mm, units);
                    let response = ui.interact(rect, *id, Sense::click());
                    let title = card.title.clone();
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Button, true, on, &title)
                    });
                    if response.gained_focus() {
                        ui.scroll_to_rect(rect, None);
                    }
                    if ui.is_rect_visible(rect) {
                        // The old raised surface, painted by the app.
                        let fill = if response.hovered() {
                            hovered_surface
                        } else {
                            surface
                        };
                        ui.painter().rect_filled(rect, RADIUS_CONTROL, fill);
                        if on {
                            ui.painter().rect_stroke(
                                rect,
                                RADIUS_CONTROL,
                                Stroke::new(1.5, accent),
                                StrokeKind::Inside,
                            );
                        }
                        let center = pos2(rect.center().x, rect.top() + nd.card_icon_center);
                        paint_thumb(
                            ui.painter(),
                            Rect::from_center_size(center, Vec2::splat(nd.page_box)),
                            card,
                            nd.page_icon,
                            outline,
                            accent,
                        );
                        for (text, format, max_rows, y) in [
                            (card.title.clone(), &title_format, 2, nd.card_title_center),
                            (line.clone(), &line_format, 1, nd.card_line_center),
                        ] {
                            let mut job =
                                egui::text::LayoutJob::single_section(text, format.clone());
                            job.wrap.max_width = card_size.x - 2.0 * inset;
                            job.wrap.max_rows = max_rows;
                            job.halign = Align::Center;
                            let galley = ui.painter().layout_job(job);
                            let top = rect.top() + y - galley.size().y / 2.0;
                            ui.painter()
                                .galley(pos2(rect.center().x, top), galley, format.color);
                        }
                    }
                    let response = response.on_hover_text(format!("{} · {line}", card.title));
                    if response.clicked() || response.gained_focus() {
                        clicked = Some(i);
                    }
                    double |= response.double_clicked();
                }
            });
        if let Some(i) = clicked
            && let Some(card) = cards.get(i)
        {
            if self.selected != Some(i) {
                self.pick(i, card);
            }
            self.create_now |= double;
        }
    }

    fn details(&mut self, ui: &mut Ui) {
        let saved_names: Vec<String> = self.saved.iter().map(|s| s.name.clone()).collect();
        let (mut save, mut delete) = (false, None);
        let choice = &mut self.choice;
        let before = (choice.width_mm, choice.height_mm, choice.mat);
        let before_prep =
            crate::machine_catalog::prep_choice(choice.model, &choice.preparation_surface);
        let _ = Text::new("Preset Details")
            .role(TypeRole::Label)
            .shade(Shade::Muted)
            .show(ui);
        ui.add_space(GAP_ROW);
        // The field writes the name as it is typed, as the old field's every event did.
        let _ = TextField::new("Name", Bind::bound(&mut choice.name))
            .id_salt("new-document-name")
            .limit(255)
            .show(ui);

        let range = 0.01..=choice.units.display_value(MAX_SIDE_MM);
        let side_unit = crate::panels::unit_text(choice.units.suffix());
        let units = choice.units;
        for (label, side) in [
            ("Width", &mut choice.width_mm),
            ("Height", &mut choice.height_mm),
        ] {
            caption(ui, label);
            let edit = NumberField::new(label, Bind::given(Some(units.display_value(*side))))
                .id_salt(("new-document-side", label))
                .range(range.clone())
                .unit(side_unit.clone())
                .show(ui);
            if let Some(Some(value)) = edit.events.value().copied()
                && value.is_finite()
            {
                *side = units.document_value(value);
            }
        }

        caption(ui, "Units");
        let unit_entries = [
            Entry::new(Units::Millimetres, Units::Millimetres.label()),
            Entry::new(Units::Inches, Units::Inches.label()),
        ];
        let _ = Select::new("Units", Bind::bound(&mut choice.units), &unit_entries)
            .id_salt("new-document-units")
            .show(ui);

        caption(ui, "Orientation");
        let mut orientation = choice.orientation();
        let was_orientation = orientation;
        let orientation_entries = [
            Entry::new(Orientation::Portrait, "Portrait").icon(IconId::new("orientation_portrait")),
            Entry::new(Orientation::Landscape, "Landscape")
                .icon(IconId::new("orientation_landscape")),
        ];
        let _ = Segmented::new(
            "Orientation",
            Bind::bound(&mut orientation),
            &orientation_entries,
        )
        .id_salt("new-document-orientation")
        .show(ui);
        let turned = orientation != was_orientation;
        if turned {
            choice.set_orientation(orientation);
        }

        choice.mat = crate::machine_catalog::compatible_mat(choice.model, choice.mat);
        if crate::machine_catalog::has_mats(choice.model) {
            caption(ui, "Cutting Mat");
            let mat_entries = crate::machine_catalog::mat_entries(choice.model);
            let _ = Select::new("Cutting Mat", Bind::bound(&mut choice.mat), &mat_entries)
                .id_salt("new-document-mat")
                .show(ui);
        }

        if let Some((w, h)) = crate::machine_catalog::prep_controls(
            ui,
            choice.model,
            &mut choice.preparation_surface,
            (choice.width_mm, choice.height_mm),
        ) {
            choice.width_mm = w;
            choice.height_mm = h;
        }
        caption(ui, "Starts with");
        let print_marks = mark_starter_available(choice.model);
        if !print_marks && choice.starter == Starter::PrintMarks {
            choice.starter = Starter::Nothing;
        }
        let starter_entries: Vec<_> = STARTERS
            .iter()
            .filter(|(starter, _)| *starter != Starter::PrintMarks || print_marks)
            .map(|(starter, label)| Entry::new(*starter, *label))
            .collect();
        let _ = Select::new(
            "Starts with",
            Bind::bound(&mut choice.starter),
            &starter_entries,
        )
        .id_salt("new-document-starter")
        .show(ui);

        caption(ui, "Kerf");
        let (shown, range, unit, per) =
            crate::panels::in_display(choice.kerf_mm, 0.0..=MAX_KERF_MM, "{n} mm");
        let edit = NumberField::new("Kerf", Bind::given(Some(shown)))
            .id_salt("new-document-kerf")
            .range(range)
            .max_decimals(4)
            .unit(crate::panels::unit_text(unit))
            .show(ui);
        if let Some(Some(value)) = edit.events.value().copied()
            && value.is_finite()
        {
            choice.kerf_mm = (value / per).clamp(0.0, MAX_KERF_MM);
        }

        ui.add_space(GAP_ROW);
        ui.horizontal(|ui| {
            if Button::new("Save as Preset")
                .size(ControlSize::Sm)
                .id_salt("new-doc-save-preset")
                .enabled(choice.is_valid())
                .show(ui)
                .clicked()
            {
                save = true;
            }
            let name = choice.name.trim();
            if saved_names.iter().any(|s| s == name)
                && Button::new("Delete Preset")
                    .size(ControlSize::Sm)
                    .id_salt("new-doc-delete-preset")
                    .show(ui)
                    .clicked()
            {
                delete = Some(name.to_string());
            }
        });
        if !choice.is_valid() {
            ui.add_space(GAP_ROW);
            let _ = Text::new("Enter a name, sides up to 10 m and a kerf of 0–2 mm.")
                .role(TypeRole::Caption)
                .shade(Shade::Muted)
                .show(ui);
        }
        // Editing a size, mat or preparation surface by hand leaves the card it came from.
        let prep_changed =
            crate::machine_catalog::prep_choice(choice.model, &choice.preparation_surface)
                != before_prep;
        if self.selected.is_some()
            && (prep_changed
                || ((choice.width_mm, choice.height_mm, choice.mat) != before && !turned))
        {
            self.selected = None;
        }
        self.save_requested |= save;
        if delete.is_some() {
            self.delete_saved = delete;
        }
    }
}

fn caption(ui: &mut Ui, text: &str) {
    let _ = Text::new(text.to_owned())
        .role(TypeRole::Caption)
        .shade(Shade::Muted)
        .show(ui);
}

/// "300 × 300 mm" or "12 × 12 in".
pub fn size_line(width_mm: f64, height_mm: f64, units: Units) -> String {
    let fmt = |v: f64| {
        let v = units.display_value(v);
        if (v - v.round()).abs() < 0.005 {
            format!("{v:.0}")
        } else {
            format!("{v:.2}").trim_end_matches('0').to_string()
        }
    };
    let unit = match units {
        Units::Millimetres => "mm",
        Units::Inches => "in",
    };
    format!("{} × {} {unit}", fmt(width_mm), fmt(height_mm))
}

/// The page outline at the card's aspect (longer side `longer` points) plus the kind's mark.
fn paint_thumb(
    painter: &egui::Painter,
    rect: Rect,
    card: &Card,
    longer: f32,
    color: Color32,
    accent: Color32,
) {
    let (w, h) = (card.width_mm as f32, card.height_mm as f32);
    let scale = longer / w.max(h).max(f32::EPSILON);
    let size = vec2((w * scale).max(4.0), (h * scale).max(4.0));
    let page = Rect::from_center_size(rect.center(), size);
    let thin = Stroke::new(1.0, color);
    painter.rect_stroke(page, 1.0, Stroke::new(1.2, color), StrokeKind::Inside);
    let lerp = |fx: f32, fy: f32| {
        pos2(
            page.left() + page.width() * fx,
            page.top() + page.height() * fy,
        )
    };
    match card.thumb {
        Thumb::Blank => {}
        Thumb::Mat => {
            for f in [0.25, 0.5, 0.75] {
                painter.line_segment([lerp(f, 0.0), lerp(f, 1.0)], Stroke::new(0.5, color));
                painter.line_segment([lerp(0.0, f), lerp(1.0, f)], Stroke::new(0.5, color));
            }
        }
        Thumb::Vinyl => {
            painter.line_segment([lerp(0.6, 1.0), lerp(1.0, 0.6)], Stroke::new(1.2, accent));
            painter.line_segment([lerp(0.6, 1.0), lerp(0.75, 0.75)], thin);
            painter.line_segment([lerp(1.0, 0.6), lerp(0.75, 0.75)], thin);
        }
        Thumb::Transfer => {
            painter.arrow(
                lerp(0.45, 0.5),
                vec2(-page.width() * 0.3, 0.0),
                Stroke::new(1.2, accent),
            );
            painter.arrow(
                lerp(0.55, 0.5),
                vec2(page.width() * 0.3, 0.0),
                Stroke::new(1.2, accent),
            );
        }
        Thumb::Card => {
            let (top, bottom) = (lerp(0.5, 0.0), lerp(0.5, 1.0));
            painter.extend(egui::Shape::dashed_line(
                &[top, bottom],
                Stroke::new(1.0, accent),
                3.0,
                2.0,
            ));
        }
        Thumb::Tag => {
            painter.circle_stroke(
                lerp(0.5, 0.15),
                page.width().min(page.height()) * 0.1,
                Stroke::new(1.2, accent),
            );
        }
        Thumb::PrintCut => {
            let s = page.width().min(page.height()) * 0.15;
            let mark = lerp(0.1, 0.1);
            painter.rect_filled(Rect::from_min_size(mark, Vec2::splat(s)), 0.0, accent);
            for (fx, fy, dx, dy) in [(0.9, 0.1, -1.0, 1.0), (0.1, 0.9, 1.0, -1.0)] {
                let corner = lerp(fx, fy);
                painter.line_segment(
                    [corner, corner + vec2(dx * s, 0.0)],
                    Stroke::new(1.2, accent),
                );
                painter.line_segment(
                    [corner, corner + vec2(0.0, dy * s)],
                    Stroke::new(1.2, accent),
                );
            }
        }
        Thumb::Stencil => {
            let window = Rect::from_min_max(lerp(0.3, 0.35), lerp(0.7, 0.65));
            painter.rect_stroke(window, 2.0, Stroke::new(1.2, accent), StrokeKind::Inside);
        }
        Thumb::Laser => {
            let c = page.center();
            let r = page.width().min(page.height()) * 0.3;
            painter.circle_stroke(c, r * 0.6, Stroke::new(1.2, accent));
            painter.line_segment([c - vec2(r, 0.0), c + vec2(r, 0.0)], thin);
            painter.line_segment([c - vec2(0.0, r), c + vec2(0.0, r)], thin);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_e2e::settle;

    #[test]
    fn new_document_dialog_fits_contents_on_wide_windows() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable as _;

        let width = |window_width| {
            let mut app = crate::StencilApp::new(None);
            app.open_new_document(0);
            let mut h = Harness::builder()
                .with_size([window_width, 1000.0])
                .with_step_dt(0.05)
                .with_max_steps(crate::ui_e2e::MAX_SETTLE_STEPS)
                .with_context_setup(|ctx| {
                    crate::framework::install_headless(ctx).expect("install runtime");
                })
                .build_ui_state(|ui, app| app.new_document_dialog(ui), app);
            settle(&mut h);
            let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "New Document");
            dialog.rect().width()
        };
        let normal = width(1200.0);
        let wide = width(1800.0);
        assert!(normal > 700.0 && normal < 1000.0, "dialog width {normal}");
        assert!(
            (normal - wide).abs() < 8.0,
            "dialog grew from {normal} to {wide}"
        );
    }

    #[test]
    fn presets_are_valid_boards_with_unique_ids() {
        let mut ids = std::collections::HashSet::new();
        for preset in CATEGORIES
            .iter()
            .flat_map(|c| c.presets)
            .chain(RECENT_DEFAULTS)
        {
            assert!(Choice::side_ok(preset.width_mm), "{}", preset.id);
            assert!(Choice::side_ok(preset.height_mm), "{}", preset.id);
            if let Some(kerf) = preset.kerf_mm {
                assert!((0.0..=MAX_KERF_MM).contains(&kerf), "{}", preset.id);
            }
            if !RECENT_DEFAULTS.iter().any(|d| d.id == preset.id) {
                assert!(ids.insert(preset.id), "duplicate id {}", preset.id);
            }
        }
        assert!(CATEGORIES.iter().all(|c| !c.presets.is_empty()));
    }

    #[test]
    fn mat_presets_match_the_machine_mats() {
        let mats = CATEGORIES.iter().find(|c| c.id == "mats").unwrap();
        for preset in mats.presets {
            let (down, right) = preset.mat.extent_mm();
            assert!((preset.width_mm - right).abs() < 1e-9, "{}", preset.id);
            assert!((preset.height_mm - down).abs() < 1e-9, "{}", preset.id);
        }
        // Every real mat has a card.
        for mat in Mat::ALL.iter().filter(|m| **m != Mat::None) {
            assert!(mats.presets.iter().any(|p| p.mat == *mat), "{mat:?}");
        }
    }

    #[test]
    fn picking_a_card_fills_details_and_keeps_the_name() {
        let mut state = NewDocState::default();
        state.choice.name = "Poster".into();
        state.open(5, 0.0, Mat::None, Model::Cameo4.id());
        let cards = state.cards(&[]);
        let card = cards.first().unwrap();
        state.pick(0, card);
        assert_eq!(state.selected, Some(0));
        assert_eq!(state.choice.name, "Poster");
        assert_eq!(state.choice.width_mm, card.width_mm);
        assert_eq!(state.choice.kerf_mm, 0.15);
        assert_eq!(state.choice.model, Model::Cameo4.id());
    }

    #[test]
    fn orientation_swaps_sides_but_not_squares() {
        let mut choice = Choice {
            width_mm: 100.0,
            height_mm: 150.0,
            ..Choice::default()
        };
        assert_eq!(choice.orientation(), Orientation::Portrait);
        choice.set_orientation(Orientation::Landscape);
        assert_eq!((choice.width_mm, choice.height_mm), (150.0, 100.0));
        choice.set_orientation(Orientation::Landscape);
        assert_eq!((choice.width_mm, choice.height_mm), (150.0, 100.0));
        choice.width_mm = 100.0;
        choice.height_mm = 100.0;
        choice.set_orientation(Orientation::Landscape);
        assert_eq!((choice.width_mm, choice.height_mm), (100.0, 100.0));
    }

    #[test]
    fn invalid_details_block_create() {
        let ok = Choice::default();
        assert!(ok.is_valid());
        for bad in [
            Choice {
                width_mm: f64::NAN,
                ..ok.clone()
            },
            Choice {
                height_mm: 0.0,
                ..ok.clone()
            },
            Choice {
                width_mm: MAX_SIDE_MM * 2.0,
                ..ok.clone()
            },
            Choice {
                kerf_mm: -1.0,
                ..ok.clone()
            },
            Choice {
                name: "  ".into(),
                ..ok.clone()
            },
        ] {
            assert!(!bad.is_valid(), "{bad:?}");
        }
    }

    #[test]
    fn commands_reset_the_board_and_set_kerf() {
        let choice = Choice {
            width_mm: 300.0,
            height_mm: 200.0,
            kerf_mm: 0.1,
            ..Choice::default()
        };
        let mut engine = stencilcraft_engine::Engine::default();
        for command in choice.commands() {
            engine.run(command).unwrap();
        }
        assert_eq!(engine.doc.board.width_mm, 300.0);
        assert_eq!(engine.doc.board.height_mm, 200.0);
        assert_eq!(engine.doc.kerf.width_mm, 0.1);
    }

    #[test]
    fn recent_lists_newest_first_without_duplicates_and_skips_bad_entries() {
        let mut recent = Vec::new();
        let doc = |w: f64| RecentDoc {
            name: format!("d{w}"),
            width_mm: w,
            height_mm: 10.0,
            mat: Mat::None,
            starter: Starter::Nothing,
            kerf_mm: None,
            preparation_surface: String::new(),
        };
        for w in [1.0, 2.0, 1.0] {
            push_recent(&mut recent, doc(w), 2);
        }
        assert_eq!(recent, vec![doc(1.0), doc(2.0)]);
        recent.push(doc(f64::INFINITY));
        let state = NewDocState::default();
        let cards = state.cards(&recent);
        assert_eq!(cards.len(), 2 + RECENT_DEFAULTS.len());
        assert_eq!(cards[0].title, "d1");
    }

    #[test]
    fn starters_add_their_shapes_and_saved_presets_come_first() {
        let card = Choice {
            width_mm: 254.0,
            height_mm: 177.8,
            starter: Starter::FoldScore,
            ..Choice::default()
        };
        let commands = card.commands();
        assert_eq!(commands.len(), 3, "new, kerf, score line");
        let Some(Command::ShapeAddPath { path, style }) = commands.last() else {
            panic!("score line");
        };
        assert_eq!(*style, stencilcraft_doc::CutStyle::Engrave);
        let b = stencilcraft_geom::Shape::bounding_box(path);
        assert!((b.x0 - 127.0).abs() < 1e-9 && (b.height() - 177.8).abs() < 1e-9);
        let tag = Choice {
            width_mm: 63.5,
            height_mm: 101.6,
            starter: Starter::TagHole,
            ..Choice::default()
        };
        assert!(matches!(
            tag.commands().last(),
            Some(Command::ShapeAddEllipse { width, .. }) if (*width - 6.35).abs() < 1e-9
        ));
        // Every starter's shapes land on the page through the engine.
        for (starter, _) in STARTERS {
            let choice = Choice {
                starter: *starter,
                ..Choice::default()
            };
            let mut engine = stencilcraft_engine::Engine::default();
            for command in choice.commands() {
                engine.run(command).expect("starter command");
            }
        }
        // Saved presets list first under Recent and carry their starter.
        let mut state = NewDocState::default();
        state.saved.push(tag.recent());
        let cards = state.cards(&[]);
        assert_eq!(cards.first().map(|c| c.starter), Some(Starter::TagHole));
        assert_eq!(Starter::for_thumb(Thumb::PrintCut), Starter::PrintMarks);
    }

    #[test]
    fn size_line_formats_units() {
        assert_eq!(size_line(304.8, 304.8, Units::Inches), "12 × 12 in");
        assert_eq!(size_line(215.9, 279.4, Units::Inches), "8.5 × 11 in");
        assert_eq!(size_line(210.0, 297.0, Units::Millimetres), "210 × 297 mm");
    }

    #[test]
    fn saved_preset_restores_compatible_preparation_surface_and_deserializes_legacy() {
        let legacy: RecentDoc = serde_json::from_str(
            r#"{"name":"Old","width_mm":200.0,"height_mm":200.0,"mat":"None"}"#,
        )
        .expect("legacy preset without preparation_surface");
        assert!(legacy.preparation_surface.is_empty());

        let mut state = NewDocState::default();
        state.open(1, 0.0, Mat::None, "cricut-maker");
        let cards = state.cards(&[]);
        let mat_24 = cards
            .iter()
            .position(|c| c.preparation_mat.as_deref() == Some("12x24"))
            .expect("12x24 mat card");
        state.pick(mat_24, &cards[mat_24]);
        state.choice.name = "Maker 24".into();
        let saved = state.choice.recent();
        assert_eq!(saved.preparation_surface, "12x24");
        state.saved.push(saved);

        // Switch away to 12x12, then restore the saved preset under Recent.
        state.choice.preparation_surface = "12x12".into();
        state.tab = 0;
        let recent_cards = state.cards(&[]);
        state.pick(0, &recent_cards[0]);
        assert_eq!(state.choice.preparation_surface, "12x24");

        // Under a model that does not offer 12x24, restoring the preset clears the surface.
        state.choice.model = "cricut-joy";
        state.choice.preparation_surface = "4.5x12".into();
        state.pick(0, &recent_cards[0]);
        assert!(state.choice.preparation_surface.is_empty());
    }

    #[test]
    fn changing_preparation_surface_clears_card_selection_without_resizing_page() {
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable as _};

        let mut app = crate::StencilApp::new(None);
        app.select_machine("cricut-maker");
        app.open_new_document(1);
        let mut h = Harness::builder()
            .with_size([1200.0, 1000.0])
            .with_step_dt(0.05)
            .with_max_steps(40)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app| app.new_document_dialog(ui), app);
        h.run();

        h.get_by_role_and_label(Role::Button, "12 × 24 in").click();
        h.run();
        assert_eq!(h.state().new_doc.selected, Some(1));
        assert_eq!(h.state().new_doc.choice.preparation_surface, "12x24");
        let size_24 = (
            h.state().new_doc.choice.width_mm,
            h.state().new_doc.choice.height_mm,
        );

        h.get_by_role_and_label(Role::ComboBox, "Preparation surface")
            .click();
        h.run();
        h.key_press(egui::Key::Home);
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().new_doc.choice.preparation_surface, "12x12");
        assert_eq!(
            (
                h.state().new_doc.choice.width_mm,
                h.state().new_doc.choice.height_mm
            ),
            size_24,
            "changing the preparation surface must not resize the page automatically"
        );
        assert_eq!(
            h.state().new_doc.selected,
            None,
            "changing the preparation surface must clear card selection"
        );

        h.get_by_role_and_label(Role::Button, "12 × 24 in").click();
        h.run();
        assert_eq!(h.state().new_doc.selected, Some(1));
        assert_eq!(h.state().new_doc.choice.preparation_surface, "12x24");
    }
}
