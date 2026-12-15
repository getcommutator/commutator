//! Settings → Browser → Import sign-ins: copies another browser's cookies into
//! the browser tabs' cookie store, only when the person asks, one profile at a
//! time. Cookie values are credentials: `Cookie` has no `Debug`, nothing here
//! logs them, and the source databases are read in place (never copied), so
//! the only place they are written is the browser tabs' own store.
//!
//! Chromium (Chrome, Arc, Brave, Edge, Helium, …): the profile's `Cookies`
//! SQLite. On macOS its values are AES-128-CBC under a key from the "… Safe
//! Storage" Keychain item (macOS asks the person once); on Windows AES-256-GCM
//! under the DPAPI-wrapped key in `Local State`, except Chrome 127+'s
//! app-bound `v20` values, which only the browser itself can open. Firefox and
//! Zen: `cookies.sqlite`, plain. Safari (macOS): `Cookies.binarycookies`,
//! which macOS shows only to an app with Full Disk Access.
// ponytail: macOS and Windows; Linux (libsecret/peanuts keys, a cookie command
// in the WebKitGTK helper) is what's left.
#![cfg_attr(windows, allow(dead_code))]

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};

/// One cookie as the source browser kept it. Deliberately not `Debug`.
pub struct Cookie {
    /// With a leading dot for a domain cookie, without for a host-only one.
    pub domain: String,
    pub name: String,
    pub value: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// Unix seconds; `None` for a session cookie.
    pub expires: Option<f64>,
    pub same_site: SameSite,
}

/// `None` and unspecified both leave WebKit's default, which is None.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SameSite {
    Unspecified,
    Lax,
    Strict,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(windows, allow(dead_code))]
enum Engine {
    Chromium {
        service: &'static str,
        account: &'static str,
    },
    Firefox,
    Safari,
}

#[derive(Clone, Copy)]
pub struct Source {
    pub name: &'static str,
    engine: Engine,
    /// Under the home folder on macOS; on Windows under `%LOCALAPPDATA%` for
    /// Chromium and `%APPDATA%` for Firefox.
    root: &'static str,
    /// The macOS app's bundle id, for its icon.
    bundle: &'static str,
}

impl Source {
    /// Chromium browsers keep their cookie key in the Keychain, which macOS may ask about.
    pub fn asks_keychain(&self) -> bool {
        cfg!(target_os = "macos") && matches!(self.engine, Engine::Chromium { .. })
    }

    fn base(&self) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        let base = "HOME";
        #[cfg(windows)]
        let base = if matches!(self.engine, Engine::Chromium { .. }) { "LOCALAPPDATA" } else { "APPDATA" };
        std::env::var_os(base).map(PathBuf::from)
    }
}

const fn chromium(name: &'static str, service: &'static str, account: &'static str, root: &'static str, bundle: &'static str) -> Source {
    Source { name, engine: Engine::Chromium { service, account }, root, bundle }
}

#[cfg(target_os = "macos")]
pub const SOURCES: &[Source] = &[
    chromium("Chrome", "Chrome Safe Storage", "Chrome", "Library/Application Support/Google/Chrome", "com.google.Chrome"),
    chromium("Arc", "Arc Safe Storage", "Arc", "Library/Application Support/Arc/User Data", "company.thebrowser.Browser"),
    chromium("Brave", "Brave Safe Storage", "Brave", "Library/Application Support/BraveSoftware/Brave-Browser", "com.brave.Browser"),
    chromium("Microsoft Edge", "Microsoft Edge Safe Storage", "Microsoft Edge", "Library/Application Support/Microsoft Edge", "com.microsoft.edgemac"),
    chromium("Helium", "Helium Storage Key", "Helium", "Library/Application Support/net.imput.helium", "net.imput.helium"),
    chromium("Vivaldi", "Vivaldi Safe Storage", "Vivaldi", "Library/Application Support/Vivaldi", "com.vivaldi.Vivaldi"),
    chromium("Opera", "Opera Safe Storage", "Opera", "Library/Application Support/com.operasoftware.Opera", "com.operasoftware.Opera"),
    chromium("Chromium", "Chromium Safe Storage", "Chromium", "Library/Application Support/Chromium", "org.chromium.Chromium"),
    Source { name: "Safari", engine: Engine::Safari, root: "Library/Containers/com.apple.Safari/Data/Library", bundle: "com.apple.Safari" },
    Source { name: "Firefox", engine: Engine::Firefox, root: "Library/Application Support/Firefox", bundle: "org.mozilla.firefox" },
    Source { name: "Zen", engine: Engine::Firefox, root: "Library/Application Support/zen", bundle: "app.zen-browser.zen" },
];

