//! Instance groups in `instgroups.json`: `InstanceList::setInstanceGroup`
//! ("Change Group…", `MainWindow::on_actionChangeInstGroup_triggered`),
//! `getGroups` and `on_GroupStateChanged` (a group header collapsed or
//! expanded, saved as `hidden`). The file format is `bora_instance::groups`.

use std::path::Path;

use anyhow::Result;
use bora_instance::groups::GroupList;

fn load(data: &Path) -> Result<GroupList> {
    Ok(GroupList::load(data, &data.join("instances"))?.0)
}

fn save(data: &Path, groups: &GroupList) -> Result<()> {
    bora_config::fsx::atomic_write(&GroupList::path(data), &groups.to_bytes())?;
    Ok(())
}

/// `QString::simplified`: trimmed, inner whitespace runs become one space.
pub fn simplified(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The groups and whether each is collapsed; the ungrouped instances are the
/// group "".
pub fn list(dir: Option<&Path>) -> Result<GroupList> {
    load(&crate::open_data(dir)?.path)
}

/// `getGroups` (the groups that have instances), by name, for the
/// "Change Group…" choices; "" first, as Prism prepends it.
pub fn choices(dir: Option<&Path>) -> Result<Vec<String>> {
    let groups = list(dir)?;
    let mut names: Vec<String> = groups.groups.iter().filter(|(_, g)| !g.instances.is_empty()).map(|(n, _)| n.clone()).collect();
    names.sort_by(|a, b| bora_instance::sort::locale_cmp(a, b).then_with(|| a.cmp(b)));
    names.insert(0, String::new());
    Ok(names)
}

/// `setInstanceGroup(id, name.simplified())`; an empty name ungroups it.
/// Saved only when it changed.
pub fn set_group(dir: Option<&Path>, id: &str, name: &str) -> Result<()> {
    let data = crate::open_data(dir)?.path;
    let name = simplified(name);
    let mut groups = load(&data)?;
    let before = groups.clone();
    if groups.group_of(id) == Some(name.as_str()) {
        return Ok(());
    }
    for group in groups.groups.values_mut() {
        group.instances.remove(id);
    }
    if !name.is_empty() {
        groups.groups.entry(name).or_default().instances.insert(id.to_owned());
    }
    // decreaseGroupCount: a group without instances is forgotten, with its state.
    groups.groups.retain(|_, g| !g.instances.is_empty());
    if groups != before {
        save(&data, &groups)?;
    }
    Ok(())
}

/// `on_GroupStateChanged`: the header of `group` ("" = ungrouped) collapsed or
/// expanded. Always saved, like Prism.
pub fn set_collapsed(dir: Option<&Path>, group: &str, collapsed: bool) -> Result<()> {
    let data = crate::open_data(dir)?.path;
    let mut groups = load(&data)?;
    if group.is_empty() {
        groups.ungrouped_hidden = collapsed;
    } else if let Some(g) = groups.groups.get_mut(group) {
        g.hidden = collapsed;
    }
    save(&data, &groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_group_and_collapse() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let file = || std::fs::read_to_string(dir.path().join("instgroups.json")).unwrap();
        set_group(data, "a", "  Modded   packs ").unwrap();
        set_group(data, "b", "Vanilla").unwrap();
        assert_eq!(choices(data).unwrap(), ["", "Modded packs", "Vanilla"]);
        set_collapsed(data, "Vanilla", true).unwrap();
        set_collapsed(data, "", true).unwrap();
        // saveGroupList: formatVersion "1", hidden, icon, instances; ungrouped.hidden only when set.
        assert_eq!(
            file(),
            "{\n    \"formatVersion\": \"1\",\n    \"groups\": {\n        \"Modded packs\": {\n            \"hidden\": false,\n            \"icon\": \"\",\n            \"instances\": [\n                \"a\"\n            ]\n        },\n        \"Vanilla\": {\n            \"hidden\": true,\n            \"icon\": \"\",\n            \"instances\": [\n                \"b\"\n            ]\n        }\n    },\n    \"ungrouped\": {\n        \"hidden\": true\n    }\n}\n"
        );
        let groups = list(data).unwrap();
        assert!(groups.groups["Vanilla"].hidden && groups.ungrouped_hidden && !groups.groups["Modded packs"].hidden);

        // Moving b out empties Vanilla: it goes, with its state.
        set_group(data, "b", "Modded packs").unwrap();
        set_collapsed(data, "", false).unwrap();
        assert!(!file().contains("Vanilla") && !file().contains("ungrouped"));
        set_group(data, "b", "Vanilla").unwrap();
        assert!(!list(data).unwrap().groups["Vanilla"].hidden);
        set_group(data, "a", "").unwrap();
        assert_eq!(list(data).unwrap().group_of("a"), None);
    }

    #[test]
    fn simplified_like_qt() {
        assert_eq!(simplified("  a \t b\n c  "), "a b c");
        assert_eq!(simplified("   "), "");
    }
}
