//! One complete run: log in, scrape, write the file.
//! Both the text mode and the GUI call this, so they behave identically.

use crate::output::{self, OutputFormat};
use crate::scrape::{self, BoxError};

pub fn execute(
    email: &str,
    password: &str,
    format: OutputFormat,
    path: &str,
    log: &mut dyn FnMut(String),
) -> Result<(), BoxError> {
    let outcome = scrape::run(email, password, log)?;

    log(format!("Writing {}...", format));
    output::write(
        format,
        path,
        &scrape::HEADERS,
        &outcome.rows,
        &outcome.characters,
    )?;

    log(format!(
        "Saved to {} ({} session rows, {} characters, {} HTTP requests)",
        path,
        outcome.rows.len(),
        outcome.characters.len(),
        outcome.requests
    ));
    Ok(())
}
