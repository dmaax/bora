//! Which assets of a release fit this installation.
//!
//! Port of `PrismUpdaterApp::validReleaseArtifacts`
//! (`updater/prismupdater/PrismUpdater.cpp`). Signature files (D-047a) are
//! never candidates themselves.

use crate::release::Asset;
use crate::signature::SIGNATURE_SUFFIX;

/// What the updater knows about the running installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    /// `BuildConfig.BUILD_ARTIFACT`, e.g. `Linux` or `Windows-MSVC`
    /// (Prism's carry a `-Qt6` suffix; Bora has none).
    pub artifact: String,
    /// `QSysInfo::buildCpuArchitecture()` contains `arm64`.
    pub arm64: bool,
    pub portable: bool,
    pub appimage: bool,
}

impl Platform {
    /// The artifact this binary was built as: `BORA_BUILD_ARTIFACT` at build
    /// time, or the target OS (`Linux`, `Windows`, `macOS`).
    pub fn build_artifact() -> String {
        if let Some(a) = option_env!("BORA_BUILD_ARTIFACT").filter(|a| !a.is_empty()) {
            return a.to_owned();
        }
        match std::env::consts::OS {
            "linux" => "Linux",
            "windows" => "Windows",
            "macos" => "macOS",
            other => other,
        }
        .to_owned()
    }

    /// This build, portable or not, AppImage or not.
    pub fn current(portable: bool, appimage: bool) -> Self {
        Platform { artifact: Self::build_artifact(), arm64: cfg!(target_arch = "aarch64"), portable, appimage }
    }
}

/// `StringUtils::splitFirst(s, sep)`.
fn split_first<'a>(s: &'a str, sep: &str) -> (&'a str, &'a str) {
    s.split_once(sep).unwrap_or((s, ""))
}

/// The first `-qt<digits>` in `name`, as `QRegularExpression("-qt(\\d+)")`.
fn qt_version(name: &str) -> Option<u64> {
    let mut rest = name;
    while let Some(i) = rest.find("-qt") {
        let after = &rest[i + 3..];
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            return digits.parse().ok();
        }
        rest = after;
    }
    None
}

