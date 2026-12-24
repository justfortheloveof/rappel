//! The fill that sweeps over a control from right to left: it comes in from the
//! right when the control lights up and drains out to the left when it goes dark.

use eframe::egui::{self, Id, Rangef, Rect};

/// The parts of a control its fill covers, as fractions of the control's width.
pub(crate) struct Covered(Vec<Rangef>);

impl Covered {
    /// The covered parts of `rect`, from right to left.
    pub(crate) fn within(&self, rect: Rect) -> impl Iterator<Item = Rect> {
        self.0.iter().map(move |part| {
            Rect::from_x_y_ranges(
                egui::lerp(rect.x_range(), part.min)..=egui::lerp(rect.x_range(), part.max),
                rect.y_range(),
            )
        })
    }
}

/// Advances the sweep stored under `id`, which crosses the control in `seconds`.
pub(crate) fn sweep(ctx: &egui::Context, id: Id, on: bool, seconds: f32) -> Covered {
    let (now, stable_dt) = ctx.input(|input| (input.time, input.stable_dt));
    let (covered, moving) = ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_insert_with(id, || Sweep::settled(on, now));
        // Capped as egui caps its own transitions, so the two stay in step.
        let elapsed = ((now - state.last_tick) as f32).min(stable_dt);
        state.last_tick = now;
        state.advance(on, elapsed / seconds);
        (state.covered(), !state.edges.is_empty())
    });
    if moving {
        ctx.request_repaint();
    }
    covered
}

/// Every change starts an edge at the right, and edges only ever move left, so
/// a change midway through a sweep never makes the fill jump or turn back.
#[derive(Clone)]
struct Sweep {
    on: bool,
    last_tick: f64,
    /// The moving edges as fractions of the width, from left to right.
    edges: Vec<f32>,
}

impl Sweep {
    fn settled(on: bool, now: f64) -> Self {
        Self {
            on,
            last_tick: now,
            edges: Vec::new(),
        }
    }

    fn advance(&mut self, on: bool, step: f32) {
        if self.on != on {
            self.on = on;
            self.edges.push(1.0);
        }
        for edge in &mut self.edges {
            *edge -= step;
        }
        self.edges.retain(|edge| *edge > 0.0);
    }

    fn covered(&self) -> Covered {
        let mut parts = Vec::new();
        let mut right = 1.0;
        let mut filled = self.on;
        for left in self.edges.iter().rev().copied().chain([0.0]) {
            if filled && left < right {
                parts.push(Rangef::new(left, right));
            }
            right = left;
            filled = !filled;
        }
        Covered(parts)
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::Rangef;

    use super::Sweep;

    fn parts(sweep: &Sweep) -> Vec<Rangef> {
        sweep.covered().0
    }

    #[test]
    fn the_fill_comes_in_from_the_right_and_drains_to_the_left() {
        let mut sweep = Sweep::settled(false, 0.0);
        assert!(parts(&sweep).is_empty());

        sweep.advance(true, 0.25);
        assert_eq!(parts(&sweep), [Rangef::new(0.75, 1.0)]);
        sweep.advance(true, 0.75);
        assert_eq!(parts(&sweep), [Rangef::new(0.0, 1.0)]);

        sweep.advance(false, 0.25);
        assert_eq!(parts(&sweep), [Rangef::new(0.0, 0.75)]);
        sweep.advance(false, 0.75);
        assert!(parts(&sweep).is_empty());
    }

    #[test]
    fn leaving_midway_keeps_the_fill_moving_left() {
        let mut sweep = Sweep::settled(false, 0.0);
        sweep.advance(true, 0.5);

        sweep.advance(false, 0.25);
        assert_eq!(parts(&sweep), [Rangef::new(0.25, 0.75)]);
        sweep.advance(false, 0.5);
        assert_eq!(parts(&sweep), [Rangef::new(0.0, 0.25)]);
    }

    #[test]
    fn coming_back_midway_brings_in_a_new_fill_behind_the_draining_one() {
        let mut sweep = Sweep::settled(true, 0.0);
        sweep.advance(false, 0.5);

        sweep.advance(true, 0.25);
        assert_eq!(
            parts(&sweep),
            [Rangef::new(0.75, 1.0), Rangef::new(0.0, 0.25)]
        );
        sweep.advance(true, 0.75);
        assert_eq!(parts(&sweep), [Rangef::new(0.0, 1.0)]);
    }
}
