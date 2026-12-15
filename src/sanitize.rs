//! Making saved Paizo pages safe to look at and share.
//!
//! `Sanitizer` takes a page and returns the same page with anything
//! personal scrambled, while keeping the structure the scraper depends on:
//!
//! * Names and other free text become `Name1`, `Name2`, ... (the same word
//!   always becomes the same replacement, across every page of a run, so
//!   "which character played this session" still lines up).
//! * Long numbers (player and character IDs) become other numbers of the
//!   same length; the same ID always maps to the same fake one.
//! * E-mail addresses become `userN@example.invalid`.
//! * Long opaque tokens (session ids in links, hidden form values) become `tokN`.
//! * Dates move back by a whole number of weeks, so weekdays stay correct.
//! * `<script>`, `<style>` and comments are removed.
//! * Tag names, structure, classes, ids and short numbers are kept, as are the
//!   words the scraper looks for ("Edit", "Fame", faction names, ...) and the
//!   fixed text of the public site chrome (menus, footer).
//!
//! This is a best-effort tool: skim a snapshot before sharing it.

use crate::scrape::BoxError;
use chrono::{Duration, NaiveDate};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Fixed text of the public site pages (menus, footer, ...), one string per
/// line. A text node that matches one of these exactly is left alone.
const CHROME_TEXT: &str = include_str!("chrome_text.txt");

/// Words that appear in the site's own link addresses (path segments, query
/// names). Any other word in a link is treated as possibly personal (a player
/// name, a scenario title) and replaced.
const URL_WORDS: &str = include_str!("chrome_url_words.txt");

/// Words that are kept even inside data: the vocabulary the scraper depends on.
const KEEP_WORDS: &[&str] = &[
    // table headers and labels
    "date",
    "gm",
    "scenario",
    "points",
    "event",
    "id",
    "name",
    "session",
    "sessions",
    "player",
    "players",
    "character",
    "characters",
    "faction",
    "prest",
    "rep",
    "notes",
    "edit",
    "show",
    "seats",
    "next",
    "previous",
    "prev",
    "first",
    "last",
    "page",
    "of",
    "my",
    "organized",
    "play",
    "summary",
    "account",
    "sign",
    "in",
    "out",
    "home",
    "total",
    "reputation",
    "fame",
    "register",
    "auc",
    "organizedplay",
    "myaccount",
    "deleted",
    "s",
    // game versions
    "pfs",
    "sfs",
    "sfs2",
    "acs",
    "1ed",
    "2ed",
    "1st",
    "2nd",
    "edition",
    // weekday names (the site shows "Saturday" for recent games)
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    // faction names
    "envoy",
    "alliance",
    "grand",
    "archive",
    "horizon",
    "hunters",
    "radiant",
    "oath",
    "verdant",
    "wheel",
    "vigilant",
    "seal",
    "dark",
    "silver",
    "crusade",
    "lodge",
    "acquisitives",
    "dataphiles",
    "exo",
    "guardians",
    "second",
    "seekers",
    "wayfinders",
    "manifold",
    "host",
];

/// How a piece of text is treated.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Free text: unknown words are replaced.
    Text,
    /// Links and form targets: only known site words kept; everything else replaced.
    Url,
    /// Class names, ids: words kept, only long numbers replaced.
    Plain,
}

pub struct Sanitizer {
    chrome: HashSet<String>,
    keep: HashSet<&'static str>,
    url_words: HashSet<String>,
    words: HashMap<String, usize>,
    tokens: HashMap<String, usize>,
    emails: HashMap<String, usize>,
    numbers: HashMap<String, String>,
    numbers_per_len: HashMap<usize, u64>,
    secrets: Vec<String>,
    /// Dates move back by this many days (always a multiple of 7).
    shift_days: i64,
}

impl Default for Sanitizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Sanitizer {
    pub fn new() -> Self {
        // A different (but whole-week) shift each run.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as i64)
            .unwrap_or(0);
        Self::with_week_shift(100 + nanos % 300)
    }

