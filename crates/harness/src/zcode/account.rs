//! The ZCode account (a Z.ai or BigModel sign-in) as the app-server's host
//! must present it: pushed into the child's provider registry before a
//! session opens, and every plan-model request signed through the runtime
//! headers the child asks for. Both mirror the ZCode desktop app
//! (`packages/services/src/zcode-agent/zcodeAgentService.ts`
//! `syncAccountProviderConfigToClient`), with the standalone account layer's
//! entitlement rules (`apps/zcode-cli/packages/bootstrap/src/app/standalone-account-provider-runtime.ts`)
//! and its OAuth→project-token exchange (`packages/shared/src/project-access-token-client.ts`).
//!
//! The login itself is ZCode's own (`zcode login`, the desktop app): its
//! credentials live in `~/.zcode/v2/credentials.json`, encrypted with a key
//! the OS keychain keeps (`ZCode Credential Encryption`, named by the file's
//! path hash). Commutator reads them; it never writes them.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::executable::home_or_current_dir;

/// The CLI's own personal provider config, pointed at whenever the built-in
/// file is: the child requires the pair.
const PERSONAL_CONFIG: &str = ".zcode/v2/provider_config.json";

const CREDENTIALS_FILE: &str = ".zcode/v2/credentials.json";
const KEYCHAIN_SERVICE: &str = "ZCode Credential Encryption";
const CIPHER_PREFIX: &str = "enc:v2:os:";
const KEY_BYTES: usize = 32;
const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;

const ZAI_ORIGIN: &str = "https://api.z.ai";
const BIGMODEL_ORIGIN: &str = "https://bigmodel.cn";
const DEFAULT_ORGANIZATION_NAME: &str = "默认机构";
const DEFAULT_PROJECT_NAME: &str = "默认项目";
const PERSONAL_KEY_NAME: &str = "zcode-api-key";
/// `API_KEY_USAGE_SCENE.CODING_PLAN`.
const CODING_PLAN_USAGE_SCENE: u64 = 1;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// A project token is reused until two minutes before it expires, as the
/// CLI's own cache does (`ProjectAccessTokenCache`'s refresh lead).
const TOKEN_LEAD: Duration = Duration::from_secs(120);

/// What the engine's account list shows for ZCode's one-per-device login.
#[derive(Debug, Clone)]
pub struct Login {
    pub family: String,
    pub identity: String,
    pub email: Option<String>,
    pub name: Option<String>,
}

/// A sign-in Commutator can serve to the child. One per device: the family
/// whose individual coding-plan provider has credentials.
pub(super) struct Account {
    builtin: Builtin,
    family: Family,
    /// The built-in's individual-coding-plan provider for `family`.
    provider_id: String,
    identity: String,
    auth: Auth,
    /// The CLI's own version, reported when a project token is issued.
    cli_version: String,
    /// What `oauth:<family>:user_info` carries, for the account list.
    email: Option<String>,
    name: Option<String>,
    pat: std::sync::Mutex<Option<Pat>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Zai,
    BigModel,
}

impl Family {
    fn name(self) -> &'static str {
        match self {
            Family::Zai => "zai",
            Family::BigModel => "bigmodel",
        }
    }
    fn origin(self) -> &'static str {
        match self {
            Family::Zai => ZAI_ORIGIN,
            Family::BigModel => BIGMODEL_ORIGIN,
        }
    }
    fn oauth_key(self) -> &'static str {
        match self {
            Family::Zai => "oauth:zai:access_token",
            Family::BigModel => "oauth:bigmodel:access_token",
        }
    }
}

enum Auth {
    /// The OAuth token `zcode login` stored; exchanged for a short-lived
    /// project token per request.
    Oauth(String),
    /// A manual API key entered in ZCode's sign-in; sent as-is.
    Manual(String),
}

/// The built-in provider config the child reads: where it is (its revision
/// names the path) and which providers are account plans.
struct Builtin {
    based_on: String,
    path: PathBuf,
    /// Every `zhipu-account` provider, in file order: `(id, family, mode)`.
    accounts: Vec<(String, Option<Family>, String)>,
}

#[derive(Clone)]
struct Pat {
    token: String,
    api_key_id: String,
    expires_at: SystemTime,
}

