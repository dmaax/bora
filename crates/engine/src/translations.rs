//! The launcher's languages: port of `translations/TranslationsModel.cpp`
//! and the settings of `ui/widgets/LanguageSelectionWidget.cpp` (`Language`,
//! `UseSystemLocale`).
//!
//! Prism downloads `index_v2.json` from its translations server into the
//! `translations` folder (metacache base `translations`), then the chosen
//! language's `.qm` as `mmc_<key>.qm`, checked against the index's SHA-1. A
//! `<key>.po` file in that folder is used instead of the `.qm`
//! (`POTranslator`). How the texts reach the window is the GUI's (D-043).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use bora_net::{Algorithm, Download, DownloadOutcome, MetaCache, NetJob, Sink};
use bora_qm::{Catalog, PoFile, QmFile};
use serde_json::Value;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// `g_defaultLangCode`: the built-in language.
pub const DEFAULT: &str = "en_US";
/// `BuildConfig.TRANSLATION_FILES_URL` (CMakeLists.txt `Launcher_TRANSLATION_FILES_URL`).
pub const FILES_URL: &str = "https://i18n.prismlauncher.org/";
/// `BuildConfig.TRANSLATIONS_URL`: where the translations are made.
pub const TRANSLATIONS_URL: &str = "https://hosted.weblate.org/projects/prismlauncher/launcher/";
const INDEX: &str = "index_v2.json";

/// `FileType`: the local file of a language; a `.po` wins over a `.qm`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileType {
    #[default]
    None,
    Qm,
    Po,
}

/// `struct Language`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Language {
    pub key: String,
    pub file_name: String,
    pub file_sha1: String,
    pub file_size: u64,
    pub translated: u32,
    pub untranslated: u32,
    pub fuzzy: u32,
    pub total: u32,
    pub local: FileType,
}

/// `QLocale(key).nativeLanguageName()` for the languages of Prism's index,
/// from CLDR (the data Qt's locale tables are built from), looked up as Qt
/// does: `lang_Script_TERRITORY`, `lang_TERRITORY`, `lang_Script`, `lang`
/// after adding the likely subtags. Generated with Babel's CLDR data; keys
/// that CLDR does not know show the key, as Prism does for an empty name.
const NATIVE_NAMES: &[(&str, &str)] = &[
    ("af", "Afrikaans"),
    ("ar", "العربية"),
    ("az", "azərbaycan"),
    ("be", "беларуская"),
    ("bg", "български"),
    ("bn", "বাংলা"),
    ("ca", "català"),
    ("ceb", "Binisaya"),
    ("ckb", "کوردیی ناوەندی"),
    ("cs", "čeština"),
    ("cy", "Cymraeg"),
    ("da", "dansk"),
    ("de", "Deutsch"),
    ("de_CH", "Schweizer Hochdeutsch"),
    ("el", "Ελληνικά"),
    ("en", "American English"),
    ("en_AU", "Australian English"),
    ("en_CA", "Canadian English"),
    ("en_GB", "British English"),
    ("en_US", "American English"),
    ("eo", "esperanto"),
    ("es", "español de España"),
    ("es_AR", "español"),
    ("et", "eesti"),
    ("eu", "euskara"),
    ("fa", "فارسی"),
    ("fi", "suomi"),
    ("fil", "Filipino"),
    ("fr", "français"),
    ("fr_CA", "français canadien"),
    ("fur", "furlan"),
    ("fy", "Frysk"),
    ("ga", "Gaeilge"),
    ("gl", "galego"),
    ("gv", "Gaelg"),
    ("haw", "ʻŌlelo Hawaiʻi"),
    ("he", "עברית"),
    ("hi", "हिन्दी"),
    ("hr", "hrvatski"),
    ("hu", "magyar"),
    ("hy", "հայերեն"),
    ("id", "Indonesia"),
    ("is", "íslenska"),
    ("it", "italiano"),
    ("ja", "日本語"),
    ("ka", "ქართული"),
    ("kk", "қазақ тілі"),
    ("km", "ខ្មែរ"),
    ("ko", "한국어"),
    ("lb", "Lëtzebuergesch"),
    ("lo", "ລາວ"),
    ("lt", "lietuvių"),
    ("lv", "latviešu"),
    ("mk", "македонски"),
    ("mn", "монгол"),
    ("ms", "Melayu"),
    ("mt", "Malti"),
    ("nb", "norsk bokmål"),
    ("nl", "Nederlands"),
    ("nn", "norsk nynorsk"),
    ("pl", "polski"),
    ("pt", "português"),
    ("pt_BR", "português"),
    ("pt_PT", "português europeu"),
    ("ro", "română"),
    ("ru", "русский"),
    ("sk", "slovenčina"),
    ("sl", "slovenščina"),
    ("sq", "shqip"),
    ("sr", "српски"),
    ("sv", "svenska"),
    ("ta", "தமிழ்"),
    ("th", "ไทย"),
    ("tr", "Türkçe"),
    ("tt", "татар"),
    ("uk", "українська"),
    ("ur", "اردو"),
    ("uz", "o‘zbek"),
    ("vi", "Tiếng Việt"),
    ("zh", "简体中文"),
    ("zh_CN", "简体中文"),
    ("zh_TW", "繁體中文"),
];

