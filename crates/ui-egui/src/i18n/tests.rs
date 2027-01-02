//! Tests for the i18n catalogs (format, duplicates, placeholders, plural forms, coverage) and the
//! lookups.

use std::collections::{BTreeSet, HashSet};

use super::catalog::{Catalog, unescape};
use super::lang::{name_sort_key, plural_bosnian, plural_czech, plural_east_slavic, plural_polish};
use super::{LANGUAGES, Lang, LangInfo, fmt, lang_from_tag, message, tr, trn};

#[test]
fn a_filled_in_value_is_never_read_as_a_placeholder() {
    assert_eq!(fmt("{name}: {error}", &[("name", "{error}"), ("error", "disk full")]), "{error}: disk full");
    assert_eq!(fmt("{a} and {a}", &[("a", "{a}")]), "{a} and {a}");
}

#[test]
fn placeholders_nobody_filled_stay_as_written() {
    assert_eq!(fmt("{a} {b} { {} }{", &[("a", "1")]), "1 {b} { {} }{");
    assert_eq!(fmt("{{a}", &[("a", "1")]), "{1");
}

/// Each catalog's rows as (line number, context, source, translation), split exactly as the
/// parser does: `trim_end` only, since a plain row *starts* with a TAB.
fn rows(lang: &LangInfo) -> Vec<(usize, &str, &str, &str)> {
    let mut out = Vec::new();
    for (i, line) in lang.source.lines().enumerate() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [context, source, translation] = fields.as_slice() else {
            panic!("{} line {}: expected 3 tab-separated fields: {line:?}", lang.code, i + 1);
        };
        out.push((i + 1, *context, *source, *translation));
    }
    out
}

/// Every catalog that carries rows (English is the built-in source, with no file of its own).
fn catalogs() -> impl Iterator<Item = &'static LangInfo> {
    LANGUAGES.iter().filter(|l| !l.source.is_empty())
}

/// The `{name}` placeholders a source or translation line carries, for comparison.
fn placeholders(template: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let Some(len) = rest[open..].find('}') else { break };
        let name = &rest[open + 1..open + len];
        if !name.is_empty() {
            out.insert(name.to_string());
        }
        rest = &rest[open + len + 1..];
    }
    out
}

#[test]
fn catalogs_have_rows_and_no_empty_translations() {
    for lang in catalogs() {
        let rows = rows(lang);
        assert!(rows.iter().filter(|r| r.1.is_empty()).count() > 50, "{}: plain rows were skipped", lang.code);
        for (line, _, source, translation) in rows {
            assert!(!source.is_empty() && !translation.is_empty(), "{} line {line}: empty field", lang.code);
        }
    }
}

#[test]
fn no_duplicate_keys() {
    for lang in catalogs() {
        let mut seen = HashSet::new();
        for (line, context, source, _) in rows(lang) {
            assert!(seen.insert((context, source)), "{} line {line}: duplicate key {context:?} {source:?}", lang.code);
        }
    }
}

#[test]
fn placeholders_match_in_translation() {
    for lang in catalogs() {
        for (line, context, source, translation) in rows(lang) {
            if context == "@id" {
                continue; // keyed by id: the English label isn't in the row
            }
            // Translations may reorder placeholders, but must keep each one.
            let (src, tgt) = (placeholders(source), placeholders(translation));
            assert_eq!(src, tgt, "{} line {line}: placeholders differ: {source:?} -> {translation:?}", lang.code);
        }
    }
}

#[test]
fn plural_forms_count_matches_language() {
    for lang in catalogs() {
        for (line, context, _, translation) in rows(lang) {
            if context == "@plural" {
                let forms = translation.split('|').count();
                assert_eq!(forms, lang.plural_forms, "{} line {line}: {translation:?}", lang.code);
            }
        }
        // The plural rule never asks for a form the catalog doesn't have.
        for n in 0..200 {
            assert!((lang.plural)(n) < lang.plural_forms, "{}: {n}", lang.code);
        }
    }
}

#[test]
fn every_msg_row_translates_its_own_text() {
    for lang in catalogs() {
        let cat = Catalog::parse(lang.source);
        for (line, context, source, translation) in rows(lang) {
            if context == "@msg" {
                assert_eq!(cat.message(&unescape(source)).as_deref(), Some(unescape(translation).as_str()), "{} line {line}", lang.code);
            }
        }
    }
}

/// The backend ends a download that got nothing with this English message, which is translated only
/// where it is shown, so the scan for UI literals never sees it.
#[test]
fn complete_catalogs_translate_the_nothing_downloaded_message() {
    let english = artcraft_launcher_core::protocol::NOTHING_DOWNLOADED;
    for lang in Lang::all().filter(|l| l.complete_menus()) {
        assert_ne!(message(lang, english), english, "{} shows it in English", lang.code());
    }
}

#[test]
fn ellipsis_preserved() {
    for lang in catalogs() {
        for (line, context, source, translation) in rows(lang) {
            if context.starts_with('@') {
                continue;
            }
            assert_eq!(source.ends_with('…'), translation.ends_with('…'), "{} line {line}: {source:?} -> {translation:?}", lang.code);
        }
    }
}

