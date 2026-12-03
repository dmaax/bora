//! The settings page of an instance: `ui/widgets/MinecraftSettingsWidget.cpp`
//! and `JavaSettingsWidget.cpp`. Only settings the launch follows are listed;
//! the others in a group keep their values.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use rl_auth::{AccountStore, Keychain};
use rl_config::{Flavor, InstanceSettings, SettingsFile, catalog};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Starts a group. `id` is the setting that turns the group on; empty = always on.
    Group,
    Check,
    Text,
    Number(RangeInclusive<i64>),
    /// `NAME=value` lines.
    Variables,
    /// An account's name.
    Account,
}

/// One line of the page.
#[derive(Debug, Clone)]
pub struct Row {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub text: String,
    pub checked: bool,
}

const MEMORY: Kind = Kind::Number(8..=1_048_576);
const PIXELS: Kind = Kind::Number(1..=65_536);

const ROWS: &[(Kind, &str, &str)] = &[
    (Kind::Group, "", "General"),
    (Kind::Text, "name", "Name"),
    (Kind::Group, "OverrideMemory", "Memory"),
    (MEMORY, "MinMemAlloc", "Minimum (MiB)"),
    (MEMORY, "MaxMemAlloc", "Maximum (MiB)"),
    (Kind::Group, "OverrideJavaArgs", "Java arguments"),
    (Kind::Text, "JvmArgs", "Arguments"),
    (Kind::Group, "OverrideWindow", "Game window"),
    (PIXELS, "MinecraftWinWidth", "Width (pixels)"),
    (PIXELS, "MinecraftWinHeight", "Height (pixels)"),
    (Kind::Group, "UseAccountForInstance", "Account for this instance"),
    (Kind::Account, "InstanceAccountId", "Account"),
    (Kind::Group, "JoinServerOnLaunch", "Join on launch"),
    (Kind::Text, "JoinServerOnLaunchAddress", "Server address"),
    (Kind::Text, "JoinWorldOnLaunch", "or world folder (1.20+)"),
    (Kind::Group, "OverrideCommands", "Custom commands"),
    (Kind::Text, "PreLoadCommand", "Before loading"),
    (Kind::Text, "PreLaunchCommand", "Before launch"),
    (Kind::Text, "WrapperCommand", "Wrapper"),
    (Kind::Text, "PostExitCommand", "After exit"),
    (Kind::Group, "OverrideEnv", "Environment variables"),
    (Kind::Variables, "Env", "NAME=value, one per line"),
    (Kind::Group, "OverridePerformance", "Performance"),
    (Kind::Check, "UseDiscreteGpu", "Use discrete GPU"),
    (Kind::Check, "UseZink", "Use Zink"),
    (Kind::Group, "OverrideNativeWorkarounds", "Native libraries"),
    (Kind::Check, "UseNativeGLFW", "Use system GLFW"),
    (Kind::Text, "CustomGLFWPath", "GLFW library path"),
    (Kind::Check, "UseNativeOpenAL", "Use system OpenAL"),
    (Kind::Text, "CustomOpenALPath", "OpenAL library path"),
    (Kind::Group, "OverrideLegacySettings", "Legacy versions"),
    (Kind::Check, "OnlineFixes", "Online fixes (experimental)"),
    (Kind::Group, "OverrideGameTime", "Game time"),
    (Kind::Check, "RecordGameTime", "Record time spent playing"),
];

struct Open {
    data: crate::Data,
    inst: InstanceSettings,
}

fn open(dir: Option<&Path>, instance: &str) -> Result<Open> {
    let data = crate::open_data(dir)?;
    let root: PathBuf = crate::find_instance(&data.path, &data.global, instance)?;
    Ok(Open { inst: InstanceSettings::new(SettingsFile::load(&root.join("instance.cfg"), Flavor::native())?), data })
}

