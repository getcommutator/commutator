//! Apple's own 3D models of its devices, the ones its web pages show in AR.
//!
//! They may not be passed on, so none comes with the app: each Mac gets the one
//! it needs from apple.com, once. Until then, and for every other device, the
//! [`Body`] is drawn from its measures.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use objc2::rc::Retained;
use objc2_foundation::{NSString, NSURL};
use objc2_scene_kit::{SCNBoundingVolume as _, SCNNode, SCNScene, SCNVector3};
use sha2::{Digest as _, Sha256};

use super::{
    body::{Body, Vec3, cross, dot},
    scene::placed,
};

/// Where one device is to be found.
pub struct Source {
    /// The device type's name; "(12GB)" and the like may follow.
    device: &'static str,
    path: &'static str,
    sha256: &'static str,
    /// The device among what else the file has, and its screen.
    body: &'static str,
    screen: &'static str,
    /// Where the screen faces, and where its top is.
    front: Vec3,
    up: Vec3,
}

const TOP: Vec3 = [0.0, 1.0, 0.0];
/// The iPads lean on their keyboards, on their left sides.
const LEANING: Vec3 = [0.0, 0.5, 0.866_025_4];
const SIDEWAYS: Vec3 = [-1.0, 0.0, 0.0];

const SOURCES: [Source; 7] = [
    Source {
        device: "iPhone 18 Pro",
        path: "iphone-18-pro/2026/591df885-5ee2-4173-86e6-401021249f7c/ar/iphone-18-pro-e-sim.usdz",
        sha256: "0f2dac354fbc6505e7917983de460f2cc68e253f96aabf52e9f0468a4803f317",
        body: "UBGArkKGrAMRRnj",
        screen: "EHjrGDHNHzgNjtE",
        front: [0.0, 0.0, -1.0],
        up: TOP,
    },
    Source {
        device: "iPhone 18 Pro Max",
        path: "iphone-18-pro/2026/591df885-5ee2-4173-86e6-401021249f7c/ar/iphone-18-pro-e-sim.usdz",
        sha256: "0f2dac354fbc6505e7917983de460f2cc68e253f96aabf52e9f0468a4803f317",
        body: "wUOhcMgiBmCgGaw",
        screen: "EHjrGDHNHzgNjtE",
        front: [0.0, 0.0, 1.0],
        up: TOP,
    },
    Source {
        device: "iPhone 17",
        path: "iphone-17/2025/b2c72de3-1cbc-4e24-b4d3-23c7abcec4ec/ar/iphone-17-e-sim.usdz",
        sha256: "2eb04d020c595e12884e95e13b197dab706c13797450b45ca2fa8eefbfa9404b",
        body: "IRYmNHiexCUIORq",
        screen: "eXcdWRctfHqyWLU",
        front: [0.0, 0.0, 1.0],
        up: TOP,
    },
    Source {
        device: "iPhone 17e",
        path: "iphone/shared/ar/2026/44fa1631-e6c3-4596-b59b-0d58f7e8735c/iphone-17e/iphone-17e-e-sim-soft-pink.usdz",
        sha256: "e4efca18f6fb2b3c1547d75afec4ab4170838bfe7ccc616c4cd6cdc69a48dc01",
        body: "dhoaqKufevHwqYg",
        screen: "saxrJLGXKkVuvan",
        front: [0.0, 0.0, 1.0],
        up: TOP,
    },
    Source {
        device: "iPhone Air",
        path: "iphone-air/2025/731189b1-a606-493f-afa4-7c766a8fd08d/ar/iphone-air-e-sim.usdz",
        sha256: "9b7587b91e945c5699a8fbb1c79a3cd07d4d9553d11f2e0b794fddc0fe32d5b6",
        body: "CfdQrXYnljwmMLk",
        screen: "tppzCQmnlKcHIpP",
        front: [-1.0, 0.0, 0.0],
        up: TOP,
    },
    Source {
        device: "iPad Pro 13-inch (M5)",
        path: "ipad-pro/2025/adee90db-c01e-430d-b726-fe64c0063f08/ar/ipad-pro-space-black.usdz",
        sha256: "48098daf7c49117c81a4e4e1808899b93fad081faeba6c8b65124946b83b5ac6",
        body: "zRrSLDpdYmKeRJQ",
        screen: "lsDiIbtoSGSmWWZ",
        front: LEANING,
        up: SIDEWAYS,
    },
    Source {
        device: "iPad Air 13-inch (M4)",
        path: "ipad-air/2025/e184d49a-4015-42ae-8a8b-db06bfeabd75/ar/ipad-air-blue-with-accessories.usdz",
        sha256: "7a3a16328d2c47fdc72f915b91723c6df99ed8fc507226c0e9ca2f32c30dc43d",
        body: "NXiAQvEardrgimr",
        screen: "duUosXawNfgWFdH",
        front: LEANING,
        up: SIDEWAYS,
    },
];

/// The model of a device type, if there is one.
// ponytail: no iPhone Duo: its two screens and hinge are more than one model.
pub fn of(kind: &str) -> Option<&'static Source> {
    SOURCES.iter().find(|source| {
        kind.strip_prefix(source.device).is_some_and(|rest| rest.is_empty() || rest.starts_with(" (") && rest.ends_with("GB)"))
    })
}

