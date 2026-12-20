//! Native game file checks. Captain Toad version and asset identifiers are from
//! https://github.com/vfjoo888/SuperTreasure (tools/gamebuild.py and tools/setup_game.py).
use crate::native::Game;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const TOAD: &str = "01009BF0072D4000";
const UPDATED: &str = "41EAE379C103E9A512CFA931BA400E938B3B7C55";
const BASE: &str = "F87603933ACAA161";
const ROMFS: [&str; 4] = ["romfs", "RomFS", "extract/romfs", "extract/RomFS"];

fn nso_id(file: &Path) -> io::Result<String> {
    let mut h = [0; 0x100];
    if !file.is_file()
        || fs::File::open(file)
            .and_then(|mut f| f.read_exact(&mut h))
            .is_err()
        || &h[..4] != b"NSO0"
    {
        return Err(io::Error::other(format!(
            "Missing or invalid {} module.",
            file.file_name().unwrap().to_string_lossy()
        )));
    }
    Ok(hex::encode_upper(&h[0x40..0x54]))
}

pub struct Profile {
    pub summary: String,
    pub botw: bool,
    pub mapped: bool,
    pub toad: bool,
    pub updated: bool,
    pub problem: Option<String>,
}

impl Profile {
    pub fn check_data(&self, path: &Path) -> io::Result<()> {
        if !path.is_dir() {
            return Err(io::Error::other(
                "RomFS missing. Attach the matching game data folder.",
            ));
        }
        if self.botw {
            return crate::botw::check_folder(path);
        }
        if self.updated {
            return check_toad_data(path);
        } else if !fs::read_dir(path)?.flatten().any(|e| {
            !e.file_name().as_encoded_bytes().starts_with(b".")
                && e.metadata()
                    .is_ok_and(|m| m.is_dir() || (m.is_file() && m.len() > 0))
        }) {
            return Err(io::Error::other("RomFS has no visible game data."));
        }
        Ok(())
    }
}

// Only accept unambiguous conventional layouts. Never search unrelated games.
pub fn nested_data(path: &Path) -> io::Result<Option<PathBuf>> {
    let mut candidates = ROMFS.iter().map(|p| path.join(p)).filter(|p| p.is_dir());
    let first = candidates.next();
    if candidates.next().is_some() {
        return Err(io::Error::other(
            "Multiple RomFS folders found. Select the matching RomFS folder directly.",
        ));
    }
    Ok(first)
}

impl Game {
    pub fn profile(&self) -> Profile {
        if self.input.is_file() {
            let mut h = [0; 0x80];
            let valid = fs::File::open(&self.input)
                .and_then(|mut f| f.read_exact(&mut h))
                .is_ok()
                && &h[16..20] == b"NRO0";
            return Profile {
                summary: "Homebrew NRO".into(),
                botw: false,
                mapped: false,
                toad: false,
                updated: false,
                problem: (!valid).then(|| "Invalid NRO header.".into()),
            };
        }
        let meta = crate::nso_parser::parse_npdm(&self.input.join("main.npdm"));
        let pid = meta.as_ref().map(|m| m.title_id.as_str()).unwrap_or("");
        let id = nso_id(&self.input.join("main"));
        let bid = id.as_deref().unwrap_or("");
        let base = bid.starts_with(BASE);
        let toad = pid == TOAD || base || bid == UPDATED;
        let arm32 = base || meta.as_ref().is_ok_and(|m| !m.is_64bit);
        let problem = if base {
            Some("ARM32 is unsupported. SuperTreasure needs Captain Toad 1.4.2 with matching game data.".into())
        } else if arm32 {
            Some("ARM32 is unsupported. Native builds require AArch64.".into())
        } else if let Err(e) = &id {
            Some(e.to_string())
        } else if self.input.join("main.npdm").exists() && meta.is_err() {
            Some("Invalid main.npdm. Check the extracted game files.".into())
        } else if toad && !pid.is_empty() && pid != TOAD {
            Some("Captain Toad main and main.npdm belong to different titles.".into())
        } else if toad || self.input.join("sdk").exists() {
            nso_id(&self.input.join("sdk")).err().map(|e| e.to_string())
        } else {
            None
        };
        let botw = pid == crate::botw::TITLE || (pid.is_empty() && bid == crate::botw::BUILD);
        let mut fields = vec![];
        if botw {
            fields.push("Breath of the Wild".into());
        }
        if toad {
            fields.push(format!(
                "Captain Toad {}",
                if base {
                    "1.0.0"
                } else if bid == UPDATED {
                    "1.4.2"
                } else {
                    "(unknown version)"
                }
            ));
        }
        if !pid.is_empty() {
            fields.push(pid.into());
        }
        if !bid.is_empty() {
            fields.push(format!("Build {}", &bid[..16]));
        }
        if arm32 {
            fields.push("ARM32".into())
        } else if meta.is_ok() {
            fields.push("AArch64".into())
        }
        Profile {
            botw,
            mapped: botw && bid == crate::botw::BUILD,
            summary: fields.join("  ·  "),
            toad,
            updated: bid == UPDATED,
            problem,
        }
    }

