//! Deleting an account, Sign in with Apple's account linking, and the sign-in
//! chooser.

use std::sync::Arc;

use base64::Engine as _;
use commutator_server::{App, AppleConfig, Config, Kind};
use serde_json::json;

fn open(dir: &std::path::Path, apple: Option<AppleConfig>) -> Arc<App> {
    App::open(
        Config {
            public_url: "https://commutator.example".into(),
            google_client_id: "google-id".into(),
            google_client_secret: "unused".into(),
            ice_servers: Vec::new(),
            apple,
        },
        &dir.join("db"),
    )
    .unwrap()
}

async fn serve(app: Arc<App>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(axum::serve(listener, commutator_server::router(app)).into_future());
    url
}

fn no_redirects() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_an_account_takes_everything_of_it_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let app = open(dir.path(), None);
    let url = serve(app.clone()).await;

    let me = app.upsert_user("sub-me", "me@example.com", None).unwrap();
    let (_, machine) = app
        .create_device(&me, "laptop", Kind::Machine, None)
        .unwrap();
    let (_, phone) = app.create_device(&me, "phone", Kind::Client, None).unwrap();
    let other = app
        .upsert_user("sub-other", "other@example.com", None)
        .unwrap();
    let (_, theirs) = app
        .create_device(&other, "theirs", Kind::Client, None)
        .unwrap();

    let http = reqwest::Client::new();
    let prefs = json!({"done": true, "input": true, "failed": true});
    for token in [&phone, &theirs] {
        let put = http
            .put(format!("{url}/push/target"))
            .bearer_auth(token)
            .json(&json!({"token": "ab12", "environment": "sandbox", "prefs": prefs}))
            .send()
            .await
            .unwrap();
        assert_eq!(put.status(), 204);
        let put = http
            .put(format!("{url}/activity/target"))
            .bearer_auth(token)
            .json(&json!({"platform": "apns", "token": "cd34", "environment": "sandbox"}))
            .send()
            .await
            .unwrap();
        assert_eq!(put.status(), 204);
    }

    let unknown = http
        .delete(format!("{url}/me"))
        .bearer_auth("nope")
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), 401);

    let deleted = http
        .delete(format!("{url}/me"))
        .bearer_auth(&phone)
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), 204);

    for token in [&machine, &phone] {
        let me = http
            .get(format!("{url}/me"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(me.status(), 401, "a deleted account's tokens stop working");
    }
    assert!(app.push_targets_for(&me, "done").unwrap().is_empty());
    assert!(app.activity_targets_of(&me).unwrap().is_empty());
    // Signing in again with the same Google account starts a new one.
    assert_ne!(
        app.upsert_user("sub-me", "me@example.com", None).unwrap(),
        me
    );

    // The other account is untouched.
    let them = http
        .get(format!("{url}/me"))
        .bearer_auth(&theirs)
        .send()
        .await
        .unwrap();
    assert_eq!(them.status(), 200);
    assert_eq!(app.push_targets_for(&other, "done").unwrap().len(), 1);
    assert_eq!(app.activity_targets_of(&other).unwrap().len(), 1);
}

#[test]
fn an_apple_id_joins_the_account_with_its_verified_email() {
    let dir = tempfile::tempdir().unwrap();
    let app = open(dir.path(), None);
    let google = app
        .upsert_user("g-1", "me@example.com", Some("Me"))
        .unwrap();

    // A verified email that matches: the Google account, now linked.
    let linked = app
        .upsert_apple_user("a-1", Some("me@example.com"), true, Some("Me Apple"))
        .unwrap();
    assert_eq!(linked, google);
    // Next time it's found by the Apple ID, whatever the email says.
    assert_eq!(
        app.upsert_apple_user("a-1", Some("relay@privaterelay.appleid.com"), true, None)
            .unwrap(),
        google
    );

    // Unverified: no linking, a new account.
    let other = app.upsert_user("g-2", "two@example.com", None).unwrap();
    let unverified = app
        .upsert_apple_user("a-2", Some("two@example.com"), false, None)
        .unwrap();
    assert_ne!(unverified, other);
    assert_eq!(
        app.upsert_apple_user("a-2", Some("two@example.com"), false, None)
            .unwrap(),
        unverified
    );

    // No matching account: a new one, which a later Google sign-in with its
    // email joins instead of making another.
    let fresh = app
        .upsert_apple_user("a-3", Some("three@example.com"), true, Some("Three"))
        .unwrap();
    assert!(![google.as_str(), other.as_str(), unverified.as_str()].contains(&fresh.as_str()));
    assert_eq!(
        app.upsert_user("g-3", "three@example.com", None).unwrap(),
        fresh
    );
    assert_eq!(
        app.upsert_apple_user("a-3", None, false, None).unwrap(),
        fresh
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_starts_with_a_choice_only_when_apple_is_set_up() {
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    let start = format!(
        "/auth/start?challenge={challenge}&name=phone&kind=client&redirect=commutator://auth"
    );

    // Google only: straight there, like `/auth/google`.
    let dir = tempfile::tempdir().unwrap();
    let url = serve(open(dir.path(), None)).await;
    let response = no_redirects()
        .get(format!("{url}{start}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 303);
    let location = response.headers()["location"].to_str().unwrap();
    assert!(
        location.starts_with("https://accounts.google.com/"),
        "{location}"
    );
    let bad = no_redirects()
        .get(format!(
            "{url}/auth/start?challenge=short&name=x&kind=client"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);
    // `/auth/google` as shipped clients open it still works.
    let google = no_redirects()
        .get(format!(
            "{url}{}",
            start.replace("/auth/start", "/auth/google")
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(google.status(), 303);

    // With Apple: a page offering both, each continuing the same sign-in.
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
    let dir = tempfile::tempdir().unwrap();
    let apple = AppleConfig {
        services_id: "dev.example.signin".into(),
        team_id: "TEAM".into(),
        key_id: "KEY".into(),
        key_pem: pem,
    };
    let url = serve(open(dir.path(), Some(apple))).await;
    let page = no_redirects()
        .get(format!("{url}{start}"))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), 200);
    let page = page.text().await.unwrap();
    assert!(page.contains("Continue with Google") && page.contains("Sign in with Apple"));
    let state = page
        .split("/auth/apple?state=")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap()
        .to_owned();
    assert!(page.contains(&format!("/auth/google?state={state}")));

    let to_apple = no_redirects()
        .get(format!("{url}/auth/apple?state={state}"))
        .send()
        .await
        .unwrap();
    assert_eq!(to_apple.status(), 303);
    let location = reqwest::Url::parse(to_apple.headers()["location"].to_str().unwrap()).unwrap();
    assert_eq!(location.host_str(), Some("appleid.apple.com"));
    let q: std::collections::HashMap<_, _> = location.query_pairs().into_owned().collect();
    assert_eq!(q["client_id"], "dev.example.signin");
    assert_eq!(
        q["redirect_uri"],
        "https://commutator.example/auth/apple/callback"
    );
    assert_eq!(q["response_mode"], "form_post");
    assert_eq!(q["scope"], "name email");
    assert_eq!(q["state"], state);

    // Back, then Google instead: the same sign-in is still waiting.
    let to_google = no_redirects()
        .get(format!("{url}/auth/google?state={state}"))
        .send()
        .await
        .unwrap();
    assert_eq!(to_google.status(), 303);
    assert!(
        to_google.headers()["location"]
            .to_str()
            .unwrap()
            .contains(&format!("state={state}"))
    );
    let stale = no_redirects()
        .get(format!("{url}/auth/apple?state=nope"))
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), 400);
}