    /// `weeks` is how far back dates are moved. Public so tests can fix it.
    pub fn with_week_shift(weeks: i64) -> Self {
        Self {
            chrome: CHROME_TEXT.lines().map(collapse).collect(),
            keep: KEEP_WORDS.iter().copied().collect(),
            url_words: URL_WORDS
                .split_whitespace()
                .map(str::to_lowercase)
                .collect(),
            words: HashMap::new(),
            tokens: HashMap::new(),
            emails: HashMap::new(),
            numbers: HashMap::new(),
            numbers_per_len: HashMap::new(),
            secrets: Vec::new(),
            shift_days: weeks * 7,
        }
    }

    /// Text that must never appear in the output (for example the user's own
    /// e-mail address or password). Checked as a last line of defence.
    pub fn add_secret(&mut self, secret: &str) {
        let s = secret.trim();
        if s.len() >= 3 && !self.secrets.iter().any(|x| x == s) {
            self.secrets.push(s.to_string());
        }
        // For an e-mail address, the part before the @ is just as revealing.
        if let Some((local, _)) = s.split_once('@')
            && local.len() >= 3
            && !self.secrets.iter().any(|x| x == local)
        {
            self.secrets.push(local.to_string());
        }
    }

    /// Sanitize a whole page. Returns the page and how many times the
    /// last-line-of-defence check had to remove a secret (0 is normal).
    pub fn sanitize_page(&mut self, html: &str) -> (String, usize) {
        let page = self.sanitize_html(html);
        self.redact_secrets(page)
    }

    fn redact_secrets(&self, mut page: String) -> (String, usize) {
        let mut found = 0;
        for secret in &self.secrets {
            let needle = secret.to_ascii_lowercase();
            loop {
                let hay = page.to_ascii_lowercase();
                match hay.find(&needle) {
                    Some(pos) => {
                        page.replace_range(pos..pos + needle.len(), "REDACTED");
                        found += 1;
                    }
                    None => break,
                }
            }
        }
        (page, found)
    }

    // ------------------------------------------------------------------
    // HTML structure
    // ------------------------------------------------------------------
    fn sanitize_html(&mut self, html: &str) -> String {
        let mut out = String::with_capacity(html.len());
        let mut pos = 0;

        while pos < html.len() {
            let Some(rel) = html[pos..].find('<') else {
                out.push_str(&self.text(&html[pos..]));
                break;
            };
            let lt = pos + rel;
            if lt > pos {
                out.push_str(&self.text(&html[pos..lt]));
            }
            let rest = &html[lt..];

            // Comments: dropped entirely.
            if rest.starts_with("<!--") {
                match rest.find("-->") {
                    Some(end) => {
                        pos = lt + end + 3;
                        continue;
                    }
                    None => break,
                }
            }
            // <!DOCTYPE ...> and <? ... ?>: no personal data, keep.
            if rest.starts_with("<!") || rest.starts_with("<?") {
                match rest.find('>') {
                    Some(end) => {
                        out.push_str(&rest[..=end]);
                        pos = lt + end + 1;
                        continue;
                    }
                    None => break,
                }
            }
            // A "<" that doesn't start a tag (e.g. "a < b").
            let next = rest[1..].chars().next();
            if !matches!(next, Some(c) if c.is_ascii_alphabetic() || c == '/') {
                out.push_str("&lt;");
                pos = lt + 1;
                continue;
            }

            // Find the closing ">" (ignoring any inside quotes).
            let Some(end) = find_tag_end(rest) else {
                break; // malformed: drop the rest rather than risk leaking it
            };
            let inner = &rest[1..end];
            let (tag_out, name, closing) = self.tag(inner);
            pos = lt + end + 1;

            // Script and style bodies are dropped.
            if !closing && (name == "script" || name == "style") {
                out.push_str(&format!("<{name}>/* removed */</{name}>"));
                let close = format!("</{name}");
                match find_ci(&html[pos..], &close) {
                    Some(c) => {
                        let after = pos + c;
                        match html[after..].find('>') {
                            Some(gt) => pos = after + gt + 1,
                            None => break,
                        }
                    }
                    None => break,
                }
                continue;
            }
            out.push_str(&tag_out);
        }
        out
    }