// Opera keeps a different layout on Windows, and Arc lives in its package; both left out.
#[cfg(windows)]
pub const SOURCES: &[Source] = &[
    chromium("Chrome", "", "", "Google/Chrome/User Data", ""),
    chromium("Microsoft Edge", "", "", "Microsoft/Edge/User Data", ""),
    chromium("Brave", "", "", "BraveSoftware/Brave-Browser/User Data", ""),
    chromium("Helium", "", "", "imput/Helium/User Data", ""),
    chromium("Vivaldi", "", "", "Vivaldi/User Data", ""),
    chromium("Chromium", "", "", "Chromium/User Data", ""),
    Source { name: "Firefox", engine: Engine::Firefox, root: "Mozilla/Firefox", bundle: "" },
    Source { name: "Zen", engine: Engine::Firefox, root: "zen", bundle: "" },
];

/// A profile of a source browser, and its cookie file.
#[derive(Clone)]
pub struct Profile {
    pub name: String,
    pub file: PathBuf,
    /// Safari's jar, which macOS hides from an app without Full Disk Access.
    pub needs_full_disk_access: bool,
    /// The browser has this profile open: its newest cookies may not be on disk yet.
    pub running: bool,
}

pub enum ImportError {
    /// The person denied (or dismissed) the Keychain prompt for this item.
    KeychainDenied(&'static str),
    KeychainMissing(&'static str),
    FullDiskAccess,
    /// Windows Chrome 127+ and its kin: every value is app-bound (`v20`).
    AppBound(&'static str),
    Read(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::KeychainDenied(item) => write!(f, "Keychain access to \u{201c}{item}\u{201d} was denied. Import again and choose Allow when macOS asks."),
            Self::KeychainMissing(item) => write!(f, "The Keychain has no \u{201c}{item}\u{201d}. Open the browser once, then import again."),
            Self::FullDiskAccess => write!(f, "Reading Safari's cookies needs Full Disk Access for Commutator. Turn it on in System Settings, reopen Commutator if asked, then import again."),
            Self::AppBound(name) => write!(f, "{name} on Windows locks its cookies to itself (app-bound encryption), so no other app can read them. Sign in here, or import from Firefox, Zen or Helium."),
            Self::Read(why) => write!(f, "Couldn't read the cookies: {why}"),
        }
    }
}

pub struct Imported {
    pub cookies: Vec<Cookie>,
    /// Ones that couldn't be decrypted, or are partitioned (no place for them here).
    pub skipped: usize,
}

/// The browser app's icon, 64 px square, as a PNG; `None` when the app isn't
/// installed (its profiles can outlive it) or off macOS.
pub fn icon_png(source: &Source) -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::AnyThread;
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
        use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
        let workspace = NSWorkspace::sharedWorkspace();
        let app = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(source.bundle))?;
        let path = app.path()?;
        let image = workspace.iconForFile(&path);
        let mut rect = NSRect::new(NSPoint::ZERO, NSSize::new(64.0, 64.0));
        let cg = image.CGImageForProposedRect_context_hints(&mut rect, None, None)?;
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg);
        let png = rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())?;
        Some(png.to_vec())
    }
    #[cfg(windows)]
    {
        let _ = source.bundle;
        None
    }
}

/// The installed source browsers with their profiles that have a cookie file.
pub fn installed() -> Vec<(Source, Vec<Profile>)> {
    SOURCES
        .iter()
        .filter_map(|source| Some((*source, profiles(source, &source.base()?.join(source.root)))))
        .filter(|(_, profiles)| !profiles.is_empty())
        .collect()
}

/// macOS's EPERM: what TCC answers without Full Disk Access (EACCES is a plain
/// permission Full Disk Access can't fix).
const EPERM: i32 = 1;

fn profiles(source: &Source, root: &Path) -> Vec<Profile> {
    match source.engine {
        Engine::Chromium { .. } => chromium_profiles(root),
        Engine::Firefox => std::fs::read_to_string(root.join("profiles.ini"))
            .map(|ini| firefox_profiles(&ini, root))
            .unwrap_or_default(),
        Engine::Safari => safari_profiles(root),
    }
    .into_iter()
    .filter(|p| p.file.is_file())
    .map(|mut p| {
        // stat works without Full Disk Access; opening is what TCC refuses.
        p.needs_full_disk_access = source.engine == Engine::Safari
            && std::fs::File::open(&p.file).is_err_and(|e| e.raw_os_error() == Some(EPERM));
        p.running = running(source.engine, root, &p.file);
        p
    })
    .collect()
}