/// The name of the account chosen for the instance, if it still exists.
pub fn account(dir: Option<&Path>, instance: &str) -> Result<Option<String>> {
    let Open { data, inst } = open(dir, instance)?;
    let id = inst.get("InstanceAccountId", &data.global)?.to_qstring();
    if id.is_empty() {
        return Ok(None);
    }
    let store = AccountStore::open(&data.path, Keychain)?;
    Ok(store.find(&id).and_then(|i| store.accounts().nth(i)).map(|a| a.profile.name.clone()))
}

pub fn load(dir: Option<&Path>, instance: &str) -> Result<Vec<Row>> {
    let Open { data, inst } = open(dir, instance)?;
    ROWS.iter()
        .map(|(kind, id, label)| {
            let mut row = Row { id, label, kind: kind.clone(), text: String::new(), checked: id.is_empty() };
            if id.is_empty() {
                return Ok(row);
            }
            let value = inst.get(id, &data.global)?;
            match kind {
                Kind::Group | Kind::Check => row.checked = value.to_bool(),
                Kind::Text => row.text = value.to_qstring(),
                Kind::Number(_) => row.text = value.to_int().to_string(),
                Kind::Account => row.text = account(dir, instance)?.unwrap_or_default(),
                Kind::Variables => {
                    let variables: Map<String, Value> = serde_json::from_str(&value.to_qstring()).unwrap_or_default();
                    let lines = variables.iter().map(|(name, v)| format!("{name}={}", v.as_str().map_or_else(|| v.to_string(), str::to_owned)));
                    row.text = lines.collect::<Vec<_>>().join("\n");
                }
            }
            Ok(row)
        })
        .collect()
}

fn variables(text: &str) -> Result<String> {
    let mut map = Map::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once('=').map(|(n, v)| (n.trim(), v.trim())).filter(|(n, _)| !n.is_empty()).with_context(|| format!("\"{line}\" is not NAME=value"))?;
        map.insert(name.into(), value.into());
    }
    Ok(rl_qtjson::to_compact(&Value::Object(map)))
}

/// What to store, for one row of an active group.
fn value(row: &Row, data: &crate::Data) -> Result<rl_config::Var> {
    let text = row.text.trim();
    Ok(match &row.kind {
        Kind::Group | Kind::Check => row.checked.into(),
        Kind::Text => text.replace('\n', " ").into(),
        Kind::Number(range) => {
            let number = text.parse::<i64>().ok().filter(|n| range.contains(n));
            number.with_context(|| format!("{} must be a number from {} to {}", row.label, range.start(), range.end()))?.into()
        }
        Kind::Variables => variables(text)?.into(),
        Kind::Account => {
            let store = AccountStore::open(&data.path, Keychain)?;
            let account = store.find(text).and_then(|i| store.accounts().nth(i)).ok_or_else(|| anyhow!("choose an account for this instance, or log in first"))?;
            account.profile.id.clone().into()
        }
    })
}

