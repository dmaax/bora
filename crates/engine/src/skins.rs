//! The local skins folder (`SkinsDir`) of the skin manager: port of
//! `minecraft/skins/SkinList.cpp` and `SkinModel.cpp` (its `index.json`, the
//! account's current skin kept as a file, installing and deleting skins, the
//! 2D preview) and the cape images of `SkinManageDialog::setupCapes`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use bora_auth::Account;
use image::{Rgba, RgbaImage, imageops};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Model {
    #[default]
    Classic,
    Slim,
}

impl Model {
    /// `SkinModel::getModelString`, also the upload's `variant`.
    pub fn as_str(self) -> &'static str {
        match self {
            Model::Classic => "CLASSIC",
            Model::Slim => "SLIM",
        }
    }

    /// `skin.variant.toUpper() == "SLIM"`.
    pub fn from_variant(variant: &str) -> Model {
        if variant.eq_ignore_ascii_case("SLIM") { Model::Slim } else { Model::Classic }
    }
}

/// `SkinModel`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skin {
    pub path: PathBuf,
    pub cape_id: String,
    pub url: String,
    pub model: Model,
}

impl Skin {
    /// `SkinModel::name`: the file name without its extension.
    pub fn name(&self) -> String {
        let file = self.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        // QFileInfo::completeBaseName: everything before the last dot.
        file.rsplit_once('.').map_or(file.clone(), |(base, _)| base.to_owned())
    }

    fn to_json(&self) -> Value {
        json!({ "name": self.name(), "capeId": self.cape_id, "url": self.url, "model": self.model.as_str() })
    }
}

/// `SkinModel::isValid`: a 64x64 or 64x32 image.
pub fn is_valid_skin(path: &Path) -> bool {
    image::image_dimensions(path).is_ok_and(|(w, h)| w == 64 && (h == 32 || h == 64))
}

fn set_alpha(img: &mut RgbaImage, (x, y, w, h): (u32, u32, u32, u32), alpha: u8) {
    // setAlpha iterates `region.top() .. region.bottom()` (QRect's bottom is
    // top + height - 1): the last row and column are left alone.
    for yy in y..y + h - 1 {
        for xx in x..x + w - 1 {
            img.get_pixel_mut(xx, yy).0[3] = alpha;
        }
    }
}

/// `improveSkin`: legacy 64x32 skins get the 64x64 layout, the parts that must
/// be opaque are.
pub fn improve_skin(mut skin: RgbaImage) -> RgbaImage {
    let (w, h) = skin.dimensions();
    if w != 64 || (h != 32 && h != 64) {
        return skin;
    }
    if h == 32 {
        let mut new = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
        imageops::overlay(&mut new, &skin, 0, 0);
        const FACES: [(u32, u32, i64, i64, u32, u32); 12] = [
            (4, 16, 16, 32, 4, 4),
            (8, 16, 16, 32, 4, 4),
            (0, 20, 24, 32, 4, 12),
            (4, 20, 16, 32, 4, 12),
            (8, 20, 8, 32, 4, 12),
            (12, 20, 16, 32, 4, 12),
            (44, 16, -8, 32, 4, 4),
            (48, 16, -8, 32, 4, 4),
            (40, 20, 0, 32, 4, 12),
            (44, 20, -8, 32, 4, 12),
            (48, 20, -16, 32, 4, 12),
            (52, 20, -8, 32, 4, 12),
        ];
        for (x, y, ox, oy, sw, sh) in FACES {
            let region = imageops::flip_horizontal(&imageops::crop_imm(&new, x, y, sw, sh).to_image());
            imageops::overlay(&mut new, &region, x as i64 + ox, y as i64 + oy);
        }
        // doNotchTransparencyHack: a fully opaque hat layer is no hat.
        if (0..32).all(|y| (32..64).all(|x| new.get_pixel(x, y).0[3] >= 128)) {
            set_alpha(&mut new, (32, 0, 32, 32), 0);
        }
        skin = new;
    }
    for part in [(0, 0, 32, 16), (0, 16, 64, 16), (16, 48, 32, 16)] {
        set_alpha(&mut skin, part, 255);
    }
    skin
}