/// `validReleaseArtifacts`: the assets for this platform, architecture,
/// portable-ness and AppImage-ness.
pub fn valid_assets<'a>(assets: &'a [Asset], platform: &Platform) -> Vec<&'a Asset> {
    let artifact = platform.artifact.to_lowercase();
    let (os, platform_qt) = split_first(&artifact, "-qt");
    let mut valid = Vec::new();
    for asset in assets {
        let name = asset.name.to_lowercase();
        if asset.name.ends_with(".zsync") || name.ends_with(SIGNATURE_SUFFIX) {
            continue;
        }
        let is_appimage = name.ends_with("appimage");
        if is_appimage != platform.appimage {
            continue;
        }
        let asset_arm = name.contains("arm64");
        let archive = name.ends_with(".zip") || name.ends_with(".tar.gz");
        let mut for_platform = !os.is_empty() && name.contains(os);
        let for_portable = name.contains("portable");
        if for_platform && name.contains("legacy") && !os.contains("legacy") {
            for_platform = false;
        }
        if for_platform && asset_arm != platform.arm64 {
            for_platform = false;
        }
        if for_platform && os.contains("windows") && !platform.portable && archive {
            // not an installer
            for_platform = false;
        }
        if for_platform && let Some(qt) = qt_version(&name) {
            let ours = platform_qt.parse::<u64>().unwrap_or(0);
            if platform_qt.is_empty() || ours != qt {
                for_platform = false;
            }
        }
        if platform.portable == for_portable && for_platform {
            valid.push(asset);
        }
    }
    valid
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> Asset {
        Asset {
            id: 1,
            name: name.into(),
            label: String::new(),
            content_type: String::new(),
            size: 1,
            created_at: String::new(),
            updated_at: String::new(),
            browser_download_url: format!("https://example.org/{name}"),
        }
    }

    /// The asset names of Prism's 12.0.0 release.
    fn prism_assets() -> Vec<Asset> {
        [
            "PrismLauncher-Linux-x86_64.AppImage",
            "PrismLauncher-Linux-x86_64.AppImage.zsync",
            "PrismLauncher-Linux-aarch64.AppImage",
            "PrismLauncher-Linux-Qt6-Portable-12.0.0.tar.gz",
            "PrismLauncher-Linux-Qt6-arm64-Portable-12.0.0.tar.gz",
            "PrismLauncher-Windows-MSVC-Setup-12.0.0.exe",
            "PrismLauncher-Windows-MSVC-Portable-12.0.0.zip",
            "PrismLauncher-Windows-MSVC-arm64-Setup-12.0.0.exe",
            "PrismLauncher-Windows-MinGW-w64-Portable-12.0.0.zip",
            "PrismLauncher-macOS-12.0.0.zip",
            "PrismLauncher-12.0.0.tar.gz",
        ]
        .iter()
        .map(|n| asset(n))
        .collect()
    }

    fn names(assets: &[Asset], p: &Platform) -> Vec<String> {
        valid_assets(assets, p).iter().map(|a| a.name.clone()).collect()
    }

    fn platform(artifact: &str, portable: bool, appimage: bool) -> Platform {
        Platform { artifact: artifact.into(), arm64: false, portable, appimage }
    }

    #[test]
    fn prisms_selection_rules() {
        let all = prism_assets();
        assert_eq!(names(&all, &platform("Linux-Qt6", true, false)), ["PrismLauncher-Linux-Qt6-Portable-12.0.0.tar.gz"]);
        // the AppImage: only AppImages, never the zsync file; aarch64 is not "arm64"
        assert_eq!(names(&all, &platform("Linux-Qt6", false, true)), ["PrismLauncher-Linux-x86_64.AppImage", "PrismLauncher-Linux-aarch64.AppImage"]);
        // an installed Windows build takes the installer, not an archive
        assert_eq!(names(&all, &platform("Windows-MSVC-Qt6", false, false)), ["PrismLauncher-Windows-MSVC-Setup-12.0.0.exe"]);
        assert_eq!(names(&all, &platform("Windows-MSVC-Qt6", true, false)), ["PrismLauncher-Windows-MSVC-Portable-12.0.0.zip"]);
        let arm = Platform { arm64: true, ..platform("Windows-MSVC-Qt6", false, false) };
        assert_eq!(names(&all, &arm), ["PrismLauncher-Windows-MSVC-arm64-Setup-12.0.0.exe"]);
        // no platform: nothing
        assert!(names(&all, &platform("", true, false)).is_empty());
    }

    #[test]
    fn qt_versions_and_bora_names() {
        let all = prism_assets();
        // Bora has no Qt: assets made for a Qt version are not for us
        assert!(names(&all, &platform("Linux", true, false)).is_empty());
        assert_eq!(qt_version("x-qt6-portable"), Some(6));
        assert_eq!(qt_version("x-qtfoo-qt5"), Some(5));
        assert_eq!(qt_version("x-quilt"), None);
        let bora = [
            asset("Bora-Linux-x86_64-portable-1.0.0.tar.gz"),
            asset("Bora-Linux-x86_64-portable-1.0.0.tar.gz.minisig"),
            asset("Bora-Linux-legacy-portable-1.0.0.tar.gz"),
            asset("Bora-Linux-x86_64-1.0.0.AppImage"),
            asset("Bora-Linux-x86_64-1.0.0.AppImage.minisig"),
        ];
        assert_eq!(names(&bora, &platform("Linux", true, false)), ["Bora-Linux-x86_64-portable-1.0.0.tar.gz"]);
        assert_eq!(names(&bora, &platform("Linux", false, true)), ["Bora-Linux-x86_64-1.0.0.AppImage"]);
        // the installed (non-portable) Linux build has no asset of its own
        assert!(names(&bora, &platform("Linux", false, false)).is_empty());
    }

    /// The assets `packaging/release.sh` makes (D-048b): each installation
    /// finds exactly its own.
    #[test]
    fn release_script_assets() {
        let release: Vec<Asset> = [
            "Bora-Linux-x86_64-0.2.0.AppImage",
            "Bora-Linux-x86_64-portable-0.2.0.tar.gz",
            "Bora-Windows-x86_64-Setup-0.2.0.exe",
            "Bora-Windows-x86_64-portable-0.2.0.zip",
            "Bora-0.2.0.tar.gz",
        ]
        .iter()
        .flat_map(|n| [asset(n), asset(&format!("{n}.minisig"))])
        .collect();
        assert_eq!(names(&release, &platform("Linux", false, true)), ["Bora-Linux-x86_64-0.2.0.AppImage"]);
        assert_eq!(names(&release, &platform("Linux", true, false)), ["Bora-Linux-x86_64-portable-0.2.0.tar.gz"]);
        assert_eq!(names(&release, &platform("Windows", false, false)), ["Bora-Windows-x86_64-Setup-0.2.0.exe"]);
        assert_eq!(names(&release, &platform("Windows", true, false)), ["Bora-Windows-x86_64-portable-0.2.0.zip"]);
        // no arm64 builds yet, and nothing for macOS (the updater refuses it anyway)
        assert!(names(&release, &Platform { arm64: true, ..platform("Linux", true, false) }).is_empty());
        assert!(names(&release, &platform("macOS", false, false)).is_empty());
    }
}