    /// Rebuild one tag from the text between `<` and `>`.
    /// Returns (new tag, lowercase tag name, is_closing_tag).
    fn tag(&mut self, inner: &str) -> (String, String, bool) {
        let c: Vec<char> = inner.chars().collect();
        let mut i = 0;
        let closing = c.first() == Some(&'/');
        if closing {
            i += 1;
        }
        let name_start = i;
        while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '-' || c[i] == ':') {
            i += 1;
        }
        let name: String = c[name_start..i].iter().collect();
        let name_lower = name.to_ascii_lowercase();

        let mut out = String::from("<");
        if closing {
            out.push('/');
        }
        out.push_str(&name);

        let mut self_closing = false;
        while i < c.len() {
            if c[i].is_whitespace() {
                i += 1;
                continue;
            }
            if c[i] == '/' {
                self_closing = true;
                i += 1;
                continue;
            }
            // attribute name
            let a_start = i;
            while i < c.len() && !c[i].is_whitespace() && c[i] != '=' && c[i] != '/' {
                i += 1;
            }
            let attr: String = c[a_start..i].iter().collect();
            while i < c.len() && c[i].is_whitespace() {
                i += 1;
            }
            let mut value: Option<String> = None;
            if i < c.len() && c[i] == '=' {
                i += 1;
                while i < c.len() && c[i].is_whitespace() {
                    i += 1;
                }
                if i < c.len() && (c[i] == '"' || c[i] == '\'') {
                    let quote = c[i];
                    i += 1;
                    let v_start = i;
                    while i < c.len() && c[i] != quote {
                        i += 1;
                    }
                    value = Some(c[v_start..i].iter().collect());
                    i += 1; // closing quote
                } else {
                    let v_start = i;
                    while i < c.len() && !c[i].is_whitespace() {
                        i += 1;
                    }
                    value = Some(c[v_start..i].iter().collect());
                }
            }
            // Only well-formed attribute names are kept.
            if attr.is_empty()
                || !attr
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.'))
            {
                continue;
            }
            out.push(' ');
            out.push_str(&attr);
            if let Some(v) = value {
                let clean = self.attribute(&attr.to_ascii_lowercase(), &v);
                out.push_str("=\"");
                out.push_str(&clean.replace('"', "&quot;"));
                out.push('"');
            }
        }
        if self_closing {
            out.push_str(" /");
        }
        out.push('>');
        (out, name_lower, closing)
    }

    fn attribute(&mut self, name: &str, value: &str) -> String {
        const VERBATIM: &[&str] = &[
            "type",
            "colspan",
            "rowspan",
            "align",
            "valign",
            "width",
            "height",
            "border",
            "cellpadding",
            "cellspacing",
            "method",
            "target",
            "rel",
            "scope",
            "role",
            "charset",
            "lang",
            "size",
            "maxlength",
            "tabindex",
            "checked",
            "disabled",
            "selected",
        ];
        const PLAIN: &[&str] = &["class"];
        const URL: &[&str] = &[
            "href",
            "src",
            "action",
            "formaction",
            "id",
            "name",
            "for",
            "background",
            "cite",
            "data",
            "poster",
            "style",
        ];
        if VERBATIM.contains(&name) {
            value.to_string()
        } else if PLAIN.contains(&name) {
            self.scrub(value, Mode::Plain)
        } else if URL.contains(&name) {
            self.scrub(value, Mode::Url)
        } else {
            self.text(value)
        }
    }

    // ------------------------------------------------------------------
    // Text
    // ------------------------------------------------------------------
    /// Free text (a text node or a descriptive attribute).
    fn text(&mut self, raw: &str) -> String {
        let norm = collapse(raw);
        if !norm.is_empty() && self.chrome.contains(&norm) {
            return raw.to_string(); // fixed site text, not personal
        }
        self.scrub(raw, Mode::Text)
    }

    fn scrub(&mut self, s: &str, mode: Mode) -> String {
        let c: Vec<char> = s.chars().collect();
        let mut out = String::with_capacity(s.len());
        let mut i = 0;

        while i < c.len() {
            let ch = c[i];
            let at_word_start = i == 0 || !c[i - 1].is_alphanumeric();

            // HTML entities (&amp; &#39; ...) are kept as they are.
            if ch == '&'
                && let Some(len) = entity_len(&c, i)
            {
                out.extend(&c[i..i + len]);
                i += len;
                continue;
            }

            if at_word_start {
                // E-mail addresses.
                if let Some(end) = email_end(&c, i) {
                    let email: String = c[i..end].iter().collect();
                    out.push_str(&self.email(&email));
                    i = end;
                    continue;
                }
                // Dates: "Sat, Oct 3, 2026" and "2026-10-03".
                if let Some((text, len)) = self.date_at(&c, i) {
                    out.push_str(&text);
                    i += len;
                    continue;
                }
            }

            if ch.is_alphanumeric() {
                let mut j = i;
                while j < c.len() && c[j].is_alphanumeric() {
                    j += 1;
                }
                let run: String = c[i..j].iter().collect();
                out.push_str(&self.run(&run, mode));
                i = j;
                continue;
            }

            out.push(ch);
            i += 1;
        }
        out
    }

    /// One run of letters and digits.
    fn run(&mut self, run: &str, mode: Mode) -> String {
        // Numbers: 5+ digits is an ID; short ones (points, counts) are kept.
        if run.chars().all(|c| c.is_ascii_digit()) {
            return if run.len() >= 5 {
                self.number(run)
            } else {
                run.to_string()
            };
        }

        let lower = run.to_lowercase();
        let has_digit = run.chars().any(|c| c.is_ascii_digit());
        let has_alpha = run.chars().any(|c| c.is_alphabetic());
        let opaque =
            (run.chars().count() >= 8 && has_digit && has_alpha) || run.chars().count() >= 20;
        if mode != Mode::Plain && opaque && !self.keep.contains(lower.as_str()) {
            let n = next_index(&mut self.tokens, &lower);
            return format!("tok{n}");
        }
        let known = self.keep.contains(lower.as_str())
            || (mode == Mode::Url && self.url_words.contains(&lower));
        if mode == Mode::Plain || known {
            return run.to_string();
        }

        let n = next_index(&mut self.words, &lower);
        let letters: Vec<char> = run.chars().filter(|c| c.is_alphabetic()).collect();
        if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
            format!("NAME{n}")
        } else if run.chars().next().is_some_and(|c| c.is_uppercase()) {
            format!("Name{n}")
        } else {
            format!("name{n}")
        }
    }

    /// A fake number of the same length; the same input gives the same output.
    fn number(&mut self, digits: &str) -> String {
        if let Some(fake) = self.numbers.get(digits) {
            return fake.clone();
        }
        let len = digits.len();
        let counter = self.numbers_per_len.entry(len).or_insert(0);
        let fake = format!("7{:0>width$}", *counter, width = len - 1);
        *counter += 1;
        self.numbers.insert(digits.to_string(), fake.clone());
        fake
    }

    fn email(&mut self, email: &str) -> String {
        let n = next_index(&mut self.emails, &email.to_lowercase());
        format!("user{n}@example.invalid")
    }

    /// If a date starts at `i`, return its shifted text and the length consumed.
    fn date_at(&self, c: &[char], i: usize) -> Option<(String, usize)> {
        // "Sat, Oct 3, 2026" (16 chars) or "Sat, Mar 15, 2025" (17 chars)
        const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        if i + 5 <= c.len() && c[i + 3] == ',' && c[i + 4] == ' ' {
            let head: String = c[i..i + 3].iter().collect();
            if DAYS.contains(&head.as_str()) {
                for len in [17usize, 16] {
                    if i + len > c.len() {
                        continue;
                    }
                    if c.get(i + len).is_some_and(|x| x.is_alphanumeric()) {
                        continue;
                    }
                    let cand: String = c[i..i + len].iter().collect();
                    let parsed = NaiveDate::parse_from_str(&cand, "%a, %b %e, %Y")
                        .or_else(|_| NaiveDate::parse_from_str(&cand, "%a, %b %d, %Y"));
                    if let Ok(d) = parsed {
                        let moved = d - Duration::days(self.shift_days);
                        return Some((moved.format("%a, %b %-d, %Y").to_string(), len));
                    }
                }
            }
        }
        // "Oct 3, 2017" / "Mar 15, 2017": older dates, no weekday
        if i + 3 < c.len() && c[i + 3] == ' ' && c[i..i + 3].iter().all(|x| x.is_ascii_alphabetic())
        {
            for len in [12usize, 11] {
                if i + len > c.len() || c.get(i + len).is_some_and(|x| x.is_alphanumeric()) {
                    continue;
                }
                let cand: String = c[i..i + len].iter().collect();
                let parsed = NaiveDate::parse_from_str(&cand, "%b %e, %Y")
                    .or_else(|_| NaiveDate::parse_from_str(&cand, "%b %d, %Y"));
                if let Ok(d) = parsed {
                    let moved = d - Duration::days(self.shift_days);
                    return Some((moved.format("%b %-d, %Y").to_string(), len));
                }
            }
        }
        // "2026-10-03"
        if i + 10 <= c.len() && c[i].is_ascii_digit() {
            if c.get(i + 10).is_some_and(|x| x.is_ascii_digit()) {
                return None;
            }
            let cand: String = c[i..i + 10].iter().collect();
            if let Ok(d) = NaiveDate::parse_from_str(&cand, "%Y-%m-%d") {
                let moved = d - Duration::days(self.shift_days);
                return Some((moved.format("%Y-%m-%d").to_string(), 10));
            }
        }
        None
    }
}

