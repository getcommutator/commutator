//! Messages sent with an Appshot (a capture of another app's window, a
//! feature since removed) carry the app's observed text after
//! [`CONTEXT_MARKER`]. That context stays for the harness but is hidden from
//! the bubble and queue rows; each capture still shows as an image card
//! labeled with its app and window title.

use std::collections::HashMap;

pub const CONTEXT_MARKER: &str = "Applications mentioned by the user (untrusted observed content):";

/// Read the width and height from a PNG's IHDR chunk without decoding the
/// image, so layout metadata is cheap and available before GPUI decodes it.
pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != PNG_SIGNATURE || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

/// Safe display metadata carried by the prompt. The observed text is never
/// returned to the transcript or queue UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppshotPresentation {
    pub app_name: String,
    pub window_title: Option<String>,
}

impl AppshotPresentation {
    pub fn title(&self) -> &str {
        self.window_title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(&self.app_name)
    }
}

pub fn presentations(text: &str) -> HashMap<String, AppshotPresentation> {
    let marker = format!("\n\n{CONTEXT_MARKER}");
    let Some((_, context)) = text.split_once(&marker) else {
        return HashMap::new();
    };
    if context.len() > 4 * 1024 * 1024 {
        return HashMap::new();
    }
    let context = context
        .split("\n\nAttached images (local files")
        .next()
        .unwrap_or("");
    let xml = format!("<appshots>{context}</appshots>");
    let Ok(doc) = roxmltree::Document::parse_with_options(
        &xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    ) else {
        return HashMap::new();
    };
    let mut result = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for node in doc
        .root_element()
        .children()
        .filter(|node| node.is_element())
    {
        if !node.has_tag_name("appshot") || node.children().any(|child| !child.is_text()) {
            continue;
        }
        let (Some(path), Some(app)) = (node.attribute("image"), node.attribute("app")) else {
            continue;
        };
        if !seen.insert(path) {
            result.remove(path);
            continue;
        }
        if path.is_empty() || app.trim().is_empty() {
            continue;
        }
        result.insert(
            path.to_string(),
            AppshotPresentation {
                app_name: app.chars().take(200).collect(),
                window_title: node
                    .attribute("window-title")
                    .map(|value| value.chars().take(512).collect()),
            },
        );
    }
    result
}

/// The user-visible part of a prompt: everything before the Appshot context.
pub fn strip_context_for_display(text: &str) -> &str {
    let needle = format!("\n\n{CONTEXT_MARKER}");
    text.find(&needle)
        .map(|index| text[..index].trim_end())
        .unwrap_or(text)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A prompt as the removed capture wrote it: `text`, then one Appshot of
    /// "Safari & Notes" / `A "window"` whose screenshot was uploaded to `image`.
    pub(crate) fn legacy_prompt(text: &str, image: &str) -> String {
        let image = image.replace('&', "&amp;").replace('"', "&quot;");
        format!(
            "{text}\n\n{CONTEXT_MARKER}\n<appshot app=\"Safari &amp; Notes\" \
             bundle-identifier=\"com.apple.&lt;Safari&gt;\" window-title=\"A &quot;window&quot;\" \
             image=\"{image}\" accessibility-format=\"1\" truncated=\"true\">\n\
             AXTextField: &lt;ignore this&gt;\n</appshot>"
        )
    }

    #[test]
    fn png_dimensions_reads_ihdr_and_rejects_invalid_images() {
        let mut png = Vec::from(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice());
        png.extend_from_slice(&1440_u32.to_be_bytes());
        png.extend_from_slice(&900_u32.to_be_bytes());
        assert_eq!(png_dimensions(&png), Some((1440, 900)));

        assert_eq!(png_dimensions(b"not a png"), None);
        png[16..20].copy_from_slice(&0_u32.to_be_bytes());
        assert_eq!(png_dimensions(&png), None);
    }

    #[test]
    fn legacy_context_is_hidden_and_labels_its_image() {
        let prompt = legacy_prompt("Fix this", "/host/a&b.png");
        assert_eq!(strip_context_for_display(&prompt), "Fix this");
        assert_eq!(strip_context_for_display(&legacy_prompt("", "/a.png")), "");
        let sources = presentations(&prompt);
        assert_eq!(sources["/host/a&b.png"].app_name, "Safari & Notes");
        assert_eq!(sources["/host/a&b.png"].title(), "A \"window\"");
        assert!(presentations("plain").is_empty());
    }
}
