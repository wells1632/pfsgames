//! Logging in to Paizo and scraping sessions + characters.
//! This module knows nothing about the GUI or the terminal: it reports
//! progress through a `log` callback and returns data (or an error).

use crate::dates::normalize_date;
use crate::sanitize::Snapshots;
use reqwest::blocking::Client;
use scraper::{Html, Selector};
use std::collections::HashSet;

const LOGIN_URL: &str = "https://paizo.com/cgi-bin/WebObjects/Store.woa/wa/DirectAction/signIn?path=organizedplay/myAccount";
const BASE_URL: &str = "https://paizo.com";

/// Value of the sign-in form's hidden "o" field as last seen on the site.
/// Only used if the live login page doesn't supply one.
const FALLBACK_LOGIN_TOKEN: &str = "v5748dmtz07mo";

/// Safety net: never follow more than this many pages of sessions.
const MAX_PAGES: u32 = 500;

/// Pause between page requests, to go easy on the website.
const PAGE_DELAY_MS: u64 = 500;

pub const HEADERS: [&str; 12] = [
    "Date",
    "GM",
    "Scenario",
    "Points",
    "Event ID",
    "Event Name",
    "Session",
    "Player",
    "Character",
    "Faction",
    "Prest. / Rep.",
    "Notes",
];

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone, Debug)]
pub struct CharacterInfo {
    /// e.g. "111111-1"
    pub number: String,
    /// e.g. "PFS(1ed)", "PFS(2ed)", "SFS", "SFS2"
    pub game_version: String,
    pub name: String,
    /// Ordered (faction_name, points), e.g. [("Dark Archive", "26"), ("Fame", "26")]
    pub factions: Vec<(String, String)>,
}

pub struct Outcome {
    pub rows: Vec<Vec<String>>,
    pub characters: Vec<CharacterInfo>,
    pub requests: u32,
}

/// Save a sanitized copy of a received page, if snapshots are switched on.
fn snap(snaps: &mut Option<&mut Snapshots>, label: &str, html: &str, log: &mut dyn FnMut(String)) {
    if let Some(s) = snaps.as_mut()
        && let Err(e) = s.save(label, html)
    {
        log(format!("Could not save snapshot '{}': {}", label, e));
    }
}