/// Read the account ZCode itself signed in with; `None` when there is none
/// (no credentials, or the keychain keeps the key from us).
pub(super) fn discover(cli_version: &str) -> Option<Account> {
    let home = home_or_current_dir();
    let credentials = home.join(CREDENTIALS_FILE);
    let store: Value = serde_json::from_str(&std::fs::read_to_string(&credentials).ok()?).ok()?;
    if !store.is_object() {
        return None;
    }
    let key = match decryption_key(&credentials) {
        Some(key) => key,
        None => {
            tracing::debug!(
                target: "commutator_harness::zcode",
                "ZCode's credential key is unavailable; its account is not served"
            );
            return None;
        }
    };
    let read = |name: &str| -> Option<String> {
        decrypt(&key, store.get(name)?.as_str()?).filter(|value| !value.is_empty())
    };
    let builtin = builtin(&home)?;
    for family in [Family::Zai, Family::BigModel] {
        let Some(found) = builtin
            .accounts
            .iter()
            .find(|(_, f, mode)| *f == Some(family) && mode == "individual-coding-plan")
        else {
            continue;
        };
        let provider_id = found.0.clone();
        let identity = read(&format!("account-provider:{provider_id}:identity"))?;
        let source = read(&format!("account-provider:{provider_id}:auth-source"));
        let auth = match source.as_deref() {
            Some("manual") => Auth::Manual(read(&format!(
                "account-provider:coding-plan:{provider_id}:account:{}:api-key",
                percent_encode(&identity)
            ))?),
            _ => Auth::Oauth(read(family.oauth_key())?),
        };
        // `user_info`: {email, name, user_id, avatar} — who the row shows.
        let user_info = read(&format!("oauth:{}:user_info", family.name()))
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        let cli_version = if cli_version.trim().is_empty() {
            "0.0.0-dev"
        } else {
            cli_version
        };
        return Some(Account {
            builtin,
            family,
            provider_id,
            identity,
            auth,
            cli_version: cli_version.to_owned(),
            email: user_info
                .as_ref()
                .and_then(|info| info["email"].as_str().map(str::to_owned)),
            name: user_info
                .as_ref()
                .and_then(|info| info["name"].as_str().map(str::to_owned)),
            pat: Default::default(),
        });
    }
    None
}

/// The key ZCode encrypted `credentials.json` with: the one the keychain
/// keeps for the CLI (or the desktop app), or the secret a
/// `ZCODE_CREDENTIAL_SECRET(_FILE)` env names. Reading the keychain entry may
/// prompt once — it is the same key `zcode` itself uses.
fn decryption_key(credentials: &Path) -> Option<[u8; KEY_BYTES]> {
    if let Some(secret) = std::env::var("ZCODE_CREDENTIAL_SECRET")
        .ok()
        .filter(|s| !s.is_empty())
    {
        return Some(sha256_bytes(secret.as_bytes()));
    }
    if let Some(file) = std::env::var("ZCODE_CREDENTIAL_SECRET_FILE")
        .ok()
        .filter(|f| !f.is_empty())
        && let Some(secret) = std::fs::read_to_string(file).ok()
    {
        return Some(sha256_bytes(secret.trim().as_bytes()));
    }
    let account = hex(&sha256_bytes(&credentials.to_string_lossy().as_bytes()));
    let output = std::process::Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            &account,
            "-w",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let encoded = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()?
        .try_into()
        .ok()
}

/// `enc:v2:os:<fingerprint>:<iv>.<tag>.<ciphertext>`, AES-256-GCM
/// (`systemCredentialCipher.ts`).
fn decrypt(key: &[u8; KEY_BYTES], raw: &str) -> Option<String> {
    let payload = raw.strip_prefix(CIPHER_PREFIX)?;
    let (_, payload) = payload.split_once(':')?;
    let mut parts = payload.split('.');
    let iv = base64_url(parts.next()?)?;
    let tag = base64_url(parts.next()?)?;
    let bytes = base64_url(parts.next()?)?;
    if iv.len() != IV_BYTES || tag.len() != TAG_BYTES {
        return None;
    }
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let mut sealed = bytes;
    sealed.extend_from_slice(&tag);
    let plain = cipher.decrypt(Nonce::from_slice(&iv), sealed.as_ref()).ok()?;
    String::from_utf8(plain).ok()
}

fn base64_url(part: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(part).ok()
}

