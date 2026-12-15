//! Logging in to Paizo and scraping sessions + characters.
//! This module knows nothing about the GUI or the terminal: it reports
//! progress through a `log` callback and returns data (or an error).

use crate::dates::normalize_date;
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
    /// e.g. "263598-1"
    pub id: String,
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

/// Log in, scrape the character roster and every page of sessions.
pub fn run(email: &str, password: &str, log: &mut dyn FnMut(String)) -> Result<Outcome, BoxError> {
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
    let results_selector = Selector::parse("div#results").unwrap();
    let table_selector = Selector::parse("table").unwrap();
    let row_selector = Selector::parse("tr").unwrap();
    let cell_selector = Selector::parse("td, th").unwrap();
    let expansion_selector = Selector::parse("a.expansion").unwrap();
    let link_selector = Selector::parse("a").unwrap();

    let mut all_rows: Vec<Vec<String>> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();
    seen_urls.insert(sessions_url.clone());
    let mut current_url = sessions_url;
    let mut page = 1;

    loop {
        log(format!("Fetching page {}...", page));
        let body = client.get(&current_url).send()?.text()?;
        requests += 1;

        let document = Html::parse_document(&body);

        let results_div = match document.select(&results_selector).next() {
            Some(div) => div,
            None => {
                log(format!("No div#results found on page {}. Stopping.", page));
                let _ = std::fs::write(format!("debug_page_{}.html", page), &body);
                break;
            }
        };

        let mut tables = results_div.select(&table_selector);
        tables.next(); // skip the pagination table
        let data_table = match tables.next() {
            Some(t) => t,
            None => {
                log(format!("No data table found on page {}. Stopping.", page));
                break;
            }
        };

        let mut page_rows = 0;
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
            let cells: Vec<String> = cells
                .into_iter()
                .rev()
                .skip_while(|c| c.trim() == "Edit")
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();

            let cells: Vec<String> = cells
                .into_iter()
                .enumerate()
                .map(|(i, val)| if i == 0 { normalize_date(&val) } else { val })
                .collect();

            all_rows.push(cells);
            page_rows += 1;
        }

        log(format!("Page {}: {} rows collected.", page, page_rows));

        let next_href = results_div.select(&link_selector).find_map(|a| {
            let text = a.text().collect::<String>().to_lowercase();
            if text.contains("next") {
                a.value().attr("href").map(absolute_url)
            } else {
                None
            }
        });

        match next_href {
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

    Ok(Outcome {
        rows: all_rows,
        characters,
        requests,
    })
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

/// Parse the character blocks out of the My Organized Play summary page.
///
/// Each block's text looks roughly like:
///
/// ```text
///   # 263598-1
///    PFS(1ed)
///   <a ...>Bobby Coltrane</a>
///   Dark Archive:  26
///   Fame: 26
/// ```
///
/// We scan elements whose combined text starts with "# <digits>-<n>", skip
/// containers that wrap several characters, and pull the fields out of the
/// narrowest element that holds exactly one.
pub fn scrape_characters(html: &str) -> Vec<CharacterInfo> {
    let document = Html::parse_document(html);

    let char_block_selector =
        Selector::parse("div.tableBlock, div.section15, section, article, li, p, div")
            .unwrap_or_else(|_| Selector::parse("div").unwrap());
    let a_selector = Selector::parse("a").unwrap();

    let mut characters: Vec<CharacterInfo> = Vec::new();

    for element in document.select(&char_block_selector) {
        let text: String = element.text().collect::<Vec<_>>().concat();
        let trimmed = text.trim();

        // A character block's combined text begins with "# 263598-"
        if !trimmed.starts_with("# ") {
            continue;
        }
        let first_line = trimmed.lines().next().unwrap_or("").trim();
        if !first_line.starts_with("# ") {
            continue;
        }
        // The id part should look like digits-digits (e.g. "263598-1")
        let candidate_id = first_line.trim_start_matches("# ");
        if !candidate_id.contains('-')
            || !candidate_id
                .chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
        {
            continue;
        }

        // Skip large ancestors that contain several characters.
        let rest_of_text = &trimmed[first_line.len()..];
        if rest_of_text.contains("# ") && rest_of_text.trim_start().starts_with("# ") {
            continue;
        }
        let hash_count = trimmed.match_indices("# ").count();
        if hash_count > 1 {
            continue;
        }

        let char_id = candidate_id.trim().to_string();

        // Game version follows the ID on the next non-blank line.
        let mut lines = trimmed.lines().map(|l| l.trim()).filter(|l| !l.is_empty());
        let _ = lines.next(); // skip the "# 263598-X" line
        let game_version = lines.next().unwrap_or("").to_string();

        // The name is inside an <a> tag, skipping navigation links.
        let char_name = element
            .select(&a_selector)
            .map(|a| a.text().collect::<String>().trim().to_string())
            .filter(|s| !s.is_empty())
            .find(|s| s != "Edit" && s != "Show Sessions")
            .unwrap_or_default();

        if char_name.is_empty() {
            continue;
        }

        // Faction lines look like "Dark Archive: 26", "Fame: 26", ...
        let mut factions: Vec<(String, String)> = Vec::new();
        for line in trimmed.lines().map(|l| l.trim()).filter(|l| !l.is_empty()) {
            if let Some(colon_pos) = line.rfind(':') {
                let label = line[..colon_pos].trim().to_string();
                let value = line[colon_pos + 1..].trim().to_string();
                if !label.is_empty()
                    && !value.is_empty()
                    && value.chars().all(|c| c.is_ascii_digit())
                    && !factions.iter().any(|(k, _)| k == &label)
                {
                    factions.push((label, value));
                }
            }
        }

        characters.push(CharacterInfo {
            id: char_id,
            game_version,
            name: char_name,
            factions,
        });
    }

    characters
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

    // Made-up page in the shape described on `scrape_characters`.
    const FAKE_PAGE: &str = r#"
        <html><body>
        <div id="chars">
          <div class="c">
            # 111111-1
            PFS(2ed)
            <a href="/x">Test Hero</a> <a href="/e">Edit</a>
            Dark Archive: 26
            Fame: 26
          </div>
          <div class="c">
            # 111111-2
            SFS2
            <a href="/y">Second Hero</a>
            Fame: 3
          </div>
        </div>
        </body></html>"#;

    #[test]
    fn finds_each_character_once() {
        let chars = scrape_characters(FAKE_PAGE);
        assert_eq!(chars.len(), 2);
        assert_eq!(chars[0].id, "111111-1");
        assert_eq!(chars[0].game_version, "PFS(2ed)");
        assert_eq!(chars[0].name, "Test Hero");
        assert_eq!(
            chars[0].factions,
            vec![
                ("Dark Archive".to_string(), "26".to_string()),
                ("Fame".to_string(), "26".to_string())
            ]
        );
        assert_eq!(chars[1].name, "Second Hero");
    }

    #[test]
    fn no_characters_on_unrelated_page() {
        assert!(scrape_characters("<html><body><p>Hello</p></body></html>").is_empty());
    }
}
