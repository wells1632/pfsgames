//! File writers: CSV and Excel (.xlsx).

use crate::dates;
use crate::scrape::{BoxError, CharacterInfo};
use rust_xlsxwriter::{Color, ExcelDateTime, Format, FormatBorder, Workbook};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufWriter, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Csv,
    Xlsx,
}

impl OutputFormat {
    #[cfg(feature = "gui")]
    pub const ALL: [OutputFormat; 2] = [OutputFormat::Csv, OutputFormat::Xlsx];

    pub fn extension(self) -> &'static str {
        match self {
            OutputFormat::Csv => "csv",
            OutputFormat::Xlsx => "xlsx",
        }
    }

    /// Parse "csv" / "xlsx" (any case). Returns None for anything else.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "csv" => Some(OutputFormat::Csv),
            "xlsx" | "xls" | "excel" => Some(OutputFormat::Xlsx),
            _ => None,
        }
    }
}

impl std::fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OutputFormat::Csv => write!(f, "CSV"),
            OutputFormat::Xlsx => write!(f, "Excel (.xlsx)"),
        }
    }
}

/// Write the scraped data in the chosen format.
/// CSV holds sessions only; XLSX also gets a second "Characters" sheet.
pub fn write(
    format: OutputFormat,
    path: &str,
    headers: &[&str],
    rows: &[Vec<String>],
    characters: &[CharacterInfo],
) -> Result<(), BoxError> {
    match format {
        OutputFormat::Csv => write_csv(headers, rows, path),
        OutputFormat::Xlsx => write_xlsx(headers, rows, characters, path),
    }
}

fn write_csv(headers: &[&str], rows: &[Vec<String>], path: &str) -> Result<(), BoxError> {
    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    // UTF-8 byte-order mark: without it Excel misreads accented characters.
    writer.write_all(&[0xEF, 0xBB, 0xBF])?;

    let csv_header: Vec<String> = headers.iter().map(|h| format!("\"{}\"", h)).collect();
    writeln!(writer, "{}", csv_header.join(","))?;

    for row in rows {
        let csv_cells: Vec<String> = row
            .iter()
            .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
            .collect();
        writeln!(writer, "{}", csv_cells.join(","))?;
    }

    writer.flush()?;
    Ok(())
}

