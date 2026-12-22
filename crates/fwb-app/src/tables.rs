//! The per-LED table of a target: its stored calibration when it has one for the right length, otherwise worked out
//! from the layout settings.

use fwb_core::layout::{self, Edge, Entry, Geometry, Loop};

use crate::settings::{LayoutType, MAX_LEDS, Target};

pub(crate) fn geometry(box_layout: i32) -> Geometry {
    if box_layout == 1 {
        Geometry::Newer
    } else {
        Geometry::First
    }
}

/// Empty when the target has no LEDs (or more than a table can hold).
pub(crate) fn build(target: &Target, stored: Option<&[[u8; 4]]>, geometry: Geometry) -> Vec<Entry> {
    let Ok(count) = usize::try_from(target.count) else {
        return Vec::new();
    };
    if count == 0 || target.count > MAX_LEDS {
        return Vec::new();
    }
    if target.layout == LayoutType::Table
        && let Some(stored) = stored.filter(|s| s.len() == count)
    {
        return stored.iter().map(|&[a, b, f, d]| Entry { a, b, f, d }).collect();
    }
    let mut table = vec![Entry::default(); count];
    let looped = target.layout == LayoutType::Loop && {
        let settings = Loop {
            start_corner: target.corner,
            counter_clockwise: target.counter_clockwise,
            sides: (target.sides[0] > 0).then_some(target.sides),
            shift: target.shift,
            aspect: (16, 9),
        };
        layout::looped(&mut table, settings, geometry)
    };
    if !looped {
        let span = (target.span_first >= 0).then_some((target.span_first, target.span_last));
        let edge = Edge::from_index(target.edge).unwrap_or_default();
        layout::linear(&mut table, target.led0_right, span, edge, geometry);
    }
    layout::sharpen(&mut table, target.sharp);
    table
}
