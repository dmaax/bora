//! List construction for the instance view: group headers interleaved
//! with instance rows, collapse support (the `hidden` flags of
//! `instgroups.json`), the search box. Pure logic, unit-tested.
//! The instances come sorted (`bora_engine::instances::list`, InstanceProxyModel's
//! `subSortLessThan`); groups are ordered like `InstanceView::updateGeometries`.

use slint::{Model, SharedString, VecModel};

use crate::Entry;

/// A row in the instance list: either a group header (the group name in
/// `group`, "" for the ungrouped instances, `entry == None`) or an instance.
#[derive(Clone)]
pub struct Row {
    pub group: String,
    pub entry: Option<Entry>,
    /// A header whose group is collapsed.
    pub collapsed: bool,
}

impl Row {
    fn header(group: &str, collapsed: bool) -> Row {
        Row { group: group.to_owned(), entry: None, collapsed }
    }

    fn instance(e: Entry) -> Row {
        Row { group: String::new(), entry: Some(e), collapsed: false }
    }
}

/// Shows the rows and which one is selected. Rows that did not change are
/// kept, so a click on a row that selects it does not recreate it (its
/// double-click would be lost).
pub fn show(ui: &crate::MainWindow, rows: &[Row], icons: &mut crate::icons::Icons) {
    ui.set_selected_row(rows.iter().position(|r| r.entry.as_ref().is_some_and(|e| e.selected)).map_or(-1, |i| i as i32));
    let rows = rows_of(rows, icons);
    let model = ui.get_instances();
    if model.row_count() == rows.len() {
        for (i, row) in rows.into_iter().enumerate() {
            if model.row_data(i).as_ref() != Some(&row) {
                model.set_row_data(i, row);
            }
        }
    } else {
        ui.set_instances(std::rc::Rc::new(VecModel::from(rows)).into());
    }
}

fn rows_of(rows: &[Row], icons: &mut crate::icons::Icons) -> Vec<crate::InstanceRow> {
    {
        rows.iter()
            .map(|r| crate::InstanceRow {
                icon: r.entry.as_ref().map(|e| icons.image(&e.icon_key)).unwrap_or_default(),
                label: SharedString::from(match &r.entry {
                    Some(e) => e.label.as_str(),
                    // VisualGroup::drawHeader
                    None if r.group.is_empty() => "Ungrouped",
                    None => r.group.as_str(),
                }),
                group: SharedString::from(r.group.as_str()),
                header: r.entry.is_none(),
                collapsed: r.collapsed,
                status: SharedString::from(r.entry.as_ref().map(|e| e.status.text()).unwrap_or_default()),
            })
            .collect::<Vec<_>>()
    }
}

/// Header rows interleaved with instance rows, groups by name
/// (`QMap<LocaleString, …>`: `localeAwareCompare`), the ungrouped instances
/// first (the group "", drawn as "Ungrouped"). A collapsed group (`hidden`)
/// keeps only its header. With a search text only matching instances (name
/// contains it, ignoring case) and their groups are shown.
pub fn build_rows(entries: &[Entry], groups: &bora_instance::groups::GroupList, filter: &str) -> Vec<Row> {
    let mut grouped: Vec<(String, Vec<Entry>)> = Vec::new();
    let filter = filter.trim().to_lowercase();
    for e in entries.iter().filter(|e| e.label.to_lowercase().contains(&filter)) {
        let g = groups.group_of(&e.id).unwrap_or("");
        if let Some(slot) = grouped.iter_mut().find(|(name, _)| name == g) {
            slot.1.push(e.clone());
        } else {
            grouped.push((g.to_owned(), vec![e.clone()]));
        }
    }
    grouped.sort_by(|a, b| bora_instance::sort::locale_cmp(&a.0, &b.0).then_with(|| a.0.cmp(&b.0)));
    let mut out = Vec::new();
    for (name, members) in grouped {
        let collapsed = if name.is_empty() { groups.ungrouped_hidden } else { groups.groups.get(&name).is_some_and(|g| g.hidden) };
        out.push(Row::header(&name, collapsed));
        if !collapsed {
            out.extend(members.into_iter().map(Row::instance));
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
        Entry { id: id.into(), selected: false, label: format!("L{id}"), icon_key: "default".into(), status: Status::Idle }
    }

    fn groups(pairs: &[(&str, &[&str])]) -> bora_instance::groups::GroupList {
        let mut g = bora_instance::groups::GroupList::default();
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
        let mut groups = groups(&[("Vanilla", &["g1"]), ("Modded", &["g2"])]);
        let rows = build_rows(&entries, &groups, "");
        let shown = |rows: &[Row]| rows.iter().map(|r| r.entry.as_ref().map_or(format!("[{}{}]", r.group, if r.collapsed { "+" } else { "" }), |e| e.id.clone())).collect::<Vec<_>>();
        // ungrouped first, then header + member per group, groups by name
        assert_eq!(shown(&rows), ["[]", "a", "b", "[Modded]", "g2", "[Vanilla]", "g1"]);

        // a hidden group keeps its header only; so does the ungrouped one
        groups.groups.get_mut("Vanilla").unwrap().hidden = true;
        assert_eq!(shown(&build_rows(&entries, &groups, "")), ["[]", "a", "b", "[Modded]", "g2", "[Vanilla+]"]);
        groups.ungrouped_hidden = true;
        assert_eq!(shown(&build_rows(&entries, &groups, "")), ["[+]", "[Modded]", "g2", "[Vanilla+]"]);
    }

    #[test]
    fn search_keeps_matching_instances_and_their_groups() {
        let entries = vec![entry("a", None), entry("b", None), entry("g1", None), entry("g2", None)];
        let groups = groups(&[("Vanilla", &["g1"]), ("Modded", &["g2"])]);
        let ids = |filter| build_rows(&entries, &groups, filter).iter().map(|r| r.entry.as_ref().map_or(format!("[{}]", r.group), |e| e.id.clone())).collect::<Vec<_>>();
        assert_eq!(ids("lg1"), ["[Vanilla]", "g1"]);
        assert_eq!(ids(" LB "), ["[]", "b"]);
        assert_eq!(ids("zzz"), Vec::<String>::new());
    }
}
