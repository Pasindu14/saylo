//! Saylo snippets: say a short cue ("my email"), get a longer text pasted.
//!
//! Matching works on words, not raw characters, so it survives what Whisper and
//! AI cleanup do to the cue: any casing, punctuation added around or between the
//! words ("My email."), and split or joined words ("e-mail" vs "email"). A cue
//! only matches whole words, so "my email" never fires inside "my emailer".
//!
//! When the whole dictation is just the cue, the result is the expansion alone
//! (no stray "." from cleanup). Otherwise the cue is replaced in place and the
//! surrounding text is kept.

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
pub struct Snippet {
    pub id: String,
    /// What you say, e.g. "my email".
    pub trigger: String,
    /// What gets typed, e.g. "pasi@example.com". May span several lines.
    pub expansion: String,
}

/// One word of the text: its folded form and its byte span in the original.
struct Word {
    folded: String,
    start: usize,
    end: usize,
}

/// Letters and digits in any script, plus non-ASCII combining marks (Sinhala
/// and Tamil vowel signs, the virama), which `is_alphanumeric` leaves out.
/// Whitespace and punctuation separate words.
fn is_word_char(c: char) -> bool {
    if c.is_alphanumeric() {
        return true;
    }
    if c.is_whitespace() || c.is_ascii() {
        return false;
    }
    !matches!(
        c,
        '\u{2018}'..='\u{201F}' // curly quotes
            | '\u{2010}'..='\u{2015}' // dashes
            | '\u{2026}' // ellipsis
            | '\u{2022}' | '\u{00B7}' // bullets
            | '\u{00AB}' | '\u{00BB}' // guillemets
            | '\u{3001}' | '\u{3002}' // CJK comma, full stop
            | '\u{FF01}'..='\u{FF0F}' // full-width punctuation
            | '\u{FF1A}'..='\u{FF20}'
    )
}

fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
        match (is_word_char(c), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push(Word {
                    folded: text[s..i].to_lowercase(),
                    start: s,
                    end: i,
                });
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push(Word {
            folded: text[s..].to_lowercase(),
            start: s,
            end: text.len(),
        });
    }
    out
}

