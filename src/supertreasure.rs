//! Interface from vfjoo888/SuperTreasure v0.3.0 recomplauncher.json.
//! The official Linux AppImage owns its Vulkan renderer, setup and game library.
use crate::native::{Game, Running, Task};
use crate::native_check::{check_toad_data, nested_data};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

pub const IMAGE: &str = "SuperTreasure-v0.3.0-Linux-x64.AppImage";

#[derive(Clone)]
pub struct Treasure {
    pub image: PathBuf,
    pub dir: PathBuf,
}

impl Treasure {
    pub fn new(projects: &Path) -> Self {
        Self {
            image: dirs_next::home_dir()
                .unwrap_or_default()
                .join(".local/share/switch-decomp-studio")
                .join(IMAGE),
            dir: projects.join("Native/SuperTreasure"),
        }
    }
    fn data(&self) -> PathBuf {
        self.dir.join("data")
    }

    pub fn check_build(&self) -> io::Result<()> {
        let data = self.data();
        for name in [
            "game/libsupertreasure_game.so",
            "analysis/main.bin",
            "analysis/sdk.bin",
            "game/build-id.txt",
            "shader_programs.bin",
        ] {
            if !data
                .join(name)
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() > 0)
            {
                return Err(io::Error::other(
                    "Build Captain Toad 1.4.2 with SuperTreasure first.",
                ));
            }
        }
        if !fs::read_dir(data.join("spirv")).is_ok_and(|files| {
            files
                .flatten()
                .any(|e| e.metadata().is_ok_and(|m| m.is_file() && m.len() > 0))
        }) {
            return Err(io::Error::other(
                "Missing compiled Vulkan shaders. Rebuild with SuperTreasure.",
            ));
        }
        check_toad_data(&data.join("extract/romfs"))
    }

    pub fn ready(&self) -> bool {
        !self.dir.join("preparing").exists() && self.check_build().is_ok()
    }

    fn command(&self) -> io::Result<Command> {
        if !self.image.is_file() {
            return Err(io::Error::other("SuperTreasure Linux AppImage is missing."));
        }
        fs::create_dir_all(self.data())?;
        let mut cmd = crate::plat::cmd(&self.image);
        cmd.arg("--appimage-extract-and-run")
            .env("NX_DATA_ROOT", crate::plat::real(&self.data())?);
        Ok(cmd)
    }

    pub fn launch(&self, play: bool) -> io::Result<Running> {
        if play {
            if self.dir.join("preparing").exists() {
                return Err(io::Error::other(
                    "SuperTreasure build unfinished. Retry Build Vulkan.",
                ));
            }
            self.check_build()?;
        }
        let mut cmd = self.command()?;
        cmd.arg(if play { "--play" } else { "--config" });
        Running::start(
            Task::Treasure {
                runtime: self.clone(),
                building: false,
            },
            cmd,
            if play { "play.log" } else { "launcher.log" },
        )
    }

    pub fn build(&self, game: &Game, romfs: Option<&Path>) -> io::Result<Running> {
        let profile = game.profile();
        if let Some(error) = profile.problem {
            return Err(io::Error::other(error));
        }
        if !profile.updated {
            return Err(io::Error::other("SuperTreasure needs Captain Toad 1.4.2 AArch64. Use Build native for other titles."));
        }
        let assets = match romfs {
            Some(p) => nested_data(p)?.unwrap_or_else(|| p.to_owned()),
            None => game.source_data()?.ok_or_else(|| {
                io::Error::other(
                    "Missing RomFS. Use Open setup to select separate ExeFS and RomFS folders.",
                )
            })?,
        }
        .canonicalize()?;
        check_toad_data(&assets)?;
        let mut cmd = self.command()?;
        let data = crate::plat::real(&self.data())?;
        if [&assets, &game.input]
            .into_iter()
            .any(|p| p.starts_with(&data) || data.starts_with(p))
        {
            return Err(io::Error::other(
                "Keep the source game files separate from the SuperTreasure output.",
            ));
        }
        cmd.arg("--recomp-prepare")
            .arg("--exefs")
            .arg(&game.input)
            .arg("--romfs")
            .arg(assets)
            .arg("--data-root")
            .arg(data)
            .args(["--romfs-mode", "copy"]);
        Running::start(
            Task::Treasure {
                runtime: self.clone(),
                building: true,
            },
            cmd,
            "build.log",
        )
    }

    pub fn build_folder(
        &self,
        projects: &Path,
        input: &Path,
        romfs: Option<&Path>,
    ) -> io::Result<Running> {
        let game = Game::new(input, projects).map_err(io::Error::other)?;
        self.build(&game, romfs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn wait(mut job: Running) -> io::Result<String> {
        for _ in 0..200 {
            if let Some(s) = job.poll()? {
                return Ok(s);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("Test adapter timeout");
    }
    #[test]
    fn dedicated_runtime_validates_inputs_and_complete_output() {
        let root =
            std::env::temp_dir().join(format!("studio treasure test {}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut runtime = Treasure::new(&root);
        runtime.image = root.join("fake-launcher");
        let ex = root.join("exefs");
        let rom = root.join("romfs");
        fs::create_dir(&ex).unwrap();
        for dir in ["ShaderData", "SystemData", "SoundData"] {
            fs::create_dir_all(rom.join(dir)).unwrap();
        }
        fs::write(rom.join("ShaderData/RenderMaterial.szs"), [1]).unwrap();
        fs::write(rom.join("SystemData/StageList.szs"), [1]).unwrap();
        let mut h = [0; 20];
        h[..4].copy_from_slice(b"SARC");
        h[6..8].copy_from_slice(&[255, 254]);
        h[8] = 20;
        fs::write(rom.join("SoundData/SeResourceStdAppendDLC.sarc"), h).unwrap();
        let mut header = [0; 256];
        header[..4].copy_from_slice(b"NSO0");
        fs::write(ex.join("main"), header).unwrap();
        fs::write(ex.join("sdk"), header).unwrap();
        fs::write(&runtime.image,r#"#!/bin/sh
set -eu
test "$1" = --appimage-extract-and-run
case "$2" in
--config|--play) echo "$2"; exit 0;;
--recomp-prepare)
  test "$3" = --exefs && test -f "$4/main" || exit 2
  test "$5" = --romfs && test -f "$6/SystemData/StageList.szs" || exit 3
  test "$7" = --data-root && test "$8" = "$NX_DATA_ROOT" || exit 4
  cd "$8"
  mkdir -p analysis game extract spirv
  for f in analysis/main.bin analysis/sdk.bin game/libsupertreasure_game.so game/build-id.txt shader_programs.bin; do echo fixture > "$f"; done
  test -d extract/romfs || cp -R "$6" extract/romfs
  ;;
*) exit 1;;
esac
"#).unwrap();
        fs::set_permissions(&runtime.image, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(runtime.build_folder(&root, &root, None).is_err());
        assert!(runtime.launch(true).is_err());
        wait(runtime.launch(false).unwrap()).unwrap();
        header[64..84]
            .copy_from_slice(&hex::decode("41EAE379C103E9A512CFA931BA400E938B3B7C55").unwrap());
        fs::write(ex.join("main"), header).unwrap();
        assert!(wait(runtime.build_folder(&root, &root, None).unwrap())
            .unwrap_err()
            .to_string()
            .contains("shaders"));
        assert!(!runtime.ready());
        fs::write(runtime.data().join("spirv/test.spv"), [1]).unwrap();
        assert!(runtime.launch(true).is_err());
        wait(runtime.build_folder(&root, &root, None).unwrap()).unwrap();
        assert!(runtime.ready());
        wait(runtime.launch(true).unwrap()).unwrap();
        assert_eq!(
            fs::read_to_string(runtime.dir.join("play.log"))
                .unwrap()
                .trim(),
            "--play"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
