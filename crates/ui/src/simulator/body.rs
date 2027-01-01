//! A device's body: its measures, as Xcode's own frames have them, the shape
//! made of them, and which part of it is under the pointer.
//!
//! In points of the device's screen; the origin is the middle of the body, x
//! goes right, y up and z towards the viewer.

use std::path::Path;

pub type Vec3 = [f32; 3];

pub fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The camera's vertical field of view.
pub const FIELD_OF_VIEW: f32 = 32.0;
/// How far the glass stands out of the frame, and the picture out of the glass.
const GLASS: f32 = 0.8;
const PICTURE: f32 = 0.3;

/// A physical button: what it sends, and the box it takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub label: &'static str,
    /// The HID page and usage.
    pub sends: (u32, u32),
    pub center: Vec3,
    pub half: Vec3,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    /// The device type's name.
    pub kind: String,
    /// The screen's width and height.
    pub screen: (f32, f32),
    /// From the screen's edge to the body's: left, right, top, bottom.
    pub bezel: [f32; 4],
    /// The corner radii of the body and of the screen.
    pub radius: f32,
    pub screen_radius: f32,
    pub depth: f32,
    /// What the camera takes out of the screen: width, height, and how far down.
    pub cutout: Option<(f32, f32, f32)>,
    pub keys: Vec<Key>,
    pub lenses: u8,
    /// The lenses sit on a plateau across the whole back.
    pub plateau: bool,
    pub tablet: bool,
}

