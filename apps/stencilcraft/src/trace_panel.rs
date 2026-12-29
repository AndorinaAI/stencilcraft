//! Silhouette Studio's Trace panel: choose Select Trace Area and drag a box over a placed
//! image; what will be traced is painted live in yellow (solid, or as outlines over the dimmed
//! image) while Threshold, Despeckle and the High/Low Pass filters change; Trace, Trace Outer
//! Edge and Trace and Detach each make one compound cut path and clear the area.

use craft_theme::{ControlSize, Variant};
use craft_ui::buttons::Button;
use craft_ui::choice::{Checkbox, Segmented};
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::layout_components::Row;
use craft_ui::pickers::Select;
use craft_ui::sections::{Panel, Section};
use craft_ui::value_drag::Slider;
use eframe::egui;
use stencilcraft_engine::Command;
use stencilcraft_geom::{BezPath, Point};
use stencilcraft_raster::{TraceMode, TraceOptions};

use crate::StencilApp;
use crate::panels::{button, hint, labelled, number_enabled};

/// The smallest trace area side, millimetres; a smaller drag is treated as a click.
const MIN_AREA_MM: f64 = 0.5;

/// Detection source used to build the binary trace mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TraceSource {
    #[default]
    Brightness,
    Edges,
    Alpha,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TraceDraft {
    /// The trace area in millimetres: x, y, width, height.
    pub area: Option<[f64; 4]>,
    /// The next canvas drag sets the trace area.
    pub picking: bool,
    /// When `true`, trace by colour palette instead of single-mask detection.
    pub by_colour: bool,
    /// Detection source for single-mask mode: luminance brightness, Sobel edges, or alpha.
    pub source: TraceSource,
    /// Selected output mode, used consistently in live preview and on commit.
    pub mode: TraceMode,
    /// Use Otsu's method on the filtered scalar field instead of `threshold`.
    pub auto_threshold: bool,
    /// Percent: pixels darker than this are traced (default 45 %).
    pub threshold: f64,
    /// Invert the binary mask (for light artwork on dark backgrounds). Ignored in Alpha mode.
    pub invert: bool,
    /// Keep only the single largest enclosing foreground region.
    pub largest_only: bool,
    /// Islands and holes smaller than this many pixels are ignored.
    pub despeckle: f64,
    pub high_pass_on: bool,
    pub high_pass: f64,
    pub low_pass_on: bool,
    pub low_pass: f64,
    /// Preview as outlines over the dimmed image instead of a solid fill.
    pub outline_preview: bool,
    /// Trace quality, Low (0) to Max (4): how closely the outlines follow the pixels.
    pub quality: u8,
    /// Trace by Colour: how many colours Find Colours looks for.
    pub colour_count: f64,
    /// Trace by Colour: Oklab step tolerance (0-100 %) for merging touching ticked colours.
    pub colour_merge: f64,
    /// Trace by Colour: combine every ticked colour into one single layer.
    pub combine_colours: bool,
    /// Background colour detected on the image border, used by the quick `All` button.
    pub background_colour: Option<[u8; 3]>,
    /// The colours found under the area, and whether each is traced (else it is background).
    pub palette: Vec<([u8; 3], bool)>,
}

/// Smoothing tolerance (pixels) for each Trace Quality stop, Low to Max.
const QUALITY_SMOOTHING: [f64; 5] = [2.0, 1.5, 1.0, 0.5, 0.25];

/// What a drag on the trace box changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaGrab {
    Move,
    /// A corner, clockwise from the top left.
    Corner(u8),
    /// An edge midpoint: top, right, bottom, left.
    Edge(u8),
}

fn resize_axis(pos: f64, len: f64, drag: Option<(bool, f64)>) -> Option<(f64, f64)> {
    if !(pos.is_finite() && len.is_finite()) {
        return None;
    }
    let min_len = if len > 0.0 {
        MIN_AREA_MM.min(len)
    } else {
        MIN_AREA_MM
    };
    let (npos, nlen) = match drag {
        None => (pos, len),
        Some((true, delta)) => {
            let signed = len - delta;
            if signed >= 0.0 {
                (pos + delta, signed)
            } else {
                (pos + len, -signed)
            }
        }
        Some((false, delta)) => {
            let signed = len + delta;
            if signed >= 0.0 {
                (pos, signed)
            } else {
                (pos + signed, -signed)
            }
        }
    };
    (npos.is_finite() && nlen.is_finite() && nlen > 0.0 && nlen >= min_len).then_some((npos, nlen))
}

/// The trace box after dragging `grab` by `d` (millimetres). Moving preserves valid positive
/// bounds (including narrow Full Image boxes below `MIN_AREA_MM`); resizing derives each axis
/// from its original extent and drag delta so untouched narrow axes do not suffer rounding
/// errors, enforcing `MIN_AREA_MM` per axis (capped at the box's existing extent when narrower).
pub fn edit_area(area: [f64; 4], grab: AreaGrab, d: stencilcraft_geom::Vec2) -> [f64; 4] {
    let [x, y, w, h] = area;
    let (x_drag, y_drag) = match grab {
        AreaGrab::Move => {
            let (nx, ny) = (x + d.x, y + d.y);
            return if nx.is_finite()
                && ny.is_finite()
                && w.is_finite()
                && h.is_finite()
                && w > 0.0
                && h > 0.0
            {
                [nx, ny, w, h]
            } else {
                area
            };
        }
        AreaGrab::Corner(c) => (Some((c == 0 || c == 3, d.x)), Some((c < 2, d.y))),
        AreaGrab::Edge(0) => (None, Some((true, d.y))),
        AreaGrab::Edge(1) => (Some((false, d.x)), None),
        AreaGrab::Edge(2) => (None, Some((false, d.y))),
        AreaGrab::Edge(_) => (Some((true, d.x)), None),
    };
    match (resize_axis(x, w, x_drag), resize_axis(y, h, y_drag)) {
        (Some((nx, nw)), Some((ny, nh))) => [nx, ny, nw, nh],
        _ => area,
    }
}

/// The eight handles of a trace box (screen space), with what each grabs.
fn area_handles(area: [f64; 4], view: &stencilcraft_ui_egui::View) -> Vec<(AreaGrab, egui::Pos2)> {
    let [x, y, w, h] = area;
    let at = |px: f64, py: f64| view.world_to_screen(Point::new(px, py));
    vec![
        (AreaGrab::Corner(0), at(x, y)),
        (AreaGrab::Corner(1), at(x + w, y)),
        (AreaGrab::Corner(2), at(x + w, y + h)),
        (AreaGrab::Corner(3), at(x, y + h)),
        (AreaGrab::Edge(0), at(x + w / 2.0, y)),
        (AreaGrab::Edge(1), at(x + w, y + h / 2.0)),
        (AreaGrab::Edge(2), at(x + w / 2.0, y + h)),
        (AreaGrab::Edge(3), at(x, y + h / 2.0)),
    ]
}

/// Where the trace box's × button sits: just outside its top-right corner, on screen.
pub fn area_close_button(area: [f64; 4], view: &stencilcraft_ui_egui::View) -> egui::Pos2 {
    let [x, y, w, _] = area;
    view.world_to_screen(Point::new(x + w, y)) + egui::vec2(CLOSE_OFFSET_PX, -CLOSE_OFFSET_PX)
}

/// The × button's distance from the box corner and its radius, in screen pixels.
const CLOSE_OFFSET_PX: f32 = 14.0;
const CLOSE_RADIUS_PX: f32 = 8.0;

impl Default for TraceDraft {
    fn default() -> Self {
        Self {
            colour_count: 4.0,
            colour_merge: 0.0,
            combine_colours: false,
            background_colour: None,
            palette: Vec::new(),
            area: None,
            picking: false,
            by_colour: false,
            source: TraceSource::Brightness,
            mode: TraceMode::AllEdges,
            auto_threshold: false,
            threshold: 45.0,
            invert: false,
            largest_only: false,
            despeckle: 0.0,
            high_pass_on: false,
            high_pass: 2.0,
            low_pass_on: false,
            low_pass: 2.0,
            outline_preview: false,
            quality: 2,
        }
    }
}

fn finite_in(value: f64, lo: f64, hi: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(lo, hi)
    } else {
        fallback
    }
}

/// When turning Auto threshold off, copy the live computed value into `threshold` so the
/// preview does not jump unexpectedly.
fn apply_auto_toggle(draft: &mut TraceDraft, was_auto: bool, computed_threshold: Option<f64>) {
    if was_auto
        && !draft.auto_threshold
        && let Some(value) = computed_threshold
        && value.is_finite()
    {
        draft.threshold = value.clamp(0.0, 100.0);
    }
}

impl TraceDraft {
    /// Effective output mode: `Detach` is not supported in multi-colour mode.
    pub fn effective_mode(&self) -> TraceMode {
        if self.by_colour && self.mode == TraceMode::Detach {
            TraceMode::AllEdges
        } else {
            self.mode
        }
    }

    /// Validated colour-merge options for preview and commit.
    pub fn colour_merge_settings(&self) -> stencilcraft_raster::ColourMerge {
        stencilcraft_raster::ColourMerge {
            tolerance: finite_in(self.colour_merge, 0.0, 100.0, 0.0),
            combine_all: self.combine_colours,
        }
    }

    /// Clean options used by both live preview and commit in Trace by Colour mode.
    pub fn colour_options(&self) -> TraceOptions {
        TraceOptions {
            threshold: 50.0,
            despeckle: finite_in(self.despeckle, 0.0, 10_000.0, 0.0).round() as u32,
            high_pass: 0.0,
            low_pass: 0.0,
            colour_range: None,
            smoothing: QUALITY_SMOOTHING
                .get(usize::from(self.quality))
                .copied()
                .unwrap_or(1.0),
            mode: self.effective_mode(),
            alpha: false,
            auto_threshold: false,
            edges: false,
            invert: false,
            largest_only: false,
            ..TraceOptions::default()
        }
    }

    /// Engine trace options for `mode`, every value brought into range.
    pub fn options(&self, mode: TraceMode) -> TraceOptions {
        let is_alpha = self.source == TraceSource::Alpha;
        TraceOptions {
            threshold: finite_in(self.threshold, 0.0, 100.0, 45.0),
            // In range after the clamp, so the cast is exact.
            despeckle: finite_in(self.despeckle, 0.0, 10_000.0, 0.0).round() as u32,
            high_pass: if !is_alpha && self.high_pass_on {
                finite_in(self.high_pass, 0.0, 50.0, 0.0)
            } else {
                0.0
            },
            low_pass: if !is_alpha && self.low_pass_on {
                finite_in(self.low_pass, 0.0, 50.0, 0.0)
            } else {
                0.0
            },
            mode,
            smoothing: QUALITY_SMOOTHING
                .get(usize::from(self.quality))
                .copied()
                .unwrap_or(1.0),
            alpha: is_alpha,
            auto_threshold: !is_alpha && self.auto_threshold,
            edges: self.source == TraceSource::Edges,
            invert: !is_alpha && self.invert,
            largest_only: self.largest_only,
            ..TraceOptions::default()
        }
    }
}

