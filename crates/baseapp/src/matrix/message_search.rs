//! Searching the messages Huddle already holds, for the Home search field.
//!
//! A query is a list of words and "quoted phrases" that must all appear, plus filters:
//! `from:name` keeps one sender's messages and `in:name` keeps one conversation's.
//! Matching ignores case and accents, so `zrob` finds `zrób`.

use std::ops::Range;

/// The most results the main pane lists, newest first.
pub(super) const LIMIT: usize = 200;
/// How much text a result shows before its first match.
const LEAD: usize = 48;
/// How long a result's snippet may get.
const SNIPPET: usize = 220;

#[derive(Default, Debug, PartialEq)]
pub(super) struct Query {
    /// Words and phrases that must all appear in the body, folded.
    pub terms: Vec<String>,
    /// Sender filters, folded; a message matches when any of them does.
    pub from: Vec<String>,
    /// Conversation filters, folded; a message matches when any of them does.
    pub rooms: Vec<String>,
}

impl Query {
    pub fn parse(text: &str) -> Self {
        let mut query = Self::default();
        let mut rest = text.trim_start();
        while !rest.is_empty() {
            let filter = [("from:", 0), ("in:", 1)]
                .into_iter()
                .find_map(|(prefix, kind)| {
                    strip_prefix_folded(rest, prefix).map(|tail| (kind, tail.trim_start()))
                });
            let (into, from) = match filter {
                Some((0, tail)) => (Some(&mut query.from), tail),
                Some((_, tail)) => (Some(&mut query.rooms), tail),
                None => (None, rest),
            };
            let (token, tail) = next_token(from);
            rest = tail.trim_start();
            let token = fold(token).0;
            if token.is_empty() {
                continue;
            }
            into.unwrap_or(&mut query.terms).push(token);
        }
        query
    }

    /// Whether the query asks for anything at all.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.from.is_empty() && self.rooms.is_empty()
    }

    pub fn room_matches(&self, room: &str) -> bool {
        let room = fold(room).0;
        self.rooms.is_empty() || self.rooms.iter().any(|filter| room.contains(filter))
    }

    pub fn sender_matches(&self, name: &str, id: &str) -> bool {
        if self.from.is_empty() {
            return true;
        }
        let name = fold(name).0;
        let id = fold(id).0;
        self.from
            .iter()
            .any(|filter| name.contains(filter) || id.contains(filter))
    }

    /// Whether a conversation's name holds every word, for the sidebar filter.
    pub fn name_matches(&self, name: &str) -> bool {
        let name = fold(name).0;
        self.terms.iter().all(|term| name.contains(term.as_str()))
    }

    /// The byte ranges of `body` that the words cover, or `None` when a word is missing.
    /// A query without words matches any body and highlights nothing.
    pub fn body_matches(&self, body: &str) -> Option<Vec<Range<usize>>> {
        let (folded, starts) = fold(body);
        let mut ranges = Vec::new();
        for term in &self.terms {
            let mut found = false;
            for (at, _) in folded.match_indices(term.as_str()) {
                found = true;
                ranges.push(original(&starts, body, at, at + term.len()));
            }
            if !found {
                return None;
            }
        }
        ranges.sort_by_key(|range| range.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        Some(merged)
    }
}

/// Cuts a long body down to the part around its first match, keeping the highlight
/// ranges in step with the cut text.
pub(super) fn snippet(body: &str, ranges: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    let body = body.trim_end();
    let first = ranges.first().map_or(0, |range| range.start);
    let mut start = first.saturating_sub(LEAD);
    while !body.is_char_boundary(start) {
        start -= 1;
    }
    if start > 0 {
        // Start on a word, not halfway through one.
        if let Some(space) = body[start..first].find(char::is_whitespace) {
            start += space + 1;
        }
    }
    let mut end = (start + SNIPPET).min(body.len());
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let lead = if start > 0 { "…" } else { "" };
    let tail = if end < body.len() { "…" } else { "" };
    let text = format!("{lead}{}{tail}", &body[start..end]).replace('\n', " ");
    let shift = lead.len();
    let ranges = ranges
        .iter()
        .filter(|range| range.start >= start && range.end <= end)
        .map(|range| range.start - start + shift..range.end - start + shift)
        .collect();
    (text, ranges)
}

