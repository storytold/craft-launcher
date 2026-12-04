//! Looking strings up in the language the UI is drawn in.

use std::cell::Cell;

use super::lang::{LANGUAGES, Lang};

thread_local! {
    /// Draw locale belongs to this renderer's thread, just like its font gate.
    /// New threads start in English until their own UI frame chooses a language.
    static CURRENT: Cell<usize> = const { Cell::new(0) };
}

/// Set the UI language for drawing (the shell calls this once per frame from the preference), so
/// widgets can translate without every call site carrying a language around.
/// This affects only the calling thread; background formatting can pass an explicit [`Lang`].
pub fn set_current(lang: Lang) {
    CURRENT.set(lang.index());
}

/// The language the UI is drawn in.
pub fn current() -> Lang {
    LANGUAGES.get(CURRENT.get()).map_or(Lang::EN, Lang)
}

/// Does `lang` have a catalog entry for this plain string? (English never does: it is the source.)
pub fn has(lang: Lang, s: &str) -> bool {
    lang.catalog().plain(s).is_some()
}

/// Translate an English UI string into the current language ([`tr`] with [`current`]).
pub fn t(s: &str) -> &str {
    tr(current(), s)
}

/// Translate an English UI string; unknown strings come back unchanged.
pub fn tr(lang: Lang, s: &str) -> &str {
    #[cfg(test)]
    strict::check(lang);
    lang.catalog().plain(s).unwrap_or(s)
}

/// Like [`tr`], for an English string that needs a disambiguating `context`.
pub fn tr_ctx<'a>(lang: Lang, context: &str, s: &'a str) -> &'a str {
    lang.catalog().contextual(context, s).unwrap_or_else(|| tr(lang, s))
}

/// A string keyed by its command id, falling back to the translation of the English `label`.
pub fn tr_id<'a>(lang: Lang, id: &str, label: &'a str) -> &'a str {
    lang.catalog().id(id).unwrap_or_else(|| tr(lang, label))
}

/// [`tr_id`] in the current language.
pub fn t_id<'a>(id: &str, label: &'a str) -> &'a str {
    tr_id(current(), id, label)
}

#[cfg(test)]
pub(crate) use strict::{StrictCjkDrawing, drew_cjk};

#[cfg(test)]
mod locale_tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn concurrent_rendering_threads_keep_their_own_draw_language() {
        set_current(Lang::ZH_CN);
        let english_ready = Barrier::new(2);
        let chinese_selected = Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let initial = current();
                set_current(Lang::EN);
                english_ready.wait();
                chinese_selected.wait();
                assert_eq!(initial, Lang::EN, "new renderers do not inherit another thread's draw language");
                assert_eq!(t("Settings"), tr(Lang::EN, "Settings"), "another renderer must not change this frame's language");
            });
            scope.spawn(|| {
                english_ready.wait();
                set_current(Lang::ZH_CN);
                chinese_selected.wait();
                assert_eq!(t("Settings"), tr(Lang::ZH_CN, "Settings"));
            });
        });
        assert_eq!(current(), Lang::ZH_CN, "child frames must not change their parent renderer's locale");
    }
}

/// `s` in upper case for the language the UI is drawn in ([`upper_in`] with [`current`]).
pub fn upper(s: &str) -> String {
    upper_in(current(), s)
}

/// `s` in upper case for `lang`. Rust's `to_uppercase` knows no language, and Turkish has a
/// dotted and a dotless i (`i` → `İ`, `ı` → `I`), so Turkish gets its own rule.
pub fn upper_in(lang: Lang, s: &str) -> String {
    if lang.code() == "tr" { upper_turkish(s) } else { s.to_uppercase() }
}

/// Words that stay English inside Turkish text and keep the English `i` → `I` (product and platform
/// names). Mixed-case words (`PhotoCraft`, `GitHub`, `macOS`) are recognised as names
/// without being listed.
const ENGLISH_WORDS: &[&str] = &["Craft", "Suite", "Launcher", "Discord", "Linux", "Windows", "Finder"];