/// `generatePreviews`: front and back, 36x36.
pub fn preview(texture: &RgbaImage, slim: bool) -> RgbaImage {
    let mut out = RgbaImage::from_pixel(36, 36, Rgba([0, 0, 0, 0]));
    let mut draw = |dx: i64, dy: i64, (x, y, w, h): (u32, u32, u32, u32)| {
        if x + w <= texture.width() && y + h <= texture.height() {
            imageops::overlay(&mut out, &imageops::crop_imm(texture, x, y, w, h).to_image(), dx, dy);
        }
    };
    let (arm, arm_x) = if slim { (3, 1) } else { (4, 0) };
    // front: head, torso, legs, arms (each with its overlay layer)
    for (dx, dy, a, b) in [
        (4, 2, (8, 8, 8, 8), (40, 8, 8, 8)),
        (4, 10, (20, 20, 8, 12), (20, 36, 8, 12)),
        (4, 22, (4, 20, 4, 12), (4, 36, 4, 12)),
        (8, 22, (20, 52, 4, 12), (4, 52, 4, 12)),
        (arm_x, 10, (44, 20, arm, 12), (44, 36, arm, 12)),
        (12, 10, (36, 52, arm, 12), (52, 52, arm, 12)),
        // back
        (24, 2, (24, 8, 8, 8), (56, 8, 8, 8)),
        (24, 10, (32, 20, 8, 12), (32, 36, 8, 12)),
        (24, 22, (12, 20, 4, 12), (12, 36, 4, 12)),
        (28, 22, (28, 52, 4, 12), (12, 52, 4, 12)),
        (arm_x + 20, 10, (48 + arm, 20, arm, 12), (48 + arm, 36, arm, 12)),
        (32, 10, (40 + arm, 52, arm, 12), (56 + arm, 52, arm, 12)),
    ] {
        draw(dx, dy, a);
        draw(dx, dy, b);
    }
    out
}

/// The preview of a skin file; `None` when it is no skin.
pub fn preview_file(path: &Path, model: Model) -> Option<RgbaImage> {
    let texture = image::open(path).ok()?.to_rgba8();
    Some(preview(&improve_skin(texture), model == Model::Slim))
}

/// `previewCape` without the elytra: the cape's back, 10x16.
pub fn cape_preview(path: &Path) -> Option<RgbaImage> {
    let img = image::open(path).ok()?.to_rgba8();
    (img.width() >= 11 && img.height() >= 17).then(|| imageops::crop_imm(&img, 1, 1, 10, 16).to_image())
}

/// `SkinList`
#[derive(Debug, Clone)]
pub struct SkinList {
    pub dir: PathBuf,
    pub skins: Vec<Skin>,
}

/// The skins folder of the launcher (`SkinsDir`).
pub fn skins_dir(dir: Option<&Path>) -> Result<PathBuf> {
    let data = crate::open_data(dir)?;
    Ok(data.path.join(data.global.get("SkinsDir")?.to_qstring()))
}