/// Every string the UI looks up by literal (`tl!("…")`, `t("…")`) in the language of each catalog
/// that claims to be complete.
#[test]
fn complete_catalogs_cover_every_ui_literal() {
    let sources = [
        include_str!("../app.rs"),
        include_str!("../bell.rs"),
        include_str!("../details.rs"),
        include_str!("../details_gallery.rs"),
        include_str!("../details_hero.rs"),
        include_str!("../details_manage.rs"),
        include_str!("../dialogs.rs"),
        include_str!("../card_parts.rs"),
        include_str!("../model.rs"),
        include_str!("../notes.rs"),
        include_str!("../nightly.rs"),
        include_str!("../settings.rs"),
        include_str!("../settings_appearance.rs"),
        include_str!("../settings_dialog.rs"),
        include_str!("../settings_general.rs"),
        include_str!("../settings_theme_builder.rs"),
        include_str!("../settings_theme_editor.rs"),
        include_str!("../settings_theme_library.rs"),
        include_str!("../settings_theme_preview.rs"),
        include_str!("../settings_theme_save.rs"),
        include_str!("../settings_theme_tiles.rs"),
        include_str!("../theme_builder.rs"),
        include_str!("../theme_draft.rs"),
        include_str!("../theme_suite.rs"),
        include_str!("../theme_suite_library.rs"),
        include_str!("../version_menu.rs"),
        include_str!("../views.rs"),
        include_str!("../widgets.rs"),
        // The desktop shell's tray menu and tooltip.
        include_str!("../../../../apps/artcraft-launcher/src/tray.rs"),
    ];
    let mut keys = BTreeSet::new();
    for source in sources {
        // `t("…")` calls, not `fmt(`, `.get(` and the like.
        for (i, _) in source.match_indices("t(\"") {
            if source[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.') {
                continue;
            }
            let start = i + 3;
            if let Some(len) = source[start..].find('"') {
                keys.insert(&source[start..start + len]);
            }
        }
        for (i, _) in source.match_indices("tl!(\"") {
            let start = i + 5;
            if let Some(len) = source[start..].find('"') {
                keys.insert(&source[start..start + len]);
            }
        }
    }
    assert!(keys.len() > 100, "found only {} UI literals", keys.len());
    // Plural keys: `tn(n, "one", "other")`, `trn(lang, n, "one", "other")`.
    let mut plurals = BTreeSet::new();
    for source in sources {
        for (i, call) in source.match_indices("tn(").chain(source.match_indices("trn(")) {
            if source[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') || source[i + call.len()..].starts_with(')') {
                continue;
            }
            let forms: Vec<&str> = source[i..].split('"').skip(1).step_by(2).take(2).collect();
            if let [one, other] = forms.as_slice() {
                plurals.insert(format!("{one}|{other}"));
            }
        }
    }
    assert!(plurals.len() >= 4, "found only {plurals:?}");
    for lang in Lang::all().filter(|l| l.complete_menus()) {
        let missing: Vec<_> = keys.iter().filter(|k| !super::has(lang, k)).collect();
        assert!(missing.is_empty(), "{} is missing translations for {missing:#?}", lang.code());
        let missing: Vec<_> = plurals.iter().filter(|k| lang.catalog().plural(k, 0).is_none()).collect();
        assert!(missing.is_empty(), "{} is missing @plural rows for {missing:#?}", lang.code());
    }
}

#[test]
fn complete_catalogs_translate_every_tagline() {
    for lang in Lang::all().filter(|l| l.complete_menus()) {
        for app in &artcraft_launcher_core::SUITE {
            assert_ne!(super::tr_ctx(lang, app.id, app.tagline), app.tagline, "{}: {}", lang.code(), app.id);
        }
    }
}

#[test]
fn update_all_accessible_name_starts_with_visible_caption_in_every_language() {
    for lang in Lang::all() {
        let caption = tr(lang, "Update all");
        let accessible_name = tr(lang, "Update all ({count})");
        assert!(accessible_name.starts_with(caption), "{}: {accessible_name:?} must start with {caption:?}", lang.code());
    }
}

#[test]
fn product_names_stay_in_english() {
    for lang in Lang::all() {
        for name in ["ArtCraft Launcher", "Craft App Suite", "Launcher"] {
            assert_eq!(tr(lang, name), name, "{}", lang.code());
        }
    }
}

#[test]
fn russian_plural_rule_works() {
    for n in [1, 21, 31, 101] {
        assert_eq!(plural_east_slavic(n), 0, "{n}");
    }
    for n in [2, 3, 4, 22, 23, 24, 102] {
        assert_eq!(plural_east_slavic(n), 1, "{n}");
    }
    for n in [0, 5, 11, 12, 13, 14, 15, 100, 111] {
        assert_eq!(plural_east_slavic(n), 2, "{n}");
    }
    assert_eq!(trn(Lang::RU, 21, "{n} day ago", "{n} days ago"), "21 день назад");
    assert_eq!(trn(Lang::RU, 3, "{n} day ago", "{n} days ago"), "3 дня назад");
}

