# Switch Decomp Studio

Decompile Nintendo Switch games you own to C with Ghidra, browse the code, and check how much of it
compiles. A Rust (egui) desktop app for Linux.

**No games, keys or firmware are included.** You need your own `prod.keys`, dumped from your own Switch.

## What it does

- **Reads your dumps itself**: `.xci` and `.nsp` (or an extracted `exefs/`, `.nso`, `.nro`, `.elf`).
  It decrypts the game's program (main, rtld, sdk, subsdk*) with your keys.
- **Game library**: tiles for the games in your games folder (Settings), with search.
- **Decompile**: Ghidra (found in `/opt/ghidra` or set in Settings) exports per-function C, disassembly,
  strings and a CMake starter project.
- **Build page**: compiles every decompiled function with gcc into `build/libgame.a` and lists the
  ones that fail, with the error; click one to open it. **⚡ Decompile & Build** does both in one go.
- Code browser with syntax colouring.

## Use

1. Settings: Ghidra path and your `prod.keys` (`title.keys` beside it is read too).
2. Drop a game on the window (or pick it in the library), choose an executable, press
   **Decompile & Build**. Projects go to `~/SwitchDecompProjects/<name>`.

Command line:

```
switch-decomp-studio --extract <game.xci|nsp> [out]   # unpack the code only
switch-decomp-studio --build <project folder>         # compile the decompiled C
```

## Build

```
cargo build --release        # needs Rust; gcc for the Build page; Ghidra for decompiling
./build_appimage.sh          # makes an AppImage
```

The output is code for studying the game; it is not a playable port.

## License

MIT. See [LICENSE](LICENSE).