/// The built-in config the child reads: the env path when one is named (ours
/// or the desktop app's), else the CLI's own CDN cache — the newest file
/// wins, and the child is pointed at exactly that one so its revision and
/// ours match.
fn builtin(home: &Path) -> Option<Builtin> {
    let path = std::env::var("ZCODE_BUILTIN_PROVIDER_CONFIG_FILE")
        .ok()
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| newest_builtin(home))
        .unwrap_or_else(|| home.join(default_builtin()));
    let json: Value = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
    let revision = json["revision"].as_u64()?;
    let mut accounts = Vec::new();
    for rule in json["config"]["providerConfigRules"]["providerRules"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let access = &rule["config"]["access"];
        if access["type"] != "zhipu-account" {
            continue;
        }
        let id = rule["providerId"].as_str()?.to_owned();
        let family = match access["accountType"].as_str() {
            Some("zai") => Some(Family::Zai),
            Some("bigmodel") => Some(Family::BigModel),
            _ => None,
        };
        let mode = access["mode"].as_str().unwrap_or_default().to_owned();
        accounts.push((id, family, mode));
    }
    if accounts.is_empty() {
        return None;
    }
    let based_on = format!(
        "zcode-builtin:{revision}:{}",
        hex(&sha256_bytes(&path.to_string_lossy().as_bytes()))
    );
    Some(Builtin {
        based_on,
        path,
        accounts,
    })
}

fn default_builtin() -> PathBuf {
    PathBuf::from(format!(
        ".zcode/v2/runtime/provider/{platform}/0.0.0-dev/endpoint-{endpoint}/zcode-builtin.json",
        platform = client_platform(),
        endpoint = &hex(&sha256_bytes(b"https://zcode.z.ai"))[..32],
    ))
}

fn client_platform() -> String {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x86_64"
    };
    format!("{os}-{arch}")
}