#[test]
fn ukrainian_locales_and_plurals_work() {
    for tag in ["uk", "uk-UA", "uk_UA.UTF-8", "UK_ua"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::UK), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "uk-UA", "en-US"]), Some(Lang::UK));
    // Ukrainian counts share Russian's rule: 1 (but not 11) is "one", 2–4 (but not 12–14) "few",
    // everything else "many".
    assert_eq!(trn(Lang::UK, 1, "{n} app", "{n} apps"), "1 застосунок");
    assert_eq!(trn(Lang::UK, 3, "{n} app", "{n} apps"), "3 застосунки");
    assert_eq!(trn(Lang::UK, 5, "{n} app", "{n} apps"), "5 застосунків");
    assert_eq!(trn(Lang::UK, 21, "{n} day ago", "{n} days ago"), "21 день тому");
    assert_eq!(trn(Lang::UK, 22, "{n} day ago", "{n} days ago"), "22 дні тому");
    assert_eq!(trn(Lang::UK, 12, "{n} day ago", "{n} days ago"), "12 днів тому");
    // A key the Ukrainian catalog doesn't carry falls back to the English forms.
    assert_eq!(trn(Lang::UK, 3, "{n} unknown item", "{n} unknown items"), "3 unknown items");
    assert_eq!(super::tr_ctx(Lang::UK, "month", "Mar"), "бер.");
    assert_eq!(tr(Lang::UK, "{month} {day}, {year}"), "{day} {month} {year}");
    assert_eq!(message(Lang::UK, "PhotoCraft updated to 0.5.0"), "Застосунок PhotoCraft оновлено до 0.5.0");
    assert_eq!(tr(Lang::UK, "Untranslated diagnostic"), "Untranslated diagnostic");
}

#[test]
fn czech_plural_rule_works() {
    for n in [0, 5, 11, 21, 22, 25] {
        assert_eq!(plural_czech(n), 2, "{n}");
    }
    assert_eq!(plural_czech(1), 0);
    for n in [2, 4] {
        assert_eq!(plural_czech(n), 1, "{n}");
    }
    assert_eq!(trn(Lang::CS, 1, "{n} app", "{n} apps"), "1 aplikace");
    assert_eq!(trn(Lang::CS, 2, "{n} app", "{n} apps"), "2 aplikace");
    assert_eq!(trn(Lang::CS, 5, "{n} app", "{n} apps"), "5 aplikací");
}

#[test]
fn polish_plural_rule_works() {
    // Polish says "one" only for 1 itself: 21, 31 and 101 take "many", unlike Russian.
    assert_eq!(plural_polish(1), 0);
    for n in [2, 3, 4, 22, 23, 24, 102, 122] {
        assert_eq!(plural_polish(n), 1, "{n}");
    }
    for n in [0, 5, 11, 12, 13, 14, 15, 21, 25, 31, 100, 101, 111, 112] {
        assert_eq!(plural_polish(n), 2, "{n}");
    }
    assert_eq!(trn(Lang::PL, 1, "{n} app", "{n} apps"), "1 aplikacja");
    assert_eq!(trn(Lang::PL, 3, "{n} app", "{n} apps"), "3 aplikacje");
    assert_eq!(trn(Lang::PL, 22, "{n} app", "{n} apps"), "22 aplikacje");
    assert_eq!(trn(Lang::PL, 5, "{n} app", "{n} apps"), "5 aplikacji");
    assert_eq!(trn(Lang::PL, 21, "{n} app", "{n} apps"), "21 aplikacji");
    // A key the Polish catalog doesn't carry falls back to the English forms.
    assert_eq!(trn(Lang::PL, 3, "{n} unknown item", "{n} unknown items"), "3 unknown items");
}

#[test]
fn untranslated_plurals_fall_back_to_english_by_count() {
    // Russian's rule says "one" for 21, but English says "other".
    assert_eq!(trn(Lang::RU, 21, "{n} unknown item", "{n} unknown items"), "21 unknown items");
    assert_eq!(trn(Lang::RU, 1, "{n} unknown item", "{n} unknown items"), "1 unknown item");
    assert_eq!(trn(Lang::EN, 0, "{n} app", "{n} apps"), "0 apps");
}

#[test]
fn locale_tags_resolve() {
    for tag in ["cs", "cs-CZ", "cs_CZ.UTF-8", "CS_cz"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::CS), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "cs-CZ", "en-US"]), Some(Lang::CS));
    assert_eq!(lang_from_tag("pt_BR.UTF-8"), Some(Lang::PT_BR));
    assert_eq!(lang_from_tag("pt-BR"), Some(Lang::PT_BR));
    assert_eq!(lang_from_tag("pt"), Some(Lang::PT_BR));
    assert_eq!(lang_from_tag("ru_RU.UTF-8"), Some(Lang::RU));
    assert_eq!(lang_from_tag("ru-RU"), Some(Lang::RU));
    assert_eq!(lang_from_tag("en-US"), Some(Lang::EN));
    assert_eq!(lang_from_tag("C"), Some(Lang::EN));
    assert_eq!(lang_from_tag("C.UTF-8"), Some(Lang::EN));
    assert_eq!(lang_from_tag("POSIX"), Some(Lang::EN));
    assert_eq!(lang_from_tag("xx-XX"), None);
    assert_eq!(lang_from_tag(""), None);
    assert_eq!(super::detect::first_supported(["xx-XX", "ru-RU", "en-US"]), Some(Lang::RU));
}

#[test]
fn an_abusive_locale_tag_is_bounded() {
    // The web shell reads `#?lang=` straight from the URL. A tag of thousands of one-character
    // subtags must not trigger quadratic prefix allocation (CWE-400): it is rejected outright,
    // and resolution still falls back to English.
    let huge = "a-".repeat(100_000);
    assert_eq!(lang_from_tag(&huge), None);
    assert_eq!(super::detect::first_supported([huge.as_str(), "en-US"]), Some(Lang::EN));
    // An over-long single tag is rejected too, without scanning its whole length into candidates.
    assert_eq!(lang_from_tag(&"x".repeat(10_000)), None);
    // Legitimate multi-subtag tags still resolve.
    assert_eq!(lang_from_tag("zh-Hans-CN"), Some(Lang::ZH_CN));
}

