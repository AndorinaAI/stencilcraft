//! Application localization backed by `craft_i18n`, with legacy ISO 639 tag
//! normalization (`iw` -> `he`, `ji` -> `yi`, `in` -> `id`) and RTL detection.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use craft_i18n::{Direction, I18n, Lang};

pub const SYSTEM: &str = "auto";

include!(concat!(env!("OUT_DIR"), "/craft_i18n.rs"));

/// Known RTL primary language codes when only a tag is available before or outside lookup.
const RTL_CODES: &[&str] = &[
    "ar", "arc", "ckb", "dv", "fa", "he", "iw", "ji", "nqo", "ps", "sd", "syr", "ug", "ur", "yi",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Language {
    pub lang: Lang,
    pub code: &'static str,
    pub name: &'static str,
    pub direction: Direction,
}

thread_local! {
    static CURRENT: Cell<Lang> = const { Cell::new(Lang::EN) };
}

fn init_i18n() -> Arc<I18n> {
    let mut offered = Vec::new();
    let mut seen = BTreeSet::new();
    for &(code, _shared, app) in CRAFT_I18N {
        if app.trim().is_empty() {
            continue;
        }
        let normalized = code.to_ascii_lowercase();
        if seen.insert(normalized.clone()) {
            offered.push(normalized);
        }
    }
    let refs: Vec<&str> = offered.iter().map(String::as_str).collect();
    let (catalog, problems) = I18n::new(CRAFT_I18N, &refs);
    for problem in problems {
        log::warn!("craft-i18n init: {problem}");
    }
    Arc::new(catalog)
}

/// Shared catalog handle handed to `craft_host::Host` and app translations.
pub fn shared() -> Arc<I18n> {
    Arc::clone(catalog_lock())
}

fn catalog_lock() -> &'static Arc<I18n> {
    static CATALOG: OnceLock<Arc<I18n>> = OnceLock::new();
    CATALOG.get_or_init(init_i18n)
}

/// All offered languages (`en` first, followed by embedded catalogs in order).
pub fn languages() -> &'static [Language] {
    static LANGS: OnceLock<Vec<Language>> = OnceLock::new();
    LANGS
        .get_or_init(|| {
            let catalog = catalog_lock().as_ref();
            let mut list = Vec::new();
            for lang in catalog.languages() {
                let code = catalog.code(lang);
                let name = catalog.name(lang);
                let direction = if catalog.rtl(lang) {
                    Direction::Rtl
                } else {
                    Direction::Ltr
                };
                list.push(Language {
                    lang,
                    code,
                    name,
                    direction,
                });
            }
            list
        })
        .as_slice()
}

pub fn current() -> Lang {
    CURRENT.get()
}

pub fn set_current(lang: Lang) {
    CURRENT.set(lang);
}

pub fn code(lang: Lang) -> &'static str {
    languages()
        .iter()
        .find(|entry| entry.lang == lang)
        .map_or("en", |entry| entry.code)
}

pub fn is_rtl_code(code: &str) -> bool {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let stripped = lower.split(['.', '@']).next().unwrap_or("");
    let normalized = normalize_legacy_tag(stripped);
    let mut parts = normalized.split(['-', '_']).filter(|s| !s.is_empty());
    let Some(primary) = parts.next() else {
        return false;
    };
    if matches!(primary, "x" | "i") {
        return false;
    }
    if RTL_CODES.contains(&primary) {
        return true;
    }
    if parts.any(|sub| matches!(sub, "arab" | "hebr" | "syrc" | "thaa" | "nkoo" | "adlm")) {
        return true;
    }
    craft_i18n::direction(normalized.as_ref()) == Direction::Rtl
}

pub fn is_rtl_lang(lang: Lang) -> bool {
    catalog_lock().rtl(lang) || is_rtl_code(code(lang))
}

/// Normalizes retired ISO 639-1 language subtags (`iw` -> `he`, `ji` -> `yi`, `in` -> `id`).
pub fn normalize_legacy_tag(tag: &str) -> Cow<'_, str> {
    let trimmed = tag.trim();
    if trimmed.is_empty() {
        return Cow::Borrowed("");
    }
    let sep_idx = trimmed.find(['-', '_', '.', '@']);
    let (primary, rest) = match sep_idx {
        Some(idx) => (&trimmed[..idx], &trimmed[idx..]),
        None => (trimmed, ""),
    };
    let mapped = match primary.to_ascii_lowercase().as_str() {
        "iw" => Some("he"),
        "ji" => Some("yi"),
        "in" => Some("id"),
        _ => None,
    };
    match mapped {
        Some(replacement) => Cow::Owned(format!("{replacement}{rest}")),
        None => Cow::Borrowed(trimmed),
    }
}

