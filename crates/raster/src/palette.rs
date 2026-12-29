//! Trace by Colour: the image's main colours (5-bit histogram with perceptual Oklab merging
//! and k-means refinement) and, for each, an owner index so each colour traces into its own
//! layer and every opaque pixel belongs to exactly one colour.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::{RasterError, RgbaImage, bad};
use craft_raster_codecs::common::Pixel;

/// Options controlling how adjacent or ticked colours are merged into cut layers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColourMerge {
    /// Perceptual Oklab step tolerance (0-100 %) for merging 4-connected touching ticked
    /// colours via single-linkage (0 = none; 100 = merge all touching ticked colours).
    pub tolerance: f64,
    /// Combine every ticked colour into one single mask and layer even when disconnected.
    pub combine_all: bool,
}

/// Most colours a palette has.
pub const MAX_COLOURS: usize = 16;
/// Pixels sampled for the palette (larger images are strided).
const MAX_SAMPLES: usize = 250_000;
/// Pixels at least this transparent are background and belong to no colour.
const OPAQUE: u8 = 128;

/// Two histogram buckets or converged centroids closer than this squared Oklab distance
/// are treated as the same colour (suppressing minor noise and compression jitter).
const MERGE_OKLAB_DIST_SQ: f32 = 0.035 * 0.035;
/// First-pass minimum perceptual separation between distinct palette colours.
const MIN_OKLAB_DIST_SQ: f32 = 0.055 * 0.055;
/// Second-pass minimum separation when the user asked for more colours than pass 1 found.
const SUBTLE_OKLAB_DIST_SQ: f32 = 0.036 * 0.036;
/// First-pass minimum share of opaque samples, in per-mille (0.3 %): keeps small logo
/// accents while ignoring thin anti-aliased edge bands.
const MIN_SHARE_PER_MILLE: u64 = 3;
/// Second-pass minimum share of opaque samples, in per-mille (0.8 %): admits close shades
/// only when they cover a solid region.
const SUBTLE_SHARE_PER_MILLE: u64 = 8;
/// Weighted k-means passes over merged buckets.
const BUCKET_REFINE_PASSES: usize = 4;
/// Exact k-means passes over sampled pixels.
const SAMPLE_REFINE_PASSES: usize = 2;

/// Number of 5-bit-per-channel RGB buckets (`32 * 32 * 32`).
const HIST_BUCKETS: usize = 1 << 15;

fn srgb_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

/// Convert an sRGB triplet to perceptual Oklab `(L, a, b)` coordinates.
fn srgb_to_oklab(rgb: [u8; 3]) -> [f32; 3] {
    let lut = srgb_lut();
    let r = lut[usize::from(rgb[0])];
    let g = lut[usize::from(rgb[1])];
    let b = lut[usize::from(rgb[2])];
    let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b;
    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();
    [
        0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
        1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
        0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
    ]
}

fn oklab_dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dl = a[0] - b[0];
    let da = a[1] - b[1];
    let db = a[2] - b[2];
    dl * dl + da * da + db * db
}

fn nearest_oklab(target: [f32; 3], centres: &[[f32; 3]]) -> Option<usize> {
    centres
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| oklab_dist_sq(target, **a).total_cmp(&oklab_dist_sq(target, **b)))
        .map(|(i, _)| i)
}

#[derive(Clone, Copy)]
struct Bucket {
    count: u64,
    sum: [u64; 3],
    rgb: [u8; 3],
    lab: [f32; 3],
}

fn mean_rgb(sum: [u64; 3], count: u64) -> [u8; 3] {
    if count == 0 {
        return [0, 0, 0];
    }
    sum.map(|s| u8::try_from(s / count).unwrap_or(u8::MAX))
}

