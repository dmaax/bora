//! `LaunchProfile` (minecraft/LaunchProfile.cpp): the result of applying every
//! enabled component's version file in order.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::library::{ApplicableFiles, Library};
use crate::runtime::RuntimeContext;
use crate::version::Version;
use crate::version_file::{Agent, AssetIndex};
use crate::ProblemSeverity;

#[derive(Debug, Clone, Default)]
pub struct LaunchProfile {
    pub minecraft_version: String,
    pub minecraft_version_type: String,
    pub minecraft_assets: Option<AssetIndex>,
    pub minecraft_arguments: String,
    pub addn_jvm_arguments: Vec<String>,
    pub tweakers: Vec<String>,
    pub main_class: String,
    pub applet_class: String,
    pub libraries: Vec<Library>,
    pub native_libraries: Vec<Library>,
    pub maven_files: Vec<Library>,
    pub agents: Vec<Agent>,
    /// QSet in Prism — iteration (and therefore launch-script) order is unspecified.
    pub traits: BTreeSet<String>,
    pub jar_mods: Vec<Library>,
    pub mods: Vec<Library>,
    pub main_jar: Option<Library>,
    pub compatible_java_majors: Vec<i64>,
    pub compatible_java_name: String,
    pub problem_severity: ProblemSeverity,
}

fn apply_string(from: &str, to: &mut String) {
    if !from.is_empty() {
        *to = from.to_owned();
    }
}

/// `findLibraryByName`: index of the single entry matching group/artifact/classifier;
/// -1 (None) if absent *or ambiguous*.
fn find_library_by_name(haystack: &[Library], needle: &Library) -> Option<usize> {
    let mut found = None;
    for (i, l) in haystack.iter().enumerate() {
        if l.name.match_name(&needle.name) {
            if found.is_some() {
                return None;
            }
            found = Some(i);
        }
    }
    found
}

impl LaunchProfile {
    pub fn apply_minecraft_version(&mut self, id: &str) {
        apply_string(id, &mut self.minecraft_version);
    }
    pub fn apply_minecraft_version_type(&mut self, t: &str) {
        apply_string(t, &mut self.minecraft_version_type);
    }
    pub fn apply_minecraft_assets(&mut self, assets: Option<&AssetIndex>) {
        if let Some(a) = assets {
            self.minecraft_assets = Some(a.clone());
        }
    }
    pub fn apply_main_jar(&mut self, jar: Option<&Library>) {
        if let Some(j) = jar {
            self.main_jar = Some(j.clone());
        }
    }
    pub fn apply_main_class(&mut self, c: &str) {
        apply_string(c, &mut self.main_class);
    }
    pub fn apply_applet_class(&mut self, c: &str) {
        apply_string(c, &mut self.applet_class);
    }
    pub fn apply_minecraft_arguments(&mut self, a: &str) {
        apply_string(a, &mut self.minecraft_arguments);
    }
    pub fn apply_addn_jvm_arguments(&mut self, a: &[String]) {
        self.addn_jvm_arguments.extend_from_slice(a);
    }
    /// Re-applied tweakers move to the end.
    pub fn apply_tweakers(&mut self, tweakers: &[String]) {
        let mut v: Vec<String> = self.tweakers.iter().filter(|t| !tweakers.contains(t)).cloned().collect();
        v.extend_from_slice(tweakers);
        self.tweakers = v;
    }
    pub fn apply_jar_mods(&mut self, jar_mods: &[Library]) {
        self.jar_mods.extend_from_slice(jar_mods);
    }
    /// Bug-compatible: Prism returns from the whole function after appending the
    /// first not-yet-known mod, so later mods of the same file are ignored.
    pub fn apply_mods(&mut self, mods: &[Library]) {
        for m in mods {
            match find_library_by_name(&self.mods, m) {
                None => {
                    self.mods.push(m.clone());
                    return;
                }
                Some(i) => {
                    if Version::new(m.version()) > Version::new(self.mods[i].version()) {
                        self.mods[i] = m.clone();
                    }
                }
            }
        }
    }
    pub fn apply_traits(&mut self, traits: &BTreeSet<String>) {
        self.traits.extend(traits.iter().cloned());
    }
    pub fn apply_compatible_java_majors(&mut self, majors: &[i64]) {
        self.compatible_java_majors.extend_from_slice(majors);
    }
    pub fn apply_compatible_java_name(&mut self, name: &str) {
        if !name.is_empty() {
            self.compatible_java_name = name.to_owned();
        }
    }
    pub fn apply_library(&mut self, library: &Library, ctx: &RuntimeContext) {
        if !library.is_active(ctx) {
            return;
        }
        let list = if library.is_native() { &mut self.native_libraries } else { &mut self.libraries };
        match find_library_by_name(list, library) {
            None => list.push(library.clone()),
            Some(i) => {
                if Version::new(library.version()) > Version::new(list[i].version()) {
                    list[i] = library.clone();
                }
            }
        }
    }
    pub fn apply_maven_file(&mut self, f: &Library, ctx: &RuntimeContext) {
        if f.is_active(ctx) && !f.is_native() {
            self.maven_files.push(f.clone());
        }
    }
    pub fn apply_agent(&mut self, a: &Agent, ctx: &RuntimeContext) {
        if a.library.is_active(ctx) && !a.library.is_native() {
            self.agents.push(a.clone());
        }
    }
    pub fn apply_problem_severity(&mut self, s: ProblemSeverity) {
        if self.problem_severity < s {
            self.problem_severity = s;
        }
    }