/// What `chrome.json` of a DeviceKit frame has of use here.
#[derive(serde::Deserialize)]
struct Chrome {
    images: Images,
    paths: Paths,
    #[serde(default)]
    inputs: Vec<Input>,
}
#[derive(serde::Deserialize)]
struct Images {
    sizing: Sizing,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sizing {
    left_width: f32,
    right_width: f32,
    top_height: f32,
    bottom_height: f32,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Paths {
    simple_outside_border: Border,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Border {
    corner_radius_x: f32,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    name: String,
    usage_page: u32,
    usage: u32,
    anchor: String,
    #[serde(default)]
    align: String,
    offsets: Offsets,
}
#[derive(serde::Deserialize)]
struct Offsets {
    normal: Offset,
}
#[derive(serde::Deserialize)]
struct Offset {
    x: f32,
    y: f32,
}

/// The island, or the notch of the iPhones before it and of the cheaper ones:
/// Xcode's own pictures of them are out of date, and a device's picture has a
/// gap there.
fn cutout(name: &str, width: f32) -> (f32, f32, f32) {
    let island = match () {
        _ if ["16e", "17e", "iPhone X", "iPhone 11", "iPhone 12", "iPhone 13"].iter().any(|one| name.contains(one)) => false,
        _ => !name.contains("iPhone 14") || name.contains("Pro"),
    };
    match width as u32 {
        _ if !island && ["iPhone X", "iPhone 11", "iPhone 12"].iter().any(|one| name.contains(one)) => (218.0, 31.0, 0.0),
        _ if !island => (166.0, 33.0, 0.0),
        393 | 430 => (125.0, 37.0, 11.0),
        420 => (125.0, 37.0, 20.0),
        _ => (125.0, 37.0, 14.0),
    }
}

impl Body {
    /// The body of the model `name` with a screen of `screen` points; `chrome`
    /// is its frame's name in DeviceKit, `square` says its screen's corners are.
    pub fn of(name: &str, screen: (f32, f32), chrome: Option<&str>, square: bool) -> Body {
        let frame = chrome.and_then(|id| {
            let id = id.rsplit('.').next().filter(|id| id.chars().all(|c| c.is_ascii_alphanumeric()))?;
            let path = format!("/Library/Developer/DeviceKit/Chrome/{id}.devicechrome/Contents/Resources/chrome.json");
            serde_json::from_slice(&std::fs::read(Path::new(&path)).ok()?).ok()
        });
        Self::framed(name, screen, frame, square)
    }

    fn framed(name: &str, screen: (f32, f32), chrome: Option<Chrome>, square: bool) -> Body {
        let tablet = name.contains("iPad");
        let (bezel, radius) = match &chrome {
            Some(chrome) => {
                let s = &chrome.images.sizing;
                (
                    [s.left_width, s.right_width, s.top_height, s.bottom_height],
                    chrome.paths.simple_outside_border.corner_radius_x,
                )
            }
            None if tablet => ([46.0; 4], 60.0),
            None => ([20.0; 4], 72.0),
        };
        let mut body = Body {
            kind: name.into(),
            screen,
            bezel,
            radius,
            screen_radius: if square { 0.0 } else { (radius - bezel[0]).max(0.0) },
            depth: match () {
                _ if tablet => 28.0,
                _ if name.contains("Air") => 35.0,
                _ => 50.0,
            },
            cutout: (!tablet && !square).then(|| cutout(name, screen.0)),
            keys: Vec::new(),
            lenses: match () {
                _ if tablet => 1,
                _ if name.contains("Pro") => 3,
                _ if ["Air", "SE", "16e", "17e"].iter().any(|one| name.contains(one)) => 1,
                _ => 2,
            },
            plateau: ["17 Pro", "18 Pro", "iPhone Air"].iter().any(|one| name.contains(one)),
            tablet,
        };
        body.keys = chrome.iter().flat_map(|c| &c.inputs).filter_map(|input| body.key(input)).collect();
        body
    }

    fn key(&self, input: &Input) -> Option<Key> {
        // Their lengths are the frame's button images', alike in every frame.
        let (label, length) = match (input.name.as_str(), self.tablet) {
            ("power", false) => ("Side button", 101.0),
            ("power", true) => ("Top button", 63.0),
            ("volume-up", tablet) => ("Volume up", if tablet { 52.0 } else { 64.0 }),
            ("volume-down", tablet) => ("Volume down", if tablet { 52.0 } else { 64.0 }),
            ("action", _) => ("Action button", 34.0),
            ("mute", _) => ("Ring/Silent switch", 34.0),
            ("home", _) => ("Home button", 67.0),
            _ => return None,
        };
        let (w, h) = self.size();
        let Offset { x, y } = input.offsets.normal;
        let (half, across) = (length / 2.0, self.depth * 0.14);
        const OUT: f32 = 3.6;
        let (center, half) = match input.anchor.as_str() {
            "left" => ([-w / 2.0, h / 2.0 - y - half, 0.0], [OUT, half, across]),
            "right" => ([w / 2.0, h / 2.0 - y - half, 0.0], [OUT, half, across]),
            "top" => {
                let x = if input.align == "trailing" { w / 2.0 + x - half } else { x + half - w / 2.0 };
                ([x, h / 2.0, 0.0], [half, OUT, across])
            }
            // The home button, in the middle of the chin.
            "bottom" => ([0.0, (self.bezel[3] - h) / 2.0, self.depth / 2.0 + GLASS], [half, half, 1.0]),
            _ => return None,
        };
        Some(Key { label, sends: (input.usage_page, input.usage), center, half })
    }

    pub fn size(&self) -> (f32, f32) {
        let [left, right, top, bottom] = self.bezel;
        (self.screen.0 + left + right, self.screen.1 + top + bottom)
    }

    /// The middle of the screen.
    pub fn screen_center(&self) -> Vec3 {
        let [left, right, top, bottom] = self.bezel;
        [(left - right) / 2.0, (bottom - top) / 2.0, self.depth / 2.0 + GLASS + PICTURE]
    }

    /// The parts of the body that are neither buttons nor lenses.
    pub fn meshes(&self) -> Meshes {
        let (w, h) = self.size();
        let outline = outline(w, h, self.radius);
        let half = self.depth / 2.0;
        let rim = if self.tablet { 2.5 } else { 3.5 };
        // The frame's sides are round, more so the thicker it is.
        let edge = (self.depth * 0.2).min(8.0);
        let round = |radius: f32, inset: f32, z: f32, from: f32| {
            (0..=6).map(move |step| {
                let (sin, cos) = (from + step as f32 * 15.0).to_radians().sin_cos();
                Ring { inset: inset + radius * (1.0 - sin), z: z + radius * cos, out: sin, up: cos }
            })
        };
        let frame: Vec<Ring> = round(edge, 0.0, half - edge, 0.0)
            .chain(round(edge, 0.0, edge - half, 90.0))
            .collect();
        let pane = |z: f32, front: f32| {
            let lip = 0.7;
            let mut rings = vec![Ring { inset: rim, z, out: 1.0, up: 0.0 }];
            rings.extend([0.0, 45.0, 90.0].map(|turn: f32| {
                let (sin, cos) = turn.to_radians().sin_cos();
                Ring { inset: rim + lip * (1.0 - cos), z: z + front * (GLASS - lip + lip * sin), out: cos, up: front * sin }
            }));
            if front > 0.0 {
                rings.reverse();
            }
            rings
        };
        let [x, y, z] = self.screen_center();
        let (sw, sh) = self.screen;
        let mut picture = Mesh::default();
        picture.cap(
            &self::outline(sw, sh, self.screen_radius)
                .iter()
                .map(|p| ([p.at.0 + x, p.at.1 + y, z], (p.at.0 / sw + 0.5, 0.5 - p.at.1 / sh)))
                .collect::<Vec<_>>(),
            1.0,
        );
        let mut sensors = Mesh::default();
        if let Some((cw, ch, down)) = self.cutout {
            // A notch hangs from the bezel, its upper corners out of sight.
            let up = if down > 0.0 { 0.0 } else { self.bezel[2] - 6.0 };
            let middle = y + sh / 2.0 - down + up - (ch + up) / 2.0;
            let shape = if down > 0.0 { capsule(cw, ch) } else { self::outline(cw, ch + up, 21.0) };
            let rim: Vec<_> = shape
                .iter()
                .map(|p| ([p.at.0 + x, p.at.1 + middle, z + PICTURE], (0.0, 0.0)))
                .collect();
            sensors.cap(&rim, 1.0);
        }
        Meshes {
            sensors,
            frame: Mesh::loft(&outline, &frame),
            front: Mesh::loft(&outline, &pane(half - 0.5, 1.0)),
            back: Mesh::loft(&outline, &pane(0.5 - half, -1.0)),
            picture,
            bump: self.bump(),
        }
    }

    /// What the lenses stand on.
    fn bump(&self) -> Mesh {
        let (w, h) = self.size();
        let (bw, bh, r) = match (self.plateau, self.lenses) {
            (true, _) => (w - 26.0, 150.0, 56.0),
            (_, 3) => (178.0, 182.0, 48.0),
            (_, 2) => (76.0, 170.0, 38.0),
            _ => (70.0, 70.0, 35.0),
        };
        let inset = if self.plateau { 13.0 } else { 20.0 };
        let center = (w / 2.0 - inset - bw / 2.0, h / 2.0 - inset - bh / 2.0);
        let (base, tall) = (0.0 - self.depth / 2.0, self.bump_height());
        let lip = (tall * 0.6).min(6.0);
        let mut rings = vec![Ring { inset: 0.0, z: base, out: 1.0, up: 0.0 }];
        rings.extend((0..=5).map(|step| {
            let (sin, cos) = (step as f32 * 18.0_f32).to_radians().sin_cos();
            Ring { inset: lip * (1.0 - cos), z: base - tall + lip - lip * sin, out: cos, up: -sin }
        }));
        let mut mesh = Mesh::loft(&outline(bw, bh, r), &rings);
        for at in &mut mesh.points {
            at[0] += center.0;
            at[1] += center.1;
        }
        mesh
    }

    fn bump_height(&self) -> f32 {
        match () {
            _ if self.plateau => 13.0,
            _ if self.tablet => 4.0,
            _ => 9.0,
        }
    }

    /// The lenses' middles on the back, and their radius.
    pub fn lenses(&self) -> (Vec<Vec3>, f32) {
        let (w, h) = self.size();
        let z = -self.depth / 2.0 - self.bump_height();
        // Seen from the back they are on the left, so at +x.
        let at = |x: f32, y: f32| [w / 2.0 - x, h / 2.0 - y, z];
        let spots = match (self.plateau, self.lenses) {
            (true, 3) => vec![at(62.0, 54.0), at(62.0, 122.0), at(126.0, 88.0)],
            (true, _) => vec![at(70.0, 88.0)],
            (_, 3) => vec![at(66.0, 68.0), at(66.0, 154.0), at(144.0, 111.0)],
            (_, 2) => vec![at(58.0, 62.0), at(58.0, 148.0)],
            _ => vec![at(55.0, 55.0)],
        };
        (spots, if self.plateau && self.lenses == 3 { 29.0 } else { self.depth.min(31.0) })
    }

    /// The distance of the camera that has the whole body in `view`, and no
    /// larger than life.
    fn distance(&self, roll: f32, view: (f32, f32)) -> f32 {
        let (w, h) = self.size();
        let (sin, cos) = (roll.sin().abs(), roll.cos().abs());
        let (wide, tall) = (w * cos + h * sin, w * sin + h * cos);
        const MARGIN: f32 = 1.12;
        let shown = (tall * MARGIN).max(wide * MARGIN * view.1 / view.0).max(view.1);
        shown / 2.0 / half_view() + self.depth / 2.0
    }

    /// The part of the body at `at`, a point of a view of size `view`.
    pub fn hit(&self, pose: Pose, view: (f32, f32), at: (f32, f32)) -> Option<Hit> {
        let (from, to) = self.ray(pose, view, at);
        let (w, h) = self.size();
        let half = self.depth / 2.0;
        let mut hits: Vec<(f32, Hit)> = Vec::new();
        for (ix, key) in self.keys.iter().enumerate() {
            // A button is thin: the pointer may miss it by a little.
            let reach = key.half.map(|half| half + 5.0);
            // Nearer than the body it is sunk in.
            hits.extend(enters(from, to, key.center, reach).map(|t| (t - 8.0, Hit::Key(ix))));
        }
        hits.extend(enters(from, to, [0.0; 3], [w / 2.0, h / 2.0, half]).map(|t| (t, Hit::Body)));
        if let Some((t, (x, y))) = self.picture(from, to)
            && to[2] < 0.0
            && (0.0..=1.0).contains(&x)
            && (0.0..=1.0).contains(&y)
        {
            hits.push((t, Hit::Screen((x.into(), y.into()))));
        }
        hits.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, hit)| hit)
    }

    /// Where on the screen's plane `at` is, as fractions of the framebuffer, be
    /// it past the screen's edge; `None` where the plane can't be seen.
    pub fn on_screen(&self, pose: Pose, view: (f32, f32), at: (f32, f32)) -> Option<(f64, f64)> {
        let (from, to) = self.ray(pose, view, at);
        let (_, (x, y)) = self.picture(from, to).filter(|_| to[2] < 0.0)?;
        Some((x.into(), y.into()))
    }

    fn picture(&self, from: Vec3, to: Vec3) -> Option<(f32, (f32, f32))> {
        let center = self.screen_center();
        let t = (center[2] - from[2]) / to[2];
        let x = (from[0] + to[0] * t - center[0]) / self.screen.0 + 0.5;
        let y = 0.5 - (from[1] + to[1] * t - center[1]) / self.screen.1;
        (t.is_finite() && t > 0.0).then_some((t, (x, y)))
    }

    /// The line of sight through `at`, as the body sees it: its start and direction.
    fn ray(&self, pose: Pose, view: (f32, f32), at: (f32, f32)) -> (Vec3, Vec3) {
        let scale = 2.0 * half_view() / view.1;
        let to = [(at.0 - view.0 / 2.0) * scale, (view.1 / 2.0 - at.1) * scale, -1.0];
        let length = to.iter().map(|v| v * v).sum::<f32>().sqrt();
        let axes = pose.axes();
        let turned = |v: Vec3| axes.map(|axis| dot(axis, v));
        (turned([0.0, 0.0, self.distance(pose.roll, view)]), turned(to.map(|v| v / length)))
    }

    /// How large the upright screen looks from the front.
    pub fn shown(&self, pose: Pose, view: (f32, f32)) -> (f32, f32) {
        let away = self.distance(pose.roll, view) - self.depth / 2.0;
        let scale = view.1 / (2.0 * half_view() * away);
        let (w, h) = (self.screen.0 * scale, self.screen.1 * scale);
        if pose.roll.sin().abs() > 0.5 { (h, w) } else { (w, h) }
    }

    /// Where the camera stands for `pose`.
    pub fn camera(&self, pose: Pose, view: (f32, f32)) -> f32 {
        self.distance(pose.roll, view)
    }
}

fn half_view() -> f32 {
    (FIELD_OF_VIEW / 2.0).to_radians().tan()
}

/// Where the line enters the box around `center`.
fn enters(from: Vec3, to: Vec3, center: Vec3, half: Vec3) -> Option<f32> {
    let (mut near, mut far) = (0.0_f32, f32::MAX);
    for i in 0..3 {
        let (a, b) = (
            (center[i] - half[i] - from[i]) / to[i],
            (center[i] + half[i] - from[i]) / to[i],
        );
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near <= far).then_some(near)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    /// At these fractions of the framebuffer, from its top left.
    Screen((f64, f64)),
    Key(usize),
    Body,
}

/// How the device is turned, in radians: rolled in its own plane, then turned
/// around the vertical, then tipped.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pose {
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
}