/// Up to `count` (1-16) main colours of the opaque pixels, darkest first: a 5-bit-per-channel
/// histogram merged and refined with k-means in perceptual Oklab space so close shades (such
/// as dark blues on a dark blue background) remain distinguishable. Deterministic; fewer when
/// the image has fewer distinct colours.
pub fn palette(pixels: &RgbaImage, count: usize) -> Result<Vec<[u8; 3]>, RasterError> {
    if !(1..=MAX_COLOURS).contains(&count) {
        return Err(bad(format!("palette: 1 to {MAX_COLOURS} colours")));
    }
    let total = pixels.pixels().len();
    let stride = total.div_ceil(MAX_SAMPLES).max(1);
    let samples: Vec<[u8; 3]> = pixels
        .pixels()
        .step_by(stride)
        .filter(|p| p.0[3] >= OPAQUE)
        .map(|p| [p.0[0], p.0[1], p.0[2]])
        .collect();
    if samples.is_empty() {
        return Ok(Vec::new());
    }
    // 5 bits per channel (32 levels each, step 8): 32 768 buckets.
    let mut buckets = vec![(0_u32, [0_u32; 3]); HIST_BUCKETS];
    for p in &samples {
        let index =
            (usize::from(p[0] >> 3) << 10) | (usize::from(p[1] >> 3) << 5) | usize::from(p[2] >> 3);
        if let Some((n, sum)) = buckets.get_mut(index) {
            *n = n.saturating_add(1);
            for (s, v) in sum.iter_mut().zip(p) {
                *s = s.saturating_add(u32::from(*v));
            }
        }
    }
    let mut ranked: Vec<Bucket> = buckets
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, sum)| {
            let count = u64::from(n);
            let sum = sum.map(u64::from);
            let rgb = mean_rgb(sum, count);
            Bucket {
                count,
                sum,
                rgb,
                lab: srgb_to_oklab(rgb),
            }
        })
        .collect();
    // Most common first; ties by RGB for deterministic order.
    ranked.sort_by(|a, b| b.count.cmp(&a.count).then(a.rgb.cmp(&b.rgb)));

    // Merge adjacent noisy histogram buckets into weighted candidates in Oklab.
    let mut merged: Vec<Bucket> = Vec::new();
    for b in ranked {
        if let Some(target) = merged
            .iter_mut()
            .find(|m| oklab_dist_sq(m.lab, b.lab) < MERGE_OKLAB_DIST_SQ)
        {
            target.count = target.count.saturating_add(b.count);
            for (ts, bs) in target.sum.iter_mut().zip(b.sum) {
                *ts = ts.saturating_add(bs);
            }
            target.rgb = mean_rgb(target.sum, target.count);
            target.lab = srgb_to_oklab(target.rgb);
        } else {
            merged.push(b);
        }
    }
    merged.sort_by(|a, b| b.count.cmp(&a.count).then(a.rgb.cmp(&b.rgb)));

    let sampled = u64::try_from(samples.len()).unwrap_or(u64::MAX);
    let mut colours: Vec<[u8; 3]> = Vec::with_capacity(count);
    let mut labs: Vec<[f32; 3]> = Vec::with_capacity(count);
    let mut used = vec![false; merged.len()];

    // Two-pass selection: primary colours first, then subtle close shades if slots remain.
    for (min_share, min_dist_sq) in [
        (MIN_SHARE_PER_MILLE, MIN_OKLAB_DIST_SQ),
        (SUBTLE_SHARE_PER_MILLE, SUBTLE_OKLAB_DIST_SQ),
    ] {
        for (idx, candidate) in merged.iter().enumerate() {
            if colours.len() == count {
                break;
            }
            if used[idx] {
                continue;
            }
            if !colours.is_empty()
                && candidate.count.saturating_mul(1000) < sampled.saturating_mul(min_share)
            {
                break;
            }
            if labs
                .iter()
                .all(|existing| oklab_dist_sq(*existing, candidate.lab) >= min_dist_sq)
            {
                colours.push(candidate.rgb);
                labs.push(candidate.lab);
                used[idx] = true;
            }
        }
    }

    // Weighted k-means refinement over merged buckets (fast), then exact passes over samples.
    for _ in 0..BUCKET_REFINE_PASSES {
        let mut sums = vec![(0_u64, [0_u64; 3]); colours.len()];
        for b in &merged {
            if let Some(i) = nearest_oklab(b.lab, &labs)
                && let Some((n, sum)) = sums.get_mut(i)
            {
                *n = n.saturating_add(b.count);
                for (s, bs) in sum.iter_mut().zip(b.sum) {
                    *s = s.saturating_add(bs);
                }
            }
        }
        for ((rgb, lab), (n, sum)) in colours.iter_mut().zip(&mut labs).zip(&sums) {
            if *n > 0 {
                *rgb = mean_rgb(*sum, *n);
                *lab = srgb_to_oklab(*rgb);
            }
        }
    }
    let mut sample_counts = vec![0_u64; colours.len()];
    for _ in 0..SAMPLE_REFINE_PASSES {
        let mut sums = vec![(0_u64, [0_u64; 3]); colours.len()];
        for p in &samples {
            let lab = srgb_to_oklab(*p);
            if let Some(i) = nearest_oklab(lab, &labs)
                && let Some((n, sum)) = sums.get_mut(i)
            {
                *n = n.saturating_add(1);
                for (s, v) in sum.iter_mut().zip(p) {
                    *s = s.saturating_add(u64::from(*v));
                }
            }
        }
        for (((rgb, lab), cnt), (n, sum)) in colours
            .iter_mut()
            .zip(&mut labs)
            .zip(&mut sample_counts)
            .zip(&sums)
        {
            *cnt = *n;
            if *n > 0 {
                *rgb = mean_rgb(*sum, *n);
                *lab = srgb_to_oklab(*rgb);
            }
        }
    }

    // Drop empty clusters and merge pairs that converged below MERGE_OKLAB_DIST_SQ, keeping
    // the higher-count centroid.
    let mut refined: Vec<(u64, [u8; 3], [f32; 3])> = colours
        .into_iter()
        .zip(labs)
        .zip(sample_counts)
        .filter(|(_, cnt)| *cnt > 0)
        .map(|((rgb, lab), cnt)| (cnt, rgb, lab))
        .collect();
    refined.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut final_colours: Vec<([u8; 3], [f32; 3])> = Vec::with_capacity(refined.len());
    for (_, rgb, lab) in refined {
        if final_colours
            .iter()
            .all(|(_, existing)| oklab_dist_sq(*existing, lab) >= MERGE_OKLAB_DIST_SQ)
        {
            final_colours.push((rgb, lab));
        }
    }
    // Sort darkest to lightest by perceptual luminance L (tie-break by RGB).
    final_colours.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]).then(a.0.cmp(&b.0)));
    let mut out: Vec<[u8; 3]> = final_colours.into_iter().map(|(rgb, _)| rgb).collect();
    out.dedup();
    Ok(out)
}

