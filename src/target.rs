use std::{
    path::{Path, PathBuf},
    process::Command,
};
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
    pub fn check(self) -> Result<(), String> {
        let tools = match self {
            Self::C => vec![],
            Self::Cpp => vec![PathBuf::from("g++")],
            Self::Rust => vec![rust_tool("rustc"), rust_tool("c2rust-transpile")],
        };
        for tool in tools {
            if !Command::new(&tool)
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
    pub fn compile(
        self,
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
            run(Command::new(rust_tool("c2rust-transpile"))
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
                    "-I",
                ])
                .arg(inc))?;
            let rs = input.with_extension("rs");
            if !rs.is_file() {
                return Err("C2Rust produced no source for this function".into());
            }
            let text = std::fs::read_to_string(&rs).map_err(|e| e.to_string())?;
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
            return run(Command::new(rust_tool("rustc"))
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
                .arg(rs)
                .arg("-o")
                .arg(object));
        }
        let mut cmd = Command::new(if self == Self::Cpp { "g++" } else { cc });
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