#[test]
fn german_locales_resolve() {
    for tag in ["de", "de-DE", "de_DE.UTF-8", "de-AT", "de-CH", "de_CH.UTF-8", "DE_de"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::DE), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "de-DE", "en-US"]), Some(Lang::DE));
}

#[test]
fn german_counts_dates_and_messages_work() {
    assert_eq!(trn(Lang::DE, 1, "{n} app", "{n} apps"), "1 App");
    assert_eq!(trn(Lang::DE, 0, "{n} app", "{n} apps"), "0 Apps");
    assert_eq!(trn(Lang::DE, 21, "{n} day ago", "{n} days ago"), "vor 21 Tagen");
    assert_eq!(trn(Lang::DE, 1, "{n} day ago", "{n} days ago"), "vor 1 Tag");
    assert_eq!(super::tr_ctx(Lang::DE, "month", "Mar"), "März");
    assert_eq!(tr(Lang::DE, "{month} {day}, {year}"), "{day}. {month} {year}");
    assert_eq!(message(Lang::DE, "PhotoCraft updated to 0.5.0"), "PhotoCraft auf 0.5.0 aktualisiert");
    assert_eq!(tr(Lang::DE, "Untranslated diagnostic"), "Untranslated diagnostic");
}

#[test]
fn hungarian_locales_and_plurals_work() {
    for tag in ["hu", "hu-HU", "hu_HU.UTF-8", "HU_hu"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::HU), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "hu-HU", "en-US"]), Some(Lang::HU));
    // After a number the noun stays singular; 1 is still the "one" form.
    assert_eq!(trn(Lang::HU, 0, "{n} app", "{n} apps"), "0 alkalmazás");
    assert_eq!(trn(Lang::HU, 1, "{n} app", "{n} apps"), "1 alkalmazás");
    assert_eq!(trn(Lang::HU, 2, "{n} app", "{n} apps"), "2 alkalmazás");
    assert_eq!(trn(Lang::HU, 21, "{n} day ago", "{n} days ago"), "21 napja");
    assert_eq!(trn(Lang::HU, 1, "{n} day ago", "{n} days ago"), "1 napja");
    assert_eq!(super::tr_ctx(Lang::HU, "month", "Mar"), "márc.");
    assert_eq!(tr(Lang::HU, "{month} {day}, {year}"), "{year}. {month} {day}.");
    assert_eq!(message(Lang::HU, "PhotoCraft updated to 0.5.0"), "PhotoCraft frissítve. Verzió: 0.5.0");
    assert_eq!(tr(Lang::HU, "Untranslated diagnostic"), "Untranslated diagnostic");
}

#[test]
fn french_locales_and_plurals_work() {
    for tag in ["fr", "fr-FR", "fr_CA.UTF-8", "fr-BE", "FR_ch"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::FR), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "fr-FR", "en-US"]), Some(Lang::FR));
    // 0 and 1 are singular in French, unlike English.
    assert_eq!(trn(Lang::FR, 0, "{n} app", "{n} apps"), "0 application");
    assert_eq!(trn(Lang::FR, 1, "{n} app", "{n} apps"), "1 application");
    assert_eq!(trn(Lang::FR, 2, "{n} app", "{n} apps"), "2 applications");
    assert_eq!(trn(Lang::FR, 3, "{n} day ago", "{n} days ago"), "il y a 3 jours");
}

#[test]
fn spanish_locales_and_plurals_work() {
    for tag in ["es", "es-ES", "es_MX.UTF-8", "es-419", "es-PA", "ES_ar"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::ES), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "es-PA", "en-US"]), Some(Lang::ES));
    // Only 1 is singular in Spanish, as in English.
    assert_eq!(trn(Lang::ES, 0, "{n} app", "{n} apps"), "0 aplicaciones");
    assert_eq!(trn(Lang::ES, 1, "{n} app", "{n} apps"), "1 aplicación");
    assert_eq!(trn(Lang::ES, 3, "{n} day ago", "{n} days ago"), "hace 3 días");
    assert_eq!(tr(Lang::ES, "{month} {day}, {year}"), "{day} {month} {year}");
    assert_eq!(message(Lang::ES, "PhotoCraft updated to 0.5.0"), "PhotoCraft actualizada a 0.5.0");
}

