//! The choice of optional mods: port of `AtlOptionalModListModel` in
//! `ui/pages/modplatform/atlauncher/AtlOptionalModDialog.cpp`.
//!
//! Prism's rules are kept as they run, including two effects of its code:
//! the per-dependency list of dependents is a copy (`auto dependents =
//! m_dependents[name]`), so it is always empty — turning a mod off turns
//! off its hidden dependencies even if another selected mod needs them, and
//! never turns off the mods that depend on it; and the initial state is
//! built mod by mod, resetting each mod before applying its `selected`, so a
//! dependency enabled by an earlier mod is reset when its own turn comes.
//! One divergence (D-039): a dependency that is not an optional mod is
//! ignored; Prism's `m_index[name]` gives 0 for it and toggles the first
//! optional mod instead.

use std::collections::HashMap;

use super::{PackVersion, ShareCode, VersionMod};

#[derive(Debug, Clone)]
pub struct OptionalMods {
    mods: Vec<VersionMod>,
    index: HashMap<String, usize>,
    selection: HashMap<String, bool>,
    colours: std::collections::BTreeMap<String, String>,
    warnings: std::collections::BTreeMap<String, String>,
}

impl OptionalMods {
    /// The optional mods of `version` (`PackInstallTask::downloadMods`), with
    /// their initial selection.
    pub fn new(version: &PackVersion) -> OptionalMods {
        let mods: Vec<VersionMod> = version.mods.iter().filter(|m| m.optional).cloned().collect();
        let index = mods.iter().enumerate().map(|(i, m)| (m.name.clone(), i)).collect();
        let mut model = OptionalMods { mods, index, selection: HashMap::new(), colours: version.colours.clone(), warnings: version.warnings.clone() };
        for i in 0..model.mods.len() {
            let (name, selected) = (model.mods[i].name.clone(), model.mods[i].selected);
            model.selection.insert(name, false);
            model.set_mod(i, selected);
        }
        model
    }

    pub fn mods(&self) -> &[VersionMod] {
        &self.mods
    }

    pub fn is_empty(&self) -> bool {
        self.mods.is_empty()
    }

    pub fn is_selected(&self, i: usize) -> bool {
        self.mods.get(i).is_some_and(|m| self.selected(&m.name))
    }

    fn selected(&self, name: &str) -> bool {
        self.selection.get(name).copied().unwrap_or(false)
    }

    /// `Qt::ForegroundRole`: `#<colour>` when the pack defines the mod's colour.
    pub fn colour(&self, i: usize) -> Option<String> {
        let m = self.mods.get(i)?;
        self.colours.get(&m.colour).filter(|_| !m.colour.is_empty()).map(|c| format!("#{c}"))
    }

    /// `toggleMod`: the question to ask before turning the mod on, if it has
    /// a warning.
    pub fn warning(&self, i: usize) -> Option<String> {
        let m = self.mods.get(i)?;
        if self.selected(&m.name) || m.warning.is_empty() {
            return None;
        }
        self.warnings.get(&m.warning).map(|w| format!("{w}<br><br>Are you sure that you want to enable this mod?"))
    }

    /// `toggleMod` once the warning (if any) was accepted.
    pub fn toggle(&mut self, i: usize) {
        if let Some(m) = self.mods.get(i) {
            let enable = !self.selected(&m.name);
            self.set_mod(i, enable);
        }
    }

    /// `setMod`
    fn set_mod(&mut self, i: usize, enable: bool) {
        let m = self.mods[i].clone();
        if self.selected(&m.name) == enable {
            return;
        }
        self.selection.insert(m.name.clone(), enable);
        // Only one mod of a group.
        if enable && !m.group.is_empty() {
            for j in 0..self.mods.len() {
                if j != i && self.mods[j].group == m.group {
                    self.set_mod(j, false);
                }
            }
        }
        for dependency in &m.depends {
            let Some(&d) = self.index.get(dependency) else { continue };
            if enable {
                self.set_mod(d, true);
            } else if self.mods[d].effectively_hidden {
                // The dependents list is always empty: see the module comment.
                self.set_mod(d, false);
            }
        }
    }

    /// "Select Recommended"
    pub fn select_recommended(&mut self) {
        for m in &self.mods {
            self.selection.insert(m.name.clone(), m.recommended);
        }
    }

    /// "Clear All"
    pub fn clear_all(&mut self) {
        for m in &self.mods {
            self.selection.insert(m.name.clone(), false);
        }
    }

    /// `shareCodeSuccess`: the code's selection as it is, without the group
    /// and dependency rules; the pack and version are not checked.
    pub fn use_share_code(&mut self, code: &ShareCode) {
        self.clear_all();
        for m in &code.mods {
            self.selection.insert(m.name.clone(), m.selected);
        }
    }