/// Takes the next word, or the "quoted phrase" when the text opens with a quote.
fn next_token(text: &str) -> (&str, &str) {
    if let Some(rest) = text.strip_prefix('"') {
        return match rest.find('"') {
            Some(end) => (rest[..end].trim(), &rest[end + 1..]),
            None => (rest.trim(), ""),
        };
    }
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    (&text[..end], &text[end..])
}

fn strip_prefix_folded<'a>(token: &'a str, prefix: &str) -> Option<&'a str> {
    token
        .get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &token[prefix.len()..])
}

/// Lowercases text and drops accents one character at a time, so a match in the
/// folded text maps back to the original. Returns the folded text and, for each of its
/// bytes, where the character it came from starts in the original.
fn fold(text: &str) -> (String, Vec<usize>) {
    let mut folded = String::with_capacity(text.len());
    let mut starts = Vec::with_capacity(text.len());
    for (at, character) in text.char_indices() {
        let plain = base(character.to_lowercase().next().unwrap_or(character));
        for _ in 0..plain.len_utf8() {
            starts.push(at);
        }
        folded.push(plain);
    }
    (folded, starts)
}

fn original(starts: &[usize], body: &str, start: usize, end: usize) -> Range<usize> {
    let from = starts[start];
    let last = starts[end - 1];
    let to = last + body[last..].chars().next().map_or(0, char::len_utf8);
    from..to
}

fn base(character: char) -> char {
    match character {
        'ą' | 'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' => 'a',
        'ć' | 'č' | 'ç' => 'c',
        'ď' | 'đ' => 'd',
        'ę' | 'é' | 'è' | 'ê' | 'ë' | 'ě' | 'ē' | 'ė' => 'e',
        'ğ' => 'g',
        'í' | 'ì' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
        'ł' | 'ľ' | 'ĺ' => 'l',
        'ń' | 'ñ' | 'ň' => 'n',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ő' | 'ō' => 'o',
        'ř' | 'ŕ' => 'r',
        'ś' | 'š' | 'ş' | 'ș' => 's',
        'ť' | 'ţ' | 'ț' => 't',
        'ú' | 'ù' | 'û' | 'ü' | 'ů' | 'ű' | 'ū' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ё' => 'е',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_words_phrases_and_filters() {
        let query = Query::parse(r#"Kawa "jutro rano" from:Anna in:"Praca Zespół" from: bob"#);
        assert_eq!(query.terms, vec!["kawa", "jutro rano"]);
        assert_eq!(query.from, vec!["anna", "bob"]);
        assert_eq!(query.rooms, vec!["praca zespol"]);
    }

    #[test]
    fn matching_ignores_case_and_accents() {
        let query = Query::parse("zrob ZOLW");
        let body = "Zrób to, żółw czeka";
        let ranges = query.body_matches(body).unwrap();
        let found: Vec<&str> = ranges.iter().map(|range| &body[range.clone()]).collect();
        assert_eq!(found, vec!["Zrób", "żółw"]);
        assert!(Query::parse("kot").body_matches(body).is_none());
    }

    #[test]
    fn every_word_must_appear() {
        let query = Query::parse("ala kot");
        assert!(query.body_matches("Ala ma kota").is_some());
        assert!(query.body_matches("Ala ma psa").is_none());
    }

    #[test]
    fn filters_check_sender_and_room() {
        let query = Query::parse("from:anna in:praca");
        assert!(query.sender_matches("Anna Nowak", "@an:matrix.org"));
        assert!(!query.sender_matches("Bob", "@bob:matrix.org"));
        assert!(query.room_matches("Praca"));
        assert!(!query.room_matches("Dom"));
    }

    #[test]
    fn snippet_keeps_highlights_on_the_match() {
        let body = format!("{} igła w stogu", "siano ".repeat(30));
        let query = Query::parse("igla");
        let ranges = query.body_matches(&body).unwrap();
        let (text, ranges) = snippet(&body, &ranges);
        assert!(text.starts_with('…'));
        assert_eq!(&text[ranges[0].clone()], "igła");
    }
}