/// Bosnian locale tags resolve to Bosnian, its plural rule picks `one`, `few` and `other` at the
/// edges (21 is `one`, 12–14 are `other`), and counts, dates and messages read in Bosnian.
#[test]
fn bosnian_locales_and_plurals_work() {
    for tag in ["bs", "bs-BA", "bs_BA.UTF-8", "bs-Latn-BA", "BS_ba"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::BS), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "bs-BA", "en-US"]), Some(Lang::BS));
    for n in [1, 21, 101] {
        assert_eq!(plural_bosnian(n), 0, "{n}");
    }
    for n in [2, 3, 4, 22, 104] {
        assert_eq!(plural_bosnian(n), 1, "{n}");
    }
    for n in [0, 5, 11, 12, 14, 15, 100, 111] {
        assert_eq!(plural_bosnian(n), 2, "{n}");
    }
    assert_eq!(trn(Lang::BS, 1, "{n} app", "{n} apps"), "1 aplikacija");
    assert_eq!(trn(Lang::BS, 3, "{n} app", "{n} apps"), "3 aplikacije");
    assert_eq!(trn(Lang::BS, 5, "{n} app", "{n} apps"), "5 aplikacija");
    assert_eq!(trn(Lang::BS, 21, "{n} day ago", "{n} days ago"), "prije 21 dan");
    assert_eq!(tr(Lang::BS, "{month} {day}, {year}"), "{day}. {month} {year}.");
    assert_eq!(super::tr_ctx(Lang::BS, "month", "Mar"), "mar");
    assert_eq!(super::tr_ctx(Lang::BS, "month", "May"), "maj");
    assert_eq!(message(Lang::BS, "PhotoCraft updated to 0.5.0"), "PhotoCraft je ažuriran na 0.5.0");
}

#[test]
fn polish_locales_resolve() {
    for tag in ["pl", "pl-PL", "pl_PL.UTF-8", "PL_pl"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::PL), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "pl-PL", "en-US"]), Some(Lang::PL));
}

#[test]
fn italian_locales_and_plurals_work() {
    for tag in ["it", "it-IT", "it_IT.UTF-8", "it-CH", "it_CH.UTF-8", "IT_it"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::IT), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "it-IT", "en-US"]), Some(Lang::IT));
    // Only 1 is singular in Italian, as in English; "app" doesn't change in the plural.
    assert_eq!(trn(Lang::IT, 1, "{n} app", "{n} apps"), "1 app");
    assert_eq!(trn(Lang::IT, 0, "{n} app", "{n} apps"), "0 app");
    assert_eq!(trn(Lang::IT, 21, "{n} day ago", "{n} days ago"), "21 giorni fa");
    assert_eq!(trn(Lang::IT, 1, "{n} day ago", "{n} days ago"), "1 giorno fa");
    assert_eq!(super::tr_ctx(Lang::IT, "month", "May"), "mag");
    assert_eq!(tr(Lang::IT, "{month} {day}, {year}"), "{day} {month} {year}");
    assert_eq!(message(Lang::IT, "PhotoCraft updated to 0.5.0"), "PhotoCraft aggiornata a 0.5.0");
    // The desktop shell builds this one, so the literal scan doesn't cover it.
    assert_eq!(
        message(Lang::IT, "ArtCraft Launcher couldn't start its window on Direct3D 12: boom"),
        "ArtCraft Launcher non è riuscito ad aprire la sua finestra con Direct3D 12: boom"
    );
}

#[test]
fn chinese_locales_respect_the_script() {
    for tag in ["zh", "zh-CN", "zh_CN.UTF-8", "zh-SG", "zh-Hans", "zh-Hans-CN", "zh-Hans-HK", "ZH_cn"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::ZH_CN), "{tag}");
    }
    for tag in ["zh-TW", "zh-HK", "zh-MO", "zh-Hant", "zh-Hant-CN", "zh-Hant-SG", "zh_TW.UTF-8", "ZH_hant"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::ZH_TW), "{tag}");
    }
    // An explicit script wins over the region.
    assert_eq!(lang_from_tag("zh-Hans-TW"), Some(Lang::ZH_CN));
    // A Traditional Chinese system that also lists English gets Traditional Chinese.
    assert_eq!(super::detect::first_supported(["zh-Hant-TW", "en-US"]), Some(Lang::ZH_TW));
    // A region with no explicit script and no Traditional Chinese convention stays unsupported.
    assert_eq!(lang_from_tag("zh-MY"), None);
}

#[test]
fn chinese_counts_and_english_fallback_work() {
    for n in [0, 1, 2, 11, 100] {
        assert_eq!(trn(Lang::ZH_CN, n, "{n} app", "{n} apps"), format!("{n} 个应用"));
        assert_eq!(trn(Lang::ZH_CN, n, "{n} min ago", "{n} min ago"), format!("{n} 分钟前"));
    }
    assert_eq!(trn(Lang::ZH_CN, 2, "{n} unknown item", "{n} unknown items"), "2 unknown items");
    assert_eq!(tr(Lang::ZH_CN, "Untranslated diagnostic"), "Untranslated diagnostic");
    assert_eq!(message(Lang::ZH_CN, "PhotoCraft updated to 0.5.0"), "PhotoCraft 已更新至 0.5.0");
}

#[test]
fn traditional_chinese_locales_and_counts_work() {
    for tag in ["zh-TW", "zh-HK", "zh-MO", "zh-Hant", "zh-Hant-TW", "zh_TW.UTF-8", "ZH_hant"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::ZH_TW), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["zh-Hant-TW", "en-US"]), Some(Lang::ZH_TW));
    // Traditional Chinese has one plural form.
    for n in [0, 1, 2, 11, 100] {
        assert_eq!(trn(Lang::ZH_TW, n, "{n} app", "{n} apps"), format!("{n} 個應用程式"));
        assert_eq!(trn(Lang::ZH_TW, n, "{n} min ago", "{n} min ago"), format!("{n} 分鐘前"));
        assert_eq!(trn(Lang::ZH_TW, n, "{n} day ago", "{n} days ago"), format!("{n} 天前"));
    }
    assert_eq!(trn(Lang::ZH_TW, 2, "{n} unknown item", "{n} unknown items"), "2 unknown items");
    assert_eq!(tr(Lang::ZH_TW, "Untranslated diagnostic"), "Untranslated diagnostic");
    assert_eq!(tr(Lang::ZH_TW, "{month} {day}, {year}"), "{year}年{month}{day}日");
    assert_eq!(super::tr_ctx(Lang::ZH_TW, "month", "Mar"), "3月");
    assert_eq!(tr(Lang::ZH_TW, "Settings"), "設定");
    assert_eq!(tr(Lang::ZH_TW, "Uninstall…"), "解除安裝…");
    // The product's "Launcher" tag stays in English (AGENTS.md).
    assert_eq!(tr(Lang::ZH_TW, "Launcher"), "Launcher");
    assert_eq!(message(Lang::ZH_TW, "PhotoCraft updated to 0.5.0"), "PhotoCraft 已更新至 0.5.0");
}