impl SkinList {
    /// `SkinList::update` for `account`: the skins of `index.json`, the
    /// account's skin saved as `<profile name>.png` when it has none there yet,
    /// then every other valid `.png`; written back when that added any.
    pub fn load(dir: &Path, account: &Account) -> Result<SkinList> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut skins = Vec::new();
        if let Ok(bytes) = std::fs::read(dir.join("index.json")) {
            let root: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            for s in root.get("skins").and_then(Value::as_array).into_iter().flatten() {
                let text = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
                let skin = Skin { path: dir.join(format!("{}.png", text("name"))), cape_id: text("capeId"), url: text("url"), model: if text("model") == "SLIM" { Model::Slim } else { Model::Classic } };
                if is_valid_skin(&skin.path) {
                    skins.push(skin);
                }
            }
        }
        let mut needs_save = false;
        let current = &account.profile.skin;
        if !current.url.is_empty() && !current.data.is_empty() {
            let model = Model::from_variant(&current.variant);
            let cape = account.profile.current_cape.clone();
            if let Some(s) = skins.iter_mut().find(|s| s.url == current.url) {
                s.cape_id = cape;
                s.model = model;
            } else {
                let mut name = format!("{}.png", account.profile.name);
                if dir.join(&name).exists() {
                    name = format!("{}.png", current.url.rsplit('/').next().unwrap_or("skin"));
                }
                let path = dir.join(name);
                // QPixmap::loadFromData + save: only a PNG that decodes.
                if image::load_from_memory_with_format(&current.data, image::ImageFormat::Png).is_ok() && std::fs::write(&path, &current.data).is_ok() {
                    skins.push(Skin { path, cape_id: cape, url: current.url.clone(), model });
                    needs_save = true;
                }
            }
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "png")).collect();
        files.sort();
        for path in files {
            let skin = Skin { path, cape_id: String::new(), url: String::new(), model: Model::Classic };
            if is_valid_skin(&skin.path) && !skins.iter().any(|s| s.name() == skin.name()) {
                skins.push(skin);
                needs_save = true;
            }
        }
        // localeAwareCompare of the paths; case-insensitive here.
        skins.sort_by_key(|s| s.path.to_string_lossy().to_lowercase());
        let list = SkinList { dir: dir.to_owned(), skins };
        if needs_save {
            list.save()?;
        }
        Ok(list)
    }

    /// `SkinList::save`: `index.json` as `Json::write` writes it.
    pub fn save(&self) -> Result<()> {
        let doc = json!({ "skins": self.skins.iter().map(Skin::to_json).collect::<Vec<_>>() });
        std::fs::write(self.dir.join("index.json"), bora_qtjson::to_indented(&doc))?;
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&Skin> {
        self.skins.iter().find(|s| s.name() == name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Skin> {
        self.skins.iter_mut().find(|s| s.name() == name)
    }

    /// `getSelectedAccountSkin`: the skin the account wears.
    pub fn account_skin(&self, account: &Account) -> Option<usize> {
        self.skins.iter().position(|s| !s.url.is_empty() && s.url == account.profile.skin.url)
    }

    /// `SkinList::installSkin`: copies a skin file in, under a free name.
    pub fn install(&self, file: &Path) -> Result<PathBuf> {
        if file.as_os_str().is_empty() {
            return Err(anyhow!("Path is empty."));
        }
        let meta = std::fs::metadata(file).map_err(|_| anyhow!("File doesn't exist."))?;
        if !meta.is_file() {
            return Err(anyhow!("Not a file."));
        }
        if file.extension().is_none_or(|e| e != "png") || !is_valid_skin(file) {
            return Err(anyhow!("Skin images must be 64x64 or 64x32 pixel PNG files."));
        }
        let target = unique_file(&self.dir, &file.file_name().unwrap_or_default().to_string_lossy()).ok_or_else(|| anyhow!("Unable to copy file"))?;
        std::fs::copy(file, &target).map_err(|_| anyhow!("Unable to copy file"))?;
        Ok(target)
    }

    /// `SkinManageDialog::on_action_Delete_Skin_triggered` + `deleteSkin`: to the
    /// trash, else removed. The skin in use cannot be deleted.
    pub fn delete(&mut self, name: &str, account: &Account) -> Result<()> {
        let index = self.skins.iter().position(|s| s.name() == name).ok_or_else(|| anyhow!("no skin named {name}"))?;
        if self.account_skin(account) == Some(index) {
            return Err(anyhow!("Can not delete skin that is in use."));
        }
        let path = self.skins[index].path.clone();
        if trash::delete(&path).is_err() {
            std::fs::remove_file(&path)?;
        }
        self.skins.remove(index);
        self.save()
    }
}

/// `getUniqueFile`: `name.png`, else `name1.png` … `name256.png`.
fn unique_file(root: &Path, file: &str) -> Option<PathBuf> {
    let first = root.join(file);
    if !first.exists() {
        return Some(first);
    }
    let (base, ext) = file.rsplit_once('.').unwrap_or((file, ""));
    (1..=256).map(|n| root.join(format!("{base}{n}.{ext}"))).find(|p| !p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(path: &Path, w: u32, h: u32) {
        RgbaImage::from_pixel(w, h, Rgba([10, 20, 30, 255])).save(path).unwrap();
    }

    #[test]
    fn list_install_delete() {
        let dir = tempfile::tempdir().unwrap();
        let skins = dir.path().join("skins");
        let mut account = Account::default();
        account.profile.name = "MockPlayer".into();
        account.profile.skin.url = "https://textures.minecraft.net/texture/abc".into();
        account.profile.skin.variant = "SLIM".into();
        let mut data = Vec::new();
        RgbaImage::from_pixel(64, 64, Rgba([1, 2, 3, 255])).write_to(&mut std::io::Cursor::new(&mut data), image::ImageFormat::Png).unwrap();
        account.profile.skin.data = data;

        let list = SkinList::load(&skins, &account).unwrap();
        assert_eq!(list.skins.len(), 1);
        assert_eq!((list.skins[0].name(), list.skins[0].model, list.account_skin(&account)), ("MockPlayer".into(), Model::Slim, Some(0)));
        let index: Value = serde_json::from_slice(&std::fs::read(skins.join("index.json")).unwrap()).unwrap();
        assert_eq!(index, json!({"skins": [{"capeId": "", "model": "SLIM", "name": "MockPlayer", "url": "https://textures.minecraft.net/texture/abc"}]}));

        // installSkin: only 64x64 / 64x32 PNG files, under a free name.
        png(&dir.path().join("big.png"), 128, 128);
        png(&dir.path().join("MockPlayer.png"), 64, 32);
        assert_eq!(list.install(&dir.path().join("big.png")).unwrap_err().to_string(), "Skin images must be 64x64 or 64x32 pixel PNG files.");
        assert_eq!(list.install(&dir.path().join("missing.png")).unwrap_err().to_string(), "File doesn't exist.");
        let copied = list.install(&dir.path().join("MockPlayer.png")).unwrap();
        assert_eq!(copied, skins.join("MockPlayer1.png"));

        let mut list = SkinList::load(&skins, &account).unwrap();
        let names: Vec<String> = list.skins.iter().map(Skin::name).collect();
        assert_eq!(names, ["MockPlayer", "MockPlayer1"]);
        assert_eq!(list.delete("MockPlayer", &account).unwrap_err().to_string(), "Can not delete skin that is in use.");
        list.delete("MockPlayer1", &account).unwrap();
        assert!(!copied.exists());
        assert_eq!(SkinList::load(&skins, &account).unwrap().skins.len(), 1);
    }

    #[test]
    fn legacy_skins_get_the_new_layout() {
        let mut legacy = RgbaImage::from_pixel(64, 32, Rgba([0, 0, 0, 0]));
        // right leg front (4,20 4x12) is copied mirrored to the left leg (20,52).
        legacy.put_pixel(4, 20, Rgba([255, 0, 0, 255]));
        let skin = improve_skin(legacy);
        assert_eq!(skin.dimensions(), (64, 64));
        assert_eq!(skin.get_pixel(23, 52).0, [255, 0, 0, 255]);
        // the opaque parts are opaque, except setAlpha's last row and column
        assert_eq!(skin.get_pixel(0, 0).0[3], 255);
        assert_eq!(skin.get_pixel(31, 0).0[3], 0);
        let p = preview(&skin, false);
        assert_eq!(p.dimensions(), (36, 36));
    }
}
