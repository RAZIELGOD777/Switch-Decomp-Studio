//! A game's own name, publisher, version and icon, from the control section of its dump (control.nacp and
//! icon_<language>.dat). Read once with the user's keys, then kept in ~/.cache/switch-decomp-studio/meta.

use crate::nx_container::Keys;
use crate::romfs::Image;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// the NACP's 16 title slots, in order
const LANGS: [&str; 16] = [
    "AmericanEnglish", "BritishEnglish", "Japanese", "French", "German", "LatinAmericanSpanish", "Spanish", "Italian",
    "Dutch", "CanadianFrench", "Portuguese", "Russian", "Korean", "TraditionalChinese", "SimplifiedChinese",
    "BrazilianPortuguese",
];

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct GameMeta {
    pub title: String,
    pub publisher: String,
    pub version: String,
    /// the icon (JPEG, usually 256×256), in the cache folder
    #[serde(skip)]
    pub icon: Option<PathBuf>,
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

/// title, publisher and version from control.nacp, with the language whose title slot is used first
pub fn parse_nacp(n: &[u8]) -> Option<(GameMeta, usize)> {
    if n.len() < 0x3070 {
        return None;
    }
    let lang = (0..16).find(|&i| n[i * 0x300] != 0)?;
    let e = &n[lang * 0x300..(lang + 1) * 0x300];
    Some((
        GameMeta { title: cstr(&e[..0x200]), publisher: cstr(&e[0x200..]), version: cstr(&n[0x3060..0x3070]), icon: None },
        lang,
    ))
}

fn cache_dir(dump: &Path) -> Option<PathBuf> {
    let m = dump.metadata().ok()?;
    let mut h = Sha256::new();
    h.update(dump.to_string_lossy().as_bytes());
    h.update(m.len().to_le_bytes());
    let id = hex::encode(&h.finalize()[..10]);
    Some(dirs_next::cache_dir()?.join("switch-decomp-studio/meta").join(id))
}

/// the cached metadata of a dump, if it was read before
pub fn cached(dump: &Path) -> Option<GameMeta> {
    let d = cache_dir(dump)?;
    let mut m: GameMeta = serde_json::from_str(&fs::read_to_string(d.join("meta.json")).ok()?).ok()?;
    let icon = d.join("icon.jpg");
    m.icon = icon.is_file().then_some(icon);
    Some(m)
}

/// read a dump's control data and cache it
pub fn read(dump: &Path, keys: &Keys) -> Result<GameMeta, String> {
    let img = Image::open_control(dump, keys).map_err(|e| e.to_string())?;
    let nacp = img.read("control.nacp").ok_or("the control data has no control.nacp")?;
    let (mut m, lang) = parse_nacp(&nacp).ok_or("control.nacp has no title")?;
    let icon = img.read(&format!("icon_{}.dat", LANGS[lang])).or_else(|| {
        let any = img.names().find(|p| p.to_string_lossy().starts_with("icon_"))?.to_string_lossy().into_owned();
        img.read(&any)
    });
    let d = cache_dir(dump).ok_or("no cache folder")?;
    fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    if let Some(jpg) = icon.filter(|b| b.starts_with(&[0xFF, 0xD8])) {
        fs::write(d.join("icon.jpg"), jpg).map_err(|e| e.to_string())?;
        m.icon = Some(d.join("icon.jpg"));
    }
    fs::write(d.join("meta.json"), serde_json::to_string(&m).unwrap_or_default()).map_err(|e| e.to_string())?;
    Ok(m)
}

/// what is known so far, filled in the background
pub type Shared = Arc<Mutex<HashMap<PathBuf, GameMeta>>>;

/// fill `into` for these dumps: cached ones at once, the rest on a worker thread (one dump at a time)
pub fn load_all(dumps: Vec<PathBuf>, keys_path: String, into: Shared, ctx: egui::Context) {
    let mut todo = Vec::new();
    {
        let mut map = into.lock().unwrap();
        for d in dumps {
            if map.contains_key(&d) {
                continue;
            }
            match cached(&d) {
                Some(m) => {
                    map.insert(d, m);
                }
                None => todo.push(d),
            }
        }
    }
    if todo.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let Some(keys) = crate::nx_container::find_keys(&keys_path).and_then(|k| Keys::load(&k).ok()) else { return };
        for d in todo {
            // a dump that can't be read gets an empty entry, so it isn't tried again this session
            let m = read(&d, &keys).unwrap_or_default();
            into.lock().unwrap().insert(d, m);
            ctx.request_repaint();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nacp_uses_the_first_language_with_a_title() {
        let mut n = vec![0u8; 0x4000];
        n[2 * 0x300..2 * 0x300 + 4].copy_from_slice(b"Game");
        n[2 * 0x300 + 0x200..2 * 0x300 + 0x203].copy_from_slice(b"Pub");
        n[0x3060..0x3065].copy_from_slice(b"1.0.2");
        let (m, lang) = parse_nacp(&n).unwrap();
        assert_eq!((m.title.as_str(), m.publisher.as_str(), m.version.as_str(), lang), ("Game", "Pub", "1.0.2", 2));
        assert!(parse_nacp(&vec![0u8; 0x4000]).is_none());
    }
}