impl Language {
    fn new(key: &str) -> Language {
        Language { key: key.to_owned(), ..Language::default() }
    }

    /// `Language::languageName`.
    pub fn name(&self) -> String {
        let special = match self.key.as_str() {
            "es_UY" => Some("Español de Latinoamérica"),
            "en_NZ" => Some("New Zealand English"),
            "en@pirate" | "en_US@pirate" => Some("Tongue of the High Seas"),
            "en@uwu" | "en_US@uwu" => Some("Cute Engwish"),
            "tok" => Some("toki pona"),
            "zh_Hant_HK" => Some("繁體中文 (香港)"),
            "nan" => Some("閩南語"),
            _ => None,
        };
        if let Some(name) = special {
            return name.to_owned();
        }
        // QLocale ignores an "@modifier" and accepts '-' for '_'.
        let base = self.key.split('@').next().unwrap_or_default().replace('-', "_");
        let lang = base.split('_').next().unwrap_or_default();
        let found = [base.as_str(), lang].iter().find_map(|k| NATIVE_NAMES.iter().find(|(key, _)| key == k).map(|(_, n)| *n));
        found.map_or_else(|| self.key.clone(), str::to_owned)
    }

    /// `percentTranslated`.
    pub fn percent(&self) -> f32 {
        if self.total == 0 {
            return 100.0;
        }
        100.0 * self.translated as f32 / self.total as f32
    }

    /// The "Completeness" column: `QString("%1%").arg(percent, 3, 'f', 1)`.
    pub fn completeness(&self) -> String {
        format!("{:>3.1}%", self.percent())
    }

    /// The row's tool tip.
    pub fn tooltip(&self) -> String {
        format!("{}:\n{} translated\n{} fuzzy\n{} total", self.key, self.translated, self.fuzzy, self.total)
    }
}

/// What the language page shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Languages {
    /// In Prism's order: the system's language first, then by name.
    pub list: Vec<Language>,
    /// The `Language` setting (may be empty: never chosen).
    pub setting: String,
    /// The language in use: the setting, or `en_US` when it is not in the list.
    pub selected: String,
    pub use_system_locale: bool,
    /// `index_v2.json` exists (without it Prism lists only English).
    pub has_index: bool,
}

/// `QLocale::system().name()` on Unix (`QSystemLocale::fallbackLocale`):
/// `LC_ALL`, then `LC_MESSAGES`, then `LANG`; `LANGUAGE`'s first entry when
/// it says more or contradicts it. The encoding and modifier are dropped.
pub fn system_locale(env: &dyn Fn(&str) -> Option<String>) -> String {
    let var = |k: &str| env(k).filter(|v| !v.is_empty());
    let mut lang = var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG")).unwrap_or_default();
    if lang.is_empty() || lang == "C" || lang == "POSIX" {
        return "C".into();
    }
    if let Some(language) = var("LANGUAGE").and_then(|l| l.split(':').next().map(str::to_owned))
        && ((language.len() > lang.len() && language.starts_with(&lang)) || !lang.starts_with(&language))
    {
        lang = language;
    }
    let name = lang.split(['.', '@']).next().unwrap_or_default().replace('-', "_");
    if name.is_empty() { "C".into() } else { name }
}

