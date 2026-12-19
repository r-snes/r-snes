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
use crate::rsnes::{RSnesCore, RSnesEmu};
use crate::save_state::SaveState;
use bus::constants::WRAM_SIZE;
use ppu::constants::{FRAMEBUFFER_HEIGHT, FRAMEBUFFER_WIDTH};
use std::error::Error;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::mem;
use std::ops::Range;
use std::path::Path;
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
        "Makes `run` print each change to LEN WRAM bytes from ADDR and who made it",
    ),
    ("unwatch", "Stops watching"),
    #[cfg(feature = "plugins")]
    ("action", "Runs the plugin's default action"),
    ("frame", "Prints the number of frames run"),
    ("help", "Prints this list"),
    ("quit", "Stops"),
];

/// How [`run_script`] talks to whoever sends the commands.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Prints a line holding a single `.` after each command's output, so a
    /// driving program knows when the command is done.
    pub end_markers: bool,
    /// Prints a `> ` prompt before reading each command, for a person
    /// typing them.
    pub prompt: bool,
}

/// Runs the commands of `script` (`-` for stdin) on `emu`, printing their
/// output to stdout.
///
/// Commands typed in a terminal get a prompt. Commands piped into stdin by
/// a program get a `.` line after their output, to know when they are done.
pub fn run(mut emu: RSnesEmu, script: &Path) -> Result<(), Box<dyn Error>> {
    let from_stdin = script.as_os_str() == "-";
    let options = Options {
        end_markers: from_stdin && !io::stdout().is_terminal(),
        prompt: from_stdin && io::stdin().is_terminal(),
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    let result = if from_stdin {
        if options.prompt {
            writeln!(out, "Type `help` for the list of commands, `quit` to stop.")?;
        }
        run_script(&mut emu, io::stdin().lock(), &mut out, options)
    } else {
        let file =
            fs::File::open(script).map_err(|e| format!("cannot open {}: {e}", script.display()))?;
        run_script(&mut emu, io::BufReader::new(file), &mut out, options)
    };

    #[cfg(feature = "plugins")]
    let exit = emu.plugin_mut().map(|plugin| plugin.run_exit());
    // A script error comes first: it may explain the plugin's.
    result?;
    #[cfg(feature = "plugins")]
    exit.transpose()?;
    Ok(())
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
        watch: None,
        instr: None,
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
    out.flush()
}

/// State kept between the commands of a script.
struct Runner<'a> {
    emu: &'a mut RSnesEmu,
    /// Frames run since the script started.
    frames: u64,
    /// Bytes written into WRAM at the start of every frame: offset, bytes.
    pins: Vec<(usize, Vec<u8>)>,
    /// WRAM offsets whose changes `run` prints.
    watch: Option<Range<usize>>,
    /// Address of the last instruction started: the one making a change.
    instr: Option<usize>,
}