/// Log in, scrape the character roster and every page of sessions.
pub fn run(
    email: &str,
    password: &str,
    mut snaps: Option<&mut Snapshots>,
    log: &mut dyn FnMut(String),
) -> Result<Outcome, BoxError> {
    let client = Client::builder()
        .cookie_store(true)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()?;

    let mut requests: u32 = 0;

    // ---- Step 1: GET the login page to establish session cookies ----
    log("Connecting to Paizo...".to_string());
    let login_page = client
        .get("https://paizo.com/organizedPlay/myAccount")
        .send()?
        .text()?;
    requests += 1;

    // The sign-in form carries a hidden "o" field; send whatever the site
    // currently gives us, falling back to the last known value.
    snap(&mut snaps, "login", &login_page, log);
    let login_token = hidden_field(&login_page, "o");
    if login_token.is_none() {
        log("Note: the login page had no 'o' field; using the saved value.".to_string());
    }

    // ---- Step 2: POST credentials ----
    let form_fields = [
        ("path", "organizedplay/myAccount"),
        ("o", login_token.as_deref().unwrap_or(FALLBACK_LOGIN_TOKEN)),
        ("p", ""),
        ("c", ""),
        ("e", email),
        ("zzz", password),
    ];

    let response = client
        .post(LOGIN_URL)
        .header("Referer", "https://paizo.com/organizedPlay/myAccount")
        .header("Origin", "https://paizo.com")
        .form(&form_fields)
        .send()?;
    requests += 1;

    let landed_url = response.url().to_string();
    let body = response.text()?;
    log(format!("Landed on: {}", landed_url));
    snap(&mut snaps, "landing", &body, log);

    // Still on the sign-in URL means the login was rejected.
    if landed_url.contains("signIn") {
        let _ = std::fs::write("debug_post_login.html", &body);
        return Err("Login failed. Check your email and password.".into());
    }

    // ---- Step 3: Find the Sessions tab URL ----
    // A logged-in page has a Sessions link. If it's missing, tell apart
    // "the sign-in page came back" from "the site layout changed".
    let sessions_url = match find_sessions_url(&body) {
        Some(url) => url,
        None => {
            let _ = std::fs::write("debug_post_login.html", &body);
            return Err(if body.contains("Sign In") {
                "Login failed. Check your email and password.".into()
            } else {
                "Could not find the Sessions tab (the site layout may have changed). \
                 Saved the page to debug_post_login.html."
                    .into()
            });
        }
    };

    // ---- Step 3b: character roster (from the page we landed on) ----
    log("Scraping character roster...".to_string());
    let characters = scrape_characters(&body);
    log(format!("Found {} character(s).", characters.len()));
    log(format!("Sessions URL: {}", sessions_url));

    // ---- Step 4: collect all rows across all pages ----
    let mut all_rows: Vec<Vec<String>> = Vec::new();
    let today = chrono::Local::now().date_naive();
    let mut seen_urls: HashSet<String> = HashSet::new();
    seen_urls.insert(sessions_url.clone());
    let mut current_url = sessions_url;
    let mut page = 1;

    loop {
        if page > 1 {
            std::thread::sleep(std::time::Duration::from_millis(PAGE_DELAY_MS));
        }
        log(format!("Fetching page {}...", page));
        let body = client.get(&current_url).send()?.text()?;
        snap(&mut snaps, &format!("sessions_p{}", page), &body, log);
        requests += 1;

        let parsed = match parse_sessions_page(&body, today) {
            Ok(p) => p,
            Err(PageError::NoResults) => {
                log(format!("No div#results found on page {}. Stopping.", page));
                let _ = std::fs::write(format!("debug_page_{}.html", page), &body);
                break;
            }
            Err(PageError::NoDataTable) => {
                log(format!("No data table found on page {}. Stopping.", page));
                break;
            }
        };

        log(format!(
            "Page {}: {} rows collected.",
            page,
            parsed.rows.len()
        ));
        all_rows.extend(parsed.rows);

        match parsed.next_href {
            Some(url) => {
                // Guard against a "next" link that loops back, or never ends.
                if !seen_urls.insert(url.clone()) {
                    log(
                        "The next-page link points to a page already fetched. Stopping."
                            .to_string(),
                    );
                    break;
                }
                if page >= MAX_PAGES {
                    log(format!(
                        "Reached the {}-page safety limit. Stopping.",
                        MAX_PAGES
                    ));
                    break;
                }
                current_url = url;
                page += 1;
            }
            None => {
                log("No next page link found. Done.".to_string());
                break;
            }
        }
    }
    // ---- Step 4b: replace bare player numbers (GM rows) with full character IDs ----
    fill_in_player_ids(&mut all_rows, &characters);

    Ok(Outcome {
        rows: all_rows,
        characters,
        requests,
    })
}

/// Why a sessions page could not be read.
#[derive(Debug, PartialEq)]
pub enum PageError {
    /// There is no `div#results` on the page.
    NoResults,
    /// The results area has no data table.
    NoDataTable,
}

/// What one page of the Sessions tab contains.
#[derive(Debug)]
pub struct SessionsPage {
    pub rows: Vec<Vec<String>>,
    /// Address of the "next" page, if the page has such a link.
    pub next_href: Option<String>,
}