fn system_from_env() -> String {
    system_locale(&|k| std::env::var(k).ok())
}

/// `readIndex`: languages are kept up to the first bad entry.
fn read_index(path: &Path, languages: &mut BTreeMap<String, Language>) -> Result<()> {
    let doc: Value = serde_json::from_slice(&std::fs::read(path)?).context("index_v2.json is not JSON")?;
    let doc = doc.as_object().context("index file is not an object")?;
    let file_type = doc.get("file_type").and_then(Value::as_str).context("index file has no file_type")?;
    if file_type != "MMC-TRANSLATION-INDEX" {
        bail!("index file is of unknown file type {file_type}");
    }
    let version = doc.get("version").and_then(Value::as_i64).context("index file has no version")?;
    if version > 2 {
        bail!("index file is of unknown format version {version}");
    }
    let langs = doc.get("languages").and_then(Value::as_object).context("index file has no languages")?;
    for (key, value) in langs {
        if key == DEFAULT {
            continue;
        }
        let obj = value.as_object().with_context(|| format!("language {key} is not an object"))?;
        // `QJsonValue::toInt`: 0 for what is not a number.
        let int = |k: &str| obj.get(k).and_then(Value::as_f64).map_or(0, |v| v as u32);
        let string = |k: &str| obj.get(k).and_then(Value::as_str).map(str::to_owned).with_context(|| format!("language {key} has no {k}"));
        let mut lang = Language::new(key);
        (lang.translated, lang.untranslated, lang.fuzzy) = (int("translated"), int("untranslated"), int("fuzzy"));
        lang.total = lang.translated + lang.untranslated + lang.fuzzy;
        lang.file_name = string("file")?;
        lang.file_sha1 = string("sha1")?;
        lang.file_size = obj.get("size").and_then(Value::as_u64).with_context(|| format!("language {key} has no size"))?;
        languages.insert(key.clone(), lang);
    }
    Ok(())
}

/// `reloadLocalFiles` and its sort, for this system locale.
pub fn list_in(dir: &Path, system: &str) -> (Vec<Language>, bool) {
    let mut languages = BTreeMap::from([(DEFAULT.to_owned(), Language::new(DEFAULT))]);
    let index = dir.join(INDEX);
    let has_index = index.is_file();
    if has_index {
        if let Err(e) = read_index(&index, &mut languages) {
            eprintln!("Translations Download Failed: {e:#}");
        }
        let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.path().is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        entries.sort();
        for name in entries {
            // QFileInfo::baseName / completeSuffix split at the first dot.
            let Some((base, suffix)) = name.split_once('.') else { continue };
            let (key, kind) = match suffix {
                "qm" if base.starts_with("mmc_") => (&base[4..], FileType::Qm),
                "po" => (base, FileType::Po),
                _ => continue,
            };
            match languages.get_mut(key) {
                Some(lang) => lang.local = lang.local.max(kind),
                None if kind == FileType::Po => {
                    let mut lang = Language::new(key);
                    lang.local = FileType::Po;
                    languages.insert(key.to_owned(), lang);
                }
                None => {}
            }
        }
    }
    let mut list: Vec<Language> = languages.into_values().collect();
    let system_language = system.split('_').next().unwrap_or_default().to_owned();
    let first = |l: &Language| l.key == system || l.key == system_language;
    list.sort_by(|a, b| first(b).cmp(&first(a)).then_with(|| a.name().to_lowercase().cmp(&b.name().to_lowercase())));
    (list, has_index)
}

/// The language page: every language and the settings.
pub fn languages(dir: Option<&Path>) -> Result<Languages> {
    let data = crate::open_data(dir)?;
    let (list, has_index) = list_in(&data.path.join("translations"), &system_from_env());
    let setting = data.global.get("Language")?.to_qstring();
    let selected = if list.iter().any(|l| l.key == setting) { setting.clone() } else { DEFAULT.to_owned() };
    Ok(Languages { list, setting, selected, use_system_locale: data.global.get("UseSystemLocale")?.to_bool(), has_index })
}

