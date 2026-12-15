//! Text (terminal) mode: simple prompts, progress lines on stdout.

use crate::job;
use crate::output::OutputFormat;
use crate::scrape::BoxError;
use std::io::{self, Write};

/// Values that may be supplied on the command line to skip a prompt.
#[derive(Default)]
pub struct Options {
    pub format: Option<OutputFormat>,
    pub output: Option<String>,
    /// Folder for sanitized copies of the pages received (optional).
    pub save_pages: Option<String>,
}

/// Runs text mode and returns the process exit code.
pub fn run(opts: Options) -> i32 {
    match run_inner(opts) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Error: {}", e);
            1
        }
    }
}

fn run_inner(opts: Options) -> Result<(), BoxError> {
    let format = match opts.format {
        Some(f) => f,
        None => {
            print!("Output format [csv/xlsx] (default: csv): ");
            io::stdout().flush()?;
            let mut input = String::new();
            io::stdin().read_line(&mut input)?;
            OutputFormat::parse(&input).unwrap_or(OutputFormat::Csv)
        }
    };

    print!("Email: ");
    io::stdout().flush()?;
    let mut email = String::new();
    io::stdin().read_line(&mut email)?;
    let email = email.trim().to_string();
    let password = rpassword::prompt_password("Password: ")?;

    if email.is_empty() || password.is_empty() {
        return Err("Email and password are both required.".into());
    }

    let path = opts
        .output
        .unwrap_or_else(|| format!("sessions.{}", format.extension()));

    job::execute(
        &email,
        &password,
        format,
        &path,
        opts.save_pages.as_deref(),
        &mut |msg| println!("{}", msg),
    )
}
