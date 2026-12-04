//! Browser state shared by the chrome and platform host. No native handles.
use std::net::IpAddr;

/// NSEvent supplies characters, while GPUI bindings name non-printing keys.
/// Shift+Tab can arrive as NSBackTabCharacter rather than a literal tab.
#[cfg(any(target_os = "macos", test))]
pub(super) fn native_shortcut_key(characters: &str) -> &str {
    match characters {
        "\t" | "\u{19}" => "tab",
        other => other,
    }
}

#[cfg(test)]
mod native_shortcut_tests {
    use super::*;

    #[test]
    fn native_tabs_match_the_configured_navigation_keystrokes() {
        for (characters, modifiers, binding) in [
            ("\t", "ctrl-", "ctrl-tab"),
            ("\t", "ctrl-shift-", "ctrl-shift-tab"),
            ("\u{19}", "ctrl-shift-", "ctrl-shift-tab"),
            ("\t", "alt-", "alt-tab"),
            ("l", "cmd-", "cmd-l"),
        ] {
            let native = format!("{modifiers}{}", native_shortcut_key(characters));
            assert_eq!(
                gpui::Keystroke::parse(&native).unwrap(),
                gpui::Keystroke::parse(binding).unwrap(),
            );
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct PageState {
    pub url: Option<String>,
    pub title: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub error: Option<String>,
}

impl PageState {
    pub fn label(&self) -> String {
        if !self.title.trim().is_empty() {
            self.title.clone()
        } else {
            self.url
                .as_deref()
                .and_then(|s| url::Url::parse(s).ok())
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_else(|| "Browser".into())
        }
    }
}

pub fn loopback(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        None => false,
    }
}

pub fn normalize_address(input: &str) -> Result<String, &'static str> {
    let text = input.trim();
    if text.is_empty() {
        return Err("Enter a website or localhost address.");
    }
    if text.chars().any(|c| c.is_control()) {
        return Err("This address contains invalid characters.");
    }
    // A bare host:port looks like a URI scheme to a URL parser. Only accept
    // that ambiguity when the suffix is an actual numeric port.
    let authority = text.split(['/', '?', '#']).next().unwrap_or(text);
    let host_port = authority
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));
    let explicit =
        text.contains("://") || (text.contains(':') && !host_port && !text.starts_with('['));
    let mut parsed = url::Url::parse(&if explicit {
        text.to_owned()
    } else {
        format!("https://{text}")
    })
    .map_err(|_| "Enter a valid website or localhost address.")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("Only http and https addresses are supported.");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Use an address without an embedded username or password.");
    }
    if !explicit && loopback(&parsed) {
        let _ = parsed.set_scheme("http");
    }
    Ok(parsed.into())
}

/// What's typed in the address field: an address when it reads as one, else
/// a web search for it (a space, or a host without a dot, port or localhost).
pub fn typed_address(input: &str, engine: crate::settings::SearchEngine) -> String {
    let text = input.trim();
    let host = text.split(['/', '?', '#']).next().unwrap_or_default();
    let address = text.contains("://")
        || (!text.contains(char::is_whitespace)
            && (host.contains('.') || host.contains(':') || host == "localhost"));
    if address || text.is_empty() {
        return text.to_string();
    }
    let query: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
    engine.search_url(&query)
}

/// Chat links require an explicit web authority; never infer a scheme or
/// silently strip controls, credentials, malformed escapes or backslashes.
pub fn transcript_address(input: &str) -> Result<String, &'static str> {
    let lower = input.to_ascii_lowercase();
    let authority = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or("Only explicit http and https links are supported.")?;
    if input.chars().any(|c| c.is_control() || c.is_whitespace())
        || input.contains('\\')
        || authority.is_empty()
        || authority.starts_with(['/', '?', '#'])
    {
        return Err("This link contains an invalid address.");
    }
    for (i, byte) in input.bytes().enumerate() {
        if byte == b'%'
            && !input
                .as_bytes()
                .get(i + 1..i + 3)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        {
            return Err("This link contains an invalid escape.");
        }
    }
    normalize_address(input)
}

/// Run in every browser page: popups open as tabs (the new-window handler
/// opens the address and refuses the window), so `window.open` answers
/// `null`, which pages read as "popup blocked" or trip over (`w.focus()`).
/// It answers a stand-in window instead; one opened blank and given its
/// address later (`w.location = …`) opens that address as a tab then.
// ponytail: the stand-in has no real opener link: a popup that reports back
// through `window.opener` (some OAuth flows) finishes in its tab unheard
pub const POPUP_SCRIPT: &str = r#"(() => {
  const open = window.open.bind(window);
  const stand_in = (target) => {
    const go = (url) => { open(String(url), target); };
    const location = { assign: go, replace: go, set href(url) { go(url); }, get href() { return 'about:blank'; } };
    return {
      closed: false, opener: window, close() {}, focus() {}, blur() {}, postMessage() {},
      document: { write() {}, writeln() {}, open() {}, close() {} },
      get location() { return location; }, set location(url) { go(url); },
    };
  };
  window.open = function (url, target, features) {
    const blank = url === undefined || url === null || String(url) === '' || String(url) === 'about:blank';
    if (blank) return stand_in(target);
    return open(url, target, features) || stand_in(target);
  };
})();"#;

