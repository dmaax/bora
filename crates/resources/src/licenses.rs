//! `ModLicense` (`minecraft/mod/ModDetails.h`): a license entry Prism shows
//! next to a mod — either a plain SPDX string or the full object form.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModLicense {
    pub name: String,
    pub id: String,
    pub url: String,
    pub description: String,
}

impl ModLicense {
    /// A plain string license (`ModLicense(QString)`): the name only.
    pub fn new(name: impl Into<String>) -> Self {
        ModLicense { name: name.into(), ..Default::default() }
    }

    /// The object form: `name`, `id`, `url`, `description`.
    pub fn full(name: impl Into<String>, id: impl Into<String>, url: impl Into<String>, description: impl Into<String>) -> Self {
        ModLicense { name: name.into(), id: id.into(), url: url.into(), description: description.into() }
    }
}