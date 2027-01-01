//! An iOS simulator's screen and input, through Xcode's own frameworks.
//!
//! CoreSimulator hands out the IOSurface a booted device draws into, and
//! SimulatorKit sends touches and keys as Indigo HID messages, the way
//! Simulator.app does. Both are private: they are opened at run time from the
//! selected Xcode, every selector is checked before it is sent, and what they
//! throw is caught, so another Xcode gives a message and not a crash.
//!
//! The calls and message layouts follow leaf's `src/simulator.swift`
//! (https://github.com/DeepanshuMishraa/leaf, MIT, © 2026 Deepanshu Mishra).

use std::{
    ffi::{CStr, CString, c_char, c_void},
    io::Write as _,
    panic::AssertUnwindSafe,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use block2::{ManualBlockEncoding, RcBlock};
use core_foundation::base::TCFType as _;
use core_video::pixel_buffer::{CVPixelBuffer, CVPixelBufferRef};
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject, Bool, ProtocolObject, Sel},
};
use objc2_foundation::{NSString, NSUUID};
use objc2_metal::{MTLDevice, MTLTexture, MTLTextureDescriptor};

use super::body::Body;

type Id = *mut AnyObject;

/// Sends a message without objc2's signature checks: CoreSimulator's displays
/// are remote proxies whose class doesn't implement what they forward.
macro_rules! send {
    ($to:expr, $sel:expr $(, $arg:expr => $ty:ty)* ; $ret:ty) => {{
        let imp: unsafe extern "C-unwind" fn(Id, Sel $(, $ty)*) -> $ret =
            std::mem::transmute(objc2::ffi::objc_msgSend as *const c_void);
        imp($to, $sel $(, $arg)*)
    }};
}

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceGetPixelFormat(surface: Id) -> u32;
    fn IOSurfaceGetWidth(surface: Id) -> usize;
    fn IOSurfaceGetHeight(surface: Id) -> usize;
    fn IOSurfaceGetBytesPerRow(surface: Id) -> usize;
    fn IOSurfaceGetBaseAddress(surface: Id) -> *mut c_void;
    fn IOSurfaceLock(surface: Id, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceUnlock(surface: Id, options: u32, seed: *mut u32) -> i32;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVPixelBufferCreateWithIOSurface(
        allocator: *const c_void,
        surface: Id,
        attributes: *const c_void,
        out: *mut CVPixelBufferRef,
    ) -> i32;
    fn CVPixelBufferGetIOSurface(buffer: CVPixelBufferRef) -> Id;
}

#[repr(C)]
struct VImage {
    data: *mut c_void,
    height: usize,
    width: usize,
    row_bytes: usize,
}

#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    fn vImageRotate90_ARGB8888(
        src: *const VImage,
        dst: *const VImage,
        quarters: u8,
        back: *const u8,
        flags: u32,
    ) -> isize;
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> Id;
}
unsafe extern "C" {
    fn mach_msg(
        message: *mut u32,
        option: i32,
        send_size: u32,
        receive_size: u32,
        receive_name: u32,
        timeout: u32,
        notify: u32,
    ) -> i32;
}

const BGRA: u32 = u32::from_be_bytes(*b"BGRA");

/// A retained object of the private frameworks. They are used from several
/// threads by Simulator.app too; ours only read properties and send input.
#[derive(Clone)]
struct Obj(Retained<AnyObject>);
unsafe impl Send for Obj {}
unsafe impl Sync for Obj {}

fn sel(name: &CStr) -> Sel {
    Sel::register(name)
}

impl Obj {
    unsafe fn retain(raw: Id) -> Option<Obj> {
        unsafe { Retained::retain(raw) }.map(Obj)
    }

    fn id(&self) -> Id {
        Retained::as_ptr(&self.0).cast_mut()
    }

    fn responds(&self, name: &CStr) -> bool {
        unsafe { send!(self.id(), sel(c"respondsToSelector:"), sel(name) => Sel; Bool) }.as_bool()
    }

    /// The object-valued property `name`; `None` when there is no such one.
    fn get(&self, name: &CStr) -> Option<Obj> {
        self.responds(name)
            .then(|| unsafe { Obj::retain(send!(self.id(), sel(name); Id)) })
            .flatten()
    }

    fn text(&self, name: &CStr) -> Option<String> {
        self.get(name)?.0.downcast::<NSString>().ok().map(|s| s.to_string())
    }

    fn items(&self) -> Vec<Obj> {
        let count = unsafe { send!(self.id(), sel(c"count"); usize) };
        (0..count)
            .filter_map(|i| unsafe {
                Obj::retain(send!(self.id(), sel(c"objectAtIndex:"), i => usize; Id))
            })
            .collect()
    }
}

/// Runs calls into the private frameworks; what they throw is the error.
fn guarded<R>(calls: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    autoreleasepool(|_| objc2::exception::catch(AssertUnwindSafe(calls))).unwrap_or_else(|thrown| {
        Err(match thrown {
            Some(e) => format!("Xcode's simulator frameworks failed: {e:?}"),
            None => "Xcode's simulator frameworks failed.".into(),
        })
    })
}

fn unsupported(what: &str) -> String {
    format!("This Xcode's simulator frameworks have no {what}, which showing a simulator needs.")
}

fn reason(error: Id) -> String {
    unsafe { Obj::retain(error) }
        .and_then(|e| e.text(c"localizedDescription"))
        .unwrap_or_else(|| "no reason given".into())
}

/// The full Xcode's developer folder: the selected one, else the usual place.
/// The Command Line Tools alone have no simulators.
pub fn developer_dir() -> Option<PathBuf> {
    [
        std::env::var_os("DEVELOPER_DIR").map(PathBuf::from),
        std::fs::read_link("/var/db/xcode_select_link").ok(),
        Some("/Applications/Xcode.app/Contents/Developer".into()),
    ]
    .into_iter()
    .flatten()
    .find(|dir| dir.join("usr/bin/simctl").exists())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub udid: String,
    pub name: String,
    /// "iOS 27.2"
    pub runtime: String,
    pub booted: bool,
}

/// Runs `xcrun …` of Xcode at `dir`: its output, or its last line of error.
fn xcrun(dir: &Path, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let failed = |e: std::io::Error| format!("Couldn't run xcrun: {e}");
    let mut child = Command::new("/usr/bin/xcrun")
        .args(args)
        .env("DEVELOPER_DIR", dir)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(input.as_bytes()).map_err(failed)?;
    }
    let output = child.wait_with_output().map_err(failed)?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(match error.lines().rev().find(|line| !line.trim().is_empty()) {
        Some(line) => line.trim().to_string(),
        None => format!("xcrun {} failed", args.join(" ")),
    })
}

/// The installed iPhones and iPads: running first, then the newest iOS.
pub fn list(dir: &Path) -> Result<Vec<Device>, String> {
    parse_devices(&xcrun(dir, &["simctl", "list", "devices", "available", "-j"], None)?)
}

fn parse_devices(json: &str) -> Result<Vec<Device>, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Row {
        udid: String,
        name: String,
        state: String,
        #[serde(default)]
        device_type_identifier: String,
    }
    #[derive(serde::Deserialize)]
    struct List {
        devices: std::collections::HashMap<String, Vec<Row>>,
    }
    let list: List =
        serde_json::from_str(json).map_err(|e| format!("Couldn't read simctl's list: {e}"))?;
    let mut found = Vec::new();
    for (runtime, rows) in list.devices {
        let Some((_, version)) = runtime.split_once("SimRuntime.iOS-") else {
            continue;
        };
        // "27-2", or "27-2-iPhone19-4" for one device's own runtime.
        let version: Vec<u32> = version.split('-').map_while(|part| part.parse().ok()).collect();
        let label = version.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
        for row in rows {
            // ponytail: the Duo's second screen needs a digitizer of its own
            // (leaf's `registerDigitizer`); without one a touch kills its iOS.
            if row.device_type_identifier.contains("Duo") {
                continue;
            }
            let device = Device {
                booted: row.state == "Booted",
                udid: row.udid,
                name: row.name,
                runtime: format!("iOS {label}"),
            };
            found.push((std::cmp::Reverse(version.clone()), device));
        }
    }
    found.sort_by(|(va, a), (vb, b)| {
        (!a.booted, va, &a.name, &a.udid).cmp(&(!b.booted, vb, &b.name, &b.udid))
    });
    Ok(found.into_iter().map(|(_, device)| device).collect())
}

