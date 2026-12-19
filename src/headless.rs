//! Headless runner: drives the emulator from a text script, without any
//! window, audio or real-time pacing.
//!
//! Meant for tooling (automated tests, RAM research, bots) and for debugging
//! by hand: the script is read line by line, from a file or from stdin, so a
//! person or another program can also drive the emulator interactively.
//!
//! Every command's output can end with a line holding a single `.`, which
//! tells a driving program that the command is done (see [`Options`]).
//!
//! The commands are listed in [`COMMANDS`], printed by the `help` command,
//! and described in the "Headless mode" page of the book.

use crate::gui::SnesButton;
use crate::rsnes::RSnesEmu;
use crate::save_state::SaveState;
use ppu::constants::{FRAMEBUFFER_HEIGHT, FRAMEBUFFER_WIDTH};
use std::fs;
use std::io::{self, BufRead, Write};
use std::str::FromStr;

/// First WRAM bank: bank `7E` is WRAM offset 0.
const WRAM_FIRST_BANK: usize = 0x7E;

/// Every command with its usage and what it does, as printed by `help`.
///
/// Numbers are decimal, addresses and bytes are hexadecimal.
pub const COMMANDS: &[(&str, &str)] = &[
    ("run N", "Runs N frames"),
    ("press BUTTON...", "Holds buttons on pad 1"),
    (
        "release BUTTON...",
        "Releases buttons on pad 1 (`all` releases all)",
    ),
    ("peek ADDR LEN", "Prints LEN WRAM bytes from ADDR"),
    ("poke ADDR BYTE...", "Writes bytes into WRAM"),
    (
        "pin ADDR BYTE...",
        "Writes bytes into WRAM at the start of every frame",
    ),
    ("unpin", "Removes every pin"),
    (
        "dump ADDR LEN FILE",
        "Writes LEN WRAM bytes from ADDR to FILE",
    ),
    (
        "shot FILE",
        "Saves the last complete frame to FILE, as a 512x448 PNG image",
    ),
    ("save FILE", "Saves a save state to FILE"),
    ("load FILE", "Loads the save state in FILE"),
    (
        "watch ADDR LEN",
        "Runs one frame, printing each change to LEN WRAM bytes from ADDR and who made it",
    ),
    #[cfg(feature = "plugins")]
    ("action", "Runs the plugin's default action"),
    ("frame", "Prints the number of frames run"),
    ("help", "Prints this list"),
    ("quit", "Stops"),
];

/// How [`run_script`] talks to whoever sends the commands.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Prints a line holding a single `.` after each command's output, so a
    /// driving program knows when the command is done.
    pub end_markers: bool,
    /// Prints a `> ` prompt before reading each command, for a person
    /// typing them.
    pub prompt: bool,
}

/// Runs the commands read from `input`, writing their output to `out`.
///
/// A failing command prints an `error:` line and the script goes on, so an
/// interactive driver can recover from a typo.
pub fn run_script(
    emu: &mut RSnesEmu,
    input: impl BufRead,
    out: &mut impl Write,
    options: Options,
) -> io::Result<()> {
    let mut runner = Runner {
        emu,
        frames: 0,
        pins: Vec::new(),
    };

    let mut lines = input.lines();
    loop {
        if options.prompt {
            write!(out, "> ")?;
            out.flush()?;
        }
        let Some(line) = lines.next() else {
            break;
        };
        let line = line?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let words: Vec<&str> = line.split_whitespace().collect();
        if words[0] == "quit" {
            break;
        }
        if let Err(error) = runner.command(&words, out) {
            writeln!(out, "error: {error}")?;
        }
        if options.end_markers {
            writeln!(out, ".")?;
        }
        out.flush()?;
    }
    if options.prompt {
        // Ends the last prompt's line, e.g. after Ctrl+D.
        writeln!(out)?;
    }
    Ok(())
}

/// State kept between the commands of a script.
struct Runner<'a> {
    emu: &'a mut RSnesEmu,
    /// Frames run since the script started.
    frames: u64,
    /// Bytes written into WRAM at the start of every frame: offset, bytes.
    pins: Vec<(usize, Vec<u8>)>,
}

