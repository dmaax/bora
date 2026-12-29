//! Translations (D-043) over `bora_engine::translations`: the `@tr` texts of the
//! `.slint` files are looked up in Prism's catalogs (`mmc_<lang>.qm` from its
//! translations server, or a local `<lang>.po`) by Prism's context and source
//! text, through the external-translator hook of Slint's core. The Language
//! page is `ui/pages/global/LanguagePage.cpp`.
//!
//! `.slint` files write Prism's source text with its `&` mnemonics and Slint
//! placeholders: `@tr("MainWindow" => "&About {}", name)` is looked up as
//! `MainWindow` / `&About %1`. Mnemonics are removed from what is shown.

use std::borrow::Cow;
use std::path::Path;
use std::sync::{Arc, RwLock};

use bora_engine::translations::{self, DEFAULT, FILES_URL, Languages};
use bora_qm::{Catalog, strip_mnemonics};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{LanguageRow, LanguageState, MainWindow};

/// The catalog in use, for texts set from Rust.
static CURRENT: RwLock<Option<Arc<Catalog>>> = RwLock::new(None);

/// Slint's `{}`, `{0}`, `{n}` and `{{`/`}}` as Qt's `%1`, `%n`, `{`, `}`.
fn to_qt(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut next = 1;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '{' if rest.starts_with('{') => {
                out.push('{');
                rest = &rest[1..];
            }
            '}' if rest.starts_with('}') => {
                out.push('}');
                rest = &rest[1..];
            }
            '{' => {
                let Some(end) = rest.find('}') else {
                    out.push('{');
                    continue;
                };
                let inner = rest[..end].trim();
                rest = &rest[end + 1..];
                if inner.is_empty() {
                    out.push_str(&format!("%{next}"));
                    next += 1;
                } else if let Ok(n) = inner.parse::<usize>() {
                    out.push_str(&format!("%{}", n + 1));
                } else {
                    out.push('%');
                    out.push_str(inner);
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// A Qt translation as a Slint format string: `%1`/`%L1` → `{0}`, `%n` →
/// `{n}`, braces escaped, mnemonics removed.
fn from_qt(text: &str) -> String {
    let text = strip_mnemonics(text);
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            '%' => {
                let mut j = i + 1;
                if chars.get(j) == Some(&'L') {
                    j += 1;
                }
                if chars.get(j) == Some(&'n') {
                    out.push_str("{n}");
                    i = j + 1;
                    continue;
                }
                let start = j;
                while j < chars.len() && j - start < 2 && chars[j].is_ascii_digit() {
                    j += 1;
                }
                match chars[start..j].iter().collect::<String>().parse::<usize>() {
                    Ok(n) if n >= 1 => {
                        out.push_str(&format!("{{{}}}", n - 1));
                        i = j;
                        continue;
                    }
                    _ => out.push('%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// `QCoreApplication::translate` for a Slint text: the catalog's text, or the source.
fn lookup(catalog: Option<&Catalog>, context: &str, source: &str, n: Option<i32>) -> String {
    let qt = to_qt(source);
    let found = catalog.and_then(|c| match n {
        Some(n) => c.ntranslate(context, &qt, "", n),
        None => c.translate(context, &qt, ""),
    });
    match found {
        Some(text) => from_qt(&text),
        None => strip_mnemonics(source),
    }
}

struct Texts(Option<Arc<Catalog>>);

impl tr::Translator for Texts {
    fn translate<'a>(&'a self, string: &'a str, context: Option<&'a str>) -> Cow<'a, str> {
        Cow::Owned(lookup(self.0.as_deref(), context.unwrap_or_default(), string, None))
    }

    fn ntranslate<'a>(&'a self, n: u64, singular: &'a str, plural: &'a str, context: Option<&'a str>) -> Cow<'a, str> {
        let n = i32::try_from(n).unwrap_or(i32::MAX);
        let catalog = self.0.as_deref();
        // Qt has one source for every plural form; untranslated, English's two.
        let found = catalog.and_then(|c| c.ntranslate(context.unwrap_or_default(), &to_qt(singular), "", n));
        Cow::Owned(match found {
            Some(text) => from_qt(&text),
            None => strip_mnemonics(if n == 1 { singular } else { plural }),
        })
    }
}

/// A text set from Rust, translated like `@tr` (Prism's source text); its
/// placeholders come back as `{0}`, `{1}`… in both cases.
pub fn tr(context: &str, source: &str) -> String {
    let current = CURRENT.read().ok().and_then(|c| c.clone());
    let qt = to_qt(source);
    let found = current.as_deref().and_then(|c| c.translate(context, &qt, ""));
    from_qt(&found.unwrap_or(qt)).replace("{{", "{").replace("}}", "}")
}

/// `selectLanguage`: use this language's texts from now on (every `@tr` is re-evaluated).
fn install(ui: &MainWindow, data: &Path, key: &str) {
    let catalog = match translations::catalog(Some(data), key) {
        Ok(c) => c.map(Arc::new),
        Err(e) => {
            eprintln!("Loading Application Language File for {key} failed: {e:#}");
            None
        }
    };
    if let Ok(mut current) = CURRENT.write() {
        current.clone_from(&catalog);
    }
    let set = |ctx: &i_slint_core::SlintContext| ctx.set_external_translator(Some(Box::new(Texts(catalog.clone()))));
    if let Err(e) = i_slint_core::with_global_context(|| Err(slint::PlatformError::NoPlatform), set) {
        eprintln!("Could not install the translations: {e}");
    }
    crate::menus::relabel(ui);
    crate::setup_wizard::relabel(ui);
}

/// Lists the languages with the one in use selected (`LanguageSelectionWidget`);
/// returns that language.
pub fn show_languages(ui: &MainWindow, data: &Path) -> anyhow::Result<String> {
    let state = ui.global::<LanguageState>();
    let languages = translations::languages(Some(data))?;
    let current = languages.list.iter().position(|l| l.key == languages.selected).map_or(-1, |i| i as i32);
    state.set_rows(ModelRc::new(VecModel::from(rows(&languages))));
    state.set_current(current);
    state.set_use_system_locale(languages.use_system_locale);
    let note = if languages.has_index { "" } else { "The list of languages has not been downloaded yet." };
    state.set_message(note.into());
    Ok(languages.selected)
}

/// The key of the selected row.
pub fn selected_language(ui: &MainWindow) -> Option<String> {
    let state = ui.global::<LanguageState>();
    state.get_rows().iter().nth(usize::try_from(state.get_current()).ok()?).map(|r| r.key.to_string())
}

fn rows(languages: &Languages) -> Vec<LanguageRow> {
    languages.list.iter().map(|l| LanguageRow { key: l.key.as_str().into(), name: l.name().into(), completeness: l.completeness().into(), details: l.tooltip().into() }).collect()
}

/// Downloads a language's file in the background, then uses it if it is still the one chosen.
fn update(ui: &MainWindow, data: &Path, key: String) {
    let (weak, dir) = (ui.as_weak(), data.to_owned());
    std::thread::spawn(move || {
        let result = crate::accounts::block_on(translations::download_translation(Some(&dir), FILES_URL, &key));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<LanguageState>();
            let chosen = state.get_rows().iter().nth(state.get_current() as usize).map(|r| r.key.to_string());
            match result {
                Ok(_) => {
                    state.set_message("".into());
                    if chosen.as_deref() == Some(key.as_str()) || !state.get_shown() {
                        install(&ui, &dir, &key);
                    }
                }
                Err(e) => state.set_message(format!("Translations Download Failed: {e:#}").into()),
            }
        });
    });
}

pub fn setup(ui: &MainWindow, data: &Path) {
    // At start: the saved language at once, then Prism's index and the
    // language's file are refreshed in the background (Application.cpp).
    let saved = translations::languages(Some(data)).map(|l| l.selected).unwrap_or_else(|_| DEFAULT.into());
    install(ui, data, &saved);
    {
        let (weak, dir) = (ui.as_weak(), data.to_owned());
        std::thread::spawn(move || {
            let result = crate::accounts::block_on(translations::refresh(Some(&dir), FILES_URL));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                match result {
                    Ok(changed) => {
                        // The file changed, or the index chose the system's language.
                        if let Ok(languages) = translations::languages(Some(&dir))
                            && (changed || languages.selected != saved)
                        {
                            install(&ui, &dir, &languages.selected);
                        }
                    }
                    Err(e) => eprintln!("Translations Index Download Failed: {e:#}"),
                }
                // languageSettingChanged: the index may have chosen the system's language.
                crate::setup_wizard::languages_changed(&ui, &dir);
            });
        });
    }

    let state = ui.global::<LanguageState>();
    // The setting when the page was opened, used again on Cancel.
    let opened: std::rc::Rc<std::cell::RefCell<String>> = std::rc::Rc::default();

    let (weak, dir, was) = (ui.as_weak(), data.to_owned(), opened.clone());
    state.on_open(move || {
        let Some(ui) = weak.upgrade() else { return };
        match show_languages(&ui, &dir) {
            Ok(selected) => {
                *was.borrow_mut() = selected;
                ui.global::<LanguageState>().set_shown(true);
            }
            Err(e) => ui.set_status_text(format!("{e:#}").into()),
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_select(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<LanguageState>();
        let Some(row) = state.get_rows().iter().nth(i as usize) else { return };
        state.set_current(i);
        let key = row.key.to_string();
        install(&ui, &dir, &key);
        // updateLanguage: Prism downloads it again each time (a cached request).
        if key != DEFAULT {
            state.set_message("Downloading the translation…".into());
            update(&ui, &dir, key);
        } else {
            state.set_message("".into());
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_system_locale_toggled(move |on| {
        if let (Some(ui), Err(e)) = (weak.upgrade(), translations::set_use_system_locale(Some(&dir), on)) {
            ui.global::<LanguageState>().set_message(format!("{e:#}").into());
        }
    });

    state.on_open_help(|| {
        let _ = crate::mods::open_folder(Path::new(translations::TRANSLATIONS_URL));
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_save(move || {
        let Some(ui) = weak.upgrade() else { return };
        let state = ui.global::<LanguageState>();
        let Some(key) = selected_language(&ui) else {
            state.set_shown(false);
            return;
        };
        match translations::set_language(Some(&dir), &key) {
            Ok(()) => state.set_shown(false),
            Err(e) => state.set_message(format!("Not saved: {e:#}").into()),
        }
    });

    let (weak, dir) = (ui.as_weak(), data.to_owned());
    state.on_cancel(move || {
        let Some(ui) = weak.upgrade() else { return };
        // Unlike Prism, which keeps the language clicked until the next start (D-043).
        install(&ui, &dir, &opened.borrow());
        ui.global::<LanguageState>().set_shown(false);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_convert_between_slint_and_qt() {
        assert_eq!(to_qt("&About {}"), "&About %1");
        assert_eq!(to_qt("{} of {}"), "%1 of %2");
        assert_eq!(to_qt("{1} before {0}"), "%2 before %1");
        assert_eq!(to_qt("{n} mods"), "%n mods");
        assert_eq!(to_qt("the $\u{7b}{WORLD_PATH}} placeholder"), "the ${WORLD_PATH} placeholder");
        assert_eq!(from_qt("Über %1"), "Über {0}");
        assert_eq!(from_qt("%L2 / %1, %n Mods"), "{1} / {0}, {n} Mods");
        assert_eq!(from_qt("100% sicher, ${WORLD_PATH}"), "100% sicher, ${{WORLD_PATH}}");
        assert_eq!(from_qt("&Starten"), "Starten");
    }

    #[test]
    fn lookups_use_prism_source_texts() {
        let qm = bora_qm::write(
            &[
                bora_qm::Message { context: "MainWindow", source: "&Launch", comment: "", translations: vec!["&Starten"] },
                bora_qm::Message { context: "MainWindow", source: "&About %1", comment: "", translations: vec!["Ü&ber %1"] },
            ],
            &[],
            "de",
        );
        let catalog = Catalog::Qm(bora_qm::QmFile::parse(qm).unwrap());
        assert_eq!(lookup(Some(&catalog), "MainWindow", "&Launch", None), "Starten");
        assert_eq!(lookup(Some(&catalog), "MainWindow", "&About {}", None), "Über {0}");
        // Untranslated, or English: the source without its mnemonics.
        assert_eq!(lookup(Some(&catalog), "MainWindow", "Dele&te", None), "Delete");
        assert_eq!(lookup(None, "MainWindow", "Add Instanc&e...", None), "Add Instance...");
        let po = Catalog::Po(bora_qm::PoFile::parse("msgctxt \"MainWindow\"\nmsgid \"&Kill\"\nmsgstr \"&Beenden\"\n".as_bytes()).unwrap());
        assert_eq!(lookup(Some(&po), "MainWindow", "&Kill", None), "Beenden");
    }
}
