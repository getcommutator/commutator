//! Sign in with Apple, beside Google: the same pending sign-in (`SignIn`),
//! run as Apple's web flow. `/auth/apple?state` sends the browser to Apple;
//! Apple posts the code back to `/auth/apple/callback` (`form_post`, the only
//! mode that asks for name and email); the server trades it for an ID token
//! with a client secret it signs itself (ES256 with the `.p8` key, like the
//! APNs provider token) and then finishes exactly like Google's callback.

use std::sync::Arc;
use std::time::Instant;

use axum::Form;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;

use crate::{App, fail, finish_sign_in, lock, now, random};

const AUTHORIZE: &str = "https://appleid.apple.com/auth/authorize";
const TOKEN: &str = "https://appleid.apple.com/auth/token";
const ISSUER: &str = "https://appleid.apple.com";

/// Sign in with Apple's settings (Certificates, Identifiers & Profiles).
pub struct AppleConfig {
    /// The Services ID (`client_id`), e.g. `dev.freethinkel.commutator.web`.
    pub services_id: String,
    pub team_id: String,
    /// The Sign in with Apple key's id, and the key itself (`.p8`, PEM).
    pub key_id: String,
    pub key_pem: String,
}

pub(crate) struct Apple {
    services_id: String,
    team_id: String,
    key_id: String,
    key: ring::signature::EcdsaKeyPair,
}

impl Apple {
    pub(crate) fn new(config: AppleConfig) -> anyhow::Result<Self> {
        Ok(Self {
            key: crate::push::p8_key(&config.key_pem)
                .map_err(|err| anyhow::anyhow!("Sign in with Apple key: {err}"))?,
            services_id: config.services_id,
            team_id: config.team_id,
            key_id: config.key_id,
        })
    }

    /// The `client_secret` for the token endpoint: good for five minutes
    /// (Apple allows up to six months).
    fn client_secret(&self) -> anyhow::Result<String> {
        let at = now();
        let claims = serde_json::json!({
            "iss": self.team_id,
            "iat": at,
            "exp": at + 300,
            "aud": ISSUER,
            "sub": self.services_id,
        });
        crate::push::es256_jwt(&self.key, &self.key_id, &claims)
    }
}

/// Who Apple says signed in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AppleUser {
    pub sub: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub is_private_email: bool,
}

/// The ID token's claims. It came straight from Apple over TLS in exchange
/// for our code, so (like Google's userinfo) its signature isn't checked;
/// whom it's for, who issued it and that it's live are.
pub(crate) fn id_token_user(
    id_token: &str,
    services_id: &str,
    at: i64,
) -> anyhow::Result<AppleUser> {
    #[derive(Deserialize)]
    struct Claims {
        iss: String,
        aud: String,
        exp: i64,
        sub: String,
        email: Option<String>,
        email_verified: Option<serde_json::Value>,
        is_private_email: Option<serde_json::Value>,
    }
    // Apple sends these as `true` or `"true"`.
    fn truthy(value: Option<&serde_json::Value>) -> bool {
        matches!(value, Some(serde_json::Value::Bool(true)))
            || value.and_then(|v| v.as_str()) == Some("true")
    }
    let payload = id_token
        .split('.')
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("not a JWT"))?;
    let claims: Claims =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('='))?)?;
    anyhow::ensure!(claims.iss == ISSUER, "issuer {}", claims.iss);
    anyhow::ensure!(claims.aud == services_id, "audience {}", claims.aud);
    anyhow::ensure!(claims.exp > at, "expired");
    Ok(AppleUser {
        email_verified: truthy(claims.email_verified.as_ref()),
        is_private_email: truthy(claims.is_private_email.as_ref()),
        email: claims.email.map(|e| e.to_lowercase()),
        sub: claims.sub,
    })
}