fn match_tag_with_legacy(catalog: &I18n, raw: &str) -> Option<Lang> {
    // Let the shared negotiator preserve script boundaries and reject invalid/oversized tags.
    // Stripping subtags again here could return a script-incompatible catalog.
    catalog.match_tag(normalize_legacy_tag(raw).as_ref())
}

pub fn resolve(pref: &str) -> Lang {
    let catalog = shared();
    let trimmed = pref.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(SYSTEM) {
        // Match the shared POSIX preference order, retaining the app's legacy language aliases.
        #[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
        if let Ok(value) = std::env::var("LANGUAGE")
            && let Some(lang) = value
                .split(':')
                .find_map(|tag| match_tag_with_legacy(&catalog, tag))
        {
            return lang;
        }
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(key)
                && !val.trim().is_empty()
                && let Some(lang) = match_tag_with_legacy(&catalog, &val)
            {
                return lang;
            }
        }
        return catalog.system_lang();
    }
    match_tag_with_legacy(&catalog, trimmed).unwrap_or(Lang::EN)
}

/// Translates `key` in the current UI language (`Lang::EN` returns `key`).
pub fn t(key: &str) -> String {
    let lang = current();
    if lang == Lang::EN {
        return key.to_owned();
    }
    shared().t(lang, key).to_owned()
}