#[cfg(target_os = "macos")]
fn running(engine: Engine, root: &Path, file: &Path) -> bool {
    // Safari writes its jar whole, so an open Safari doesn't matter.
    match engine {
        Engine::Chromium { .. } => lock_held(&root.join("SingletonLock"), '-'),
        Engine::Firefox => file.parent().is_some_and(|dir| lock_held(&dir.join("lock"), ':')),
        Engine::Safari => false,
    }
}

/// On Windows a running Chromium holds its cookie file, and Firefox its
/// profile's `parent.lock`, without sharing: opening one is refused.
#[cfg(windows)]
fn running(engine: Engine, _: &Path, file: &Path) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let held = match engine {
        Engine::Firefox => file.with_file_name("parent.lock"),
        _ => file.to_path_buf(),
    };
    std::fs::OpenOptions::new()
        .read(true)
        .write(engine == Engine::Firefox)
        .open(held)
        .is_err_and(|e| e.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
}

#[cfg(target_os = "macos")]
/// Whether a browser's lock symlink names a live process: Chromium's
/// `SingletonLock` points at `host-pid`, Firefox's `lock` at `address:+pid`.
// ponytail: the host part isn't compared; a home shared between Macs is rare.
fn lock_held(lock: &Path, separator: char) -> bool {
    let Ok(target) = std::fs::read_link(lock) else {
        return false;
    };
    let pid = target
        .to_str()
        .and_then(|t| t.rsplit_once(separator))
        .and_then(|(_, pid)| pid.trim_start_matches('+').parse::<libc::pid_t>().ok());
    // EPERM: alive, someone else's. Only ESRCH proves the lock stale.
    pid.is_some_and(|pid| {
        pid > 0
            && (unsafe { libc::kill(pid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH))
    })
}

/// Profile folders named in `Local State`, or just `Default`.
fn chromium_profiles(root: &Path) -> Vec<Profile> {
    let named: Vec<(String, String)> = std::fs::read(root.join("Local State"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|state| {
            let cache = state.get("profile")?.get("info_cache")?.as_object()?;
            Some(
                cache
                    .iter()
                    .map(|(dir, info)| {
                        let name = info.get("name").and_then(|n| n.as_str()).unwrap_or(dir);
                        (dir.clone(), name.to_owned())
                    })
                    .collect(),
            )
        })
        .unwrap_or_else(|| vec![("Default".into(), "Default".into())]);
    named
        .into_iter()
        // The file is user-writable: a profile is one folder inside the root.
        .filter(|(dir, _)| !dir.is_empty() && dir != "." && dir != ".." && !dir.contains(['/', '\\', '\0']))
        .filter_map(|(dir, name)| {
            // Chromium 96+ keeps it under Network/; an upgrade leaves the old one behind.
            let file = [root.join(&dir).join("Network/Cookies"), root.join(&dir).join("Cookies")]
                .into_iter()
                .find(|f| f.is_file())?;
            Some(Profile { name, file, needs_full_disk_access: false, running: false })
        })
        .collect()
}

/// `[ProfileN]` sections of `profiles.ini`; `Install*` ones only pick defaults.
fn firefox_profiles(ini: &str, root: &Path) -> Vec<Profile> {
    let mut found = Vec::new();
    let mut current: Option<(Option<String>, Option<String>, bool)> = None;
    let mut flush = |current: &mut Option<(Option<String>, Option<String>, bool)>| {
        if let Some((name, Some(path), relative)) = current.take() {
            let dir = if relative {
                (!Path::new(&path).components().any(|c| !matches!(c, std::path::Component::Normal(_))))
                    .then(|| root.join(&path))
            } else {
                Path::new(&path).is_absolute().then(|| PathBuf::from(&path))
            };
            if let Some(dir) = dir {
                found.push(Profile {
                    name: name.unwrap_or(path),
                    file: dir.join("cookies.sqlite"),
                    needs_full_disk_access: false,
                    running: false,
                });
            }
        }
    };
    for line in ini.lines().map(str::trim) {
        if line.starts_with('[') {
            flush(&mut current);
            let section = line.trim_matches(['[', ']']);
            current = section
                .strip_prefix("Profile")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .then_some((None, None, true));
            continue;
        }
        let (Some(c), Some((key, value))) = (current.as_mut(), line.split_once('=')) else {
            continue;
        };
        match key.trim() {
            "Name" => c.0 = Some(value.trim().into()),
            "Path" => c.1 = Some(value.trim().into()),
            "IsRelative" => c.2 = value.trim() != "0",
            _ => {}
        }
    }
    flush(&mut current);
    found
}

/// The default jar, then Safari 17's profiles under `WebKit/WebsiteDataStore`,
/// named from `SafariTabs.db` when it's readable (both need Full Disk Access).
fn safari_profiles(library: &Path) -> Vec<Profile> {
    let mut names = std::collections::HashMap::new();
    if let Ok(db) = open(&library.join("Safari/SafariTabs.db")) {
        let rows = db.prepare(
            "select external_uuid, title from bookmarks where parent = 0 and type = 1 and subtype = 2 and deleted = 0",
        );
        if let Ok(mut rows) = rows {
            let pairs = rows.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)));
            for (uuid, title) in pairs.into_iter().flatten().flatten() {
                names.insert(uuid.to_ascii_lowercase(), title.unwrap_or_default());
            }
        }
    }
    let default = names.get("defaultprofile").filter(|t| !t.is_empty()).cloned();
    let mut found = vec![Profile {
        name: default.unwrap_or_else(|| "Default".into()),
        file: library.join("Cookies/Cookies.binarycookies"),
        needs_full_disk_access: false,
        running: false,
    }];
    let stores = library.join("WebKit/WebsiteDataStore");
    let mut uuids: Vec<String> = std::fs::read_dir(&stores)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.len() == 36 && n.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .collect();
    uuids.sort();
    for uuid in uuids {
        let name = names.get(&uuid.to_ascii_lowercase()).filter(|t| !t.is_empty()).cloned();
        found.push(Profile {
            name: name.unwrap_or_else(|| uuid.clone()),
            file: stores.join(&uuid).join("Cookies/Cookies.binarycookies"),
            needs_full_disk_access: false,
            running: false,
        });
    }
    found
}