/// Boots the device if it is off, and makes sure its input is ours. In a running
/// one that DeviceHub got to first that closes the open apps, once: from then on
/// the input stays ours.
pub fn boot(dir: &Path, udid: &str) -> Result<(), String> {
    match xcrun(dir, &["simctl", "boot", udid], None) {
        Err(e) if e.contains("current state: Booted") => {}
        booted => {
            booted?;
            // Until it is up: an open DeviceHub gets in while it boots.
            xcrun(dir, &["simctl", "bootstatus", udid], None)?;
        }
    }
    if input_taken(dir, udid) {
        take_input(dir, udid)?;
    }
    Ok(())
}

/// `simctl <verb> <device> <args>`.
pub fn simctl(dir: &Path, udid: &str, verb: &str, args: &[&str], input: Option<&str>) -> Result<String, String> {
    xcrun(dir, &[&["simctl", verb, udid], args].concat(), input)
}

/// An app on the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub name: String,
    /// Not one of iOS's own.
    pub added: bool,
}

/// The device's apps, the added ones first.
pub fn apps(dir: &Path, udid: &str) -> Result<Vec<App>, String> {
    let list = simctl(dir, udid, "listapps", &[], None)?;
    // It prints an old-style property list.
    let mut child = Command::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't run plutil: {e}"))?;
    let stdin = child.stdin.take();
    let written = std::thread::spawn(move || stdin.map(|mut stdin| stdin.write_all(list.as_bytes())));
    let output = child.wait_with_output().map_err(|e| format!("Couldn't run plutil: {e}"))?;
    let _ = written.join();
    parse_apps(&output.stdout)
}

fn parse_apps(json: &[u8]) -> Result<Vec<App>, String> {
    #[derive(serde::Deserialize)]
    struct Row {
        #[serde(rename = "ApplicationType", default)]
        kind: String,
        #[serde(rename = "CFBundleDisplayName")]
        name: Option<String>,
        #[serde(rename = "CFBundleName")]
        short: Option<String>,
    }
    let rows: std::collections::HashMap<String, Row> =
        serde_json::from_slice(json).map_err(|e| format!("Couldn't read the list of apps: {e}"))?;
    let mut apps: Vec<App> = rows
        .into_iter()
        .map(|(id, row)| App {
            name: row.name.or(row.short).unwrap_or_else(|| id.clone()),
            added: row.kind == "User",
            id,
        })
        // iOS lists its services and wallpapers too; none of them opens.
        .filter(|app| app.added || OPENABLE.contains(&app.id.as_str()))
        .collect();
    apps.sort_by_key(|app| (!app.added, app.name.to_lowercase(), app.id.clone()));
    Ok(apps)
}

/// The apps of iOS that a person can open in a simulator.
const OPENABLE: [&str; 16] = [
    "com.apple.Bridge",
    "com.apple.DocumentsApp",
    "com.apple.Fitness",
    "com.apple.Health",
    "com.apple.Maps",
    "com.apple.MobileAddressBook",
    "com.apple.MobileSMS",
    "com.apple.Passbook",
    "com.apple.Passwords",
    "com.apple.Preferences",
    "com.apple.Preview",
    "com.apple.mobilecal",
    "com.apple.mobilesafari",
    "com.apple.mobileslideshow",
    "com.apple.news",
    "com.apple.reminders",
];

/// A switch of Settings → Accessibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Contrast,
    Motion,
    Transparency,
    Bold,
    Shapes,
}

impl Access {
    pub const ALL: [(Access, &str); 5] = [
        (Access::Contrast, "Increase contrast"),
        (Access::Motion, "Reduce motion"),
        (Access::Transparency, "Reduce transparency"),
        (Access::Bold, "Bold text"),
        (Access::Shapes, "Button shapes"),
    ];

    /// Its key in `com.apple.Accessibility`, and what tells the running apps;
    /// Increase Contrast has a command of its own.
    fn stored(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Access::Contrast => return None,
            Access::Motion => ("ReduceMotionEnabled", "reduce.motion"),
            Access::Transparency => ("EnhancedBackgroundContrastEnabled", "enhance.background.contrast"),
            Access::Bold => ("EnhancedTextLegibilityEnabled", "enhance.text.legibility"),
            Access::Shapes => ("ButtonShapesEnabled", "button.shapes"),
        })
    }
}

/// The ids of the apps that run on the device.
pub fn running(dir: &Path, udid: &str) -> Result<Vec<String>, String> {
    let list = spawn(dir, udid, &["launchctl", "list"])?;
    Ok(parse_running(&list))
}

fn parse_running(list: &str) -> Vec<String> {
    // "42582 0 UIKitApplication:com.apple.mobilesafari[7c70][rb-legacy]"
    list.lines()
        .filter_map(|line| line.split_once("UIKitApplication:")?.1.split_once('['))
        .map(|(id, _)| id.to_string())
        .collect()
}

/// What an app was told when it asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Answer {
    /// Nothing yet: it will ask.
    #[default]
    None,
    Allowed,
    /// The place, with the app closed too.
    Always,
    Denied,
}

/// What an app has to ask for: `simctl privacy`'s name for it, TCC's, and ours.
pub const PERMISSIONS: [(&str, &str, &str); 10] = [
    // The place is locationd's business, not TCC's.
    ("location", "", "Location"),
    ("photos", "kTCCServicePhotos", "Photos"),
    ("photos-add", "kTCCServicePhotosAdd", "Adding photos"),
    ("contacts", "kTCCServiceAddressBook", "Contacts"),
    ("calendar", "kTCCServiceCalendar", "Calendar"),
    ("reminders", "kTCCServiceReminders", "Reminders"),
    ("microphone", "kTCCServiceMicrophone", "Microphone"),
    ("media-library", "kTCCServiceMediaLibrary", "Media library"),
    ("motion", "kTCCServiceMotion", "Motion"),
    ("siri", "kTCCServiceSiri", "Siri"),
];

pub type Answers = [Answer; PERMISSIONS.len()];

/// What `app` may use, read from the device's own files: `simctl` only sets it.
/// A file that isn't there yet has no answers.
pub fn answers(udid: &str, app: &str) -> Answers {
    let Some(home) = std::env::var_os("HOME") else {
        return Answers::default();
    };
    let library = Path::new(&home).join("Library/Developer/CoreSimulator/Devices").join(udid).join("data/Library");
    let told = tcc_answers(&library.join("TCC/TCC.db"), app).unwrap_or_default();
    PERMISSIONS.map(|(_, service, _)| match service {
        "" => place_answer(&library.join("Caches/locationd/clients.plist"), app),
        _ => told.iter().find(|(name, _)| name == service).map(|(_, answer)| *answer).unwrap_or_default(),
    })
}

