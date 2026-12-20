# Switch Decomp Studio

Decompile Nintendo Switch games you own to C with Ghidra, read the code, rebuild it as C, C++ or Rust
for Linux or Windows, and try native PC builds. A Rust (egui) desktop app for Linux.

**No games, keys or firmware are included.** You need your own `prod.keys`, dumped from your own Switch,
and your own game dumps.

## Windows

Download `Switch-Decomp-Studio-Windows.zip` from [Releases](../../releases), unzip it and run `Switch Decomp Studio.exe`.
You also need [Ghidra](https://github.com/NationalSecurityAgency/ghidra/releases) and a [JDK 25 or newer](https://adoptium.net) (tick "Set JAVA_HOME" in its installer). Unpack Ghidra to `C:\` or your Downloads or Documents folder and the studio finds it.

- **Works on Windows:** opening dumps, extracting the game data, decompiling with Ghidra, browsing and saving the C code. Compile checks need `gcc` (MinGW-w64) in the PATH.
- **Linux only for now:** building and playing a game natively. The studio tells you so when you press those buttons.

The Windows version was tested with Wine, not yet on a real Windows PC. Please report problems under Issues.

## The window

- **Sidebar: your library.** The dumps in your games folder (`.xci` / `.nsp`) and the games you have
  already extracted, with each game's own icon and title (read from the dump with your keys, then cached). **+ Import game…** takes a dump, `.nso`, `.nro` or `.elf`; the second button takes an
  extracted game or ExeFS folder. You can also drop any of these on the window.
- **The game card.** Icon, title, publisher and version, Title ID, dump, modules and Ghidra project, the steps done so far
  (① Imported → ⑧ Native PC build), and every action as a button:
  - **▶ Play** runs the native build. When the game isn't built yet it becomes
    **▶ Make it playable & Play**: from a bare dump it extracts the code and the data (RomFS), builds the
    native PC game, then starts it.
  - **🎮 Build native PC game**, **⚙ Decompile with Ghidra**, **🐉 Open in Ghidra**, **📁 Project folder**
  - **📦 Extract RomFS** decrypts the game's data straight from its `.xci` / `.nsp` with your keys, into the
    game's folder, where the native build finds it.
  - **Build for Linux ▾** / **Build for Windows ▾** (from C, C++ or Rust), **C → C++**, **C → Rust**
- **Tabs:** Functions & C (code browser with syntax colouring and notes), Files (RomFS extractor),
  Builds (what compiled, and the error for each function that didn't), Native (launch options and
  game-specific runtimes), Modules, Inspector, Strings & Symbols, Log (Ghidra's output).

## Rebuilding the code

Every decompiled function is compiled on its own, with headers made from what Ghidra knows (types,
globals, prototypes). Each build makes a `libgame.a` static library in its own folder:

|         | Linux        | Windows (MinGW-w64)  |
|---------|--------------|----------------------|
| C       | `build`      | `build-win`          |
| C++     | `build-cpp`  | `build-cpp-win`      |
| Rust    | `build-rust` | `build-rust-win`     |

Windows builds keep the game's 64-bit `long` (the Switch is LP64, Windows is LLP64). The output is code
for studying the game; it is not a playable port.

## Native Play (experimental)

Native PC builds use SwitchRecomp, which is installed separately in
`~/.local/share/switch-decomp-studio/SwitchRecomp`. A game also needs its RomFS, which Extract RomFS (or one-click Play) takes from the dump.
Compatibility varies by game; LEGO City Undercover, Breath of the Wild and Captain Toad (SuperTreasure)
have their own support on the Native tab.

## Use

1. Settings: Ghidra folder (12+, with a JDK 21+), your `prod.keys` (`title.keys` beside it is read too)
   and your games folder. Projects go to `~/SwitchDecompProjects/<name>`.
2. Pick a game in the library and press **Decompile with Ghidra**.

Command line:

```
switch-decomp-studio --extract <game.xci|nsp> [out]                 # unpack the code only
switch-decomp-studio --romfs <game.xci|nsp> [out]                   # list (or unpack) the game's data
switch-decomp-studio --meta <game.xci|nsp>                          # title, publisher, version, icon
switch-decomp-studio --build[-cpp|-rust] <project folder> [windows] # rebuild the decompiled C
```

## Build

```
cargo build --release        # needs Rust; gcc for builds; Ghidra for decompiling
./build_appimage.sh          # makes an AppImage
```

For Windows builds: `mingw-w64-gcc`, and for Rust `rustup target add x86_64-pc-windows-gnu`.
For Rust builds: `c2rust`.

## License

MIT. See [LICENSE](LICENSE).
