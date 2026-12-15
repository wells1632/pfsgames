# PFS Game History Downloader
This is a Rust package that will accept a Paizo username and password for the old website (not to be confused with the new Store website where actual financial information could be attained), login to
that website, then navigates to the Organized Play section of the site and downloads all of the session information for the account, dumping all of that information into a CSV or XLS file.

This should be useful for those that want to pull their data and organize it in an offline and more usable environment.

This is an unofficial tool, not affiliated with Paizo. It is meant for downloading **your own** account's data.

## Download (Windows)
Download `pfsgames-windows-x64.zip` from the [Releases page](https://github.com/wells1632/pfsgames/releases), unzip it, and double-click `pfsgames.exe`.

- **Tested on Windows 11 only.**
- **The program is not code-signed.** Windows SmartScreen may say "Windows protected your PC" or "unrecognized app". Choose **More info**, then **Run anyway**. Managed computers (for example at a school or company) may block it altogether.
- To check that the download is intact, compare the SHA-256 hash of the zip with the `.sha256` file on the release page: `Get-FileHash pfsgames-windows-x64.zip`.
- The full source is in this repository, so you can read it or build it yourself (see below).

## Requirements (to build it yourself)
- A current stable [Rust toolchain](https://rustup.rs) (the project uses Rust edition 2024, so 1.85 or newer; developed on 1.99).
- Windows is the main target. The text mode should work elsewhere, but only Windows is tested.

## Running it
One program, two modes:

```powershell
cargo run --release                    # opens the window (GUI)
cargo run --release -- --tui           # asks questions in the terminal
cargo run --release -- --format xlsx -o my-sessions.xlsx   # terminal, skipping prompts
cargo run --release --no-default-features -- --tui         # smaller build with no GUI
cargo run --release -- --tui --save-pages pfs-snapshots    # also keep sanitized copies of the pages received
cargo run --release -- --sanitize debug_post_login.html    # make a saved page safe to share
```

`cargo build --release` produces `target\release\pfsgames.exe`, which you can copy anywhere and run directly. Double-clicking it opens the window; run it from a terminal with `--help` to see all options.

Your password is never taken on the command line; you are always prompted for it.

## What it creates
| File | When | Contents |
|---|---|---|
| `sessions.csv` (or the path you choose) | CSV output | One row per game session. |
| `sessions.xlsx` (or the path you choose) | Excel output | A **Sessions** sheet, plus a **Characters** sheet with one row per character and one numeric column per faction (Fame and Total Reputation first). |
| `debug_post_login.html`, `debug_page_N.html` | Only if something goes wrong | The page the program could not understand, saved **as received** (it contains your real data). Run it through `--sanitize` before sharing it. |
| `pfs-snapshots/NN_*.html` (or the folder you choose) | Only with `--save-pages` | Sanitized copies of every page received (see below). |

In the Sessions data, GM rows that only show a bare player number get the full character ID filled in when the character name matches one of your characters.

## Privacy and safety
- Your email and password are sent **only to paizo.com**, to log in. They are not saved anywhere by this program.
- The output files and the `debug_*.html` pages contain **your real account data** (name, player and character IDs, game history). Do not share or commit them. The repository's `.gitignore` already excludes the usual names.
- `--save-pages <folder>` keeps **sanitized** copies of the pages received (handy for debugging and for test fixtures); the raw page is never written. `--sanitize <file>` does the same for a page you already saved. Sanitizing:
  - replaces names and other free text with `Name1`, `Name2`, ... (the same name always gets the same replacement, so related rows still line up);
  - replaces long numbers (player and character IDs) with other numbers of the same length, e-mail addresses with `userN@example.invalid`, and long opaque tokens (session IDs in links, hidden form values) with `tokN`;
  - moves dates back by a whole number of weeks, so weekdays stay correct;
  - removes scripts, styles and comments, and keeps the page structure and the words the scraper depends on.

  It is **best effort**: skim a snapshot before you share it or commit it anywhere. Your email address and password are additionally searched for and blanked out of every snapshot.
- The program pauses briefly between page requests to keep the load on the Paizo website low.

## Development
```powershell
cargo test                                  # unit tests
cargo fmt --check                           # formatting
cargo clippy --all-targets -- -D warnings   # lints
```
GitHub runs these same checks on every push (`.github/workflows/ci.yml`).

Source layout (`src/`):
- `main.rs` — command-line options and choosing GUI or text mode
- `scrape.rs` — logging in, reading sessions and characters
- `output.rs` — CSV and Excel writers
- `dates.rs` — date cleanup
- `sanitize.rs` — making saved pages safe to share (`--save-pages`, `--sanitize`)
- `job.rs` — one full run, shared by both modes
- `tui.rs` / `gui.rs` — the text mode and the window

The older separate programs (`cli/` and `win/`) were removed after being merged; they remain in the git history, for example at the v0.2.0 tag.

## Updates
- Merged the command-line and Windows versions into a single program with a GUI mode and a text mode.
- Dates are now written as `yyyy-mm-dd` in CSV (sorts correctly) and as real Excel dates in .xlsx (still shown as `03-Oct-26`).
- CSV files open correctly in Excel with accented names (UTF-8 marker added).
- Window: Enter in the password box starts the run, Tab / Shift+Tab move between fields, and the file extension follows the chosen format.
- A short pause between page requests keeps the load on the Paizo website low.
- Added automatic checks (formatting, lints, tests) on GitHub.
- New `--save-pages <folder>` and `--sanitize <file>` options for saving pages with personal data scrambled.
- 12 October 2026:
    - Now will ask if you want to have CSV or XLS output
    - Cleaned up the output to eliminate blank lines and other artifacts