/// Translates `template` in the current UI language and interpolates `{name}` placeholders.
pub fn fill(template: &str, vars: &[(&str, &str)]) -> String {
    let lang = current();
    let translated = if lang == Lang::EN {
        template.to_owned()
    } else {
        shared().t(lang, template).to_owned()
    };
    craft_i18n::fmt(&translated, vars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_slovak_matches_display_language_tags() {
        if CRAFT_I18N.is_empty() {
            return;
        }
        for tag in ["sk", "sk-SK", "sk_SK.UTF-8"] {
            let lang = resolve(tag);
            assert_eq!(code(lang), "sk");
            assert_eq!(shared().name(lang), "Slovenčina");
            assert_eq!(shared().t(lang, "Save"), "Uložiť");
        }
    }

    #[test]
    fn normalizes_legacy_iso_tags() {
        assert_eq!(normalize_legacy_tag("iw").as_ref(), "he");
        assert_eq!(normalize_legacy_tag("IW-IL").as_ref(), "he-IL");
        assert_eq!(normalize_legacy_tag("iw_IL.UTF-8").as_ref(), "he_IL.UTF-8");
        assert_eq!(normalize_legacy_tag("ji").as_ref(), "yi");
        assert_eq!(normalize_legacy_tag("in-ID").as_ref(), "id-ID");
        assert_eq!(normalize_legacy_tag("en-US").as_ref(), "en-US");
    }

    #[test]
    fn detects_rtl_codes_and_ignores_private_use() {
        assert!(is_rtl_code("he"));
        assert!(is_rtl_code("he-IL"));
        assert!(is_rtl_code("iw"));
        assert!(is_rtl_code("iw_IL.UTF-8"));
        assert!(is_rtl_code("ar"));
        assert!(is_rtl_code("ku-Arab"));
        assert!(!is_rtl_code("en"));
        assert!(!is_rtl_code("en-US"));
        assert!(!is_rtl_code("x-he"));
        assert!(!is_rtl_code("i-klingon"));
    }

    #[test]
    fn english_is_always_available_and_ltr() {
        assert!(
            languages()
                .iter()
                .any(|l| l.code == "en" && l.direction == Direction::Ltr)
        );
        assert!(!is_rtl_lang(Lang::EN));
        assert_eq!(code(Lang::EN), "en");
    }

    #[test]
    fn resolves_hebrew_when_embedded_including_legacy_iw() {
        let catalog = shared();
        if let Some(he_lang) = catalog.from_code("he") {
            assert_eq!(resolve("he"), he_lang);
            assert_eq!(resolve("he-IL"), he_lang);
            assert_eq!(resolve("iw"), he_lang);
            assert_eq!(resolve("iw-IL"), he_lang);
            assert_eq!(resolve("iw_IL.UTF-8"), he_lang);
            assert!(is_rtl_lang(he_lang));
        }
    }

    #[test]
    fn locale_matching_respects_script_boundaries_and_legacy_aliases() {
        const EMBEDDED: &craft_i18n::Embedded = &[
            ("bs", "", ""),
            ("he", "", ""),
            ("zh-hans", "", ""),
            ("zh-hant", "", ""),
        ];
        let (catalog, _) = I18n::new(EMBEDDED, &["bs", "he", "zh-hans", "zh-hant"]);
        assert_eq!(match_tag_with_legacy(&catalog, "bs-Cyrl"), None);
        assert_eq!(
            match_tag_with_legacy(&catalog, "iw_IL.UTF-8"),
            catalog.from_code("he")
        );
        assert_eq!(
            match_tag_with_legacy(&catalog, "zh_CN.UTF-8"),
            catalog.from_code("zh-hans")
        );
        assert_eq!(
            match_tag_with_legacy(&catalog, "zh_TW.UTF-8"),
            catalog.from_code("zh-hant")
        );
    }

    /// Report the actual menu, tool and New Document display paths. The shared pseudo locale
    /// collects the English keys hit by these paths; a missing catalog row is informational.
    #[test]
    fn untranslated_report() {
        use crate::menus::{MenuEntry, MenuItem};
        use crate::{StencilApp, TopMenuAction, new_doc};

        fn visit(item: &MenuItem<TopMenuAction>, shown: &mut Vec<(String, String)>) {
            shown.push((item.label().to_owned(), item.shown_label()));
            if let Some(children) = item.children() {
                for entry in children {
                    if let MenuEntry::Item(child) = entry {
                        visit(child, shown);
                    }
                }
            }
        }

        let mut app = StencilApp::new(None);
        app.recent_files = vec!["Recent.stencilcraft".to_owned()];
        let previous = current();
        set_current(Lang::PSEUDO);
        let mut shown = Vec::new();
        for menu in crate::menus::build(&app) {
            visit(&menu, &mut shown);
        }
        let translated = |source: &str| {
            shown
                .iter()
                .any(|(key, label)| key == source && label.contains('⟦'))
        };
        assert!(translated("File"));
        assert!(translated("Design File Compatibility"));
        assert!(
            shown
                .iter()
                .any(|(key, label)| key == "Recent.stencilcraft" && label == key)
        );
        // The shared rail resolves its labels through the registered command catalog, not
        // through a label field on each RailTool. Check the real rail command references.
        let catalog = crate::framework::tool_catalog(Lang::PSEUDO)
            .expect("the shared tool command catalog registers");
        let tools = crate::build_tool_slots();
        assert!(!tools.is_empty());
        for tool in tools.iter().flat_map(|slot| &slot.tools) {
            assert!(
                catalog
                    .defs()
                    .iter()
                    .any(|def| { def.command == tool.command && def.label.contains('⟦') }),
                "a rail tool has no translated registered command"
            );
        }

        let mut document = new_doc::NewDocState::default();
        let mut saved = new_doc::Choice::default().recent();
        saved.name = "Recent".to_owned();
        document.saved.push(saved);
        let cards = document.cards(&[]);
        assert!(
            cards.iter().any(|card| card.title == "Recent"),
            "user preset names stay literal"
        );
        assert!(
            cards.iter().any(|card| card.title.contains('⟦')),
            "built-in presets are translated"
        );
        for (index, category) in new_doc::CATEGORIES.iter().enumerate() {
            let _ = t(category.title);
            document.tab = index + 1;
            let _ = document.cards(&[]);
        }
        let _ = fill("Recent ({count})", &[("count", "1")]);
        let _ = fill("Blank Document Presets ({count})", &[("count", "1")]);
        set_current(previous);

        let catalog = shared();
        let keys = catalog.looked_up();
        assert!(
            keys.len() > 100,
            "menu and tool scan produced only {} keys",
            keys.len()
        );
        if CRAFT_I18N.iter().all(|&(_, _, app)| app.trim().is_empty()) {
            eprintln!(
                "{} lookup keys; no embedded StencilCraft catalogs (set CRAFT_I18N_DIR)",
                keys.len()
            );
            return;
        }
        for problem in catalog.check_all() {
            eprintln!("catalog warning: {problem}");
        }
        for language in languages()
            .iter()
            .filter(|language| language.lang != Lang::EN)
        {
            let missing: Vec<_> = keys
                .iter()
                .filter(|key| catalog.get(language.lang, "", key).is_none())
                .collect();
            eprintln!(
                "{}: {}/{} keys missing (English fallback): {missing:?}",
                language.code,
                missing.len(),
                keys.len()
            );
        }
    }

    #[test]
    fn fill_formats_placeholders() {
        set_current(Lang::EN);
        assert_eq!(fill("Tool: {tool}", &[("tool", "Select")]), "Tool: Select");
    }
}
