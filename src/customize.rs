use std::{fs, io::Read, path::Path, time::UNIX_EPOCH};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::search::save_preference;

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Light,
    #[default]
    Dark,
    System,
}

impl Mode {
    pub const CHOICES: [(Self, &'static str); 3] = [
        (Self::Light, "Light"),
        (Self::Dark, "Dark"),
        (Self::System, "System"),
    ];

    pub fn is_light(self, system_is_light: bool) -> bool {
        match self {
            Self::Light => true,
            Self::Dark => false,
            Self::System => system_is_light,
        }
    }
}

pub const COLORS: [(&str, u32); 8] = [
    ("Lavender", 0xbac3ff),
    ("Blue", 0x8dbbfa),
    ("Mint", 0x80d4bc),
    ("Leaf", 0xa8d092),
    ("Honey", 0xe7be6d),
    ("Peach", 0xeea17e),
    ("Rose", 0xe89bae),
    ("Orchid", 0xd4a5e8),
];

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct NewTab {
    pub mode: Mode,
    pub color: usize,
    pub most_visited: bool,
}

impl NewTab {
    pub fn accent(&self) -> u32 {
        COLORS.get(self.color).unwrap_or(&COLORS[0]).1
    }
}

pub const MAX_WALLPAPER_BYTES: u64 = 20 * 1024 * 1024;

pub fn read_wallpaper(path: &Path) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    fs::File::open(path)?
        .take(MAX_WALLPAPER_BYTES + 1)
        .read_to_end(&mut buffer)?;
    ensure!(
        buffer.len() <= MAX_WALLPAPER_BYTES as usize,
        "Choose an image under 20 MB."
    );
    Ok(buffer)
}

pub fn save_wallpaper(destination: &Path, bytes: &[u8]) -> Result<()> {
    save_preference(destination, bytes)?;
    Ok(())
}

pub fn remove_wallpaper(path: &Path) -> Result<()> {
    let result = match fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    };
    result?;
    let _ = fs::remove_file(path.with_extension("color"));
    Ok(())
}

pub const WALLPAPER_SAMPLE: i32 = 24;

pub fn dominant_color(pixels: impl IntoIterator<Item = [u8; 4]>) -> Option<u32> {
    let mut bins = [[0_u32; 4]; 512];
    for [r, g, b, alpha] in pixels {
        if alpha < 128 {
            continue;
        }
        let spread = r.max(g).max(b) - r.min(g).min(b);
        let weight = u32::from(alpha) * (1 + u32::from(spread) / 24);
        let index = (usize::from(r >> 5) << 6) | (usize::from(g >> 5) << 3) | usize::from(b >> 5);
        let bin = &mut bins[index];
        bin[0] += weight;
        bin[1] += weight * u32::from(r);
        bin[2] += weight * u32::from(g);
        bin[3] += weight * u32::from(b);
    }
    let [weight, r, g, b] = bins.into_iter().max_by_key(|bin| bin[0])?;
    (weight != 0).then(|| (r / weight) << 16 | (g / weight) << 8 | (b / weight))
}

pub fn tint(base: u32, color: Option<u32>, strength: u32) -> u32 {
    let Some(color) = color else { return base };
    [16, 8, 0]
        .into_iter()
        .map(|shift| {
            let from = (base >> shift) & 255;
            let to = (color >> shift) & 255;
            ((from * (100 - strength) + to * strength + 50) / 100) << shift
        })
        .sum()
}

fn wallpaper_stamp(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(format!("{}:{modified}:", metadata.len()))
}

pub fn wallpaper_color(path: &Path, sample: impl FnOnce() -> Option<u32>) -> Option<u32> {
    let stamp = wallpaper_stamp(path)?;
    let cache = path.with_extension("color");
    if let Ok(contents) = fs::read_to_string(&cache)
        && let Some(value) = contents.strip_prefix(&stamp)
        && let Ok(value) = u32::from_str_radix(value, 16)
        && value <= 0xffffff
    {
        return Some(value);
    }
    let color = sample()?;
    let _ = save_preference(&cache, format!("{stamp}{color:06x}").as_bytes());
    Some(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_color_is_cached_and_refreshed_on_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("wallpaper");
        fs::write(&path, "first").unwrap();
        let color = dominant_color([[220, 37, 72, 255], [3, 5, 245, 0]]);
        assert_eq!(color, Some(0xdc2548));
        assert_eq!(wallpaper_color(&path, || color), color);
        assert_eq!(
            wallpaper_color(&path, || panic!("cache must be reused")),
            color
        );
        fs::write(&path, "second").unwrap();
        assert_eq!(wallpaper_color(&path, || Some(0x2244ff)), Some(0x2244ff));
        remove_wallpaper(&path).unwrap();
        assert_eq!(wallpaper_color(&path, || color), None);
    }
}
