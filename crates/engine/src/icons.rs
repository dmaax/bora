//! Instance icons over `bora_instance::icons`: the icons folder (`IconsDir`),
//! drawing an icon, the icon picker's "Add Icon" / "Remove Icon"
//! (`ui/dialogs/IconPickerDialog.cpp`), and the copy that
//! `MinecraftInstance::createLaunchTask` saves as `icon.png` in the game folder.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::RgbaImage;
use bora_instance::icons::{IconList, Source, suffix};

/// The icons folder: `IconsDir`, relative to the data folder.
pub fn dir(dir: Option<&Path>) -> Result<PathBuf> {
    let data = crate::open_data(dir)?;
    Ok(data.path.join(data.global.get("IconsDir")?.to_qstring()))
}

/// The built-in icons and the files of the icons folder.
pub fn list(dir: Option<&Path>) -> Result<IconList> {
    Ok(IconList::load(&self::dir(dir)?))
}

/// `IconList::installIcons`: copies the files that are icons; the key of the
/// first one, which the picker then selects (`addNewIcon`).
pub fn install(dir: Option<&Path>, files: &[PathBuf]) -> Result<Option<String>> {
    let list = list(dir)?;
    let mut first = None;
    for file in files {
        let key = list.install(file).with_context(|| format!("adding {}", file.display()))?;
        first = first.or(key);
    }
    Ok(first)
}

/// `IconPickerDialog::removeSelectedIcon`: to the trash (unless `permanent`),
/// else deleted. Built-in icons cannot be removed.
pub fn remove(dir: Option<&Path>, key: &str, permanent: bool) -> Result<bool> {
    let list = list(dir)?;
    let Some(path) = list.removable(key) else { return Ok(false) };
    if permanent || trash::delete(path).is_err() {
        std::fs::remove_file(path).with_context(|| format!("removing {}", path.display()))?;
    }
    Ok(true)
}

/// The icon's image, at most `size` pixels wide and high. Like
/// `QIcon::pixmap`, a picture is scaled down but never up; an SVG is drawn
/// at the size.
pub fn render(source: &Source, size: u32) -> Option<RgbaImage> {
    let (bytes, name) = source.read().ok()?;
    if suffix(&name) == "svg" {
        return render_svg(&bytes, size);
    }
    let image = image::load_from_memory(&bytes).ok()?;
    let image = if image.width() > size || image.height() > size { image.thumbnail(size, size) } else { image };
    Some(image.into_rgba8())
}

fn render_svg(bytes: &[u8], size: u32) -> Option<RgbaImage> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let scale = size as f32 / w.max(h);
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let dx = (size as f32 - w * scale) / 2.0;
    let dy = (size as f32 - h * scale) / 2.0;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale).post_translate(dx, dy), &mut pixmap.as_mut());
    let mut rgba = Vec::with_capacity(pixmap.data().len());
    for p in pixmap.pixels() {
        let c = p.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    RgbaImage::from_raw(size, size, rgba)
}

/// `IconList::saveIcon(iconKey(), gameRoot()/icon.png, "PNG")`: the icon at
/// 128 pixels. Like `QPixmap::save`, nothing happens if it cannot be written
/// (e.g. the game folder does not exist yet).
pub fn save_for_launch(icons: &Path, key: &str, game_root: &Path) {
    let list = IconList::load(icons);
    if let Some(image) = render(&list.get(key).source(), 128) {
        let _ = image.save_with_format(game_root.join("icon.png"), image::ImageFormat::Png);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_icon_draws() {
        for b in bora_instance::icons::BUILTIN {
            let image = render(&Source::Builtin(b.file), 128).unwrap_or_else(|| panic!("{}", b.file));
            assert!(image.width() <= 128 && image.height() <= 128 && image.width() > 0, "{}", b.file);
            assert!(image.pixels().any(|p| p.0[3] > 0), "{} is empty", b.file);
        }
        // a 32 pixel icon is not scaled up
        assert_eq!(render(&Source::Builtin("tnt_legacy.png"), 128).unwrap().dimensions(), (32, 32));
        assert_eq!(render(&Source::Builtin("grass.svg"), 48).unwrap().dimensions(), (48, 48));
    }

    #[test]
    fn custom_icons_install_remove_and_launch_copy() {
        let dir = tempfile::tempdir().unwrap();
        let data = Some(dir.path());
        let src = dir.path().join("big.png");
        RgbaImage::from_pixel(300, 150, image::Rgba([255, 0, 0, 255])).save(&src).unwrap();
        assert_eq!(install(data, std::slice::from_ref(&src)).unwrap().as_deref(), Some("big"));
        let icons = self::dir(data).unwrap();
        assert_eq!(icons, dir.path().join("icons"));
        assert!(icons.join("big.png").is_file());

        let game = dir.path().join("game");
        save_for_launch(&icons, "big", &game); // no folder: nothing
        assert!(!game.join("icon.png").exists());
        std::fs::create_dir(&game).unwrap();
        save_for_launch(&icons, "big", &game);
        assert_eq!(image::open(game.join("icon.png")).unwrap().into_rgba8().dimensions(), (128, 64));
        save_for_launch(&icons, "default", &game);
        assert_eq!(image::open(game.join("icon.png")).unwrap().into_rgba8().dimensions(), (128, 128));

        // The trash itself is not tested here: it would be the real one.
        assert!(!remove(data, "grass", true).unwrap());
        assert!(remove(data, "big", true).unwrap());
        assert!(!icons.join("big.png").exists());
    }
}