impl Runner<'_> {
    /// Runs one command, already split into words.
    fn command(&mut self, words: &[&str], out: &mut impl Write) -> Result<(), Box<dyn Error>> {
        let args = &words[1..];
        match words[0] {
            "run" => {
                let [count] = exact(args)?;
                self.run(parse_count(count)?, out)?;
            }
            "press" => self.set_buttons(args, true)?,
            "release" => self.set_buttons(args, false)?,
            "peek" => {
                let [addr, len] = exact(args)?;
                let core = self.emu.core();
                let hex: Vec<String> = core.bus.wram.data[wram_range(addr, len)?]
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect();
                writeln!(out, "{}", hex.join(" "))?;
            }
            "poke" => {
                let (offset, bytes) = parse_write(args)?;
                self.write_wram(offset, &bytes)?;
            }
            "pin" => {
                let (offset, bytes) = parse_write(args)?;
                self.write_wram(offset, &bytes)?;
                self.pins.push((offset, bytes));
            }
            "unpin" => {
                let [] = exact(args)?;
                self.pins.clear();
            }
            "dump" => {
                let [addr, len, path] = exact(args)?;
                fs::write(path, &self.emu.core().bus.wram.data[wram_range(addr, len)?])?;
            }
            "shot" => {
                let [path] = exact(args)?;
                self.screenshot(path)?;
            }
            "save" => {
                let [path] = exact(args)?;
                fs::write(path, self.emu.save_state()?)?;
            }
            "load" => {
                let [path] = exact(args)?;
                self.emu.load_state(SaveState::decode(&fs::read(path)?)?)?;
            }
            "watch" => {
                let [addr, len] = exact(args)?;
                self.watch = Some(wram_range(addr, len)?);
            }
            "unwatch" => {
                let [] = exact(args)?;
                self.watch = None;
            }
            #[cfg(feature = "plugins")]
            "action" => {
                let [] = exact(args)?;
                self.emu.plugin_mut().ok_or("no plugin loaded")?.run_default()?;
            }
            "frame" => {
                let [] = exact(args)?;
                writeln!(out, "{}", self.frames)?;
            }
            "help" => {
                let [] = exact(args)?;
                print_help(out)?;
            }
            other => return Err(format!("unknown command `{other}`").into()),
        }
        Ok(())
    }

    /// Runs `count` frames. Pins are written at the start of each of them,
    /// and each change to the watched bytes is printed as soon as it happens.
    fn run(&mut self, count: u64, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
        for _ in 0..count {
            for (offset, bytes) in &self.pins {
                self.emu.core_mut().bus.wram.data[*offset..*offset + bytes.len()]
                    .copy_from_slice(bytes);
            }
            // Read after the pins, so their writes are not reported.
            let mut watched = self.watch.clone().map(|range| {
                let mut core = self.emu.core_mut();
                core.bus.wram.written = 0..0;
                let before = core.bus.wram.data[range.clone()].to_vec();
                (range, before)
            });

            let frame = self.emu.core().ppu.frame;
            while self.emu.core().ppu.frame == frame {
                {
                    let core = self.emu.core();
                    if core.cpu_master_cycles_to_wait == 0 && core.cpu.is_instr_start() {
                        self.instr = Some(usize::from(*core.cpu.addr_bus()));
                    }
                }
                cfg_select! {
                    feature = "plugins" => self.emu.update()?,
                    _ => self.emu.update(),
                }
                if let Some((range, before)) = &mut watched {
                    print_changes(&mut self.emu.core_mut(), range, before, self.instr, out)?;
                }
            }
            self.frames += 1;
        }
        Ok(())
    }

    fn set_buttons(&mut self, names: &[&str], pressed: bool) -> Result<(), String> {
        if names.is_empty() {
            return Err("missing argument 1".to_owned());
        }
        for name in names {
            if !pressed && name.eq_ignore_ascii_case("all") {
                self.emu.core_mut().joypads[0] = Default::default();
            } else {
                crate::set_button(self.emu, parse_button(name)?, pressed);
            }
        }
        Ok(())
    }

    fn write_wram(&mut self, offset: usize, bytes: &[u8]) -> Result<(), &'static str> {
        self.emu
            .core_mut()
            .bus
            .wram
            .data
            .get_mut(offset..offset + bytes.len())
            .ok_or("range goes past the end of WRAM")?
            .copy_from_slice(bytes);
        Ok(())
    }

    /// Writes the last complete frame as a PNG image, at the framebuffer
    /// size (512x448: every screen pixel is 2x2 pixels in most games).
    fn screenshot(&self, path: &str) -> Result<(), Box<dyn Error>> {
        let file = fs::File::create(path)?;
        let mut encoder = png::Encoder::new(
            io::BufWriter::new(file),
            FRAMEBUFFER_WIDTH as u32,
            FRAMEBUFFER_HEIGHT as u32,
        );
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&self.emu.core().ppu_renderer.presented()[..])?;
        Ok(())
    }
}

