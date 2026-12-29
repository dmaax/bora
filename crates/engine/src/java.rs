//! Which Java an instance runs with: `minecraft/launch/AutoInstallJava.cpp`,
//! `java/JavaInstallList.cpp`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use bora_config::{Flavor, GlobalSettings, InstanceSettings, SettingsFile};
use bora_gamefiles::meta_files::{MetaFiles, NetMode};
use bora_java::{find, install};
use bora_launch::{JavaVersion, Platform, runtime};
use bora_meta::LaunchProfile;
use bora_net::NetJob;

use crate::EventSink;

#[derive(Debug, Clone)]
pub struct Installation {
    pub path: PathBuf,
    pub version: JavaVersion,
    /// `os.arch`, e.g. `amd64`.
    pub arch: String,
    pub vendor: String,
    /// `JavaArchitecture` is `64`.
    pub is_64bit: bool,
}

fn java_dir(data: &Path, global: &GlobalSettings) -> Result<PathBuf> {
    Ok(data.join(global.get("JavaDir")?.to_qstring()))
}

/// Every Java that works, in Prism's order: by architecture, then oldest first.
async fn installations(data: &Path, global: &GlobalSettings, jars: Option<&Path>) -> Result<Vec<Installation>> {
    let checker = crate::helper_jars(jars)?.new_launch.with_file_name("JavaCheck.jar");
    let env = bora_launch::env::clean_environment(&std::env::vars().collect(), Platform::current());
    let mut checks = tokio::task::JoinSet::new();
    for path in find::candidates(Path::new("/"), &|name| std::env::var(name).ok(), &java_dir(data, global)?) {
        let (checker, env) = (checker.clone(), env.clone());
        checks.spawn(async move {
            let info = runtime::check_java(&path, &checker, &env).await.ok()?;
            Some(installation(path, info))
        });
    }
    let mut found: Vec<Installation> = checks.join_all().await.into_iter().flatten().collect();
    found.sort_by_cached_key(|j| (j.arch.clone(), j.version.major, j.version.minor, j.version.security, j.path.clone()));
    Ok(found)
}

fn installation(path: PathBuf, info: runtime::JavaInfo) -> Installation {
    Installation { path, version: JavaVersion::parse(&info.version), is_64bit: info.architecture == "64", arch: info.real_architecture, vendor: info.vendor }
}

/// `JavaInstallList` for the launcher's own settings (the setup wizard's list).
pub async fn installations_in(dir: Option<&Path>) -> Result<Vec<Installation>> {
    let data = crate::open_data(dir)?;
    installations(&data.path, &data.global, None).await
}

/// What `JavaChecker` found out about one Java (`JavaChecker::Result::Validity`).
#[derive(Debug, Clone)]
pub enum Checked {
    Valid(Installation),
    ReturnedInvalidData(String),
    Errored(String),
}

/// `JavaChecker` on one executable; an error when JavaCheck.jar is missing
/// (`JavaCommon::javaCheckNotFound`).
pub async fn check(path: &Path) -> Result<Checked> {
    let checker = crate::helper_jars(None)?.new_launch.with_file_name("JavaCheck.jar");
    let env = bora_launch::env::clean_environment(&std::env::vars().collect(), Platform::current());
    Ok(match runtime::check_java(path, &checker, &env).await {
        Ok(info) => Checked::Valid(installation(path.to_owned(), info)),
        Err(e) if e == INVALID_DATA => Checked::ReturnedInvalidData(e),
        Err(e) => Checked::Errored(e),
    })
}

/// `bora_launch::runtime::check_java`'s text for output it could not read.
const INVALID_DATA: &str = "Java checker returned invalid data";

/// Downloads the Java the profile asks for, unless it is already there.
async fn download(profile: &LaunchProfile, java_dir: &Path, meta: &MetaFiles, job: &NetJob, mode: NetMode, sink: &dyn EventSink) -> Result<PathBuf> {
    let name = &profile.compatible_java_name;
    let java = bora_java::managed(java_dir, name).context("the version's metadata does not say which Java it needs")?;
    if java.exists() {
        return Ok(java);
    }
    if mode == NetMode::Offline {
        bail!("it cannot be downloaded offline");
    }
    let platform = install::platform().context("there are no downloads for this system")?;
    for major in &profile.compatible_java_majors {
        let Ok(file) = meta.load_version("net.minecraft.java", &format!("java{major}"), mode).await else { continue };
        let Some(runtime) = install::runtime(&file, &platform, name) else { continue };
        sink.launcher_line(format!("Downloading Java {major}..."));
        let shown = std::cell::Cell::new(0);
        let progress = |done: usize, total: usize| {
            let percent = done * 100 / total.max(1) / 20 * 20;
            if percent > shown.replace(percent) {
                sink.launcher_line(format!("Downloading Java {major}: {percent}%"));
            }
        };
        return Ok(install::install(job, &runtime, java_dir, &progress).await?);
    }
    bail!("there is no download for {platform}")
}

pub(crate) struct Choice<'a> {
    pub data: &'a Path,
    pub profile: &'a LaunchProfile,
    pub meta: &'a MetaFiles,
    pub job: &'a NetJob,
    pub mode: NetMode,
    pub jars: Option<&'a Path>,
    pub sink: &'a dyn EventSink,
}