    pub fn source_data(&self) -> io::Result<Option<PathBuf>> {
        if self.input.is_file() {
            return Ok(None);
        }
        let attached = self.out.join("input/romfs");
        if attached.is_symlink() {
            return crate::plat::real(&attached).map(Some).map_err(|_| {
                io::Error::other("Attached RomFS disconnected. Reattach it or select a new folder.")
            });
        }
        let root = if self
            .input
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("exefs"))
        {
            self.input.parent().unwrap_or(&self.input)
        } else {
            &self.input
        };
        nested_data(root)
    }

    // Compare complete source modules against the runtime's snapshots on demand,
    // including changes that leave the embedded build ID and file size intact.
    fn check_snapshot(&self) -> io::Result<()> {
        let snapshot = self.out.join("Game_data/exefs");
        if self.input.is_file() {
            return same_file(&self.input, &snapshot.join("main.nro"));
        }
        for name in [
            "main",
            "sdk",
            "rtld",
            "main.npdm",
            "subsdk0",
            "subsdk1",
            "subsdk2",
            "subsdk3",
            "subsdk4",
            "subsdk5",
            "subsdk6",
            "subsdk7",
            "subsdk8",
            "subsdk9",
        ] {
            let src = self.input.join(name);
            let dst = snapshot.join(name);
            if name == "main" || src.exists() || dst.exists() {
                same_file(&src, &dst)?;
            }
        }
        Ok(())
    }

    pub fn check_files(&self) -> io::Result<String> {
        let profile = self.profile();
        if let Some(error) = &profile.problem {
            return Err(io::Error::other(error.clone()));
        }
        if self.unfinished() {
            return Err(io::Error::other(
                "Build unfinished. Finish or retry the build.",
            ));
        }
        if self.built() {
            self.check_snapshot()?;
        }
        if self.input.is_dir() {
            if profile.updated && self.out.join("Game_data/romfs.bin").exists() {
                return Err(io::Error::other(
                    "Captain Toad checks require a RomFS folder. A raw romfs.bin overrides it.",
                ));
            }
            if profile.botw && self.built() && self.out.join("Game_data/romfs.bin").exists() {
                crate::botw::check_image(&self.out.join("Game_data/romfs.bin"))?;
            } else if self.built() && self.out.join("Game_data/romfs").is_dir() {
                profile.check_data(&self.out.join("Game_data/romfs"))?;
            } else if !self.raw_data(&profile) {
                let dir = self.source_data()?.ok_or_else(|| {
                    if profile.botw {io::Error::other("RomFS missing. Breath of the Wild needs the matching Switch Pack folder with boot, language and title data.")}else{io::Error::other("RomFS missing. Attach the matching game data folder.")}
                })?;
                profile.check_data(&dir)?;
                return Ok("Source data found. Build to include it.".into());
            }
        }
        Ok(if !self.built() {
            "Ready to build."
        } else if profile.updated {
            "Captain Toad 1.4.2 file checks passed. Gameplay untested."
        } else if self.input.is_file() {
            "NRO matches the native build."
        } else {
            "Code matches the native build. RomFS present. Game data version unverified."
        }
        .into())
    }
    pub fn raw_data(&self, profile: &Profile) -> bool {
        !profile.updated
            && self
                .out
                .join("Game_data/romfs.bin")
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() >= 0x50)
    }
    pub fn validate_launch(&self) -> io::Result<()> {
        self.check_files()?;
        if self.stale() {
            return Err(io::Error::other("SwitchRecomp was updated since this game was built: rebuild it (Make it playable & Play does it)."));
        }
        if !self.ready() {
            return Err(io::Error::other("Build with matching RomFS data first."));
        }
        Ok(())
    }
}