impl Pose {
    /// Where the body's x, y and z point.
    pub fn axes(self) -> [Vec3; 3] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let (sr, cr) = self.roll.sin_cos();
        [[cr, sr, 0.0], [-sr, cr, 0.0], [0.0, 0.0, 1.0]].map(|[x, y, z]| {
            let (x, z) = (x * cy + z * sy, z * cy - x * sy);
            [x, y * cp - z * sp, y * sp + z * cp]
        })
    }
}

pub struct Meshes {
    pub frame: Mesh,
    pub front: Mesh,
    pub back: Mesh,
    pub picture: Mesh,
    pub sensors: Mesh,
    pub bump: Mesh,
}

/// Triangles, seen from both sides.
#[derive(Default)]
pub struct Mesh {
    pub points: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// From the top left; only the picture's mean something.
    pub texture: Vec<(f32, f32)>,
    pub triangles: Vec<[u32; 3]>,
}

/// An outline point, and which way is out there.
struct Edge {
    at: (f32, f32),
    out: (f32, f32),
}

/// A step of a loft: the outline drawn in by `inset` at height `z`, its surface
/// facing `out` along the outline's normal and `up` along z.
struct Ring {
    inset: f32,
    z: f32,
    out: f32,
    up: f32,
}

impl Mesh {
    /// The side through `rings`, closed by flat ends where a ring faces along z.
    fn loft(outline: &[Edge], rings: &[Ring]) -> Mesh {
        let mut mesh = Mesh::default();
        let count = outline.len() as u32;
        let place = |ring: &Ring, p: &Edge| {
            [p.at.0 - p.out.0 * ring.inset, p.at.1 - p.out.1 * ring.inset, ring.z]
        };
        for (level, ring) in rings.iter().enumerate() {
            for (ix, p) in outline.iter().enumerate() {
                mesh.points.push(place(ring, p));
                mesh.normals.push([p.out.0 * ring.out, p.out.1 * ring.out, ring.up]);
                mesh.texture.push((0.0, 0.0));
                if level > 0 {
                    let (a, b) = (ix as u32, (ix as u32 + 1) % count);
                    let (above, below) = ((level as u32 - 1) * count, level as u32 * count);
                    mesh.triangles.push([above + a, below + a, below + b]);
                    mesh.triangles.push([above + a, below + b, above + b]);
                }
            }
        }
        for ring in rings.iter().filter(|ring| ring.up.abs() > 0.99) {
            let rim: Vec<_> = outline.iter().map(|p| (place(ring, p), (0.0, 0.0))).collect();
            mesh.cap(&rim, ring.up.signum());
        }
        mesh
    }