impl App {
    /// The user behind this Apple ID: the one already linked to it; else,
    /// with an email Apple verified, the account that has that email (signed
    /// in with Google, say), now linked; else a new one.
    pub fn upsert_apple_user(
        &self,
        apple_sub: &str,
        email: Option<&str>,
        email_verified: bool,
        name: Option<&str>,
    ) -> anyhow::Result<String> {
        let db = lock(&self.db);
        let linked: Option<String> = db
            .query_row(
                "SELECT id FROM users WHERE apple_sub = ?1",
                [apple_sub],
                |row| row.get(0),
            )
            .ok();
        if let Some(id) = linked {
            // Apple sends the name only on the first sign-in.
            if name.is_some() {
                db.execute(
                    "UPDATE users SET name = ?2 WHERE id = ?1 AND name IS NULL",
                    rusqlite::params![id, name],
                )?;
            }
            return Ok(id);
        }
        if let Some(email) = email.filter(|_| email_verified) {
            let existing: Option<String> = db
                .query_row(
                    "SELECT id FROM users WHERE email = ?1 AND apple_sub IS NULL ORDER BY created LIMIT 1",
                    [email],
                    |row| row.get(0),
                )
                .ok();
            if let Some(id) = existing {
                db.execute(
                    "UPDATE users SET apple_sub = ?2 WHERE id = ?1",
                    rusqlite::params![id, apple_sub],
                )?;
                return Ok(id);
            }
        }
        let id = random();
        // ponytail: `google_sub` is NOT NULL UNIQUE; an Apple-only account
        // holds `apple:<sub>` there until a Google sign-in with its email
        // takes it over (`upsert_user`).
        db.execute(
            "INSERT INTO users (id, google_sub, apple_sub, email, name, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                id,
                format!("apple:{apple_sub}"),
                apple_sub,
                email.unwrap_or_default(),
                name,
                now()
            ],
        )?;
        Ok(id)
    }
}

#[derive(Deserialize)]
pub(crate) struct StateQuery {
    state: String,
}

/// The chooser's Apple button: on to Apple with the pending sign-in's state.
pub(crate) async fn start(State(app): State<Arc<App>>, Query(q): Query<StateQuery>) -> Response {
    let Some(apple) = &app.apple else {
        return fail(
            StatusCode::NOT_FOUND,
            "Sign in with Apple is not set up here",
        );
    };
    if !app.pending(&q.state) {
        return fail(StatusCode::BAD_REQUEST, "this sign-in expired; start again");
    }
    to_apple(&app, apple, &q.state)
}

pub(crate) fn to_apple(app: &App, apple: &Apple, state: &str) -> Response {
    let url = reqwest::Url::parse_with_params(
        AUTHORIZE,
        [
            ("client_id", apple.services_id.as_str()),
            (
                "redirect_uri",
                &format!("{}/auth/apple/callback", app.config.public_url),
            ),
            ("response_type", "code"),
            ("scope", "name email"),
            ("response_mode", "form_post"),
            ("state", state),
        ],
    )
    .expect("static URL");
    Redirect::to(url.as_str()).into_response()
}

#[derive(Deserialize)]
pub(crate) struct Callback {
    code: Option<String>,
    state: String,
    /// JSON, on the first sign-in only: `{"name":{"firstName","lastName"},"email"}`.
    user: Option<String>,
    error: Option<String>,
}

pub(crate) async fn callback(State(app): State<Arc<App>>, Form(form): Form<Callback>) -> Response {
    let Some(apple) = &app.apple else {
        return fail(
            StatusCode::NOT_FOUND,
            "Sign in with Apple is not set up here",
        );
    };
    let Some(sign_in) = lock(&app.signing_in).remove(&form.state) else {
        return fail(StatusCode::BAD_REQUEST, "this sign-in expired; start again");
    };
    if sign_in.expires <= Instant::now() {
        return fail(StatusCode::BAD_REQUEST, "this sign-in expired; start again");
    }
    let Some(code) = form.code else {
        return fail(
            StatusCode::BAD_REQUEST,
            form.error.as_deref().unwrap_or("Apple sent no code"),
        );
    };
    let who = match apple_user(&app, apple, &code).await {
        Ok(who) => who,
        Err(err) => {
            tracing::warn!(error = %err, "apple sign-in failed");
            return fail(StatusCode::BAD_GATEWAY, "Sign in with Apple failed");
        }
    };
    let name = form.user.as_deref().and_then(first_sign_in_name);
    // A private relay address never matches another account's email.
    let verified = who.email_verified && !who.is_private_email;
    let user =
        match app.upsert_apple_user(&who.sub, who.email.as_deref(), verified, name.as_deref()) {
            Ok(id) => id,
            Err(err) => {
                tracing::error!(error = %err, "storing apple user");
                return fail(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "could not store the account",
                );
            }
        };
    finish_sign_in(&app, sign_in, user)
}