/// Reads a profile's cookies. Blocks: run it off the main thread. A Chromium
/// source asks for its Keychain item, which can put up macOS's prompt.
pub fn read(source: &Source, profile: &Profile) -> Result<Imported, ImportError> {
    let read_error = |e: rusqlite::Error| ImportError::Read(e.to_string());
    match source.engine {
        Engine::Chromium { service, account } => {
            #[cfg(target_os = "macos")]
            let key = Key::Cbc(keychain_key(service, account)?);
            #[cfg(windows)]
            let key = {
                let _ = (service, account);
                Key::Gcm(windows_key(&profile.file)?)
            };
            let imported = read_chromium(&profile.file, &key).map_err(read_error)?;
            if cfg!(windows) && imported.cookies.is_empty() && imported.skipped > 0 {
                return Err(ImportError::AppBound(source.name));
            }
            Ok(imported)
        }
        Engine::Firefox => read_firefox(&profile.file).map_err(read_error),
        Engine::Safari => {
            let bytes = std::fs::read(&profile.file).map_err(|e| match e.raw_os_error() {
                Some(EPERM) => ImportError::FullDiskAccess,
                _ => ImportError::Read(e.to_string()),
            })?;
            let cookies = parse_binary_cookies(&bytes)
                .ok_or_else(|| ImportError::Read("Cookies.binarycookies isn't in a format Commutator knows".into()))?;
            Ok(Imported { cookies, skipped: 0 })
        }
    }
}

pub const FULL_DISK_ACCESS_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

#[cfg(target_os = "macos")]
fn keychain_key(service: &'static str, account: &str) -> Result<[u8; 16], ImportError> {
    let secret = security_framework::passwords::get_generic_password(service, account).map_err(|e| {
        match e.code() {
            -25300 => ImportError::KeychainMissing(service), // errSecItemNotFound
            _ => ImportError::KeychainDenied(service),
        }
    })?;
    Ok(chromium_key(&secret))
}