    /// A flat convex face, looking along z.
    fn cap(&mut self, rim: &[(Vec3, (f32, f32))], up: f32) {
        let first = self.points.len() as u32;
        for (at, texture) in rim {
            self.points.push(*at);
            self.normals.push([0.0, 0.0, up]);
            self.texture.push(*texture);
        }
        for i in 1..rim.len() as u32 - 1 {
            self.triangles.push(if up > 0.0 { [first, first + i, first + i + 1] } else { [first, first + i + 1, first + i] });
        }
    }
}

/// A rectangle with Apple's continuous corners, counterclockwise.
fn outline(w: f32, h: f32, radius: f32) -> Vec<Edge> {
    // Three curves from the right side to the top, in radii from the corner.
    const CURVES: [[(f32, f32); 4]; 3] = [
        [(0.0, 1.528665), (0.0, 1.088493), (0.0, 0.868407), (0.074911, 0.631494)],
        [(0.074911, 0.631494), (0.16906, 0.372824), (0.372824, 0.16906), (0.631494, 0.074911)],
        [(0.631494, 0.074911), (0.868407, 0.0), (1.088493, 0.0), (1.528665, 0.0)],
    ];
    const STEPS: usize = 10;
    let radius = radius.clamp(0.01, w.min(h) / 2.0 / 1.528665);
    let corner: Vec<Edge> = (0..=3 * STEPS)
        .map(|step| {
            let curve = (step / STEPS).min(2);
            let t = (step - curve * STEPS) as f32 / STEPS as f32;
            let [a, b, c, d] = CURVES[curve];
            let u = 1.0 - t;
            let at = |a: f32, b: f32, c: f32, d: f32| {
                u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
            };
            let along = |a: f32, b: f32, c: f32, d: f32| {
                u * u * (b - a) + 2.0 * u * t * (c - b) + t * t * (d - c)
            };
            // From the corner inwards is from the body's outside in.
            let (dx, dy) = (along(a.0, b.0, c.0, d.0), along(a.1, b.1, c.1, d.1));
            let length = dx.hypot(dy);
            Edge {
                at: (w / 2.0 - radius * at(a.0, b.0, c.0, d.0), h / 2.0 - radius * at(a.1, b.1, c.1, d.1)),
                out: (-dy / length, dx / length),
            }
        })
        .collect();
    [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)]
        .into_iter()
        .flat_map(|(x, y)| {
            let mut edges: Vec<Edge> = corner
                .iter()
                .map(|p| Edge { at: (p.at.0 * x, p.at.1 * y), out: (p.out.0 * x, p.out.1 * y) })
                .collect();
            if x * y < 0.0 {
                edges.reverse();
            }
            edges
        })
        .collect()
}

