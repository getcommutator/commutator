//! The server's own page: sign in with Google or Apple in a browser, then see
//! the account's devices (which machines are online), sign any of them out,
//! or delete the account.
//!
//! A browser gets a session cookie (`HttpOnly`, `SameSite=Lax`, 30 days), not
//! a device: the server keeps only its SHA-256. Lax keeps the cookie off
//! cross-site POSTs, and the POSTs here also check `Origin`, so another site
//! can't remove a device through a signed-in browser.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};

use crate::{App, DeviceView, Kind, SIGN_IN_TTL, SignIn, lock, now, random, sha256_hex, to_google};
use crate::apple::to_apple;

const COOKIE: &str = "commutator_session";

/// The app icon over the page's heading.
const LOGO: &str = r#"<img class="logo" src="/icon.png" width="64" height="64" alt="Commutator">"#;

/// The app icon (128 px), for the logo and the tab: served by the server itself, so a self-hosted one has it too.
pub(crate) async fn icon() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "public, max-age=86400")],
        include_bytes!("../assets/icon.png").as_slice(),
    )
}

/// Google's "G", in its own colours.
const GOOGLE: &str = r##"<svg viewBox="0 0 48 48" aria-hidden="true"><path fill="#EA4335" d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z"/><path fill="#4285F4" d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z"/><path fill="#FBBC05" d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z"/><path fill="#34A853" d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z"/></svg>"##;
/// Apple's logo, for the Sign in with Apple button (white on black).
const APPLE: &str = r##"<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="#fff" d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701"/></svg>"##;
const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);

impl App {
    /// The signed-in user of this browser, if its session is live.
    fn web_user(&self, headers: &HeaderMap) -> Option<String> {
        let token = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .find_map(|pair| pair.trim().strip_prefix(COOKIE)?.strip_prefix('='))?;
        lock(&self.db)
            .query_row(
                "SELECT user_id FROM web_sessions WHERE token_hash = ?1 AND expires > ?2",
                rusqlite::params![sha256_hex(token), now()],
                |row| row.get(0),
            )
            .ok()
    }

    /// Who this browser is signed in as: the name and photo a guest link's
    /// page offers to join with, and the relay vouches for to the host.
    pub(crate) fn web_identity(&self, headers: &HeaderMap) -> Option<Identity> {
        let user = self.web_user(headers)?;
        lock(&self.db)
            .query_row(
                "SELECT name, picture FROM users WHERE id = ?1",
                [user],
                |row| Ok(Identity { name: row.get(0)?, picture: row.get(1)? }),
            )
            .ok()
    }

    fn cookie(&self, value: &str, max_age: u64) -> HeaderValue {
        let secure = if self.config.public_url.starts_with("https://") {
            "; Secure"
        } else {
            ""
        };
        HeaderValue::from_str(&format!(
            "{COOKIE}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
        ))
        .expect("plain cookie")
    }

    /// A POST from this server's own page: same `Origin`, or none (some
    /// browsers omit it on same-origin form posts).
    fn same_origin(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::ORIGIN)
            .is_none_or(|origin| origin.to_str().ok() == Some(self.config.public_url.as_str()))
    }
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct Identity {
    pub name: Option<String>,
    pub picture: Option<String>,
}

