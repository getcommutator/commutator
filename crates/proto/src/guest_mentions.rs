//! Guest chips: who wrote a message that came through a guest link.
//! The transcript keeps `[name](commutator-guest:guest)`
//! at the start of the message and shows it as a chip; the agent receives
//! `name (guest):` in its place, so it knows who asked.
use std::ops::Range;

pub const GUEST_MENTION_SCHEME: &str = "commutator-guest:";
const GUEST_URL: &str = "commutator-guest:guest";

pub struct GuestMention {
    pub range: Range<usize>,
    pub name: String,
    /// Their profile photo (an https URL), when they joined signed in.
    pub picture: Option<String>,
}

/// The chip's URL: `commutator-guest:guest`, with `?photo=` (percent-encoded)
/// when there's a photo.
fn guest_url(picture: Option<&str>) -> String {
    match picture.filter(|p| p.starts_with("https://")) {
        None => GUEST_URL.into(),
        Some(picture) => {
            let mut url = format!("{GUEST_URL}?photo=");
            for b in picture.bytes() {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    url.push(b as char);
                } else {
                    url.push_str(&format!("%{b:02X}"));
                }
            }
            url
        }
    }
}

/// A chip URL's photo, `None` for a plain chip; `Err` for no chip URL at all.
fn parse_guest_url(url: &str) -> Result<Option<String>, ()> {
    if url == GUEST_URL {
        return Ok(None);
    }
    let encoded = url.strip_prefix(GUEST_URL).and_then(|r| r.strip_prefix("?photo=")).ok_or(())?;
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = encoded.get(i + 1..i + 3).ok_or(())?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| ())?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map(Some).map_err(|_| ())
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

/// `[name](commutator-guest:guest)`, with their photo when there is one.
pub fn guest_mention_link(name: &str, picture: Option<&str>) -> String {
    format!("[{}]({})", escape_label(&clean_name(name)), guest_url(picture))
}

/// A guest's message as the chat keeps it: their chip, then what they wrote.
pub fn guest_message(name: &str, picture: Option<&str>, text: &str) -> String {
    format!("{} {text}", guest_mention_link(name, picture))
}

/// Only canonical chip links, never escaped text or code examples.
pub fn guest_mentions(text: &str) -> Vec<GuestMention> {
    if !text.contains(GUEST_MENTION_SCHEME) {
        return Vec::new();
    }
    let mut open: Option<(Range<usize>, Option<String>)> = None;
    let mut name = String::new();
    let mut mentions = Vec::new();
    for (event, range) in pulldown_cmark::Parser::new(text).into_offset_iter() {
        match event {
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. }) => {
                if let Ok(picture) = parse_guest_url(&dest_url) {
                    open = Some((range, picture));
                    name.clear();
                }
            }
            pulldown_cmark::Event::Text(text) if open.is_some() => name.push_str(&text),
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Link) => {
                if let Some((range, picture)) = open.take()
                    && guest_mention_link(&name, picture.as_deref()) == text[range.clone()]
                {
                    mentions.push(GuestMention {
                        range,
                        name: clean_name(&name),
                        picture,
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
        let message = guest_message("Egor *K*", None, "Images don't show");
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

    #[test]
    fn a_guest_chip_carries_their_photo_but_the_agent_never_sees_it() {
        let photo = "https://lh3.googleusercontent.com/a/x=s96-c(1) b";
        let message = guest_message("Ann", Some(photo), "hi");
        let mentions = guest_mentions(&message);
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].picture.as_deref(), Some(photo));
        assert_eq!(guest_mention_prompt(&message), "Ann (guest): hi");
        // Not https: no photo, a plain chip.
        assert_eq!(guest_message("Ann", Some("javascript:x"), "hi"), guest_message("Ann", None, "hi"));
    }
}