fn tcc_answers(file: &Path, app: &str) -> rusqlite::Result<Vec<(String, Answer)>> {
    let tcc = rusqlite::Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut rows = tcc.prepare("SELECT service, auth_value FROM access WHERE client = ?1")?;
    rows.query_map([app], |row| {
        // 1 is "unknown"; 3 is some of the photos.
        let answer = match row.get::<_, i64>(1)? {
            0 => Answer::Denied,
            2 | 3 => Answer::Allowed,
            _ => Answer::None,
        };
        Ok((row.get(0)?, answer))
    })?
    .collect()
}

fn place_answer(file: &Path, app: &str) -> Answer {
    let key = format!("i{}:.Authorization", app.replace('.', "\\."));
    let told = Command::new("/usr/bin/plutil").args(["-extract", &key, "raw", "-o", "-"]).arg(file).output();
    match told.as_ref().map(|told| told.stdout.trim_ascii()) {
        Ok(b"1") => Answer::Denied,
        Ok(b"2") => Answer::Allowed,
        Ok(b"4") => Answer::Always,
        _ => Answer::None,
    }
}

/// How the device looks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Looks {
    pub dark: bool,
    /// `simctl ui`'s name for the text size.
    pub text: String,
    /// In [`Access::ALL`]'s order.
    pub access: [bool; 5],
}

pub fn looks(dir: &Path, udid: &str) -> Result<Looks, String> {
    let ask = |option| simctl(dir, udid, "ui", &[option], None).map(|said| said.trim().to_string());
    let stored = spawn(dir, udid, &["defaults", "read", "com.apple.Accessibility"]).unwrap_or_default();
    let on = |key: &str| {
        stored.lines().any(|line| {
            line.split_once('=').is_some_and(|(name, value)| name.trim() == key && value.trim() == "1;")
        })
    };
    let contrast = ask("increase_contrast")? == "enabled";
    Ok(Looks {
        dark: ask("appearance")? == "dark",
        text: ask("content_size")?,
        access: Access::ALL.map(|(access, _)| access.stored().map_or(contrast, |(key, _)| on(key))),
    })
}

pub fn set_access(dir: &Path, udid: &str, access: Access, on: bool) -> Result<(), String> {
    let Some((key, told)) = access.stored() else {
        let value = if on { "enabled" } else { "disabled" };
        return simctl(dir, udid, "ui", &["increase_contrast", value], None).map(drop);
    };
    let value = if on { "true" } else { "false" };
    spawn(dir, udid, &["defaults", "write", "com.apple.Accessibility", key, "-bool", value])?;
    spawn(dir, udid, &["notifyutil", "-p", &format!("com.apple.accessibility.cache.{told}")]).map(drop)
}

/// Puts `text` on the device's clipboard, and makes sure it is there: `pbcopy`
/// may succeed and change nothing (seen with Xcode 27.2), and a paste would
/// then bring whatever the person copied last.
pub fn set_clipboard(dir: &Path, udid: &str, text: &str) -> Result<(), String> {
    xcrun(dir, &["simctl", "pbcopy", udid], Some(text))?;
    if xcrun(dir, &["simctl", "pbpaste", udid], None)?.trim_end() != text.trim_end() {
        return Err("The text didn't reach the simulator's clipboard, so nothing was pasted (`simctl pbcopy` had no effect).".into());
    }
    Ok(())
}

/// Turns the device the way Simulator.app did, with a GraphicsServices event.
/// Not `devicectl`: that starts `dtuhidd`, which cuts Indigo input off
/// ([`input_taken`]).
pub fn rotate(dir: &Path, udid: &str, turn: Turn) -> Result<(), String> {
    guarded(|| {
        let device = find_device(dir, udid)?;
        let lookup = c"lookup:error:";
        if !device.responds(lookup) {
            return Err(unsupported("rotation"));
        }
        let name = NSString::from_str("PurpleWorkspacePort");
        let mut error: Id = ptr::null_mut();
        let port = unsafe {
            send!(device.id(), sel(lookup), Retained::as_ptr(&name).cast_mut().cast() => Id,
                &mut error => *mut Id; u32)
        };
        if port == 0 {
            return Err(reason(error));
        }
        let mut message = orientation_event(port, turn);
        let size = size_of_val(&message) as u32;
        const SEND: i32 = 0x1;
        const SEND_TIMEOUT: i32 = 0x10;
        match unsafe {
            mach_msg(message.as_mut_ptr(), SEND | SEND_TIMEOUT, size, 0, 0, 1000, 0)
        } {
            0 => Ok(()),
            code => Err(format!("its workspace didn't answer ({code:#x})")),
        }
    })
}

/// A mach message to `port` with a GSEvent: a device orientation change,
/// marked as coming from the host.
fn orientation_event(port: u32, turn: Turn) -> [u32; 28] {
    let mut message = [0; 28];
    message[0] = 17; // MACH_MSG_TYPE_MOVE_SEND: the send right goes along.
    message[1] = size_of_val(&message) as u32;
    message[2] = port;
    message[5] = 0x7b; // the GSEvent message
    message[6] = 50 | 0x20000;
    message[18] = 4; // bytes of the record that follows
    message[19] = match turn {
        Turn::Up => 1, // UIDeviceOrientation
        Turn::Down => 2,
        Turn::Left => 3,
        Turn::Right => 4,
    };
    message
}

/// The device's own note, for as long as it runs, that its input is ours.
const OURS: &str = "COMMUTATOR_INPUT";
/// Set to 1 by `dtuhidd`, which Xcode's DeviceHub starts in every device.
const DTUHIDD: &str = "com.apple.coredevice.dtuhidd.active";

fn spawn(dir: &Path, udid: &str, args: &[&str]) -> Result<String, String> {
    xcrun(dir, &[&["simctl", "spawn", udid], args].concat(), None)
}

fn dtuhidd_active(dir: &Path, udid: &str) -> bool {
    spawn(dir, udid, &["notifyutil", "-g", DTUHIDD]).is_ok_and(|said| said.trim().ends_with(" 1"))
}

/// Whether Xcode's DeviceHub got to this device's input first. Since iOS 27 its
/// `dtuhidd` disconnects every Indigo channel not used yet, touch too, and one
/// that was up before stays dead once reconnected; one used before (see
/// [`connect_input`]) stays. Stopping `dtuhidd` doesn't revive them.
fn input_taken(dir: &Path, udid: &str) -> bool {
    if spawn(dir, udid, &["launchctl", "getenv", OURS]).is_ok_and(|said| said.trim() == "1") {
        return false;
    }
    if dtuhidd_active(dir, udid) {
        return true;
    }
    let _ = spawn(dir, udid, &["launchctl", "setenv", OURS, "1"]);
    false
}

/// Takes the input back: `backboardd` makes its channels anew, and with the
/// state cleared keeps them. SpringBoard goes down with it, and open apps.
/// DeviceHub's own input goes on working.
fn take_input(dir: &Path, udid: &str) -> Result<(), String> {
    spawn(dir, udid, &["notifyutil", "-s", DTUHIDD, "0"])?;
    spawn(dir, udid, &["launchctl", "stop", "com.apple.backboardd"])?;
    spawn(dir, udid, &["launchctl", "setenv", OURS, "1"]).map(drop)
}

/// Which edge of the picture the framebuffer's top lies along: iOS turns what
/// it draws, not the framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Turn {
    #[default]
    Up,
    Left,
    Down,
    Right,
}

impl Turn {
    /// From a `UIInterfaceOrientation`.
    fn from_ui(orientation: u32) -> Turn {
        match orientation {
            2 => Turn::Down,
            3 => Turn::Right,
            4 => Turn::Left,
            _ => Turn::Up,
        }
    }

    /// After the device turns a quarter to the left.
    pub fn left(self) -> Turn {
        match self {
            Turn::Up => Turn::Left,
            Turn::Left => Turn::Down,
            Turn::Down => Turn::Right,
            Turn::Right => Turn::Up,
        }
    }

