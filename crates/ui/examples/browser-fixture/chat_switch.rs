//! Switching chats while a page holds the keyboard hands it back to GPUI's
//! view, so the composer types: neither the page nor some other AppKit view
//! keeps it.
use super::*;
use gpui::{Entity, WindowHandle};

type Page = Entity<browser::BrowserSurface>;

async fn load(page: &Page, origin: &str, window: WindowHandle<shell::Shell>, cx: &mut AsyncApp) -> anyhow::Result<()> {
    window.update(cx, |_, w, cx| page.update(cx, |b, cx| b.navigate(origin, w, cx)))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(25);
    while !page.read_with(cx, |b, _| !b.page.loading && b.fixture_native_visible()) {
        anyhow::ensure!(std::time::Instant::now() < deadline, "page did not load");
        pause(cx, 50).await;
    }
    pause(cx, 300).await;
    Ok(())
}

/// A real click into whichever page is shown, through AppKit and the monitor.
/// The window may not be key yet on a busy desktop: retry.
async fn click_into(pages: &[&Page], cx: &mut AsyncApp) -> anyhow::Result<()> {
    let Some(page) = pages.iter().find(|p| p.read_with(cx, |b, _| b.fixture_native_visible())) else {
        return Ok(());
    };
    let (left, top) = page.read_with(cx, |b, _| b.fixture_origin());
    for _ in 0..10 {
        cx.update(|cx| cx.activate(true));
        page.read_with(cx, |b, _| b.fixture_click((left + 120.) as f64, (top + 200.) as f64));
        pause(cx, 400).await;
        if page.read_with(cx, |b, _| b.fixture_focused()) {
            return Ok(());
        }
    }
    anyhow::bail!("click did not focus the page")
}

async fn check(label: &str, page: &Page, window: WindowHandle<shell::Shell>, cx: &mut AsyncApp) -> anyhow::Result<()> {
    pause(cx, 500).await;
    let chrome = page.read_with(cx, |b, _| b.fixture_chrome_focused());
    let composer = window.update(cx, |shell, w, cx| shell.fixture_composer_focused(w, cx))?;
    eprintln!("{label}: AppKit keys on GPUI={chrome}, composer focused={composer}");
    anyhow::ensure!(chrome && composer, "{label}: the composer cannot type");
    Ok(())
}

pub async fn exercise(
    window: WindowHandle<shell::Shell>,
    state: Entity<state::AppState>,
    origin: &str,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    state.update(cx, |s, cx| {
        s.chats.push(serde_json::from_value(serde_json::json!({"id":"second-chat","deviceId":"local","spaceId":"project","title":"Second chat","archived":false,"createdAt":"2026-09-08T00:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap());
        cx.notify();
    });
    let (_, page) = window.update(cx, |shell, w, cx| shell.fixture_open_browser(None, w, cx))?;
    load(&page, origin, window, cx).await?;
    // A click on GPUI beside the page (the transcript) takes the keys back.
    click_into(&[&page], cx).await?;
    let (left, top) = page.read_with(cx, |b, _| b.fixture_origin());
    page.read_with(cx, |b, _| b.fixture_click((left - 100.) as f64, (top + 200.) as f64));
    pause(cx, 400).await;
    let chrome = page.read_with(cx, |b, _| b.fixture_chrome_focused());
    eprintln!("click beside the page: AppKit keys on GPUI={chrome}");
    anyhow::ensure!(chrome, "a click on GPUI left the keys with the page");
    for chat in ["second-chat", "browser-fixture", "second-chat", "browser-fixture"] {
        click_into(&[&page], cx).await?;
        window.update(cx, |shell, _, cx| shell.fixture_open_chat(chat, cx))?;
        check(&format!("open {chat}"), &page, window, cx).await?;
    }
    // ⌘2 / ⌘1 pressed while the page has the keys.
    for (digit, code) in [("2", 19u16), ("1", 18)] {
        click_into(&[&page], cx).await?;
        page.read_with(cx, |b, _| b.fixture_key(digit, code, objc2_app_kit::NSEventModifierFlags::Command));
        check(&format!("cmd-{digit}"), &page, window, cx).await?;
    }
    // Both chats with a page.
    window.update(cx, |shell, _, cx| shell.fixture_open_chat("second-chat", cx))?;
    pause(cx, 400).await;
    let (_, other) = window.update(cx, |shell, w, cx| shell.fixture_open_browser(None, w, cx))?;
    load(&other, origin, window, cx).await?;
    for chat in ["browser-fixture", "second-chat", "browser-fixture", "second-chat"] {
        click_into(&[&page, &other], cx).await?;
        window.update(cx, |shell, _, cx| shell.fixture_open_chat(chat, cx))?;
        check(&format!("two pages, open {chat}"), &page, window, cx).await?;
    }
    Ok(())
}