/// `LanguagePage::applySettings`.
pub fn set_language(dir: Option<&Path>, key: &str) -> Result<()> {
    crate::open_data(dir)?.global.set("Language", key)?;
    Ok(())
}

/// `TranslationsModel::setUseSystemLocale` (written as soon as it is clicked).
pub fn set_use_system_locale(dir: Option<&Path>, on: bool) -> Result<()> {
    crate::open_data(dir)?.global.set("UseSystemLocale", on)?;
    Ok(())
}

/// The texts of a language (`selectLanguage`): its `.po`, else its
/// `mmc_<key>.qm`; `None` for English, an unknown language, or one with no
/// file yet.
pub fn catalog(dir: Option<&Path>, key: &str) -> Result<Option<Catalog>> {
    let data = crate::open_data(dir)?;
    let folder = data.path.join("translations");
    let (list, _) = list_in(&folder, &system_from_env());
    let Some(lang) = list.iter().find(|l| l.key == key && l.key != DEFAULT) else { return Ok(None) };
    Ok(match lang.local {
        FileType::Po => Some(Catalog::Po(PoFile::parse(&std::fs::read(folder.join(format!("{key}.po")))?)?)),
        FileType::Qm => Some(Catalog::Qm(QmFile::parse(std::fs::read(folder.join(format!("mmc_{key}.qm")))?)?)),
        FileType::None => None,
    })
}

struct Net {
    job: NetJob,
    cache: Arc<Mutex<MetaCache>>,
    folder: PathBuf,
}

fn net(data: &crate::Data) -> Result<Net> {
    let client = bora_net::job::build_client(&crate::proxy_from(&data.global)).map_err(|e| anyhow!("{e}"))?;
    let cache = Arc::new(Mutex::new(MetaCache::with_prism_bases(&data.path)));
    let job = NetJob::new(client, crate::job_config(&data.global)?, Some(cache.clone()));
    Ok(Net { job, cache, folder: data.path.join("translations") })
}

impl Net {
    /// A stale metacache download into the `translations` base (`Net::Request::makeCached`).
    async fn fetch(&self, url: String, name: &str, sha1: Option<&str>) -> Result<bool> {
        std::fs::create_dir_all(&self.folder)?;
        let mut cache = self.cache.lock().await;
        cache.load();
        let mut entry = cache.resolve_entry("translations", name, "", crate::now_ms() / 1000);
        drop(cache);
        entry.stale = true;
        let mut download = Download::new(url, Sink::Cache { entry, eternal: false });
        if let Some(sha1) = sha1 {
            download = download.checksum(Algorithm::Sha1, sha1);
        }
        let result = self.job.run(vec![download], None, CancellationToken::new()).await.remove(0);
        self.cache.lock().await.save()?;
        match result.map_err(|e| anyhow!("{name}: {e}"))? {
            DownloadOutcome::Written { .. } => Ok(true),
            _ => Ok(false),
        }
    }
}

/// `downloadIndex`: fetch `index_v2.json` from `base` (ends with a slash), then
/// `indexReceived`: with no language set yet, the system's is chosen.
pub async fn download_index(dir: Option<&Path>, base: &str) -> Result<()> {
    download_index_for(dir, base, &system_from_env()).await
}

async fn download_index_for(dir: Option<&Path>, base: &str, system: &str) -> Result<()> {
    let data = crate::open_data(dir)?;
    net(&data)?.fetch(format!("{base}{INDEX}"), INDEX, None).await?;
    choose_system_language(dir, system)
}

/// `indexReceived` while `m_noLanguageSet` (the `Language` setting is empty):
/// the system locale (`de_DE`), else its language (`de`), else English, saved
/// as the setting. This is what the setup wizard's Language page then shows.
fn choose_system_language(dir: Option<&Path>, system: &str) -> Result<()> {
    let mut data = crate::open_data(dir)?;
    if !data.global.get("Language")?.to_qstring().is_empty() {
        return Ok(());
    }
    let (list, _) = list_in(&data.path.join("translations"), system);
    let language = system.split('_').next().unwrap_or_default();
    let key = [system, language].into_iter().find(|k| list.iter().any(|l| l.key == *k)).unwrap_or(DEFAULT);
    data.global.set("Language", key)?;
    Ok(())
}

