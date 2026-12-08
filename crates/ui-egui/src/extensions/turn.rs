//! Which featured listing leads the stage (`hero`), and where its arc is on the way there.
//!
//! A place is counted on round the arc and never wraps, so a turn past the last listing goes on
//! forwards; the listing at a place is the place modulo the number of listings. Invariants: the
//! stage turns by itself only with motion on, unpaused, with more than one listing, and after
//! `EVERY` seconds without a turn or a visit; a drag moves the arc with the pointer and, let go,
//! settles on a whole place; under reduced motion a turn lands at once.

/// Seconds a listing leads before the stage turns to the next one.
pub(super) const EVERY: f64 = 6.0;
/// How fast the arc closes on the chosen listing: the share of the way left, per second.
const GLIDE: f32 = 9.0;
/// A drag let go this far from where it began, in places, turns the stage on to the next
/// listing that way, so a short pull is enough.
const PULL: f32 = 0.15;

/// Which featured listing leads, and where the arc is on its way there.
#[derive(Default)]
pub(super) struct Stage {
    /// The place of the chosen listing, counted on round the arc: its listing is `at` modulo the
    /// number of listings, so a turn past the last one goes on forwards.
    pub(super) at: i64,
    /// The place the arc shows, gliding to `at`.
    pub(super) pos: f32,
    /// When the stage last turned, or was last under the pointer or the keyboard focus.
    pub(super) turned: f64,
    pub(super) paused: bool,
    pub(super) started: bool,
    /// Where the arc was (`pos`) when the drag now under way began: mid glide, that is between
    /// two places. The arc follows the pointer and does not glide while this is set.
    pub(super) held: Option<f32>,
    /// The pointer or the keyboard focus was on the stage in the last frame.
    pub(super) attended: bool,
}

impl Stage {
    /// The index of the chosen listing among `count`.
    pub(super) fn lead(&self, count: usize) -> usize {
        self.at.rem_euclid(count.max(1) as i64) as usize
    }

    pub(super) fn turn_to(&mut self, place: i64, now: f64) {
        self.at = place;
        self.turned = now;
    }

    /// Turns to the listing at `index` among `count` by the shorter way round.
    pub(super) fn choose(&mut self, index: usize, count: usize, now: f64) {
        let count = count.max(1) as i64;
        let mut step = (index as i64 - self.at).rem_euclid(count);
        if step > count / 2 {
            step -= count;
        }
        self.turn_to(self.at + step, now);
    }

    /// Moves the arc with a drag by `places` (positive towards later listings). The listing
    /// nearest the front leads meanwhile.
    pub(super) fn drag(&mut self, places: f32, now: f64) {
        self.held.get_or_insert(self.pos);
        self.pos += places;
        self.turn_to(self.pos.round() as i64, now);
    }

    /// Ends a drag: the stage settles on the nearest listing, or on the next one in the drag's
    /// direction when the arc was pulled at least `PULL` from where it was when the drag began.
    pub(super) fn let_go(&mut self, now: f64) {
        let Some(from) = self.held.take() else {
            return;
        };
        let moved = self.pos - from;
        let nearest = self.pos.round() as i64;
        let place = if moved >= PULL {
            nearest.max(from.floor() as i64 + 1)
        } else if moved <= -PULL {
            nearest.min(from.ceil() as i64 - 1)
        } else {
            nearest
        };
        self.turn_to(place, now);
    }

    /// Whether it is time for the stage to turn by itself. `still` is reduced motion.
    pub(super) fn due(&self, now: f64, count: usize, still: bool) -> bool {
        !still && !self.paused && count > 1 && now - self.turned >= EVERY
    }

    /// Moves the arc towards the chosen place for a frame `dt` seconds long. Returns whether it
    /// is still on its way.
    pub(super) fn glide(&mut self, dt: f32, count: usize, still: bool) -> bool {
        let left = self.at as f32 - self.pos;
        if still || left.abs() < 0.002 {
            // At rest the places start again from the first turn, so they never grow large.
            self.at = self.lead(count) as i64;
            self.pos = self.at as f32;
            return false;
        }
        self.pos += left * (1.0 - (-dt * GLIDE).exp());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stage_turns_by_itself_only_when_left_alone_with_motion_on() {
        let stage = Stage::default();
        assert!(!stage.due(EVERY - 0.5, 4, false) && stage.due(EVERY + 0.5, 4, false));
        assert!(!stage.due(EVERY + 0.5, 4, true), "never under reduced motion");
        assert!(!stage.due(EVERY + 0.5, 1, false), "one listing has nowhere to turn");
        assert!(!Stage { paused: true, ..Default::default() }.due(EVERY + 0.5, 4, false));
    }

    #[test]
    fn a_drag_moves_the_arc_and_a_short_pull_turns_to_the_next_listing() {
        let mut stage = Stage::default();
        stage.drag(0.3, 0.0);
        assert!(stage.pos > 0.0 && stage.at == 0, "the arc follows the pointer; the nearest listing still leads");
        stage.let_go(0.0);
        assert_eq!(stage.at, 1, "a short pull is enough for one place");
        stage.pos = 1.0;
        stage.drag(-0.05, 0.0);
        stage.let_go(0.0);
        assert_eq!(stage.at, 1, "a slip of the pointer turns nothing");
        stage.pos = 1.0;
        stage.drag(-1.8, 0.0);
        stage.let_go(0.0);
        assert_eq!(stage.at, -1, "a long drag goes as far as it was pulled");
        assert!(stage.held.is_none());
        // Caught on its way from one listing back to the next, half way, and pulled forwards.
        let mut stage = Stage { at: 0, pos: -0.5, ..Default::default() };
        stage.drag(0.25, 0.0);
        stage.let_go(0.0);
        assert_eq!(stage.at, 0, "a pull forwards during a glide does not turn the stage back");
    }

    #[test]
    fn a_turn_takes_the_shorter_way_and_lands_at_once_under_reduced_motion() {
        let mut stage = Stage::default();
        stage.choose(3, 4, 0.0);
        assert!(stage.at < 0 && stage.lead(4) == 3, "from the first of four, the last is one step back");
        assert!(stage.glide(0.016, 4, false), "the arc is on its way");
        let part = stage.pos;
        assert!(part < 0.0 && part > stage.at as f32, "and has moved towards the chosen listing");
        assert!(!stage.glide(0.016, 4, true));
        assert!(stage.lead(4) == 3 && (stage.pos - stage.at as f32).abs() < f32::EPSILON);
    }
}
