//! Bounds for display, picking and zoom. Electrical records are never edited here.
use super::{Board, Layer, Part, Pin};

#[derive(Clone, Copy)]
struct Envelope {
    core: [f64; 4], // left, top, right, bottom; must not shrink
    pad: [f64; 4],  // synthetic margin, adjustable per edge
    initial: [f64; 4],
    layer: Layer,
    index: usize,
}

impl Envelope {
    fn new(index: usize, part: &Part, pins: &[Pin]) -> Option<Self> {
        let mut hull = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for pin in part.pins.iter().filter_map(|&id| pins.get(id)) {
            if pin.x.is_finite() && pin.y.is_finite() {
                hull = [
                    hull[0].min(pin.x),
                    hull[1].min(pin.y),
                    hull[2].max(pin.x),
                    hull[3].max(pin.y),
                ];
            }
        }
        let measured = hull[0].is_finite();
        let source = part.source_box.filter(|b| {
            b.iter().all(|n| n.is_finite())
                && b[2] >= b[0]
                && b[3] >= b[1]
                && (b[0] != b[2] || b[1] != b[3])
                && (!measured
                    || (b[0] <= hull[0] + 2.0
                        && b[1] <= hull[1] + 2.0
                        && b[2] >= hull[2] - 2.0
                        && b[3] >= hull[3] - 2.0))
        });
        let (core, pad) = match source {
            Some(b) => {
                // A zero-height/width PARTS record often describes pad centres,
                // not the body. Keep a selection margin along a degenerate axis.
                let c = [
                    b[0].min(hull[0]),
                    b[1].min(hull[1]),
                    b[2].max(hull[2]),
                    b[3].max(hull[3]),
                ];
                let px = if c[0] == c[2] { 10.0 } else { 0.0 };
                let py = if c[1] == c[3] { 10.0 } else { 0.0 };
                (c, [px, py, px, py])
            }
            None if measured => (hull, [10.0; 4]),
            None if part.has_bbox() => ([part.min_x, part.min_y, part.max_x, part.max_y], [0.0; 4]),
            None => return None,
        };
        Some(Self {
            core,
            pad,
            initial: pad,
            layer: part.layer,
            index,
        })
    }

    fn padded(&self, axis: usize) -> (f64, f64) {
        (
            self.core[axis] - self.initial[axis],
            self.core[axis + 2] + self.initial[axis + 2],
        )
    }
}

/// Trim only facing artificial margins. A real intersection between core boxes
/// remains real; neither shifting parts nor clipping their pin hulls is valid.
fn trim_pair(a: &mut Envelope, b: &mut Envelope) {
    for axis in [0, 1] {
        let (lo, hi) = if a.core[axis + 2] < b.core[axis] {
            (&mut *a, &mut *b)
        } else if b.core[axis + 2] < a.core[axis] {
            (&mut *b, &mut *a)
        } else {
            continue;
        };
        let space = hi.core[axis] - lo.core[axis + 2];
        let budget = lo.initial[axis + 2] + hi.initial[axis];
        if budget > 0.0 && space <= budget {
            let ratio = (space / budget) * 0.90;
            lo.pad[axis + 2] = lo.pad[axis + 2].min(lo.initial[axis + 2] * ratio);
            hi.pad[axis] = hi.pad[axis].min(hi.initial[axis] * ratio);
        }
    }
}

fn sweep_cost(boxes: &[Envelope], axis: usize) -> u64 {
    let mut starts = Vec::with_capacity(boxes.len());
    let mut ends = Vec::with_capacity(boxes.len());
    for b in boxes {
        let (start, end) = b.padded(axis);
        starts.push(start);
        ends.push(end);
    }
    starts.sort_unstable_by(f64::total_cmp);
    ends.sort_unstable_by(f64::total_cmp);
    let mut ended = 0;
    let mut cost = 0;
    for (i, x) in starts.into_iter().enumerate() {
        while ended < ends.len() && ends[ended] < x {
            ended += 1;
        }
        cost += i.saturating_sub(ended) as u64;
    }
    cost
}

pub(super) fn fit_part_boxes(board: &mut Board) {
    let mut boxes: Vec<_> = board
        .parts
        .values()
        .enumerate()
        .filter_map(|(i, p)| Envelope::new(i, p, &board.pins))
        .collect();
    let axis = usize::from(sweep_cost(&boxes, 1) < sweep_cost(&boxes, 0));
    boxes.sort_unstable_by(|a, b| a.padded(axis).0.total_cmp(&b.padded(axis).0));
    for i in 0..boxes.len() {
        let (before, after) = boxes.split_at_mut(i + 1);
        let a = &mut before[i];
        let last = a.padded(axis).1;
        let (low, high) = a.padded(1 - axis);
        for b in after {
            if b.padded(axis).0 > last {
                break;
            }
            let (other_low, other_high) = b.padded(1 - axis);
            if a.layer == b.layer && other_high >= low && other_low <= high {
                trim_pair(a, b);
            }
        }
    }
    for b in boxes {
        let (_, p) = board.parts.get_index_mut(b.index).unwrap();
        p.min_x = b.core[0] - b.pad[0];
        p.min_y = b.core[1] - b.pad[1];
        p.max_x = b.core[2] + b.pad[2];
        p.max_y = b.core[3] + b.pad[3];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_only_synthetic_margins_on_the_same_side() {
        let mut board = Board::default();
        for (part, x, layer) in [
            ("R1", 0., Layer::Top),
            ("R2", 6., Layer::Top),
            ("C1", 3., Layer::Bottom),
        ] {
            for (i, y) in [10., 24.].into_iter().enumerate() {
                let mut p = Pin::new(part, i.to_string(), x, y);
                p.layer = layer;
                board.add_pin(p);
            }
        }
        board.finalize();
        let a = &board.parts["R1"];
        let b = &board.parts["R2"];
        assert!(a.max_x < b.min_x && a.max_x >= 0. && b.min_x <= 6.);
        assert_eq!(board.parts["C1"].min_x, -7.);
        assert_eq!((a.min_y, a.max_y), (0., 34.));
    }

    #[test]
    fn real_body_is_not_shrunk_to_avoid_a_true_intersection() {
        let mut board = Board::default();
        let mut p = Part::new("SOCKET", Layer::Top);
        p.source_box = Some([0., 0., 900., 35.]);
        board.set_part(p);
        board.add_pin(Pin::new("SOCKET", "1", 5., 10.));
        board.add_pin(Pin::new("R1", "1", 450., 20.));
        board.finalize();
        let p = &board.parts["SOCKET"];
        assert_eq!([p.min_x, p.min_y, p.max_x, p.max_y], [0., 0., 900., 35.]);
        assert_eq!(board.pins[1].x, 450.);
    }
}
