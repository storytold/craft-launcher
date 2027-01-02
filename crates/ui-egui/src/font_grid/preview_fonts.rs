//! The preview typefaces the Fonts page registers with egui, held under one byte budget.
//!
//! Each card draws its family in that family's own font. The whole font is registered as
//! `library-preview/<name>`, and a preview subset as `library-preview/<name>#<subset>`, so the
//! subsets for different samples stay apart.
//! egui keeps every registered font in memory, so the page holds at most [`BUDGET`] bytes of them.
//! When a new font does not fit, the fonts not drawn for the longest time are dropped, all at once
//! down to [`REFILL`], so egui rebuilds its fonts once rather than once per card. A dropped family
//! is asked for again when its card comes back into view.
//!
//! While a card's font loads, the one it was drawn in before stands in for it. When dropping the
//! idle fonts is not enough, the new font also takes the bytes of its stand-in.
//!
//! A font that cannot fit (too little of the budget is free, idle or its stand-in's) is not lost:
//! its key waits with its size, still asked for, and is let go once that size would fit, so its card
//! asks again.
//!
//! Invariants: `bytes` is the sum of the held sizes. A key is held or asked for, never both. A held
//! key is registered with the context, or queued to be from the pass it was added on.

use std::collections::{BTreeSet, HashMap};

/// The most font bytes the page keeps registered for its previews.
pub(super) const BUDGET: usize = 16 * 1024 * 1024;
/// What a drop brings the held bytes down to, so the next few fonts fit without another rebuild.
const REFILL: usize = BUDGET / 4 * 3;

struct Held {
    bytes: usize,
    /// The pass the font was added on; until the next pass the context may not show it yet.
    added: u64,
    last_drawn: u64,
    /// The key of the font this one was last drawn in place of; `None` when drawn for itself.
    stands_in_for: Option<String>,
}

impl Held {
    /// Not drawn on this pass or the one before. The page takes new fonts in before it draws its
    /// cards, so a card on screen was last drawn on the previous pass.
    fn is_idle(&self, pass: u64) -> bool {
        self.last_drawn + 1 < pass
    }

    fn stands_in_for(&self, key: &str) -> bool {
        self.stands_in_for.as_deref() == Some(key)
    }
}

#[derive(Default)]
pub(super) struct PreviewFonts {
    held: HashMap<String, Held>,
    bytes: usize,
    asked: BTreeSet<String>,
    /// Keys whose font came while nothing could make room, with its size. They stay in `asked`
    /// until that size fits.
    waiting: HashMap<String, usize>,
}