/// Assign each pixel to the index of its nearest colour in `colours` using perceptual Oklab
/// distance, or `None` when the pixel is transparent (`alpha < 128`).
pub fn colour_owners(
    pixels: &RgbaImage,
    colours: &[[u8; 3]],
) -> Result<Vec<Option<u8>>, RasterError> {
    if colours.is_empty() || colours.len() > MAX_COLOURS {
        return Err(bad(format!("colour owners: 1 to {MAX_COLOURS} colours")));
    }
    let labs: Vec<[f32; 3]> = colours.iter().copied().map(srgb_to_oklab).collect();
    let mut owners = Vec::with_capacity(pixels.pixels().len());
    let mut last: Option<([u8; 3], Option<u8>)> = None;
    for p in pixels.pixels() {
        if p.0[3] < OPAQUE {
            owners.push(None);
            continue;
        }
        let rgb = [p.0[0], p.0[1], p.0[2]];
        if let Some((prev_rgb, prev_owner)) = last
            && prev_rgb == rgb
        {
            owners.push(prev_owner);
            continue;
        }
        let owner = nearest_oklab(srgb_to_oklab(rgb), &labs).and_then(|i| u8::try_from(i).ok());
        last = Some((rgb, owner));
        owners.push(owner);
    }
    Ok(owners)
}

/// Return the palette index dominating the image's 1-pixel border when at least half of
/// opaque border pixels map to that colour in Oklab. Useful for auto-unticking solid dark or
/// light backgrounds.
pub fn border_background_index(pixels: &RgbaImage, colours: &[[u8; 3]]) -> Option<usize> {
    let (w, h) = pixels.dimensions();
    if w == 0 || h == 0 || colours.is_empty() || colours.len() > MAX_COLOURS {
        return None;
    }
    let labs: Vec<[f32; 3]> = colours.iter().copied().map(srgb_to_oklab).collect();
    let mut counts = vec![0_u64; colours.len()];
    let mut total = 0_u64;
    let mut visit = |x: u32, y: u32| {
        if let Some(p) = pixels.get_pixel_checked(x, y)
            && p.0[3] >= OPAQUE
        {
            let lab = srgb_to_oklab([p.0[0], p.0[1], p.0[2]]);
            if let Some(i) = nearest_oklab(lab, &labs) {
                counts[i] = counts[i].saturating_add(1);
                total = total.saturating_add(1);
            }
        }
    };
    for x in 0..w {
        visit(x, 0);
        if h > 1 {
            visit(x, h - 1);
        }
    }
    if h > 2 {
        for y in 1..h - 1 {
            visit(0, y);
            if w > 1 {
                visit(w - 1, y);
            }
        }
    }
    if total == 0 {
        return None;
    }
    counts
        .into_iter()
        .enumerate()
        .max_by_key(|(_, c)| *c)
        .and_then(|(i, c)| (c.saturating_mul(2) >= total).then_some(i))
}