    /// Where a point of the upright picture is in the framebuffer, both as
    /// fractions from the top left.
    fn framebuffer(self, (x, y): (f64, f64)) -> (f64, f64) {
        match self {
            Turn::Up => (x, y),
            Turn::Left => (1.0 - y, x),
            Turn::Down => (1.0 - x, 1.0 - y),
            Turn::Right => (y, 1.0 - x),
        }
    }

    /// The other way: where a point of the framebuffer is in the upright picture.
    pub fn upright(self, (x, y): (f64, f64)) -> (f64, f64) {
        match self {
            Turn::Up => (x, y),
            Turn::Left => (y, 1.0 - x),
            Turn::Down => (1.0 - x, 1.0 - y),
            Turn::Right => (1.0 - y, x),
        }
    }

    /// vImage's quarters counterclockwise that stand the picture up.
    pub fn quarters(self) -> u8 {
        match self {
            Turn::Up => 0,
            Turn::Left => 1,
            Turn::Down => 2,
            Turn::Right => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Moved,
    Up,
}

/// The hardware buttons, by their HID usages on the consumer page: Menu and
/// Power. (iOS 27 ignores the older `IndigoHIDMessageForButton`.) iOS takes
/// Menu on iPhones without a home button too: it wakes the screen, and goes home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Home = 0x40,
    Lock = 0x30,
}

enum Input {
    Touch(Phase, (f64, f64)),
    /// A quick flick from one point to another.
    Swipe((f64, f64), (f64, f64)),
    Button(Button),
    /// A button going down or up, by its HID page and usage.
    Hold((u32, u32), bool),
    Key(u32, bool),
}

/// Whether our Lock put the screen to sleep. A simulator doesn't wake under a
/// finger as an iPhone does: it unlocks, and stays dim and hardly redrawn. So
/// the first touch only wakes it.
// ponytail: knows only of our own Lock; asking the device takes a second.
#[derive(Default)]
struct Sleep {
    asleep: bool,
    /// Lock has been down since.
    down: Option<Instant>,
    /// The finger that woke the screen is still down.
    waking: bool,
}

impl Sleep {
    /// Lock held longer than this is not the sleep button.
    const PRESS: Duration = Duration::from_millis(500);

    /// What goes to the device in place of `input`.
    fn pass(&mut self, input: Input, now: Instant) -> Option<Input> {
        const LOCK: u32 = Button::Lock as u32;
        match input {
            Input::Touch(Phase::Moved, _) if self.waking => return None,
            Input::Touch(Phase::Up, _) if self.waking => {
                self.waking = false;
                return None;
            }
            Input::Touch(Phase::Down, _) | Input::Swipe(..) if self.asleep => {
                self.asleep = false;
                self.waking = matches!(input, Input::Touch(..));
                return Some(Input::Button(Button::Home));
            }
            Input::Button(Button::Lock) => self.asleep = !self.asleep,
            Input::Button(Button::Home) => self.asleep = false,
            Input::Hold((_, LOCK), true) => self.down = Some(now),
            Input::Hold((_, LOCK), false) => {
                if self.down.take().is_some_and(|down| now - down < Self::PRESS) {
                    self.asleep = !self.asleep;
                }
            }
            _ => {}
        }
        Some(input)
    }
}

#[derive(Default)]
struct Shown {
    surface: Option<Obj>,
    turn: Turn,
}

/// What CoreSimulator's callbacks tell the view, from their own queue.
#[derive(Default)]
struct Feed {
    shown: Mutex<Shown>,
    changed: tokio::sync::Notify,
}

impl Feed {
    fn update(&self, change: impl FnOnce(&mut Shown)) {
        change(&mut self.shown.lock().unwrap_or_else(|e| e.into_inner()));
        self.changed.notify_one();
    }
}

/// A new frame, or a change of size or orientation; frames missed while the
/// view was busy count once.
#[derive(Clone)]
pub struct Changes(Arc<Feed>);

impl Changes {
    pub async fn next(&self) {
        self.0.changed.notified().await
    }

    /// False once the device shut down.
    pub fn has_picture(&self) -> bool {
        self.0.shown.lock().unwrap_or_else(|e| e.into_inner()).surface.is_some()
    }
}

/// A running device's screen, followed until it is dropped.
pub struct Screen {
    display: Obj,
    callbacks: Obj,
    feed: Arc<Feed>,
    input: mpsc::Sender<Input>,
    /// The surface as a pixel buffer, by the surface's address.
    buffer: Option<(Id, CVPixelBuffer)>,
    body: Body,
}

// SAFETY: the surface's address is only compared, and a CVPixelBuffer is a
// CoreFoundation object, retained and released from any thread.
unsafe impl Send for Screen {}

impl Screen {
    /// Attaches to a device; `None` until it has booted far enough to have a
    /// screen. Slow (it talks to CoreSimulator's service): not on the main thread.
    pub fn attach(dir: &Path, udid: &str) -> Result<Option<Screen>, String> {
        guarded(|| {
            let device = find_device(dir, udid)?;
            let Some(display) = built_in_display(&device) else {
                return Ok(None);
            };
            let Some(surface) = display.get(c"framebufferSurface") else {
                return Ok(None);
            };
            let turn = display.get(c"screenProperties").map(|p| turn_of(&p)).unwrap_or_default();
            let feed = Arc::new(Feed::default());
            let body = body_of(&device, &surface);
            feed.update(|shown| *shown = Shown { surface: Some(surface), turn });
            let input = connect_input(&device)?;
            let callbacks = follow(&display, &feed)?;
            Ok(Some(Screen { display, callbacks, feed, input, buffer: None, body }))
        })
    }

    pub fn changes(&self) -> Changes {
        Changes(self.feed.clone())
    }

    pub fn turn(&self) -> Turn {
        self.feed.shown.lock().unwrap_or_else(|e| e.into_inner()).turn
    }

    /// The device around the screen.
    pub fn body(&self) -> &Body {
        &self.body
    }

    fn surface(&self) -> Option<Obj> {
        self.feed.shown.lock().unwrap_or_else(|e| e.into_inner()).surface.clone()
    }

    /// What the screen shows now, lying as the framebuffer does; `None` once
    /// the device shut down.
    pub fn frame(&mut self) -> Result<Option<CVPixelBuffer>, String> {
        let Some(surface) = self.surface() else {
            return Ok(None);
        };
        match &self.buffer {
            Some((id, buffer)) if *id == surface.id() => Ok(Some(buffer.clone())),
            _ => {
                let buffer = wrap(&surface)?;
                self.buffer = Some((surface.id(), buffer.clone()));
                Ok(Some(buffer))
            }
        }
    }

    /// The upright picture's width, height and RGBA bytes.
    pub fn pixels(&self) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
        let Some(surface) = self.surface() else {
            return Ok(None);
        };
        rgba(&match self.turn() {
            Turn::Up => wrap(&surface)?,
            turn => upright(&surface, turn)?,
        })
        .map(Some)
    }

    /// A touch at a point of the upright picture, as fractions from its top left.
    pub fn touch(&self, phase: Phase, at: (f64, f64)) {
        let at = self.turn().framebuffer((at.0.clamp(0.0, 1.0), at.1.clamp(0.0, 1.0)));
        let _ = self.input.send(Input::Touch(phase, at));
    }

    /// A quick flick between two points of the upright picture.
    pub fn swipe(&self, from: (f64, f64), to: (f64, f64)) {
        let turn = self.turn();
        let _ = self.input.send(Input::Swipe(turn.framebuffer(from), turn.framebuffer(to)));
    }

    pub fn press(&self, button: Button) {
        let _ = self.input.send(Input::Button(button));
    }