/// Prints each watched byte written since the last call and whose value
/// changed, with the PPU position and the instruction at `instr`, then
/// updates `before`.
///
/// Only the bytes [`Wram::write`](bus::wram::Wram::write) touched are
/// compared, so watching the whole WRAM costs no more than watching a byte.
fn print_changes(
    core: &mut RSnesCore,
    range: &Range<usize>,
    before: &mut [u8],
    instr: Option<usize>,
    out: &mut impl Write,
) -> io::Result<()> {
    let written = mem::take(&mut core.bus.wram.written);
    for offset in written.start.max(range.start)..written.end.min(range.end) {
        let old = &mut before[offset - range.start];
        let new = core.bus.wram.data[offset];
        if *old != new {
            // The instruction is unknown until one starts, e.g. after a `run`
            // that stopped in the middle of one.
            let pc = instr.map_or("??????".to_owned(), |pc| format!("{pc:06X}"));
            writeln!(
                out,
                "line {} dot {} pc {pc} {:06X} {old:02X} -> {new:02X}",
                core.ppu.scanline,
                core.ppu.dot(),
                (WRAM_FIRST_BANK << 16) + offset,
            )?;
            *old = new;
        }
    }
    Ok(())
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
         in banks 7E-7F (e.g. 7E0B70)."
    )?;
    write!(out, "Buttons:")?;
    for (name, _) in SnesButton::NAMES {
        write!(out, " {name}")?;
    }
    writeln!(out)
}

/// The arguments of a command taking exactly `N` of them.
fn exact<'a, const N: usize>(args: &[&'a str]) -> Result<[&'a str; N], String> {
    args.try_into().map_err(|_| {
        if args.len() < N {
            format!("missing argument {}", args.len() + 1)
        } else {
            "too many arguments".to_owned()
        }
    })
}

fn parse_count<T: FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("`{text}` is not a number"))
}

/// Parses a WRAM address (`7E0000`-`7FFFFF`) into a WRAM offset.
fn parse_addr(text: &str) -> Result<usize, String> {
    let addr =
        usize::from_str_radix(text, 16).map_err(|_| format!("`{text}` is not an address"))?;
    let offset = addr.wrapping_sub(WRAM_FIRST_BANK << 16);
    if offset >= WRAM_SIZE {
        return Err(format!("`{text}` is not in WRAM (7E0000-7FFFFF)"));
    }
    Ok(offset)
}

/// Parses `LEN` bytes from WRAM address `addr` into WRAM offsets.
fn wram_range(addr: &str, len: &str) -> Result<Range<usize>, String> {
    let offset = parse_addr(addr)?;
    match parse_count::<usize>(len)? {
        0 => Err("`0` is not a length".to_owned()),
        len => offset
            .checked_add(len)
            .filter(|&end| end <= WRAM_SIZE)
            .map(|end| offset..end)
            .ok_or_else(|| "range goes past the end of WRAM".to_owned()),
    }
}

/// Parses the `ADDR BYTE...` arguments of `poke` and `pin`.
fn parse_write(args: &[&str]) -> Result<(usize, Vec<u8>), String> {
    let [addr, _, ..] = args else {
        return Err(format!("missing argument {}", args.len() + 1));
    };
    let offset = parse_addr(addr)?;
    let bytes = args[1..]
        .iter()
        .map(|w| u8::from_str_radix(w, 16).map_err(|_| format!("`{w}` is not a byte")))
        .collect::<Result<_, _>>()?;
    Ok((offset, bytes))
}

