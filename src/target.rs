use std::{
    path::{Path, PathBuf},
    process::Command,
};
/// What the rebuilt code is compiled for: this PC (Linux) or Windows (MinGW / Rust's windows-gnu target)
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Platform {
    #[default]
    Linux,
    Windows,
}
fn works(tool: &str) -> bool {
    crate::plat::cmd(tool).arg("--version").output().is_ok_and(|o| o.status.success())
}
impl Platform {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linux => if cfg!(windows) { "this PC" } else { "Linux" },
            Self::Windows => "Windows",
        }
    }
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Linux => "",
            Self::Windows => "-win",
        }
    }
    /// the C compiler
    pub fn cc(self) -> Option<String> {
        match self {
            Self::Linux => crate::builder::find_compiler(),
            Self::Windows => ["x86_64-w64-mingw32-gcc", "x86_64-w64-mingw32-clang"].into_iter().find(|t| works(t)).map(String::from),
        }
    }
    pub fn cxx(self) -> &'static str {
        match self {
            Self::Linux => "g++",
            Self::Windows => "x86_64-w64-mingw32-g++",
        }
    }
    pub fn ar(self) -> &'static str {
        match self {
            Self::Linux => "ar",
            Self::Windows => if works("x86_64-w64-mingw32-ar") { "x86_64-w64-mingw32-ar" } else { "ar" },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    C,
    Cpp,
    Rust,
}
fn rust_tool(name: &str) -> PathBuf {
    if let Some(home) = dirs_next::home_dir() {
        let tool = home.join(".cargo/bin").join(name);
        if tool.is_file() {
            return tool;
        }
    }
    name.into()
}
impl Target {
    pub fn label(self) -> &'static str {
        match self {
            Self::C => "C",
            Self::Cpp => "C++",
            Self::Rust => "Rust",
        }
    }
    pub fn folder(self) -> &'static str {
        match self {
            Self::C => "build",
            Self::Cpp => "build-cpp",
            Self::Rust => "build-rust",
        }
    }
    /// the build folder for a platform: build, build-cpp-win …
    pub fn folder_on(self, p: Platform) -> String {
        format!("{}{}", self.folder(), p.suffix())
    }
    /// the tools a build for this platform needs
    pub fn check_on(self, p: Platform) -> Result<(), String> {
        self.check()?;
        if p == Platform::Windows {
            let need = match self {
                Self::C => "x86_64-w64-mingw32-gcc",
                Self::Cpp => "x86_64-w64-mingw32-g++",
                Self::Rust => "",
            };
            if self == Self::Rust {
                let lib = crate::plat::cmd(rust_tool("rustc")).args(["--print", "target-libdir", "--target", "x86_64-pc-windows-gnu"]).output();
                let ok = lib.is_ok_and(|o| o.status.success() && Path::new(String::from_utf8_lossy(&o.stdout).trim()).is_dir());
                if !ok {
                    return Err("Rust's Windows target is missing: rustup target add x86_64-pc-windows-gnu".into());
                }
            } else if p.cc().is_none() || !works(need) {
                return Err(format!("Missing {need}: install MinGW-w64 (sudo pacman -S mingw-w64-gcc) to build for Windows"));
            }
        }
        Ok(())
    }
    pub fn check(self) -> Result<(), String> {
        let tools = match self {
            Self::C => vec![],
            Self::Cpp => vec![PathBuf::from("g++")],
            Self::Rust => vec![rust_tool("rustc"), rust_tool("c2rust-transpile")],
        };
        for tool in tools {
            if !crate::plat::cmd(&tool)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return Err(format!(
                    "Missing {}. Install it to rebuild in {}.",
                    tool.display(),
                    self.label()
                ));
            }
        }
        Ok(())
    }
    #[allow(dead_code)]
    pub fn compile(self, cc: &str, src: &Path, inc: &Path, obj: &Path, stem: &str, code: &str) -> Result<(), String> {
        self.compile_on(Platform::Linux, cc, src, inc, obj, stem, code)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn compile_on(
        self,
        plat: Platform,
        cc: &str,
        src: &Path,
        inc: &Path,
        obj: &Path,
        stem: &str,
        code: &str,
    ) -> Result<(), String> {
        let input = src
            .join(stem)
            .with_extension(if self == Self::Cpp { "cpp" } else { "c" });
        let object = obj.join(format!("{stem}.o"));
        let prefix = if self == Self::Cpp {
            "extern \"C\" {\n#include \"game.h\""
        } else {
            "#include \"game.h\"\n"
        };
        let suffix = if self == Self::Cpp { "\n}" } else { "" };
        std::fs::write(&input, format!("{prefix}\n{code}{suffix}\n")).map_err(|e| e.to_string())?;
        let run = |cmd: &mut Command| -> Result<(), String> {
            let out = cmd.output().map_err(|e| e.to_string())?;
            if out.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stderr),
                    String::from_utf8_lossy(&out.stdout)
                ))
            }
        };
        if self == Self::Rust {
            run(crate::plat::cmd(rust_tool("c2rust-transpile"))
                .args(["--disable-rustfmt", "--overwrite-existing"])
                .arg(&input)
                .args([
                    "--",
                    "-std=gnu2x",
                    "-DSWITCH_C2RUST",
                    "-D__STDC_VERSION__=201710L",
                    "-Wno-error=int-conversion",
                    "-Wno-error=incompatible-pointer-types",
                    "-w",
                    "-fno-builtin",
                ])
                .args(if plat == Platform::Windows { vec!["-DSWITCH_LONG64"] } else { vec![] })
                .arg("-I")
                .arg(inc))?;
            let rs = input.with_extension("rs");
            if !rs.is_file() {
                return Err("C2Rust produced no source for this function".into());
            }
            let mut text = std::fs::read_to_string(&rs).map_err(|e| e.to_string())?;
            if plat == Platform::Windows {
                // the game's long is 64-bit (AArch64 LP64); Rust's c_long follows Windows (32-bit)
                for (from, to) in [("c_ulonglong", "u64"), ("c_longlong", "i64"), ("c_ulong", "u64"), ("c_long", "i64")] {
                    for path in ["::core::ffi::", "::libc::", "::std::ffi::"] {
                        text = text.replace(&format!("{path}{from}"), to);
                    }
                }
                std::fs::write(&rs, &text).map_err(|e| e.to_string())?;
            }
            if text.contains("#![feature(") || text.contains("::libc::") {
                std::fs::write(
                    &rs,
                    text.replace("::libc::intptr_t", "isize")
                        .replace("::libc::uintptr_t", "usize")
                        .replace("#![feature(label_break_value)]", "")
                        .replace("#![feature(label_break_value, raw_ref_op)]", "")
                        .replace("#![feature(raw_ref_op)]", ""),
                )
                .map_err(|e| e.to_string())?;
            }
            return run(crate::plat::cmd(rust_tool("rustc"))
                .args([
                    "--edition=2021",
                    "--crate-name",
                    "switch_unit",
                    "--crate-type=lib",
                    "--emit=obj",
                    "-Awarnings",
                    "-Cpanic=abort",
                    "-Coverflow-checks=off",
                ])
                .args(if plat == Platform::Windows { vec!["--target", "x86_64-pc-windows-gnu"] } else { vec![] })
                .arg(rs)
                .arg("-o")
                .arg(object));
        }
        let mut cmd = crate::plat::cmd(if self == Self::Cpp { plat.cxx() } else { cc });
        if self == Self::Cpp {
            cmd.args(["-std=gnu++17", "-fpermissive"]);
        } else {
            cmd.args([
                "-std=gnu17",
                "-Wno-error=int-conversion",
                "-Wno-error=incompatible-pointer-types",
                "-Wno-error=implicit-function-declaration",
                "-Wno-error=return-mismatch",
                "-Wno-error=implicit-int",
            ]);
        }
        run(cmd
            .args(["-w", "-O0", "-fno-builtin", "-c", "-I"])
            .arg(inc)
            .arg(input)
            .arg("-o")
            .arg(object))
    }
}
