//! PFS Game History Downloader: one program, two ways to run it.
//!
//!   pfsgames            -> opens the window (GUI)
//!   pfsgames --tui      -> asks questions in the terminal (text mode)

mod dates;
#[cfg(feature = "gui")]
mod gui;
mod job;
mod output;
mod sanitize;
mod scrape;
mod tui;

use output::OutputFormat;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Gui,
    Tui,
}

struct Args {
    mode: Option<Mode>,
    format: Option<OutputFormat>,
    output: Option<String>,
    save_pages: Option<String>,
    sanitize: Option<String>,
}

const HELP: &str = "\
PFS Game History Downloader

USAGE:
    pfsgames [MODE] [OPTIONS]

MODE:
    --gui              Open the window (default when built with the GUI)
    --tui, --cli       Run in the terminal with simple prompts

OPTIONS:
    --format <csv|xlsx>   Output format (skips the format prompt)
    -o, --output <path>   Output file (default in text mode: sessions.<ext>)
    --save-pages <dir>    Also save SANITIZED copies of every page received into <dir>
                          (names, IDs, e-mails, tokens and dates are scrambled)
    --sanitize <file>     Make an already-saved page safe to share: writes
                          <file>.sanitized.html next to it, then exits
    -h, --help            Show this help
    -V, --version         Show the version

Giving --format or --output without a mode selects text mode.
Your password is never accepted on the command line; it is always prompted for.
";

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        mode: None,
        format: None,
        output: None,
        save_pages: None,
        sanitize: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--gui" => args.mode = Some(Mode::Gui),
            "--tui" | "--cli" => args.mode = Some(Mode::Tui),
            "--format" => {
                let v = it.next().ok_or("--format needs a value (csv or xlsx)")?;
                args.format = Some(
                    OutputFormat::parse(&v)
                        .ok_or_else(|| format!("Unknown format '{}'. Use csv or xlsx.", v))?,
                );
            }
            "-o" | "--output" => {
                args.output = Some(it.next().ok_or("--output needs a file path")?);
            }
            "--save-pages" => {
                args.save_pages = Some(it.next().ok_or("--save-pages needs a folder")?);
            }
            "--sanitize" => {
                args.sanitize = Some(it.next().ok_or("--sanitize needs a file")?);
            }
            "-h" | "--help" => {
                print!("{}", HELP);
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("pfsgames {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => return Err(format!("Unknown option '{}'. Try --help.", other)),
        }
    }
    Ok(args)
}

/// When the exe is double-clicked, Windows opens a console window we don't want
/// behind the GUI. If we are the only process on the console, detach from it;
/// if we were started from an existing terminal, leave that terminal alone.
#[cfg(all(windows, feature = "gui"))]
fn hide_console_if_ours() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    unsafe {
        let mut pids = [0u32; 4];
        if GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) <= 1 {
            FreeConsole();
        }
    }
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("{}", msg);
            std::process::exit(2);
        }
    };

    if let Some(file) = &args.sanitize {
        match sanitize::sanitize_file(file) {
            Ok(out) => {
                println!("Wrote {}", out.display());
                println!("Best effort only: skim it before sharing.");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("Could not sanitize '{}': {}", file, e);
                std::process::exit(1);
            }
        }
    }

    let default_mode = if cfg!(feature = "gui") {
        Mode::Gui
    } else {
        Mode::Tui
    };
    let mode = args
        .mode
        .unwrap_or(if args.format.is_some() || args.output.is_some() {
            Mode::Tui
        } else {
            default_mode
        });

    match mode {
        Mode::Tui => {
            let code = tui::run(tui::Options {
                format: args.format,
                output: args.output,
                save_pages: args.save_pages,
            });
            std::process::exit(code);
        }
        Mode::Gui => {
            #[cfg(feature = "gui")]
            {
                #[cfg(windows)]
                hide_console_if_ours();
                if let Err(e) = gui::run(args.format, args.output, args.save_pages) {
                    eprintln!("Could not start the window: {}", e);
                    std::process::exit(1);
                }
            }
            #[cfg(not(feature = "gui"))]
            {
                eprintln!(
                    "This build has no GUI. Use --tui, or rebuild with the default features."
                );
                std::process::exit(2);
            }
        }
    }
}