/// One mask per colour of `colours`: black where the opaque pixel is nearest that colour,
/// white elsewhere, ready for the brightness trace.
pub fn colour_masks(
    pixels: &RgbaImage,
    colours: &[[u8; 3]],
) -> Result<Vec<RgbaImage>, RasterError> {
    if colours.is_empty() || colours.len() > MAX_COLOURS {
        return Err(bad(format!("colour masks: 1 to {MAX_COLOURS} colours")));
    }
    let owners = colour_owners(pixels, colours)?;
    let (w, h) = pixels.dimensions();
    let white = Pixel([255, 255, 255, 255]);
    let black = Pixel([0, 0, 0, 255]);
    let mut masks = vec![RgbaImage::from_pixel(w, h, white); colours.len()];
    let uw = w as usize;
    if uw == 0 {
        return Ok(masks);
    }
    for (idx, owner) in owners.into_iter().enumerate() {
        if let Some(owner) = owner
            && let Some(mask) = masks.get_mut(usize::from(owner))
            && let (Ok(x), Ok(y)) = (u32::try_from(idx % uw), u32::try_from(idx / uw))
            && let Some(slot) = mask.get_pixel_mut_checked(x, y)
        {
            *slot = black;
        }
    }
    Ok(masks)
}

/// Upload cleanup's Reduce Colours: every opaque pixel set to the nearest of the image's
/// `count` (1-16) main colours ([`palette`]), its alpha kept; transparent pixels stay.
pub fn reduce_colours(pixels: &RgbaImage, count: usize) -> Result<RgbaImage, RasterError> {
    let colours = palette(pixels, count)?;
    let mut out = pixels.clone();
    if colours.is_empty() {
        return Ok(out);
    }
    let owners = colour_owners(pixels, &colours)?;
    for (p, owner) in out.pixels_mut().zip(owners) {
        if let Some(i) = owner
            && let Some(c) = colours.get(usize::from(i))
        {
            p.0 = [c[0], c[1], c[2], p.0[3]];
        }
    }
    Ok(out)
}

/// A representative RGB colour paired with its row-major binary mask.
pub type ColourMaskGroup = ([u8; 3], Vec<bool>);

