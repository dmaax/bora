//! `VersionFilterData::fmlLibsMapping` — libraries legacy FML (≤ 1.5.2) expects in
//! `<game>/lib`, fetched from `LegacyFMLLibsURLOverride` or
//! `https://files.prismlauncher.org/fmllibs/`.

pub const DEFAULT_BASE_URL: &str = "https://files.prismlauncher.org/fmllibs/";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FmlLib {
    pub filename: &'static str,
    /// Known SHA-1. Prism does not verify it; we do (safer, same files).
    pub sha1: &'static str,
}

const fn l(filename: &'static str, sha1: &'static str) -> FmlLib {
    FmlLib { filename, sha1 }
}

const LIBS13: &[FmlLib] = &[
    l("argo-2.25.jar", "bb672829fde76cb163004752b86b0484bd0a7f4b"),
    l("guava-12.0.1.jar", "b8e78b9af7bf45900e14c6f958486b6ca682195f"),
    l("asm-all-4.0.jar", "98308890597acb64047f7e896638e0d98753ae82"),
];
const LIBS14: &[FmlLib] = &[
    l("argo-2.25.jar", "bb672829fde76cb163004752b86b0484bd0a7f4b"),
    l("guava-12.0.1.jar", "b8e78b9af7bf45900e14c6f958486b6ca682195f"),
    l("asm-all-4.0.jar", "98308890597acb64047f7e896638e0d98753ae82"),
    l("bcprov-jdk15on-147.jar", "b6f5d9926b0afbde9f4dbe3db88c5247be7794bb"),
];
const LIBS15: &[FmlLib] = &[
    l("argo-small-3.2.jar", "58912ea2858d168c50781f956fa5b59f0f7c6b51"),
    l("guava-14.0-rc3.jar", "931ae21fa8014c3ce686aaa621eae565fefb1a6a"),
    l("asm-all-4.1.jar", "054986e962b88d8660ae4566475658469595ef58"),
    l("bcprov-jdk15on-148.jar", "960dea7c9181ba0b17e8bab0c06a43f0a5f04e65"),
    l("deobfuscation_data_1.5.zip", "5f7c142d53776f16304c0bbe10542014abad6af8"),
    l("scala-library.jar", "458d046151ad179c85429ed7420ffb1eaf6ddf85"),
];
const LIBS151: &[FmlLib] = &[
    l("argo-small-3.2.jar", "58912ea2858d168c50781f956fa5b59f0f7c6b51"),
    l("guava-14.0-rc3.jar", "931ae21fa8014c3ce686aaa621eae565fefb1a6a"),
    l("asm-all-4.1.jar", "054986e962b88d8660ae4566475658469595ef58"),
    l("bcprov-jdk15on-148.jar", "960dea7c9181ba0b17e8bab0c06a43f0a5f04e65"),
    l("deobfuscation_data_1.5.1.zip", "22e221a0d89516c1f721d6cab056a7e37471d0a6"),
    l("scala-library.jar", "458d046151ad179c85429ed7420ffb1eaf6ddf85"),
];
const LIBS152: &[FmlLib] = &[
    l("argo-small-3.2.jar", "58912ea2858d168c50781f956fa5b59f0f7c6b51"),
    l("guava-14.0-rc3.jar", "931ae21fa8014c3ce686aaa621eae565fefb1a6a"),
    l("asm-all-4.1.jar", "054986e962b88d8660ae4566475658469595ef58"),
    l("bcprov-jdk15on-148.jar", "960dea7c9181ba0b17e8bab0c06a43f0a5f04e65"),
    l("deobfuscation_data_1.5.2.zip", "446e55cd986582c70fcf12cb27bc00114c5adfd9"),
    l("scala-library.jar", "458d046151ad179c85429ed7420ffb1eaf6ddf85"),
];

pub fn for_minecraft(version: &str) -> Option<&'static [FmlLib]> {
    Some(match version {
        "1.3.2" => LIBS13,
        "1.4" | "1.4.1" | "1.4.2" | "1.4.3" | "1.4.4" | "1.4.5" | "1.4.6" | "1.4.7" => LIBS14,
        "1.5" => LIBS15,
        "1.5.1" => LIBS151,
        "1.5.2" => LIBS152,
        _ => return None,
    })
}