impl Runner<'_> {
    /// Runs one command, already split into words.
    fn command(&mut self, words: &[&str], out: &mut impl Write) -> Result<(), String> {
        let args = &words[1..];
        match words[0] {
            "run" => self.run(parse_count(arg(args, 0)?)?),
            "press" => self.set_buttons(args, true),
            "release" => self.set_buttons(args, false),
            "peek" => {
                let (offset, len) = (parse_addr(arg(args, 0)?)?, parse_count(arg(args, 1)?)?);
                let bytes = self.wram(offset, len)?;
                let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
                writeln!(out, "{}", hex.join(" ")).map_err(|e| e.to_string())
            }
            "poke" => {
                let offset = parse_addr(arg(args, 0)?)?;
                let bytes = parse_bytes(&args[1..])?;
                self.write_wram(offset, &bytes)
            }
            "pin" => {
                let offset = parse_addr(arg(args, 0)?)?;
                let bytes = parse_bytes(&args[1..])?;
                self.write_wram(offset, &bytes)?;
                self.pins.push((offset, bytes));
                Ok(())
            }
            "unpin" => {
                self.pins.clear();
                Ok(())
            }
            "dump" => {
                let (offset, len) = (parse_addr(arg(args, 0)?)?, parse_count(arg(args, 1)?)?);
                let bytes = self.wram(offset, len)?;
                fs::write(arg(args, 2)?, bytes).map_err(|e| e.to_string())
            }
            "shot" => self.screenshot(arg(args, 0)?),
            "save" => {
                let bytes = self.emu.save_state().map_err(|e| e.to_string())?;
                fs::write(arg(args, 0)?, bytes).map_err(|e| e.to_string())
            }
            "load" => {
                let bytes = fs::read(arg(args, 0)?).map_err(|e| e.to_string())?;
                let state = SaveState::decode(&bytes).map_err(|e| e.to_string())?;
                self.emu.load_state(state).map_err(|e| e.to_string())
            }
            "watch" => {
                let (offset, len) = (parse_addr(arg(args, 0)?)?, parse_count(arg(args, 1)?)?);
                self.watch(offset, len, out)
            }
            #[cfg(feature = "plugins")]
            "action" => match self.emu.plugin_mut() {
                Some(plugin) => plugin.run_default().map_err(|e| e.to_string()),
                None => Err("no plugin loaded".to_owned()),
            },
            "frame" => writeln!(out, "{}", self.frames).map_err(|e| e.to_string()),
            "help" => print_help(out).map_err(|e| e.to_string()),
            other => Err(format!("unknown command `{other}`")),
        }
    }

    /// Runs `count` frames. Pins are written at the start of each of them.
    fn run(&mut self, count: u64) -> Result<(), String> {
        for _ in 0..count {
            for (offset, bytes) in &self.pins {
                self.emu.core_mut().bus.wram.data[*offset..*offset + bytes.len()]
                    .copy_from_slice(bytes);
            }

            let frame = self.emu.core().ppu.frame;
            while self.emu.core().ppu.frame == frame {
                cfg_select! {
                    feature = "plugins" => self.emu.update().map_err(|e| e.to_string())?,
                    _ => self.emu.update(),
                }
            }
            self.frames += 1;
        }
        Ok(())
    }

    /// Runs one frame, printing each change to the watched WRAM bytes as
    /// soon as it happens.
    fn watch(&mut self, offset: usize, len: usize, out: &mut impl Write) -> Result<(), String> {
        let mut before = self.wram(offset, len)?;
        // Address of the instruction being run: the one making the change.
        let mut instr = 0;

        let frame = self.emu.core().ppu.frame;
        while self.emu.core().ppu.frame == frame {
            {
                let core = self.emu.core();
                if core.cpu_master_cycles_to_wait == 0 && core.cpu.is_instr_start() {
                    instr = usize::from(*core.cpu.addr_bus());
                }
            }
            cfg_select! {
                feature = "plugins" => self.emu.update().map_err(|e| e.to_string())?,
                _ => self.emu.update(),
            }

            let core = self.emu.core();
            let now = &core.bus.wram.data[offset..offset + len];
            for (i, (old, new)) in before.iter().zip(now).enumerate() {
                if old != new {
                    writeln!(
                        out,
                        "line {} dot {} pc {instr:06X} +{i:X} {old:02X} -> {new:02X}",
                        core.ppu.scanline,
                        core.ppu.dot(),
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
            before.copy_from_slice(now);
        }
        self.frames += 1;
        Ok(())
    }

    fn set_buttons(&mut self, names: &[&str], pressed: bool) -> Result<(), String> {
        for name in names {
            if *name == "all" {
                self.emu.core_mut().joypads[0] = Default::default();
                continue;
            }
            let button = parse_button(name)?;
            self.emu.core_mut().joypads[0].set(button, pressed);
        }
        Ok(())
    }

    fn wram(&self, offset: usize, len: usize) -> Result<Vec<u8>, String> {
        let core = self.emu.core();
        core.bus
            .wram
            .data
            .get(offset..offset + len)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| "range goes past the end of WRAM".to_owned())
    }

    fn write_wram(&mut self, offset: usize, bytes: &[u8]) -> Result<(), String> {
        let mut core = self.emu.core_mut();
        core.bus
            .wram
            .data
            .get_mut(offset..offset + bytes.len())
            .ok_or_else(|| "range goes past the end of WRAM".to_owned())?
            .copy_from_slice(bytes);
        Ok(())
    }

    /// Writes the last complete frame as a PNG image, at the framebuffer
    /// size (512x448: every screen pixel is 2x2 pixels in most games).
    fn screenshot(&self, path: &str) -> Result<(), String> {
        let core = self.emu.core();
        let file = fs::File::create(path).map_err(|e| e.to_string())?;
        let mut encoder = png::Encoder::new(
            io::BufWriter::new(file),
            FRAMEBUFFER_WIDTH as u32,
            FRAMEBUFFER_HEIGHT as u32,
        );
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer
            .write_image_data(&core.ppu_renderer.presented()[..])
            .map_err(|e| e.to_string())
    }
}

/// Prints [`COMMANDS`], aligned in two columns.
fn print_help(out: &mut impl Write) -> io::Result<()> {
    let width = COMMANDS.iter().map(|(usage, _)| usage.len()).max().unwrap_or(0);
    for (usage, effect) in COMMANDS {
        writeln!(out, "  {usage:width$}  {effect}")?;
    }
    writeln!(
        out,
        "Numbers are decimal, addresses and bytes hexadecimal. WRAM addresses are \
         in banks 7E-7F (e.g. 7E0B70).\nButtons: a b x y l r up down left right start select."
    )
}

fn arg<'a>(args: &[&'a str], index: usize) -> Result<&'a str, String> {
    args.get(index)
        .copied()
        .ok_or_else(|| format!("missing argument {}", index + 1))
}

