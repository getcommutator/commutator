//! The browser tabs' history (Zeron's `browser_data`): one visit per address,
//! newest first, with how often it was opened; kept in the profile's folder
//! and shown in Settings › Browser › History.
use gpui::{App, AppContext, Global};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Most visits kept (the oldest go first).
const MOST_VISITS: usize = 500;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Visit {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// When it was last opened, in seconds since the Unix epoch.
    pub at: i64,
    #[serde(default = "one")]
    pub count: u32,
}

fn one() -> u32 {
    1
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Saved {
    keep: bool,
    visits: Vec<Visit>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { keep: true, visits: Vec::new() }
    }
}

#[derive(Default)]
pub struct History {
    path: Option<PathBuf>,
    saved: Saved,
    /// Sites' icons as read from `browser-icons/`, by host (`None`: it has none).
    icons: std::collections::HashMap<String, Option<std::sync::Arc<gpui::Image>>>,
}

/// A host as a file name: only what a host is made of.
fn icon_file(dir: &std::path::Path, host: &str) -> Option<PathBuf> {
    let host = host.to_ascii_lowercase();
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
        .then(|| dir.join("browser-icons").join(format!("{host}.png")))
}

impl Global for History {}

impl History {
    /// The history, read from the profile's folder the first time it's asked for.
    fn get(cx: &mut App) -> &mut History {
        if !cx.has_global::<History>() {
            let path = crate::settings::data_dir(cx).map(|dir| dir.join("browser-history.json"));
            let saved = path
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default();
            cx.set_global(History { path, saved, icons: Default::default() });
        }
        cx.global_mut::<History>()
    }

    /// Changes the history with `change`, then writes it in the background.
    fn update(cx: &mut App, change: impl FnOnce(&mut Saved) -> bool) {
        if !change(&mut Self::get(cx).saved) {
            return;
        }
        let history = cx.global::<History>();
        let Some(path) = history.path.clone() else { return };
        let Ok(text) = serde_json::to_string(&history.saved) else { return };
        cx.background_spawn(async move {
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(path, text);
        })
        .detach();
    }

    /// The visits, newest first.
    pub fn visits(cx: &mut App) -> &[Visit] {
        &Self::get(cx).saved.visits
    }

    /// Whether pages visited are kept.
    pub fn keeping(cx: &mut App) -> bool {
        Self::get(cx).saved.keep
    }

    pub fn set_keeping(keep: bool, cx: &mut App) {
        Self::update(cx, |s| std::mem::replace(&mut s.keep, keep) != keep);
    }

    /// A tab's page, its load done.
    pub fn visited(url: &str, title: &str, cx: &mut App) {
        let now = chrono::Utc::now().timestamp();
        Self::update(cx, |s| s.keep && s.record(url, title, now));
    }

    /// A tab's icon (a 32px PNG) for the site of `url`, kept for its visits.
    pub fn keep_icon(url: &str, png: Vec<u8>, cx: &mut App) {
        let host = host(url).to_ascii_lowercase();
        let Some(file) = crate::settings::data_dir(cx).and_then(|dir| icon_file(&dir, &host)) else {
            return;
        };
        let image = std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png.clone()));
        Self::get(cx).icons.insert(host, Some(image));
        cx.background_spawn(async move {
            let _ = file.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(file, png);
        })
        .detach();
    }

    /// The icon kept for the site of `url`, if any.
    pub fn icon(url: &str, cx: &mut App) -> Option<std::sync::Arc<gpui::Image>> {
        let host = host(url).to_ascii_lowercase();
        let dir = crate::settings::data_dir(cx);
        Self::get(cx)
            .icons
            .entry(host.clone())
            .or_insert_with(|| {
                let png = std::fs::read(icon_file(&dir?, &host)?).ok()?;
                Some(std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png)))
            })
            .clone()
    }

    pub fn forget(url: &str, cx: &mut App) {
        Self::update(cx, |s| {
            let before = s.visits.len();
            s.visits.retain(|v| v.url != url);
            s.visits.len() != before
        });
    }

    /// The visits since `since` (seconds since the epoch), else all of them.
    pub fn clear(since: Option<i64>, cx: &mut App) {
        Self::update(cx, |s| {
            let before = s.visits.len();
            s.visits.retain(|v| since.is_some_and(|since| v.at < since));
            s.visits.len() != before
        });
    }
}

impl Saved {
    /// `url` opened with `title` at `at`: first in the list, counted once
    /// more. Whether anything changed.
    fn record(&mut self, url: &str, title: &str, at: i64) -> bool {
        let title = Some(title.trim()).filter(|t| !t.is_empty()).map(String::from);
        if let Some(first) = self.visits.first_mut().filter(|v| v.url == url) {
            // The same page again (its title arriving, a reload, its own
            // redirect): one visit, its time and count kept.
            if title.is_none() || first.title == title {
                return false;
            }
            first.title = title;
            return true;
        }
        let count = match self.visits.iter().position(|v| v.url == url) {
            Some(ix) => self.visits.remove(ix).count.saturating_add(1),
            None => 1,
        };
        self.visits.insert(0, Visit { url: url.into(), title, at, count });
        self.visits.truncate(MOST_VISITS);
        true
    }
}

/// An address without its scheme, `www.` and a lone trailing `/`.
pub fn short(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.strip_suffix('/').filter(|r| !r.contains('/')).unwrap_or(rest)
}

/// The host of an address, for its site's initial.
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#', ':']).next().unwrap_or(rest)
}

/// The name a site's initial is taken from: `www.apple.com` → `apple`,
/// `news.bbc.co.uk` → `bbc`.
pub fn site_name(host: &str) -> &str {
    let parts: Vec<&str> = host.split('.').filter(|p| !p.is_empty()).collect();
    let n = parts.len();
    let country = n >= 3 && parts[n - 1].len() == 2 && parts[n - 2].len() <= 3;
    match (n, country) {
        (0, _) => host,
        (_, true) => parts[n - 3],
        (1, _) => parts[0],
        _ => parts[n - 2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_visit_per_address_newest_first_counted() {
        let mut h = Saved::default();
        assert!(h.record("https://a.dev/", "", 10));
        assert!(h.record("https://a.dev/", "A", 20), "its title arrives after the load");
        assert_eq!(h.visits[0], Visit { url: "https://a.dev/".into(), title: Some("A".into()), at: 10, count: 1 });
        assert!(!h.record("https://a.dev/", "A", 30), "a reload is the same visit");
        assert!(!h.record("https://a.dev/", " ", 30), "a title isn't lost to a load without one");
        assert!(h.record("https://b.dev/", "B", 40));
        assert!(h.record("https://a.dev/", "A", 50), "visited again: first, at its new time");
        let seen: Vec<_> = h.visits.iter().map(|v| (v.url.as_str(), v.at, v.count)).collect();
        assert_eq!(seen, [("https://a.dev/", 50, 2), ("https://b.dev/", 40, 1)]);
    }

    #[test]
    fn addresses_read_short_and_sites_by_name() {
        assert_eq!(short("https://www.apple.com/"), "apple.com");
        assert_eq!(short("https://github.com/a/b/"), "github.com/a/b/");
        assert_eq!(host("https://news.bbc.co.uk:443/x?y"), "news.bbc.co.uk");
        assert_eq!(site_name("news.bbc.co.uk"), "bbc");
        assert_eq!(site_name("www.apple.com"), "apple");
        assert_eq!(site_name("localhost"), "localhost");
    }
}