    /// `getResult`: the names of the selected mods.
    pub fn result(&self) -> Vec<String> {
        self.mods.iter().filter(|m| self.selected(&m.name)).map(|m| m.name.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atlauncher::ShareCodeMod;

    fn optional(name: &str) -> VersionMod {
        VersionMod { name: name.into(), optional: true, ..Default::default() }
    }

    fn version(mods: Vec<VersionMod>) -> PackVersion {
        PackVersion { mods, ..Default::default() }
    }

    #[test]
    fn groups_and_dependencies() {
        let mut a = optional("A");
        a.group = "g".into();
        let mut b = optional("B");
        b.group = "g".into();
        let mut c = optional("C");
        c.depends = vec!["Lib".into(), "Shown".into(), "Required".into()];
        let mut lib = optional("Lib");
        (lib.library, lib.effectively_hidden) = (true, true);
        let shown = optional("Shown");
        let required = VersionMod { name: "Required".into(), ..Default::default() };
        let mut model = OptionalMods::new(&version(vec![a, b, c, lib, shown, required]));
        assert_eq!(model.mods().len(), 5);
        assert!(model.result().is_empty());

        // One per group.
        model.toggle(0);
        model.toggle(1);
        assert_eq!(model.result(), ["B"]);
        // Dependencies are turned on; a non-optional one is ignored (D-039),
        // Prism would toggle "A" here.
        model.toggle(2);
        assert_eq!(model.result(), ["B", "C", "Lib", "Shown"]);
        // Turning off: the hidden dependency goes, the shown one stays.
        model.toggle(2);
        assert_eq!(model.result(), ["B", "Shown"]);
    }

    #[test]
    fn dependents_are_not_tracked() {
        // Prism's copy of the dependents list: turning X off takes the hidden
        // library from Y too, and turning the library off keeps X.
        let mut x = optional("X");
        x.depends = vec!["Lib".into()];
        let mut y = optional("Y");
        y.depends = vec!["Lib".into()];
        let mut lib = optional("Lib");
        (lib.hidden, lib.effectively_hidden) = (true, true);
        let mut model = OptionalMods::new(&version(vec![x, y, lib]));
        model.toggle(0);
        model.toggle(1);
        assert_eq!(model.result(), ["X", "Y", "Lib"]);
        model.toggle(0);
        assert_eq!(model.result(), ["Y"]);
        model.toggle(0);
        model.toggle(2);
        assert_eq!(model.result(), ["X", "Y"]);
    }

    #[test]
    fn initial_selection() {
        // The first selected mod of a group loses to a later one; a dependency
        // enabled by an earlier mod is reset when its turn comes.
        let mut a = optional("A");
        (a.selected, a.group) = (true, "g".into());
        let mut b = optional("B");
        (b.selected, b.group) = (true, "g".into());
        let mut c = optional("C");
        (c.selected, c.depends) = (true, vec!["D".into(), "E".into()]);
        let d = optional("D");
        let mut e = optional("E");
        e.selected = true;
        let model = OptionalMods::new(&version(vec![a, b, c, d, e]));
        assert_eq!(model.result(), ["B", "C", "E"]);
    }

    #[test]
    fn buttons_warnings_and_share_codes() {
        let mut a = optional("A");
        (a.recommended, a.warning, a.colour) = (true, "w".into(), "red".into());
        let mut b = optional("B");
        (b.selected, b.warning, b.colour) = (true, "missing".into(), "blue".into());
        let mut v = version(vec![a, b]);
        v.warnings.insert("w".into(), "Heavy".into());
        v.colours.insert("red".into(), "ff0000".into());
        let mut model = OptionalMods::new(&v);
        assert_eq!(model.warning(0).as_deref(), Some("Heavy<br><br>Are you sure that you want to enable this mod?"));
        // Unknown warnings and turning off ask nothing.
        assert_eq!(model.warning(1), None);
        assert_eq!((model.colour(0).as_deref(), model.colour(1)), (Some("#ff0000"), None));
        model.select_recommended();
        assert_eq!(model.result(), ["A"]);
        assert_eq!(model.warning(0), None);
        model.clear_all();
        assert!(model.result().is_empty());
        let code = ShareCode { mods: vec![ShareCodeMod { name: "B".into(), selected: true }, ShareCodeMod { name: "Other".into(), selected: true }], ..Default::default() };
        model.toggle(0);
        model.use_share_code(&code);
        assert_eq!(model.result(), ["B"]);
    }
}