/// Stores the page. Nothing is changed if a value is not valid.
pub fn save(dir: Option<&Path>, instance: &str, rows: &[Row]) -> Result<()> {
    let Open { mut data, mut inst } = open(dir, instance)?;
    // Each group's setting, whether it is on, and its values.
    let mut groups = Vec::new();
    for group in rows.chunk_by(|_, next| next.kind != Kind::Group) {
        let [head, fields @ ..] = group else { continue };
        let mut values = Vec::new();
        for row in fields.iter().filter(|_| head.checked) {
            values.push((row.id, value(row, &data)?));
        }
        groups.push((head, fields, values));
    }
    let text = |id: &str| rows.iter().find(|r| r.id == id).map(|r| r.text.trim()).unwrap_or_default();
    ensure!(!text("name").is_empty(), "the instance needs a name");
    if rows.iter().any(|r| r.id == "JoinServerOnLaunch" && r.checked) && text("JoinServerOnLaunchAddress").is_empty() == text("JoinWorldOnLaunch").is_empty() {
        bail!("to join on launch, enter either a server or a world");
    }

    for (head, fields, mut values) in groups {
        let gated = || catalog::INSTANCE.iter().filter(|s| matches!(s.kind, catalog::InstanceSettingKind::Override { gate, .. } if gate == head.id)).map(|s| s.id);
        if !head.checked {
            inst.set(head.id, false, &mut data.global)?;
            for id in gated().chain(fields.iter().map(|r| r.id)) {
                inst.reset(id, &mut data.global)?;
            }
            continue;
        }
        if !head.id.is_empty() {
            // Settings that are not listed keep the value they have now.
            for id in gated().filter(|id| fields.iter().all(|r| r.id != *id)) {
                values.push((id, inst.get(id, &data.global)?));
            }
            inst.set(head.id, true, &mut data.global)?;
        }
        if let [("MinMemAlloc", min), ("MaxMemAlloc", max), ..] = &mut values[..]
            && min.to_int() > max.to_int()
        {
            std::mem::swap(min, max);
        }
        for (id, value) in values {
            inst.set(id, value, &mut data.global)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_override_and_inherit() {
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (Some(dir.path()), dir.path().join("instances/a"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[]}"#).unwrap();
        // A launch leaves inherited values in the file; PermGen is an old one.
        std::fs::write(root.join("instance.cfg"), "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=A\nPermGen=64\nnotes=mine\n").unwrap();
        std::fs::write(dir.path().join("prismlauncher.cfg"), "[General]\nConfigVersion=1.3\nMaxMemAlloc=3000\nPermGen=200\n").unwrap();
        let get = |id: &str| {
            let o = open(data, "a").unwrap();
            o.inst.get(id, &o.data.global).unwrap().to_qstring()
        };
        let edit = |changes: &[(&str, &str)]| {
            let mut rows = load(data, "a").unwrap();
            for (id, text) in changes {
                let row = rows.iter_mut().find(|r| r.id == *id).unwrap();
                match row.kind {
                    Kind::Group | Kind::Check => row.checked = *text == "true",
                    _ => row.text = (*text).into(),
                }
            }
            save(data, "a", &rows)
        };

        let memory = [("OverrideMemory", "true"), ("MinMemAlloc", "5000"), ("MaxMemAlloc", "1000")];
        edit(&[&memory[..], &[("name", "B"), ("OverrideEnv", "true"), ("Env", "B = 2=3\n\nA=1")]].concat()).unwrap();
        assert_eq!([get("MinMemAlloc"), get("MaxMemAlloc"), get("PermGen")], ["1000", "5000", "200"]);
        assert_eq!([get("name"), get("notes"), get("Env")], ["B", "mine", r#"{"A":"1","B":"2=3"}"#]);
        assert_eq!(load(data, "a").unwrap().iter().find(|r| r.id == "Env").unwrap().text, "A=1\nB=2=3");

        // Invalid values change nothing.
        let before = std::fs::read(root.join("instance.cfg")).unwrap();
        for bad in [
            &[("name", " ")][..],
            &[("name", "C"), ("MaxMemAlloc", "lots")],
            &[("name", "C"), ("Env", "novalue")],
            &[("name", "C"), ("UseAccountForInstance", "true")],
            &[("name", "C"), ("JoinServerOnLaunch", "true")],
        ] {
            assert!(edit(bad).is_err(), "{bad:?}");
        }
        assert_eq!(std::fs::read(root.join("instance.cfg")).unwrap(), before);

        edit(&[("OverrideMemory", "false"), ("JoinServerOnLaunch", "true"), ("JoinServerOnLaunchAddress", "example.org")]).unwrap();
        assert_eq!([get("MaxMemAlloc"), get("JoinServerOnLaunchAddress")], ["3000", "example.org"]);
        edit(&[("JoinServerOnLaunch", "false")]).unwrap();
        assert_eq!(get("JoinServerOnLaunchAddress"), "");
        assert_eq!(std::fs::read_to_string(dir.path().join("prismlauncher.cfg")).unwrap().matches("MaxMemAlloc=3000").count(), 1);
    }
}