    /// A physical button going down or up, by its HID page and usage.
    pub fn hold(&self, button: (u32, u32), down: bool) {
        let _ = self.input.send(Input::Hold(button, down));
    }

    /// A key going down or up, by its USB HID usage ([`key_usage`]).
    pub fn key(&self, usage: u32, down: bool) {
        let _ = self.input.send(Input::Key(usage, down));
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = guarded(|| {
            let name = c"unregisterScreenCallbacksWithUUID:";
            if self.display.responds(name) {
                unsafe { send!(self.display.id(), sel(name), self.callbacks.id() => Id; ()) };
            }
            Ok(())
        });
    }
}

fn find_device(dir: &Path, udid: &str) -> Result<Obj, String> {
    let open = |path: &Path| {
        CString::new(path.as_os_str().as_encoded_bytes())
            .is_ok_and(|path| !unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW) }.is_null())
    };
    if !open(Path::new("/Library/Developer/PrivateFrameworks/CoreSimulator.framework/CoreSimulator")) {
        return Err("CoreSimulator isn't installed. Open Xcode once so it finishes installing, then try again.".into());
    }
    let kit = "SimulatorKit.framework/SimulatorKit";
    let kits = [
        dir.join("../SharedFrameworks").join(kit),
        dir.join("Library/PrivateFrameworks").join(kit),
    ];
    if !kits.iter().any(|kit| open(kit)) {
        return Err(format!("Couldn't open SimulatorKit of the Xcode at {}.", dir.display()));
    }
    let context = AnyClass::get(c"SimServiceContext").ok_or_else(|| unsupported("SimServiceContext"))?;
    let context = unsafe { Obj::retain(ptr::from_ref(context).cast::<AnyObject>().cast_mut()) }
        .ok_or_else(|| unsupported("SimServiceContext"))?;
    let shared = c"sharedServiceContextForDeveloperDir:error:";
    if !context.responds(shared) {
        return Err(unsupported("sharedServiceContextForDeveloperDir:"));
    }
    let path = NSString::from_str(&dir.to_string_lossy());
    let mut error: Id = ptr::null_mut();
    let context = unsafe {
        Obj::retain(send!(context.id(), sel(shared),
            Retained::as_ptr(&path) => *const NSString, &mut error => *mut Id; Id))
    }
    .ok_or_else(|| format!("CoreSimulator didn't start: {}", reason(error)))?;
    let default_set = c"defaultDeviceSetWithError:";
    if !context.responds(default_set) {
        return Err(unsupported("defaultDeviceSetWithError:"));
    }
    let set = unsafe {
        Obj::retain(send!(context.id(), sel(default_set), &mut error => *mut Id; Id))
    }
    .ok_or_else(|| format!("CoreSimulator didn't open its devices: {}", reason(error)))?;
    set.get(c"devices")
        .ok_or_else(|| unsupported("devices"))?
        .items()
        .into_iter()
        .find(|device| {
            let id = device.get(c"UDID").and_then(|id| id.0.downcast::<NSUUID>().ok());
            id.is_some_and(|id| id.UUIDString().to_string().eq_ignore_ascii_case(udid))
        })
        .ok_or_else(|| "This simulator is no longer installed.".into())
}

/// The device's own screen, not CarPlay's or an external one.
fn built_in_display(device: &Obj) -> Option<Obj> {
    let ports = device.get(c"io")?.get(c"ioPorts")?.items();
    let mut displays: Vec<Obj> = ports
        .iter()
        .filter_map(|port| port.get(c"descriptor"))
        .filter(|descriptor| descriptor.responds(c"framebufferSurface"))
        .collect();
    let own = displays.iter().position(|display| {
        display.get(c"state").is_some_and(|state| {
            state.responds(c"displayClass")
                && unsafe { send!(state.id(), sel(c"displayClass"); u16) } == 0
        })
    });
    (!displays.is_empty()).then(|| displays.swap_remove(own.unwrap_or(0)))
}

/// The device's body, by what CoreSimulator knows of its type.
fn body_of(device: &Obj, surface: &Obj) -> Body {
    let kind = device.get(c"deviceType");
    let text = |name: &CStr| kind.as_ref().and_then(|kind| kind.text(name));
    let (w, h) = unsafe { (IOSurfaceGetWidth(surface.id()), IOSurfaceGetHeight(surface.id())) };
    let scale = kind
        .as_ref()
        .filter(|kind| kind.responds(c"mainScreenScale"))
        .map(|kind| unsafe { send!(kind.id(), sel(c"mainScreenScale"); f32) })
        .filter(|scale| (1.0..=4.0).contains(scale))
        .unwrap_or(3.0);
    // Square-cornered screens have no mask.
    let square = kind.as_ref().is_some_and(|kind| {
        kind.responds(c"framebufferMaskURL") && kind.get(c"framebufferMaskURL").is_none()
    });
    let name = text(c"name").unwrap_or_default();
    let chrome = text(c"chromeIdentifier");
    Body::of(&name, (w as f32 / scale, h as f32 / scale), chrome.as_deref(), square)
}

fn turn_of(properties: &Obj) -> Turn {
    match properties.responds(c"uiOrientation") {
        true => Turn::from_ui(unsafe { send!(properties.id(), sel(c"uiOrientation"); u32) }),
        false => Turn::Up,
    }
}