#[test]
fn japanese_locales_and_counts_work() {
    for tag in ["ja", "ja-JP", "ja_JP.UTF-8", "JA_jp"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::JA), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "ja-JP", "en-US"]), Some(Lang::JA));
    // Japanese has one plural form.
    for n in [0, 1, 2, 11, 100] {
        assert_eq!(trn(Lang::JA, n, "{n} app", "{n} apps"), format!("{n} 個のアプリ"));
        assert_eq!(trn(Lang::JA, n, "{n} day ago", "{n} days ago"), format!("{n} 日前"));
    }
    assert_eq!(trn(Lang::JA, 2, "{n} unknown item", "{n} unknown items"), "2 unknown items");
    assert_eq!(tr(Lang::JA, "Untranslated diagnostic"), "Untranslated diagnostic");
    assert_eq!(super::tr_ctx(Lang::JA, "month", "Mar"), "3月");
    assert_eq!(tr(Lang::JA, "{month} {day}, {year}"), "{year}年{month}{day}日");
    assert_eq!(message(Lang::JA, "PhotoCraft updated to 0.5.0"), "PhotoCraft を 0.5.0 に更新しました");
}

#[test]
fn georgian_locales_and_counts_work() {
    for tag in ["ka", "ka-GE", "ka_GE.UTF-8", "KA_ge"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::KA), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "ka-GE", "en-US"]), Some(Lang::KA));
    // After a number the noun stays singular, so both forms are the same; 1 is still "one".
    for n in [0, 1, 2, 21, 100] {
        assert_eq!(trn(Lang::KA, n, "{n} app", "{n} apps"), format!("{n} აპლიკაცია"));
        assert_eq!(trn(Lang::KA, n, "{n} day ago", "{n} days ago"), format!("{n} დღის წინ"));
    }
    assert_eq!(trn(Lang::KA, 2, "{n} unknown item", "{n} unknown items"), "2 unknown items");
    assert_eq!(tr(Lang::KA, "Untranslated diagnostic"), "Untranslated diagnostic");
    assert_eq!(super::tr_ctx(Lang::KA, "month", "Mar"), "მარ");
    assert_eq!(tr(Lang::KA, "{month} {day}, {year}"), "{day} {month}, {year}");
    assert_eq!(message(Lang::KA, "PhotoCraft updated to 0.5.0"), "PhotoCraft განახლდა ვერსიამდე 0.5.0");
    // Georgian has no letter case: no Mtavruli (U+1C90–U+1CBF) in the interface.
    assert!(!Lang::KA.0.source.chars().any(|c| ('\u{1c90}'..='\u{1cbf}').contains(&c)));
}

/// With the system's Chinese font installed, every UI family can draw the whole Simplified and
/// Traditional Chinese catalogs. Machines without one (CI, the web) skip this; the UI then stays
/// in English.
#[test]
fn system_font_covers_chinese_in_every_ui_family() {
    use egui::{FontFamily, FontId};
    for lang in [Lang::ZH_CN, Lang::ZH_TW] {
        if !crate::theme::cjk_font_available(lang) {
            continue;
        }
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, Some(lang));
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let text: String = lang
            .0
            .source
            .lines()
            .filter_map(|line| line.split('\t').nth(2))
            .flat_map(str::chars)
            .filter(|c| ('\u{3400}'..='\u{9fff}').contains(c))
            .collect();
        assert!(text.chars().count() > 500, "{}", lang.code());
        for family in [
            FontFamily::Proportional,
            FontFamily::Monospace,
            crate::theme::medium(),
            crate::theme::semibold(),
            crate::theme::display(),
            crate::theme::mono(),
            crate::theme::mono_bold(),
        ] {
            ctx.fonts_mut(|fonts| {
                assert!(fonts.has_glyphs(&FontId::new(14.0, family.clone()), &text), "{}: missing glyph in {family:?}", lang.code());
            });
        }
    }
}

/// With a system CJK font installed, every UI family can draw the whole Japanese catalog.
/// Machines without one (CI, the web) skip this.
#[test]
fn system_font_covers_japanese_in_every_ui_family() {
    use egui::{FontFamily, FontId};
    if !crate::theme::cjk_font_available(Lang::JA) {
        return;
    }
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx, Some(Lang::JA));
    let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
    output.textures_delta.clear();
    let text: String = Lang::JA
        .0
        .source
        .lines()
        .filter_map(|line| line.split('\t').nth(2))
        .flat_map(str::chars)
        .filter(|c| ('\u{3040}'..='\u{30ff}').contains(c) || ('\u{3400}'..='\u{9fff}').contains(c))
        .collect();
    assert!(text.chars().count() > 200);
    for family in [
        FontFamily::Proportional,
        FontFamily::Monospace,
        crate::theme::medium(),
        crate::theme::semibold(),
        crate::theme::display(),
        crate::theme::mono(),
        crate::theme::mono_bold(),
    ] {
        ctx.fonts_mut(|fonts| assert!(fonts.has_glyphs(&FontId::new(14.0, family.clone()), &text), "missing glyph in {family:?}"));
    }
}

