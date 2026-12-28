//! Version files (`VersionFile`), parsed like `OneSixVersionFormat::versionFileFromJson`
//! (which also runs `MojangVersionFormat::readVersionProperties`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::json::{self, JsonError, Obj};
use crate::library::{DownloadInfo, Library, LibraryDownloads};
use crate::profile::LaunchProfile;
use crate::runtime::RuntimeContext;
use crate::{Problem, ProblemSeverity};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssetIndex {
    pub id: String,
    pub download: Option<DownloadInfo>,
    pub total_size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub library: Library,
    pub argument: String,
}

/// `Meta::Require`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Require {
    pub uid: String,
    pub equals: String,
    pub suggests: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VersionFile {
    pub order: i64,
    pub name: String,
    pub uid: String,
    pub version: String,
    pub minecraft_version: String,
    pub main_class: String,
    pub applet_class: String,
    pub minecraft_arguments: String,
    pub type_: String,
    pub assets: String,
    pub asset_index: Option<AssetIndex>,
    pub release_time: String,
    pub minimum_launcher_version: i64,
    pub compatible_java_majors: Vec<i64>,
    pub compatible_java_name: String,
    pub mojang_downloads: BTreeMap<String, DownloadInfo>,
    pub add_tweakers: Vec<String>,
    /// QSet in Prism: iteration order is unspecified.
    pub traits: BTreeSet<String>,
    pub addn_jvm_arguments: Vec<String>,
    pub jar_mods: Vec<Library>,
    pub mods: Vec<Library>,
    pub libraries: Vec<Library>,
    pub maven_files: Vec<Library>,
    pub agents: Vec<Agent>,
    pub main_jar: Option<Library>,
    pub requires: Vec<Require>,
    pub conflicts: Vec<Require>,
    pub volatile: bool,
    /// Raw `runtimes` entries (Java runtime metadata), parsed by the java crate.
    pub runtimes: Vec<Value>,
    pub problems: Vec<Problem>,
}