/// Merge ticked colour masks according to `merge`: either keep each ticked colour separate,
/// merge touching ticked colours whose Oklab step is within `merge.tolerance` % (single-linkage
/// so multi-band gradients collapse cleanly without absorbing contrasting neighbours), or combine
/// every ticked colour into one mask when `merge.combine_all` is set.
///
/// `all` places ticked colours first (`0..ticked_count`) followed by ignored colours.
pub fn merged_colour_masks(
    owners: &[Option<u8>],
    dims: (u32, u32),
    all: &[[u8; 3]],
    ticked_count: usize,
    merge: ColourMerge,
) -> Result<Vec<ColourMaskGroup>, RasterError> {
    if !(merge.tolerance.is_finite() && (0.0..=100.0).contains(&merge.tolerance)) {
        return Err(bad(format!(
            "colour merge: tolerance {} is outside 0-100",
            merge.tolerance
        )));
    }
    if all.len() > MAX_COLOURS || ticked_count > all.len() {
        return Err(bad(format!("colour merge: at most {MAX_COLOURS} colours")));
    }
    let (w, h) = (dims.0 as usize, dims.1 as usize);
    let Some(expected) = w.checked_mul(h) else {
        return Err(bad("colour merge: mask dimensions overflow"));
    };
    if owners.len() != expected {
        return Err(bad("colour merge: owner length does not match dimensions"));
    }
    if ticked_count == 0 || w == 0 || h == 0 {
        return Ok(Vec::new());
    }
    let mut counts = [0_u64; MAX_COLOURS];
    for &owner in owners {
        if let Some(i) = owner {
            let idx = usize::from(i);
            if idx < ticked_count {
                counts[idx] = counts[idx].saturating_add(1);
            }
        }
    }
    let weighted_rgb = |indices: &[usize]| -> [u8; 3] {
        if let [only] = indices {
            return all[*only];
        }
        let mut total = 0_u64;
        let mut sum = [0_u64; 3];
        for &idx in indices {
            let c = counts[idx];
            total = total.saturating_add(c);
            for (s, v) in sum.iter_mut().zip(all[idx]) {
                *s = s.saturating_add(u64::from(v).saturating_mul(c));
            }
        }
        if total == 0 {
            let n = indices.len() as u64;
            let mut simple = [0_u64; 3];
            for &idx in indices {
                for (s, v) in simple.iter_mut().zip(all[idx]) {
                    *s = s.saturating_add(u64::from(v));
                }
            }
            return mean_rgb(simple, n);
        }
        mean_rgb(sum, total)
    };
    if merge.combine_all {
        let indices: Vec<usize> = (0..ticked_count).collect();
        let mask: Vec<bool> = owners
            .iter()
            .map(|&o| o.is_some_and(|idx| usize::from(idx) < ticked_count))
            .collect();
        if !mask.iter().any(|&on| on) {
            return Ok(Vec::new());
        }
        return Ok(vec![(weighted_rgb(&indices), mask)]);
    }
    if merge.tolerance <= 0.0 {
        let mut groups = Vec::with_capacity(ticked_count);
        for (idx, &rgb) in all.iter().take(ticked_count).enumerate() {
            if counts[idx] == 0 {
                continue;
            }
            let Ok(owner_idx) = u8::try_from(idx) else {
                continue;
            };
            let mask: Vec<bool> = owners.iter().map(|&o| o == Some(owner_idx)).collect();
            groups.push((rgb, mask));
        }
        return Ok(groups);
    }
    // Find 4-connected adjacency between ticked colour indices.
    let mut touching = [false; MAX_COLOURS * MAX_COLOURS];
    let mut mark_pair = |a: Option<u8>, b: Option<u8>| {
        if let (Some(ai), Some(bi)) = (a, b) {
            let (au, bu) = (usize::from(ai), usize::from(bi));
            if au != bu && au < ticked_count && bu < ticked_count {
                touching[au * MAX_COLOURS + bu] = true;
                touching[bu * MAX_COLOURS + au] = true;
            }
        }
    };
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let cur = owners[row + x];
            if x + 1 < w {
                mark_pair(cur, owners[row + x + 1]);
            }
            if y + 1 < h {
                mark_pair(cur, owners[row + w + x]);
            }
        }
    }
    // Union-Find over ticked colour indices (single-linkage along touching pairs).
    let mut parent: [usize; MAX_COLOURS] = std::array::from_fn(|i| i);
    let find = |parent: &mut [usize; MAX_COLOURS], mut x: usize| -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    };
    let labs: Vec<[f32; 3]> = all
        .iter()
        .take(ticked_count)
        .copied()
        .map(srgb_to_oklab)
        .collect();
    let merge_all_touching = merge.tolerance >= 100.0;
    let max_dist = 0.02_f32 + 0.43_f32 * (merge.tolerance as f32 / 100.0);
    let max_dist_sq = max_dist * max_dist;
    for a in 0..ticked_count {
        for b in (a + 1)..ticked_count {
            if !touching[a * MAX_COLOURS + b] {
                continue;
            }
            if !merge_all_touching && oklab_dist_sq(labs[a], labs[b]) > max_dist_sq {
                continue;
            }
            let ra = find(&mut parent, a);
            let rb = find(&mut parent, b);
            if ra != rb {
                let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
                parent[hi] = lo;
            }
        }
    }
    let mut group_of = [usize::MAX; MAX_COLOURS];
    let mut group_id = [usize::MAX; MAX_COLOURS];
    let mut members: Vec<Vec<usize>> = Vec::new();
    for idx in 0..ticked_count {
        if counts[idx] == 0 {
            continue;
        }
        let root = find(&mut parent, idx);
        let pos = if group_id[root] == usize::MAX {
            let p = members.len();
            group_id[root] = p;
            members.push(Vec::new());
            p
        } else {
            group_id[root]
        };
        group_of[idx] = pos;
        members[pos].push(idx);
    }
    let mut groups = Vec::with_capacity(members.len());
    for (group_pos, indices) in members.into_iter().enumerate() {
        let mut mask = vec![false; expected];
        for (slot, &owner) in mask.iter_mut().zip(owners) {
            if let Some(o) = owner {
                let idx = usize::from(o);
                if idx < ticked_count && group_of[idx] == group_pos {
                    *slot = true;
                }
            }
        }
        groups.push((weighted_rgb(&indices), mask));
    }
    Ok(groups)
}