/// The CLI's CDN cache under `~/.zcode/v2/runtime/provider`: the newest
/// `zcode-builtin.json` any version synced.
fn newest_builtin(home: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut queue = vec![home.join(".zcode/v2/runtime/provider")];
    while let Some(dir) = queue.pop() {
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                queue.push(path);
            } else if path.file_name().and_then(|n| n.to_str()) == Some("zcode-builtin.json") {
                let modified = entry
                    .metadata()
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                candidates.push((modified, path));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().next().map(|(_, path)| path)
}

impl Account {
    /// The account as the engine's account list shows it: who signed in
    /// (`user_info`), keyed by Z.ai's own account id.
    pub(super) fn login(&self) -> Login {
        Login {
            family: self.family.name().to_owned(),
            identity: self.identity.clone(),
            email: self.email.clone(),
            name: self.name.clone(),
        }
    }

    /// The env pair that points the child at the built-in (and personal) config
    /// this account's revision is drawn from.
    pub(super) fn env(&self, home: &Path) -> Vec<(String, String)> {
        vec![
            (
                "ZCODE_BUILTIN_PROVIDER_CONFIG_FILE".into(),
                self.builtin.path.to_string_lossy().into_owned(),
            ),
            (
                "ZCODE_PERSONAL_PROVIDER_CONFIG_FILE".into(),
                home.join(PERSONAL_CONFIG).to_string_lossy().into_owned(),
            ),
        ]
    }

    /// `provider/updateAccountConfig`, sent before a session opens: every
    /// account provider the built-in declares (the rest fail closed,
    /// `entitled: false`) with the signed-in family's coding plan entitled
    /// and marked current.
    pub(super) fn push_params(&self) -> Value {
        let mut providers = serde_json::Map::new();
        let mut entries = Vec::with_capacity(self.builtin.accounts.len());
        for (id, _, _) in &self.builtin.accounts {
            let entitled = id == &self.provider_id;
            let config = json!({ "access": { "type": "zhipu-account", "entitled": entitled } });
            providers.insert(id.clone(), config.clone());
            entries.push(json!({ "providerId": id, "config": config }));
        }
        let mut states = serde_json::Map::new();
        if !entries.is_empty() {
            states.insert(
                self.provider_id.clone(),
                json!({ "availability": "available", "entitled": true, "current": true }),
            );
        }
        let states_value = if states.is_empty() {
            Value::Null
        } else {
            Value::Object(states.clone())
        };
        let revision = format!(
            "account:{}",
            serde_json::to_string(&json!([self.builtin.based_on, entries, states_value]))
                .unwrap_or_default()
        );
        json!({
            "revision": revision,
            "basedOnZCodeBuiltinRevision": self.builtin.based_on,
            "providers": Value::Object(providers),
            "states": Value::Object(states),
        })
    }

    /// `interaction/requestProviderRuntimeHeaders` answered: the request auth
    /// the child signs the model request with, under the standalone port's
    /// scope rules (`refreshBeforeModelRequest`).
    pub(super) async fn request_auth(
        &self,
        provider_id: &str,
        account_type: Option<&str>,
        mode: Option<&str>,
        expected_scope: Option<&str>,
        rejected: Option<&str>,
    ) -> Result<Value, &'static str> {
        if provider_id != self.provider_id
            || account_type != Some(self.family.name())
            || mode != Some("individual-coding-plan")
        {
            return Err("project_token_account_required");
        }
        match &self.auth {
            Auth::Manual(key) => {
                if expected_scope.is_some() || rejected.is_some() {
                    return Err("project_token_scope_invalidated");
                }
                Ok(json!({ "apiKey": key }))
            }
            Auth::Oauth(oauth) => {
                let scope = hex(&sha256_bytes(
                    serde_json::to_string(&json!([
                        provider_id,
                        self.family.name(),
                        self.identity,
                        oauth
                    ]))
                    .unwrap_or_default()
                    .as_bytes(),
                ));
                if expected_scope.is_some_and(|expected| expected != scope) {
                    return Err("project_token_scope_invalidated");
                }
                if rejected.is_some() && expected_scope.is_none() {
                    return Err("project_token_scope_invalidated");
                }
                let pat = self.project_token(oauth, rejected.is_some()).await?;
                Ok(json!({
                    "apiKey": pat.token,
                    "apiKeyId": pat.api_key_id,
                    "accountScope": scope,
                }))
            }
        }
    }

    /// The OAuth token exchanged for a short-lived project token, cached until
    /// it is two minutes from expiring.
    async fn project_token(&self, oauth: &str, force: bool) -> Result<Pat, &'static str> {
        let fresh_until = SystemTime::now().checked_add(TOKEN_LEAD);
        if !force
            && let Some(pat) = self.pat.lock().ok().and_then(|guard| guard.clone())
            && pat.expires_at > fresh_until.unwrap_or(SystemTime::UNIX_EPOCH)
        {
            return Ok(pat);
        }
        let login = match self.family {
            Family::Zai => business_login(oauth).await?,
            Family::BigModel => oauth.to_owned(),
        };
        let location = key_location(self.family.origin(), &login).await?;
        let token = issue_pat(self.family.origin(), &login, &location, &self.cli_version).await?;
        if let Ok(mut guard) = self.pat.lock() {
            *guard = Some(token.clone());
        }
        Ok(token)
    }
}

/// `POST /api/auth/z/login {token}` → the business JWT every `/api/biz` call
/// carries (`ZaiBusinessTokenCache`).
async fn business_login(oauth: &str) -> Result<String, &'static str> {
    let response = post_json(
        ZAI_ORIGIN,
        "/api/auth/z/login",
        &[],
        &json!({ "token": oauth }),
    )
    .await
    .map_err(|_| "project_token_login_failed")?;
    let data = &response["data"];
    data["access_token"]
        .as_str()
        .or_else(|| data["accessToken"].as_str())
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .ok_or("project_token_login_failed")
}