    /// `getMinecraftAssets`: "legacy" when no component provided an index.
    pub fn minecraft_assets(&self) -> AssetIndex {
        self.minecraft_assets.clone().unwrap_or_else(|| AssetIndex { id: "legacy".into(), ..Default::default() })
    }

    /// `MinecraftInstance::getJarMods()` — the files the jar-mod libraries resolve
    /// to, with the instance `jarmods/` dir as the local-override path.
    pub fn jar_mod_files(&self, ctx: &RuntimeContext, data_root: &Path, jarmods_dir: &Path) -> Vec<PathBuf> {
        self.jar_mods
            .iter()
            .flat_map(|l| {
                let mut f = ApplicableFiles::default();
                l.applicable_files(ctx, data_root, Some(jarmods_dir), &mut f);
                f.jar
            })
            .collect()
    }

    /// The unmodded main jar (`profile->getMainJar()`'s first applicable file).
    pub fn main_jar_file(&self, ctx: &RuntimeContext, data_root: &Path, local_library_path: &Path) -> Option<PathBuf> {
        self.main_jar
            .as_ref()
            .and_then(|m| {
                let mut f = ApplicableFiles::default();
                m.applicable_files(ctx, data_root, Some(local_library_path), &mut f);
                f.jar.first().cloned()
            })
            .filter(|p| !p.as_os_str().is_empty())
    }

    pub fn has_trait(&self, t: &str) -> bool {
        self.traits.contains(t)
    }

    /// `getLibraryFiles(runtimeContext, jars, nativeJars, overridePath, tempPath)`.
    /// Returns `(classpath jars, native jars)`. `local_library_path` is the
    /// instance's `libraries/`, `bin_root` the game dir's `bin/` (jar-modded
    /// `minecraft.jar`).
    pub fn library_files(&self, ctx: &RuntimeContext, data_root: &Path, local_library_path: &Path, bin_root: &Path, add_jar_mods: bool) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let mut f = ApplicableFiles::default();
        for l in &self.libraries {
            l.applicable_files(ctx, data_root, Some(local_library_path), &mut f);
        }
        if let Some(main) = &self.main_jar {
            if !self.jar_mods.is_empty() && add_jar_mods {
                f.jar.push(bin_root.join("minecraft.jar"));
            } else {
                main.applicable_files(ctx, data_root, Some(local_library_path), &mut f);
            }
        }
        for l in &self.native_libraries {
            l.applicable_files(ctx, data_root, Some(local_library_path), &mut f);
        }
        let mut natives = f.native;
        match ctx.java_architecture.as_str() {
            "32" => natives.extend(f.native32),
            "64" => natives.extend(f.native64),
            _ => {}
        }
        (f.jar, natives)
    }
}