/// `#rrggbb` for a colour.
pub fn hex(colour: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", colour[0], colour[1], colour[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three_colours() -> RgbaImage {
        RgbaImage::from_fn(30, 10, |x, _| match x / 10 {
            0 => Pixel([200, 20, 20, 255]),
            1 => Pixel([20, 200, 20, 255]),
            _ => Pixel([20, 20, 200, 255]),
        })
    }

    #[test]
    fn palette_finds_the_colours_and_masks_partition_the_pixels() {
        let image = three_colours();
        let colours = palette(&image, 3).unwrap();
        assert_eq!(colours.len(), 3, "{colours:?}");
        assert!(colours.contains(&[200, 20, 20]));
        let masks = colour_masks(&image, &colours).unwrap();
        for (x, y, _) in image.enumerate_pixels() {
            let owners = masks.iter().filter(|m| m.get_pixel(x, y).0[0] == 0).count();
            assert_eq!(owners, 1, "each pixel in one mask");
        }
        // Anti-aliased edges between flat colours do not become colours.
        let soft = RgbaImage::from_fn(400, 10, |x, _| match x {
            0..=198 => Pixel([0, 0, 0, 255]),
            199 => Pixel([128, 128, 128, 255]),
            _ => Pixel([255, 255, 255, 255]),
        });
        let two = palette(&soft, 4).unwrap();
        assert_eq!(two.len(), 2, "{two:?}");
        // Reduce Colours: a noisy two-colour image comes back as exactly two colours.
        let noisy = RgbaImage::from_fn(40, 10, |x, y| {
            let n = u8::try_from((x * 7 + y * 13) % 9).unwrap_or(0);
            if x < 20 {
                Pixel([200 + n, 10, 10, 255])
            } else {
                Pixel([10, 10 + n, 200, 255])
            }
        });
        let reduced = reduce_colours(&noisy, 2).unwrap();
        let mut seen: Vec<[u8; 4]> = reduced.pixels().map(|p| p.0).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 2, "{seen:?}");
        // Asking for more colours than there are gives what there is.
        assert_eq!(palette(&image, 8).unwrap().len(), 3);
        assert!(palette(&image, 0).is_err());
        assert!(colour_masks(&image, &[]).is_err());
        assert_eq!(hex([255, 0, 16]), "#ff0010");
        // Transparent pixels are no colour.
        let clear = RgbaImage::from_pixel(4, 4, Pixel([0, 0, 0, 0]));
        assert!(palette(&clear, 2).unwrap().is_empty());
    }

    #[test]
    fn palette_separates_dark_blue_shades_on_dark_blue_background() {
        let bg = [8, 20, 48];
        let shade_a = [16, 40, 84];
        let shade_b = [28, 66, 128];
        let shade_c = [47, 102, 176];
        let accent = [240, 180, 30];
        let img = RgbaImage::from_fn(100, 100, |x, y| {
            let rgb = if (10..40).contains(&x) && (10..40).contains(&y) {
                shade_a
            } else if (45..75).contains(&x) && (10..40).contains(&y) {
                shade_b
            } else if (20..60).contains(&x) && (50..80).contains(&y) {
                shade_c
            } else if (80..88).contains(&x) && (80..88).contains(&y) {
                accent
            } else {
                bg
            };
            Pixel([rgb[0], rgb[1], rgb[2], 255])
        });
        let found = palette(&img, 10).unwrap();
        assert_eq!(found.len(), 5, "expected all 5 distinct colours: {found:?}");
        for expected in [bg, shade_a, shade_b, shade_c, accent] {
            assert!(
                found.contains(&expected),
                "missing {expected:?} in {found:?}"
            );
        }
        let owners = colour_owners(&img, &found).unwrap();
        let owner_at = |x: usize, y: usize| owners[y * 100 + x];
        let unique: std::collections::BTreeSet<Option<u8>> =
            [(0, 0), (20, 20), (60, 20), (30, 60), (84, 84)]
                .into_iter()
                .map(|(x, y)| owner_at(x, y))
                .collect();
        assert_eq!(unique.len(), 5, "each region maps to its own colour");
    }

    #[test]
    fn border_background_index_detects_dark_and_white_backgrounds() {
        let dark_bg = [8, 20, 48];
        let fg = [220, 60, 40];
        let dark = RgbaImage::from_fn(20, 20, |x, y| {
            if (5..15).contains(&x) && (5..15).contains(&y) {
                Pixel([fg[0], fg[1], fg[2], 255])
            } else {
                Pixel([dark_bg[0], dark_bg[1], dark_bg[2], 255])
            }
        });
        let colours = [dark_bg, fg];
        assert_eq!(border_background_index(&dark, &colours), Some(0));

        let white_bg = [255, 255, 255];
        let light = RgbaImage::from_fn(20, 20, |x, y| {
            if (5..15).contains(&x) && (5..15).contains(&y) {
                Pixel([fg[0], fg[1], fg[2], 255])
            } else {
                Pixel([white_bg[0], white_bg[1], white_bg[2], 255])
            }
        });
        let light_colours = [fg, white_bg];
        assert_eq!(border_background_index(&light, &light_colours), Some(1));

        // Split evenly into 3 border colours: no single majority.
        let red = [220, 20, 20];
        let green = [20, 220, 20];
        let blue = [20, 20, 220];
        let split = RgbaImage::from_fn(30, 30, |x, _| {
            let c = match x / 10 {
                0 => red,
                1 => green,
                _ => blue,
            };
            Pixel([c[0], c[1], c[2], 255])
        });
        assert_eq!(border_background_index(&split, &[red, green, blue]), None);
    }

    #[test]
    fn merged_colour_masks_fuses_touching_gradient_bands_while_keeping_contrasting_colour_separate()
    {
        let bg = [8, 20, 48];
        let g0 = [16, 42, 88];
        let g1 = [28, 68, 130];
        let g2 = [46, 98, 170];
        let g3 = [72, 132, 205];
        let gold = [240, 190, 30];
        let all = [g0, g1, g2, g3, gold, bg];
        // 4 touching blue gradient bands on rows 2..10, touching gold block at x=40..50,
        // plus a disconnected gold pixel island at (55, 15).
        let img = RgbaImage::from_fn(60, 20, |x, y| {
            let rgb = if (2..10).contains(&y) && x < 40 {
                match x / 10 {
                    0 => g0,
                    1 => g1,
                    2 => g2,
                    _ => g3,
                }
            } else if ((2..10).contains(&y) && (40..50).contains(&x)) || (x == 55 && y == 15) {
                gold
            } else {
                bg
            };
            Pixel([rgb[0], rgb[1], rgb[2], 255])
        });
        let owners = colour_owners(&img, &all).unwrap();

        let separate =
            merged_colour_masks(&owners, (60, 20), &all, 5, ColourMerge::default()).unwrap();
        assert_eq!(
            separate.len(),
            5,
            "zero tolerance keeps all 5 ticked colours"
        );

        let gradient = merged_colour_masks(
            &owners,
            (60, 20),
            &all,
            5,
            ColourMerge {
                tolerance: 35.0,
                combine_all: false,
            },
        )
        .unwrap();
        assert_eq!(
            gradient.len(),
            2,
            "4 touching blue bands merge into 1 while contrasting gold stays separate"
        );
        assert!(gradient[0].1[5 * 60 + 5] && gradient[0].1[5 * 60 + 35]);
        assert!(!gradient[0].1[5 * 60 + 45]);
        assert!(gradient[1].1[5 * 60 + 45] && gradient[1].1[15 * 60 + 55]);

        let all_touching = merged_colour_masks(
            &owners,
            (60, 20),
            &all,
            5,
            ColourMerge {
                tolerance: 100.0,
                combine_all: false,
            },
        )
        .unwrap();
        assert_eq!(
            all_touching.len(),
            1,
            "100 % merges every touching ticked colour including gold touching blue"
        );

        let combined = merged_colour_masks(
            &owners,
            (60, 20),
            &all,
            5,
            ColourMerge {
                tolerance: 0.0,
                combine_all: true,
            },
        )
        .unwrap();
        assert_eq!(combined.len(), 1);
        assert!(combined[0].1[15 * 60 + 55], "disconnected island included");
    }
}