/// The personal project and its `zcode-api-key`, as the CLI resolves them.
async fn key_location(
    origin: &str,
    login: &str,
) -> Result<(String, String, String), &'static str> {
    let bare = [("Authorization", login.to_owned())];
    let info = get_json(origin, "/api/biz/customer/getCustomerInfo", &bare)
        .await
        .map_err(|_| "project_token_invalid_response")?;
    let organizations = info["data"]["organizations"]
        .as_array()
        .ok_or("project_token_invalid_response")?;
    let organization = organizations
        .iter()
        .find(|org| {
            org["organizationName"]
                .as_str()
                .is_some_and(|name| name.contains(DEFAULT_ORGANIZATION_NAME))
        })
        .or_else(|| organizations.first())
        .ok_or("project_token_project_unavailable")?;
    let organization_id = organization["organizationId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("project_token_project_unavailable")?
        .to_owned();
    let project = organization["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|project| {
            project["projectName"]
                .as_str()
                .is_some_and(|name| name.contains(DEFAULT_PROJECT_NAME))
        })
        .or_else(|| organization["projects"].as_array().and_then(|p| p.first()))
        .ok_or("project_token_project_unavailable")?;
    let project_id = project["projectId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("project_token_project_unavailable")?
        .to_owned();
    let keys_path = format!("/api/biz/v1/organization/{organization_id}/projects/{project_id}/api_keys");
    let bearer = [("Authorization", format!("Bearer {login}"))];
    let list = get_json(origin, &keys_path, &bearer)
        .await
        .map_err(|_| "project_token_invalid_response")?;
    let existing = list["data"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["name"].as_str() == Some(PERSONAL_KEY_NAME));
    let key = match existing {
        Some(key) => key.clone(),
        None => post_json(
            origin,
            &keys_path,
            &bearer,
            &json!({ "name": PERSONAL_KEY_NAME, "usageScene": CODING_PLAN_USAGE_SCENE }),
        )
        .await
        .map_err(|_| "project_token_request_failed")?["data"]
            .clone(),
    };
    let api_key_id = key["apiKey"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("project_token_invalid_response")?
        .to_owned();
    Ok((organization_id, project_id, api_key_id))
}

/// `POST …/api_keys/<id>/access_tokens` → the short-lived project token.
async fn issue_pat(
    origin: &str,
    login: &str,
    location: &(String, String, String),
    cli_version: &str,
) -> Result<Pat, &'static str> {
    let path = format!(
        "/api/biz/v1/organization/{}/projects/{}/api_keys/{}/access_tokens",
        location.0, location.1, location.2
    );
    let response = post_json(
        origin,
        &path,
        &[("Authorization", format!("Bearer {login}"))],
        &json!({ "clientType": "zcode", "clientVersion": cli_version }),
    )
    .await
    .map_err(|_| "project_token_request_failed")?;
    let data = &response["data"];
    if data["enable"] == false {
        return Err("project_token_disabled");
    }
    let token = data["accessToken"]
        .as_str()
        .filter(|token| !token.is_empty())
        .ok_or("project_token_invalid_response")?
        .to_owned();
    let expires_at = SystemTime::now()
        .checked_add(Duration::from_secs(data["expiresIn"].as_u64().unwrap_or(0)))
        .ok_or("project_token_invalid_response")?;
    Ok(Pat {
        token,
        api_key_id: location.2.clone(),
        expires_at,
    })
}

async fn get_json(
    origin: &str,
    path: &str,
    headers: &[(&str, String)],
) -> Result<Value, reqwest::Error> {
    let client = client()?;
    let mut request = client.get(format!("{origin}{path}"));
    for (name, value) in headers {
        request = request.header(*name, value.clone());
    }
    request.send().await?.error_for_status()?.json().await
}

async fn post_json(
    origin: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &Value,
) -> Result<Value, reqwest::Error> {
    let client = client()?;
    let mut request = client.post(format!("{origin}{path}"));
    for (name, value) in headers {
        request = request.header(*name, value.clone());
    }
    request
        .json(body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
}

fn client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build()
}

fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(bytes);
    digest.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `encodeURIComponent` over an account identity: it is a UUID in practice,