fn write_xlsx(
    headers: &[&str],
    rows: &[Vec<String>],
    characters: &[CharacterInfo],
    path: &str,
) -> Result<(), BoxError> {
    let mut workbook = Workbook::new();

    // Header format: bold white text on a dark blue background
    let header_format = Format::new()
        .set_bold()
        .set_font_color(Color::White)
        .set_background_color(Color::RGB(0x1F497D))
        .set_border_bottom(FormatBorder::Thin);

    // Dates are written as real Excel dates, shown like 2026-10-03.
    let date_format = Format::new().set_num_format("dd-mmm-yy");

    // ---- Sheet 1: Sessions ----
    let sheet = workbook.add_worksheet();
    sheet.set_name("Sessions")?;

    for (col, name) in headers.iter().enumerate() {
        sheet.write_with_format(0, col as u16, *name, &header_format)?;
    }

    // Freeze the header row so it stays visible when scrolling
    sheet.set_freeze_panes(1, 0)?;

    for (row_idx, row) in rows.iter().enumerate() {
        let xlsx_row = (row_idx + 1) as u32;
        for (col_idx, cell) in row.iter().enumerate() {
            // Column 0 is the date: write a real date cell when it parses.
            let iso_date = if col_idx == 0 {
                dates::parse_iso(cell)
            } else {
                None
            };
            if let Some((y, m, d)) = iso_date {
                let date = ExcelDateTime::from_ymd(y, m, d)?;
                sheet.write_with_format(xlsx_row, 0, &date, &date_format)?;
                continue;
            }
            sheet.write(xlsx_row, col_idx as u16, cell.as_str())?;
        }
    }

    let col_max_widths = [12u16, 20, 55, 45, 10, 30, 8, 14, 25, 18, 14, 20];
    for (col, w) in col_max_widths.iter().enumerate() {
        sheet.set_column_width(col as u16, *w as f64)?;
    }

    // ---- Sheet 2: Characters ----
    //   A: Character #, B: Game Version, C: Name, then one column per faction:
    //   Fame and Total Reputation first (when present), then the rest A-Z.
    let mut other_factions: BTreeSet<String> = BTreeSet::new();
    for ch in characters {
        for (faction_name, _) in &ch.factions {
            if faction_name != "Fame" && faction_name != "Total Reputation" {
                other_factions.insert(faction_name.clone());
            }
        }
    }
    let has = |label: &str| {
        characters
            .iter()
            .any(|c| c.factions.iter().any(|(f, _)| f == label))
    };
    let mut faction_columns: Vec<String> = Vec::new();
    if has("Fame") {
        faction_columns.push("Fame".to_string());
    }
    if has("Total Reputation") {
        faction_columns.push("Total Reputation".to_string());
    }
    faction_columns.extend(other_factions);

    let char_sheet = workbook.add_worksheet();
    char_sheet.set_name("Characters")?;

    char_sheet.write_with_format(0, 0, "Character #", &header_format)?;
    char_sheet.write_with_format(0, 1, "Game Version", &header_format)?;
    char_sheet.write_with_format(0, 2, "Name", &header_format)?;
    for (i, faction_name) in faction_columns.iter().enumerate() {
        char_sheet.write_with_format(0, (3 + i) as u16, faction_name.as_str(), &header_format)?;
    }
    char_sheet.set_freeze_panes(1, 0)?;

    for (row_idx, ch) in characters.iter().enumerate() {
        let xlsx_row = (row_idx + 1) as u32;
        char_sheet.write(xlsx_row, 0, ch.number.as_str())?;
        char_sheet.write(xlsx_row, 1, ch.game_version.as_str())?;
        char_sheet.write(xlsx_row, 2, ch.name.as_str())?;

        for (i, faction_name) in faction_columns.iter().enumerate() {
            // Characters without this faction keep a blank cell.
            if let Some((_, points)) = ch.factions.iter().find(|(f, _)| f == faction_name) {
                let col = (3 + i) as u16;
                match points.parse::<u32>() {
                    Ok(n) => char_sheet.write_number(xlsx_row, col, n as f64)?,
                    Err(_) => char_sheet.write(xlsx_row, col, points.as_str())?,
                };
            }
        }
    }

    char_sheet.set_column_width(0, 14.0)?;
    char_sheet.set_column_width(1, 14.0)?;
    char_sheet.set_column_width(2, 28.0)?;
    for (i, faction_name) in faction_columns.iter().enumerate() {
        let w = (faction_name.len() as f64 + 2.0).max(10.0);
        char_sheet.set_column_width((3 + i) as u16, w)?;
    }

    workbook.save(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Vec<Vec<String>>, Vec<CharacterInfo>) {
        let rows = vec![vec!["2026-10-03".to_string(), "Say \"hi\", GM".to_string()]];
        let chars = vec![CharacterInfo {
            number: "111111-1".into(),
            game_version: "PFS(2ed)".into(),
            name: "Test Hero".into(),
            // Deliberately out of order: the sheet must put Fame, Total
            // Reputation first, then the other factions A-Z.
            factions: vec![
                ("Grand Archive".into(), "2".into()),
                ("Fame".into(), "5".into()),
                ("Dark Archive".into(), "3".into()),
                ("Total Reputation".into(), "9".into()),
            ],
        }];
        (rows, chars)
    }

    #[test]
    fn csv_quotes_are_escaped() {
        let (rows, chars) = sample();
        let path = std::env::temp_dir().join("pfsgames_test.csv");
        let p = path.to_str().unwrap();
        write(OutputFormat::Csv, p, &["Date", "GM"], &rows, &chars).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            &bytes[..3],
            &[0xEF, 0xBB, 0xBF],
            "Excel needs a UTF-8 marker"
        );
        let text = String::from_utf8(bytes[3..].to_vec()).unwrap();
        assert_eq!(
            text,
            "\"Date\",\"GM\"\n\"2026-10-03\",\"Say \"\"hi\"\", GM\"\n"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn xlsx_is_written() {
        let (rows, chars) = sample();
        let path = std::env::temp_dir().join("pfsgames_test.xlsx");
        let p = path.to_str().unwrap();
        write(OutputFormat::Xlsx, p, &["Date", "GM"], &rows, &chars).unwrap();
        // .xlsx files are zip archives, which start with "PK"
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..2], b"PK");
        // Set PFS_KEEP_TEST_FILES=1 to keep the file and inspect it by hand.
        if std::env::var_os("PFS_KEEP_TEST_FILES").is_some() {
            return;
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn format_parsing() {
        assert_eq!(OutputFormat::parse(" XLSX "), Some(OutputFormat::Xlsx));
        assert_eq!(OutputFormat::parse("csv"), Some(OutputFormat::Csv));
        assert_eq!(OutputFormat::parse(""), None);
    }
}