/// The cue with separators removed: "My E-mail" → "myemail".
fn folded_key(trigger: &str) -> String {
    trigger
        .chars()
        .filter(|c| is_word_char(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Finds the first run of whole words starting at or after word `from` whose
/// letters, joined, equal `key`. Returns the (first, last) word indices.
fn find_run(words: &[Word], key: &str, from: usize) -> Option<(usize, usize)> {
    for first in from..words.len() {
        let mut joined = String::new();
        for (last, word) in words.iter().enumerate().skip(first) {
            joined.push_str(&word.folded);
            if joined.len() > key.len() || !key.starts_with(joined.as_str()) {
                break;
            }
            if joined == key {
                return Some((first, last));
            }
        }
    }
    None
}

/// Expands every snippet cue found in `text`. Longer cues win over shorter
/// ones they contain ("my work email" before "my email").
#[cfg(test)]
pub fn expand(text: &str, snippets: &[Snippet]) -> String {
    expand_with(text, snippets, || String::new())
}

pub fn expand_with(text: &str, snippets: &[Snippet], clipboard: impl Fn() -> String) -> String {
    let now = chrono::Local::now();
    let mut ordered: Vec<(&Snippet, String)> = snippets
        .iter()
        .map(|s| (s, folded_key(&s.trigger)))
        .filter(|(_, key)| !key.is_empty())
        .collect();
    ordered.sort_by(|a, b| b.1.len().cmp(&a.1.len()));

    let mut result = text.to_string();
    for (snippet, key) in ordered {
        let mut from = 0;
        loop {
            let ws = words(&result);
            let Some((first, last)) = find_run(&ws, &key, from) else {
                break;
            };
            let mut expansion = snippet
                .expansion
                .replace("{{date}}", &now.format("%Y-%m-%d").to_string())
                .replace("{{time}}", &now.format("%H:%M").to_string());
            if expansion.contains("{{spoken}}") && first == 0 {
                let rest = ws
                    .get(last + 1)
                    .map(|w| result[w.start..].trim_end_matches(['.', ',', '!']))
                    .unwrap_or_default();
                let rendered = if expansion.contains("{{clipboard}}") {
                    expansion.replace("{{clipboard}}", &clipboard())
                } else {
                    expansion
                };
                return rendered.replace("{{spoken}}", rest);
            }
            if expansion.contains("{{spoken}}") {
                break;
            }
            if expansion.contains("{{clipboard}}") {
                expansion = expansion.replace("{{clipboard}}", &clipboard())
            }
            // The whole dictation is the cue: give back just the expansion.
            if first == 0 && last == ws.len() - 1 {
                return expansion;
            }
            let (start, end) = (ws[first].start, ws[last].end);
            result.replace_range(start..end, &expansion);
            // Resume after the inserted text so an expansion that contains its
            // own cue can't loop forever.
            let resume_at = start + expansion.len();
            from = words(&result)
                .iter()
                .position(|w| w.start >= resume_at)
                .unwrap_or(usize::MAX);
            if from == usize::MAX {
                break;
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snip(trigger: &str, expansion: &str) -> Snippet {
        Snippet {
            id: trigger.to_string(),
            trigger: trigger.to_string(),
            expansion: expansion.to_string(),
        }
    }

    #[test]
    fn dynamic_fields_are_lazy() {
        let s = [snip("invoice", "Hi {{spoken}}, total {{clipboard}}")];
        assert_eq!(
            expand_with("invoice Pasi.", &s, || "LKR 300".into()),
            "Hi Pasi, total LKR 300"
        );
        assert_eq!(expand_with("hello", &s, || panic!()), "hello");
    }

    #[test]
    fn whole_dictation_becomes_just_the_expansion() {
        let s = [snip("my email", "pasi@example.com")];
        assert_eq!(expand("My email.", &s), "pasi@example.com");
        assert_eq!(expand("  my email  ", &s), "pasi@example.com");
    }

    #[test]
    fn cue_inside_a_sentence_is_replaced_in_place() {
        let s = [snip("my email", "pasi@example.com")];
        assert_eq!(
            expand("You can reach me at my email, any time.", &s),
            "You can reach me at pasi@example.com, any time."
        );
    }

    #[test]
    fn matching_ignores_case_punctuation_and_split_words() {
        let s = [snip("my email", "X")];
        assert_eq!(
            expand("Send it to MY E-MAIL please", &s),
            "Send it to X please"
        );
        assert_eq!(
            expand("send it to my, email please", &s),
            "send it to X please"
        );
    }

    #[test]
    fn cue_never_matches_part_of_a_word() {
        let s = [snip("my email", "X")];
        assert_eq!(expand("check my emailer app", &s), "check my emailer app");
        assert_eq!(expand("enemy email", &s), "enemy email");
    }

    #[test]
    fn longer_cue_wins_over_shorter_one() {
        let s = [
            snip("my email", "home@x.com"),
            snip("my work email", "work@x.com"),
        ];
        assert_eq!(
            expand("use my work email today", &s),
            "use work@x.com today"
        );
        assert_eq!(expand("use my email today", &s), "use home@x.com today");
    }

    #[test]
    fn every_occurrence_is_expanded() {
        let s = [snip("sig", "-- Pasi")];
        assert_eq!(expand("a sig b sig c", &s), "a -- Pasi b -- Pasi c");
    }

    #[test]
    fn expansion_containing_its_own_cue_does_not_loop() {
        let s = [snip("hello", "hello hello")];
        assert_eq!(expand("say hello now", &s), "say hello hello now");
    }

    #[test]
    fn multiline_expansion_is_kept_verbatim() {
        let s = [snip("my address", "12 Main St\nColombo 03")];
        assert_eq!(expand("my address", &s), "12 Main St\nColombo 03");
    }

    #[test]
    fn empty_or_symbol_only_cues_are_ignored() {
        let s = [snip("", "X"), snip("!!", "Y")];
        assert_eq!(expand("hello world", &s), "hello world");
    }

    #[test]
    fn non_ascii_words_match() {
        let s = [snip("ආයුබෝවන්", "Hello")];
        assert_eq!(expand("ආයුබෝවන්", &s), "Hello");
        // In place: the trailing virama must go with the word, not be left behind.
        assert_eq!(expand("ඔයාට ආයුබෝවන් කියන්න", &s), "ඔයාට Hello කියන්න");
    }

    #[test]
    fn curly_quotes_and_dashes_separate_words() {
        let s = [snip("my email", "X")];
        assert_eq!(
            expand("it\u{2019}s \u{201C}my email\u{201D} \u{2014} ok", &s),
            "it\u{2019}s \u{201C}X\u{201D} \u{2014} ok"
        );
    }
}