/// The `uid` pattern of `OneSixVersionFormat::versionFileFromJson`.
pub fn valid_uid(uid: &str) -> bool {
    // [a-zA-Z0-9-_]+(?:\.[a-zA-Z0-9-_]+)*
    !uid.is_empty() && uid.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

fn parse_requires(o: &Obj, key: &str) -> Result<Vec<Require>, JsonError> {
    let mut out: Vec<Require> = Vec::new();
    if let Some(v) = o.get(key) {
        for item in json::require_array(Some(v), key)? {
            let r = json::require_object(Some(item), key)?;
            let req = Require {
                uid: json::require_string(r.get("uid"), "uid")?,
                equals: json::to_qstring(r.get("equals")),
                suggests: json::to_qstring(r.get("suggests")),
            };
            if !out.iter().any(|x| x.uid == req.uid) {
                out.push(req);
            }
        }
        out.sort_by(|a, b| a.uid.encode_utf16().cmp(b.uid.encode_utf16()));
    }
    Ok(out)
}

impl VersionFile {
    pub fn problem_severity(&self) -> ProblemSeverity {
        self.problems.iter().map(|p| p.severity).max().unwrap_or_default()
    }

    fn add_problem(&mut self, severity: ProblemSeverity, message: impl Into<String>) {
        self.problems.push(Problem { severity, message: message.into() });
    }

    pub fn parse(data: &[u8], filename: &str, require_order: bool) -> Result<Self, JsonError> {
        let v: Value = serde_json::from_slice(data).map_err(|e| JsonError(format!("{filename}: {e}")))?;
        let root = v.as_object().ok_or_else(|| JsonError(format!("{filename} is not an object")))?;
        Self::from_json(root, filename, require_order)
    }

    pub fn from_json(root: &Obj, filename: &str, require_order: bool) -> Result<Self, JsonError> {
        let mut out = VersionFile::default();
        // Meta::parseFormatVersion(root, false): formatVersion must be 1 if present.
        if let Some(fv) = root.get("formatVersion") {
            let n = json::require_integer(Some(fv), "formatVersion")?;
            if n != 1 {
                return Err(JsonError(format!("{filename}: unsupported formatVersion {n}")));
            }
        }
        if require_order && root.contains_key("order") {
            out.order = json::require_integer(root.get("order"), "order")?;
        }
        out.name = json::to_qstring(root.get("name"));
        out.uid = if root.contains_key("uid") { json::to_qstring(root.get("uid")) } else { json::to_qstring(root.get("fileId")) };
        if !valid_uid(&out.uid) {
            out.add_problem(ProblemSeverity::Error, "The component's 'uid' contains illegal characters! This can cause security issues.");
        }
        out.version = json::to_qstring(root.get("version"));

        // MojangVersionFormat::readVersionProperties
        out.minecraft_version = json::optional_string(root, "id")?;
        out.main_class = json::optional_string(root, "mainClass")?;
        out.minecraft_arguments = json::optional_string(root, "minecraftArguments")?;
        out.type_ = json::optional_string(root, "type")?;
        out.assets = json::optional_string(root, "assets")?;
        if let Some(ai) = root.get("assetIndex") {
            let o = json::require_object(Some(ai), "assetIndex")?;
            out.asset_index = Some(AssetIndex {
                download: Some(DownloadInfo::from_json(o)?),
                total_size: json::require_integer(o.get("totalSize"), "totalSize")?,
                id: json::require_string(o.get("id"), "id")?,
            });
        } else if root.contains_key("assets") {
            out.asset_index = Some(AssetIndex { id: out.assets.clone(), ..Default::default() });
        }
        out.release_time = json::to_qstring(root.get("releaseTime"));
        if root.contains_key("minimumLauncherVersion") {
            out.minimum_launcher_version = json::require_integer(root.get("minimumLauncherVersion"), "minimumLauncherVersion")?;
            if out.minimum_launcher_version > 18 {
                out.add_problem(ProblemSeverity::Warning, "minimumLauncherVersion is higher than supported");
            }
        }
        if let Some(c) = root.get("compatibleJavaMajors") {
            for m in json::require_array(Some(c), "compatibleJavaMajors")? {
                out.compatible_java_majors.push(json::require_integer(Some(m), "compatibleJavaMajors entry")?);
            }
        }
        if root.contains_key("compatibleJavaName") {
            out.compatible_java_name = json::require_string(root.get("compatibleJavaName"), "compatibleJavaName")?;
        }
        if let Some(d) = root.get("downloads") {
            for (k, v) in json::require_object(Some(d), "downloads")? {
                out.mojang_downloads.insert(k.clone(), DownloadInfo::from_json(json::require_object(Some(v), "download")?)?);
            }
        }

        out.applet_class = json::optional_string(root, "appletClass")?;
        if let Some(a) = root.get("+tweakers") {
            for t in json::require_array(Some(a), "+tweakers")? {
                out.add_tweakers.push(json::require_string(Some(t), "tweaker")?);
            }
        }
        if let Some(a) = root.get("+traits") {
            for t in json::require_array(Some(a), "+traits")? {
                out.traits.insert(json::require_string(Some(t), "trait")?);
            }
        }
        if let Some(a) = root.get("+jvmArgs") {
            for t in json::require_array(Some(a), "+jvmArgs")? {
                out.addn_jvm_arguments.push(json::require_string(Some(t), "jvm arg")?);
            }
        }
        let mut problems = Vec::new();
        let read_libs = |key: &str, list: &mut Vec<Library>, problems: &mut Vec<Problem>| -> Result<(), JsonError> {
            for l in json::require_array(root.get(key), key)? {
                list.push(Library::from_json(json::require_object(Some(l), key)?, problems, filename)?);
            }
            Ok(())
        };
        if root.contains_key("jarMods") {
            read_libs("jarMods", &mut out.jar_mods, &mut problems)?;
        } else if root.contains_key("+jarMods") {
            // DEPRECATED plusJarModFromJson: Prism invents a random UUID artifact id; we
            // use a deterministic one derived from the position (never persisted).
            for (i, l) in json::require_array(root.get("+jarMods"), "+jarMods")?.iter().enumerate() {
                let o = json::require_object(Some(l), "+jarMods")?;
                if !o.contains_key("name") {
                    return Err(JsonError(format!("{filename} contains a jarmod that doesn't have a 'name' field")));
                }
                let mut lib = Library::from_name(&format!("org.multimc.jarmods:legacy-{i}:1"));
                lib.filename = json::to_qstring(o.get("name"));
                lib.hint = "local".into();
                let display = json::to_qstring(o.get("originalName"));
                lib.displayname = if display.is_empty() { out.name.replace(" (jar mod)", "") } else { display };
                out.jar_mods.push(lib);
            }
        }
        if root.contains_key("mods") {
            read_libs("mods", &mut out.mods, &mut problems)?;
        }
        let has_plus = root.contains_key("+libraries");
        let has_libs = root.contains_key("libraries");
        if has_plus && has_libs {
            out.add_problem(ProblemSeverity::Warning, "Version file has both '+libraries' and 'libraries'. This is no longer supported.");
            read_libs("libraries", &mut out.libraries, &mut problems)?;
            read_libs("+libraries", &mut out.libraries, &mut problems)?;
        } else if has_libs {
            read_libs("libraries", &mut out.libraries, &mut problems)?;
        } else if has_plus {
            read_libs("+libraries", &mut out.libraries, &mut problems)?;
        }
        if root.contains_key("mavenFiles") {
            read_libs("mavenFiles", &mut out.maven_files, &mut problems)?;
        }
        if let Some(a) = root.get("+agents") {
            for v in json::require_array(Some(a), "+agents")? {
                let o = json::require_object(Some(v), "agent")?;
                let library = Library::from_json(o, &mut problems, filename)?;
                let argument = json::optional_string(o, "argument")?;
                out.agents.push(Agent { library, argument });
            }
        }
        if let Some(m) = root.get("mainJar") {
            out.main_jar = Some(Library::from_json(json::require_object(Some(m), "mainJar")?, &mut problems, filename)?);
        } else if !out.minecraft_version.is_empty() {
            let mut lib = Library::from_name(&format!("com.mojang:minecraft:{}:client", out.minecraft_version));
            if let Some(client) = out.mojang_downloads.get("client") {
                lib.mojang_downloads = Some(LibraryDownloads { artifact: Some(client.clone()), classifiers: Default::default() });
            } else {
                out.add_problem(ProblemSeverity::Error, "URL for the main jar could not be determined - Mojang removed the server that we used as fallback.");
            }
            out.main_jar = Some(lib);
        }
        out.problems.extend(problems);
        if root.contains_key("requires") {
            out.requires = parse_requires(root, "requires")?;
        }
        let mc = json::to_qstring(root.get("mcVersion"));
        if !mc.is_empty() && !out.requires.iter().any(|r| r.uid == "net.minecraft") {
            out.requires.push(Require { uid: "net.minecraft".into(), equals: mc, suggests: String::new() });
            out.requires.sort_by(|a, b| a.uid.encode_utf16().cmp(b.uid.encode_utf16()));
        }
        if root.contains_key("conflicts") {
            out.conflicts = parse_requires(root, "conflicts")?;
        }
        if root.contains_key("volatile") {
            out.volatile = json::require_bool(root.get("volatile"), "volatile")?;
        }
        if let Some(r) = root.get("runtimes") {
            out.runtimes = r.as_array().cloned().unwrap_or_default();
        }
        for (key, what) in [
            ("tweakers", "tweakers"),
            ("-libraries", "-libraries"),
            ("-tweakers", "-tweakers"),
            ("-minecraftArguments", "-minecraftArguments"),
            ("+minecraftArguments", "+minecraftArguments"),
        ] {
            if root.contains_key(key) {
                out.add_problem(ProblemSeverity::Error, format!("Version file contains unsupported element '{what}'"));
            }
        }
        Ok(out)
    }

    /// `VersionFile::applyTo`
    pub fn apply_to(&self, profile: &mut LaunchProfile, ctx: &RuntimeContext) {
        if self.uid == "net.minecraft" {
            profile.apply_minecraft_version(&self.version);
            profile.apply_minecraft_version_type(&self.type_);
            profile.apply_minecraft_assets(self.asset_index.as_ref());
        }
        profile.apply_main_jar(self.main_jar.as_ref());
        profile.apply_main_class(&self.main_class);
        profile.apply_applet_class(&self.applet_class);
        profile.apply_minecraft_arguments(&self.minecraft_arguments);
        profile.apply_addn_jvm_arguments(&self.addn_jvm_arguments);
        profile.apply_tweakers(&self.add_tweakers);
        profile.apply_jar_mods(&self.jar_mods);
        profile.apply_mods(&self.mods);
        profile.apply_traits(&self.traits);
        profile.apply_compatible_java_majors(&self.compatible_java_majors);
        profile.apply_compatible_java_name(&self.compatible_java_name);
        for l in &self.libraries {
            profile.apply_library(l, ctx);
        }
        for l in &self.maven_files {
            profile.apply_maven_file(l, ctx);
        }
        for a in &self.agents {
            profile.apply_agent(a, ctx);
        }
        profile.apply_problem_severity(self.problem_severity());
    }
}
