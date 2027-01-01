# Headless mode

The headless mode runs the emulator **without a window, sound or speed limit**, driven by text commands. It is a tool for debugging and testing: reproduce a bug with a script anyone can run, look at the console's memory, find which code writes to an address, or let another program play.

## Building and starting it

The headless mode is behind the `headless` cargo feature:

```sh
cargo build --release --features headless
```

Then start R-SNES with a ROM and `--headless`, followed by a script file, or `-` to type commands yourself:

```sh
# type commands in the terminal
target/release/r-snes game.sfc --headless -

# run the commands of a file
target/release/r-snes game.sfc --headless script.txt
```

With `--load-plugin-noconfirm plugin.lua`, the plugin runs too, and the `action` command runs its default action (in builds with the `plugins` feature, on by default).

## Typing commands

When you type commands in a terminal, R-SNES shows a `>` prompt and prints each command's result:

```text
$ r-snes game.sfc --headless -
Type `help` for the list of commands, `quit` to stop.
> run 600
> frame
600
> peek 7E0054 2
00 01
> shot title.png
> quit
```

Nothing runs between commands: the console only moves forward on `run`. Since there is no window, use `shot` to see the screen.

## Commands

Numbers are decimal; addresses and bytes are hexadecimal. Addresses are WRAM addresses, in banks `7E` and `7F` (`7E0000` to `7FFFFF`). `help` prints this list.

| Command | Effect |
| :------ | :----- |
| `run N` | Runs `N` frames |
| `press BUTTON...` | Holds buttons on pad 1 |
| `release BUTTON...` | Releases buttons on pad 1 (`all` releases all) |
| `peek ADDR LEN` | Prints `LEN` WRAM bytes from `ADDR` |
| `poke ADDR BYTE...` | Writes bytes into WRAM |
| `pin ADDR BYTE...` | Writes bytes into WRAM at the start of every frame |
| `unpin` | Removes every pin |
| `dump ADDR LEN FILE` | Writes `LEN` WRAM bytes from `ADDR` to `FILE` |
| `shot FILE` | Saves the last complete frame to `FILE`, as a 512x448 PNG image |
| `save FILE` / `load FILE` | Saves or loads a save state |
| `watch ADDR LEN` | Makes `run` print every change to `LEN` WRAM bytes from `ADDR` |
| `unwatch` | Stops watching |
| `action` | Runs the plugin's default action |
| `frame` | Prints the number of frames run |
| `help` | Prints the list of commands |
| `quit` | Stops |

Buttons are `a b x y l r up down left right start select`. Empty lines and lines starting with `#` are ignored, so scripts can have comments. A wrong command prints an `error:` line and the next commands still run.

### Finding who writes an address

After `watch`, each `run` prints one line per change to the watched bytes, with the scanline and dot where it happened, the address of the instruction that made it, the address of the byte, and the old and new values:

```text
> watch 7E0B70 2
> run 1
line 63 dot 165 pc 009765 7E0B70 B5 -> BD
```

Here, the instruction at `00:9765` changed the byte at `7E0B70` from `B5` to `BD` while the PPU was drawing line 63. A write made by DMA shows the address of the last instruction the CPU ran, and a write made before any instruction started shows `??????`. Writes made by `poke`, `pin` and `load` are not reported. `watch` again replaces the watched bytes, and `unwatch` stops watching.

## Scripts

A script is the same commands in a file. For example, this one goes through a game's title screen and saves a screenshot:

```text
# wait for the title screen
run 600
shot title.png
# press Start for a few frames
press start
run 5
release all
run 120
shot menu.png
```

## Driving it from another program

A program can start R-SNES with `--headless -`, write commands to its standard input and read the results from its standard output. When its output isn't a terminal, R-SNES prints a line holding a single `.` after each command's output, so the program knows the command is done:

```text
peek 7E0054 2   →   00 01
                    .
```

There is no prompt in that case.
