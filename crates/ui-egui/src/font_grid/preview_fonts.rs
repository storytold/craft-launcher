//! The preview typefaces the Fonts page registers with egui, held under one byte budget.
//!
//! Each card draws its family in that family's own font, registered as `library-preview/<name>`.
//! egui keeps every registered font in memory, so the page holds at most [`BUDGET`] bytes of them.
//! When a new font does not fit, the fonts not drawn for the longest time are dropped, all at once
//! down to [`REFILL`], so egui rebuilds its fonts once rather than once per card. A dropped family
//! is asked for again when its card comes back into view.
//!
//! A font that cannot fit (too little of the budget is free or idle) is not lost: its key waits
//! with its size, still asked for, and is let go once that size would fit, so its card asks again.
//!
//! Invariants: `bytes` is the sum of the held sizes. A key is held or asked for, never both. A held
//! key is registered with the context, or queued to be from the pass it was added on. A font
//! larger than the whole budget stays asked for so it is not fetched again, but it is refused and
//! no longer counted as loading.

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
}

#[derive(Default)]
pub(super) struct PreviewFonts {
    held: HashMap<String, Held>,
    bytes: usize,
    asked: BTreeSet<String>,
    /// Keys whose font came while nothing could make room, with its size. They stay in `asked`
    /// until that size fits.
    waiting: HashMap<String, usize>,
    /// Keys whose font is larger than the whole budget. They stay in `asked` so they are not
    /// requested again, but they are no longer loading.
    refused: BTreeSet<String>,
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

    /// Marks `key` drawn on `pass`. `in_context`: the context has the family. A held font the
    /// context no longer has, after the pass it was added on, was removed with every other font (a
    /// theme change installs a new set): it is forgotten, so its card asks for it again.
    pub(super) fn drawn(&mut self, key: &str, pass: u64, in_context: bool) {
        let Some(held) = self.held.get_mut(key) else { return };
        if in_context || held.added >= pass {
            held.last_drawn = pass;
        } else {
            self.bytes -= held.bytes;
            self.held.remove(key);
        }
    }

    /// Whether `key` may be asked for on `pass`: it is neither held nor asked for, and a font of
    /// its size could fit, now or after a drop.
    pub(super) fn may_ask(&self, key: &str, pass: u64) -> bool {
        !self.asked.contains(key) && !self.held.contains_key(key) && (self.bytes < BUDGET || self.any_idle(pass))
    }

    pub(super) fn ask(&mut self, key: &str) {
        self.asked.insert(key.to_owned());
    }

    /// Whether `key`'s preview is actively loading or waiting for budget. A preview permanently
    /// refused for exceeding the budget stays in `asked` but is not loading.
    pub(super) fn is_loading(&self, key: &str) -> bool {
        self.asked.contains(key) && !self.refused.contains(key)
    }

    /// Lets `key` be asked for again after its request was cancelled or failed. A held font is
    /// left untouched.
    pub(super) fn release(&mut self, key: &str) {
        self.asked.remove(key);
        self.waiting.remove(key);
        self.refused.remove(key);
    }

    /// Lets each waiting key be asked for again once its font would fit, in free bytes and those
    /// of idle fonts. A key that still would not fit keeps waiting, so its font is not loaded
    /// again only to be refused. Run once a pass.
    pub(super) fn tick(&mut self, pass: u64) {
        if self.waiting.is_empty() {
            return;
        }
        let on_screen: usize = self.held.values().filter(|h| !is_idle(h, pass)).map(|h| h.bytes).sum();
        let asked = &mut self.asked;
        self.waiting.retain(|key, len| {
            let waits = on_screen + *len > BUDGET;
            if !waits {
                asked.remove(key);
            }
            waits
        });
    }

    /// Makes room for a font of `len` bytes under `key`, to be added on `pass`. Returns the keys
    /// to remove from the context (empty when it already fits), or `None` when it cannot fit: the
    /// key then waits (see the module notes). A font larger than the whole budget is refused and
    /// stays asked for, so it is not fetched again; it is marked refused so it no longer shows as
    /// loading.
    pub(super) fn make_room(&mut self, key: &str, len: usize, pass: u64) -> Option<Vec<String>> {
        if len > BUDGET {
            self.refused.insert(key.to_owned());
            return None;
        }
        if self.bytes + len <= BUDGET {
            return Some(Vec::new());
        }
        let mut idle: Vec<_> = self.held.iter().filter(|(_, h)| is_idle(h, pass)).map(|(k, h)| (h.last_drawn, k.clone())).collect();
        idle.sort_unstable();
        let mut bytes = self.bytes;
        let mut dropped = Vec::new();
        for (_, k) in idle {
            if bytes + len <= REFILL {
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
        self.refused.remove(key);
        self.bytes += len;
        if let Some(old) = self.held.insert(key.to_owned(), Held { bytes: len, added: pass, last_drawn: pass }) {
            self.bytes -= old.bytes;
        }
    }

    fn any_idle(&self, pass: u64) -> bool {
        self.held.values().any(|h| is_idle(h, pass))
    }
}

/// Not drawn on this pass or the one before. The page takes new fonts in before it draws its
/// cards, so a card on screen was last drawn on the previous pass.
fn is_idle(held: &Held, pass: u64) -> bool {
    held.last_drawn + 1 < pass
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

    #[test]
    fn releasing_a_waiting_font_clears_its_wait() {
        let mut fonts = PreviewFonts::default();
        for key in ["a", "b", "c", "d"] {
            hold(&mut fonts, key, 4 * MB, 1);
        }
        fonts.ask("e");
        assert!(fonts.make_room("e", 4 * MB, 2).is_none());
        assert!(fonts.waiting.contains_key("e"));
        fonts.release("e");
        assert!(!fonts.is_loading("e"));
        assert!(!fonts.waiting.contains_key("e"));
    }

    #[test]
    fn a_preview_refused_by_budget_stops_loading_and_is_not_asked_again() {
        let mut fonts = PreviewFonts::default();
        fonts.ask("big");
        assert!(fonts.is_loading("big"));
        assert!(fonts.make_room("big", BUDGET + 1, 1).is_none());
        assert!(!fonts.is_loading("big"), "a permanently refused preview kept showing as loading");
        assert!(!fonts.may_ask("big", 2), "a refused preview was requested again");
    }
}