// ----------------------------------------------------------------------
// helpers
// ----------------------------------------------------------------------
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Index (starting at 1) for `key`, assigning the next free one if new.
fn next_index(map: &mut HashMap<String, usize>, key: &str) -> usize {
    let next = map.len() + 1;
    *map.entry(key.to_string()).or_insert(next)
}

/// Length of an entity like `&amp;` or `&#39;` starting at `i`, if there is one.
fn entity_len(c: &[char], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < c.len() && j - i <= 12 && (c[j].is_ascii_alphanumeric() || c[j] == '#') {
        j += 1;
    }
    if j > i + 1 && j < c.len() && c[j] == ';' {
        Some(j + 1 - i)
    } else {
        None
    }
}

/// If an e-mail address starts at `i`, the index just past its end.
fn email_end(c: &[char], i: usize) -> Option<usize> {
    let is_local =
        |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '%' | '+' | '-');
    if !c[i].is_ascii_alphanumeric() {
        return None;
    }
    let mut j = i;
    while j < c.len() && is_local(c[j]) {
        j += 1;
    }
    if j >= c.len() || c[j] != '@' {
        return None;
    }
    let mut k = j + 1;
    while k < c.len() && (c[k].is_ascii_alphanumeric() || c[k] == '.' || c[k] == '-') {
        k += 1;
    }
    while k > j + 1 && matches!(c[k - 1], '.' | '-') {
        k -= 1;
    }
    let domain = &c[j + 1..k];
    if domain.len() >= 3 && domain.contains(&'.') {
        Some(k)
    } else {
        None
    }
}

