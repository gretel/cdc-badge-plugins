//! \file
//! \brief Text search over title, track and room of the loaded schedule.

use alloc::string::String;
use alloc::vec::Vec;

use super::model::Schedule;

/// First byte of a UTF-8 character of several bytes is at least this one.
const UTF8_LEAD_MIN: usize = 0xC0;

/// \brief Spellings an umlaut is compared in: its base vowel, or that vowel plus `e`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    Base,
    Digraph,
}

/// \brief Lower case ASCII spelling of a lower case letter with accent; `None` for other characters.
fn unaccented(c: char, spelling: Spelling) -> Option<&'static str> {
    if c.is_ascii() {
        return None;
    }
    let umlaut = |base, digraph| match spelling {
        Spelling::Base => base,
        Spelling::Digraph => digraph,
    };
    Some(match c {
        'ä' => umlaut("a", "ae"),
        'ö' => umlaut("o", "oe"),
        'ü' => umlaut("u", "ue"),
        'ß' => "ss",
        'à' | 'á' | 'â' | 'ã' | 'å' => "a",
        'ç' => "c",
        'è' | 'é' | 'ê' | 'ë' => "e",
        'ì' | 'í' | 'î' | 'ï' => "i",
        'ñ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ø' => "o",
        'ù' | 'ú' | 'û' => "u",
        _ => return None,
    })
}

/// \brief Lower case of a character; the first one when there are several.
fn lower(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

fn folded(text: &str, spelling: Spelling) -> String {
    let mut out = String::new();
    for c in text.chars().map(lower) {
        match unaccented(c, spelling) {
            Some(s) => out.push_str(s),
            None => out.push(c),
        }
    }
    out
}

/// \brief Search word in lower case without accents, in both spellings.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Word {
    base: String,
    digraph: String,
    /// Bytes at which a match can start: the first letter in both cases and every accented character.
    starts: [bool; 256],
}

impl Word {
    fn new(word: &str) -> Self {
        let base = folded(word, Spelling::Base);
        let mut starts = [false; 256];
        starts[UTF8_LEAD_MIN..].fill(true);
        // Both spellings start with the same byte.
        if let Some(b) = base.bytes().next() {
            starts[usize::from(b)] = true;
            starts[usize::from(b.to_ascii_uppercase())] = true;
        }
        Self {
            base,
            digraph: folded(word, Spelling::Digraph),
            starts,
        }
    }

    /// \brief Whether `text` has the word in one of the spellings; `text` is compared in place.
    fn is_in(&self, text: &str) -> bool {
        let bytes = text.as_bytes();
        let mut from = 0;
        while let Some(n) = bytes[from..]
            .iter()
            .position(|&b| self.starts[usize::from(b)])
        {
            let at = &text[from + n..];
            if starts_with(at, &self.base, Spelling::Base)
                || starts_with(at, &self.digraph, Spelling::Digraph)
            {
                return true;
            }
            from += n + 1;
        }
        false
    }
}

/// \brief Whether folded `text` starts with `word`, for a first character of two letters also from its second one.
fn starts_with(text: &str, word: &str, spelling: Spelling) -> bool {
    rest_starts_with(text, word.as_bytes(), spelling)
        || second_letter(text, spelling).is_some_and(|(second, rest)| {
            word.as_bytes()[0] == second && rest_starts_with(rest, &word.as_bytes()[1..], spelling)
        })
}

/// \brief Second letter of a first character that folds to two, and the text after that character.
fn second_letter(text: &str, spelling: Spelling) -> Option<(u8, &str)> {
    if text.as_bytes()[0].is_ascii() {
        return None;
    }
    let mut chars = text.chars();
    let letters = unaccented(lower(chars.next()?), spelling)?;
    Some((*letters.as_bytes().get(1)?, chars.as_str()))
}

fn rest_starts_with(text: &str, mut word: &[u8], spelling: Spelling) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(&want) = word.first() {
        match bytes.get(i) {
            None => return false,
            Some(b) if b.is_ascii() => {
                if b.to_ascii_lowercase() != want {
                    return false;
                }
                word = &word[1..];
                i += 1;
            }
            Some(_) => {
                let Some(c) = text[i..].chars().next() else {
                    return false;
                };
                i += c.len_utf8();
                let c = lower(c);
                let mut buf = [0; 4];
                let letters = match unaccented(c, spelling) {
                    Some(s) => s.as_bytes(),
                    None => c.encode_utf8(&mut buf).as_bytes(),
                };
                let n = letters.len().min(word.len());
                if letters[..n] != word[..n] {
                    return false;
                }
                word = &word[n..];
            }
        }
    }
    true
}

/// \brief Running search for the events that have every word of the query in their title, track or room. Case and
///        accents do not count; an umlaut also matches its base vowel and its spelling with `e`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    words: Vec<Word>,
    /// Which rooms and which tracks have the word, for the words looked at so far.
    tables: Vec<(Vec<bool>, Vec<bool>)>,
    /// First event not looked at yet.
    next: usize,
}

impl Search {
    pub fn new(query: &str) -> Self {
        Self {
            words: query.split_whitespace().map(Word::new).collect(),
            tables: Vec::new(),
            next: 0,
        }
    }