/// `/web/me`: this browser's account, for a guest link's page; 204 when
/// it isn't signed in.
pub(crate) async fn me(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    match app.web_identity(&headers) {
        Some(identity) => axum::Json(identity).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

/// A page of this server's to come back to after signing in: a guest
/// link's (`/g/{device}`, its secret kept by the page), nothing else.
fn back_allowed(back: &str) -> bool {
    back.strip_prefix("/g/")
        .is_some_and(|device| !device.is_empty() && device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

/// The provider said who this is: open a browser session and go home, or
/// `back` to the page that sent the browser here.
pub(crate) fn signed_in(app: &App, user: &str, back: Option<&str>) -> Response {
    let token = random();
    let stored = lock(&app.db).execute(
        "INSERT INTO web_sessions (token_hash, user_id, expires) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            sha256_hex(&token),
            user,
            now() + SESSION_TTL.as_secs() as i64
        ],
    );
    if let Err(err) = stored {
        tracing::error!(error = %err, "storing web session");
        return (StatusCode::INTERNAL_SERVER_ERROR, "could not sign in").into_response();
    }
    let mut response = Redirect::to(back.filter(|b| back_allowed(b)).unwrap_or("/account")).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        app.cookie(&token, SESSION_TTL.as_secs()),
    );
    response
}

#[derive(serde::Deserialize)]
pub(crate) struct StartQuery {
    /// `google` or `apple`: the button the sign-in page's visitor pressed.
    provider: Option<String>,
    /// A guest link's page to return to (`/g/{device}`).
    back: Option<String>,
}

/// The page's own sign-in: on to the provider asked for, else the choice.
pub(crate) async fn start(State(app): State<Arc<App>>, Query(q): Query<StartQuery>) -> Response {
    let state = app.remember(SignIn {
        challenge: String::new(),
        name: String::new(),
        kind: Kind::Client,
        redirect: q.back.filter(|b| back_allowed(b)),
        expires: Instant::now() + SIGN_IN_TTL,
        web: true,
    });
    match (q.provider.as_deref(), &app.apple) {
        (Some("apple"), Some(apple)) => to_apple(&app, apple, &state),
        (None, Some(_)) => chooser(&state),
        _ => to_google(&app, &state),
    }
}

/// The two sign-in buttons. Apple's follows its guidelines: black, the logo,
/// "Sign in with Apple".
fn providers(google: &str, apple: Option<&str>) -> String {
    let apple = apple.map_or_else(String::new, |href| {
        format!(r#"<a class="provider apple" href="{href}">{APPLE}<span>Sign in with Apple</span></a>"#)
    });
    format!(
        r#"<div class="providers"><a class="provider" href="{google}">{GOOGLE}<span>Continue with Google</span></a>{apple}</div>"#
    )
}

/// `/auth/start`'s page: continue the sign-in under `state` with either.
pub(crate) fn chooser(state: &str) -> Response {
    // Hex (`random`): nothing to encode.
    let state = format!("state={}", escape(state));
    page(
        "Sign in · Commutator",
        &format!(
            r#"<main>
  {LOGO}
  <h1>Sign in</h1>
  <section class="card">
    {buttons}
    <p class="note">Your coding agents, from any of your devices.</p>
  </section>
</main>"#,
            buttons = providers(
                &format!("/auth/google?{state}"),
                Some(&format!("/auth/apple?{state}"))
            ),
        ),
    )
}

#[derive(serde::Deserialize)]
pub(crate) struct SignedInQuery {
    error: Option<String>,
}

/// Where a computer's `commutator login` sends the browser once it has its
/// token (or failed to get one). Apps on a phone never see it: their
/// sign-in sheet closes on the `commutator://` redirect.
pub(crate) async fn signed_in_page(Query(q): Query<SignedInQuery>) -> Response {
    let (title, text) = if q.error.is_some() {
        (
            "Sign-in didn't finish",
            "Commutator couldn't finish signing in. The terminal says why.",
        )
    } else {
        (
            "You're signed in",
            "Return to Commutator. You can close this tab.",
        )
    };
    page(
        &format!("{title} · Commutator"),
        &format!(
            r#"<main>
  {LOGO}
  <h1>{title}</h1>
  <section class="card"><p class="note first">{text}</p></section>
</main>
<script>window.close()</script>"#
        ),
    )
}

pub(crate) async fn home(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let Some(user) = app.web_user(&headers) else {
        return page(
            "Sign in · Commutator",
            &format!(
                r#"<main>
  {LOGO}
  <h1>Sign in</h1>
  <section class="card">
    {buttons}
    <p class="note">Your coding agents, from any of your devices.</p>
  </section>
</main>"#,
                buttons = providers(
                    "/auth/web?provider=google",
                    app.apple.as_ref().map(|_| "/auth/web?provider=apple")
                ),
            ),
        );
    };
    let email = app.user_view(&user).map(|u| u.email).unwrap_or_default();
    let devices = match app.devices_of(&user, "") {
        Ok(devices) => devices,
        Err(err) => return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    };
    let list = if devices.is_empty() {
        format!(
            r#"<p class="empty">No devices yet. On a computer, run<br><code>commutator login {}</code></p>"#,
            escape(&app.config.public_url)
        )
    } else {
        let now = now();
        devices.iter().map(|d| row(d, now)).collect::<String>()
    };
    page(
        "Devices · Commutator",
        &format!(
            r#"<main>
  {LOGO}
  <h1>Devices</h1>
  <section class="card list"><ul>{list}</ul></section>
  <form class="account" method="post" action="/web/sign-out">
    <span>{email}</span><span aria-hidden="true">·</span><button class="link">Sign out</button>
  </form>
  <form class="account" method="post" action="/web/delete-account" onsubmit="return confirm('Delete your Commutator account? Every device is signed out and the account is gone for good. This can\'t be undone.')">
    <button class="link danger">Delete account</button>
  </form>
</main>"#,
            email = escape(&email),
        ),
    )
}

fn row(device: &DeviceView, now: i64) -> String {
    let status = match (device.kind, device.online) {
        (Kind::Machine, true) => "Online".to_owned(),
        _ => format!("Seen {}", ago(now - device.last_seen)),
    };
    let kind = match device.kind {
        Kind::Machine => "Computer",
        Kind::Client => "App",
    };
    format!(
        r#"<li>
  <span class="dot{online}" aria-hidden="true"></span>
  <div class="info"><strong>{name}</strong><span class="muted">{kind} · {status}</span></div>
  <form method="post" action="/web/devices/{id}/remove" onsubmit="return confirm('Sign {name_js} out? It will have to sign in again.')">
    <button class="link danger">Remove</button>
  </form>
</li>"#,
        online = if device.online { " on" } else { "" },
        name = escape(&device.name),
        name_js = escape(&device.name.replace(['\'', '\\'], "")),
        id = escape(&device.id),
    )
}

/// "just now", "5 minutes ago", "3 hours ago", "2 days ago".
fn ago(seconds: i64) -> String {
    let unit = |n: i64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    match seconds.max(0) {
        s if s < 60 => "just now".to_owned(),
        s if s < 3600 => unit(s / 60, "minute"),
        s if s < 86400 => unit(s / 3600, "hour"),
        s => unit(s / 86400, "day"),
    }
}

pub(crate) async fn remove_device(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let Some(user) = app.web_user(&headers).filter(|_| app.same_origin(&headers)) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    match app.remove_device_of(&user, &id) {
        Ok(_) => Redirect::to("/account").into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

pub(crate) async fn sign_out(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !app.same_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(user) = app.web_user(&headers) {
        // ponytail: ends every browser session of the account, not just this one.
        let _ = lock(&app.db).execute("DELETE FROM web_sessions WHERE user_id = ?1", [&user]);
    }
    let mut response = Redirect::to("/account").into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, app.cookie("", 0));
    response
}

/// Delete the browser's account (App Store 5.1.1(v)), then sign it out.
pub(crate) async fn delete_account(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let Some(user) = app.web_user(&headers).filter(|_| app.same_origin(&headers)) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if let Err(err) = app.delete_account(&user) {
        return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
    }
    let mut response = page(
        "Account deleted · Commutator",
        &format!(
            r#"<main>
  {LOGO}
  <h1>Account deleted</h1>
  <section class="card"><p class="note first">Your account, its devices and their sign-ins are gone. Signing in again starts a new account.</p></section>
</main>"#
        ),
    );
    response
        .headers_mut()
        .insert(header::SET_COOKIE, app.cookie("", 0));
    response
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page(title: &str, body: &str) -> Response {
    let mut response = Html(format!(
        r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<link rel="icon" href="/icon.png">
<style>
:root {{ color-scheme: dark; --bg:#000; --card:#1b1b1b; --line:#2e2e2e; --fg:#ededed; --muted:#8f8f8f; --hover:#262626; --ok:#3ecf8e; --danger:#ff6b6b; --focus:#7c6cf2; }}
* {{ box-sizing: border-box; }}
body {{ margin:0; min-height:100vh; background:var(--bg); color:var(--fg); font:15px/1.5 Inter, ui-sans-serif, system-ui, -apple-system, sans-serif; -webkit-font-smoothing:antialiased; }}
main {{ width:100%; max-width:440px; margin:0 auto; padding:96px 16px 48px; display:flex; flex-direction:column; align-items:center; }}
.logo {{ width:64px; height:64px; border-radius:14px; }}
h1 {{ margin:16px 0 24px; font-size:22px; font-weight:500; letter-spacing:-.01em; }}
.card {{ width:100%; background:var(--card); border-radius:16px; padding:48px; }}
.card.list {{ padding:8px; }}
.provider {{ display:flex; align-items:center; justify-content:center; gap:10px; height:40px; border:1px solid var(--line); border-radius:6px; color:var(--fg); text-decoration:none; font-weight:500; transition:background .15s; }}
.provider:hover {{ background:var(--hover); }}
.provider svg {{ width:16px; height:16px; }}
.providers {{ display:flex; flex-direction:column; gap:12px; }}
.provider.apple {{ background:#000; border-color:#000; color:#fff; font-family:-apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif; }}
.provider.apple:hover {{ background:#111; }}
.provider.apple svg {{ width:15px; height:18px; margin-top:-2px; }}
a:focus-visible, button:focus-visible {{ outline:2px solid var(--focus); outline-offset:2px; }}
.note.first {{ margin:0; }}
.note {{ margin:24px 0 0; text-align:center; color:var(--muted); font-size:14px; }}
ul {{ list-style:none; margin:0; padding:0; }}
li {{ display:flex; align-items:center; gap:14px; padding:12px 16px; border-radius:10px; }}
li:hover {{ background:var(--hover); }}
li form {{ margin:0 0 0 auto; }}
.info {{ display:flex; flex-direction:column; min-width:0; }}
.info strong {{ font-weight:500; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }}
.muted {{ color:var(--muted); font-size:13px; }}
.dot {{ flex:none; width:8px; height:8px; border-radius:50%; background:#4a4a4a; }}
.dot.on {{ background:var(--ok); box-shadow:0 0 0 3px rgba(62,207,142,.15); }}
button.link {{ background:none; border:0; padding:4px; font:inherit; font-size:14px; color:var(--muted); cursor:pointer; }}
button.link:hover {{ color:var(--fg); }}
button.danger:hover {{ color:var(--danger); }}
.empty {{ margin:0; padding:32px 24px; text-align:center; color:var(--muted); }}
code {{ display:inline-block; margin-top:8px; font:13px ui-monospace, SFMono-Regular, monospace; color:var(--fg); background:#000; padding:4px 8px; border-radius:6px; }}
.account {{ display:flex; gap:8px; align-items:center; margin-top:24px; color:var(--muted); font-size:14px; }}
.account + .account {{ margin-top:4px; }}
@media (max-width:480px) {{ main {{ padding-top:64px; }} .card {{ padding:32px 24px; }} }}
</style>
<body>
{body}
</body>
</html>"#
    ))
    .into_response();
    // The page lists who's signed in: never cache it.
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(dir: &std::path::Path) -> Arc<App> {
        App::open(
            crate::Config {
                public_url: "https://commutator.example".into(),
                google_client_id: "id".into(),
                google_client_secret: "secret".into(),
                ice_servers: Vec::new(),
                apple: None,
            },
            &dir.join("db"),
        )
        .unwrap()
    }

    async fn body(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn a_signed_in_browser_sees_and_removes_its_devices() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let me = app.upsert_user("sub", "me@example.com", None).unwrap();
        let (laptop, _) = app
            .create_device(&me, "<b>laptop</b>", Kind::Machine, None)
            .unwrap();

        // Signed out: the sign-in page.
        let page = body(home(State(app.clone()), HeaderMap::new()).await).await;
        assert!(page.contains("Continue with Google"));

        let signed = signed_in(&app, &me, None);
        let cookie = signed.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(
            cookie.contains("HttpOnly")
                && cookie.contains("Secure")
                && cookie.contains("SameSite=Lax")
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(cookie.split(';').next().unwrap()).unwrap(),
        );

        let page = body(home(State(app.clone()), headers.clone()).await).await;
        assert!(page.contains("&lt;b&gt;laptop&lt;/b&gt;") && !page.contains("<b>laptop"));

        // Another site's form can't remove it.
        let mut cross = headers.clone();
        cross.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        let refused = remove_device(State(app.clone()), UrlPath(laptop.clone()), cross).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        assert!(app.owner_of(&laptop).is_some());

        let mut own = headers.clone();
        own.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://commutator.example"),
        );
        remove_device(State(app.clone()), UrlPath(laptop.clone()), own.clone()).await;
        assert!(app.owner_of(&laptop).is_none());

        sign_out(State(app.clone()), own).await;
        assert!(app.web_user(&headers).is_none());
    }

    #[test]
    fn names_are_escaped_and_ages_read_naturally() {
        assert_eq!(
            escape(r#"<a href="x">'"#),
            "&lt;a href=&quot;x&quot;&gt;&#39;"
        );
        assert_eq!(ago(5), "just now");
        assert_eq!(ago(60), "1 minute ago");
        assert_eq!(ago(7200), "2 hours ago");
        assert_eq!(ago(3 * 86400), "3 days ago");
    }
}