/// `downloadTranslation`: fetch the language's `.qm` as `mmc_<key>.qm`,
/// checked against the index's SHA-1. `true` when the file changed.
pub async fn download_translation(dir: Option<&Path>, base: &str, key: &str) -> Result<bool> {
    let data = crate::open_data(dir)?;
    let (list, _) = list_in(&data.path.join("translations"), &system_from_env());
    let lang = list.iter().find(|l| l.key == key).with_context(|| format!("Will not download an unknown translation {key}"))?;
    if lang.key == DEFAULT {
        bail!("Cannot update builtin language {key}");
    }
    if lang.file_name.is_empty() {
        // Only a local .po: nothing to download.
        return Ok(false);
    }
    net(&data)?.fetch(format!("{base}{}", lang.file_name), &format!("mmc_{key}.qm"), Some(&lang.file_sha1)).await
}

/// What the launcher does at start (`Application` → `downloadIndex` →
/// `indexReceived` → `updateLanguage`): refresh the index, then the chosen
/// language's file. `true` when that file changed.
pub async fn refresh(dir: Option<&Path>, base: &str) -> Result<bool> {
    download_index(dir, base).await?;
    let chosen = languages(dir)?.selected;
    if chosen == DEFAULT {
        return Ok(false);
    }
    download_translation(dir, base, &chosen).await
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    use super::*;

    /// The index Prism 12.0.0 downloaded into `translations/` during an oracle probe run.
    const PRISM_INDEX: &str = include_str!("../../../tests/fixtures/prism-translations/index_v2.json");

    #[test]
    fn prism_index_lists_every_language_in_prism_order() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(INDEX), PRISM_INDEX).unwrap();
        let (list, has_index) = list_in(dir.path(), "de_DE");
        assert!(has_index);
        // 98 languages in the index, plus the built-in en_US.
        assert_eq!(list.len(), 99);
        // The system language comes first; the rest by lower-cased native name.
        assert_eq!(list[0].key, "de");
        let names: Vec<String> = list[1..].iter().map(|l| l.name().to_lowercase()).collect();
        assert!(names.windows(2).all(|w| w[0] <= w[1]), "{names:?}");
        let de = &list[0];
        assert_eq!((de.translated + de.untranslated + de.fuzzy, de.total), (de.total, de.total));
        assert_eq!(de.file_name.len(), 40 + ".class".len());
        assert_eq!(de.local, FileType::None);
        let en = list.iter().find(|l| l.key == DEFAULT).unwrap();
        assert_eq!((en.name().as_str(), en.completeness().as_str()), ("American English", "100.0%"));
        let names: BTreeMap<_, _> = list.iter().map(|l| (l.key.as_str(), l.name())).collect();
        assert_eq!(names["es_UY"], "Español de Latinoamérica");
        assert_eq!(names["en@pirate"], "Tongue of the High Seas");
        assert_eq!(names["pt_BR"], "português");
        assert_eq!(names["ca@valencia"], "català");
        // Not in CLDR: the key.
        assert_eq!(names["lfn"], "lfn");
    }

    #[test]
    fn completeness_and_tooltip_follow_prism() {
        let lang = Language { key: "af".into(), translated: 220, fuzzy: 184, untranslated: 2196, total: 2600, ..Language::default() };
        assert_eq!(lang.completeness(), "8.5%");
        assert_eq!(lang.tooltip(), "af:\n220 translated\n184 fuzzy\n2600 total");
        let none = Language { total: 7, ..Language::default() };
        assert_eq!(none.completeness(), "0.0%");
    }

    #[test]
    fn local_files_join_the_list() {
        let dir = tempfile::tempdir().unwrap();
        // No index: only English, whatever is in the folder (Prism returns early).
        fs::write(dir.path().join("xx.po"), "").unwrap();
        assert_eq!(list_in(dir.path(), "C").0.len(), 1);
        fs::write(dir.path().join(INDEX), r#"{"file_type":"MMC-TRANSLATION-INDEX","version":2,"languages":{
            "de":{"file":"a.class","sha1":"a","size":1},"fr":{"file":"b.class","sha1":"b","size":1},"en_US":{"file":"c","sha1":"c","size":1}}}"#).unwrap();
        fs::write(dir.path().join("mmc_de.qm"), "").unwrap();
        fs::write(dir.path().join("mmc_it.qm"), "").unwrap();
        fs::write(dir.path().join("fr.po"), "").unwrap();
        fs::write(dir.path().join("mmc_fr.qm"), "").unwrap();
        let (list, _) = list_in(dir.path(), "C");
        let kinds: BTreeMap<_, _> = list.iter().map(|l| (l.key.as_str(), l.local)).collect();
        // A .qm counts only for an indexed language; a .po adds its language.
        assert_eq!(kinds, BTreeMap::from([("de", FileType::Qm), ("en_US", FileType::None), ("fr", FileType::Po), ("xx", FileType::Po)]));
    }

    #[test]
    fn bad_indexes_keep_english() {
        let dir = tempfile::tempdir().unwrap();
        for bad in [r#"{"file_type":"OTHER","version":2,"languages":{}}"#, r#"{"file_type":"MMC-TRANSLATION-INDEX","version":3,"languages":{"de":{}}}"#, "nope"] {
            fs::write(dir.path().join(INDEX), bad).unwrap();
            assert_eq!(list_in(dir.path(), "C").0.iter().map(|l| l.key.as_str()).collect::<Vec<_>>(), [DEFAULT]);
        }
    }

    #[test]
    fn system_locale_reads_the_environment_like_qt() {
        let env = |vars: &'static [(&'static str, &'static str)]| move |k: &str| vars.iter().find(|v| v.0 == k).map(|v| v.1.to_owned());
        assert_eq!(system_locale(&env(&[("LANG", "pt_BR.UTF-8")])), "pt_BR");
        assert_eq!(system_locale(&env(&[("LANG", "de_DE.UTF-8"), ("LC_ALL", "fr_FR@euro")])), "fr_FR");
        assert_eq!(system_locale(&env(&[("LANG", "C")])), "C");
        assert_eq!(system_locale(&env(&[])), "C");
        // LANGUAGE says more, or contradicts LANG.
        assert_eq!(system_locale(&env(&[("LANG", "de"), ("LANGUAGE", "de_AT:de")])), "de_AT");
        assert_eq!(system_locale(&env(&[("LANG", "de_DE.UTF-8"), ("LANGUAGE", "fr")])), "fr");
        assert_eq!(system_locale(&env(&[("LANG", "de_DE.UTF-8"), ("LANGUAGE", "de")])), "de_DE");
    }

    #[test]
    fn settings_and_catalogs() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("translations");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(INDEX), r#"{"file_type":"MMC-TRANSLATION-INDEX","version":2,"languages":{"de":{"file":"a.class","sha1":"a","size":1}}}"#).unwrap();
        let langs = languages(Some(dir.path())).unwrap();
        assert_eq!((langs.setting.as_str(), langs.selected.as_str(), langs.use_system_locale), ("", DEFAULT, false));
        set_language(Some(dir.path()), "de").unwrap();
        set_use_system_locale(Some(dir.path()), true).unwrap();
        let cfg = fs::read_to_string(dir.path().join("prismlauncher.cfg")).unwrap();
        assert!(cfg.contains("Language=de") && cfg.contains("UseSystemLocale=true"), "{cfg}");
        assert_eq!(languages(Some(dir.path())).unwrap().selected, "de");
        // No file yet: nothing to translate with.
        assert!(catalog(Some(dir.path()), "de").unwrap().is_none());
        let qm = bora_qm::write(&[bora_qm::Message { context: "MainWindow", source: "&Launch", comment: "", translations: vec!["&Starten"] }], &[], "de");
        fs::write(folder.join("mmc_de.qm"), qm).unwrap();
        let found = catalog(Some(dir.path()), "de").unwrap().unwrap();
        assert_eq!(found.translate("MainWindow", "&Launch", "").as_deref(), Some("&Starten"));
        // A .po wins.
        fs::write(folder.join("de.po"), "msgctxt \"MainWindow\"\nmsgid \"&Launch\"\nmsgstr \"S&tart\"\n").unwrap();
        let found = catalog(Some(dir.path()), "de").unwrap().unwrap();
        assert_eq!(found.translate("MainWindow", "&Launch", "").as_deref(), Some("S&tart"));
        assert!(catalog(Some(dir.path()), DEFAULT).unwrap().is_none());
        assert!(catalog(Some(dir.path()), "zz").unwrap().is_none());
    }

    /// A stand-in for i18n.prismlauncher.org: the index and one `.qm`.
    async fn serve(index: String, qm: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                let target = line.split(' ').nth(1).unwrap().to_owned();
                let mut header = String::new();
                while socket.read_line(&mut header).await.unwrap() > 2 {
                    header.clear();
                }
                let (status, body) = match target.as_str() {
                    "/index_v2.json" => ("200 OK", index.clone().into_bytes()),
                    "/de.class" | "/bad.class" => ("200 OK", qm.clone()),
                    _ => ("404 Not Found", Vec::new()),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
            }
        });
        base
    }

    #[tokio::test]
    async fn downloads_the_index_and_the_chosen_language() {
        let qm = bora_qm::write(&[bora_qm::Message { context: "MainWindow", source: "&Kill", comment: "", translations: vec!["&Beenden"] }], &[], "de");
        let sha1 = bora_net::checksum::digest_hex(Algorithm::Sha1, &qm);
        let index = format!(
            r#"{{"file_type":"MMC-TRANSLATION-INDEX","version":2,"languages":{{
                "de":{{"file":"de.class","sha1":"{sha1}","size":{}}},
                "fr":{{"file":"bad.class","sha1":"0000000000000000000000000000000000000000","size":1}}}}}}"#,
            qm.len()
        );
        let base = serve(index, qm.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        // English: only the index.
        set_language(data, DEFAULT).unwrap();
        assert!(!refresh(data, &base).await.unwrap());
        let folder = dir.path().join("translations");
        assert!(folder.join(INDEX).is_file() && !folder.join("mmc_de.qm").exists());
        assert_eq!(languages(data).unwrap().list.len(), 3);
        set_language(data, "de").unwrap();
        assert!(refresh(data, &base).await.unwrap());
        assert_eq!(fs::read(folder.join("mmc_de.qm")).unwrap(), qm);
        assert_eq!(catalog(data, "de").unwrap().unwrap().translate("MainWindow", "&Kill", "").as_deref(), Some("&Beenden"));
        // Recorded in the metacache like Prism's entries.
        let metacache = fs::read_to_string(dir.path().join("metacache")).unwrap();
        assert!(metacache.contains(r#""base": "translations""#) && metacache.contains("mmc_de.qm"), "{metacache}");
        // A file whose SHA-1 is not the index's is refused.
        assert!(download_translation(data, &base, "fr").await.is_err());
        assert!(!folder.join("mmc_fr.qm").exists());
        assert!(download_translation(data, &base, DEFAULT).await.is_err());
    }

    #[tokio::test]
    async fn the_index_chooses_the_system_language_when_none_is_set() {
        let index = r#"{"file_type":"MMC-TRANSLATION-INDEX","version":2,"languages":{
            "de":{"file":"de.class","sha1":"00","size":1},"pt_BR":{"file":"pt.class","sha1":"00","size":1}}}"#;
        let base = serve(index.to_owned(), Vec::new()).await;
        let pick = async |system: &str, setting: Option<&str>| {
            let dir = tempfile::tempdir().unwrap();
            if let Some(key) = setting {
                set_language(Some(dir.path()), key).unwrap();
            }
            download_index_for(Some(dir.path()), &base, system).await.unwrap();
            languages(Some(dir.path())).unwrap().setting
        };
        assert_eq!(pick("pt_BR", None).await, "pt_BR");
        // getSystemLanguage when the locale itself is not listed
        assert_eq!(pick("de_AT", None).await, "de");
        assert_eq!(pick("fr_FR", None).await, DEFAULT);
        assert_eq!(pick("C", None).await, DEFAULT);
        // A language already chosen stays.
        assert_eq!(pick("de_DE", Some("pt_BR")).await, "pt_BR");
    }
}