/// "First Last" from the `user` field Apple posts on the first sign-in.
fn first_sign_in_name(user: &str) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Name {
        first_name: Option<String>,
        last_name: Option<String>,
    }
    #[derive(Deserialize)]
    struct User {
        name: Option<Name>,
    }
    let name = serde_json::from_str::<User>(user).ok()?.name?;
    let full = [name.first_name, name.last_name]
        .into_iter()
        .flatten()
        .map(|part| part.trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!full.is_empty()).then_some(full)
}

async fn apple_user(app: &App, apple: &Apple, code: &str) -> anyhow::Result<AppleUser> {
    #[derive(Deserialize)]
    struct Tokens {
        id_token: String,
    }
    let tokens: Tokens = app
        .http
        .post(TOKEN)
        .form(&[
            ("client_id", apple.services_id.as_str()),
            ("client_secret", &apple.client_secret()?),
            ("code", code),
            ("grant_type", "authorization_code"),
            (
                "redirect_uri",
                &format!("{}/auth/apple/callback", app.config.public_url),
            ),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    id_token_user(&tokens.id_token, &apple.services_id, now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt(claims: serde_json::Value) -> String {
        format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    #[test]
    fn the_id_token_must_be_apples_for_us_and_live() {
        let good = serde_json::json!({
            "iss": ISSUER, "aud": "svc", "exp": 2000, "sub": "001.abc",
            "email": "Me@Example.com", "email_verified": "true", "is_private_email": false,
        });
        assert_eq!(
            id_token_user(&jwt(good.clone()), "svc", 1000).unwrap(),
            AppleUser {
                sub: "001.abc".into(),
                email: Some("me@example.com".into()),
                email_verified: true,
                is_private_email: false,
            }
        );
        assert!(
            id_token_user(&jwt(good.clone()), "other", 1000).is_err(),
            "audience"
        );
        assert!(
            id_token_user(&jwt(good.clone()), "svc", 3000).is_err(),
            "expired"
        );
        let mut forged = good;
        forged["iss"] = "https://evil.example".into();
        assert!(id_token_user(&jwt(forged), "svc", 1000).is_err(), "issuer");
    }

    #[test]
    fn the_client_secret_is_signed_for_apple() {
        let rng = ring::rand::SystemRandom::new();
        let der = ring::signature::EcdsaKeyPair::generate_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .unwrap();
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            base64::engine::general_purpose::STANDARD.encode(der.as_ref())
        );
        let apple = Apple::new(AppleConfig {
            services_id: "svc".into(),
            team_id: "TEAM".into(),
            key_id: "KEY".into(),
            key_pem: pem,
        })
        .unwrap();
        let secret = apple.client_secret().unwrap();
        let parts: Vec<&str> = secret.split('.').collect();
        let claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["iss"], "TEAM");
        assert_eq!(claims["sub"], "svc");
        assert_eq!(claims["aud"], ISSUER);
        assert!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap() <= 180 * 86400);
        let header = String::from_utf8(URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header, r#"{"alg":"ES256","kid":"KEY"}"#);
    }

    #[test]
    fn the_first_sign_in_names_the_account() {
        assert_eq!(
            first_sign_in_name(r#"{"name":{"firstName":"Egor","lastName":"K"},"email":"x"}"#)
                .as_deref(),
            Some("Egor K")
        );
        assert_eq!(first_sign_in_name(r#"{"email":"x"}"#), None);
        assert_eq!(first_sign_in_name("not json"), None);
    }
}
