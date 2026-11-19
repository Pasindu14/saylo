//! Saylo "send it": end a dictation with a send phrase and Saylo pastes the
//! text, then presses Enter (the auto-submit key) for you. So a chat message
//! goes out without reaching for the keyboard after letting go of Caps Lock.
//!
//! Only explicit two-word phrases at the very end count. A bare "send" is
//! left alone: "Can you tell me when they send" is ordinary speech.

use once_cell::sync::Lazy;
use regex::Regex;

/// "..., send it." / "... and press enter" / "hit send!" at the end of a take.
/// A comma or dash before the phrase goes with it; a full stop stays, since
/// it ends the message's own last sentence.
static SEND_PHRASE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)[\s,;:-]*(?:\band\s+)?\b(?:send\s+it|send\s+that|send\s+message|send\s+the\s+message|press\s+enter|hit\s+enter|press\s+send|hit\s+send)[\s.!?,]*$",
    )
    .expect("send phrase regex")
});

/// Splits a trailing send phrase off `text`. Returns the text to paste and
/// whether to press Enter after it. The text may come back empty when the
/// whole take was "send it": then only Enter is pressed.
pub fn split(text: &str) -> (String, bool) {
    match SEND_PHRASE.find(text) {
        Some(m) => (text[..m.start()].trim_end().to_string(), true),
        None => (text.to_string(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn trailing_send_phrases_press_enter() {
        assert_eq!(
            split("See you at five, send it."),
            ("See you at five".into(), true)
        );
        assert_eq!(split("ok cool and press enter"), ("ok cool".into(), true));
        assert_eq!(split("Thanks bro. Hit send!"), ("Thanks bro.".into(), true));
        assert_eq!(
            split("On my way. Send message"),
            ("On my way.".into(), true)
        );
    }

    #[test]
    fn a_bare_send_phrase_only_presses_enter() {
        assert_eq!(split("Send it."), (String::new(), true));
        assert_eq!(split("press enter"), (String::new(), true));
    }

    #[test]
    fn ordinary_speech_is_left_alone() {
        assert_eq!(
            split("Tell me when they send"),
            ("Tell me when they send".into(), false)
        );
        assert_eq!(
            split("I'll send it tomorrow morning"),
            ("I'll send it tomorrow morning".into(), false)
        );
        assert_eq!(
            split("Don't press enter yet."),
            ("Don't press enter yet.".into(), false)
        );
        assert_eq!(split("resend it"), ("resend it".into(), false));
    }
}