/// Windows OSCrypt's key: `Local State`'s `os_crypt.encrypted_key`, base64 of
/// "DPAPI" and the key wrapped for this Windows user.
#[cfg(windows)]
fn windows_key(cookies: &Path) -> Result<[u8; 32], ImportError> {
    use base64::Engine as _;
    let unreadable = || ImportError::Read("the browser's Local State has no cookie key Windows can unlock".into());
    let state = cookies
        .ancestors()
        .map(|dir| dir.join("Local State"))
        .find(|file| file.is_file())
        .ok_or_else(unreadable)?;
    let state: serde_json::Value = std::fs::read(&state)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(unreadable)?;
    let wrapped = state["os_crypt"]["encrypted_key"]
        .as_str()
        .and_then(|key| base64::engine::general_purpose::STANDARD.decode(key).ok())
        .ok_or_else(unreadable)?;
    let wrapped = wrapped.strip_prefix(b"DPAPI").ok_or_else(unreadable)?;
    dpapi_unprotect(wrapped)
        .and_then(|key| <[u8; 32]>::try_from(key.as_slice()).ok())
        .ok_or_else(unreadable)
}

#[cfg(windows)]
fn dpapi_unprotect(data: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData},
    };
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    unsafe {
        let ok = CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let key = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Some(key)
    }
}

/// OSCrypt's macOS key: PBKDF2-HMAC-SHA1 of the Keychain secret, "saltysalt", 1003 rounds.
fn chromium_key(secret: &[u8]) -> [u8; 16] {
    let mut key = [0; 16];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA1,
        std::num::NonZeroU32::new(1003).unwrap(),
        b"saltysalt",
        secret,
        &mut key,
    );
    key
}

/// Opens a cookie database read-only, in place. A running Chromium holds its
/// database with an exclusive lock, so a locked one opens immutable: SQLite
/// then reads the file as it is, without locks, and never writes beside it.
fn open(path: &Path) -> rusqlite::Result<Connection> {
    let uri = url::Url::from_file_path(path)
        .map_err(|_| rusqlite::Error::InvalidPath(path.into()))?;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let attempt = |query: &str| {
        let db = Connection::open_with_flags(format!("{uri}?{query}"), flags)?;
        // Fail fast on a held lock instead of rusqlite's 5 s wait, and fall back.
        db.busy_timeout(std::time::Duration::ZERO)?;
        db.query_row("select count(*) from sqlite_master", [], |_| Ok(()))?;
        Ok(db)
    };
    attempt("mode=ro").or_else(|_: rusqlite::Error| attempt("immutable=1"))
}

/// Chromium's time: microseconds since 1601.
const WINDOWS_EPOCH_OFFSET: f64 = 11_644_473_600.0;

/// A Chromium cookie key: macOS's AES-128-CBC one, or Windows' AES-256-GCM one.
enum Key {
    Cbc([u8; 16]),
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Gcm([u8; 32]),
}

