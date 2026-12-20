//! Linux x86-64 builds via the separate SwitchRecomp by MZ Labs toolchain.
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, Command},
};

/// what a build's translated code depends on in SwitchRecomp: the CPU helpers compiled into every game's code and
/// the translator. when one changes (a fix in cpu_helpers.c, say) a game built before has the old code in
/// Game_code.so, which a runtime refresh doesn't reach: it has to be rebuilt. "" when SwitchRecomp isn't installed
pub fn recomp_stamp() -> String {
    let t = tools();
    let mut out = String::new();
    for f in ["runtime/cpu.h", "runtime/cpu_helpers.c", "codegen.py", "a64.py"] {
        let Ok(m) = t.join(f).metadata() else { return String::new() };
        let secs = m.modified().ok().and_then(|x| x.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        out.push_str(&format!("{f} {} {secs}\n", m.len()));
    }
    out
}

/// a built game's executable is a copy of SwitchRecomp's runtime (the game's code is in Game_code.so): when the
/// installed runtime has changed since the game was built (a fix), Play uses the new one without a rebuild
pub fn refresh_runtime(game: &Path) {
    let rt = tools().join("bin/runtime_linux_x11");
    let (Ok(a), Ok(b)) = (fs::read(&rt), fs::read(game)) else { return };
    if a == b || a.len() < 1 << 20 {
        return;
    }
    let tmp = game.with_file_name(".Game.new");
    if fs::copy(&rt, &tmp).is_ok() {
        let _ = fs::rename(&tmp, game);
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

pub fn tools() -> PathBuf {
    dirs_next::home_dir()
        .unwrap_or_default()
        .join(".local/share/switch-decomp-studio/SwitchRecomp")
}
// The child inherits a clone as stdin. The lock survives a Studio restart and
// the OS releases it on exit, including when a compiler is interrupted.
fn reserve(dir: &Path) -> io::Result<fs::File> {
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(".studio.lock"))?;
    f.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => io::Error::new(
            io::ErrorKind::WouldBlock,
            "A build or game is already running in this folder.",
        ),
        fs::TryLockError::Error(e) => e,
    })?;
    Ok(f)
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Renderer {
    #[default]
    Default,
    OpenGL,
    Vulkan,
    Eden,
}
impl Renderer {
    pub const OPTIONS: [Self; 4] = [Self::Default, Self::OpenGL, Self::Vulkan, Self::Eden];
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Renderer · Game default",
            Self::OpenGL => "OpenGL",
            Self::Vulkan => "Vulkan · NVN",
            Self::Eden => "Vulkan · Eden",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::OpenGL => "opengl",
            Self::Vulkan => "vulkan",
            Self::Eden => "eden",
        }
    }
    pub fn parse(value: &str) -> Result<Self, String> {
        Self::OPTIONS.into_iter().find(|r| r.key() == value)
            .ok_or_else(|| "Choose --renderer=default, opengl, vulkan or eden".into())
    }
}
#[derive(Default, Clone, Copy)]
pub struct Launch {
    pub renderer: Renderer,
    pub fullscreen: Option<bool>,
    pub docked: Option<bool>,
}
impl Launch {
    fn apply(self, cmd: &mut Command) {
        if self.renderer != Renderer::Default {
            cmd.arg(format!("--renderer={}", self.renderer.key()));
        }
        if matches!(self.renderer, Renderer::Default | Renderer::Vulkan) {
            let tool = tools();
            let dotnet = tool.join("dotnet");
            let script = tool.join("tools/nxshader/nxs_live.py");
            if script.is_file() {
                cmd.env("SWR_NXS_SCRIPT", script);
            }
            if dotnet.join("dotnet").is_file() {
                let path = std::env::var_os("PATH").unwrap_or_default();
                let dirs = std::iter::once(dotnet.clone()).chain(std::env::split_paths(&path));
                if let Ok(path) = std::env::join_paths(dirs) {
                    cmd.env("DOTNET_ROOT", dotnet).env("PATH", path);
                }
            }
        }
        if let Some(v) = self.fullscreen {
            cmd.arg(format!("--fullscreen={}", v as u8));
        }
        if let Some(v) = self.docked {
            cmd.arg(format!("--docked={}", v as u8));
        }
    }
}
pub fn phase(log: &str) -> Option<(&'static str, usize, usize)> {
    let line = log.lines().last()?.trim();
    let (label, part) = if let Some(rest) = line.strip_prefix("C generated: ") {
        ("Translating ARM64", rest)
    } else {
        ("Compiling native code", line.strip_prefix("compiled ")?)
    };
    let (n, d) = part.split_whitespace().next()?.split_once('/')?;
    let (n, d) = (n.parse().ok()?, d.parse().ok()?);
    (d > 0 && n <= d).then_some((label, n, d))
}
#[derive(Clone)]
pub struct Game {
    pub input: PathBuf,
    pub out: PathBuf,
    pub name: String,
}
impl Game {
    pub fn new(input: &Path, root: &Path) -> Result<Self, String> {
        let path = crate::plat::real(&input).map_err(|e| e.to_string())?;
        let nro = path.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("nro"));
        let ex = if nro {
            path.clone()
        } else {
            [path.join("exefs"), path.join("ExeFS"), path.clone()]
                .into_iter()
                .find(|p| p.join("main").is_file())
                .ok_or("Choose the folder containing exefs/main or a homebrew NRO.")?
        };
        let parent = if ex
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("exefs"))
        {
            ex.parent().unwrap()
        } else {
            &ex
        };
        let label = parent
            .file_name()
            .ok_or("Invalid game folder")?
            .to_string_lossy();
        let name = label.split("__").next().unwrap_or(&label).replace('_', " ");
        // Avoid collisions when two folders have the same name.
        use sha2::{Digest, Sha256};
        let id = hex::encode(&Sha256::digest(ex.as_os_str().as_encoded_bytes())[..6]);
        let out = root.join("Native").join(format!(
            "{}-{id}",
            label.chars().take(48).collect::<String>()
        ));
        Ok(Self {
            input: ex,
            out,
            name,
        })
    }
    // The compiler can finish after Studio exits. Only trust its final success
    // line if this attempt produced both artifacts in this output directory.
    pub fn active(&self) -> bool {
        fs::File::open(self.out.join(".studio.lock"))
            .is_ok_and(|f| matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
    }
    pub fn unfinished(&self) -> bool {
        let marker = self.out.join("building");
        if !marker.exists() {
            return false;
        }
        let Ok(start) = marker.metadata().and_then(|m| m.modified()) else {
            return true;
        };
        for file in ["Game", "Game_code.so", "build.log"] {
            if !self
                .out
                .join(file)
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() > 0 && m.modified().is_ok_and(|t| t > start))
            {
                return true;
            }
        }
        let expected = format!("Done: {}", self.out.join("Game").display());
        !tail(&self.out.join("build.log"))
            .is_ok_and(|s| s.lines().last() == Some(expected.as_str()))
    }
    pub fn built(&self) -> bool {
        self.out.join("Game").is_file()
            && self.out.join("Game_code.so").is_file()
            && !self.unfinished()
    }
    pub fn ready(&self) -> bool {
        self.ready_with(&self.profile())
    }
    /// built with an older SwitchRecomp translator or CPU helpers: rebuild before playing
    pub fn stale(&self) -> bool {
        let cur = recomp_stamp();
        !cur.is_empty() && self.built() && fs::read_to_string(self.out.join("recomp.stamp")).ok().as_deref() != Some(cur.as_str())
    }
    pub fn ready_with(&self, profile: &crate::native_check::Profile) -> bool {
        profile.problem.is_none()
            && self.built()
            && !self.stale()
            && (self.input.is_file()
                || self.raw_data(profile)
                || profile
                    .check_data(&self.out.join("Game_data/romfs"))
                    .is_ok())
    }
    pub fn compile(&self, assets: Option<&Path>, optimize: bool) -> io::Result<Running> {
        let profile = self.profile();
        if let Some(e) = &profile.problem {
            return Err(io::Error::other(e.clone()));
        }
        let tool = tools();
        if cfg!(windows) {
            return Err(io::Error::other("Playing games natively works only in the Linux version of the studio for now. Decompiling works on Windows too."));
        }
        if !tool.join("bin/runtime_linux_x11").is_file() {
            return Err(io::Error::other("Missing SwitchRecomp X11 runtime"));
        }
        fs::create_dir_all(&self.out)?;
        let guard = reserve(&self.out)?;
        let root = crate::plat::real(&self.out)?;
        let mut input = self.input.clone();
        let attached = root.join("input/romfs");
        let chosen = match assets {
            Some(p) => Some(crate::native_check::nested_data(p)?.unwrap_or_else(|| p.to_owned())),
            None => self.source_data()?,
        };
        if let Some(path) = chosen {
            if self.input.is_file() {
                return Err(io::Error::other("NRO files carry their own game data."));
            }
            let path = crate::plat::real(&path)?;
            if root.starts_with(&path)
                || path.starts_with(&root)
                || path == self.input
                || path == self.input.parent().unwrap_or(&self.input)
                || path.join("main.npdm").exists()
                || path.join("exefs").exists()
                || path.join("ExeFS").exists()
                || path.join("main").is_file() && path.join("sdk").is_file()
            {
                return Err(io::Error::other(
                    "Select the non-empty RomFS data folder itself.",
                ));
            }
            profile.check_data(&path)?;
            fs::create_dir_all(root.join("input"))?;
            let link = root.join("input/exefs");
            if !link.exists() {
                link_to(&self.input, link)?
            }
            if crate::plat::real(&attached).ok().as_ref() != Some(&path) {
                if attached.is_symlink() {
                    fs::remove_file(&attached)?;
                }
                link_to(path, &attached)?;
            }
            input = root.join("input");
        }
        let mut cmd = crate::plat::cmd(crate::plat::PYTHON);
        cmd.arg("-u");
        crate::lego_city::compiler(&mut cmd, &self.input, tool.join("switchrecomp.py"))?;
        cmd.arg(input)
            .args([
                "--target",
                "linux",
                "--backend",
                "x11",
                "--cc",
                "clang",
                "--jobs",
                "12",
                "-O",
                if optimize { "2" } else { "0" },
                "--outdir",
            ])
            .arg(root)
            .args(["-o", "Game"])
            .env_remove("SWR_CFLAGS");
        fs::write(self.out.join("building"), b"pending")?;
        Running::locked(Task::Build(self.clone()), cmd, "build.log", guard)
    }
    pub fn play_with(&self, settings: Launch) -> io::Result<Running> {
        if !self.out.is_dir() {
            return Err(io::Error::other("Build this game first."));
        }
        let guard = reserve(&self.out)?;
        self.validate_launch()?;
        refresh_runtime(&self.out.join("Game"));
        let mut cmd = crate::plat::cmd(crate::plat::real(&self.out.join("Game"))?);
        settings.apply(&mut cmd);
        Running::locked(Task::Play(self.clone()), cmd, "play.log", guard)
    }
}