/// The normalised rectangle (x, y, width, height) between two corners, if big enough.
pub fn area_between(a: Point, b: Point) -> Option<[f64; 4]> {
    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
    let (w, h) = ((a.x - b.x).abs(), (a.y - b.y).abs());
    (x0.is_finite()
        && y0.is_finite()
        && w.is_finite()
        && h.is_finite()
        && w >= MIN_AREA_MM
        && h >= MIN_AREA_MM)
        .then_some([x0, y0, w, h])
}

/// The normalised rectangle (x, y, width, height) between two corners, requiring only finite
/// positive dimensions (used by Full Image so narrow/short valid images are not rejected).
fn exact_area_between(a: Point, b: Point) -> Option<[f64; 4]> {
    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
    let (w, h) = ((a.x - b.x).abs(), (a.y - b.y).abs());
    (x0.is_finite() && y0.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0)
        .then_some([x0, y0, w, h])
}

fn area_corners([x, y, w, h]: [f64; 4]) -> [Point; 4] {
    [
        Point::new(x, y),
        Point::new(x + w, y),
        Point::new(x + w, y + h),
        Point::new(x, y + h),
    ]
}

fn outline_of(corners: [Point; 4]) -> BezPath {
    let mut path = BezPath::new();
    for (i, corner) in corners.into_iter().enumerate() {
        if i == 0 {
            path.move_to(corner);
        } else {
            path.line_to(corner);
        }
    }
    path.close_path();
    path
}

/// Ids of the placed images the area overlaps, bottom to top.
pub fn images_under(doc: &stencilcraft_doc::Document, [x, y, w, h]: [f64; 4]) -> Vec<u64> {
    doc.images
        .iter()
        .filter(|i| {
            let b = i.bounds();
            b.x0 < x + w && x < b.x1 && b.y0 < y + h && y < b.y1
        })
        .map(|i| i.id)
        .collect()
}

/// One image's part of the preview: the crop's corners and its mask texture or coloured
/// outline groups.
pub struct PreviewPiece {
    pub corners: [Point; 4],
    pub mask: Option<egui::TextureHandle>,
    pub outlines: Vec<(egui::Color32, Vec<BezPath>)>,
}

/// What the preview was built from, so it is rebuilt only when that changes.
#[derive(Clone, Debug, PartialEq)]
struct PreviewKey {
    images: Vec<(u64, usize, [f64; 5])>,
    area: [f64; 4],
    options: TraceOptions,
    outline: bool,
    preview_colour: egui::Color32,
    colour_palette: Option<Vec<([u8; 3], bool)>>,
    colour_merge: stencilcraft_raster::ColourMerge,
}

pub struct TracePreview {
    key: PreviewKey,
    pub pieces: Vec<PreviewPiece>,
    pub error: Option<String>,
    pub computed_threshold: Option<f64>,
    pub has_transparency: bool,
    pub colour_layers: usize,
}

struct BuiltPiece {
    piece: PreviewPiece,
    has_transparency: bool,
    colour_layers: usize,
}

struct CroppedImage<'a> {
    image: &'a stencilcraft_doc::RasterImage,
    crop: stencilcraft_raster::RgbaImage,
    ox: u32,
    oy: u32,
}

fn add_crop_histogram(
    pooled: &mut [u64; 256],
    crop: &stencilcraft_raster::RgbaImage,
    options: &TraceOptions,
) -> Result<(), String> {
    if let Some(hist) =
        stencilcraft_raster::scalar_histogram(crop, options).map_err(|e| e.to_string())?
    {
        for (dst, src) in pooled.iter_mut().zip(hist) {
            *dst = dst.saturating_add(src);
        }
    }
    Ok(())
}

fn colour_outline_stroke(rgb: [u8; 3]) -> egui::Color32 {
    let luma = 0.299 * f32::from(rgb[0]) + 0.587 * f32::from(rgb[1]) + 0.114 * f32::from(rgb[2]);
    if luma > 200.0 {
        // Near-white outlines disappear over the semi-transparent white veil in Outline view.
        egui::Color32::from_rgb(70, 70, 70)
    } else {
        egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2])
    }
}

fn blend_with_highlight(rgb: [u8; 3], highlight: egui::Color32) -> egui::Color32 {
    let mix = |a: u8, b: u8| -> u8 { ((u16::from(a) * 55 + u16::from(b) * 45) / 100) as u8 };
    egui::Color32::from_rgba_unmultiplied(
        mix(rgb[0], highlight.r()),
        mix(rgb[1], highlight.g()),
        mix(rgb[2], highlight.b()),
        235,
    )
}

fn preview_key(
    doc: &stencilcraft_doc::Document,
    area: [f64; 4],
    options: TraceOptions,
    outline: bool,
    preview_colour: egui::Color32,
    colour_palette: Option<Vec<([u8; 3], bool)>>,
    colour_merge: stencilcraft_raster::ColourMerge,
) -> PreviewKey {
    let under = images_under(doc, area);
    PreviewKey {
        images: doc
            .images
            .iter()
            .filter(|i| under.contains(&i.id))
            .map(|i| {
                (
                    i.id,
                    std::sync::Arc::as_ptr(&i.png_base64).cast::<u8>() as usize,
                    [i.x_mm, i.y_mm, i.width_mm, i.height_mm, i.rotation_deg],
                )
            })
            .collect(),
        area,
        options,
        outline,
        preview_colour,
        colour_palette,
        colour_merge,
    }
}

fn preview_key_for_draft(
    doc: &stencilcraft_doc::Document,
    draft: &TraceDraft,
    preview_colour: egui::Color32,
) -> Option<PreviewKey> {
    let area = draft.area?;
    let is_colour = draft.by_colour;
    let options = if is_colour {
        draft.colour_options()
    } else {
        draft.options(draft.effective_mode())
    };
    let colour_palette = is_colour.then(|| draft.palette.clone());
    let colour_merge = if is_colour {
        draft.colour_merge_settings()
    } else {
        stencilcraft_raster::ColourMerge::default()
    };
    Some(preview_key(
        doc,
        area,
        options,
        draft.outline_preview,
        preview_colour,
        colour_palette,
        colour_merge,
    ))
}

type ColourPreviewCfg<'a> = (&'a [([u8; 3], bool)], stencilcraft_raster::ColourMerge);

fn build_piece(
    ctx: &egui::Context,
    cropped: &CroppedImage<'_>,
    options: &TraceOptions,
    outline: bool,
    preview_colour: egui::Color32,
    colour_cfg: Option<ColourPreviewCfg<'_>>,
) -> Result<Option<BuiltPiece>, String> {
    let image = cropped.image;
    let crop = &cropped.crop;
    let (ox, oy) = (cropped.ox, cropped.oy);
    let has_transparency = stencilcraft_raster::has_transparency(crop);
    let (sx, sy) = (
        image.width_mm / f64::from(image.width_px.max(1)),
        image.height_mm / f64::from(image.height_px.max(1)),
    );
    let (fx, fy) = (f64::from(ox), f64::from(oy));
    // `image.to_world` maps image-local millimetres (origin at the image's top-left corner)
    // into document space, applying rotation and translating by `(x_mm, y_mm)`.
    let local_x0 = fx * sx;
    let local_y0 = fy * sy;
    let (cw, ch) = crop.dimensions();
    let corners = area_corners([local_x0, local_y0, f64::from(cw) * sx, f64::from(ch) * sy])
        .map(|p| image.to_world(p));
    let map = |p: Point| image.to_world(Point::new(local_x0 + p.x * sx, local_y0 + p.y * sy));

    if let Some((palette, merge)) = colour_cfg {
        let mut all: Vec<[u8; 3]> = palette
            .iter()
            .filter(|(_, on)| *on)
            .map(|(rgb, _)| *rgb)
            .collect();
        let ticked_count = all.len();
        all.extend(palette.iter().filter(|(_, on)| !*on).map(|(rgb, _)| *rgb));
        let (Ok(w), Ok(h)) = (usize::try_from(cw), usize::try_from(ch)) else {
            return Ok(None);
        };
        let total = w.saturating_mul(h);
        let veil = egui::Color32::from_white_alpha(195);
        if ticked_count == 0 {
            if outline {
                return Ok(Some(BuiltPiece {
                    piece: PreviewPiece {
                        corners,
                        mask: None,
                        outlines: Vec::new(),
                    },
                    has_transparency,
                    colour_layers: 0,
                }));
            }
            let colour = egui::ColorImage {
                size: [w, h],
                pixels: vec![veil; total],
                source_size: egui::vec2(w as f32, h as f32),
            };
            let texture = ctx.load_texture(
                format!("trace-preview-{}", image.id),
                colour,
                egui::TextureOptions::NEAREST,
            );
            return Ok(Some(BuiltPiece {
                piece: PreviewPiece {
                    corners,
                    mask: Some(texture),
                    outlines: Vec::new(),
                },
                has_transparency,
                colour_layers: 0,
            }));
        }
        let owners = stencilcraft_raster::colour_owners(crop, &all).map_err(|e| e.to_string())?;
        let merged =
            stencilcraft_raster::merged_colour_masks(&owners, (cw, ch), &all, ticked_count, merge)
                .map_err(|e| e.to_string())?;
        if outline {
            let mut active: Vec<([u8; 3], Vec<BezPath>)> = Vec::with_capacity(merged.len());
            for (rep_rgb, mut mask) in merged {
                let contours = stencilcraft_raster::trace_binary_mask(&mut mask, cw, ch, options)
                    .map_err(|e| e.to_string())?;
                let paths: Vec<BezPath> = contours
                    .iter()
                    .map(|c| stencilcraft_raster::contour_path(c, options.corner_threshold, map))
                    .collect();
                if !paths.is_empty() {
                    active.push((rep_rgb, paths));
                }
            }
            let colour_layers = active.len();
            let single = colour_layers == 1;
            let groups = active
                .into_iter()
                .map(|(rgb, paths)| {
                    let stroke = if single {
                        preview_colour
                    } else {
                        colour_outline_stroke(rgb)
                    };
                    (stroke, paths)
                })
                .collect();
            return Ok(Some(BuiltPiece {
                piece: PreviewPiece {
                    corners,
                    mask: None,
                    outlines: groups,
                },
                has_transparency,
                colour_layers,
            }));
        }
        let mut group_owner: Vec<Option<u8>> = vec![None; total];
        let mut active_rgbs: Vec<[u8; 3]> = Vec::new();
        for (rep_rgb, mut mask) in merged {
            stencilcraft_raster::process_binary_mask(&mut mask, cw, ch, options)
                .map_err(|e| e.to_string())?;
            if !mask.iter().any(|&on| on) {
                continue;
            }
            let Ok(group_idx) = u8::try_from(active_rgbs.len()) else {
                continue;
            };
            active_rgbs.push(rep_rgb);
            for (slot, on) in group_owner.iter_mut().zip(mask) {
                if on {
                    *slot = Some(group_idx);
                }
            }
        }
        let colour_layers = active_rgbs.len();
        let mut colour_pixels = vec![veil; total];
        if colour_layers == 1 {
            for (slot, owner) in colour_pixels.iter_mut().zip(&group_owner) {
                if owner.is_some() {
                    *slot = preview_colour;
                }
            }
        } else if colour_layers > 1 {
            let fills: Vec<egui::Color32> = active_rgbs
                .iter()
                .map(|&rgb| blend_with_highlight(rgb, preview_colour))
                .collect();
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    let Some(g) = group_owner[i] else {
                        continue;
                    };
                    let mut is_border = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
                    if !is_border {
                        'neighbors: for dy in -1_isize..=1 {
                            for dx in -1_isize..=1 {
                                if dx == 0 && dy == 0 {
                                    continue;
                                }
                                let nx = (x as isize + dx) as usize;
                                let ny = (y as isize + dy) as usize;
                                if group_owner[ny * w + nx] != Some(g) {
                                    is_border = true;
                                    break 'neighbors;
                                }
                            }
                        }
                    }
                    colour_pixels[i] = if is_border {
                        preview_colour
                    } else {
                        fills[usize::from(g)]
                    };
                }
            }
        }
        let colour = egui::ColorImage {
            size: [w, h],
            pixels: colour_pixels,
            source_size: egui::vec2(w as f32, h as f32),
        };
        let texture = ctx.load_texture(
            format!("trace-preview-{}", image.id),
            colour,
            egui::TextureOptions::NEAREST,
        );
        return Ok(Some(BuiltPiece {
            piece: PreviewPiece {
                corners,
                mask: Some(texture),
                outlines: Vec::new(),
            },
            has_transparency,
            colour_layers,
        }));
    }

    if outline {
        let traced = stencilcraft_raster::trace(crop, options).map_err(|e| e.to_string())?;
        let outlines = traced
            .contours
            .iter()
            .map(|c| stencilcraft_raster::contour_path(c, options.corner_threshold, map))
            .collect();
        return Ok(Some(BuiltPiece {
            piece: PreviewPiece {
                corners,
                mask: None,
                outlines: vec![(preview_colour, outlines)],
            },
            has_transparency,
            colour_layers: 0,
        }));
    }
    let mask = stencilcraft_raster::trace_mask(crop, options).map_err(|e| e.to_string())?;
    let (Ok(w), Ok(h)) = (usize::try_from(cw), usize::try_from(ch)) else {
        return Ok(None);
    };
    let pixels: Vec<egui::Color32> = mask
        .iter()
        .map(|&on| {
            if on {
                preview_colour
            } else {
                egui::Color32::TRANSPARENT
            }
        })
        .collect();
    if pixels.len() != w.saturating_mul(h) {
        return Ok(None);
    }
    let colour = egui::ColorImage {
        size: [w, h],
        pixels,
        source_size: egui::vec2(w as f32, h as f32),
    };
    let texture = ctx.load_texture(
        format!("trace-preview-{}", image.id),
        colour,
        egui::TextureOptions::NEAREST,
    );
    Ok(Some(BuiltPiece {
        piece: PreviewPiece {
            corners,
            mask: Some(texture),
            outlines: Vec::new(),
        },
        has_transparency,
        colour_layers: 0,
    }))
}