fn same_file(src: &Path, dst: &Path) -> io::Result<()> {
    let mismatch = || {
        io::Error::other(format!(
            "{} changed or is missing. Rebuild native code.",
            src.file_name().unwrap_or_default().to_string_lossy()
        ))
    };
    if !src.is_file() || !dst.is_file() || src.metadata()?.len() != dst.metadata()?.len() {
        return Err(mismatch());
    }
    let mut a = fs::File::open(src)?;
    let mut b = fs::File::open(dst)?;
    let (mut x, mut y) = ([0; 65536], [0; 65536]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(());
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Err(mismatch());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup(suffix: &str) -> (PathBuf, Game) {
        let root =
            std::env::temp_dir().join(format!("studio-file-check-{}-{suffix}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let ex = root.join("exefs");
        fs::create_dir(&ex).unwrap();
        fs::write(ex.join("main"), nso(UPDATED)).unwrap();
        let game = Game::new(&root, &root).unwrap();
        (root, game)
    }
    fn nso(id: &str) -> [u8; 256] {
        let mut h = [0u8; 256];
        h[..4].copy_from_slice(b"NSO0");
        let bytes = hex::decode(id).unwrap();
        h[64..64 + bytes.len()].copy_from_slice(&bytes);
        h
    }
    #[test]
    fn captain_toad_layout_and_archive() {
        let (root, g) = setup("profile");
        assert!(g.profile().summary.contains("1.4.2"));
        assert!(g.check_files().unwrap_err().to_string().contains("sdk"));
        fs::write(g.input.join("sdk"), nso("00")).unwrap();
        let r = root.join("extract/romfs");
        for d in ["SoundData", "SystemData", "ShaderData"] {
            fs::create_dir_all(r.join(d)).unwrap();
        }
        for f in ["ShaderData/RenderMaterial.szs", "SystemData/StageList.szs"] {
            assert!(g.check_files().unwrap_err().to_string().contains(f));
            fs::write(r.join(f), [1]).unwrap();
        }
        let audio = r.join("SoundData/SeResourceStdAppendDLC.sarc");
        let mut header = [0u8; 20];
        header[..4].copy_from_slice(b"SARC");
        header[6..8].copy_from_slice(&[255, 254]);
        header[8] = 20;
        fs::write(&audio, &header[..16]).unwrap();
        assert!(g.check_files().unwrap_err().to_string().contains("sarc"));
        fs::write(&audio, header).unwrap();
        assert!(g.check_files().is_ok());
        fs::create_dir(root.join("romfs")).unwrap();
        assert!(g.source_data().is_err());
        fs::write(g.input.join("main"), nso(BASE)).unwrap();
        assert!(g.check_files().unwrap_err().to_string().contains("ARM32"));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn stale_build_stops_before_launch() {
        let (root, g) = setup("changed");
        let mut header = nso("1234");
        fs::write(g.input.join("main"), header).unwrap();
        let data = g.out.join("Game_data");
        fs::create_dir_all(data.join("exefs")).unwrap();
        fs::create_dir(data.join("romfs")).unwrap();
        for name in ["Game", "Game_code.so", "Game_data/romfs/test"] {
            fs::write(g.out.join(name), [1]).unwrap();
        }
        fs::write(g.out.join("recomp.stamp"), crate::native::recomp_stamp()).unwrap();
        fs::write(data.join("exefs/main"), header).unwrap();
        assert!(g.validate_launch().is_ok());
        header[254] = 2;
        fs::write(g.input.join("main"), header).unwrap();
        assert!(g
            .validate_launch()
            .unwrap_err()
            .to_string()
            .contains("main changed"));
        fs::remove_dir_all(root).unwrap();
    }
}

pub fn check_toad_data(path: &Path) -> io::Result<()> {
    for rel in ["ShaderData/RenderMaterial.szs", "SystemData/StageList.szs"] {
        if !path
            .join(rel)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
        {
            return Err(io::Error::other(format!(
                "Captain Toad 1.4.2 needs {rel} in RomFS."
            )));
        }
    }
    let audio = path.join("SoundData/SeResourceStdAppendDLC.sarc");
    let mut h = [0; 12];
    if !audio.is_file()
        || !fs::File::open(&audio)
            .and_then(|mut f| {
                f.read_exact(&mut h)?;
                let len = f.metadata()?.len();
                Ok(&h[..4] == b"SARC"
                    && h[6..8] == [255, 254]
                    && len >= 20
                    && u32::from_le_bytes(h[8..12].try_into().unwrap()) as u64 == len)
            })
            .unwrap_or(false)
    {
        return Err(io::Error::other("Missing or damaged SoundData/SeResourceStdAppendDLC.sarc. Use Captain Toad 1.4.2 game data."));
    }
    Ok(())
}