fn read_chromium(path: &Path, key: &Key) -> rusqlite::Result<Imported> {
    let db = open(path)?;
    let mut imported = Imported { cookies: Vec::new(), skipped: 0 };
    // Chromium razes a damaged jar to an empty file and rebuilds it later.
    let has_table = db
        .query_row("select count(*) from sqlite_master where type = 'table' and name = 'cookies'", [], |r| r.get::<_, i64>(0))?
        > 0;
    if !has_table {
        return Ok(imported);
    }
    let version: i64 = db
        .query_row("select value from meta where key = 'version'", [], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let partition = if version >= 15 { "top_frame_site_key" } else { "''" };
    let mut rows = db.prepare(&format!(
        "select host_key, name, value, encrypted_value, path, expires_utc, is_secure, is_httponly, samesite, {partition} from cookies"
    ))?;
    let mut rows = rows.query([])?;
    while let Some(r) = rows.next()? {
        let host: String = r.get(0)?;
        let encrypted: Vec<u8> = r.get(3)?;
        let partitioned = !r.get::<_, String>(9)?.is_empty();
        let value = if partitioned {
            None
        } else if encrypted.is_empty() {
            Some(r.get::<_, String>(2)?)
        } else {
            decrypt_chromium(&encrypted, key, &host, version)
        };
        let Some(value) = value else {
            imported.skipped += 1;
            continue;
        };
        let expires: i64 = r.get(5)?;
        imported.cookies.push(Cookie {
            domain: host,
            name: r.get(1)?,
            value,
            path: r.get(4)?,
            secure: r.get::<_, i64>(6)? != 0,
            http_only: r.get::<_, i64>(7)? != 0,
            expires: (expires > 0).then(|| expires as f64 / 1e6 - WINDOWS_EPOCH_OFFSET),
            // Chrome treats unspecified as Lax; WebKit would treat it as None.
            same_site: match r.get::<_, i64>(8)? {
                2 => SameSite::Strict,
                0 => SameSite::Unspecified,
                _ => SameSite::Lax,
            },
        });
    }
    Ok(imported)
}

/// macOS OSCrypt: `v10` + AES-128-CBC with an IV of 16 spaces (no prefix:
/// plain). Windows: `v10` + a 12-byte nonce + AES-256-GCM; `v20` is
/// app-bound. Database version 24 on prefixes the plaintext with SHA-256 of
/// the cookie's host.
fn decrypt_chromium(encrypted: &[u8], key: &Key, host: &str, version: i64) -> Option<String> {
    use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
    let mut buffer;
    let plain: &[u8] = match key {
        Key::Cbc(key) => match encrypted.strip_prefix(b"v10").or_else(|| encrypted.strip_prefix(b"v11")) {
            Some(payload) => {
                buffer = payload.to_vec();
                cbc::Decryptor::<aes::Aes128>::new(key.into(), &[b' '; 16].into())
                    .decrypt_padded_mut::<Pkcs7>(&mut buffer)
                    .ok()?
            }
            None => encrypted,
        },
        Key::Gcm(key) => {
            use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
            let (nonce, sealed) = encrypted.strip_prefix(b"v10")?.split_at_checked(12)?;
            buffer = sealed.to_vec();
            let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).ok()?);
            key.open_in_place(Nonce::try_assume_unique_for_key(nonce).ok()?, Aad::empty(), &mut buffer)
                .ok()?
        }
    };
    let plain = if version >= 24 {
        plain.strip_prefix(Sha256::digest(host.as_bytes()).as_slice())?
    } else {
        plain
    };
    String::from_utf8(plain.to_vec()).ok()
}