impl StencilApp {
    /// Clear only the active trace box, drag state, and cached preview.
    fn clear_trace_box(&mut self) {
        self.panels.trace.picking = false;
        self.panels.trace.area = None;
        self.trace_area_drag = None;
        self.trace_area_grab = None;
        self.trace_preview = None;
    }

    /// Clear the active trace area, picking state, found colour palette, and cached preview.
    pub(crate) fn clear_trace_area(&mut self) {
        self.clear_trace_box();
        self.panels.trace.palette.clear();
        self.panels.trace.background_colour = None;
    }

    /// Return the cached preview only when it matches the current document and trace settings.
    fn fresh_trace_preview(&self) -> Option<&TracePreview> {
        let preview = self.trace_preview.as_ref()?;
        let expected = preview_key_for_draft(
            &self.engine.doc,
            &self.panels.trace,
            preview.key.preview_colour,
        )?;
        (preview.key == expected).then_some(preview)
    }

    /// Finalise a move or resize of the trace box, refreshing or clearing the palette when the
    /// box changed.
    fn finish_trace_area_edit(&mut self, original: [f64; 4], updated: [f64; 4]) {
        self.trace_area_grab = None;
        if updated != original {
            if self.panels.trace.by_colour {
                self.find_trace_colours();
            } else {
                self.panels.trace.palette.clear();
                self.panels.trace.background_colour = None;
            }
        }
    }

    /// Bounding rectangle covering the selected image(s), or the topmost placed image when
    /// none is selected.
    pub fn select_full_image_area(&self) -> Option<[f64; 4]> {
        let union_of = |ids: &[u64]| -> Option<stencilcraft_geom::Rect> {
            let mut acc: Option<stencilcraft_geom::Rect> = None;
            for id in ids {
                if let Some(image) = self.engine.doc.get_image(*id) {
                    let b = image.bounds();
                    acc = Some(acc.map_or(b, |prev| prev.union(b)));
                }
            }
            acc
        };
        let bounds = if self.selected_images.len() > 1 {
            union_of(&self.selected_images)
        } else {
            self.selected_image
                .or_else(|| self.selected_images.last().copied())
                .and_then(|id| self.engine.doc.get_image(id))
                .map(|image| image.bounds())
        }
        .or_else(|| self.engine.doc.images.last().map(|image| image.bounds()))?;
        exact_area_between(
            Point::new(bounds.x0, bounds.y0),
            Point::new(bounds.x1, bounds.y1),
        )
    }

    /// Set the trace area to cover the selected image(s) or topmost placed image.
    pub fn select_full_image_for_trace(&mut self) -> bool {
        let Some(area) = self.select_full_image_area() else {
            self.status = "no image to trace".to_string();
            return false;
        };
        self.clear_trace_area();
        self.panels.trace.area = Some(area);
        self.active_tool = crate::ActiveTool::Select;
        if self.panels.trace.by_colour {
            self.find_trace_colours();
        }
        self.status = "trace area set to full image".to_string();
        true
    }

    /// Rebuild the live preview when the area, the options or the images under it changed.
    fn refresh_trace_preview(&mut self, ctx: &egui::Context, preview_colour: egui::Color32) {
        let Some(key) = preview_key_for_draft(&self.engine.doc, &self.panels.trace, preview_colour)
        else {
            self.trace_preview = None;
            return;
        };
        if self.trace_preview.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        let area = key.area;
        let is_colour = key.colour_palette.is_some();
        let options = key.options;
        let outline = key.outline;
        let colour_palette = &key.colour_palette;
        let colour_merge = key.colour_merge;
        let mut pieces = Vec::new();
        let mut error = None;
        let mut computed_threshold = None;
        let mut has_transparency = false;
        let mut colour_layers = 0;
        let needs_auto = !is_colour
            && options.auto_threshold
            && !options.alpha
            && options.colour_range.is_none();
        let colour_cfg = colour_palette
            .as_deref()
            .map(|palette| (palette, colour_merge));
        let mut effective_options = options;
        if needs_auto && key.images.len() > 1 {
            // Stream crops into a 2 KB histogram so only one decoded image is held at a time.
            let mut pooled = [0_u64; 256];
            let mut pool_ok = true;
            for image in &self.engine.doc.images {
                if !key.images.iter().any(|(id, ..)| *id == image.id) {
                    continue;
                }
                let pixels = match stencilcraft_raster::image_pixels(image) {
                    Ok(pixels) => pixels,
                    Err(e) => {
                        error = Some(e.to_string());
                        continue;
                    }
                };
                let cropped = stencilcraft_raster::crop_to_area(image, &pixels, area);
                drop(pixels);
                if let Some((crop, _, _)) = cropped
                    && let Err(e) = add_crop_histogram(&mut pooled, &crop, &options)
                {
                    error = Some(e);
                    pool_ok = false;
                    break;
                }
            }
            if pool_ok {
                computed_threshold = stencilcraft_raster::otsu_from_histogram(&pooled);
                effective_options = TraceOptions {
                    auto_threshold: false,
                    threshold: computed_threshold.unwrap_or(options.threshold),
                    ..options
                };
            }
        }
        for image in &self.engine.doc.images {
            if !key.images.iter().any(|(id, ..)| *id == image.id) {
                continue;
            }
            let pixels = match stencilcraft_raster::image_pixels(image) {
                Ok(pixels) => pixels,
                Err(e) => {
                    error = Some(e.to_string());
                    continue;
                }
            };
            let cropped = stencilcraft_raster::crop_to_area(image, &pixels, area);
            drop(pixels);
            let Some((crop, ox, oy)) = cropped else {
                continue;
            };
            let piece_options = if needs_auto && key.images.len() == 1 {
                let mut hist = [0_u64; 256];
                match add_crop_histogram(&mut hist, &crop, &options) {
                    Ok(()) => {
                        let single = stencilcraft_raster::otsu_from_histogram(&hist);
                        computed_threshold = single;
                        TraceOptions {
                            auto_threshold: false,
                            threshold: single.unwrap_or(options.threshold),
                            ..options
                        }
                    }
                    Err(e) => {
                        error = Some(e);
                        options
                    }
                }
            } else {
                effective_options
            };
            let cropped = CroppedImage {
                image,
                crop,
                ox,
                oy,
            };
            match build_piece(
                ctx,
                &cropped,
                &piece_options,
                outline,
                preview_colour,
                colour_cfg,
            ) {
                Ok(Some(built)) => {
                    has_transparency |= built.has_transparency;
                    colour_layers += built.colour_layers;
                    pieces.push(built.piece);
                }
                Ok(None) => {}
                Err(e) => error = Some(e),
            }
        }
        self.trace_preview = Some(TracePreview {
            key,
            pieces,
            error,
            computed_threshold,
            has_transparency,
            colour_layers,
        });
    }

