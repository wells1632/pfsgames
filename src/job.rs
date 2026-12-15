//! One complete run: log in, scrape, write the file.
//! Both the text mode and the GUI call this, so they behave identically.

use crate::output::{self, OutputFormat};
use crate::sanitize::Snapshots;
use crate::scrape::{self, BoxError};

pub fn execute(
    email: &str,
    password: &str,
    format: OutputFormat,
    path: &str,
    snapshot_dir: Option<&str>,
    log: &mut dyn FnMut(String),
) -> Result<(), BoxError> {
    // Optional: keep sanitized copies of the pages we receive.
    let mut snapshots = match snapshot_dir {
        Some(dir) => Some(Snapshots::new(dir, &[email, password])?),
        None => None,
    };
    let result = scrape::run(email, password, snapshots.as_mut(), log);
    if let Some(s) = &snapshots {
        log(s.summary()); // also on failure: the page that failed is the useful one
    }
    let outcome = result?;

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