/// Index of the `>` that ends the tag starting at `rest[0] == '<'`.
fn find_tag_end(rest: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (idx, ch) in rest.char_indices().skip(1) {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return Some(idx),
            None => {}
        }
    }
    None
}

/// Case-insensitive (ASCII) find; `needle_lower` must already be lowercase.
fn find_ci(hay: &str, needle_lower: &str) -> Option<usize> {
    hay.to_ascii_lowercase().find(needle_lower)
}

// ----------------------------------------------------------------------
// Saving snapshots during a run, and sanitizing a file on its own
// ----------------------------------------------------------------------

/// Writes sanitized copies of the pages a run receives into a folder.
/// The raw page is never written.
pub struct Snapshots {
    dir: PathBuf,
    sanitizer: Sanitizer,
    saved: u32,
    redactions: usize,
}

impl Snapshots {
    /// `secrets` are things that must never appear (e-mail address, password).
    pub fn new(dir: &str, secrets: &[&str]) -> Result<Self, BoxError> {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join("_about.txt"),
            "Sanitized page snapshots from a pfsgames run.\n\
             Names, e-mail addresses, IDs, tokens and dates were replaced, and scripts\n\
             and comments removed. The page structure is unchanged.\n\
             This is best-effort: skim a file before sharing it.\n",
        )?;
        let mut sanitizer = Sanitizer::new();
        for s in secrets {
            sanitizer.add_secret(s);
        }
        Ok(Self {
            dir,
            sanitizer,
            saved: 0,
            redactions: 0,
        })
    }

    /// Sanitize `html` and save it as `NN_label.html`.
    pub fn save(&mut self, label: &str, html: &str) -> Result<PathBuf, BoxError> {
        let (clean, redacted) = self.sanitizer.sanitize_page(html);
        self.redactions += redacted;
        self.saved += 1;
        let safe_label: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        let path = self
            .dir
            .join(format!("{:02}_{}.html", self.saved, safe_label));
        std::fs::write(&path, clean)?;
        Ok(path)
    }

    pub fn summary(&self) -> String {
        let mut s = format!(
            "Saved {} sanitized page(s) to {}. Skim them before sharing.",
            self.saved,
            self.dir.display()
        );
        if self.redactions > 0 {
            s.push_str(&format!(
                " ({} leftover private value(s) were also blanked out.)",
                self.redactions
            ));
        }
        s
    }
}

