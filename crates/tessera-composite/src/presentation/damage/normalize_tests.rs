//! Damage-set normalization: the disjoint-rect algebra the whole localization
//! pipeline rests on.
//!
//! These tests pin the *degradation behaviour* specifically. The invariant is
//! asymmetric on purpose — over-covering costs one larger blit, under-covering
//! leaves stale pixels on screen permanently — but "degrade" must never mean
//! "collapse to the union of everything", because that is the difference
//! between a localized repaint and a full-output one, and the whole damage
//! pipeline exists to keep that difference.

use super::*;

/// A rect helper that keeps the tests readable.
fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

/// Rectangles that already are pairwise disjoint are returned unchanged, in
/// the canonical order. This is the steady state and must never pay for the
/// ladder below.
#[test]
fn disjoint_input_is_returned_unchanged() {
    let input = vec![r(0, 100, 10, 10), r(0, 0, 10, 10), r(50, 50, 4, 4)];
    let out = normalize_damage_rects(input.clone());
    assert_eq!(out.len(), 3, "no rect should be split or merged");
    let mut got = out;
    got.sort_unstable_by_key(|rect| (rect.origin.y, rect.origin.x));
    let mut want = input;
    want.sort_unstable_by_key(|rect| (rect.origin.y, rect.origin.x));
    assert_eq!(got, want);
}

/// A rectangle overlapping an existing one is split into its remainders, and
/// every returned rect is pairwise disjoint from the others.
#[test]
fn overlap_is_split_into_disjoint_remainders() {
    let out = normalize_damage_rects(vec![r(0, 0, 10, 10), r(5, 5, 10, 10)]);
    for (i, a) in out.iter().enumerate() {
        for b in out.iter().skip(i + 1) {
            assert!(
                a.intersect(*b).is_none(),
                "normalized set must be pairwise disjoint: {a:?} overlaps {b:?}"
            );
        }
    }
    // The union still covers both inputs.
    let area: i64 = out.iter().map(|x| x.size.w as i64 * x.size.h as i64).sum();
    assert_eq!(area, 10 * 10 + 10 * 10 - 5 * 5, "no pixel may be lost");
}

/// The defect this file exists for: a set large enough to exceed the cap used
/// to collapse to the bounding box of *all* rects, which for a scattered set is
/// the entire output. A localized repaint then becomes a full-output repaint —
/// the exact cost the pipeline was built to avoid — and nothing reports it.
///
/// Two bands (a HUD at the top, a dock at the bottom) plus enough small rects
/// to exceed the cap is the realistic shape: the union spans the whole output
/// while the actual damaged area is two strips.
#[test]
fn a_set_over_the_cap_keeps_its_rects_instead_of_collapsing_to_the_union() {
    let mut input = Vec::new();
    // Two realistic chrome bands, far apart.
    input.push(r(0, 0, 1920, 40));
    input.push(r(0, 1040, 1920, 40));
    // Enough scattered client damage to exceed MAX_FRAME_DAMAGE_RECTS.
    for i in 0..(MAX_FRAME_DAMAGE_RECTS + 8) {
        input.push(r(
            10 + (i as i32 % 40) * 40,
            200 + (i as i32 % 3) * 100,
            8,
            8,
        ));
    }
    let out = normalize_damage_rects(input);

    let area: i64 = out.iter().map(|x| x.size.w as i64 * x.size.h as i64).sum();
    // The bounding box of everything is the whole output (1920x1080). The
    // actual damaged area is two 40px bands plus a few hundred pixels.
    let output_area = 1920i64 * 1080;
    assert!(
        area < output_area / 3,
        "a scattered damage set must not be reported as most of the output: \
         area={area} of {output_area} ({n} rects)",
        n = out.len()
    );
}

/// Above the cap the set may grow coarser, but it must stay *bounded* and must
/// still cover every input pixel. This is the contract the pipeline depends on:
/// never lose a pixel, but never lose the whole output either.
#[test]
fn a_set_over_the_cap_stays_covered_and_bounded() {
    let mut input = Vec::new();
    for i in 0..(MAX_FRAME_DAMAGE_RECTS * 3) {
        let x = 4 + (i as i32 % 32) * 60;
        let y = 4 + (i as i32 / 32) * 60;
        input.push(r(x, y, 8, 8));
    }
    let out = normalize_damage_rects(input.clone());
    assert!(
        out.len() <= MAX_FRAME_DAMAGE_RECTS,
        "the normalized set must respect the engine's capacity: {} rects",
        out.len()
    );
    // Every input rect must be covered by the output set.
    for rect in &input {
        let cx = rect.origin.x;
        let cy = rect.origin.y;
        let covered = out.iter().any(|o| {
            o.origin.x <= cx
                && o.origin.y <= cy
                && o.origin.x + o.size.w >= cx + rect.size.w
                && o.origin.y + o.size.h >= cy + rect.size.h
        });
        assert!(covered, "input {rect:?} lost from the normalized set");
    }
}

/// Empty and degenerate input never produces a rect.
#[test]
fn empty_and_zero_sized_rects_are_dropped() {
    assert!(normalize_damage_rects(Vec::new()).is_empty());
    assert!(normalize_damage_rects(vec![r(0, 0, 0, 10), r(0, 0, 10, 0)]).is_empty());
}