fn parse_count<T: FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("`{text}` is not a number"))
}

/// Parses a WRAM address (`7E0000`-`7FFFFF`) into a WRAM offset.
fn parse_addr(text: &str) -> Result<usize, String> {
    let addr =
        usize::from_str_radix(text, 16).map_err(|_| format!("`{text}` is not an address"))?;
    let offset = addr.wrapping_sub(WRAM_FIRST_BANK << 16);
    if offset >= 0x20000 {
        return Err(format!("`{text}` is not in WRAM (7E0000-7FFFFF)"));
    }
    Ok(offset)
}

fn parse_bytes(words: &[&str]) -> Result<Vec<u8>, String> {
    words
        .iter()
        .map(|w| u8::from_str_radix(w, 16).map_err(|_| format!("`{w}` is not a byte")))
        .collect()
}

fn parse_button(name: &str) -> Result<SnesButton, String> {
    Ok(match name.to_ascii_lowercase().as_str() {
        "a" => SnesButton::A,
        "b" => SnesButton::B,
        "x" => SnesButton::X,
        "y" => SnesButton::Y,
        "l" => SnesButton::L,
        "r" => SnesButton::R,
        "up" => SnesButton::Up,
        "down" => SnesButton::Down,
        "left" => SnesButton::Left,
        "right" => SnesButton::Right,
        "start" => SnesButton::Start,
        "select" => SnesButton::Select,
        _ => return Err(format!("unknown button `{name}`")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::make_rsnes;

    /// Options of a program driving the runner.
    const MARKERS: Options = Options {
        end_markers: true,
        prompt: false,
    };

    /// Runs `script` on a console running an empty ROM, returns the output.
    fn run(script: &str) -> String {
        run_with(script, MARKERS)
    }

    /// Same as [`run`], with the given options.
    fn run_with(script: &str, options: Options) -> String {
        cfg_select! {
            feature = "plugins" => {
                let mut emu = RSnesEmu::new_with_plugin(make_rsnes(), None).unwrap();
            }
            _ => {
                let mut emu = RSnesEmu::new(make_rsnes());
            }
        }
        let mut out = Vec::new();
        run_script(&mut emu, script.as_bytes(), &mut out, options).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn poke_then_peek_reads_the_bytes_back() {
        let out = run("poke 7E1234 AB CD\npeek 7E1233 4\npoke 7F0000 01\npeek 7F0000 1\n");
        assert_eq!(out, ".\n00 AB CD 00\n.\n.\n01\n.\n");
    }

    #[test]
    fn run_counts_frames() {
        assert_eq!(run("run 2\nframe\n"), ".\n2\n.\n");
    }

    #[test]
    fn pins_are_written_back_every_frame() {
        let out = run(
            "pin 7F0010 42\npoke 7F0010 00\nrun 1\npeek 7F0010 1\nunpin\npoke 7F0010 00\nrun 1\npeek 7F0010 1\n",
        );
        assert_eq!(out, ".\n.\n.\n42\n.\n.\n.\n.\n00\n.\n");
    }

    #[test]
    fn errors_are_reported_and_the_script_goes_on() {
        let out = run("jump\npeek 7D0000 1\npress z\nrun\npeek 7E0000 1\n");
        assert_eq!(
            out,
            "error: unknown command `jump`\n.\n\
             error: `7D0000` is not in WRAM (7E0000-7FFFFF)\n.\n\
             error: unknown button `z`\n.\n\
             error: missing argument 1\n.\n\
             00\n.\n"
        );
    }

    #[test]
    fn quit_stops_the_script_and_comments_are_skipped() {
        assert_eq!(run("# comment\n\nframe\nquit\nframe\n"), "0\n.\n");
    }

    #[test]
    fn press_and_release_drive_pad_one() {
        cfg_select! {
            feature = "plugins" => {
                let mut emu = RSnesEmu::new_with_plugin(make_rsnes(), None).unwrap();
            }
            _ => {
                let mut emu = RSnesEmu::new(make_rsnes());
            }
        }
        let mut out = Vec::new();
        run_script(&mut emu, "press b start\n".as_bytes(), &mut out, MARKERS).unwrap();
        let both = SnesButton::B.mask() | SnesButton::Start.mask();
        assert_eq!(emu.core().joypads[0].bits(), both);

        run_script(&mut emu, "release start\n".as_bytes(), &mut out, MARKERS).unwrap();
        assert_eq!(emu.core().joypads[0].bits(), SnesButton::B.mask());

        run_script(&mut emu, "release all\n".as_bytes(), &mut out, MARKERS).unwrap();
        assert_eq!(emu.core().joypads[0].bits(), 0);
    }

    #[test]
    fn watch_prints_nothing_when_nothing_changes() {
        // The empty ROM never writes to bank 7F.
        assert_eq!(run("watch 7F0000 16\n"), ".\n");
    }

    #[test]
    fn save_then_load_restores_the_ram() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let state = state.display();
        let out = run(&format!(
            "poke 7E0100 11\nsave {state}\npoke 7E0100 22\nload {state}\npeek 7E0100 1\n"
        ));
        assert_eq!(out, ".\n.\n.\n.\n11\n.\n");
    }

    #[test]
    fn people_get_a_prompt_and_no_end_markers() {
        let options = Options {
            end_markers: false,
            prompt: true,
        };
        assert_eq!(run_with("run 1\nframe\n", options), "> > 1\n> \n");
    }

    #[test]
    fn help_lists_every_command() {
        let out = run("help\n");
        for (usage, _) in COMMANDS {
            assert!(out.contains(usage), "`{usage}` is missing from:\n{out}");
        }
    }

    #[test]
    fn shot_writes_a_png_of_the_screen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shot.png");
        assert_eq!(run(&format!("run 1\nshot {}\n", path.display())), ".\n.\n");

        let decoder = png::Decoder::new(io::BufReader::new(fs::File::open(&path).unwrap()));
        let info = decoder.read_info().unwrap().info().clone();
        assert_eq!(
            (info.width, info.height),
            (FRAMEBUFFER_WIDTH as u32, FRAMEBUFFER_HEIGHT as u32)
        );
        assert_eq!(info.color_type, png::ColorType::Rgb);
    }
}
