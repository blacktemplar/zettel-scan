//! Rebuilds the rows of a receipt from OCR fragments.

use crate::{
    amount::{DecimalSeparator, TrailingAmount, trailing_amount},
    ocr::{BBox, OcrFragment, OcrResult},
};

/// A fragment belongs to a row if its vertical extent overlaps the row's by at least this share
/// of the smaller of its height and the median fragment height.
const MIN_ROW_OVERLAP: f32 = 0.5;

/// The largest skew tried, as vertical drift in median fragment heights across the image's width.
const MAX_SKEW: f32 = 1.5;

/// The step between the skews tried, in the unit of [`MAX_SKEW`].
const SKEW_STEP: f32 = 0.05;

/// One printed line of a receipt.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    text: String,
    fragments: Vec<OcrFragment>,
    bbox: BBox,
    min_confidence: Option<f32>,
}

impl Row {
    /// The fragments' texts, left to right, separated by as many spaces as fit in the gaps
    /// between them (at least one).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The row's fragments, left to right; never empty.
    pub fn fragments(&self) -> &[OcrFragment] {
        &self.fragments
    }

    /// The smallest box containing all fragments.
    pub fn bbox(&self) -> BBox {
        self.bbox
    }

    /// The lowest confidence of the fragments that have one; `None` if none has.
    pub fn min_confidence(&self) -> Option<f32> {
        self.min_confidence
    }

    /// The amount at the end of the row's text, see [`trailing_amount`].
    pub fn trailing_amount(&self, separator: DecimalSeparator) -> Option<TrailingAmount<'_>> {
        trailing_amount(&self.text, separator)
    }

    /// Builds a row of `fragments`; `None` if there are none.
    fn new(mut fragments: Vec<OcrFragment>) -> Option<Row> {
        fragments.sort_by(|a, b| a.bbox.x.total_cmp(&b.bbox.x));
        let bbox = fragments
            .iter()
            .map(|f| f.bbox)
            .reduce(|a, b| a.union(&b))?;
        let min_confidence = fragments
            .iter()
            .filter_map(|f| f.confidence)
            .reduce(f32::min);
        Some(Row {
            text: join(&fragments),
            fragments,
            bbox,
            min_confidence,
        })
    }
}

/// Groups `ocr`'s fragments into rows, top to bottom. Fragments with only whitespace are dropped,
/// the others' texts trimmed.
///
/// Fragments are in one row if their vertical extents overlap enough once the image's skew is
/// corrected; the skew is estimated from the fragments, up to a drift of about one and a half
/// lines across the image.
pub fn rebuild(ocr: &OcrResult) -> Vec<Row> {
    let fragments: Vec<OcrFragment> = ocr
        .fragments
        .iter()
        .filter(|f| !f.text.trim().is_empty())
        .map(|f| OcrFragment {
            text: f.text.trim().to_owned(),
            ..f.clone()
        })
        .collect();
    let Some(line_height) = median(fragments.iter().map(|f| f.bbox.h)) else {
        return Vec::new();
    };
    let skew = estimate_skew(&fragments, line_height);

    let mut fragments: Vec<(Extent, OcrFragment)> = fragments
        .into_iter()
        .map(|f| (Extent::deskewed(&f.bbox, skew), f))
        .collect();
    fragments.sort_by(|(a, _), (b, _)| a.center().total_cmp(&b.center()));

    let mut groups: Vec<(Extent, Vec<OcrFragment>)> = Vec::new();
    for (extent, fragment) in fragments {
        let min_overlap = MIN_ROW_OVERLAP * fragment.bbox.h.min(line_height);
        match groups.last_mut() {
            Some((row, members)) if row.overlap(&extent) >= min_overlap => {
                *row = row.union(&extent);
                members.push(fragment);
            }
            _ => groups.push((extent, vec![fragment])),
        }
    }
    groups
        .into_iter()
        .filter_map(|(_, members)| Row::new(members))
        .collect()
}

/// A vertical interval.
#[derive(Debug, Clone, Copy)]
struct Extent {
    top: f32,
    bottom: f32,
}

impl Extent {
    /// `bbox`'s vertical extent, moved by `-skew` per unit of `x` (at its center).
    fn deskewed(bbox: &BBox, skew: f32) -> Extent {
        let shift = skew * bbox.center_x();
        Extent {
            top: bbox.y - shift,
            bottom: bbox.bottom() - shift,
        }
    }

    fn center(&self) -> f32 {
        (self.top + self.bottom) / 2.0
    }

    /// The length of the intersection; negative if they are apart.
    fn overlap(&self, other: &Extent) -> f32 {
        self.bottom.min(other.bottom) - self.top.max(other.top)
    }

    fn union(&self, other: &Extent) -> Extent {
        Extent {
            top: self.top.min(other.top),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// Estimates the skew (vertical drift per unit of width) as the one under which the fragments'
/// centers line up best; ties go to the smaller skew.
fn estimate_skew(fragments: &[OcrFragment], line_height: f32) -> f32 {
    if line_height <= 0.0 {
        return 0.0;
    }
    // Small skews first, so that a tie keeps the smaller one.
    let steps = (MAX_SKEW / SKEW_STEP).round() as i32;
    let candidates = (0..=steps)
        .flat_map(|step| [step, -step])
        .map(|step| step as f32 * SKEW_STEP * line_height);

    let mut best = (0.0, f32::NEG_INFINITY);
    for skew in candidates {
        let score = alignment(fragments, skew, line_height);
        if score > best.1 {
            best = (skew, score);
        }
    }
    best.0
}

/// How well the fragments' centers line up under `skew`: every pair of centers closer than half
/// a line adds up to 1, the more the closer they are.
fn alignment(fragments: &[OcrFragment], skew: f32, line_height: f32) -> f32 {
    let reach = line_height / 2.0;
    let mut centers: Vec<f32> = fragments
        .iter()
        .map(|f| Extent::deskewed(&f.bbox, skew).center())
        .collect();
    centers.sort_by(f32::total_cmp);

    let mut score = 0.0;
    for (i, a) in centers.iter().enumerate() {
        for b in centers[i + 1..].iter().take_while(|b| *b - a < reach) {
            score += 1.0 - (b - a) / reach;
        }
    }
    score
}

/// Joins the texts of `fragments` (sorted by `x`), filling each gap with as many spaces as
/// characters of the fragments' average width would fit in it, at least one.
fn join(fragments: &[OcrFragment]) -> String {
    let chars: usize = fragments.iter().map(|f| f.text.chars().count()).sum();
    let width: f32 = fragments.iter().map(|f| f.bbox.w).sum();
    let char_width = width / chars.max(1) as f32;

    let mut text = String::new();
    let mut previous: Option<&BBox> = None;
    for fragment in fragments {
        if let Some(previous) = previous {
            let gap = fragment.bbox.x - previous.right();
            let spaces = if char_width > 0.0 {
                (gap / char_width).round() as usize
            } else {
                1
            };
            text.extend(std::iter::repeat_n(' ', spaces.max(1)));
        }
        text.push_str(&fragment.text);
        previous = Some(&fragment.bbox);
    }
    text
}

/// The median (the lower one of an even count); `None` if there are no values.
fn median(values: impl Iterator<Item = f32>) -> Option<f32> {
    let mut values: Vec<f32> = values.collect();
    values.sort_by(f32::total_cmp);
    values.get(values.len().saturating_sub(1) / 2).copied()
}

#[cfg(test)]
mod tests;
