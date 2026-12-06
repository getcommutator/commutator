//! Quote chips, dropped into a composer from the transcript: a passage of a
//! chat message (Mention) or a whole earlier response (Reply), as T3 Code
//! cites them. The draft and the transcript keep the private link; the agent
//! receives the passage itself, or the response's opening and where to read
//! the rest.
use std::ops::Range;

pub const QUOTE_SCHEME: &str = "commutator-quote:";
pub const REPLY_SCHEME: &str = "commutator-reply:";

/// Characters of a response's opening a Reply chip carries.
const OPENING_CHARS: usize = 80;
/// Characters of a passage a chip shows; the link keeps all of it.
const CHIP_CHARS: usize = 40;

pub struct QuoteLink {
    pub range: Range<usize>,
    /// The passage (Mention) or the response's opening (Reply), on one line.
    pub text: String,
    pub chat_id: String,
    pub message_id: String,
    pub reply: bool,
}

impl QuoteLink {
    /// What the chip shows: the text, cut short.
    pub fn label(&self) -> String {
        shorten(&self.text, CHIP_CHARS)
    }
}

/// Chat and message ids are opaque but plain: never a path, query or markup.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

/// One line, so the chip and the agent's text read as a single phrase.
// ponytail: a passage's line breaks fold into spaces; carry it in a side
// record if code excerpts need their shape.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    text.chars().take(max - 1).collect::<String>().trim_end().to_owned() + "…"
}

/// A passage is any text: escape every ASCII punctuation mark (CommonMark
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

fn link(scheme: &str, chat_id: &str, message_id: &str, text: &str) -> Option<String> {
    let text = one_line(text);
    (valid_id(chat_id) && valid_id(message_id) && !text.is_empty())
        .then(|| format!("[{}]({scheme}{chat_id}/{message_id})", escape_label(&text)))
}

/// `[passage](commutator-quote:<chat>/<message>)`: a Mention of `passage`.
pub fn quote_link(chat_id: &str, message_id: &str, passage: &str) -> Option<String> {
    link(QUOTE_SCHEME, chat_id, message_id, passage)
}

/// `[opening](commutator-reply:<chat>/<message>)`: a Reply to the response
/// whose text is `response` (only its opening travels).
pub fn reply_link(chat_id: &str, message_id: &str, response: &str) -> Option<String> {
    link(REPLY_SCHEME, chat_id, message_id, &shorten(&one_line(response), OPENING_CHARS))
}

/// Only decode canonical chip links, never escaped text or code examples.
pub fn quote_links(text: &str) -> Vec<QuoteLink> {
    if !text.contains(QUOTE_SCHEME) && !text.contains(REPLY_SCHEME) {
        return Vec::new();
    }
    let mut open: Option<(Range<usize>, bool, String, String)> = None;
    let mut label = String::new();
    let mut links = Vec::new();
    for (event, range) in pulldown_cmark::Parser::new(text).into_offset_iter() {
        match event {
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. }) => {
                let target = dest_url
                    .strip_prefix(QUOTE_SCHEME)
                    .map(|rest| (false, rest))
                    .or_else(|| dest_url.strip_prefix(REPLY_SCHEME).map(|rest| (true, rest)));
                if let Some((reply, rest)) = target
                    && let Some((chat, message)) = rest.split_once('/')
                    && valid_id(chat)
                    && valid_id(message)
                {
                    open = Some((range, reply, chat.to_owned(), message.to_owned()));
                    label.clear();
                }
            }
            pulldown_cmark::Event::Text(t) | pulldown_cmark::Event::Code(t) if open.is_some() => {
                label.push_str(&t);
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Link) => {
                if let Some((range, reply, chat_id, message_id)) = open.take() {
                    let scheme = if reply { REPLY_SCHEME } else { QUOTE_SCHEME };
                    if link(scheme, &chat_id, &message_id, &label).as_deref() == Some(&text[range.clone()]) {
                        links.push(QuoteLink { range, text: one_line(&label), chat_id, message_id, reply });
                    }
                }
            }
            _ => {}
        }
    }
    links
}

/// Replace each quote chip with text any agent can act on. The durable
/// transcript keeps the chip; only outgoing text changes.
pub fn quote_prompt(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for link in quote_links(text) {
        out.push_str(&text[at..link.range.start]);
        out.push_str(&if link.reply {
            format!(
                "the earlier response that begins \"{}\" (message {} in Commutator chat {}; \
                 read it in full with the Commutator read_chat tool)",
                link.text, link.message_id, link.chat_id
            )
        } else {
            format!(
                "the passage \"{}\" (from message {} in Commutator chat {})",
                link.text, link.message_id, link.chat_id
            )
        });
        at = link.range.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_replies_round_trip_and_reach_the_agent_as_text() {
        let quote = quote_link("c1", "m-2", "Use **the\nindex**").unwrap();
        let text = format!("Why {quote}?");
        let links = quote_links(&text);
        assert_eq!(links.len(), 1);
        assert!(!links[0].reply);
        assert_eq!(links[0].text, "Use **the index**");
        assert_eq!((links[0].chat_id.as_str(), links[0].message_id.as_str()), ("c1", "m-2"));
        assert_eq!(
            quote_prompt(&text),
            "Why the passage \"Use **the index**\" (from message m-2 in Commutator chat c1)?"
        );

        let long = "word ".repeat(40);
        let reply = reply_link("c1", "a1", &long).unwrap();
        let links = quote_links(&reply);
        assert!(links[0].reply);
        assert!(links[0].text.ends_with('…') && links[0].text.chars().count() <= OPENING_CHARS);
        assert!(links[0].label().chars().count() <= CHIP_CHARS);
        assert!(quote_prompt(&reply).contains("read_chat"));
    }

    #[test]
    fn only_canonical_links_become_chips() {
        assert!(quote_link("../x", "m", "t").is_none());
        assert!(quote_link("c", "m", "  ").is_none());
        let link = quote_link("c1", "m1", "text").unwrap();
        for literal in [
            format!("`{link}`"),
            format!("\\{link}"),
            "[x](commutator-quote:c1)".to_owned(),
            "[x](commutator-quote:c 1/m1)".to_owned(),
        ] {
            assert!(quote_links(&literal).is_empty(), "{literal}");
        }
    }
}