    /// The canvas part of tracing: the area drag while picking, then the area and the preview.
    /// Returns true when it claimed the pointer.
    pub(crate) fn trace_canvas(
        &mut self,
        ui: &egui::Ui,
        gesture: &crate::framework::CanvasInput,
        painter: &craft_ui::primitives::ContentPainterCx<'_>,
    ) -> bool {
        let shown = std::mem::take(&mut self.panels.trace_shown);
        let view = self.view;
        let mut claimed = false;
        if self.panels.trace.picking {
            claimed = true;
            if gesture.hover.is_some() {
                craft_ui::runtime::cursor::request(
                    ui.ctx(),
                    craft_behavior::CursorIcon::Crosshair.into(),
                    craft_behavior::CursorPriority::Tool,
                );
            }
            if gesture.started
                && let Some(press) = gesture.origin.or(gesture.at)
            {
                self.trace_area_drag = Some(view.screen_to_world(press.to_vec2()));
            }
            if let (Some(start), Some(now)) = (self.trace_area_drag, gesture.pointer.pick_pos) {
                let now = view.screen_to_world(now.to_vec2());
                let box_ = [
                    start.x.min(now.x),
                    start.y.min(now.y),
                    (start.x - now.x).abs(),
                    (start.y - now.y).abs(),
                ];
                stencilcraft_ui_egui::paint_preview_paths(
                    painter,
                    &view,
                    &[outline_of(area_corners(box_))],
                    stencilcraft_ui_egui::Palette::for_theme(self.theme).selection,
                );
            }
            if gesture.stopped
                && let (Some(start), Some(end)) = (self.trace_area_drag.take(), gesture.at)
            {
                let end = view.screen_to_world(end.to_vec2());
                if let Some(area) = area_between(start, end) {
                    self.panels.trace.area = Some(area);
                    self.panels.trace.picking = false;
                    self.status = if images_under(&self.engine.doc, area).is_empty() {
                        "the trace area has no image under it".to_string()
                    } else {
                        if self.panels.trace.by_colour {
                            self.find_trace_colours();
                        }
                        "trace area set".to_string()
                    };
                }
            }
        }
        let Some(mut area) = self.panels.trace.area.filter(|_| shown) else {
            return claimed;
        };
        // The × button clears the area.
        if !self.panels.trace.picking
            && let Some(at) = gesture.click
            && at.distance(area_close_button(area, &view)) <= CLOSE_RADIUS_PX
        {
            self.clear_trace_area();
            self.status = "trace area cleared".to_string();
            return true;
        }
        // Silhouette's trace box resizes from its handles and moves when dragged inside.
        if !self.panels.trace.picking {
            if gesture.started
                && let Some(press) = gesture.origin.or(gesture.at)
            {
                let handle = area_handles(area, &view)
                    .into_iter()
                    .map(|(grab, at)| (grab, at.distance(press)))
                    .filter(|(_, d)| *d <= 8.0)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(grab, _)| grab);
                let p = view.screen_to_world(press.to_vec2());
                let [x, y, w, h] = area;
                let inside = p.x >= x && p.x <= x + w && p.y >= y && p.y <= y + h;
                if let Some(grab) = handle.or(inside.then_some(AreaGrab::Move)) {
                    self.trace_area_grab = Some((grab, area, p));
                }
            }
            if let Some((grab, original, from)) = self.trace_area_grab {
                claimed = true;
                if let Some(now) = gesture.at {
                    let now = view.screen_to_world(now.to_vec2());
                    area = edit_area(original, grab, now - from);
                    self.panels.trace.area = Some(area);
                }
                if gesture.stopped {
                    self.finish_trace_area_edit(original, area);
                }
            }
        }
        let env = craft_ui::runtime::env::Env::of(ui);
        let style = craft_ui::style::StyleCx::of_env(ui.ctx(), &env);
        let preview_colour = style.color(style.tokens.color.data.yellow).egui();
        self.refresh_trace_preview(ui.ctx(), preview_colour);
        if let Some(preview) = &self.trace_preview {
            for piece in &preview.pieces {
                if let Some(mask) = &piece.mask {
                    stencilcraft_ui_egui::paint_texture_quad(
                        painter,
                        &view,
                        piece.corners,
                        mask.id(),
                    );
                } else {
                    // Outline preview: dim the image under the would-be cut lines.
                    let quad: Vec<egui::Pos2> = piece
                        .corners
                        .iter()
                        .map(|p| view.world_to_screen(*p))
                        .collect();
                    painter.with_draw(|draw| {
                        draw.data_fill(
                            &craft_ui::primitives::PaintShape::Polygon(quad),
                            egui::Color32::from_white_alpha(170).into(),
                        )
                    });
                    for (stroke, paths) in &piece.outlines {
                        stencilcraft_ui_egui::paint_preview_paths(painter, &view, paths, *stroke);
                    }
                }
            }
        }
        let colour = stencilcraft_ui_egui::Palette::for_theme(self.theme).selection;
        stencilcraft_ui_egui::paint_preview_paths(
            painter,
            &view,
            &[outline_of(area_corners(area))],
            colour,
        );
        painter.with_draw(|draw| {
            use craft_ui::primitives::{DataWidth, PaintShape};
            for (_, at) in area_handles(area, &view) {
                let handle = egui::Rect::from_center_size(at, egui::vec2(7., 7.));
                draw.data_fill(&PaintShape::Rect(handle, 1.into()), colour.into());
            }
            if !self.panels.trace.picking {
                let at = area_close_button(area, &view);
                draw.data_fill(&PaintShape::Circle(at, CLOSE_RADIUS_PX), colour.into());
                let arm = CLOSE_RADIUS_PX * 0.45;
                for y in [-arm, arm] {
                    let delta = egui::vec2(arm, y);
                    draw.stroke_path(
                        vec![at - delta, at + delta],
                        DataWidth::points(1.6),
                        craft_ui::style::DataColor::from(egui::Color32::WHITE),
                    );
                }
            }
        });
        claimed
    }

    /// Trace every image under the area with `mode`, as one compound path each, then clear the
    /// area as Silhouette does.
    pub fn trace_area(&mut self, mode: TraceMode) {
        let Some(area) = self.panels.trace.area else {
            return;
        };
        let images = images_under(&self.engine.doc, area);
        if images.is_empty() {
            self.status = "the trace area has no image under it".to_string();
            return;
        }
        let mut options = self.panels.trace.options(mode);
        if options.auto_threshold
            && !options.alpha
            && options.colour_range.is_none()
            && images.len() > 1
        {
            let mut pooled = [0_u64; 256];
            let mut any_crop = false;
            let mut ok = true;
            for id in &images {
                let Some(image) = self.engine.doc.get_image(*id) else {
                    continue;
                };
                let Ok(pixels) = stencilcraft_raster::image_pixels(image) else {
                    continue;
                };
                let cropped = stencilcraft_raster::crop_to_area(image, &pixels, area);
                drop(pixels);
                if let Some((crop, _, _)) = cropped {
                    any_crop = true;
                    if add_crop_histogram(&mut pooled, &crop, &options).is_err() {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && any_crop {
                options.auto_threshold = false;
                if let Some(t) = stencilcraft_raster::otsu_from_histogram(&pooled) {
                    options.threshold = t;
                }
            }
        }
        let mut any_succeeded = false;
        let mut first_error = None;
        for id in images {
            if self.try_run_adding(
                Command::ImageTrace {
                    id,
                    options,
                    style: stencilcraft_doc::CutStyle::Cut,
                    area: Some(area),
                    compound: true,
                },
                any_succeeded,
                "traced",
            ) {
                any_succeeded = true;
            } else if first_error.is_none() {
                first_error = Some(self.status.clone());
            }
        }
        if let Some(error) = first_error {
            self.status = error;
            self.clear_trace_box();
        } else {
            self.clear_trace_area();
        }
    }

    /// Find Colours: the main colours of the first image under the area. The dominant
    /// border colour (or near-white colours when the border is mixed) starts unticked.
    pub fn find_trace_colours(&mut self) {
        let Some(area) = self.panels.trace.area else {
            return;
        };
        let Some(image) = images_under(&self.engine.doc, area)
            .first()
            .and_then(|id| self.engine.doc.get_image(*id))
            .cloned()
        else {
            self.panels.trace.palette.clear();
            self.panels.trace.background_colour = None;
            return;
        };
        // In 2..=16 after the clamp, so the cast is exact.
        let count = self.panels.trace.colour_count.round().clamp(2.0, 16.0) as usize;
        let found = stencilcraft_raster::image_pixels(&image)
            .ok()
            .and_then(|pixels| stencilcraft_raster::crop_to_area(&image, &pixels, area))
            .map(|(crop, _, _)| {
                stencilcraft_raster::palette(&crop, count).map(|colours| {
                    let bg_idx = stencilcraft_raster::border_background_index(&crop, &colours);
                    (colours, bg_idx)
                })
            });
        match found {
            Some(Ok((colours, bg_idx))) => {
                self.panels.trace.background_colour = bg_idx.and_then(|i| colours.get(i).copied());
                self.panels.trace.palette = colours
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let is_bg = match bg_idx {
                            Some(bg) => i == bg,
                            None => c.iter().map(|v| u32::from(*v)).sum::<u32>() >= 690,
                        };
                        (c, !is_bg)
                    })
                    .collect();
            }
            Some(Err(e)) => {
                self.panels.trace.palette.clear();
                self.panels.trace.background_colour = None;
                self.status = e.to_string();
            }
            None => {
                self.panels.trace.palette.clear();
                self.panels.trace.background_colour = None;
                self.status = "the trace area misses the image".to_string();
            }
        }
    }

    /// Trace by Colour: each ticked colour (or merged gradient group) traces into its own layer.
    pub fn trace_by_colour(&mut self) {
        let Some(area) = self.panels.trace.area else {
            return;
        };
        let images = images_under(&self.engine.doc, area);
        if images.is_empty() {
            self.status = "the trace area has no image under it".to_string();
            return;
        }
        let hex = |list: &[([u8; 3], bool)], on: bool| -> Vec<String> {
            list.iter()
                .filter(|(_, traced)| *traced == on)
                .map(|(c, _)| stencilcraft_raster::hex(*c))
                .collect()
        };
        let colours = hex(&self.panels.trace.palette, true);
        let ignore = hex(&self.panels.trace.palette, false);
        if colours.is_empty() {
            self.status = "tick at least one colour to trace".to_string();
            return;
        }
        let options = self.panels.trace.colour_options();
        let merge = self.panels.trace.colour_merge_settings();
        let mut any_succeeded = false;
        let mut first_error = None;
        for id in images {
            if self.try_run_adding(
                Command::ImageTraceColours {
                    id,
                    colours: colours.clone(),
                    ignore: ignore.clone(),
                    options,
                    area: Some(area),
                    merge,
                },
                any_succeeded,
                "traced by colour",
            ) {
                any_succeeded = true;
            } else if first_error.is_none() {
                first_error = Some(self.status.clone());
            }
        }
        if let Some(error) = first_error {
            self.status = error;
            self.clear_trace_box();
        } else {
            self.clear_trace_area();
        }
    }

    pub fn trace_panel(&mut self, ui: &mut egui::Ui) {
        self.panels.trace_shown = true;
        let before = self.panels.trace.clone();
        let has_doc_images = !self.engine.doc.images.is_empty();
        let has_area = self.panels.trace.area.is_some();
        let has_image = self
            .panels
            .trace
            .area
            .is_some_and(|area| !images_under(&self.engine.doc, area).is_empty());
        let (error, computed_threshold, preview_has_transparency, colour_layers) =
            match self.fresh_trace_preview() {
                Some(preview) => (
                    preview.error.clone(),
                    preview.computed_threshold,
                    Some(preview.has_transparency),
                    Some(preview.colour_layers),
                ),
                None => (None, None, None, None),
            };
        let mut full_image = false;
        let mut select_area = false;
        let mut clear_area = false;
        let mut action = None;
        let (mut find_colours, mut by_colour_action) = (false, false);
        let prev_by_colour = self.panels.trace.by_colour;
        let prev_colour_count = self.panels.trace.colour_count.round();
        let draft = &mut self.panels.trace;
        let kind_entries = [Entry::new(false, "Single"), Entry::new(true, "By Colour")];
        let source_entries = [
            Entry::new(TraceSource::Brightness, "Brightness"),
            Entry::new(TraceSource::Edges, "Edges"),
            Entry::new(TraceSource::Alpha, "Alpha"),
        ];
        let mode_entries = [
            Entry::new(TraceMode::AllEdges, "All Edges"),
            Entry::new(TraceMode::OuterEdge, "Outer Edge"),
            Entry::new(TraceMode::Detach, "Detach"),
        ];
        let colour_mode_entries = [
            Entry::new(TraceMode::AllEdges, "All Edges"),
            Entry::new(TraceMode::OuterEdge, "Outer Edge"),
        ];
        let display_entries = [Entry::new(false, "Solid Fill"), Entry::new(true, "Outline")];
        let quality_entries = [
            Entry::new(0, "Low"),
            Entry::new(1, "2"),
            Entry::new(2, "3"),
            Entry::new(3, "4"),
            Entry::new(4, "Max"),
        ];
        let _ = Panel::new("Trace")
            .id_salt("stencilcraft-trace-panel")
            .show(ui, |ui, _| {
                Row::new().wrap(true).show(ui, |ui, _| {
                    full_image = Button::new("Full Image")
                        .variant(if !has_area && has_doc_images {
                            Variant::PRIMARY
                        } else {
                            Variant::SECONDARY
                        })
                        .size(ControlSize::Sm)
                        .enabled(has_doc_images)
                        .show(ui)
                        .clicked();
                    select_area = Button::new("Select Trace Area")
                        .variant(Variant::SECONDARY)
                        .size(ControlSize::Sm)
                        .show(ui)
                        .clicked();
                    clear_area = button(ui, "Clear Area", has_area || draft.picking);
                });
                if draft.picking {
                    hint(ui, "Drag a box over the image to trace.");
                } else if !has_doc_images {
                    hint(ui, "Import an image first to trace it.");
                } else if !has_area {
                    hint(ui, "Choose Full Image or drag a trace area over the image.");
                }
                let _ = Segmented::new(
                    "Trace mode",
                    Bind::bound(&mut draft.by_colour),
                    &kind_entries,
                )
                .id_salt("trace-kind")
                .enabled(has_area)
                .show(ui);
                let is_colour = draft.by_colour;
                let is_alpha = draft.source == TraceSource::Alpha;
                let filters_enabled = has_area && !is_alpha && !is_colour;
                if is_colour && draft.mode == TraceMode::Detach {
                    draft.mode = TraceMode::AllEdges;
                }
                let _ = Section::new("Trace Preview")
                    .id_salt("trace-preview")
                    .show(ui, |ui, _| {
                        if !draft.by_colour {
                            labelled(ui, "Source", |ui| {
                                let _ = Select::new(
                                    "Detection source",
                                    Bind::bound(&mut draft.source),
                                    &source_entries,
                                )
                                .id_salt("trace-source")
                                .enabled(has_area)
                                .show(ui);
                            });
                            if has_image
                                && draft.source == TraceSource::Alpha
                                && preview_has_transparency == Some(false)
                            {
                                hint(ui, "No transparent pixels found in the trace area.");
                            }
                        }
                        labelled(ui, "Output", |ui| {
                            let entries = if draft.by_colour {
                                &colour_mode_entries[..]
                            } else {
                                &mode_entries[..]
                            };
                            let _ =
                                Select::new("Trace output", Bind::bound(&mut draft.mode), entries)
                                    .id_salt("trace-mode")
                                    .enabled(has_area)
                                    .show(ui);
                        });
                        let _ = Segmented::new(
                            "Preview",
                            Bind::bound(&mut draft.outline_preview),
                            &display_entries,
                        )
                        .id_salt("trace-display")
                        .enabled(has_area)
                        .show(ui);
                        labelled(ui, "Quality", |ui| {
                            let _ = Segmented::new(
                                "Trace quality",
                                Bind::bound(&mut draft.quality),
                                &quality_entries,
                            )
                            .id_salt("trace-quality")
                            .enabled(has_area)
                            .show(ui);
                        });
                    });
                if draft.by_colour {
                    let _ = Section::new("Colours")
                        .id_salt("trace-colours")
                        .show(ui, |ui, _| {
                            Row::new().wrap(true).show(ui, |ui, _| {
                                labelled(ui, "Colours", |ui| {
                                    number_enabled(
                                        ui,
                                        "trace-colour-count",
                                        "Colours to find",
                                        &mut draft.colour_count,
                                        2.0..=16.0,
                                        "{n}",
                                        has_image,
                                    );
                                });
                                find_colours = button(ui, "Find Colours", has_image);
                            });
                            if !draft.palette.is_empty() {
                                Row::new().wrap(true).show(ui, |ui, _| {
                                    if button(ui, "All", has_image) {
                                        let bg = draft.background_colour;
                                        let all_fg_on = draft
                                            .palette
                                            .iter()
                                            .all(|(c, on)| bg == Some(*c) || *on);
                                        for (c, on) in &mut draft.palette {
                                            *on = if all_fg_on { true } else { bg != Some(*c) };
                                        }
                                    }
                                    if button(ui, "None", has_image) {
                                        for (_, on) in &mut draft.palette {
                                            *on = false;
                                        }
                                    }
                                    if button(ui, "Flip", has_image) {
                                        for (_, on) in &mut draft.palette {
                                            *on = !*on;
                                        }
                                    }
                                });
                            }
                            for (i, (colour, traced)) in draft.palette.iter_mut().enumerate() {
                                Row::new().show(ui, |ui, _| {
                                    let [r, g, b] = *colour;
                                    crate::panels::colour_sample(
                                        ui,
                                        egui::Color32::from_rgb(r, g, b),
                                    );
                                    let label =
                                        format!("{} {}", i + 1, stencilcraft_raster::hex(*colour));
                                    let _ = Checkbox::new(Bind::bound(traced))
                                        .label(label)
                                        .id_salt(("trace-colour", i))
                                        .enabled(has_image)
                                        .show(ui);
                                });
                            }
                            if has_image && draft.palette.is_empty() {
                                hint(ui, "Click Find Colours to detect colours in the area.");
                            }
                            labelled(ui, "Merge Touching", |ui| {
                                let text = format!("{:.0} %", draft.colour_merge);
                                let _ = Slider::new(
                                    Bind::bound(&mut draft.colour_merge).reset(0.0),
                                    0.0..=100.0,
                                )
                                .label("Merge touching colours")
                                .id_salt("trace-colour-merge")
                                .value_text(text)
                                .enabled(
                                    has_image
                                        && !draft.palette.is_empty()
                                        && !draft.combine_colours,
                                )
                                .show(ui);
                            });
                            let _ = Checkbox::new(Bind::bound(&mut draft.combine_colours))
                                .label("Combine into One Layer")
                                .id_salt("trace-colour-combine")
                                .enabled(has_image && !draft.palette.is_empty())
                                .show(ui);
                            labelled(ui, "Despeckle", |ui| {
                                number_enabled(
                                    ui,
                                    "trace-colour-despeckle",
                                    "Despeckle",
                                    &mut draft.despeckle,
                                    0.0..=10_000.0,
                                    "{n} px",
                                    has_area,
                                );
                            });
                            if has_image
                                && !draft.palette.is_empty()
                                && let Some(colour_layers) = colour_layers
                            {
                                let msg = if colour_layers == 1 {
                                    "Result: 1 cut layer".to_string()
                                } else {
                                    format!("Result: {colour_layers} cut layers")
                                };
                                hint(ui, &msg);
                            }
                            hint(
                                ui,
                                "Raise Merge Touching to join gradient bands and adjacent shades \
                                 without cutting between them.",
                            );
                        });
                    if let Some(error) = &error {
                        hint(ui, error);
                    }
                    by_colour_action = Button::new("Trace by Colour")
                        .variant(Variant::PRIMARY)
                        .size(ControlSize::Sm)
                        .enabled(
                            has_image && error.is_none() && draft.palette.iter().any(|(_, on)| *on),
                        )
                        .show(ui)
                        .clicked();
                } else {
                    let _ = Section::new("Filters")
                        .id_salt("trace-filters")
                        .show(ui, |ui, _| {
                            let threshold_enabled = filters_enabled && !draft.auto_threshold;
                            labelled(ui, "Threshold", |ui| {
                                let text = if draft.auto_threshold && !is_alpha {
                                    match computed_threshold {
                                        Some(value) => format!("Auto ({value:.1} %)"),
                                        None => "Auto".to_string(),
                                    }
                                } else {
                                    format!("{:.1} %", draft.threshold)
                                };
                                // The slider writes the threshold as it moves; the reset is its default.
                                let _ = Slider::new(
                                    Bind::bound(&mut draft.threshold).reset(45.0),
                                    0.0..=100.0,
                                )
                                .label("Threshold")
                                .id_salt("trace-threshold")
                                .value_text(text)
                                .enabled(threshold_enabled)
                                .show(ui);
                            });
                            let was_auto = draft.auto_threshold;
                            let _ = Checkbox::new(Bind::bound(&mut draft.auto_threshold))
                                .label("Auto (Otsu)")
                                .id_salt("trace-auto-threshold")
                                .enabled(filters_enabled)
                                .show(ui);
                            let same_field = draft.source == before.source
                                && draft.high_pass_on == before.high_pass_on
                                && draft.high_pass == before.high_pass
                                && draft.low_pass_on == before.low_pass_on
                                && draft.low_pass == before.low_pass;
                            apply_auto_toggle(
                                draft,
                                was_auto,
                                same_field.then_some(computed_threshold).flatten(),
                            );
                            labelled(ui, "Despeckle", |ui| {
                                number_enabled(
                                    ui,
                                    "trace-despeckle",
                                    "Despeckle",
                                    &mut draft.despeckle,
                                    0.0..=10_000.0,
                                    "{n} px",
                                    has_area,
                                );
                            });
                            Row::new().show(ui, |ui, _| {
                                let _ = Checkbox::new(Bind::bound(&mut draft.high_pass_on))
                                    .label("High Pass")
                                    .enabled(filters_enabled)
                                    .show(ui);
                                number_enabled(
                                    ui,
                                    "trace-high-pass",
                                    "High pass radius",
                                    &mut draft.high_pass,
                                    0.0..=50.0,
                                    "{n} px",
                                    filters_enabled && draft.high_pass_on,
                                );
                            });
                            Row::new().show(ui, |ui, _| {
                                let _ = Checkbox::new(Bind::bound(&mut draft.low_pass_on))
                                    .label("Low Pass")
                                    .enabled(filters_enabled)
                                    .show(ui);
                                number_enabled(
                                    ui,
                                    "trace-low-pass",
                                    "Low pass radius",
                                    &mut draft.low_pass,
                                    0.0..=50.0,
                                    "{n} px",
                                    filters_enabled && draft.low_pass_on,
                                );
                            });
                            Row::new().wrap(true).show(ui, |ui, _| {
                                let _ = Checkbox::new(Bind::bound(&mut draft.invert))
                                    .label("Invert")
                                    .id_salt("trace-invert")
                                    .enabled(filters_enabled)
                                    .show(ui);
                                let _ = Checkbox::new(Bind::bound(&mut draft.largest_only))
                                    .label("Largest Only")
                                    .id_salt("trace-largest-only")
                                    .enabled(has_area)
                                    .show(ui);
                            });
                        });
                    if let Some(error) = &error {
                        hint(ui, error);
                    }
                    let label = match draft.mode {
                        TraceMode::AllEdges => "Trace",
                        TraceMode::OuterEdge => "Trace Outer Edge",
                        TraceMode::Detach => "Trace and Detach",
                    };
                    if Button::new(label)
                        .variant(Variant::PRIMARY)
                        .size(ControlSize::Sm)
                        .enabled(has_image && error.is_none())
                        .show(ui)
                        .clicked()
                    {
                        action = Some(draft.mode);
                    }
                }
            });
        let switched_to_colour =
            !prev_by_colour && self.panels.trace.by_colour && self.panels.trace.palette.is_empty();
        let colour_count_changed = self.panels.trace.by_colour
            && self.panels.trace.colour_count.round() != prev_colour_count;
        if find_colours || (has_image && (switched_to_colour || colour_count_changed)) {
            self.find_trace_colours();
        }
        if by_colour_action {
            self.trace_by_colour();
        }
        if full_image {
            self.select_full_image_for_trace();
        }
        if select_area {
            self.clear_trace_area();
            self.panels.trace.picking = true;
            self.active_tool = crate::ActiveTool::Select;
        }
        if clear_area {
            self.clear_trace_area();
        }
        if let Some(mode) = action {
            self.trace_area(mode);
        }
        if self.panels.trace != before {
            craft_ui::runtime::frame::request_repaint(ui.ctx());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_by_colour_from_the_panel() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_fn(60, 30, |x, y| {
            if !(5..55).contains(&x) || !(5..25).contains(&y) {
                Pixel([255, 255, 255, 255])
            } else if x < 30 {
                Pixel([220, 30, 30, 255])
            } else {
                Pixel([30, 30, 220, 255])
            }
        });
        let image = stencilcraft_raster::place(&pixels, "two", 100.0).expect("placed");
        let (w, h) = (image.width_mm, image.height_mm);
        app.place_image(image);
        app.panels.trace.area = Some([0.0, 0.0, w, h]);
        app.panels.trace.colour_count = 3.0;
        app.find_trace_colours();
        assert_eq!(app.panels.trace.palette.len(), 3, "red, blue, white");
        assert_eq!(
            app.panels
                .trace
                .palette
                .iter()
                .filter(|(_, on)| *on)
                .count(),
            2,
            "white starts left out"
        );
        let shapes = app.engine.doc.shapes().count();
        app.trace_by_colour();
        assert_eq!(
            app.engine.doc.shapes().count(),
            shapes + 2,
            "{}",
            app.status
        );
        assert!(app.panels.trace.area.is_none() && app.panels.trace.palette.is_empty());
    }

    #[test]
    fn close_button_sits_off_the_top_right_corner() {
        let view = stencilcraft_ui_egui::View::default();
        let area = [10.0, 20.0, 30.0, 40.0];
        let corner = view.world_to_screen(Point::new(40.0, 20.0));
        let at = area_close_button(area, &view);
        assert!(at.x > corner.x && at.y < corner.y, "{at:?} vs {corner:?}");
    }

    #[test]
    fn options_follow_the_panel_and_stay_in_range() {
        let mut draft = TraceDraft::default();
        let o = draft.options(TraceMode::OuterEdge);
        assert_eq!(
            (o.threshold, o.despeckle, o.high_pass, o.low_pass),
            (45.0, 0, 0.0, 0.0)
        );
        assert_eq!(o.mode, TraceMode::OuterEdge);
        draft.high_pass_on = true;
        draft.high_pass = f64::NAN;
        draft.low_pass_on = true;
        draft.low_pass = 900.0;
        draft.threshold = -5.0;
        draft.despeckle = f64::INFINITY;
        let o = draft.options(TraceMode::AllEdges);
        assert_eq!(
            (o.threshold, o.despeckle, o.high_pass, o.low_pass),
            (0.0, 0, 0.0, 50.0)
        );
        assert!(o.validate().is_ok());
    }

    #[test]
    fn the_trace_box_moves_and_resizes_and_quality_sets_smoothing() {
        use stencilcraft_geom::Vec2;
        let area = [10.0, 10.0, 20.0, 10.0];
        assert_eq!(
            edit_area(area, AreaGrab::Move, Vec2::new(5.0, -2.0)),
            [15.0, 8.0, 20.0, 10.0]
        );
        assert_eq!(
            edit_area(area, AreaGrab::Corner(2), Vec2::new(5.0, 5.0)),
            [10.0, 10.0, 25.0, 15.0]
        );
        assert_eq!(
            edit_area(area, AreaGrab::Edge(3), Vec2::new(-4.0, 9.0)),
            [6.0, 10.0, 24.0, 10.0]
        );
        // Dragging an edge past the other flips the box rather than breaking it.
        assert_eq!(
            edit_area(area, AreaGrab::Edge(1), Vec2::new(-30.0, 0.0)),
            [0.0, 10.0, 10.0, 10.0]
        );
        assert_eq!(
            edit_area(area, AreaGrab::Move, Vec2::new(f64::NAN, 0.0)),
            area
        );
        let mut draft = TraceDraft::default();
        assert_eq!(draft.options(TraceMode::AllEdges).smoothing, 1.0);
        draft.quality = 4;
        assert_eq!(draft.options(TraceMode::AllEdges).smoothing, 0.25);
        draft.quality = 200;
        assert_eq!(draft.options(TraceMode::AllEdges).smoothing, 1.0);
    }

    #[test]
    fn a_tiny_or_broken_drag_is_no_area() {
        assert_eq!(
            area_between(Point::new(5.0, 9.0), Point::new(1.0, 2.0)),
            Some([1.0, 2.0, 4.0, 7.0])
        );
        assert!(area_between(Point::new(0.0, 0.0), Point::new(0.1, 9.0)).is_none());
        assert!(area_between(Point::new(f64::NAN, 0.0), Point::new(3.0, 3.0)).is_none());
    }

    #[test]
    fn build_piece_places_translated_image_preview_without_double_offset() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        use stencilcraft_geom::Shape as _;
        let ctx = egui::Context::default();
        let pixels = Pixels::from_fn(20, 20, |x, y| {
            if (4..16).contains(&x) && (4..16).contains(&y) {
                Pixel([0, 0, 0, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        let mut image = stencilcraft_raster::place(&pixels, "offset", 25.4).expect("placed");
        image.x_mm = 40.0;
        image.y_mm = 30.0;
        let area = [40.0, 30.0, 20.0, 20.0];
        let (crop, ox, oy) =
            stencilcraft_raster::crop_to_area(&image, &pixels, area).expect("overlap");
        let cropped = CroppedImage {
            image: &image,
            crop,
            ox,
            oy,
        };
        let piece = build_piece(
            &ctx,
            &cropped,
            &TraceOptions::default(),
            true,
            egui::Color32::YELLOW,
            None,
        )
        .expect("piece")
        .expect("overlap")
        .piece;
        assert!(
            (piece.corners[0].x - 40.0).abs() < 0.5 && (piece.corners[0].y - 30.0).abs() < 0.5,
            "preview corners must start at image origin, not double-offset: {:?}",
            piece.corners
        );
        let bounds = piece.outlines[0].1[0].bounding_box();
        assert!(
            bounds.x0 >= 40.0 && bounds.x1 <= 60.0 && bounds.y0 >= 30.0 && bounds.y1 <= 50.0,
            "preview outlines must lie inside image bounds: {bounds:?}"
        );
    }

    #[test]
    fn full_image_selects_selected_or_topmost_image_including_rotated() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_pixel(20, 10, Pixel([0, 0, 0, 255]));
        let mut first = stencilcraft_raster::place(&pixels, "first", 25.4).expect("placed");
        first.x_mm = 10.0;
        first.y_mm = 10.0;
        app.place_image(first);
        let first_id = app.engine.doc.images[0].id;

        let mut second = stencilcraft_raster::place(&pixels, "second", 25.4).expect("placed");
        second.x_mm = 60.0;
        second.y_mm = 20.0;
        second.rotation_deg = 45.0;
        let expected_second = second.bounds();
        app.place_image(second);
        let second_id = app.engine.doc.images[1].id;

        // No selection: picks the topmost (last) placed image, including its rotated bounds.
        assert!(app.select_full_image_for_trace());
        let area = app.panels.trace.area.expect("area set");
        assert!((area[0] - expected_second.x0).abs() < 1e-6);
        assert!((area[1] - expected_second.y0).abs() < 1e-6);
        assert!((area[2] - expected_second.width()).abs() < 1e-6);
        assert!((area[3] - expected_second.height()).abs() < 1e-6);

        // Single selection: picks the selected image.
        app.selected_image = Some(first_id);
        let expected_first = app.engine.doc.get_image(first_id).unwrap().bounds();
        assert!(app.select_full_image_for_trace());
        let area = app.panels.trace.area.expect("area set");
        assert!((area[0] - expected_first.x0).abs() < 1e-6);
        assert!((area[2] - expected_first.width()).abs() < 1e-6);

        // Multiple selection: picks the union of their bounds.
        app.selected_images = vec![first_id, second_id];
        let union = expected_first.union(expected_second);
        assert!(app.select_full_image_for_trace());
        let area = app.panels.trace.area.expect("area set");
        assert!((area[0] - union.x0).abs() < 1e-6);
        assert!((area[2] - union.width()).abs() < 1e-6);

        // Stale multi-selection IDs: falls back to the topmost placed image.
        app.selected_images = vec![999_998, 999_999];
        assert!(app.select_full_image_for_trace());
        let area = app.panels.trace.area.expect("area set");
        assert!((area[0] - expected_second.x0).abs() < 1e-6);
        assert!((area[2] - expected_second.width()).abs() < 1e-6);
    }

    #[test]
    fn options_clear_filters_in_alpha_mode_and_map_source_cleanly() {
        let mut draft = TraceDraft {
            source: TraceSource::Alpha,
            auto_threshold: true,
            invert: true,
            largest_only: true,
            high_pass_on: true,
            high_pass: 5.0,
            low_pass_on: true,
            low_pass: 3.0,
            ..TraceDraft::default()
        };
        let alpha_opts = draft.options(TraceMode::AllEdges);
        assert!(alpha_opts.alpha);
        assert!(!alpha_opts.edges);
        assert!(!alpha_opts.auto_threshold);
        assert!(!alpha_opts.invert);
        assert!(alpha_opts.largest_only);
        assert_eq!(alpha_opts.high_pass, 0.0);
        assert_eq!(alpha_opts.low_pass, 0.0);

        draft.source = TraceSource::Edges;
        let edge_opts = draft.options(TraceMode::OuterEdge);
        assert!(!edge_opts.alpha);
        assert!(edge_opts.edges);
        assert!(edge_opts.auto_threshold);
        assert!(edge_opts.invert);
        assert!(edge_opts.largest_only);
        assert_eq!(edge_opts.high_pass, 5.0);
        assert_eq!(edge_opts.low_pass, 3.0);
    }

    #[test]
    fn auto_to_manual_transition_copies_computed_threshold() {
        let mut draft = TraceDraft {
            auto_threshold: false,
            threshold: 45.0,
            ..TraceDraft::default()
        };
        apply_auto_toggle(&mut draft, true, Some(62.5));
        assert_eq!(draft.threshold, 62.5);

        apply_auto_toggle(&mut draft, true, Some(f64::NAN));
        assert_eq!(draft.threshold, 62.5);

        apply_auto_toggle(&mut draft, false, Some(10.0));
        assert_eq!(draft.threshold, 62.5);
    }

    #[test]
    fn preview_caches_computed_threshold_and_has_transparency() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_fn(20, 10, |x, _| {
            if x < 10 {
                Pixel([0, 0, 0, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        let image = stencilcraft_raster::place(&pixels, "bimodal", 25.4).expect("placed");
        let (w, h) = (image.width_mm, image.height_mm);
        app.place_image(image);
        app.panels.trace.area = Some([0.0, 0.0, w, h]);
        app.panels.trace.auto_threshold = true;
        let ctx = egui::Context::default();
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        let preview = app.trace_preview.as_ref().expect("preview built");
        assert!(!preview.has_transparency);
        let computed = preview.computed_threshold.expect("otsu computed");
        assert!((computed - 50.0).abs() < 1e-6, "got {computed}");
    }

    #[test]
    fn tab_switch_clears_trace_area_and_palette() {
        let mut app = StencilApp::new(None);
        app.panels.trace.picking = true;
        app.panels.trace.area = Some([0.0, 0.0, 10.0, 10.0]);
        app.panels.trace.palette = vec![([255, 0, 0], true)];
        app.end_live_drafts();
        assert!(!app.panels.trace.picking);
        assert!(app.panels.trace.area.is_none());
        assert!(app.panels.trace.palette.is_empty());
        assert!(app.trace_preview.is_none());
    }

    #[test]
    fn outer_edge_mode_previews_filled_holes_in_solid_and_outline() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        // Dark hollow ring on white background (outer + inner hole).
        let pixels = Pixels::from_fn(24, 24, |x, y| {
            let outer = (3..21).contains(&x) && (3..21).contains(&y);
            let inner = (8..16).contains(&x) && (8..16).contains(&y);
            if outer && !inner {
                Pixel([0, 0, 0, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        let image = stencilcraft_raster::place(&pixels, "ring", 25.4).expect("placed");
        let (w, h) = (image.width_mm, image.height_mm);
        app.place_image(image);
        app.panels.trace.area = Some([0.0, 0.0, w, h]);
        app.panels.trace.outline_preview = true;
        app.panels.trace.mode = TraceMode::AllEdges;
        let ctx = egui::Context::default();

        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        let all_count = app.trace_preview.as_ref().unwrap().pieces[0].outlines[0]
            .1
            .len();
        assert_eq!(all_count, 2, "AllEdges previews outer and inner hole");

        app.panels.trace.mode = TraceMode::OuterEdge;
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        let outer_count = app.trace_preview.as_ref().unwrap().pieces[0].outlines[0]
            .1
            .len();
        assert_eq!(outer_count, 1, "OuterEdge previews filled outer contour");

        // Solid Fill mode also rebuilds cleanly with a mask texture for OuterEdge.
        app.panels.trace.outline_preview = false;
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        assert!(
            app.trace_preview.as_ref().unwrap().pieces[0].mask.is_some(),
            "OuterEdge Solid Fill builds mask preview"
        );
    }

    #[test]
    fn colour_source_builds_live_solid_and_outline_preview_and_updates_on_untick() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_fn(40, 24, |x, y| {
            // Hollow red ring on left, solid blue square on right, tiny red speck.
            let red_outer = (2..18).contains(&x) && (2..18).contains(&y);
            let red_inner = (6..14).contains(&x) && (6..14).contains(&y);
            let blue_sq = (24..36).contains(&x) && (6..18).contains(&y);
            let speck = x == 38 && y == 2;
            if (red_outer && !red_inner) || speck {
                Pixel([220, 30, 30, 255])
            } else if blue_sq {
                Pixel([30, 50, 220, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        let image = stencilcraft_raster::place(&pixels, "multi", 25.4).expect("placed");
        let (w, h) = (image.width_mm, image.height_mm);
        app.place_image(image);
        app.panels.trace.area = Some([0.0, 0.0, w, h]);
        app.panels.trace.by_colour = true;
        app.panels.trace.colour_count = 3.0;
        app.find_trace_colours();
        assert_eq!(app.panels.trace.palette.len(), 3);
        let ctx = egui::Context::default();

        // Solid Fill preview paints a texture for ticked colours.
        app.panels.trace.outline_preview = false;
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        assert!(app.trace_preview.as_ref().unwrap().pieces[0].mask.is_some());
        assert_eq!(app.trace_preview.as_ref().unwrap().colour_layers, 2);

        // Outline preview paints one group per ticked colour, respecting Despeckle and OuterEdge.
        app.panels.trace.outline_preview = true;
        app.panels.trace.despeckle = 4.0;
        app.panels.trace.mode = TraceMode::AllEdges;
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        let groups_all = &app.trace_preview.as_ref().unwrap().pieces[0].outlines;
        assert_eq!(groups_all.len(), 2, "red and blue ticked groups");
        let total_all: usize = groups_all.iter().map(|(_, paths)| paths.len()).sum();
        assert_eq!(total_all, 3, "red outer + red hole + blue square");

        app.panels.trace.mode = TraceMode::OuterEdge;
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        let total_outer: usize = app.trace_preview.as_ref().unwrap().pieces[0]
            .outlines
            .iter()
            .map(|(_, paths)| paths.len())
            .sum();
        assert_eq!(total_outer, 2, "red outer + blue square (hole filled)");

        // Combine all ticked colours into one single layer updates preview live.
        app.panels.trace.combine_colours = true;
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        assert_eq!(app.trace_preview.as_ref().unwrap().colour_layers, 1);
        app.panels.trace.combine_colours = false;

        // Unticking every colour clears outlines in Outline view and keeps the dimming veil
        // texture in Solid Fill view.
        for (_, on) in &mut app.panels.trace.palette {
            *on = false;
        }
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        assert!(
            app.trace_preview.as_ref().unwrap().pieces[0]
                .outlines
                .is_empty()
        );
        app.panels.trace.outline_preview = false;
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        assert!(app.trace_preview.as_ref().unwrap().pieces[0].mask.is_some());
        assert_eq!(app.trace_preview.as_ref().unwrap().colour_layers, 0);
    }

    #[test]
    fn find_trace_colours_unticks_dark_blue_background() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let bg = [8, 20, 48];
        let logo_blue = [28, 66, 128];
        let accent = [230, 190, 40];
        let pixels = Pixels::from_fn(40, 40, |x, y| {
            let rgb = if (8..22).contains(&x) && (8..32).contains(&y) {
                logo_blue
            } else if (24..34).contains(&x) && (12..28).contains(&y) {
                accent
            } else {
                bg
            };
            Pixel([rgb[0], rgb[1], rgb[2], 255])
        });
        let image = stencilcraft_raster::place(&pixels, "navy", 25.4).expect("placed");
        let (w, h) = (image.width_mm, image.height_mm);
        app.place_image(image);
        app.panels.trace.area = Some([0.0, 0.0, w, h]);
        app.panels.trace.colour_count = 6.0;
        app.find_trace_colours();
        assert_eq!(app.panels.trace.palette.len(), 3);
        let bg_entry = app
            .panels
            .trace
            .palette
            .iter()
            .find(|(c, _)| *c == bg)
            .expect("navy background detected");
        assert!(!bg_entry.1, "dark blue border background starts unticked");
        assert!(
            app.panels
                .trace
                .palette
                .iter()
                .filter(|(c, on)| *c != bg && *on)
                .count()
                == 2,
            "logo colours start ticked"
        );
    }

    #[test]
    fn full_image_accepts_valid_narrow_image_below_drag_minimum() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        use stencilcraft_geom::Vec2;
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_fn(3, 100, |_, _| Pixel([0, 0, 0, 255]));
        let image = stencilcraft_raster::place(&pixels, "narrow", 300.0).expect("placed");
        let b = image.bounds();
        assert!(b.x1 - b.x0 < MIN_AREA_MM, "fixture must be below drag min");
        let expected = [b.x0, b.y0, b.x1 - b.x0, b.y1 - b.y0];
        app.place_image(image);
        assert!(app.select_full_image_for_trace());
        assert_eq!(app.panels.trace.area, Some(expected));
        let moved = edit_area(expected, AreaGrab::Move, Vec2::new(5.0, 2.0));
        assert_eq!(
            moved,
            [
                expected[0] + 5.0,
                expected[1] + 2.0,
                expected[2],
                expected[3]
            ]
        );
        assert_eq!(
            edit_area(moved, AreaGrab::Edge(2), Vec2::new(0.0, -1.0)),
            [moved[0], moved[1], moved[2], moved[3] - 1.0]
        );
        assert_eq!(
            edit_area(moved, AreaGrab::Corner(2), Vec2::new(0.0, -1.0)),
            [moved[0], moved[1], moved[2], moved[3] - 1.0]
        );
    }

    #[test]
    fn multi_image_auto_threshold_uses_shared_otsu_and_handoff_preserves_masks() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let make_app = || {
            let mut app = StencilApp::new(None);
            let bw = Pixels::from_fn(20, 20, |x, _| {
                if x < 10 {
                    Pixel([0, 0, 0, 255])
                } else {
                    Pixel([255, 255, 255, 255])
                }
            });
            let mut img1 = stencilcraft_raster::place(&bw, "bw", 25.4).expect("placed");
            img1.x_mm = 0.0;
            img1.y_mm = 0.0;
            let mid = Pixels::from_fn(20, 20, |_, _| Pixel([120, 120, 120, 255]));
            let mut img2 = stencilcraft_raster::place(&mid, "uniform", 25.4).expect("placed");
            img2.x_mm = 25.0;
            img2.y_mm = 0.0;
            app.place_image(img1);
            app.place_image(img2);
            app.panels.trace.area = Some([0.0, 0.0, 45.0, 20.0]);
            app.panels.trace.threshold = 45.0;
            app.panels.trace.auto_threshold = true;
            app.panels.trace.outline_preview = true;
            app
        };

        let ctx = egui::Context::default();
        let mut app = make_app();
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        let preview_before = app.trace_preview.as_ref().expect("preview built");
        let computed = preview_before
            .computed_threshold
            .expect("pooled Otsu computes threshold");
        assert_eq!(preview_before.pieces.len(), 2);
        let outlines_before: Vec<_> = preview_before
            .pieces
            .iter()
            .map(|p| p.outlines.clone())
            .collect();

        let was_auto = app.panels.trace.auto_threshold;
        app.panels.trace.auto_threshold = false;
        apply_auto_toggle(&mut app.panels.trace, was_auto, Some(computed));
        assert_eq!(app.panels.trace.threshold, computed);
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        let outlines_after: Vec<_> = app
            .trace_preview
            .as_ref()
            .expect("preview rebuilt")
            .pieces
            .iter()
            .map(|p| p.outlines.clone())
            .collect();
        assert_eq!(
            outlines_before, outlines_after,
            "disabling Auto must preserve every image's preview identically"
        );

        let mut auto_commit = make_app();
        auto_commit.trace_area(TraceMode::AllEdges);
        let mut manual_commit = make_app();
        let was_auto = manual_commit.panels.trace.auto_threshold;
        manual_commit.panels.trace.auto_threshold = false;
        apply_auto_toggle(&mut manual_commit.panels.trace, was_auto, Some(computed));
        manual_commit.trace_area(TraceMode::AllEdges);
        let paths_of = |a: &StencilApp| -> Vec<String> {
            a.engine.doc.shapes().map(|s| s.path.to_svg()).collect()
        };
        assert_eq!(
            paths_of(&auto_commit),
            paths_of(&manual_commit),
            "committed traces match before and after disabling Auto"
        );
    }

    #[test]
    fn moving_or_resizing_trace_area_refreshes_or_clears_colour_palette() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let red_img_px = Pixels::from_fn(20, 20, |x, y| {
            if (4..16).contains(&x) && (4..16).contains(&y) {
                Pixel([220, 30, 30, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        let mut img1 = stencilcraft_raster::place(&red_img_px, "red", 25.4).expect("placed");
        img1.x_mm = 0.0;
        img1.y_mm = 0.0;
        let blue_img_px = Pixels::from_fn(20, 20, |x, y| {
            if (4..16).contains(&x) && (4..16).contains(&y) {
                Pixel([30, 50, 220, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        let mut img2 = stencilcraft_raster::place(&blue_img_px, "blue", 25.4).expect("placed");
        img2.x_mm = 30.0;
        img2.y_mm = 0.0;
        app.place_image(img1);
        app.place_image(img2);

        app.panels.trace.by_colour = true;
        app.panels.trace.colour_count = 2.0;
        app.panels.trace.area = Some([0.0, 0.0, 20.0, 20.0]);
        app.find_trace_colours();
        assert!(
            app.panels
                .trace
                .palette
                .iter()
                .any(|(c, _)| c[0] > 150 && c[2] < 100)
        );

        app.panels.trace.area = Some([30.0, 0.0, 20.0, 20.0]);
        app.finish_trace_area_edit([0.0, 0.0, 20.0, 20.0], [30.0, 0.0, 20.0, 20.0]);
        assert!(
            app.panels
                .trace
                .palette
                .iter()
                .any(|(c, _)| c[2] > 150 && c[0] < 100),
            "palette refreshes to the blue image"
        );
        assert!(
            !app.panels
                .trace
                .palette
                .iter()
                .any(|(c, _)| c[0] > 150 && c[2] < 100),
            "stale red swatch is removed"
        );

        // No-op gesture release preserves manual ticks.
        let idx = app
            .panels
            .trace
            .palette
            .iter()
            .position(|(_, on)| *on)
            .expect("at least one ticked colour");
        app.panels.trace.palette[idx].1 = false;
        app.finish_trace_area_edit([30.0, 0.0, 20.0, 20.0], [30.0, 0.0, 20.0, 20.0]);
        assert!(!app.panels.trace.palette[idx].1);

        // Moving onto empty canvas clears the palette and background colour.
        app.panels.trace.area = Some([100.0, 0.0, 20.0, 20.0]);
        app.finish_trace_area_edit([30.0, 0.0, 20.0, 20.0], [100.0, 0.0, 20.0, 20.0]);
        assert!(app.panels.trace.palette.is_empty());
        assert!(app.panels.trace.background_colour.is_none());

        // Switching out of By Colour and moving the box clears stale swatches too.
        app.panels.trace.area = Some([0.0, 0.0, 20.0, 20.0]);
        app.find_trace_colours();
        assert!(!app.panels.trace.palette.is_empty());
        app.panels.trace.by_colour = false;
        app.panels.trace.area = Some([30.0, 0.0, 20.0, 20.0]);
        app.finish_trace_area_edit([0.0, 0.0, 20.0, 20.0], [30.0, 0.0, 20.0, 20.0]);
        assert!(app.panels.trace.palette.is_empty());
        assert!(app.panels.trace.background_colour.is_none());
    }

    #[test]
    fn failed_trace_keeps_colour_palette_and_background() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_fn(20, 20, |x, y| {
            if (4..16).contains(&x) && (4..16).contains(&y) {
                Pixel([220, 30, 30, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        let image = stencilcraft_raster::place(&pixels, "bad", 25.4).expect("placed");
        let (w, h) = (image.width_mm, image.height_mm);
        app.place_image(image);
        app.panels.trace.area = Some([0.0, 0.0, w, h]);
        app.panels.trace.colour_count = 2.0;
        app.find_trace_colours();
        let saved_palette = app.panels.trace.palette.clone();
        let saved_bg = app.panels.trace.background_colour;
        assert!(!saved_palette.is_empty());
        assert!(saved_bg.is_some());

        app.engine.doc.images[0].png_base64 = std::sync::Arc::from("invalid");
        app.trace_area(TraceMode::AllEdges);
        assert!(app.panels.trace.area.is_none());
        assert_eq!(app.panels.trace.palette, saved_palette);
        assert_eq!(app.panels.trace.background_colour, saved_bg);

        app.panels.trace.area = Some([0.0, 0.0, w, h]);
        app.trace_by_colour();
        assert!(app.panels.trace.area.is_none());
        assert_eq!(app.panels.trace.palette, saved_palette);
        assert_eq!(app.panels.trace.background_colour, saved_bg);
    }

    #[test]
    fn stale_preview_suppresses_computed_threshold_when_options_change() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_fn(20, 20, |x, _| {
            if x < 10 {
                Pixel([0, 0, 0, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        let image = stencilcraft_raster::place(&pixels, "bw", 25.4).expect("placed");
        let (w, h) = (image.width_mm, image.height_mm);
        app.place_image(image);
        app.panels.trace.area = Some([0.0, 0.0, w, h]);
        app.panels.trace.source = TraceSource::Brightness;
        app.panels.trace.auto_threshold = true;
        app.panels.trace.threshold = 33.0;
        let ctx = egui::Context::default();
        app.refresh_trace_preview(&ctx, egui::Color32::YELLOW);
        assert!(
            app.fresh_trace_preview()
                .and_then(|p| p.computed_threshold)
                .is_some()
        );

        app.panels.trace.source = TraceSource::Edges;
        assert!(
            app.fresh_trace_preview().is_none(),
            "changing source invalidates the cached preview"
        );
        let was_auto = app.panels.trace.auto_threshold;
        let computed = app.fresh_trace_preview().and_then(|p| p.computed_threshold);
        app.panels.trace.auto_threshold = false;
        apply_auto_toggle(&mut app.panels.trace, was_auto, computed);
        assert_eq!(
            app.panels.trace.threshold, 33.0,
            "stale Otsu threshold must not overwrite manual threshold"
        );
    }

    #[test]
    fn partial_multi_image_failure_preserves_first_error_status() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_fn(20, 20, |x, y| {
            if (4..16).contains(&x) && (4..16).contains(&y) {
                Pixel([220, 30, 30, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        let mut img1 = stencilcraft_raster::place(&pixels, "first", 25.4).expect("placed");
        img1.x_mm = 0.0;
        img1.y_mm = 0.0;
        let mut img2 = stencilcraft_raster::place(&pixels, "second", 25.4).expect("placed");
        img2.x_mm = 25.0;
        img2.y_mm = 0.0;
        app.place_image(img1);
        app.place_image(img2);

        let area = [0.0, 0.0, 45.0, 20.0];
        app.panels.trace.area = Some(area);
        app.panels.trace.colour_count = 2.0;
        app.find_trace_colours();
        let saved_palette = app.panels.trace.palette.clone();
        let saved_bg = app.panels.trace.background_colour;
        assert!(!saved_palette.is_empty());
        assert!(saved_bg.is_some());

        // Seed an existing selection from image 2 alone so we can verify the first successful
        // image after a failed image replaces the selection rather than appending to it.
        app.panels.trace.area = Some([25.0, 0.0, 20.0, 20.0]);
        app.trace_area(TraceMode::AllEdges);
        let prior_id = app.selected_shapes[0];

        app.engine.doc.images[0].png_base64 = std::sync::Arc::from("invalid");
        app.panels.trace.area = Some(area);
        app.panels.trace.palette = saved_palette.clone();
        app.panels.trace.background_colour = saved_bg;
        let before_single = app.engine.doc.shapes().count();
        app.trace_area(TraceMode::AllEdges);
        let after_single = app.engine.doc.shapes().count();
        assert!(after_single > before_single, "second image still traces");
        assert!(!app.selected_shapes.is_empty());
        assert!(
            !app.selected_shapes.contains(&prior_id),
            "first successful image replaces the prior selection"
        );
        assert!(!app.status.is_empty() && app.status != "traced");
        assert!(app.panels.trace.area.is_none());
        assert_eq!(app.panels.trace.palette, saved_palette);
        assert_eq!(app.panels.trace.background_colour, saved_bg);

        let prior_colour_id = app.selected_shapes[0];
        app.panels.trace.area = Some(area);
        app.trace_by_colour();
        assert!(
            app.engine.doc.shapes().count() > after_single,
            "second image still traces by colour"
        );
        assert!(!app.selected_shapes.is_empty());
        assert!(
            !app.selected_shapes.contains(&prior_colour_id),
            "first successful colour trace replaces the prior selection"
        );
        assert!(!app.status.is_empty() && app.status != "traced by colour");
        assert!(app.panels.trace.area.is_none());
        assert_eq!(app.panels.trace.palette, saved_palette);
        assert_eq!(app.panels.trace.background_colour, saved_bg);

        // Two images failing with distinct errors must preserve the first image's error.
        let id1 = app.engine.doc.images[0].id;
        let id2 = app.engine.doc.images[1].id;
        app.engine.doc.images[0].png_base64 = std::sync::Arc::from("!!!");
        app.engine.doc.images[1].png_base64 = std::sync::Arc::from("AAAA");
        let options = app.panels.trace.options(TraceMode::AllEdges);
        assert!(!app.try_run_adding(
            Command::ImageTrace {
                id: id1,
                options,
                style: stencilcraft_doc::CutStyle::Cut,
                area: Some(area),
                compound: true,
            },
            false,
            "traced",
        ));
        let err1 = app.status.clone();
        assert!(!app.try_run_adding(
            Command::ImageTrace {
                id: id2,
                options,
                style: stencilcraft_doc::CutStyle::Cut,
                area: Some(area),
                compound: true,
            },
            false,
            "traced",
        ));
        let err2 = app.status.clone();
        assert_ne!(err1, err2, "fixture must produce two distinct errors");

        app.panels.trace.area = Some(area);
        app.trace_area(TraceMode::AllEdges);
        assert_eq!(app.status, err1, "trace_area keeps first image error");

        let colours: Vec<String> = app
            .panels
            .trace
            .palette
            .iter()
            .filter(|(_, on)| *on)
            .map(|(c, _)| stencilcraft_raster::hex(*c))
            .collect();
        let ignore: Vec<String> = app
            .panels
            .trace
            .palette
            .iter()
            .filter(|(_, on)| !*on)
            .map(|(c, _)| stencilcraft_raster::hex(*c))
            .collect();
        let colour_options = app.panels.trace.colour_options();
        let merge = app.panels.trace.colour_merge_settings();
        assert!(!app.try_run_adding(
            Command::ImageTraceColours {
                id: id1,
                colours: colours.clone(),
                ignore: ignore.clone(),
                options: colour_options,
                area: Some(area),
                merge,
            },
            false,
            "traced by colour",
        ));
        let colour_err1 = app.status.clone();
        assert!(!app.try_run_adding(
            Command::ImageTraceColours {
                id: id2,
                colours,
                ignore,
                options: colour_options,
                area: Some(area),
                merge,
            },
            false,
            "traced by colour",
        ));
        let colour_err2 = app.status.clone();
        assert_ne!(
            colour_err1, colour_err2,
            "colour fixture must produce two distinct errors"
        );

        app.panels.trace.area = Some(area);
        app.trace_by_colour();
        assert_eq!(
            app.status, colour_err1,
            "trace_by_colour keeps first image error"
        );
    }
}