pub enum Task {
    Build(Game),
    Play(Game),
    Treasure {
        runtime: crate::supertreasure::Treasure,
        building: bool,
    },
}
impl Task {
    fn location(&self) -> (&Path, &str) {
        match self {
            Self::Build(g) | Self::Play(g) => (&g.out, &g.name),
            Self::Treasure { runtime, .. } => (&runtime.dir, "SuperTreasure"),
        }
    }
}
pub struct Running {
    task: Task,
    _guard: fs::File,
    child: Child,
    pub log: PathBuf,
}
impl Running {
    pub fn start(task: Task, cmd: Command, filename: &str) -> io::Result<Self> {
        let guard = reserve(task.location().0)?;
        Self::locked(task, cmd, filename, guard)
    }
    fn locked(task: Task, mut cmd: Command, filename: &str, guard: fs::File) -> io::Result<Self> {
        let (dir, _) = task.location();
        if matches!(&task, Task::Treasure { building: true, .. }) {
            fs::write(dir.join("preparing"), b"pending")?;
        }
        let log = dir.join(filename);
        let file = fs::File::create(&log)?;
        let child = cmd
            .current_dir(dir)
            .stdin(guard.try_clone()?)
            .stdout(file.try_clone()?)
            .stderr(file)
            .spawn()?;
        Ok(Self {
            task,
            child,
            log,
            _guard: guard,
        })
    }
    pub fn poll(&mut self) -> io::Result<Option<String>> {
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        let (_, name) = self.task.location();
        if matches!(self.task, Task::Play(_)) {
            let mut buf = Vec::new();
            fs::File::open(&self.log)?.take(65536).read_to_end(&mut buf)?;
            let startup = String::from_utf8_lossy(&buf);
            if startup.contains("Direct Vulkan requires nvnBootstrapLoader") {
                return Err(io::Error::other("This program lacks NVN support. Choose Eden or OpenGL."));
            }
            if status.success() && startup.contains("using OpenGL") {
                return Ok(Some(format!("{name} closed. Vulkan was unavailable and OpenGL was used.")));
            }
        }
        if !status.success() {
            return Err(io::Error::other(format!(
                "{} exited with {status}. Check {}",
                name,
                self.log.display()
            )));
        }
        if let Task::Treasure {
            runtime,
            building: true,
        } = &self.task
        {
            runtime.check_build()?;
            fs::remove_file(runtime.dir.join("preparing"))?;
            return Ok(Some("Captain Toad built. Use Play Vulkan.".into()));
        }
        if let Task::Build(game) = &self.task {
            if !game.out.join("Game_code.so").is_file() || !game.out.join("Game").is_file() {
                return Err(io::Error::other(
                    "Compiler did not produce a native executable and module.",
                ));
            }
            fs::remove_file(game.out.join("building"))?;
            let _ = fs::write(game.out.join("recomp.stamp"), recomp_stamp());
            Ok(Some(format!(
                "{} built. {}",
                name,
                if game.ready() {
                    "Ready to launch."
                } else {
                    "Attach the matching RomFS to play."
                }
            )))
        } else {
            Ok(Some(format!("{} closed.", name)))
        }
    }
}
pub fn tail(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(4096);
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    file.take(4096).read_to_end(&mut data)?;
    let text = String::from_utf8_lossy(&data);
    Ok(text
        .lines()
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n"))
}

fn link_to(target: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(not(unix))]
    {
        let _ = (target.as_ref(), link.as_ref());
        Err(io::Error::other("the native build needs Linux"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renderer_flags_are_distinct() {
        for value in ["opengl", "eden", "vulkan"] {
            let mut cmd = Command::new("Game");
            Launch { renderer: Renderer::parse(value).unwrap(), ..Default::default() }.apply(&mut cmd);
            assert!(cmd.get_args().eq([std::ffi::OsStr::new(&format!("--renderer={value}"))]));
        }
        assert!(Renderer::parse("other").is_err());
    }
    #[test]
    fn detached_child_retains_lock() {
        let dir = tempfile::tempdir().unwrap();
        let guard = reserve(dir.path()).unwrap();
        let mut child = Command::new("sleep")
            .arg("0.25")
            .stdin(guard)
            .spawn()
            .unwrap();
        assert!(matches!(reserve(dir.path()), Err(e) if e.kind()==io::ErrorKind::WouldBlock));
        child.wait().unwrap();
        assert!(reserve(dir.path()).is_ok());
    }
    #[test]
    fn guards_and_runtime_options() {
        let dir = tempfile::tempdir().unwrap();
        let guard = reserve(dir.path()).unwrap();
        assert_eq!(
            reserve(dir.path()).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        // A concurrent test may briefly inherit file descriptors before exec.
        guard.unlock().unwrap();
        assert!(reserve(dir.path()).is_ok());
        let mut cmd = Command::new("Game");
        Launch::default().apply(&mut cmd);
        assert_eq!(cmd.get_args().count(), 0);
        Launch {
            fullscreen: Some(false),
            docked: Some(true),
            ..Default::default()
        }
        .apply(&mut cmd);
        assert!(cmd.get_args().eq(["--fullscreen=0", "--docked=1"]));
        assert_eq!(
            phase("loading\n  compiled 5/32 (10s)"),
            Some(("Compiling native code", 5, 32))
        );
        assert!(phase("compiled 10/0").is_none());
    }
    #[test]
    fn detached_build_needs_current_outputs_and_final_success() {
        let root = std::env::temp_dir().join(format!("detached-build-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("main"), b"fixture").unwrap();
        let g = Game::new(&root, &root).unwrap();
        fs::create_dir_all(&g.out).unwrap();
        let marker = g.out.join("building");
        let log = g.out.join("build.log");
        fs::write(&marker, b"pending").unwrap();
        fs::File::open(&marker)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        for f in ["Game", "Game_code.so"] {
            fs::write(g.out.join(f), b"fixture").unwrap();
        }
        fs::write(&log, "Done: /other/Game").unwrap();
        assert!(!g.built());
        fs::write(&log, format!("Done: {}\n", g.out.join("Game").display())).unwrap();
        assert!(g.built());
        fs::write(&marker, b"pending").unwrap();
        assert!(!g.built());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn requires_code_and_data() {
        let root = std::env::temp_dir().join(format!("switch-native-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let ex = root.join("exefs");
        fs::create_dir(&ex).unwrap();
        let mut header = [0u8; 256];
        header[..4].copy_from_slice(b"NSO0");
        fs::write(ex.join("main"), header).unwrap();
        let game = Game::new(&root, &root).unwrap();
        assert_eq!(game.out, Game::new(&ex, &root).unwrap().out);
        let data = game.out.join("Game_data/romfs");
        fs::create_dir_all(&data).unwrap();
        for file in ["Game", "Game_code.so"] {
            fs::write(game.out.join(file), b"fixture").unwrap();
        }
        fs::write(game.out.join("recomp.stamp"), recomp_stamp()).unwrap();
        assert!(game.built() && !game.ready());
        fs::write(data.join("asset"), b"data").unwrap();
        assert!(game.ready());
        // built with another SwitchRecomp translator: not ready until rebuilt
        if !recomp_stamp().is_empty() {
            fs::write(game.out.join("recomp.stamp"), "older").unwrap();
            assert!(game.stale() && !game.ready());
            fs::write(game.out.join("recomp.stamp"), recomp_stamp()).unwrap();
            assert!(game.ready());
        }
        let mut meta = [0; 128];
        meta[..4].copy_from_slice(b"META");
        meta[12] = 4;
        fs::write(ex.join("main.npdm"), meta).unwrap();
        assert!(!game.ready() && game.profile().problem.unwrap().contains("ARM32"));
        assert!(game.compile(None, false).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