impl PreviewFonts {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.held.is_empty() && self.asked.is_empty()
    }

    #[cfg(test)]
    pub(super) fn seed_for_test(&mut self) {
        self.asked.insert("library-preview/Abel".into());
    }

    /// Marks `key` drawn for itself on `pass`. `in_context`: the context has the family. A held font
    /// the context no longer has, after the pass it was added on, was removed with every other font (a
    /// theme change installs a new set): it is forgotten, so its card asks for it again.
    pub(super) fn drawn(&mut self, key: &str, pass: u64, in_context: bool) {
        let Some(held) = self.held.get_mut(key) else { return };
        if in_context || held.added >= pass {
            held.last_drawn = pass;
            held.stands_in_for = None;
        } else {
            self.bytes -= held.bytes;
            self.held.remove(key);
        }
    }

    /// Marks `old`, just drawn, as drawn in place of `key`.
    pub(super) fn stand_in(&mut self, old: &str, key: &str) {
        if let Some(held) = self.held.get_mut(old) {
            held.stands_in_for = Some(key.to_owned());
        }
    }

    /// The held fonts that stand in for `key`.
    pub(super) fn stand_ins(&self, key: &str) -> Vec<String> {
        self.held.iter().filter(|(_, h)| h.stands_in_for(key)).map(|(k, _)| k.clone()).collect()
    }

    pub(super) fn holds(&self, key: &str) -> bool {
        self.held.contains_key(key)
    }

    /// Whether `key` may be asked for on `pass`: it is neither held nor asked for, and a font of
    /// its size could fit, now or after a drop.
    pub(super) fn may_ask(&self, key: &str, pass: u64) -> bool {
        !self.asked.contains(key)
            && !self.held.contains_key(key)
            && (self.bytes < BUDGET || self.held.values().any(|h| h.is_idle(pass) || h.stands_in_for(key)))
    }

    pub(super) fn ask(&mut self, key: &str) {
        self.asked.insert(key.to_owned());
    }

    /// The request for `key` ended without a font: a visible card can ask again.
    pub(super) fn cancel(&mut self, key: &str) {
        self.asked.remove(key);
    }

    /// Lets each waiting key be asked for again once [`Self::make_room`] would fit its font. A key that
    /// still would not fit keeps waiting, so its font is not loaded again only to be refused. Run once
    /// a pass.
    pub(super) fn tick(&mut self, pass: u64) {
        if self.waiting.is_empty() {
            return;
        }
        let on_screen: Vec<&Held> = self.held.values().filter(|h| !h.is_idle(pass)).collect();
        let asked = &mut self.asked;
        self.waiting.retain(|key, len| {
            let stays: usize = on_screen.iter().filter(|h| !h.stands_in_for(key)).map(|h| h.bytes).sum();
            let waits = stays + *len > BUDGET;
            if !waits {
                asked.remove(key);
            }
            waits
        });
    }

    /// Makes room for a font of `len` bytes under `key`, to be added on `pass`. Returns the keys
    /// to remove from the context (empty when it already fits), or `None` when it cannot fit: the
    /// key then waits (see the module notes). A font larger than the whole budget is refused and
    /// stays asked for, so it is not fetched again.
    pub(super) fn make_room(&mut self, key: &str, len: usize, pass: u64) -> Option<Vec<String>> {
        if len > BUDGET {
            return None;
        }
        if self.bytes + len <= BUDGET {
            return Some(Vec::new());
        }
        // The idle fonts first, then the stand-ins on screen, which go only when the font does not
        // fit without.
        let mut droppable: Vec<_> = self
            .held
            .iter()
            .filter(|(_, h)| h.is_idle(pass) || h.stands_in_for(key))
            .map(|(k, h)| (!h.is_idle(pass), h.last_drawn, k.clone()))
            .collect();
        droppable.sort_unstable();
        let mut bytes = self.bytes;
        let mut dropped = Vec::new();
        for (on_screen, _, k) in droppable {
            if bytes + len <= if on_screen { BUDGET } else { REFILL } {
                break;
            }
            bytes -= self.held[&k].bytes;
            dropped.push(k);
        }
        if bytes + len > BUDGET {
            self.waiting.insert(key.to_owned(), len);
            return None;
        }
        for k in &dropped {
            self.held.remove(k);
        }
        self.bytes = bytes;
        Some(dropped)
    }

    /// Records `key`'s font, `len` bytes, as added on `pass`. Call after [`Self::make_room`].
    pub(super) fn hold(&mut self, key: &str, len: usize, pass: u64) {
        self.asked.remove(key);
        self.waiting.remove(key);
        self.bytes += len;
        if let Some(old) = self.held.insert(key.to_owned(), Held { bytes: len, added: pass, last_drawn: pass, stands_in_for: None }) {
            self.bytes -= old.bytes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: usize = 1024 * 1024;

    fn hold(fonts: &mut PreviewFonts, key: &str, len: usize, pass: u64) {
        fonts.ask(key);
        fonts.make_room(key, len, pass).unwrap();
        fonts.hold(key, len, pass);
    }

    #[test]
    fn a_full_budget_drops_the_fonts_drawn_longest_ago() {
        let mut fonts = PreviewFonts::default();
        for (i, key) in ["a", "b", "c", "d"].iter().enumerate() {
            hold(&mut fonts, key, 4 * MB, i as u64);
        }
        // "a" scrolled away long ago; "d" is still on screen.
        fonts.drawn("d", 9, true);
        let dropped = fonts.make_room("e", 4 * MB, 10).unwrap();
        assert!(dropped.contains(&"a".to_owned()), "the oldest font stayed: {dropped:?}");
        assert!(!dropped.contains(&"d".to_owned()), "a font on screen was dropped");
        fonts.hold("e", 4 * MB, 10);
        assert!(fonts.bytes <= BUDGET);
        assert!(fonts.may_ask("a", 11), "a dropped family cannot be asked for again");
    }

    #[test]
    fn a_font_that_cannot_fit_yet_is_asked_for_again_once_one_goes_idle() {
        let mut fonts = PreviewFonts::default();
        for key in ["a", "b", "c", "d"] {
            hold(&mut fonts, key, 4 * MB, 1);
        }
        fonts.ask("e");
        // Every held font was drawn on the last pass: nothing can go.
        assert!(fonts.make_room("e", 4 * MB, 2).is_none());
        assert!(!fonts.may_ask("e", 2), "a waiting font was asked for again while nothing could make room");
        fonts.tick(5);
        assert!(fonts.may_ask("e", 5), "a waiting font was never asked for again");
    }

    #[test]
    fn a_waiting_font_is_not_asked_for_while_the_idle_fonts_are_too_small_for_it() {
        let mut fonts = PreviewFonts::default();
        hold(&mut fonts, "small", MB, 1);
        for key in ["a", "b", "c"] {
            hold(&mut fonts, key, 5 * MB, 1);
        }
        fonts.ask("big");
        assert!(fonts.make_room("big", 4 * MB, 2).is_none());
        // "small" scrolls away; the rest stay on screen, so there is still no room for "big".
        for key in ["a", "b", "c"] {
            fonts.drawn(key, 4, true);
        }
        fonts.tick(5);
        assert!(!fonts.may_ask("big", 5), "a font that still cannot fit would be loaded again every pass");
        for key in ["a", "b"] {
            fonts.drawn(key, 8, true);
        }
        fonts.tick(9);
        assert!(fonts.may_ask("big", 9), "a font that now fits was never asked for again");
    }

    #[test]
    fn a_waiting_font_is_asked_for_again_when_the_context_loses_the_held_ones() {
        let mut fonts = PreviewFonts::default();
        for key in ["a", "b", "c", "d"] {
            hold(&mut fonts, key, 4 * MB, 1);
        }
        fonts.ask("e");
        assert!(fonts.make_room("e", 4 * MB, 2).is_none());
        // A new font set replaced every font: bytes are free, and no held font is idle.
        for key in ["a", "b", "c", "d"] {
            fonts.drawn(key, 3, false);
        }
        fonts.tick(4);
        assert!(fonts.may_ask("e", 4), "a waiting font stayed missing with the budget free");
    }

    #[test]
    fn a_font_the_context_lost_is_asked_for_again() {
        let mut fonts = PreviewFonts::default();
        hold(&mut fonts, "a", MB, 1);
        // Queued on pass 1, so not in the context yet: it stays held.
        fonts.drawn("a", 1, false);
        assert!(!fonts.may_ask("a", 1));
        // A later pass without it: a new font set replaced it.
        fonts.drawn("a", 3, false);
        assert!(fonts.may_ask("a", 3));
        assert_eq!(fonts.bytes, 0);
    }
}