/// With a system CJK font installed, every UI family can draw the whole Korean catalog.
/// Machines without one (CI, the web) skip this.
#[test]
fn system_font_covers_korean_in_every_ui_family() {
    use egui::{FontFamily, FontId};
    if !crate::theme::cjk_font_available(Lang::KO) {
        return;
    }
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx, Some(Lang::KO));
    let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
    output.textures_delta.clear();
    let text: String =
        Lang::KO.0.source.lines().filter_map(|line| line.split('\t').nth(2)).flat_map(str::chars).filter(|c| ('가'..='힣').contains(c)).collect();
    assert!(!text.is_empty());
    for family in [
        FontFamily::Proportional,
        FontFamily::Monospace,
        crate::theme::medium(),
        crate::theme::semibold(),
        crate::theme::display(),
        crate::theme::mono(),
        crate::theme::mono_bold(),
    ] {
        ctx.fonts_mut(|fonts| assert!(fonts.has_glyphs(&FontId::new(14.0, family.clone()), &text), "missing glyph in {family:?}"));
    }
}

/// With a system Georgian font installed, every UI family can draw the whole Georgian catalog.
/// Machines without one (the web, minimal Linux installs) skip this.
#[test]
fn system_font_covers_georgian_in_every_ui_family() {
    use egui::{FontFamily, FontId};
    if !crate::theme::cjk_font_available(Lang::KA) {
        return;
    }
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx, Some(Lang::KA));
    let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
    output.textures_delta.clear();
    let text: String = Lang::KA
        .0
        .source
        .lines()
        .filter_map(|line| line.split('\t').nth(2))
        .flat_map(str::chars)
        .filter(|c| ('\u{10d0}'..='\u{10ff}').contains(c))
        .collect();
    assert!(text.chars().count() > 1000);
    for family in [
        FontFamily::Proportional,
        FontFamily::Monospace,
        crate::theme::medium(),
        crate::theme::semibold(),
        crate::theme::display(),
        crate::theme::mono(),
        crate::theme::mono_bold(),
    ] {
        ctx.fonts_mut(|fonts| assert!(fonts.has_glyphs(&FontId::new(14.0, family.clone()), &text), "missing glyph in {family:?}"));
    }
}

#[test]
fn language_labels_come_from_the_registry() {
    use crate::settings::Settings;
    for lang in Lang::all().filter(|l| !l.needs_cjk_font()) {
        assert_eq!(Settings::language_label(lang.code(), None), lang.name());
    }
    // A CJK language is named in English, and its own name is added only while its face is the one
    // in the font stack: no other face draws it.
    assert_eq!(Settings::language_label(Lang::ZH_CN.code(), None), "Simplified Chinese");
    assert_eq!(Settings::language_label(Lang::ZH_CN.code(), Some(Lang::ZH_CN)), "Simplified Chinese (简体中文)");
    assert_eq!(Settings::language_label(Lang::ZH_TW.code(), None), "Traditional Chinese (Taiwan)");
    assert_eq!(Settings::language_label(Lang::ZH_TW.code(), Some(Lang::ZH_TW)), "Traditional Chinese (Taiwan) (繁體中文)");
    assert_eq!(Settings::language_label(Lang::JA.code(), Some(Lang::ZH_CN)), "Japanese");
    assert_eq!(Settings::language_label(Lang::JA.code(), Some(Lang::JA)), "Japanese (日本語)");
    assert_eq!(Settings::language_label(Lang::KO.code(), Some(Lang::JA)), "Korean");
    assert_eq!(Settings::language_label(Lang::KO.code(), Some(Lang::KO)), "Korean (한국어)");
    assert_eq!(Settings::language_label(Lang::KA.code(), None), "Georgian");
    assert_eq!(Settings::language_label(Lang::KA.code(), Some(Lang::KA)), "Georgian (ქართული)");
    assert_eq!(Settings::language_label(Settings::LANGUAGE_AUTO, None), "Automatic");
    assert_eq!(Settings::language_label("xx", None), "Automatic");
}

// The parser.

#[test]
fn parse_rows_of_every_kind() {
    let cat = Catalog::parse(
        "# comment\n\thello\tworld\nmenu\tOpen\tОткрыть\n@id\tfile.open\tОткрыть файл\n@plural\t{n} file|{n} files\t{n} файл|{n} файла|{n} файлов\n\
         @plural\t{n} app|{n} apps\t{n} 个应用\nbroken row\n",
    );
    assert_eq!(cat.plain("hello"), Some("world"));
    assert_eq!(cat.contextual("menu", "Open"), Some("Открыть"));
    assert_eq!(cat.id("file.open"), Some("Открыть файл"));
    assert_eq!(cat.plural("{n} file|{n} files", 0), Some("{n} файл"));
    assert_eq!(cat.plural("{n} file|{n} files", 2), Some("{n} файлов"));
    // One form serves every count.
    assert_eq!(cat.plural("{n} app|{n} apps", 1), Some("{n} 个应用"));
}

