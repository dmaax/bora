//! List construction for the instance view: group headers interleaved
//! with instance rows, collapse support. Pure logic, unit-tested.

use std::collections::HashSet;

use slint::{SharedString, VecModel};

use crate::Entry;

/// A row in the instance list: either a group header (the group name in
/// `group`, `entry == None`) or an instance (`group == ""`).
#[derive(Clone)]
pub struct Row {
    pub group: String,
    pub entry: Option<Entry>,
}

pub fn rows_of(rows: &[Row]) -> VecModel<crate::InstanceRow> {
    VecModel::from(
        rows.iter()
            .map(|r| crate::InstanceRow {
                label: SharedString::from(r.entry.as_ref().map(|e| e.label.as_str()).unwrap_or_default()),
                group: SharedString::from(r.group.as_str()),
                status: SharedString::from(r.entry.as_ref().map(|e| e.status.text()).unwrap_or_default()),
                selected: r.entry.as_ref().is_some_and(|e| e.selected),
            })
            .collect::<Vec<_>>(),
    )
}

/// Header rows interleaved with instance rows, group order from
/// `instgroups.json`, ungrouped instances first (Prism's "ungrouped" section).
/// Collapsed groups keep only their header (with an indicator).
pub fn build_rows(entries: &[Entry], groups: &rl_instance::groups::GroupList, collapsed: &HashSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    let mut grouped: Vec<(String, Vec<Entry>)> = Vec::new();
    for e in entries {
        if let Some(g) = groups.group_of(&e.id) {
            if let Some(slot) = grouped.iter_mut().find(|(name, _)| name == g) {
                slot.1.push(e.clone());
            } else {
                grouped.push((g.to_owned(), vec![e.clone()]));
            }
        } else {
            // ungrouped instances go into the flat list on top
            out.push(Row { group: String::new(), entry: Some(e.clone()) });
        }
    }
    for (name, members) in grouped {
        out.push(Row { group: name.clone(), entry: None });
        if !collapsed.contains(&name) {
            out.extend(members.into_iter().map(|e| Row { group: String::new(), entry: Some(e) }));
        }
    }
    out
}

/// Refresh selection flags and statuses in the interleaved rows from the
/// canonical entries list.
pub fn rebuild_rows(rows: &mut [Row], entries: &[Entry]) {
    for row in rows.iter_mut() {
        if let Some(e) = &mut row.entry
            && let Some(src) = entries.iter().find(|x| x.id == e.id)
        {
            e.selected = src.selected;
            e.status = src.status;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Status;

    fn entry(id: &str, _group: Option<&str>) -> Entry {
        Entry { id: id.into(), selected: false, label: format!("L{id}"), status: Status::Idle }
    }

    fn groups(pairs: &[(&str, &[&str])]) -> rl_instance::groups::GroupList {
        let mut g = rl_instance::groups::GroupList::default();
        for (name, ids) in pairs {
            g.groups
                .entry((*name).to_owned())
                .or_default()
                .instances
                .extend(ids.iter().map(|i| i.to_string()));
        }
        g
    }

    #[test]
    fn grouped_and_ungrouped_with_collapse() {
        let entries = vec![entry("a", None), entry("b", None), entry("g1", None), entry("g2", None)];
        let groups = groups(&[("Vanilla", &["g1"]), ("Modded", &["g2"])]);
        let rows = build_rows(&entries, &groups, &Default::default());
        // ungrouped first, then header + member per group
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].entry.as_ref().unwrap().id, "a");
        assert_eq!(rows[2].group, "Vanilla");
        assert_eq!(rows[3].entry.as_ref().unwrap().id, "g1");
        assert_eq!(rows[4].group, "Modded");

        // collapsing Vanilla drops its member; Modded stays open
        let mut collapsed = HashSet::new();
        collapsed.insert("Vanilla".into());
        let rows = build_rows(&entries, &groups, &collapsed);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[2].group, "Vanilla"); // Vanilla header kept
        assert_eq!(rows[3].group, "Modded"); // Modded header next
        assert!(rows[4].group.is_empty() && rows[4].entry.as_ref().unwrap().id == "g2"); // g2 under Modded
    }
}