    /// \brief Do one part of the search: the rooms and tracks for one word, or, after all words, the next `count`
    ///        events, appending those found to `found` in schedule order. Every call needs the same schedule.
    /// \return Whether the search is complete.
    pub fn step(&mut self, s: &Schedule, count: usize, found: &mut Vec<usize>) -> bool {
        if self.words.is_empty() {
            return true;
        }
        if let Some(w) = self.words.get(self.tables.len()) {
            let hits = |names: &[String]| names.iter().map(|n| w.is_in(n)).collect();
            self.tables.push((hits(&s.rooms), hits(&s.tracks)));
            return false;
        }
        let hit = |table: &[bool], i: u8| table.get(usize::from(i)).copied().unwrap_or(false);
        let end = (self.next + count).min(s.events.len());
        found.extend((self.next..end).filter(|&i| {
            let e = &s.events[i];
            self.words
                .iter()
                .zip(&self.tables)
                .all(|(w, (rooms, tracks))| {
                    hit(rooms, e.room) || hit(tracks, e.track) || w.is_in(&e.title)
                })
        }));
        self.next = end;
        end == s.events.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::IDX_NONE;
    use crate::schedule::model::{DescRef, Event};
    use alloc::vec;

    /// \brief The whole search in steps of `count` events.
    fn search_by(s: &Schedule, query: &str, count: usize) -> Vec<usize> {
        let mut found = Vec::new();
        let mut search = Search::new(query);
        while !search.step(s, count, &mut found) {}
        found
    }

    fn search(s: &Schedule, query: &str) -> Vec<usize> {
        search_by(s, query, s.events.len())
    }

    fn schedule() -> Schedule {
        let ev = |title: &str, room, track| Event {
            key: 0,
            start: 0,
            end: 0,
            room,
            track,
            flags: 0,
            title: title.into(),
            desc: DescRef::default(),
        };
        Schedule {
            rooms: vec!["Fork".into(), "Küche".into()],
            tracks: vec!["Hardware".into()],
            events: vec![
                ev("Löten für Anfänger", 0, 0),
                ev("Loeten am Abend", 1, IDX_NONE),
                ev("Das große Finale", IDX_NONE, IDX_NONE),
                ev("Café Hardware", 0, IDX_NONE),
            ],
            ..Schedule::default()
        }
    }

    #[test]
    fn case_umlauts_and_accents_do_not_count() {
        let s = schedule();
        for (query, want) in [
            ("LÖTEN", vec![0, 1]),
            ("loeten", vec![0, 1]),
            ("loten", vec![0]),
            ("anfaenger", vec![0]),
            ("GROSSE", vec![2]),
            ("große", vec![2]),
            ("cafe", vec![3]),
            ("kuche", vec![1]),
        ] {
            assert_eq!(search(&s, query), want, "{query}");
        }
    }

    #[test]
    fn every_word_matches_in_title_track_or_room() {
        let s = schedule();
        assert_eq!(search(&s, "hardware"), vec![0, 3]);
        assert_eq!(search(&s, " fork  hardware "), vec![0, 3]);
        assert_eq!(search(&s, "hardware loet"), vec![0]);
        assert_eq!(search(&s, "fork finale"), Vec::<usize>::new());
        assert_eq!(search(&s, "  "), Vec::<usize>::new());
    }

    #[test]
    fn steps_find_what_one_pass_finds() {
        let s = schedule();
        for query in ["loeten", "hardware", "a", "nothing"] {
            for count in 1..6 {
                assert_eq!(
                    search_by(&s, query, count),
                    search(&s, query),
                    "{query} {count}"
                );
            }
        }
    }

    #[test]
    fn comparing_in_place_finds_what_comparing_folded_text_finds() {
        let texts = [
            "Löten für Anfänger",
            "LÖTEN & Größe: “Žižek” – 🦊 Straße",
            "Ärger im Übermaß",
            "Café Ñandú, ganz ohne ß",
            "ssß ßss aeä äae oöoe",
            "plain ASCII Text",
        ];
        for text in texts {
            let (base, digraph) = (
                folded(text, Spelling::Base),
                folded(text, Spelling::Digraph),
            );
            let letters: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
            for from in 0..letters.len() {
                for len in 1..=4.min(letters.len() - from) {
                    let part: String = letters[from..from + len].iter().collect();
                    for query in [
                        part.clone(),
                        folded(&part, Spelling::Digraph),
                        folded(&part, Spelling::Base),
                    ] {
                        let w = Word::new(&query);
                        let want = base.contains(&w.base) || digraph.contains(&w.digraph);
                        assert_eq!(w.is_in(text), want, "{text} {query}");
                    }
                }
            }
        }
    }

    #[test]
    fn words_are_found_at_every_place_of_a_text() {
        for (text, word, want) in [
            ("Badge", "badge", true),
            ("LED BADGE", "badge", true),
            ("aab", "ab", true),
            ("bad", "badge", false),
            ("", "a", false),
            ("Straße", "sse", true),
            ("Straße", "se", true),
            ("Bär", "aer", true),
            ("ÜBER", "uber", true),
            ("Žižek", "žižek", true),
        ] {
            assert_eq!(Word::new(word).is_in(text), want, "{text} {word}");
        }
    }
}