/// The callbacks' type signatures: the display is another process's, and
/// CoreSimulator refuses a block it can't tell the arguments of.
macro_rules! signature {
    ($name:ident, $args:ty, $encoding:expr) => {
        struct $name;
        // SAFETY: what clang writes for a 64-bit block with these arguments.
        unsafe impl ManualBlockEncoding for $name {
            type Arguments = $args;
            type Return = ();
            const ENCODING_CSTR: &'static CStr = $encoding;
        }
    };
}
signature!(OnFrame, (), c"v8@?0");
signature!(OnSurfaces, (Id, Id), cr#"v24@?0@"IOSurface"8@"IOSurface"16"#);
signature!(OnProperties, (Id,), c"v16@?0@8");

/// Has the display report into `feed`; the id to stop it by.
fn follow(display: &Obj, feed: &Arc<Feed>) -> Result<Obj, String> {
    let name = c"registerScreenCallbacksWithUUID:callbackQueue:frameCallback:surfacesChangedCallback:propertiesChangedCallback:";
    if !display.responds(name) {
        return Err(unsupported("screen callbacks"));
    }
    let id = Obj(Retained::into_super(Retained::into_super(NSUUID::new())));
    // Created once and kept: the callbacks can outlast a view.
    static QUEUE: std::sync::OnceLock<Obj> = std::sync::OnceLock::new();
    let queue = QUEUE.get_or_init(|| unsafe {
        let queue = dispatch_queue_create(c"commutator.simulator".as_ptr(), ptr::null());
        Obj(Retained::from_raw(queue).expect("a dispatch queue"))
    });
    let on_frame = feed.clone();
    let frame = RcBlock::with_encoding::<_, _, _, OnFrame>(move || on_frame.changed.notify_one());
    let on_surfaces = feed.clone();
    let surfaces = RcBlock::with_encoding::<_, _, _, OnSurfaces>(move |surface: Id, _masked: Id| {
        let surface = unsafe { Obj::retain(surface) };
        on_surfaces.update(|shown| shown.surface = surface);
    });
    let on_properties = feed.clone();
    let properties = RcBlock::with_encoding::<_, _, _, OnProperties>(move |properties: Id| {
        if let Some(properties) = unsafe { Obj::retain(properties) } {
            on_properties.update(|shown| shown.turn = turn_of(&properties));
        }
    });
    unsafe {
        send!(display.id(), sel(name),
            id.id() => Id,
            queue.id() => Id,
            RcBlock::as_ptr(&frame) => *mut block2::Block<dyn Fn()>,
            RcBlock::as_ptr(&surfaces) => *mut block2::Block<dyn Fn(Id, Id)>,
            RcBlock::as_ptr(&properties) => *mut block2::Block<dyn Fn(Id)>; ());
    }
    Ok(id)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Pair(f64, f64);

type MouseMessage = unsafe extern "C-unwind" fn(*const Pair, *const Pair, u32, usize, Pair, usize) -> *mut c_void;
type ButtonMessage = unsafe extern "C-unwind" fn(u32, u32, u32, u32) -> *mut c_void;
type KeyMessage = unsafe extern "C-unwind" fn(u32, u32) -> *mut c_void;

/// How often, and how many times, a fresh connection claims its input channels.
const CLAIM_EVERY: Duration = Duration::from_millis(500);
const CLAIMS: u32 = 40;

/// Opens the device's input; the thread that sends it ends with the sender.
fn connect_input(device: &Obj) -> Result<mpsc::Sender<Input>, String> {
    let symbol = |name: &CStr| {
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        (!found.is_null()).then_some(found).ok_or_else(|| unsupported(&name.to_string_lossy()))
    };
    let mouse = symbol(c"IndigoHIDMessageForMouseNSEvent")?;
    let button = symbol(c"IndigoHIDMessageForHIDArbitrary")?;
    let key = symbol(c"IndigoHIDMessageForKeyboardArbitrary")?;
    let (mouse, button, key) = unsafe {
        (
            std::mem::transmute::<*mut c_void, MouseMessage>(mouse),
            std::mem::transmute::<*mut c_void, ButtonMessage>(button),
            std::mem::transmute::<*mut c_void, KeyMessage>(key),
        )
    };
    let class = AnyClass::get(c"SimulatorKit.SimDeviceLegacyHIDClient")
        .or_else(|| AnyClass::get(c"_TtC12SimulatorKit24SimDeviceLegacyHIDClient"))
        .ok_or_else(|| unsupported("SimDeviceLegacyHIDClient"))?;
    let (init, deliver) = (
        sel(c"initWithDevice:error:"),
        sel(c"sendWithMessage:freeWhenDone:completionQueue:completion:"),
    );
    if class.instance_method(init).is_none() || class.instance_method(deliver).is_none() {
        return Err(unsupported("simulator input"));
    }
    let mut error: Id = ptr::null_mut();
    let client = unsafe {
        let class = ptr::from_ref(class).cast::<AnyObject>().cast_mut();
        let allocated = send!(class, sel(c"alloc"); Id);
        Retained::from_raw(send!(allocated, init, device.id() => Id, &mut error => *mut Id; Id))
    }
    .map(Obj)
    .ok_or_else(|| format!("The simulator takes no input: {}", reason(error)))?;

    let (tx, rx) = mpsc::channel::<Input>();
    std::thread::Builder::new()
        .name("simulator-input".into())
        .spawn(move || {
            let client = client;
            // The client frees the message. A null one is a move too soon
            // after the last, which Indigo drops.
            let post = |message: *mut c_void| unsafe {
                if !message.is_null() {
                    send!(client.id(), deliver, message => *mut c_void, Bool::YES => Bool,
                        ptr::null_mut() => Id, ptr::null_mut() => Id; ());
                }
            };
            // Indigo's targets: the built-in touch screen, the buttons.
            const SCREEN: u32 = 0x32;
            const BUTTONS: u32 = 0x33;
            const CONSUMER_PAGE: u32 = 0x0c;
            let hold = |(page, usage): (u32, u32), down: bool| {
                post(unsafe { button(BUTTONS, page, usage, if down { 1 } else { 2 }) })
            };
            let mut edge = 0;
            let mut touch = |phase: Phase, at: (f64, f64)| {
                // NSEventTypeLeftMouseDown, Dragged and Up.
                let event = match phase {
                    Phase::Down => {
                        edge = edge_at(at);
                        1
                    }
                    Phase::Moved => 6,
                    Phase::Up => 2,
                };
                post(unsafe {
                    mouse(&Pair(at.0, at.1), ptr::null(), SCREEN, event, Pair(1.0, 1.0), edge)
                });
            };
            // Nothing is down yet, so letting go changes nothing on the device;
            // it only makes the three channels used ([`input_taken`]). One that
            // is still booting may miss it: again, until there is real input.
            let claims = || [
                Input::Touch(Phase::Up, (0.5, 0.5)),
                Input::Hold((CONSUMER_PAGE, Button::Lock as u32), false),
                Input::Key(MODIFIERS[1], false),
            ];
            let mut inputs: Vec<Input> = claims().into();
            let mut sleep = Sleep::default();
            let mut claiming = CLAIMS;
            loop {
                if inputs.is_empty() {
                    match rx.recv_timeout(if claiming > 0 { CLAIM_EVERY } else { Duration::MAX }) {
                        Ok(input) => {
                            claiming = 0;
                            inputs.push(input);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            claiming -= 1;
                            inputs.extend(claims());
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                let Some(input) = sleep.pass(inputs.remove(0), Instant::now()) else {
                    continue;
                };
                let sent = guarded(|| {
                    match input {
                        Input::Touch(phase, at) => touch(phase, at),
                        Input::Swipe(from, to) => {
                            touch(Phase::Down, from);
                            for step in 1..=14 {
                                // Indigo drops moves closer than 16 ms.
                                std::thread::sleep(Duration::from_millis(17));
                                let t = f64::from(step) / 14.0;
                                let at = |from: f64, to: f64| from + (to - from) * t;
                                touch(Phase::Moved, (at(from.0, to.0), at(from.1, to.1)));
                            }
                            touch(Phase::Up, to);
                        }
                        Input::Button(source) => {
                            hold((CONSUMER_PAGE, source as u32), true);
                            std::thread::sleep(Duration::from_millis(80));
                            hold((CONSUMER_PAGE, source as u32), false);
                        }
                        Input::Hold(source, down) => hold(source, down),
                        Input::Key(usage, down) => {
                            post(unsafe { key(usage, if down { 1 } else { 2 }) });
                        }
                    }
                    Ok(())
                });
                if let Err(error) = sent {
                    tracing::warn!("simulator input: {error}");
                }
            }
        })
        .map_err(|e| format!("Couldn't start simulator input: {e}"))?;
    Ok(tx)
}

/// Indigo's name for the framebuffer edge a touch begins on, 0 for none: iOS
/// takes its own gestures (Home, Notification Center) only from marked touches.
fn edge_at((x, y): (f64, f64)) -> usize {
    const WIDTH: f64 = 0.02;
    match () {
        _ if y > 1.0 - WIDTH => 3,
        _ if y < WIDTH => 1,
        _ if x < WIDTH => 2,
        _ if x > 1.0 - WIDTH => 4,
        _ => 0,
    }
}

/// `surface` as the pixel buffer GPUI draws, without a copy.
fn wrap(surface: &Obj) -> Result<CVPixelBuffer, String> {
    // GPUI draws BGRA; it panics on a format it doesn't know.
    let format = unsafe { IOSurfaceGetPixelFormat(surface.id()) };
    if format != BGRA {
        return Err(format!("This simulator's screen has a pixel format that can't be shown ({format:#x})."));
    }
    let mut buffer: CVPixelBufferRef = ptr::null_mut();
    let status = unsafe {
        CVPixelBufferCreateWithIOSurface(ptr::null(), surface.id(), ptr::null(), &mut buffer)
    };
    if status != 0 || buffer.is_null() {
        return Err(format!("Couldn't show the simulator's screen (CoreVideo {status})."));
    }
    Ok(unsafe { CVPixelBuffer::wrap_under_create_rule(buffer) })
}

/// A copy of `surface` turned upright.
fn upright(surface: &Obj, turn: Turn) -> Result<CVPixelBuffer, String> {
    if unsafe { IOSurfaceGetPixelFormat(surface.id()) } != BGRA {
        return wrap(surface);
    }
    let (w, h) = unsafe { (IOSurfaceGetWidth(surface.id()), IOSurfaceGetHeight(surface.id())) };
    let (width, height) = if turn == Turn::Down { (w, h) } else { (h, w) };
    let target = new_picture(width, height)?;
    let to = unsafe { CVPixelBufferGetIOSurface(target.as_concrete_TypeRef()) };
    let image = |surface: Id, width, height| unsafe {
        VImage {
            data: IOSurfaceGetBaseAddress(surface),
            height,
            width,
            row_bytes: IOSurfaceGetBytesPerRow(surface),
        }
    };
    const READ_ONLY: u32 = 1;
    let turned = unsafe {
        IOSurfaceLock(surface.id(), READ_ONLY, ptr::null_mut());
        IOSurfaceLock(to, 0, ptr::null_mut());
        let turned = vImageRotate90_ARGB8888(
            &image(surface.id(), w, h),
            &image(to, width, height),
            turn.quarters(),
            [0u8; 4].as_ptr(),
            0,
        );
        IOSurfaceUnlock(to, 0, ptr::null_mut());
        IOSurfaceUnlock(surface.id(), READ_ONLY, ptr::null_mut());
        turned
    };
    match turned {
        0 => Ok(target),
        error => Err(format!("Couldn't turn the simulator's screen (vImage {error}).")),
    }
}

/// A BGRA buffer's width, height and RGBA bytes.
fn rgba(frame: &CVPixelBuffer) -> Result<(u32, u32, Vec<u8>), String> {
    use core_video::pixel_buffer::kCVPixelBufferLock_ReadOnly as READ_ONLY;
    let (width, height, stride) = (frame.get_width(), frame.get_height(), frame.get_bytes_per_row());
    if frame.lock_base_address(READ_ONLY) != 0 {
        return Err("Couldn't read the simulator's screen.".into());
    }
    let mut pixels = Vec::with_capacity(width * height * 4);
    // SAFETY: locked, a BGRA buffer has `height` rows of `stride` bytes.
    unsafe {
        let base = frame.get_base_address().cast::<u8>();
        for row in 0..if base.is_null() { 0 } else { height } {
            pixels.extend_from_slice(std::slice::from_raw_parts(base.add(row * stride), width * 4));
        }
    }
    frame.unlock_base_address(READ_ONLY);
    pixels.chunks_exact_mut(4).for_each(|pixel| pixel.swap(0, 2));
    Ok((width as u32, height as u32, pixels))
}

/// An empty BGRA picture for Metal to draw and GPUI to show.
pub fn new_picture(width: usize, height: usize) -> Result<CVPixelBuffer, String> {
    wrap(&new_surface(width, height)?)
}

/// A texture over the picture's own memory.
pub fn texture(
    device: &ProtocolObject<dyn MTLDevice>,
    plan: &MTLTextureDescriptor,
    picture: &CVPixelBuffer,
) -> Option<Retained<ProtocolObject<dyn MTLTexture>>> {
    let surface = unsafe { CVPixelBufferGetIOSurface(picture.as_concrete_TypeRef()) };
    // SAFETY: the buffer owns its surface, and the texture retains it.
    let surface = ptr::NonNull::new(surface)?.cast();
    device.newTextureWithDescriptor_iosurface_plane(plan, unsafe { surface.as_ref() }, 0)
}

/// An empty BGRA surface.
fn new_surface(width: usize, height: usize) -> Result<Obj, String> {
    use objc2_foundation::{NSDictionary, NSNumber};
    let keys = ["IOSurfaceWidth", "IOSurfaceHeight", "IOSurfaceBytesPerElement", "IOSurfacePixelFormat"]
        .map(NSString::from_str);
    let values = [width, height, 4, BGRA as usize].map(NSNumber::new_usize);
    let properties = NSDictionary::from_retained_objects(&keys.each_ref().map(|k| &**k), &values);
    let surface = unsafe {
        let class = AnyClass::get(c"IOSurface").ok_or("There is no IOSurface class.")?;
        let class = ptr::from_ref(class).cast::<AnyObject>().cast_mut();
        let allocated = send!(class, sel(c"alloc"); Id);
        let init = sel(c"initWithProperties:");
        Retained::from_raw(send!(allocated, init, Retained::as_ptr(&properties).cast_mut().cast() => Id; Id))
    };
    surface.map(Obj).ok_or_else(|| "Couldn't allocate the simulator's picture.".into())
}

/// What Shift makes of the keys that aren't letters, on a US keyboard.
const SHIFTED: &str = "!@#$%^&*()_+{}|:\"~<>?";

/// The key that types `c` on a US keyboard, and whether Shift goes with it.
pub fn typing_key(c: char) -> Option<(bool, u32)> {
    let usage = match c {
        '\n' => key_usage("enter"),
        '\t' => key_usage("tab"),
        ' ' => key_usage("space"),
        c => key_usage(c.encode_utf8(&mut [0; 4])),
    };
    Some((c.is_ascii_uppercase() || SHIFTED.contains(c), usage?))
}

/// The USB HID usage (page 7) of GPUI's key, by its place on a US keyboard:
/// the device types it in its own layout, as with a real one.
pub fn key_usage(key: &str) -> Option<u32> {
    let named = match key {
        "enter" => 0x28,
        "escape" => 0x29,
        "backspace" => 0x2a,
        "tab" => 0x2b,
        "space" => 0x2c,
        "home" => 0x4a,
        "pageup" => 0x4b,
        "delete" => 0x4c,
        "end" => 0x4d,
        "pagedown" => 0x4e,
        "right" => 0x4f,
        "left" => 0x50,
        "down" => 0x51,
        "up" => 0x52,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    // GPUI names some keys by what Shift makes of them.
    const PLAIN: &str = "1234567890-=[]\\;'`,./";
    let c = match SHIFTED.chars().position(|s| s == c) {
        Some(i) => PLAIN.chars().nth(i)?,
        None => c.to_ascii_lowercase(),
    };
    Some(match c {
        'a'..='z' => 0x04 + (c as u32 - 'a' as u32),
        '1'..='9' => 0x1e + (c as u32 - '1' as u32),
        '0' => 0x27,
        '-' => 0x2d,
        '=' => 0x2e,
        '[' => 0x2f,
        ']' => 0x30,
        '\\' => 0x31,
        ';' => 0x33,
        '\'' => 0x34,
        '`' => 0x35,
        ',' => 0x36,
        '.' => 0x37,
        '/' => 0x38,
        _ => return None,
    })
}

/// The left-hand modifiers' usages: Control, Shift, Option, Command.
pub const MODIFIERS: [u32; 4] = [0xe0, 0xe1, 0xe2, 0xe3];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_screen_reads_upright() {
        // Two pixels, one above the other: red, then blue.
        let surface = new_surface(1, 2).unwrap();
        unsafe {
            IOSurfaceLock(surface.id(), 0, ptr::null_mut());
            let (base, stride) = (IOSurfaceGetBaseAddress(surface.id()), IOSurfaceGetBytesPerRow(surface.id()));
            base.cast::<[u8; 4]>().write([0, 0, 255, 255]);
            base.cast::<u8>().add(stride).cast::<[u8; 4]>().write([255, 0, 0, 255]);
            IOSurfaceUnlock(surface.id(), 0, ptr::null_mut());
        }
        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        let read = |turn| rgba(&upright(&surface, turn).unwrap()).unwrap();
        assert_eq!(rgba(&wrap(&surface).unwrap()).unwrap(), (1, 2, [red, blue].concat()));
        assert_eq!(read(Turn::Left), (2, 1, [red, blue].concat()));
        assert_eq!(read(Turn::Down), (1, 2, [blue, red].concat()));
        assert_eq!(read(Turn::Right), (2, 1, [blue, red].concat()));
        // The point a touch goes to is the pixel seen there.
        assert_eq!(Turn::Left.framebuffer((0.0, 0.5)), (0.5, 0.0));
    }

    #[test]
    fn lists_running_devices_first_then_the_newest_ios() {
        let json = r#"{"devices": {
            "com.apple.CoreSimulator.SimRuntime.iOS-18-6": [
                {"udid": "A", "name": "iPhone 16", "state": "Booted"}],
            "com.apple.CoreSimulator.SimRuntime.watchOS-11-5": [
                {"udid": "W", "name": "Watch", "state": "Booted"}],
            "com.apple.CoreSimulator.SimRuntime.iOS-27-2-iPhone19-4": [
                {"udid": "D", "name": "iPhone Duo", "state": "Shutdown",
                 "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-Duo"}],
            "com.apple.CoreSimulator.SimRuntime.iOS-9-3": [
                {"udid": "O", "name": "iPad", "state": "Shutdown"}],
            "com.apple.CoreSimulator.SimRuntime.iOS-27-2": [
                {"udid": "C", "name": "iPhone 18", "state": "Shutdown"},
                {"udid": "B", "name": "iPad", "state": "Shutdown"}]
        }}"#;
        let devices = parse_devices(json).unwrap();
        let order: Vec<_> = devices.iter().map(|d| (d.udid.as_str(), d.runtime.as_str())).collect();
        assert_eq!(order, [("A", "iOS 18.6"), ("B", "iOS 27.2"), ("C", "iOS 27.2"), ("O", "iOS 9.3")]);
        assert!(devices[0].booted);
    }

    #[test]
    fn running_apps_and_their_answers_are_read() {
        let list = "PID\tStatus\tLabel\n42582\t0\tUIKitApplication:com.a.b[7c70][rb-legacy]\n-\t0\tcom.apple.x\n";
        assert_eq!(parse_running(list), ["com.a.b"]);

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("TCC.db");
        let tcc = rusqlite::Connection::open(&file).unwrap();
        tcc.execute_batch(
            "CREATE TABLE access (service TEXT, client TEXT, auth_value INTEGER);
             INSERT INTO access VALUES ('kTCCServicePhotos', 'com.a.b', 3), ('kTCCServiceSiri', 'com.a.b', 0),
                                       ('kTCCServiceMotion', 'com.other', 2);",
        )
        .unwrap();
        let told = tcc_answers(&file, "com.a.b").unwrap();
        assert_eq!(told, [("kTCCServicePhotos".into(), Answer::Allowed), ("kTCCServiceSiri".into(), Answer::Denied)]);
        assert!(tcc_answers(&dir.path().join("none.db"), "com.a.b").is_err());

        let places = dir.path().join("clients.plist");
        std::fs::write(&places, r#"{"icom.a.b:" = {Authorization = 4;};}"#).unwrap();
        assert_eq!(place_answer(&places, "com.a.b"), Answer::Always);
        assert_eq!(place_answer(&places, "com.a"), Answer::None);
    }

    #[test]
    fn lists_added_apps_first_and_no_services() {
        let json = br#"{
            "com.apple.Maps": {"ApplicationType": "System", "CFBundleDisplayName": "Maps"},
            "com.apple.springboard": {"ApplicationType": "System", "CFBundleDisplayName": "SpringBoard"},
            "dev.zebra": {"ApplicationType": "User", "CFBundleName": "Zebra"}}"#;
        let apps = parse_apps(json).unwrap();
        let names: Vec<_> = apps.iter().map(|app| (app.name.as_str(), app.added)).collect();
        assert_eq!(names, [("Zebra", true), ("Maps", false)]);
    }

    /// The turned copy and a touch on it agree on where a point is.
    #[test]
    fn a_touch_lands_on_the_pixel_shown_there() {
        let (w, h) = (3usize, 5usize);
        let surface = new_surface(w, h).unwrap();
        let pixel = |surface: Id, x: usize, y: usize| unsafe {
            IOSurfaceGetBaseAddress(surface)
                .cast::<u8>()
                .add(y * IOSurfaceGetBytesPerRow(surface) + x * 4)
        };
        unsafe {
            IOSurfaceLock(surface.id(), 0, ptr::null_mut());
            for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
                *pixel(surface.id(), x, y) = (y * w + x) as u8;
            }
            IOSurfaceUnlock(surface.id(), 0, ptr::null_mut());
        }
        for turn in [Turn::Left, Turn::Down, Turn::Right] {
            let picture = upright(&surface, turn).unwrap();
            let shown = unsafe { CVPixelBufferGetIOSurface(picture.as_concrete_TypeRef()) };
            let (pw, ph) = (picture.get_width(), picture.get_height());
            for (y, x) in (0..ph).flat_map(|y| (0..pw).map(move |x| (y, x))) {
                let at = ((x as f64 + 0.5) / pw as f64, (y as f64 + 0.5) / ph as f64);
                let (fx, fy) = turn.framebuffer(at);
                let (fx, fy) = ((fx * w as f64) as usize, (fy * h as f64) as usize);
                assert_eq!(unsafe { *pixel(shown, x, y) }, (fy * w + fx) as u8, "{turn:?} {x},{y}");
                assert_eq!(turn.upright(turn.framebuffer((0.25, 0.75))), (0.25, 0.75));
            }
        }
    }

    /// Home in landscape begins on a side of the framebuffer.
    #[test]
    fn the_bottom_of_the_picture_is_the_edge_ios_expects() {
        let edges = [Turn::Up, Turn::Left, Turn::Down, Turn::Right]
            .map(|turn| edge_at(turn.framebuffer((0.5, 0.995))));
        assert_eq!(edges, [3, 2, 1, 4]);
        assert_eq!(edge_at((0.5, 0.5)), 0);
    }

    #[test]
    fn a_touch_after_lock_only_wakes_the_screen() {
        let (mut sleep, now, at) = (Sleep::default(), Instant::now(), (0.5, 0.5));
        let lock = |down| Input::Hold((0x0c, Button::Lock as u32), down);
        let touch = |sleep: &mut Sleep, phase| sleep.pass(Input::Touch(phase, at), now);
        // A release alone, as sent to claim the input, is no press.
        sleep.pass(lock(false), now);
        assert!(matches!(touch(&mut sleep, Phase::Down), Some(Input::Touch(..))));
        sleep.pass(lock(true), now);
        sleep.pass(lock(false), now + Duration::from_millis(100));
        assert!(matches!(touch(&mut sleep, Phase::Down), Some(Input::Button(Button::Home))));
        assert!(touch(&mut sleep, Phase::Moved).is_none());
        assert!(touch(&mut sleep, Phase::Up).is_none());
        assert!(matches!(touch(&mut sleep, Phase::Down), Some(Input::Touch(..))));
        // Held, it brings up the power slider.
        sleep.pass(lock(true), now);
        sleep.pass(lock(false), now + Duration::from_secs(2));
        assert!(matches!(touch(&mut sleep, Phase::Down), Some(Input::Touch(..))));
    }

    #[test]
    fn keys_map_by_their_place_on_a_us_keyboard() {
        for (key, usage) in [("a", 0x04), ("Z", 0x1d), ("1", 0x1e), ("!", 0x1e), ("0", 0x27), (")", 0x27), ("?", 0x38), ("enter", 0x28)] {
            assert_eq!(key_usage(key), Some(usage), "{key}");
        }
        assert_eq!(key_usage("f5"), None);
        assert_eq!(key_usage("й"), None);
    }
}