/// Turkish upper case, word by word: names written in English (see [`ENGLISH_WORDS`]) keep the
/// English rule, so "LightCraft benzeri" becomes "LIGHTCRAFT BENZERİ". A suffix after an
/// apostrophe ("GitHub'da") is its own word and follows Turkish.
pub(super) fn upper_turkish(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut rest = s;
    while let Some(start) = rest.find(char::is_alphanumeric) {
        let (gap, tail) = rest.split_at(start);
        out.push_str(gap);
        let end = tail.find(|c: char| !c.is_alphanumeric()).unwrap_or(tail.len());
        let (word, after) = tail.split_at(end);
        if is_english_name(word) {
            out.push_str(&word.to_uppercase());
        } else {
            for c in word.chars() {
                match c {
                    'i' => out.push('İ'),
                    'ı' => out.push('I'),
                    c => out.extend(c.to_uppercase()),
                }
            }
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn is_english_name(word: &str) -> bool {
    ENGLISH_WORDS.contains(&word) || word.chars().skip(1).any(char::is_uppercase)
}

/// Fill `{name}` placeholders in one pass. Values and unknown placeholders stay as written.
pub fn fmt(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let filled = after.split_once('}').and_then(|(name, tail)| args.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v, tail)));
        if let Some((value, tail)) = filled {
            out.push_str(value);
            rest = tail;
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// A plural-aware string: `one`/`other` are the English forms (with `{n}` where the count goes),
/// and together (`one|other`) the key of the language's `@plural` row, which holds as many forms
/// as the language has. Without a row, English: `one` for 1, `other` for everything else.
pub fn trn(lang: Lang, n: u64, one: &str, other: &str) -> String {
    let idx = (lang.0.plural)(n);
    let english = if n == 1 { one } else { other };
    let text = lang.catalog().plural(&format!("{one}|{other}"), idx).unwrap_or(english);
    fmt(text, &[("n", &n.to_string())])
}

/// [`trn`] in the current language.
pub fn tn(n: u64, one: &str, other: &str) -> String {
    trn(current(), n, one, other)
}

/// Translate a status or error message for display (see the module docs). Unknown messages, and
/// the parts of a message a template's placeholders stand for (names, versions, reasons), stay
/// as they are.
pub fn message(lang: Lang, s: &str) -> String {
    lang.catalog().message(s).unwrap_or_else(|| s.to_string())
}

/// [`message`] in the current language, remembering the last answer: the status bar asks for the
/// same message every frame.
pub fn msg(s: &str) -> String {
    static LAST: std::sync::Mutex<Option<(&str, String, String)>> = std::sync::Mutex::new(None);
    let lang = current();
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((code, src, out)) = last.as_ref()
        && *code == lang.code()
        && src == s
    {
        return out.clone();
    }
    let out = message(lang, s);
    *last = Some((lang.code(), s.to_string(), out.clone()));
    out
}

/// A test-only strict drawing policy: while a [`StrictCjkDrawing`] guard is in scope, translating
/// text into a CJK language whose own face is not the one installed in the drawing context panics,
/// instead of quietly drawing tofu. It is how a unit test proves a frame cannot select Chinese
/// before the next pass's font gate has installed the face.
#[cfg(test)]
mod strict {
    use std::cell::Cell;

    use super::Lang;

    thread_local! {
        /// `Some(installed)` while the policy is on, where `installed` is the CJK language whose
        /// face the context has (`None` when it has no CJK face).
        static POLICY: Cell<Option<Option<Lang>>> = const { Cell::new(None) };
        /// Whether any CJK text was translated while the policy was on. Cleared by each guard.
        static DREW_CJK: Cell<bool> = const { Cell::new(false) };
    }

    /// Turns the strict policy on for this thread and restores the previous policy on drop.
    pub(crate) struct StrictCjkDrawing {
        previous: Option<Option<Lang>>,
    }

    impl StrictCjkDrawing {
        /// `installed` is the CJK language whose face the drawing context has, if any.
        pub(crate) fn on(installed: Option<Lang>) -> Self {
            DREW_CJK.with(|drawn| drawn.set(false));
            let previous = POLICY.with(|policy| policy.replace(Some(installed)));
            Self { previous }
        }
    }

    impl Drop for StrictCjkDrawing {
        fn drop(&mut self) {
            POLICY.with(|policy| policy.set(self.previous.take()));
        }
    }

    /// Called from [`super::tr`] before a string is drawn.
    pub(crate) fn check(lang: Lang) {
        let _ = POLICY.try_with(|policy| {
            let Some(installed) = policy.get() else { return };
            if !lang.needs_cjk_font() {
                return;
            }
            DREW_CJK.with(|drawn| drawn.set(true));
            assert_eq!(
                installed,
                Some(lang),
                "strict CJK drawing policy: {} text was drawn while the context had {:?}; a CJK face is drawable only after the font gate's next pass",
                lang.code(),
                installed.map(Lang::code),
            );
        });
    }

    /// Whether CJK text was translated while the most recent guard was on.
    pub(crate) fn drew_cjk() -> bool {
        DREW_CJK.with(|drawn| drawn.get())
    }
}
