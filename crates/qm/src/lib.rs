//! Qt translation catalogs, as Prism loads them (`translations/TranslationsModel.cpp`):
//!
//! * [`QmFile`]: the binary `.qm` files that `QTranslator` loads — what
//!   Prism downloads from its translations server (`mmc_<lang>.qm`). Port of
//!   `QTranslatorPrivate::do_load` / `do_translate` / `getMessage` and
//!   `elfHash` (qtbase `src/corelib/kernel/qtranslator.cpp`).
//! * [`PoFile`]: a gettext `.po` file in the launcher's `translations` folder,
//!   read the way Prism's own `translations/POTranslator.cpp` does.
//!
//! Both answer `translate(context, source, disambiguation)` with `None` when
//! the message is not translated, so the caller falls back to the source text
//! (`QCoreApplication::translate` with no translator answering).

mod po;
mod qm;

pub use po::PoFile;
pub use qm::{MAGIC, Message, QmFile, write};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("not a Qt translation file (bad magic number)")]
    BadMagic,
    #[error("the translation file is truncated")]
    Truncated,
    #[error("the translation file has no messages")]
    Empty,
    #[error("line {0} of the .po file is not understood")]
    BadPo(usize),
}

/// A loaded catalog of either kind.
#[derive(Debug, Clone)]
pub enum Catalog {
    Qm(QmFile),
    Po(PoFile),
}

impl Catalog {
    pub fn translate(&self, context: &str, source: &str, disambiguation: &str) -> Option<String> {
        match self {
            Catalog::Qm(qm) => qm.translate(context, source, disambiguation),
            Catalog::Po(po) => po.translate(context, source, disambiguation),
        }
    }

    /// The plural form for `n`; a `.po` has only one form (`POTranslator` ignores `n`).
    pub fn ntranslate(&self, context: &str, source: &str, disambiguation: &str, n: i32) -> Option<String> {
        match self {
            Catalog::Qm(qm) => qm.ntranslate(context, source, disambiguation, n),
            Catalog::Po(po) => po.translate(context, source, disambiguation),
        }
    }
}

/// `QAction`/`QLabel` mnemonics: `&x` underlines `x`, `&&` is a literal `&`
/// (`QKeySequence::mnemonic`, `qt_removeMnemonics`). Slint has no mnemonics,
/// so they are removed from Prism's texts.
pub fn strip_mnemonics(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            match chars.next() {
                Some(next) => out.push(next),
                None => out.push('&'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mnemonics_are_removed() {
        assert_eq!(strip_mnemonics("&File"), "File");
        assert_eq!(strip_mnemonics("F&olders"), "Folders");
        assert_eq!(strip_mnemonics("Drag && drop"), "Drag & drop");
        assert_eq!(strip_mnemonics("trailing &"), "trailing &");
        assert_eq!(strip_mnemonics("no mnemonic"), "no mnemonic");
    }
}