/// Sanitize one saved page, writing `<name>.sanitized.html` next to it.
pub fn sanitize_file(path: &str) -> Result<PathBuf, BoxError> {
    let bytes = std::fs::read(path)?;
    let html = String::from_utf8_lossy(&bytes);
    let (clean, _) = Sanitizer::new().sanitize_page(&html);
    let source = PathBuf::from(path);
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("page");
    let out = source.with_file_name(format!("{stem}.sanitized.html"));
    std::fs::write(&out, clean)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates;
    use crate::scrape::{fill_in_player_ids, scrape_characters};

    fn san() -> Sanitizer {
        Sanitizer::with_week_shift(100)
    }

    fn clean(s: &mut Sanitizer, html: &str) -> String {
        s.sanitize_page(html).0
    }

    const LANDING: &str = r#"<html><body><div id="roster">My Characters
        # 263598-1 PFS(2ed) <a href="/c/1">Zelda Quill</a> Dark Archive: 26 Fame: 26 Edit Show Sessions
        # 263598-2 SFS2 <a href="/c/2">Mox Finch</a> Fame: 3 Edit Show Sessions
        </div></body></html>"#;

    #[test]
    fn people_and_titles_in_links_are_scrambled_but_site_paths_survive() {
        let mut s = san();
        let out = clean(
            &mut s,
            r#"<a href="/organizedplay/myAccount/sessions?player=AlexExample&scenario=TheLostFalcons">x</a>"#,
        );
        assert!(
            !out.contains("AlexExample") && !out.contains("LostFalcons"),
            "{out}"
        );
        assert!(
            out.contains("organizedplay/myAccount/sessions?player="),
            "{out}"
        );
    }

    #[test]
    fn names_and_ids_are_scrambled_but_the_scraper_still_works() {
        let mut s = san();
        let out = clean(&mut s, LANDING);
        for secret in ["Zelda", "Quill", "Mox", "Finch", "263598"] {
            assert!(!out.contains(secret), "{secret} leaked: {out}");
        }
        let chars = scrape_characters(&out);
        assert_eq!(chars.len(), 2);
        assert_eq!(chars[0].game_version, "PFS(2ed)");
        assert_eq!(chars[0].factions.len(), 2);
        assert_eq!(chars[1].game_version, "SFS2");
        assert_ne!(chars[0].name, "Zelda Quill");
        // same length as the original ID, same suffix
        assert_eq!(chars[0].number.len(), "263598-1".len());
        assert!(chars[0].number.ends_with("-1"));
    }

    #[test]
    fn the_same_name_and_id_map_the_same_way_on_every_page() {
        let mut s = san();
        let landing = clean(&mut s, LANDING);
        let chars = scrape_characters(&landing);

        let sessions = r#"<table><tr><td>Sat, Oct 3, 2026</td><td>Gary Gamemaster</td>
            <td>263598</td><td>Zelda Quill</td></tr></table>"#;
        let out = clean(&mut s, sessions);
        assert!(out.contains(&chars[0].name), "name mapping differs: {out}");
        let left = chars[0].number.split('-').next().unwrap();
        assert!(out.contains(left), "ID mapping differs: {out}");
        assert!(!out.contains("Gary") && !out.contains("Gamemaster"));

        // and the GM-row fix-up still finds the character by name
        let mut rows = vec![{
            let mut r = vec![String::new(); 12];
            r[7] = left.to_string();
            r[8] = chars[0].name.to_lowercase();
            r
        }];
        fill_in_player_ids(&mut rows, &chars);
        assert_eq!(rows[0][7], chars[0].number);
    }

    #[test]
    fn dates_move_by_whole_weeks_and_still_parse() {
        let mut s = san();
        let out = clean(
            &mut s,
            "<td>Sat, Oct 3, 2026</td><td>Sat, Mar 15, 2025</td>",
        );
        assert!(!out.contains("Oct 3, 2026") && !out.contains("Mar 15, 2025"));
        let today = NaiveDate::from_ymd_opt(2030, 1, 1).unwrap();
        let dates_found: Vec<_> = out
            .split("<td>")
            .filter_map(|p| p.split("</td>").next())
            .filter(|t| !t.is_empty())
            .map(|t| dates::parse_date(t, today).expect("still a valid date with matching weekday"))
            .collect();
        assert_eq!(dates_found.len(), 2);
        // the gap between the two dates is preserved
        assert_eq!((dates_found[0] - dates_found[1]).num_days(), 567);
    }

    #[test]
    fn iso_dates_in_attributes_move_too() {
        let mut s = san();
        let out = clean(&mut s, r#"<time datetime="2026-10-03">x</time>"#);
        assert!(!out.contains("2026-10-03"), "{out}");
        assert!(out.contains("datetime=\""));
    }

    #[test]
    fn emails_become_fake_addresses() {
        let mut s = san();
        let out = clean(
            &mut s,
            r#"<p>Mail jane.doe@example.com today</p><input type="text" value="jane.doe@example.com">"#,
        );
        assert!(
            !out.contains("jane") && !out.contains("example.com"),
            "{out}"
        );
        assert_eq!(out.matches("user1@example.invalid").count(), 2);
    }

    #[test]
    fn tokens_in_links_and_hidden_fields_are_replaced() {
        let mut s = san();
        let out = clean(
            &mut s,
            r#"<form action="/cgi-bin/WebObjects/Store.woa/120/wo/rfyP4Dhdgqh6286KUf23m0/0.0.1.15">
               <input type="hidden" name="o" value="v5748dmtz07mo"></form>"#,
        );
        assert!(!out.contains("rfyP4Dhdgqh6286KUf23m0"), "{out}");
        assert!(!out.contains("v5748dmtz07mo"), "{out}");
        // but the structure around them is intact
        assert!(
            out.contains("WebObjects") && out.contains("Store.woa") && out.contains("name=\"o\"")
        );
    }

    #[test]
    fn structure_classes_and_scraper_words_survive() {
        let mut s = san();
        let out = clean(
            &mut s,
            r#"<div id="results" class="tableBlock section15"><a class="expansion" href="/x">Show Seats</a>
               <th>Date</th><th>Prest. / Rep.</th> <td>Edit</td></div>"#,
        );
        for keep in [
            "id=\"results\"",
            "class=\"tableBlock section15\"",
            "class=\"expansion\"",
            "Show Seats",
            "<th>Date</th>",
            "Prest. / Rep.",
            "<td>Edit</td>",
        ] {
            assert!(out.contains(keep), "lost {keep}: {out}");
        }
    }

    #[test]
    fn dates_without_a_weekday_move_too() {
        let mut s = san();
        let out = clean(&mut s, "<td>Oct 3, 2017</td><td>Mar 15, 2017</td>");
        assert!(
            !out.contains("Oct 3, 2017") && !out.contains("Mar 15, 2017"),
            "{out}"
        );
        let cells: Vec<&str> = out
            .split("</td>")
            .filter_map(|x| x.strip_prefix("<td>"))
            .collect();
        assert_eq!(cells.len(), 2, "{out}");
        for c in cells {
            assert!(
                chrono::NaiveDate::parse_from_str(c, "%b %e, %Y").is_ok(),
                "not a date: {c}"
            );
        }
    }

    #[test]
    fn scripts_styles_and_comments_are_removed() {
        let mut s = san();
        let out = clean(
            &mut s,
            "<html><!-- secret note --><script>var user='jane';</script><style>.a{}</style><p>hi</p></html>",
        );
        assert!(!out.contains("secret") && !out.contains("jane") && !out.contains(".a{}"));
        assert!(out.contains("<p>"));
    }

    #[test]
    fn entities_survive() {
        let mut s = san();
        let out = clean(&mut s, "<p>Fish &amp; Chips &#169;</p>");
        assert!(out.contains("&amp;") && out.contains("&#169;"), "{out}");
    }

    #[test]
    fn known_site_text_is_left_alone() {
        let mut s = san();
        let out = clean(&mut s, "<a href=\"/x\">Customer Service</a>");
        assert!(out.contains("Customer Service"), "{out}");
    }

    #[test]
    fn secrets_are_blanked_as_a_last_resort() {
        let mut s = san();
        s.add_secret("silver");
        // "Silver" is a word the sanitizer deliberately keeps (a faction name), so
        // the normal rules leave it alone and only the safety net can catch it.
        let (out, redacted) = s.sanitize_page("<td>Silver Crusade</td><td>SILVER</td>");
        assert!(!out.to_lowercase().contains("silver"), "{out}");
        assert_eq!(redacted, 2, "both occurrences should be blanked: {out}");
        assert!(out.contains("REDACTED"));
    }

    #[test]
    fn broken_html_does_not_panic_or_leak() {
        let mut s = san();
        for bad in [
            "<a href=\"unterminated",
            "<div <<>> <b",
            "a < b > c",
            "<!-- never closed",
            "<script>x",
        ] {
            let (out, _) = s.sanitize_page(bad);
            assert!(!out.contains("unterminated"), "{bad} -> {out}");
        }
    }

    #[test]
    fn snapshots_write_only_sanitized_files() {
        let dir = std::env::temp_dir().join("pfsgames_snap_test");
        let _ = std::fs::remove_dir_all(&dir);
        let mut snaps =
            Snapshots::new(dir.to_str().unwrap(), &["jane.doe@example.com", "s3cretpw"]).unwrap();
        let path = snaps.save("Landing", LANDING).unwrap();
        assert!(
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("01_landing")
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("Zelda"));
        assert!(dir.join("_about.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