fn read_firefox(path: &Path) -> rusqlite::Result<Imported> {
    let db = open(path)?;
    // Schema 16 moved expiry from seconds to milliseconds.
    let schema: i64 = db.query_row("pragma user_version", [], |r| r.get(0))?;
    // Containers and private windows have no counterpart here: default container only.
    let mut rows = db.prepare(
        "select host, name, value, path, expiry, isSecure, isHttpOnly, sameSite from moz_cookies where originAttributes = ''",
    )?;
    let cookies = rows
        .query_map([], |r| {
            let expiry: i64 = r.get(4)?;
            Ok(Cookie {
                domain: r.get(0)?,
                name: r.get(1)?,
                value: r.get(2)?,
                path: r.get(3)?,
                secure: r.get::<_, i64>(5)? != 0,
                http_only: r.get::<_, i64>(6)? != 0,
                expires: (expiry > 0).then(|| if schema >= 16 { expiry as f64 / 1000.0 } else { expiry as f64 }),
                same_site: match r.get::<_, Option<i64>>(7)? {
                    Some(1) => SameSite::Lax,
                    Some(2) => SameSite::Strict,
                    _ => SameSite::Unspecified,
                },
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Imported { cookies, skipped: 0 })
}

/// Safari's time: seconds since 2001.
const APPLE_EPOCH_OFFSET: f64 = 978_307_200.0;

/// `Cookies.binarycookies`: "cook", a big-endian page count and sizes, then
/// pages whose bodies are little-endian. `None` for anything malformed.
fn parse_binary_cookies(file: &[u8]) -> Option<Vec<Cookie>> {
    let be = |at: usize| file.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize);
    if file.get(..4)? != b"cook" {
        return None;
    }
    let pages = be(4)?;
    let mut start = 8usize.checked_add(pages.checked_mul(4)?)?;
    let mut cookies = Vec::new();
    for ix in 0..pages {
        let size = be(8 + ix * 4)?;
        let page = file.get(start..start.checked_add(size)?)?;
        start += size;
        let le = |b: &[u8], at: usize| b.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
        let count = le(page, 4)?;
        let table_end = 12usize.checked_add(count.checked_mul(4)?)?;
        for c in 0..count {
            let at = le(page, 8 + c * 4)?;
            if at < table_end {
                return None;
            }
            let record = page.get(at..at.checked_add(le(page, at)?)?)?;
            if record.len() < 56 {
                return None;
            }
            let flags = le(record, 8)?;
            let text = |offset_at: usize| -> Option<String> {
                let from = le(record, offset_at)?;
                if from < 56 {
                    return None;
                }
                let rest = record.get(from..)?;
                let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
                String::from_utf8(rest[..end].to_vec()).ok()
            };
            let (domain, name, path, value) = (text(16)?, text(20)?, text(24)?, text(28)?);
            let expiry = f64::from_le_bytes(record.get(40..48)?.try_into().unwrap());
            if domain.is_empty() || name.is_empty() {
                continue;
            }
            cookies.push(Cookie {
                domain,
                name,
                value,
                path: if path.is_empty() { "/".into() } else { path },
                secure: flags & 1 != 0,
                http_only: flags & 4 != 0,
                expires: (expiry > 0.0).then(|| expiry + APPLE_EPOCH_OFFSET),
                // Safari's SameSite bits aren't documented; Lax never widens a cookie's reach.
                same_site: SameSite::Lax,
            });
        }
    }
    Some(cookies)
}

/// Drops cookies that have expired by `now` (Unix seconds).
pub fn unexpired(cookies: Vec<Cookie>, now: f64) -> Vec<Cookie> {
    cookies.into_iter().filter(|c| c.expires.is_none_or(|t| t > now)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Chromium jar (database version 24, so with the host binding) holding a
    /// made-up encrypted cookie, a plain one, a partitioned one and one under
    /// the wrong key; and a Firefox jar. Fixtures only, never real cookies.
    #[test]
    fn reads_chromium_firefox_and_safari_fixtures() {
        use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
        let dir = tempfile::tempdir().unwrap();
        let key = chromium_key(b"fixture-secret");
        let encrypt = |key: &[u8; 16], host: &str, value: &str| {
            let mut plain = Sha256::digest(host.as_bytes()).to_vec();
            plain.extend_from_slice(value.as_bytes());
            let len = plain.len();
            plain.resize(len + 16, 0);
            let mut out = b"v10".to_vec();
            out.extend(
                cbc::Encryptor::<aes::Aes128>::new(key.into(), &[b' '; 16].into())
                    .encrypt_padded_mut::<Pkcs7>(&mut plain, len)
                    .unwrap(),
            );
            out
        };
        let chrome = dir.path().join("Cookies");
        let db = Connection::open(&chrome).unwrap();
        db.execute_batch(
            "create table meta (key text, value text); insert into meta values ('version', '24');
             create table cookies (host_key text, name text, value text, encrypted_value blob, path text,
               expires_utc integer, is_secure integer, is_httponly integer, samesite integer, top_frame_site_key text);",
        )
        .unwrap();
        let insert = "insert into cookies values (?1, ?2, ?3, ?4, '/', ?5, 1, 1, ?6, ?7)";
        let expires = (2_000_000_000.0 + WINDOWS_EPOCH_OFFSET) as i64 * 1_000_000;
        let rows: [(&str, &str, &str, Vec<u8>, i64, i64, &str); 4] = [
            (".example.test", "sid", "", encrypt(&key, ".example.test", "fixture-value"), expires, -1, ""),
            ("app.example.test", "plain", "open", vec![], 0, 2, ""),
            (".example.test", "chips", "", encrypt(&key, ".example.test", "x"), 0, 0, "https://other.test"),
            (".example.test", "wrong", "", encrypt(&chromium_key(b"other"), ".example.test", "x"), 0, 0, ""),
        ];
        for (host, name, value, enc, expires, same_site, partition) in rows {
            db.execute(insert, rusqlite::params![host, name, value, enc, expires, same_site, partition]).unwrap();
        }
        drop(db);
        let read = read_chromium(&chrome, &Key::Cbc(key)).unwrap();
        assert_eq!(read.skipped, 2);
        let [sid, plain] = &read.cookies[..] else { panic!("two cookies") };
        assert_eq!((sid.domain.as_str(), sid.name.as_str(), sid.value.as_str()), (".example.test", "sid", "fixture-value"));
        assert!(sid.secure && sid.http_only && sid.same_site == SameSite::Lax);
        assert_eq!(sid.expires, Some(2_000_000_000.0));
        assert_eq!((plain.value.as_str(), plain.expires.is_none()), ("open", true));
        assert!(plain.same_site == SameSite::Strict);

        // Windows: v10 + nonce + AES-256-GCM, host-bound too; v20 (app-bound) is skipped.
        let gcm = [7u8; 32];
        let sealed = {
            use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
            let mut data = Sha256::digest(b".example.test").to_vec();
            data.extend_from_slice(b"windows-value");
            let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &gcm).unwrap());
            key.seal_in_place_append_tag(Nonce::assume_unique_for_key([3; 12]), Aad::empty(), &mut data).unwrap();
            [b"v10".as_slice(), &[3; 12], &data].concat()
        };
        assert_eq!(decrypt_chromium(&sealed, &Key::Gcm(gcm), ".example.test", 24).as_deref(), Some("windows-value"));
        assert!(decrypt_chromium(&sealed, &Key::Gcm([8; 32]), ".example.test", 24).is_none());
        assert!(decrypt_chromium(&[b"v20".as_slice(), &sealed[3..]].concat(), &Key::Gcm(gcm), ".example.test", 24).is_none());

        let firefox = dir.path().join("cookies.sqlite");
        let db = Connection::open(&firefox).unwrap();
        db.execute_batch(
            "pragma user_version = 16;
             create table moz_cookies (originAttributes text, host text, name text, value text, path text,
               expiry integer, isSecure integer, isHttpOnly integer, sameSite integer);
             insert into moz_cookies values ('', 'example.test', 'ff', 'v', '/', 2000000000000, 0, 1, 1);
             insert into moz_cookies values ('^userContextId=1', 'example.test', 'container', 'v', '/', 0, 0, 0, 0);",
        )
        .unwrap();
        drop(db);
        let read = read_firefox(&firefox).unwrap();
        let [ff] = &read.cookies[..] else { panic!("one cookie") };
        assert_eq!((ff.name.as_str(), ff.expires), ("ff", Some(2_000_000_000.0)));
        assert!(ff.http_only && !ff.secure && ff.same_site == SameSite::Lax);

        // One page, one record: flags secure|httpOnly, then the four strings.
        let mut record = vec![0u8; 56];
        let strings: [&[u8]; 4] = [b".example.test\0", b"safari\0", b"/\0", b"jar\0"];
        record[8..12].copy_from_slice(&5u32.to_le_bytes());
        let mut at = 56u32;
        for (ix, s) in strings.iter().enumerate() {
            record[16 + ix * 4..20 + ix * 4].copy_from_slice(&at.to_le_bytes());
            at += s.len() as u32;
        }
        record[40..48].copy_from_slice(&(2_000_000_000.0 - APPLE_EPOCH_OFFSET).to_le_bytes());
        record.extend(strings.concat());
        let len = record.len() as u32;
        record[0..4].copy_from_slice(&len.to_le_bytes());
        let mut page = vec![0, 0, 1, 0];
        page.extend(1u32.to_le_bytes());
        page.extend(16u32.to_le_bytes());
        page.extend([0; 4]);
        page.extend(record);
        let mut file = b"cook".to_vec();
        file.extend(1u32.to_be_bytes());
        file.extend((page.len() as u32).to_be_bytes());
        file.extend(&page);
        file.extend([0; 8]);
        let safari = parse_binary_cookies(&file).unwrap();
        let [s] = &safari[..] else { panic!("one cookie") };
        assert_eq!((s.domain.as_str(), s.name.as_str(), s.value.as_str()), (".example.test", "safari", "jar"));
        assert!(s.secure && s.http_only && s.expires == Some(2_000_000_000.0));
        assert!(parse_binary_cookies(&file[..file.len() - 20]).is_none());
        assert!(parse_binary_cookies(b"nope").is_none());

        assert_eq!(unexpired(safari, 2_000_000_001.0).len(), 0);

        #[cfg(target_os = "macos")]
        {
            let lock = dir.path().join("SingletonLock");
            std::os::unix::fs::symlink(format!("host-{}", std::process::id()), &lock).unwrap();
            assert!(lock_held(&lock, '-'));
            let stale = dir.path().join("lock");
            std::os::unix::fs::symlink("127.0.0.1:+999999999", &stale).unwrap();
            assert!(!lock_held(&stale, ':'));
        }

        let ini = "[Install123]\nDefault=Profiles/x\n[Profile0]\nName=default-release\nIsRelative=1\nPath=Profiles/abc.default\n[Profile1]\nName=Escape\nIsRelative=1\nPath=../../etc\n";
        let found = firefox_profiles(ini, Path::new("/ff"));
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].name.as_str(), found[0].file.as_path()), ("default-release", Path::new("/ff/Profiles/abc.default/cookies.sqlite")));
    }
}
