//! Search scopes for the header search: a query that starts with `apps:`, `fonts:` or `plugins:`
//! searches only that section, and the section then lists more results than its share of the
//! mixed list. The scope buttons in the results popup write the same prefix into the field, so
//! the typed text is the only state.
//!
//! Invariants: the keywords are fixed English words, like the qualifiers of a code search, and
//! are not translated; text before a colon that is not a keyword is part of the query.

/// One section of the search results.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Scope {
    Apps,
    Fonts,
    Extensions,
}

/// How many results a section lists when the query is scoped to it. The rows are not
/// virtualised, so the list stays bounded.
pub(crate) const SCOPED_LIMIT: usize = 50;

impl Scope {
    pub(crate) const ALL: [Scope; 3] = [Scope::Apps, Scope::Fonts, Scope::Extensions];

    /// The keyword a scope button writes before the colon.
    pub(crate) fn keyword(self) -> &'static str {
        match self {
            Scope::Apps => "apps",
            Scope::Fonts => "fonts",
            Scope::Extensions => "plugins",
        }
    }

    /// The section's heading, which is also its button's text.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Scope::Apps => tl!("Apps"),
            Scope::Fonts => tl!("Fonts"),
            Scope::Extensions => tl!("Extensions"),
        }
    }

    fn from_keyword(word: &str) -> Option<Scope> {
        let is = |keyword: &str| word.eq_ignore_ascii_case(keyword);
        if is("apps") {
            Some(Scope::Apps)
        } else if is("fonts") {
            Some(Scope::Fonts)
        } else if is("plugins") || is("extensions") {
            Some(Scope::Extensions)
        } else {
            None
        }
    }

    /// How many results this section lists: `shared` in the mixed list, more when `active` is it.
    pub(crate) fn limit(self, active: Option<Scope>, shared: usize) -> usize {
        if active == Some(self) { SCOPED_LIMIT } else { shared }
    }
}

/// The sections this build offers: no Fonts on the web build, Extensions only with its flag.
/// A keyword for a section that is not offered is plain query text.
pub(crate) fn available(extensions: bool) -> Vec<Scope> {
    Scope::ALL
        .into_iter()
        .filter(|scope| match scope {
            Scope::Apps => true,
            Scope::Fonts => cfg!(not(target_arch = "wasm32")),
            Scope::Extensions => extensions,
        })
        .collect()
}

/// What the results say when nothing matches: the scoped section's own text, so a fonts or
/// extensions search does not name apps.
pub(crate) fn none_found(scope: Option<Scope>) -> &'static str {
    match scope {
        None | Some(Scope::Apps) => tl!("No apps match"),
        Some(Scope::Fonts) => tl!("No fonts found"),
        Some(Scope::Extensions) => tl!("No matching extensions"),
    }
}

/// The scope `text` starts with, when it is one of `available`, and the query after it. Without
/// such a scope the whole text is the query. The query is trimmed either way.
pub(crate) fn split<'a>(text: &'a str, available: &[Scope]) -> (Option<Scope>, &'a str) {
    let text = text.trim();
    text.split_once(':')
        .and_then(|(word, rest)| Some((Scope::from_keyword(word.trim_end())?, rest)))
        .filter(|(scope, _)| available.contains(scope))
        .map_or((None, text), |(scope, rest)| (Some(scope), rest.trim()))
}

/// `text` with its scope replaced by `scope`: what a scope button writes into the search field.
pub(crate) fn with_scope(text: &str, scope: Option<Scope>, available: &[Scope]) -> String {
    let query = split(text, available).1;
    match scope {
        Some(scope) => format!("{}: {query}", scope.keyword()),
        None => query.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keyword_before_the_colon_scopes_the_rest_of_the_query() {
        assert_eq!(split("fonts: nue", &Scope::ALL), (Some(Scope::Fonts), "nue"));
        assert_eq!(split("  Apps:craft ", &Scope::ALL), (Some(Scope::Apps), "craft"));
        assert_eq!(split("plugins :", &Scope::ALL), (Some(Scope::Extensions), ""));
        assert_eq!(split("extensions: dark", &Scope::ALL).0, split("plugins: dark", &Scope::ALL).0);
    }

    #[test]
    fn other_text_before_a_colon_stays_in_the_query() {
        assert_eq!(split("ratio: 16:9", &Scope::ALL), (None, "ratio: 16:9"));
        assert_eq!(split("fonts", &Scope::ALL), (None, "fonts"));
    }

    #[test]
    fn a_scope_this_build_does_not_offer_is_plain_text() {
        assert_eq!(split("fonts: nue", &[Scope::Apps]), (None, "fonts: nue"));
    }

    #[test]
    fn a_scope_button_swaps_or_removes_the_prefix_and_keeps_the_query() {
        let scoped = with_scope("apps: nue", Some(Scope::Fonts), &Scope::ALL);
        assert_eq!(split(&scoped, &Scope::ALL), (Some(Scope::Fonts), "nue"));
        assert_eq!(with_scope(&scoped, None, &Scope::ALL), "nue");
        assert_eq!(split(&with_scope("nue", Some(Scope::Apps), &Scope::ALL), &Scope::ALL), (Some(Scope::Apps), "nue"));
    }
}