impl Source {
    fn file(&self) -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(Path::new(&home).join("Library/Caches/Commutator/device-models").join(self.sha256).with_extension("usdz"))
    }

    /// Whether this Mac has it already.
    pub fn here(&self) -> bool {
        self.file().is_some_and(|file| file.is_file())
    }

    /// Gets it from Apple. It blocks for as long as that takes.
    pub fn fetch(&self) -> Result<(), String> {
        let file = self.file().ok_or("There is no home folder.")?;
        let folder = file.parent().ok_or("There is no cache folder.")?;
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        let part = tempfile::NamedTempFile::new_in(folder).map_err(|e| e.to_string())?;
        let done = Command::new("/usr/bin/curl")
            .args(["-fsS", "--proto", "=https", "--max-time", "180", "--max-filesize", "33554432", "-o"])
            .arg(part.path())
            .arg(format!("https://www.apple.com/105/media/us/{}", self.path))
            .output()
            .map_err(|e| e.to_string())?;
        if !done.status.success() {
            return Err(String::from_utf8_lossy(&done.stderr).trim().into());
        }
        let found = std::fs::read(part.path()).map_err(|e| e.to_string())?;
        if format!("{:x}", Sha256::digest(&found)) != self.sha256 {
            return Err(format!("apple.com has another file now at {}", self.path));
        }
        part.persist(&file).map(drop).map_err(|e| e.to_string())
    }

    /// The device, its screen dark and right behind where `body` has its own.
    pub unsafe fn load(&self, body: &Body) -> Result<Retained<SCNNode>, String> {
        let file = self.file().ok_or("There is no home folder.")?;
        let find = |node: &SCNNode, name: &str| unsafe {
            node.childNodeWithName_recursively(&NSString::from_str(name), true).ok_or(format!("The model has no {name}."))
        };
        unsafe {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
            let scene = SCNScene::sceneWithURL_options_error(&url, None).map_err(|e| e.localizedDescription().to_string())?;
            let device = find(&scene.rootNode(), self.body)?;
            let screen = find(&device, self.screen)?;
            let (middle, tall) = spot(&screen, self.up)?;
            // Ours takes its place.
            screen.setHidden(true);
            if self.front == LEANING {
                unshade(&device);
            }
            let stands = device.worldTransform();
            device.removeFromParentNode();
            device.setTransform(stands);

            let scale = body.screen.1 / tall;
            let to = body.screen_center();
            let (right, up, front) = (cross(self.up, self.front), self.up, self.front);
            // What it has along its own right, up and front, along ours.
            let axes = [0, 1, 2].map(|i| [right[i], up[i], front[i]].map(|v| v * scale));
            let moved = [right, up, front].map(|axis| dot(axis, middle) * scale);
            let holder = SCNNode::new();
            holder.setTransform(placed(axes, [to[0] - moved[0], to[1] - moved[1], to[2] - moved[2] - BEHIND]));
            holder.addChildNode(&device);
            Ok(holder)
        }
    }
}

/// Takes off the shadows painted on it: a keyboard's, which isn't there.
unsafe fn unshade(node: &SCNNode) {
    unsafe {
        for material in node.geometry().iter().flat_map(|geometry| geometry.materials()) {
            material.ambientOcclusion().setContents(None);
        }
        for child in node.childNodes() {
            unshade(&child);
        }
    }
}

/// How far behind the picture the model's own screen is.
const BEHIND: f32 = 0.3;

/// The middle of a node's box in its scene, and its extent along `up`.
unsafe fn spot(node: &SCNNode, up: Vec3) -> Result<(Vec3, f32), String> {
    let (mut low, mut high) = (SCNVector3 { x: 0.0, y: 0.0, z: 0.0 }, SCNVector3 { x: 0.0, y: 0.0, z: 0.0 });
    // SAFETY: both outlive the call.
    if !unsafe { node.getBoundingBoxMin_max(&mut low, &mut high) } {
        return Err("The model's screen is empty.".into());
    }
    let m = unsafe { node.worldTransform() };
    let at = |x: f64, y: f64, z: f64| -> Vec3 {
        [
            (x * m.m11 + y * m.m21 + z * m.m31 + m.m41) as f32,
            (x * m.m12 + y * m.m22 + z * m.m32 + m.m42) as f32,
            (x * m.m13 + y * m.m23 + z * m.m33 + m.m43) as f32,
        ]
    };
    let (from, to) = (at(low.x, low.y, low.z), at(high.x, high.y, high.z));
    let tall = (dot(to, up) - dot(from, up)).abs();
    if tall < 1e-3 {
        return Err("The model's screen is flat.".into());
    }
    Ok(([0, 1, 2].map(|i| (from[i] + to[i]) / 2.0), tall))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_type_finds_its_own_model() {
        let found = |kind| of(kind).map(|source| source.device);
        assert_eq!(found("iPhone 18 Pro"), Some("iPhone 18 Pro"));
        assert_eq!(found("iPhone 18 Pro Max"), Some("iPhone 18 Pro Max"));
        assert_eq!(found("iPad Pro 13-inch (M5) (16GB)"), Some("iPad Pro 13-inch (M5)"));
        for other in ["iPhone 17 Pro", "iPhone Duo", "iPad Pro 11-inch (M5)", "iPad Air 13-inch (M4) old", ""] {
            assert_eq!(found(other), None, "{other}");
        }
        for source in &SOURCES {
            assert!(dot(source.front, source.up).abs() < 1e-6 && (dot(source.front, source.front) - 1.0).abs() < 1e-5);
            assert!(source.sha256.len() == 64 && source.path.ends_with(".usdz"));
        }
    }
}