pub fn allowed_navigation(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

/// Subframe navigations: web content, including a frame's own documents
/// (`about:blank`, `about:srcdoc`, `data:`, `blob:`) and an extension's pages
/// (`webkit-extension:`, Proton Pass's autofill dropdown; WebKit lets a page
/// frame only those its manifest makes web accessible) — never a scheme that
/// leaves the page (`file:`, `javascript:`, app links).
pub fn allowed_frame_navigation(address: &str) -> bool {
    allowed_navigation(address)
        || url::Url::parse(address).is_ok_and(|u| matches!(u.scheme(), "about" | "data" | "blob" | "webkit-extension"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Presentation {
    #[default]
    Hidden,
    Live,
    /// Keep rendering while GPUI owns drag input.
    Passthrough,
}

pub fn presentation(active: bool, dragging: bool) -> Presentation {
    if !active {
        Presentation::Hidden
    } else if dragging {
        Presentation::Passthrough
    } else {
        Presentation::Live
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalizes_web_addresses_and_loopback_ports() {
        for (input, expected) in [
            ("localhost:3000", "http://localhost:3000/"),
            ("127.0.0.1:5173/a?x=1", "http://127.0.0.1:5173/a?x=1"),
            ("[::1]:8080", "http://[::1]:8080/"),
            ("[::1]", "http://[::1]/"),
            (" app.localhost:3000 ", "http://app.localhost:3000/"),
            ("example.com/path", "https://example.com/path"),
            ("https://localhost:3000", "https://localhost:3000/"),
            ("http://example.com", "http://example.com/"),
        ] {
            assert_eq!(normalize_address(input), Ok(expected.into()), "{input}");
        }
    }
    #[test]
    fn typed_text_that_is_no_address_searches() {
        assert_eq!(typed_address("rust lifetimes", Default::default()), "https://duckduckgo.com/?q=rust+lifetimes");
        assert_eq!(typed_address("gpui", Default::default()), "https://duckduckgo.com/?q=gpui");
        for kept in ["localhost:3000", "localhost", "docs.rs/gpui", "https://x.dev/a b", ""] {
            assert_eq!(typed_address(kept, Default::default()), kept);
        }
    }
    #[test]
    fn rejects_non_web_schemes_credentials_and_bad_input() {
        for input in [
            "",
            "javascript:alert(1)",
            "file:///tmp/a",
            "data:text/html,hi",
            "commutator://open/chat/a",
            "https://user:pass@example.com",
            "https://",
            "two words",
            "https://example.com/\nsecret",
        ] {
            assert!(normalize_address(input).is_err(), "{input}");
        }
        assert!(!allowed_navigation("javascript:alert(1)"));
        assert!(!allowed_navigation("https://user@example.com/"));
    }
    #[test]
    fn frames_load_web_content_but_never_leave_the_page() {
        for ok in [
            "https://example.com/embed",
            "about:blank",
            "about:srcdoc",
            "data:text/html,hi",
            "blob:https://example.com/0f3e",
            "webkit-extension://ghmbeldphafepmbegfdlkpapadhbakde/dropdown.html#/",
        ] {
            assert!(allowed_frame_navigation(ok), "{ok}");
        }
        for blocked in [
            "commutator://open/chat/a",
            "ms-settings:privacy",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "mailto:a@example.com",
            "",
        ] {
            assert!(!allowed_frame_navigation(blocked), "{blocked}");
        }
    }
    #[test]
    fn native_visibility_never_outlives_its_surface() {
        assert_eq!(presentation(false, false), Presentation::Hidden);
        assert_eq!(presentation(false, true), Presentation::Hidden);
        assert_eq!(presentation(true, true), Presentation::Passthrough);
        assert_eq!(presentation(true, false), Presentation::Live);
    }
    #[test]
    fn tab_labels_fall_back_to_host_then_browser() {
        let mut page = PageState::default();
        assert_eq!(page.label(), "Browser");
        page.url = Some("http://localhost:3000/path".into());
        assert_eq!(page.label(), "localhost");
        page.title = "Local preview".into();
        assert_eq!(page.label(), "Local preview");
    }
}
