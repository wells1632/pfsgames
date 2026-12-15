# PFS Game History Downloader
This is a Rust package that will accept a Paizo username and password for the old website (not to be confused with the new Store website where actual financial information could be attained), login to
that website, then navigates to the Organized Play section of the site and downloads all of the session information for the account, dumping all of that information into a CSV or XLS file.

This should be useful for those that want to pull their data and organize it in an offline and more usable environment.

## Running it
One program, two modes:

```powershell
cargo run --release                    # opens the window (GUI)
cargo run --release -- --tui           # asks questions in the terminal
cargo run --release -- --format xlsx -o my-sessions.xlsx   # terminal, skipping prompts
cargo run --release --no-default-features -- --tui         # smaller build with no GUI
```

Your password is never taken on the command line; you are always prompted for it.
The Excel (.xlsx) output has a second "Characters" sheet; CSV contains sessions only.

The older separate programs are still in `cli/` and `win/` for reference and can be removed once the merged one is trusted.

## Updates
- Merged the command-line and Windows versions into a single program with a GUI mode and a text mode.
- Dates are now written as `yyyy-mm-dd` in CSV (sorts correctly) and as real Excel dates in .xlsx (still shown as `03-Oct-26`).
- CSV files open correctly in Excel with accented names (UTF-8 marker added).
- Window: Enter in the password box starts the run, Tab / Shift+Tab move between fields, and the file extension follows the chosen format.
- A short pause between page requests keeps the load on the Paizo website low.
- 12 October 2026:
    - Now will ask if you want to have CSV or XLS output
    - Cleaned up the output to eliminate blank lines and other artifacts