#[test]
fn unescape_works() {
    assert_eq!(unescape("hello\\tworld"), "hello\tworld");
    assert_eq!(unescape("line1\\nline2"), "line1\nline2");
    assert_eq!(unescape("backslash\\\\here"), "backslash\\here");
}

#[test]
fn message_templates_match_real_messages() {
    let cat = Catalog::parse(
        "@msg\tDownload cancelled\tСкачивание отменено\n\
         @msg\tCouldn't open {name}: {e}\tНе удалось открыть {name}: {e}\n\
         @msg\t{name} updated to {version}\t{name} обновлено до {version}\n\
         @msg\t{name} updated to {version} (no checksum)\t{name} обновлено до {version} (без суммы)\n\
         @msg\t{a}{b}\tnever\n",
    );
    assert_eq!(cat.message("Download cancelled").as_deref(), Some("Скачивание отменено"));
    assert_eq!(cat.message("Couldn't open PhotoCraft: no such file: x").as_deref(), Some("Не удалось открыть PhotoCraft: no such file: x"));
    assert_eq!(cat.message("PhotoCraft updated to 0.5.0").as_deref(), Some("PhotoCraft обновлено до 0.5.0"));
    // The template that spells out more of the message wins.
    assert_eq!(cat.message("PhotoCraft updated to 0.5.0 (no checksum)").as_deref(), Some("PhotoCraft обновлено до 0.5.0 (без суммы)"));
    // Placeholders never match nothing, and unknown messages aren't touched.
    assert_eq!(cat.message("Couldn't open : x"), None);
    assert_eq!(cat.message("Something else"), None);
    assert_eq!(message(Lang::EN, "Something else"), "Something else");
}

#[test]
fn complete_catalogs_translate_package_formats() {
    use artcraft_launcher_core::PackageKind;
    let kinds = [
        PackageKind::Msi,
        PackageKind::PortableZip,
        PackageKind::Dmg,
        PackageKind::Deb,
        PackageKind::Rpm,
        PackageKind::ArchPkg,
        PackageKind::Flatpak,
        PackageKind::FreeBsdPkg,
        PackageKind::TarGz,
    ];
    for lang in Lang::all().filter(|l| l.complete_menus()) {
        for kind in kinds {
            assert!(super::has(lang, kind.label()), "{}: {}", lang.code(), kind.label());
        }
    }
}

/// The Settings picker lists English first, then every other language by its own name with accents
/// folded (Bosanski under B, Čeština under C), Latin names before Cyrillic and Cyrillic before CJK.
#[test]
fn picker_lists_english_first_then_names_alphabetically() {
    let order = Lang::for_picker();
    assert_eq!(order.first().map(|l| l.code()), Some("en"));
    assert_eq!(order.len(), Lang::all().count());
    let keys: Vec<String> = order[1..].iter().map(|l| name_sort_key(l.name())).collect();
    assert!(keys.windows(2).all(|w| w[0] <= w[1]), "{keys:?}");
    let pos = |code: &str| order.iter().position(|l| l.code() == code).unwrap_or_else(|| panic!("{code} registered"));
    assert!(pos("bs") < pos("cs"), "Bosanski sorts under B");
    assert!(pos("cs") < pos("de"), "Čeština sorts under C, not after Z");
    assert!(pos("fr") < pos("hu"), "Magyar sorts under M, not under its code");
    assert!(pos("pt-BR") < pos("ru"), "Latin names come before Cyrillic");
    assert!(pos("ru") < pos("ja"), "Cyrillic names come before CJK");
    assert_eq!(name_sort_key("Čeština"), "cestina");
}

#[test]
fn korean_system_locale_and_saved_preference_use_the_same_catalog() {
    use crate::Settings;
    for tag in ["ko", "ko-KR", "ko_KR.UTF-8", "KO-kr"] {
        assert_eq!(lang_from_tag(tag), Some(Lang::KO), "{tag}");
    }
    assert_eq!(super::detect::first_supported(["xx-XX", "ko-KR", "en-US"]), Some(Lang::KO));
    let settings = Settings { language: Lang::KO.code().to_owned(), ..Settings::default() };
    let saved = serde_json::to_string(&settings).unwrap();
    let restored: Settings = serde_json::from_str(&saved).unwrap();
    assert_eq!(Lang::from_code(&restored.language), Some(Lang::KO));
    for n in [0, 1, 2, 21] {
        assert_eq!(trn(Lang::KO, n, "{n} app", "{n} apps"), format!("앱 {n}개"));
        assert_eq!(trn(Lang::KO, n, "{n} day ago", "{n} days ago"), format!("{n}일 전"));
    }
    assert_eq!(tr(Lang::KO, "Check for updates"), "업데이트 확인");
    assert_eq!(super::tr_ctx(Lang::KO, "month", "May"), "5월");
    assert_eq!(super::tr_ctx(Lang::KO, "photocraft", "Curves and type layers"), "곡선과 문자 레이어");
    assert_eq!(super::tr_ctx(Lang::KO, "photocraft", "A new caption"), "A new caption");
    assert_eq!(message(Lang::KO, "Desktop shortcut created for PhotoCraft"), "PhotoCraft 바탕 화면 바로 가기를 만들었습니다");
}
