//! Guest chips: who wrote a message that came through a guest link
//! (Settings → Labs). The transcript keeps `[name](commutator-guest:guest)`
//! at the start of the message and shows it as a chip; the agent receives
//! `name (guest):` in its place, so it knows who asked.
use std::ops::Range;

pub const GUEST_MENTION_SCHEME: &str = "commutator-guest:";
const GUEST_URL: &str = "commutator-guest:guest";

pub struct GuestMention {
    pub range: Range<usize>,
    pub name: String,
}

/// A name is any text: escape every ASCII punctuation mark (CommonMark
/// allows it for all of them) so none of it reads as markup in the label.
fn escape_label(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn clean_name(name: &str) -> String {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        "Guest".into()
    } else {
        name
    }
}

/// `[name](commutator-guest:guest)`.
pub fn guest_mention_link(name: &str) -> String {
    format!("[{}]({GUEST_URL})", escape_label(&clean_name(name)))
}

/// A guest's message as the chat keeps it: their chip, then what they wrote.
pub fn guest_message(name: &str, text: &str) -> String {
    format!("{} {text}", guest_mention_link(name))
}

/// Only canonical chip links, never escaped text or code examples.
pub fn guest_mentions(text: &str) -> Vec<GuestMention> {
    if !text.contains(GUEST_MENTION_SCHEME) {
        return Vec::new();
    }
    let mut open: Option<Range<usize>> = None;
    let mut name = String::new();
    let mut mentions = Vec::new();
    for (event, range) in pulldown_cmark::Parser::new(text).into_offset_iter() {
        match event {
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. })
                if dest_url.as_ref() == GUEST_URL =>
            {
                open = Some(range);
                name.clear();
            }
            pulldown_cmark::Event::Text(text) if open.is_some() => name.push_str(&text),
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Link) => {
                if let Some(range) = open.take()
                    && guest_mention_link(&name) == text[range.clone()]
                {
                    mentions.push(GuestMention {
                        range,
                        name: clean_name(&name),
                    });
                }
            }
            _ => {}
        }
    }
    mentions
}

/// Each guest chip as `name (guest):`. The transcript keeps the chip; only
/// outgoing text changes.
pub fn guest_mention_prompt(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for mention in guest_mentions(text) {
        out.push_str(&text[at..mention.range.start]);
        out.push_str(&format!("{} (guest):", mention.name));
        at = mention.range.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guest_chip_round_trips_and_reaches_the_agent_as_their_name() {
        let message = guest_message("Egor *K*", "Images don't show");
        let mentions = guest_mentions(&message);
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].name, "Egor *K*");
        assert_eq!(mentions[0].range.start, 0);
        assert_eq!(
            guest_mention_prompt(&message),
            "Egor *K* (guest): Images don't show"
        );
        // Not a chip: another link, or one written by hand with a different label form.
        assert!(guest_mentions("[x](https://example.com)").is_empty());
        assert!(guest_mentions("`[Egor](commutator-guest:guest)`").is_empty());
        assert_eq!(guest_mention_prompt("plain"), "plain");
    }
}