/// A bar with round ends, counterclockwise.
fn capsule(w: f32, h: f32) -> Vec<Edge> {
    const STEPS: usize = 24;
    (0..=2 * STEPS + 1)
        .map(|step| {
            let left = step > STEPS;
            let (sin, cos) = (std::f32::consts::PI * ((step - usize::from(left)) as f32 / STEPS as f32 - 0.5)).sin_cos();
            let middle = (w - h) / 2.0 * if left { -1.0 } else { 1.0 };
            Edge { at: (middle + h / 2.0 * cos, h / 2.0 * sin), out: (cos, sin) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHROME: &str = r#"{
        "images": {"sizing": {"leftWidth": 18, "rightWidth": 18, "topHeight": 18, "bottomHeight": 18}},
        "paths": {"simpleOutsideBorder": {"cornerRadiusX": 80}},
        "inputs": [
            {"name": "power", "usagePage": 12, "usage": 48, "anchor": "right", "align": "leading",
             "offsets": {"normal": {"x": -8, "y": 262}}},
            {"name": "crown", "usagePage": 1, "usage": 2, "anchor": "right",
             "offsets": {"normal": {"x": 0, "y": 0}}}]}"#;

    fn phone() -> Body {
        Body::framed("iPhone 18 Pro", (402.0, 874.0), serde_json::from_str(CHROME).ok(), false)
    }

    #[test]
    fn a_frame_gives_the_body_its_measures() {
        let body = phone();
        assert_eq!((body.size(), body.screen_radius, body.lenses), ((438.0, 910.0), 62.0, 3));
        assert_eq!(body.keys.len(), 1, "a button it doesn't know is left out");
        assert_eq!((body.keys[0].sends, body.keys[0].center[1]), ((12, 48), 455.0 - 262.0 - 50.5));
        // Without a frame there is still a body.
        assert!(Body::framed("iPad", (820.0, 1180.0), None, false).keys.is_empty());
    }

    #[test]
    fn every_outline_point_faces_out() {
        let edges = outline(438.0, 910.0, 80.0);
        assert!(edges.iter().all(|p| (p.out.0.hypot(p.out.1) - 1.0).abs() < 1e-3));
        assert!(edges.iter().all(|p| p.at.0 * p.out.0 + p.at.1 * p.out.1 > 0.0));
        let right = edges.iter().map(|p| p.at.0).fold(0.0, f32::max);
        assert!((right - 219.0).abs() < 1e-3);
    }

    #[test]
    fn the_pointer_finds_what_it_is_over() {
        let (body, view) = (phone(), (600.0, 1100.0));
        let front = Pose::default();
        let Some(Hit::Screen((x, y))) = body.hit(front, view, (300.0, 550.0)) else { panic!() };
        assert!((x - 0.5).abs() < 1e-4 && (y - 0.5).abs() < 1e-4);
        // Life size, the view has more room than the body: 1 pt is 1 pt.
        let Some(Hit::Screen((x, _))) = body.hit(front, view, (400.0, 550.0)) else { panic!() };
        assert!((x - (0.5 + 100.0 / 402.0)).abs() < 2e-3, "{x}");
        assert_eq!(body.hit(front, view, (300.0 + 219.0 - 9.0, 850.0)), Some(Hit::Body));
        assert_eq!(body.hit(front, view, (300.0 + 221.0, 550.0 - 142.0)), Some(Hit::Key(0)));
        assert_eq!(body.hit(front, view, (20.0, 20.0)), None);
        // From behind there is no screen to touch, and the button is on the left.
        let back = Pose { yaw: std::f32::consts::PI, ..front };
        assert_eq!(body.hit(back, view, (300.0, 550.0)), Some(Hit::Body));
        assert_eq!(body.on_screen(back, view, (300.0, 550.0)), None);
        assert_eq!(body.hit(back, view, (300.0 - 221.0, 550.0 - 142.0)), Some(Hit::Key(0)));
        // A quarter to the left: the framebuffer's top is on the left side.
        let left = Pose { roll: std::f32::consts::FRAC_PI_2, ..front };
        let Some(Hit::Screen((x, y))) = body.hit(left, view, (100.0, 550.0)) else { panic!() };
        assert!((x - 0.5).abs() < 1e-3 && y < 0.3, "{x} {y}");
    }
}
