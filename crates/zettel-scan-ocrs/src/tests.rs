use ocrs::TextChar;
use rten_imageproc::{Rect, RectF};
use rten_tensor::NdTensor;

use super::*;

// Fragments

/// A line of `text` at `top` and `left`, each character 10 pixels wide and 20 high.
fn line(text: &str, top: i32, left: i32) -> Option<TextLine> {
    let chars = text
        .chars()
        .zip(0..)
        .map(|(char, i)| TextChar {
            char,
            rect: Rect::from_tlhw(top, left + i * 10, 20, 10),
        })
        .collect();
    Some(TextLine::new(chars))
}

fn texts(fragments: &[OcrFragment]) -> Vec<&str> {
    fragments.iter().map(|f| f.text.as_str()).collect()
}

#[test]
fn gives_a_fragment_per_word() {
    let fragments = fragments(&[line("Milch 1,49", 0, 0)], 1000, 1000);

    assert_eq!(texts(&fragments), ["Milch", "1,49"]);
    assert!(fragments.iter().all(|f| f.confidence.is_none()));
}

#[test]
fn normalizes_the_boxes_to_the_image() {
    let fragments = fragments(&[line("SUMME", 300, 100)], 1000, 2000);

    assert_eq!(
        fragments[0].bbox,
        BBox {
            x: 0.1,
            y: 0.15,
            w: 0.05,
            h: 0.01
        }
    );
}

#[test]
fn skips_lines_without_text_and_of_one_character() {
    let fragments = fragments(&[None, line(".", 0, 0), line("BAR", 40, 0)], 1000, 1000);

    assert_eq!(texts(&fragments), ["BAR"]);
}

// Text region

/// A word box at `left`, `top`, 100 pixels wide and 30 high.
fn word_at(left: f32, top: f32) -> RectF {
    Rect::from_tlhw(top, left, 30.0, 100.0)
}

/// Word boxes of a receipt: 50 lines of three words from x 1000 to 2000, from y 500 down.
fn receipt_words() -> Vec<RectF> {
    (0..50)
        .flat_map(|line| {
            let top = 500.0 + line as f32 * 50.0;
            [
                word_at(1000.0, top),
                word_at(1400.0, top),
                word_at(1900.0, top),
            ]
        })
        .collect()
}

#[test]
fn the_text_region_holds_the_words_with_padding() {
    let region = text_region(&receipt_words(), 3000, 4000).unwrap();

    // 1000 wide, padded by 5 % of that on each side.
    assert_eq!(
        region,
        Region {
            x: 950,
            y: 450,
            width: 1100,
            height: 2580
        }
    );
}

#[test]
fn the_text_region_ignores_a_stray_word_beside_the_receipt() {
    let mut words = receipt_words();
    words.push(word_at(2800.0, 1000.0));

    let region = text_region(&words, 3000, 4000).unwrap();

    assert_eq!((region.x, region.width), (950, 1100));
}

#[test]
fn the_text_region_is_clipped_to_the_image() {
    let region = text_region(&[word_at(0.0, 0.0), word_at(900.0, 970.0)], 1000, 1000).unwrap();

    assert_eq!(
        region,
        Region {
            x: 0,
            y: 0,
            width: 1000,
            height: 1000
        }
    );
}

#[test]
fn no_words_give_no_text_region() {
    assert_eq!(text_region(&[], 1000, 1000), None);
}

// Strips

#[test]
fn the_strips_cores_tile_the_image() {
    let strips = strips(2000, 800);

    let cores: Vec<_> = strips.iter().map(|strip| strip.core.clone()).collect();
    assert_eq!(cores, [0..600, 600..1200, 1200..1800, 1800..2000]);
    for strip in &strips {
        assert!(strip.rows.start <= strip.core.start && strip.core.end <= strip.rows.end);
        assert!(strip.rows.len() <= 800, "{strip:?}");
    }
}

#[test]
fn the_strips_overlap_by_a_margin() {
    let strips = strips(2000, 800);

    assert_eq!(strips[1].rows, 500..1300);
    assert_eq!(strips[3].rows, 1700..2000);
}

#[test]
fn a_low_image_is_one_strip() {
    assert_eq!(
        strips(500, 800),
        [Strip {
            rows: 0..500,
            core: 0..500
        }]
    );
}

// Word boxes

/// A probability mask 60 × 100 pixels: two words, rows 10 to 24 and 30 to 44, columns 20 to 80,
/// with probability 0.9, and between them the 0.3 the model gives the gap between two prices
/// printed directly above each other.
fn stacked_words_mask() -> NdTensor<f32, 2> {
    NdTensor::from_fn([60, 100], |[y, x]| {
        let in_columns = (20..80).contains(&x);
        if in_columns && ((10..25).contains(&y) || (30..45).contains(&y)) {
            0.9
        } else if in_columns && (25..30).contains(&y) {
            0.3
        } else {
            0.0
        }
    })
}

#[test]
fn words_above_each_other_stay_apart() {
    let boxes = word_boxes(stacked_words_mask().view(), TEXT_THRESHOLD);

    let mut centers: Vec<f32> = boxes.iter().map(|b| b.center().y).collect();
    centers.sort_by(f32::total_cmp);
    assert_eq!(centers.len(), 2, "{boxes:?}");
    assert!(
        (centers[0] - 17.0).abs() < 2.0 && (centers[1] - 37.0).abs() < 2.0,
        "{centers:?}"
    );
}

#[test]
fn ocrs_threshold_would_merge_words_above_each_other() {
    // Why TEXT_THRESHOLD is not ocrs's 0.2.
    assert_eq!(word_boxes(stacked_words_mask().view(), 0.2).len(), 1);
}

#[test]
fn tiny_regions_are_no_words() {
    let mask = NdTensor::from_fn([50, 50], |[y, x]| if y < 2 && x < 2 { 0.9 } else { 0.0 });

    assert!(word_boxes(mask.view(), TEXT_THRESHOLD).is_empty());
}

// Orientation

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn words_and_numbers_read_well() {
    assert_eq!(
        readability(words(
            "ZEWA SIMPLY SOFT 7.99 Bio-Topfenauf 2,49 Datum: 112583"
        )),
        8
    );
}

#[test]
fn text_reads_better_than_its_upside_down_reading() {
    // A receipt's rows and how ocrs read them upside down.
    let upright = words("ZEWA SIMPLY SOFT C 7.99 Datum: 28.02.2026 Zeit: 13:58");
    let upside_down = words("66'L O LJOS AldWIS VMHZ 8S:El :4!aZ 9Z0Z'Z0'8Z :wnlpQ");

    assert!(readability(upright) > readability(upside_down));
}
