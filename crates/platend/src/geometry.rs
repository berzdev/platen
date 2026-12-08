//! Coordinate helpers: bed fractions, scan areas and item corners (see docs/api.md,
//! "Coordinates").

use crate::store::Corners;

/// Margin around the photos' bounding box when scanning them.
pub const PHOTO_MARGIN_MM: f64 = 3.0;

/// A scan area `[x0, y0, x1, y1]` in bed fractions is usable.
pub fn valid_area(a: &[f64; 4]) -> bool {
    a.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        && a[2] - a[0] >= 0.005
        && a[3] - a[1] >= 0.005
}

pub fn valid_corners(c: &Corners) -> bool {
    c.iter()
        .flatten()
        .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
}

/// Bounding box of all corners plus `margin_mm`, clamped to the bed.
pub fn bbox_with_margin<'a>(
    corners: impl IntoIterator<Item = &'a Corners>,
    bed_mm: [f64; 2],
    margin_mm: f64,
) -> Option<[f64; 4]> {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut any = false;
    for c in corners {
        for p in c {
            any = true;
            b[0] = b[0].min(p[0] as f64);
            b[1] = b[1].min(p[1] as f64);
            b[2] = b[2].max(p[0] as f64);
            b[3] = b[3].max(p[1] as f64);
        }
    }
    if !any {
        return None;
    }
    let mx = margin_mm / bed_mm[0].max(1.0);
    let my = margin_mm / bed_mm[1].max(1.0);
    Some([
        (b[0] - mx).clamp(0.0, 1.0),
        (b[1] - my).clamp(0.0, 1.0),
        (b[2] + mx).clamp(0.0, 1.0),
        (b[3] + my).clamp(0.0, 1.0),
    ])
}

/// Bed-fraction corners -> fractions of a shot that covers `area` of the bed.
pub fn to_shot(c: &Corners, area: [f64; 4]) -> Corners {
    let w = (area[2] - area[0]).max(1e-9);
    let h = (area[3] - area[1]).max(1e-9);
    c.map(|p| {
        [
            ((p[0] as f64 - area[0]) / w).clamp(0.0, 1.0) as f32,
            ((p[1] as f64 - area[1]) / h).clamp(0.0, 1.0) as f32,
        ]
    })
}

/// Put corners in the order the worker expects: clockwise (on screen, y down), starting with
/// the corner nearest to the top-left **as the user sees the glass** (`orientation` 180 means
/// the scanner image is upside down for the user). The worker cuts photos out in this order,
/// so a photo comes out upright as it lies on the glass.
pub fn normalize_corners(c: Corners, orientation: u16) -> Corners {
    let mut c = c;
    // shoelace: positive area = clockwise with y pointing down
    let area: f32 = (0..4)
        .map(|i| {
            let (a, b) = (c[i], c[(i + 1) % 4]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    if area < 0.0 {
        c.reverse();
    }
    let score = |p: &[f32; 2]| {
        if orientation == 180 {
            -(p[0] + p[1])
        } else {
            p[0] + p[1]
        }
    };
    let first = (0..4)
        .min_by(|&a, &b| score(&c[a]).total_cmp(&score(&c[b])))
        .unwrap_or(0);
    c.rotate_left(first);
    c
}

/// The region touches the edge of the bed (within 1 mm): part of the item may be missing.
pub fn touches_edge(c: &Corners, bed_mm: [f64; 2]) -> bool {
    let ex = 1.0 / bed_mm[0].max(1.0);
    let ey = 1.0 / bed_mm[1].max(1.0);
    c.iter().any(|p| {
        (p[0] as f64) < ex
            || (p[0] as f64) > 1.0 - ex
            || (p[1] as f64) < ey
            || (p[1] as f64) > 1.0 - ey
    })
}

/// Reading order of items as the user sees the glass: rows top to bottom, then left to right.
pub fn reading_key(c: &Corners, orientation: u16) -> (i32, i32) {
    let cx = c.iter().map(|p| p[0]).sum::<f32>() / 4.0;
    let cy = c.iter().map(|p| p[1]).sum::<f32>() / 4.0;
    let (x, y) = if orientation == 180 {
        (1.0 - cx, 1.0 - cy)
    } else {
        (cx, cy)
    };
    // rows of ~1/8 of the bed height
    ((y * 8.0) as i32, (x * 1000.0) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQ: Corners = [[0.2, 0.2], [0.4, 0.2], [0.4, 0.5], [0.2, 0.5]];

    #[test]
    fn bbox_and_shot_fractions() {
        let bed = [216.0, 297.0];
        let a = bbox_with_margin([&SQ], bed, 3.0).unwrap();
        assert!((a[0] - (0.2 - 3.0 / 216.0)).abs() < 1e-6);
        assert!((a[3] - (0.5 + 3.0 / 297.0)).abs() < 1e-6);
        let edge: Corners = [[0.0, 0.0], [0.1, 0.0], [0.1, 0.1], [0.0, 0.1]];
        let a2 = bbox_with_margin([&edge, &SQ], bed, 3.0).unwrap();
        assert_eq!(a2[0], 0.0);
        assert_eq!(a2[1], 0.0);
        assert!(bbox_with_margin([], bed, 3.0).is_none());

        let s = to_shot(&SQ, [0.2, 0.2, 0.4, 0.5]);
        let want = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        for (p, q) in s.iter().flatten().zip(want.iter().flatten()) {
            assert!((p - q).abs() < 1e-6);
        }
        let s = to_shot(&SQ, [0.0, 0.0, 0.8, 1.0]);
        assert!((s[1][0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn corner_order() {
        // already clockwise from top-left
        assert_eq!(normalize_corners(SQ, 0), SQ);
        // counter-clockwise, starting elsewhere
        let ccw = [SQ[2], SQ[1], SQ[0], SQ[3]];
        assert_eq!(normalize_corners(ccw, 0), SQ);
        // upside-down view: the user's top-left is the scanner's bottom-right
        assert_eq!(normalize_corners(SQ, 180), [SQ[2], SQ[3], SQ[0], SQ[1]]);
    }

    #[test]
    fn areas_and_edges() {
        assert!(valid_area(&[0.0, 0.0, 1.0, 1.0]));
        assert!(!valid_area(&[0.5, 0.0, 0.5, 1.0]));
        assert!(!valid_area(&[0.0, 0.0, 1.1, 1.0]));
        assert!(!valid_area(&[f64::NAN, 0.0, 1.0, 1.0]));
        assert!(!touches_edge(&SQ, [216.0, 297.0]));
        assert!(touches_edge(
            &[[0.001, 0.2], [0.4, 0.2], [0.4, 0.5], [0.001, 0.5]],
            [216.0, 297.0]
        ));
        let top = [[0.6, 0.1], [0.9, 0.1], [0.9, 0.3], [0.6, 0.3]];
        assert!(reading_key(&top, 0) < reading_key(&SQ, 0));
        assert!(reading_key(&top, 180) > reading_key(&SQ, 180));
    }
}