/// but the manual login's credential key is spelled with the encoding.
fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_account(auth: Auth) -> Account {
        let accounts = vec![
            (
                "account:zai-individual-coding-plan".into(),
                Some(Family::Zai),
                "individual-coding-plan".into(),
            ),
            (
                "account:zai-team-coding-plan".into(),
                Some(Family::Zai),
                "team-coding-plan".into(),
            ),
            (
                "account:bigmodel-individual-coding-plan".into(),
                Some(Family::BigModel),
                "individual-coding-plan".into(),
            ),
        ];
        Account {
            builtin: Builtin {
                based_on: "zcode-builtin:48:a58f627797accaac5c25367fc30d9bb6d0f24913db53e4a6ead9fd9ae02d5e1a".into(),
                path: PathBuf::from("/tmp/zcode-builtin.json"),
                accounts,
            },
            family: Family::Zai,
            provider_id: "account:zai-individual-coding-plan".into(),
            identity: "61a85c0e-271f-4e93-bbc6-fe166d19da17".into(),
            auth,
            cli_version: "0.18.0".into(),
            email: None,
            name: None,
            pat: Default::default(),
        }
    }

    /// The wire the desktop sends: every account provider declared by the
    /// built-in (the rest fail closed), the signed-in plan entitled and
    /// `states` marking it current — the strict parse demands that.
    #[test]
    fn push_params_match_the_desktops_envelope() {
        let account = test_account(Auth::Oauth("an oauth token".into()));
        let params = account.push_params();
        assert_eq!(
            params["basedOnZCodeBuiltinRevision"],
            json!("zcode-builtin:48:a58f627797accaac5c25367fc30d9bb6d0f24913db53e4a6ead9fd9ae02d5e1a")
        );
        assert_eq!(
            params["providers"]["account:zai-individual-coding-plan"],
            json!({ "access": { "type": "zhipu-account", "entitled": true } })
        );
        assert_eq!(
            params["providers"]["account:zai-team-coding-plan"],
            json!({ "access": { "type": "zhipu-account", "entitled": false } })
        );
        assert_eq!(
            params["states"]["account:zai-individual-coding-plan"],
            json!({ "availability": "available", "entitled": true, "current": true })
        );
        let revision = params["revision"].as_str().unwrap();
        assert!(revision.starts_with("account:[\"zcode-builtin:48:a58f6277"), "{revision}");
        assert!(revision.contains("\"entitled\":true"), "{revision}");
        // Stable: the same facts push the same revision, so the child's
        // dedup (`status: unchanged`) holds.
        assert_eq!(revision, account.push_params()["revision"].as_str().unwrap());
    }

    /// A manual login answers with its key alone; the standalone port's scope
    /// rules refuse a stale-scope request instead of answering it.
    #[tokio::test]
    async fn manual_auth_answers_directly_and_refuses_stale_scopes() {
        let account = test_account(Auth::Manual("a manual key".into()));
        let auth = account
            .request_auth(
                "account:zai-individual-coding-plan",
                Some("zai"),
                Some("individual-coding-plan"),
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(auth, json!({ "apiKey": "a manual key" }));
        for expected in [Some("x"), None] {
            let rejected = expected.is_none().then_some("y");
            assert_eq!(
                account
                    .request_auth(
                        "account:zai-individual-coding-plan",
                        Some("zai"),
                        Some("individual-coding-plan"),
                        expected,
                        rejected,
                    )
                    .await
                    .unwrap_err(),
                "project_token_scope_invalidated"
            );
        }
        // Not our provider, or not the plan the account serves.
        assert_eq!(
            account
                .request_auth("account:zai-team-coding-plan", Some("zai"), Some("team-coding-plan"), None, None)
                .await
                .unwrap_err(),
            "project_token_account_required"
        );
    }

    /// `enc:v2:os:<fingerprint>:<iv>.<tag>.<ciphertext>` round trip, in the
    /// exact shape `systemCredentialCipher.ts` writes.
    #[test]
    fn decrypts_zcodes_credential_envelope() {
        let key = sha256_bytes(b"a test secret");
        let fingerprint = &hex(&sha256_bytes(&key))[..24];
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
        let nonce_bytes: [u8; IV_BYTES] = rand_nonce();
        let sealed = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), b"the oauth token".as_slice())
            .unwrap();
        let (bytes, tag) = sealed.split_at(sealed.len() - TAG_BYTES);
        let raw = format!(
            "{CIPHER_PREFIX}{fingerprint}:{}",
            [
                base64_url_encode(&nonce_bytes),
                base64_url_encode(tag),
                base64_url_encode(bytes),
            ]
            .join(".")
        );
        assert_eq!(decrypt(&key, &raw).as_deref(), Some("the oauth token"));
        assert_eq!(decrypt(&key, "enc:v2:os:bad:format"), None);
        assert_eq!(decrypt(&key, "enc:v1:old"), None);
    }

    /// `encodeURIComponent`'s shape, over a UUID and a spaced name.
    #[test]
    fn percent_encodes_the_identity_like_the_cli() {
        assert_eq!(percent_encode("61a85c0e-271f-4e93-bbc6-fe166d19da17"), "61a85c0e-271f-4e93-bbc6-fe166d19da17");
        assert_eq!(percent_encode("a b/c"), "a%20b%2Fc");
    }

    fn base64_url_encode(bytes: &[u8]) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    }

    fn rand_nonce() -> [u8; IV_BYTES] {
        let mut nonce = [0u8; IV_BYTES];
        for (index, byte) in nonce.iter_mut().enumerate() {
            *byte = (index * 7 + 3) as u8;
        }
        nonce
    }
}