fn parse_button(name: &str) -> Result<SnesButton, String> {
    SnesButton::NAMES
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|&(_, button)| button)
        .ok_or_else(|| format!("unknown button `{name}`"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save_state::test_utils::test_rom;
    use crate::test_utils::{make_rsnes, make_rsnes_from};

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
        run_on(RSnesEmu::new(make_rsnes()), script, options)
    }

    /// Runs `script` on `emu`, returns the output.
    fn run_on(mut emu: RSnesEmu, script: &str, options: Options) -> String {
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
        let mut emu = RSnesEmu::new(make_rsnes());
        let mut out = Vec::new();
        run_script(&mut emu, "press b start\n".as_bytes(), &mut out, MARKERS).unwrap();
        let both = SnesButton::B.mask() | SnesButton::Start.mask();
        assert_eq!(emu.core().joypads[0].bits(), both);

        run_script(&mut emu, "release start\n".as_bytes(), &mut out, MARKERS).unwrap();
        assert_eq!(emu.core().joypads[0].bits(), SnesButton::B.mask());

        run_script(&mut emu, "release ALL\n".as_bytes(), &mut out, MARKERS).unwrap();
        assert_eq!(emu.core().joypads[0].bits(), 0);
    }

    #[test]
    fn watch_prints_nothing_when_nothing_changes() {
        // The empty ROM never writes to bank 7F.
        assert_eq!(run("watch 7F0000 16\nrun 2\n"), ".\n.\n");
    }

    #[test]
    fn watch_prints_who_changed_a_byte_until_unwatch() {
        // The test ROM's NMI handler, at 00:8100, increments 7E0010 once a
        // frame. Writes made by `pin` and `poke` are not reported.
        let emu = RSnesEmu::new(make_rsnes_from(&test_rom()));
        let out = run_on(
            emu,
            "run 2\nwatch 7E0010 1\npin 7E0010 40\nrun 1\nunpin\npoke 7E0010 80\nrun 1\n\
             unwatch\nrun 1\n",
            MARKERS,
        );
        let changes: Vec<&str> = out.lines().filter(|l| l.starts_with("line")).collect();
        assert_eq!(changes.len(), 2, "{out}");
        assert!(changes[0].ends_with("pc 008100 7E0010 40 -> 41"), "{out}");
        assert!(changes[1].ends_with("pc 008100 7E0010 80 -> 81"), "{out}");
    }

    #[test]
    fn watching_the_whole_wram_reports_every_write() {
        // The test ROM's main loop increments 7E0000, and its NMI handler
        // 7E0010, every frame.
        let emu = RSnesEmu::new(make_rsnes_from(&test_rom()));
        let out = run_on(emu, "run 2\nwatch 7E0000 131072\nrun 1\n", MARKERS);
        assert!(out.contains(" 7E0000 "), "{out}");
        assert!(out.contains("pc 008100 7E0010 "), "{out}");
    }

    #[test]
    fn wrong_arguments_are_errors() {
        let out = run(
            "peek 7E0000 18446744073709551615\npeek 7FFFFF 2\nwatch 7E0000 0\npoke 7E0000\n\
             press\npress all\nrun 1 2\nframe 1\n",
        );
        assert_eq!(
            out,
            "error: range goes past the end of WRAM\n.\n\
             error: range goes past the end of WRAM\n.\n\
             error: `0` is not a length\n.\n\
             error: missing argument 2\n.\n\
             error: missing argument 1\n.\n\
             error: unknown button `all`\n.\n\
             error: too many arguments\n.\n\
             error: too many arguments\n.\n"
        );
    }

    #[test]
    fn dump_writes_the_bytes_to_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ram.bin");
        let out = run(&format!(
            "poke 7E0001 AB CD\ndump 7E0000 4 {}\n",
            path.display()
        ));
        assert_eq!(out, ".\n.\n");
        assert_eq!(fs::read(path).unwrap(), [0x00, 0xAB, 0xCD, 0x00]);
    }

    #[test]
    fn run_reads_a_script_file() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("script.txt");
        fs::write(&script, "run 1\n").unwrap();
        assert!(super::run(RSnesEmu::new(make_rsnes()), &script).is_ok());

        let missing = super::run(RSnesEmu::new(make_rsnes()), &dir.path().join("missing"));
        assert!(missing.unwrap_err().to_string().starts_with("cannot open"));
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