impl Choice<'_> {
    /// `AutoInstallJava::executeTask`: sets the instance's Java, if that is automatic.
    pub async fn apply(&self, inst: &mut InstanceSettings, global: &mut GlobalSettings) -> Result<()> {
        if !global.get("AutomaticJavaSwitch")?.to_bool()
            || (inst.get("OverrideJavaLocation", global)?.to_bool() && Path::new(&inst.get("JavaPath", global)?.to_qstring()).exists())
        {
            return Ok(());
        }
        match self.find(global).await? {
            Some(java) => {
                let path = java.display().to_string();
                self.sink.launcher_line(format!("Compatible Java found at: {path}."));
                inst.set("OverrideJavaLocation", true, global)?;
                inst.set("JavaPath", path, global)?;
                inst.set("AutomaticJava", true, global)?;
            }
            None => self.sink.launcher_line("No compatible Java version was found. Using the default one.".into()),
        }
        Ok(())
    }

    async fn find(&self, global: &GlobalSettings) -> Result<Option<PathBuf>> {
        let majors = &self.profile.compatible_java_majors;
        let pinned: serde_json::Value = serde_json::from_str(&global.get("PinnedJavaPaths")?.to_qstring()).unwrap_or_default();
        for major in majors {
            let Some(path) = pinned.get(major.to_string()).and_then(|p| p.as_str()).filter(|p| !p.is_empty()) else { continue };
            match crate::find_executable(path) {
                Some(java) => return Ok(Some(java)),
                None => self.sink.launcher_line(format!("The Java {major} path pinned in the settings does not exist: {path}")),
            }
        }
        if global.get("AutomaticJavaDownload")?.to_bool() {
            match download(self.profile, &java_dir(self.data, global)?, self.meta, self.job, self.mode, self.sink).await {
                Ok(java) => return Ok(Some(java)),
                // Prism gives up here (D-022).
                Err(e) => self.sink.launcher_line(format!("Java was not downloaded: {e:#}. Looking for an installed one...")),
            }
        }
        let found = installations(self.data, global, self.jars).await?;
        Ok(found.into_iter().find(|j| majors.contains(&j.version.major.into())).map(|j| j.path))
    }
}

/// `BaseInstance::setManagedPack`: another Minecraft version may need another Java.
pub(crate) fn forget_automatic(root: &Path, global: &mut GlobalSettings) -> Result<()> {
    let mut inst = InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?);
    if global.get("AutomaticJavaSwitch")?.to_bool() && inst.get("AutomaticJava", global)?.to_bool() && inst.get("OverrideJavaLocation", global)?.to_bool() {
        inst.set("OverrideJavaLocation", false, global)?;
        inst.set("JavaPath", "", global)?;
    }
    Ok(())
}

/// The Java settings of one instance, for the UI.
pub struct JavaSettings {
    data: crate::Data,
    root: PathBuf,
}

impl JavaSettings {
    pub fn open(dir: Option<&Path>, instance: &str) -> Result<JavaSettings> {
        let data = crate::open_data(dir)?;
        let root = crate::find_instance(&data.path, &data.global, instance)?;
        Ok(JavaSettings { data, root })
    }

    fn instance(&self) -> Result<InstanceSettings> {
        Ok(InstanceSettings::new(SettingsFile::load(&self.root.join("instance.cfg"), Flavor::native())?))
    }

    pub async fn installations(&self) -> Result<Vec<Installation>> {
        installations(&self.data.path, &self.data.global, None).await
    }

    /// The Java chosen by the user for this instance.
    pub fn chosen(&self) -> Result<Option<String>> {
        let (inst, global) = (self.instance()?, &self.data.global);
        let chosen = inst.get("OverrideJavaLocation", global)?.to_bool() && !inst.get("AutomaticJava", global)?.to_bool();
        Ok(if chosen { Some(inst.get("JavaPath", global)?.to_qstring()) } else { None })
    }

    /// `None` = not set for this instance.
    pub fn choose(&mut self, path: Option<&str>) -> Result<()> {
        let mut inst = self.instance()?;
        let global = &mut self.data.global;
        inst.set("OverrideJavaLocation", path.is_some(), global)?;
        inst.set("JavaPath", path.unwrap_or_default(), global)?;
        inst.set("AutomaticJava", false, global)?;
        Ok(())
    }

    /// Whether Java is chosen and downloaded automatically, for all instances.
    pub fn automatic(&self) -> Result<bool> {
        Ok(self.data.global.get("AutomaticJavaSwitch")?.to_bool())
    }

    pub fn set_automatic(&mut self, on: bool) -> Result<()> {
        self.data.global.set("AutomaticJavaSwitch", on)?;
        self.data.global.set("AutomaticJavaDownload", on)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_automatic_java_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("instances/a");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        let cfg = |automatic: bool| format!("[General]\nConfigVersion=1.3\nInstanceType=OneSix\nOverrideJavaLocation=true\nJavaPath=/x/java\nAutomaticJava={automatic}\n");

        let after_update = |automatic: bool, switch: bool| {
            std::fs::write(root.join("instance.cfg"), cfg(automatic)).unwrap();
            JavaSettings::open(Some(dir.path()), "a").unwrap().set_automatic(switch).unwrap();
            forget_automatic(&root, &mut crate::open_data(Some(dir.path())).unwrap().global).unwrap();
            std::fs::read_to_string(root.join("instance.cfg")).unwrap().contains("JavaPath=/x/java")
        };
        assert!(!after_update(true, true));
        assert!(after_update(false, true), "the user's choice is kept");
        assert!(after_update(true, false));

        let mut settings = JavaSettings::open(Some(dir.path()), "a").unwrap();
        settings.choose(Some("/y/java")).unwrap();
        assert_eq!(settings.chosen().unwrap().as_deref(), Some("/y/java"));
        settings.choose(None).unwrap();
        assert_eq!(settings.chosen().unwrap(), None);
    }
}
