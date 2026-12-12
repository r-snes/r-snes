# Getting started

This page explains how to install R-SNES and play your first game.

## Installing

### From a release

Download the file for your system from the [latest release](https://github.com/r-snes/r-snes/releases/latest):

| System | File |
| :------- | :----- |
| Windows | `r-snes_<version>_x86_64.exe` |
| Debian, Ubuntu, Linux Mint, Pop!_OS… | `r-snes_<version>_amd64.deb` |
| Fedora, Bazzite… | `r-snes_<version>_x86_64.rpm` |

On Windows, run the `.exe`. On Linux, install the package with your package manager:

```sh
# Debian, Ubuntu…
sudo apt install ./r-snes_<version>_amd64.deb

# Fedora…
sudo dnf install ./r-snes_<version>_x86_64.rpm
```

Each release also lists a `SHA256SUMS` file, to check that your download isn't corrupted.

macOS hasn't been tested yet. If you try it, please tell us how it went in the [discussions](https://github.com/r-snes/r-snes/discussions).

### With Nix

The repository's flake provides an R-SNES package. Run any released version directly, replacing `<version>` with a tag from the [releases page](https://github.com/r-snes/r-snes/releases) (for example `v0.2.0`):

```sh
nix run 'github:r-snes/r-snes?ref=<version>'
```

### From source

You can also build R-SNES yourself, in four steps.

#### 1. Install Rust 1.95 or newer

Install Rust with **rustup**, the official installer, by following the instructions on [rust-lang.org](https://www.rust-lang.org/tools/install). On Windows, rustup also asks you to install the Visual Studio C++ Build Tools, they are needed to build.

If Rust is already installed, check its version:

```sh
rustc --version
```

If it is older than 1.95, update it:

```sh
rustup update
```

> [!NOTE]
> If Rust was installed by your distribution's package manager (for example `dnf install rust`), the `rustup` command doesn't exist and the packaged version may be too old. Uninstall that package and install Rust with rustup instead.

#### 2. Install SDL2 and the build tools

R-SNES draws the screen and plays sound through [SDL2](https://www.libsdl.org/). Install it with the command for your system (these are the packages our own release builds use):

| System | Command |
| :------- | :----- |
| Debian, Ubuntu, Linux Mint, Pop!_OS… | `sudo apt install build-essential libsdl2-dev` |
| Fedora, Bazzite… | `sudo dnf install gcc pkgconf-pkg-config SDL2-devel wayland-devel` |
| Windows | Install [CMake](https://cmake.org/download/). SDL2 itself is then compiled and linked into the executable automatically during the build |

For any other system, follow [SDL's installation guide](https://wiki.libsdl.org/SDL2/Installation).

#### 3. Build

Get the source code and build it:

```sh
git clone https://github.com/r-snes/r-snes.git
cd r-snes
cargo build --release
```

The emulator ends up in `target/release/r-snes` (`r-snes.exe` on Windows). You can also build and launch it in one go with `cargo run --release`.

#### 4. Run the tests (optional)

```sh
cargo test --workspace
```

Contributors also measure code coverage; see the [testing policy](https://github.com/r-snes/r-snes/blob/main/CONTRIBUTING.md#testing-policy) in our contributing guide.

#### If the build fails

| What you see | What to do |
| :------- | :----- |
| An error saying the package requires a newer `rustc` | Your Rust is too old: update it (step 1) |
| Everything compiles, then a linker error mentioning `SDL2` (for example `cannot find -lSDL2`) | SDL2 is missing: install it (step 2) |
| On Windows, an error mentioning `cmake` | CMake is missing or not in your `PATH`: install it (step 2) |

Still stuck? Tell us in the [discussions](https://github.com/r-snes/r-snes/discussions), we'll help and improve this page.

> [!TIP]
> If you use Nix, `nix develop` gives you a shell with every dependency needed to build R-SNES.

## Getting a game

R-SNES doesn't come with any game. You need a ROM file, usually with a `.sfc` or `.smc` extension. Only use ROMs you are legally allowed to use, for example dumps of cartridges you own. See our [legal notice](https://github.com/r-snes/r-snes/blob/main/LEGAL.md) for details.

To check that everything works, you can use the free test ROMs from [snes-tests](https://github.com/gilyon/snes-tests) (`cputest-full.sfc`, `spctest.sfc`), which R-SNES passes, or even the free ROMs in [PVSnesLib](https://github.com/alekmaul/pvsneslib/tree/master/snes-examples) (already compiled in [PVSnesLib release] (<https://github.com/alekmaul/pvsneslib/releases>) zip files)

## Launching a game

There are two ways to open a game.

**From the window:**  
Open the **File** menu and choose **Open ROM…** (or press `Ctrl+L`), then pick your ROM file.

**From a terminal:**  
Give the ROM path as an argument:

```sh
r-snes path/to/game.sfc

# or, from the source folder
cargo run --release -- path/to/game.sfc
```

The game starts right away. Press `Esc` to close it and go back to the logo screen, or `Ctrl+Q` to quit.

Run `r-snes --help` to see every command-line option.

## While playing

The menu bar at the top of the window gives access to everything:

- **File**: open or close a ROM, [load a plugin](using-plugins.md), quit.
- **Emulation**: pause/resume, reset the console, run the plugin's action.
- **View**: show information about the loaded ROM (title, region, mapping mode, checksum…).

The game is paused while a menu is open, so nothing happens behind your back.

Next, learn the [controls](controls.md).