/// Read one page of the Sessions tab (pure: no network, no files).
pub fn parse_sessions_page(
    html: &str,
    today: chrono::NaiveDate,
) -> Result<SessionsPage, PageError> {
    let results_selector = Selector::parse("div#results").unwrap();
    let table_selector = Selector::parse("table").unwrap();
    let row_selector = Selector::parse("tr").unwrap();
    let cell_selector = Selector::parse("td, th").unwrap();
    let expansion_selector = Selector::parse("a.expansion").unwrap();
    let link_selector = Selector::parse("a").unwrap();

    let document = Html::parse_document(html);
    let results_div = document
        .select(&results_selector)
        .next()
        .ok_or(PageError::NoResults)?;

    let mut tables = results_div.select(&table_selector);
    tables.next(); // skip the pagination table
    let data_table = tables.next().ok_or(PageError::NoDataTable)?;

    let mut rows = Vec::new();
    for row in data_table.select(&row_selector) {
        if row.select(&expansion_selector).next().is_some() {
            continue;
        }

        let cells: Vec<String> = row
            .select(&cell_selector)
            .map(|cell| {
                cell.text()
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();

        if cells.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        if cells.first().map(|c| c.trim() == "Date").unwrap_or(false) {
            continue;
        }

        // Drop trailing "Edit" cells
        let mut cells = cells;
        while cells.last().is_some_and(|c| c.trim() == "Edit") {
            cells.pop();
        }

        if let Some(first) = cells.first_mut() {
            *first = normalize_date(first, today);
        }
        rows.push(cells);
    }

    let next_href = results_div.select(&link_selector).find_map(|a| {
        let text = a.text().collect::<String>().to_lowercase();
        if text.contains("next") {
            a.value().attr("href").map(absolute_url)
        } else {
            None
        }
    });

    Ok(SessionsPage { rows, next_href })
}
/// Turn a site-relative link ("/foo") into a full URL; leave full URLs alone.
fn absolute_url(href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else {
        format!("{}{}", BASE_URL, href)
    }
}

/// Value of the hidden `<input name="...">` field, if the page has one.
fn hidden_field(html: &str, name: &str) -> Option<String> {
    let document = Html::parse_document(html);
    let selector = Selector::parse(&format!("input[name=\"{}\"]", name)).ok()?;
    document
        .select(&selector)
        .next()?
        .value()
        .attr("value")
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

/// First link whose text mentions "session" (the Sessions tab).
fn find_sessions_url(html: &str) -> Option<String> {
    let document = Html::parse_document(html);
    let link_selector = Selector::parse("a").unwrap();
    document.select(&link_selector).find_map(|link| {
        let text = link.text().collect::<String>();
        if text.trim().to_lowercase().contains("session") {
            link.value().attr("href").map(absolute_url)
        } else {
            None
        }
    })
}

/// Parse the character entries out of the My Organized Play summary page.
///
/// Logic ported from the newer `cli` version: find the smallest `div` whose
/// text contains character markers ("# 111111-1"), split its text on those
/// markers, then pull the game version, name and faction scores out of each
/// chunk.
pub fn scrape_characters(html: &str) -> Vec<CharacterInfo> {
    let document = Html::parse_document(html);
    let div_selector = Selector::parse("div").unwrap();

    // Of all divs that mention a character marker, pick the one with the least
    // text (inner divs are subsets of outer ones).
    let mut best: Option<String> = None;
    for div in document.select(&div_selector) {
        let raw: String = div.text().collect::<Vec<_>>().join(" ");
        let norm: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if count_character_tokens(&norm) >= 1 {
            match &best {
                None => best = Some(norm),
                Some(prev) if norm.len() < prev.len() => best = Some(norm),
                _ => {}
            }
        }
    }

    let container_text = match best {
        Some(t) => t,
        None => return Vec::new(),
    };

    // Split the text block on "# NNNNNN-N" boundaries.
    let words: Vec<&str> = container_text.split_whitespace().collect();
    let mut chunks: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();

    let mut i = 0;
    while i < words.len() {
        if words[i] == "#" && i + 1 < words.len() && is_char_id(words[i + 1]) {
            if !current.is_empty() {
                chunks.push(current.join(" "));
            }
            current = vec![words[i], words[i + 1]];
            i += 2;
        } else {
            current.push(words[i]);
            i += 1;
        }
    }
    if !current.is_empty() {
        chunks.push(current.join(" "));
    }

    // Parse each chunk into a CharacterInfo.
    let mut records: Vec<CharacterInfo> = Vec::new();
    for chunk in &chunks {
        let words: Vec<&str> = chunk.split_whitespace().collect();

        // First two words must be "#" and "NNNNNN-N"
        if words.len() < 2 || words[0] != "#" || !is_char_id(words[1]) {
            continue;
        }
        let number = words[1].to_string();

        let game_version = extract_game_version(chunk);
        if game_version.is_empty() {
            continue;
        }

        let name = extract_name(chunk, &game_version);
        if name.is_empty() {
            continue;
        }

        let factions = extract_factions(chunk);

        records.push(CharacterInfo {
            number,
            game_version,
            name,
            factions,
        });
    }

    records
}

/// True if the token looks like "111111-1" or "111111-2001".
fn is_char_id(s: &str) -> bool {
    let mut parts = s.splitn(2, '-');
    let left = parts.next().unwrap_or("");
    let right = parts.next().unwrap_or("");
    !left.is_empty()
        && !right.is_empty()
        && left.chars().all(|c| c.is_ascii_digit())
        && right.chars().all(|c| c.is_ascii_digit())
}

/// Counts how many "# NNNNNN-NNN" markers appear in the text.
fn count_character_tokens(text: &str) -> usize {
    let words: Vec<&str> = text.split_whitespace().collect();
    (0..words.len().saturating_sub(1))
        .filter(|&i| words[i] == "#" && is_char_id(words[i + 1]))
        .count()
}

/// Extract the character name from a chunk.
/// The chunk looks like:
///   "# 111111-1 PFS(1ed) Test Hero Dark Archive: 26 Fame: 26 Edit Show Sessions ..."
/// We want "Test Hero".
fn extract_name(chunk: &str, game_version: &str) -> String {
    // Words that end the name.
    let stop_words = [
        "Edit",
        "Show",
        "Register",
        "AUC.register",
        "Fame:",
        "Total",
        "Deleted",
    ];
    // First word of the known faction names.
    let faction_starts = [
        "Envoy's",
        "Grand",
        "Horizon",
        "Radiant",
        "Verdant",
        "Vigilant",
        "Dark",
        "Silver",
        "Acquisitives",
        "Dataphiles",
        "Exo-Guardians",
        "Second",
        "Wayfinders",
        "Manifold",
    ];

    let words: Vec<&str> = chunk.split_whitespace().collect();

    // Find where the game version token sits, then collect words after it.
    let version_words: Vec<&str> = game_version.split_whitespace().collect();
    let version_start = words
        .windows(version_words.len())
        .position(|w| w == version_words.as_slice());
    let name_start = match version_start {
        Some(pos) => pos + version_words.len(),
        None => return String::new(),
    };

    let mut name_words: Vec<&str> = Vec::new();
    for &word in &words[name_start..] {
        if stop_words.iter().any(|s| word.starts_with(s)) {
            break;
        }
        if faction_starts.iter().any(|s| word.starts_with(s)) {
            break;
        }
        name_words.push(word);
    }

    name_words.join(" ")
}

/// Extract the game version token from a block of text:
/// "PFS(1ed)", "PFS(2ed)", "SFS", ...
fn extract_game_version(text: &str) -> String {
    // Order matters: longer/more-specific tokens first.
    let tokens = [
        "PFS(2ed)",
        "PFS(2nd)",
        "PFS (2nd)",
        "PFS(1ed)",
        "PFS(1st)",
        "PFS (1st)",
        "SFS2",
        "SFS",
        "ACS",
    ];
    for token in &tokens {
        if text.contains(token) {
            return token.to_string();
        }
    }
    // Fallback: first word that starts with a known prefix.
    for word in text.split_whitespace() {
        let w = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '(' && c != ')');
        if w.starts_with("PFS") || w.starts_with("SFS") || w.starts_with("ACS") {
            return w.to_string();
        }
    }
    String::new()
}

/// Extract faction name/value pairs (including Fame / Total Reputation).
fn extract_factions(text: &str) -> Vec<(String, String)> {
    let mut factions: Vec<(String, String)> = Vec::new();

    // Known faction names and scoring labels
    let faction_keys = [
        "Envoy's Alliance",
        "Grand Archive",
        "Horizon Hunters",
        "Radiant Oath",
        "Verdant Wheel",
        "Vigilant Seal",
        "Dark Archive",
        "Silver Crusade",
        "Grand Lodge",
        "Acquisitives",
        "Dataphiles",
        "Exo-Guardians",
        "Second Seekers",
        "Wayfinders",
        "Manifold Host",
        "Fame",
        "Total Reputation",
    ];

    // Collapse whitespace so multi-line values read as one line.
    let normalized: String = text.split_whitespace().collect::<Vec<_>>().join(" ");

    for key in &faction_keys {
        // Match "KeyName: VALUE" where VALUE is an integer
        let pattern = format!("{}: ", key);
        if let Some(pos) = normalized.find(&pattern) {
            let after = &normalized[pos + pattern.len()..];
            let value: String = after
                .split_whitespace()
                .next()
                .unwrap_or("")
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !value.is_empty() {
                factions.push((key.to_string(), value));
            }
        }
    }

    factions
}

/// Column positions in a sessions row.
const PLAYER_COL: usize = 7;
const CHARACTER_COL: usize = 8;

/// Some rows (the GM rows with "Show Seats") only have a bare player number.
/// Where the Character column names one of our characters, replace the bare
/// number with that character's full ID (e.g. "111111" -> "111111-1").
pub fn fill_in_player_ids(rows: &mut [Vec<String>], characters: &[CharacterInfo]) {
    let name_to_id: std::collections::HashMap<String, String> = characters
        .iter()
        .map(|c| (c.name.to_lowercase(), c.number.clone()))
        .collect();

    for row in rows.iter_mut() {
        let needs_fix = row
            .get(PLAYER_COL)
            .map(|p| !p.trim().is_empty() && !p.contains('-'))
            .unwrap_or(false);
        if !needs_fix {
            continue;
        }

        let key = row
            .get(CHARACTER_COL)
            .map(|n| n.trim().to_lowercase())
            .unwrap_or_default();
        if let Some(full_id) = name_to_id.get(&key) {
            row[PLAYER_COL] = full_id.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_url_handles_both_kinds() {
        assert_eq!(absolute_url("/a/b"), "https://paizo.com/a/b");
        assert_eq!(absolute_url("https://paizo.com/x"), "https://paizo.com/x");
    }

    #[test]
    fn reads_hidden_field() {
        let html = r#"<form><input type="hidden" name="o" value="abc123"><input name="p" value=""></form>"#;
        assert_eq!(hidden_field(html, "o").as_deref(), Some("abc123"));
        assert_eq!(hidden_field(html, "p"), None); // empty counts as missing
        assert_eq!(hidden_field(html, "zzz"), None);
    }

    #[test]
    fn finds_sessions_link() {
        let html = r#"<a href="/home">Home</a> <a href="/op/sessions?x=1">My Sessions</a>"#;
        assert_eq!(
            find_sessions_url(html).as_deref(),
            Some("https://paizo.com/op/sessions?x=1")
        );
        assert_eq!(find_sessions_url("<a href='/home'>Home</a>"), None);
    }

    // Made-up roster text in the shape the site produces.
    const FAKE_PAGE: &str = r#"<html><body><div>My Characters
        # 111111-1 PFS(2ed) Test Hero Dark Archive: 26 Fame: 26 Edit Show Sessions
        # 111111-2 SFS2 Zed Hero Fame: 3 Edit Show Sessions
        </div></body></html>"#;

    #[test]
    fn finds_each_character_once() {
        let chars = scrape_characters(FAKE_PAGE);
        assert_eq!(chars.len(), 2);
        assert_eq!(chars[0].number, "111111-1");
        assert_eq!(chars[0].game_version, "PFS(2ed)");
        assert_eq!(chars[0].name, "Test Hero");
        assert_eq!(
            chars[0].factions,
            vec![
                ("Dark Archive".to_string(), "26".to_string()),
                ("Fame".to_string(), "26".to_string())
            ]
        );
        assert_eq!(chars[1].number, "111111-2");
        assert_eq!(chars[1].game_version, "SFS2");
        assert_eq!(chars[1].name, "Zed Hero");
        assert_eq!(
            chars[1].factions,
            vec![("Fame".to_string(), "3".to_string())]
        );
    }

    #[test]
    fn no_characters_on_unrelated_page() {
        assert!(scrape_characters("<html><body><p>Hello</p></body></html>").is_empty());
    }

    fn session_row(player: &str, character: &str) -> Vec<String> {
        let mut row = vec![String::new(); 12];
        row[PLAYER_COL] = player.to_string();
        row[CHARACTER_COL] = character.to_string();
        row
    }

    #[test]
    fn fills_in_bare_player_numbers_by_character_name() {
        let chars = scrape_characters(FAKE_PAGE);
        let mut rows = vec![
            session_row("111111", "TEST hero"), // bare number, name matches (any case)
            session_row("111111-2", "Zed Hero"), // already complete: untouched
            session_row("222222", "Nobody"),    // unknown name: untouched
            vec!["only".to_string(); 3],        // short row: must not panic
        ];
        fill_in_player_ids(&mut rows, &chars);
        assert_eq!(rows[0][PLAYER_COL], "111111-1");
        assert_eq!(rows[1][PLAYER_COL], "111111-2");
        assert_eq!(rows[2][PLAYER_COL], "222222");
        assert_eq!(rows[3], vec!["only".to_string(); 3]);
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;

    const FIRST: &str = include_str!("../tests/fixtures/sessions_first_page.html");
    const LAST: &str = include_str!("../tests/fixtures/sessions_last_page.html");

    fn today() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()
    }

    #[test]
    fn a_real_middle_page_gives_full_rows_and_a_next_link() {
        let page = parse_sessions_page(FIRST, today()).unwrap();
        assert_eq!(page.rows.len(), 50);
        assert!(page.next_href.is_some());
        for row in &page.rows {
            // The 13th (Edit) cell is dropped, leaving exactly the 12 headers.
            assert_eq!(row.len(), HEADERS.len(), "{row:?}");
        }
    }

    #[test]
    fn a_real_last_page_has_no_next_link() {
        let page = parse_sessions_page(LAST, today()).unwrap();
        assert_eq!(page.rows.len(), 11);
        assert!(page.next_href.is_none(), "{:?}", page.next_href);
        assert!(page.rows.iter().all(|r| r.len() == HEADERS.len()));
    }

    #[test]
    fn rows_without_a_date_are_kept() {
        // Some sessions (shown with a points label instead of a date) have an
        // empty date cell; they must not be dropped or shifted.
        let page = parse_sessions_page(LAST, today()).unwrap();
        let blank = page.rows.iter().filter(|r| r[0].is_empty()).count();
        assert_eq!(blank, 3);
    }

    #[test]
    fn pages_without_results_are_reported() {
        assert_eq!(
            parse_sessions_page("<html><body>hi</body></html>", today()).unwrap_err(),
            PageError::NoResults
        );
        assert_eq!(
            parse_sessions_page(r#"<div id="results"><table></table></div>"#, today()).unwrap_err(),
            PageError::NoDataTable
        );
    }
}
