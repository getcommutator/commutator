//! The device as a thing in space: SceneKit draws its [`Body`] with the live
//! screen on it into a buffer, which GPUI paints like any other picture.

use core_video::pixel_buffer::CVPixelBuffer;
use objc2::{
    AnyThread as _,
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_app_kit::{NSColor, NSImage};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSData, NSNumber};
use objc2_metal::{
    MTLBlitCommandEncoder as _, MTLClearColor, MTLCommandBuffer as _, MTLCommandEncoder as _,
    MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice, MTLLoadAction, MTLPixelFormat,
    MTLRenderPassDescriptor, MTLStorageMode, MTLStoreAction, MTLTexture, MTLTextureDescriptor,
    MTLTextureType, MTLTextureUsage,
};
use objc2_scene_kit::{
    SCNBlendMode, SCNBox, SCNCamera, SCNCylinder, SCNFilterMode, SCNGeometry, SCNGeometryElement,
    SCNGeometryPrimitiveType, SCNGeometrySource, SCNLightingModelConstant,
    SCNLightingModelPhysicallyBased, SCNMaterial, SCNMatrix4, SCNNode, SCNPlane, SCNRenderer,
    SCNScene, SCNSceneRenderer as _, SCNTransaction, SCNVector3,
};

use super::{
    body::{Body, FIELD_OF_VIEW, Mesh, Pose, Vec3},
    device,
    model::Source,
};

type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

/// A color's red, green and blue, as sRGB has them.
pub type Color = [f32; 3];

/// Smooth edges: every pixel is sampled this many times.
const SAMPLES: usize = 4;
const FORMAT: MTLPixelFormat = MTLPixelFormat::BGRA8Unorm_sRGB;
const DEPTH: MTLPixelFormat = MTLPixelFormat::Depth32Float;

/// What one size of picture is drawn into.
struct Target {
    size: (usize, usize),
    color: Texture,
    depth: Texture,
    /// By turns: GPUI may still be showing the last one.
    pictures: [(CVPixelBuffer, Texture); 2],
    next: usize,
}

pub struct Scene {
    body: Body,
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    renderer: Retained<SCNRenderer>,
    camera: Retained<SCNNode>,
    node: Retained<SCNNode>,
    shadow: Retained<SCNNode>,
    picture: Retained<SCNMaterial>,
    /// The buttons, in the body's order; none on one of Apple's models.
    keys: Vec<Retained<SCNNode>>,
    screen: Option<Texture>,
    target: Option<Target>,
}

// SAFETY: made on one thread and then used on another, never on two at once;
// SceneKit and Metal ask for no more.
unsafe impl Send for Scene {}

impl Scene {
    /// The device as Apple's `model` of it, or else as its measures have it.
    pub fn new(body: Body, model: Option<&Source>) -> Result<Scene, String> {
        let device = MTLCreateSystemDefaultDevice().ok_or("This Mac has no Metal device.")?;
        let queue = device.newCommandQueue().ok_or("Metal gave no command queue.")?;
        // SAFETY: SceneKit's own calls, on objects made here, on one thread.
        unsafe {
            let scene = SCNScene::new();
            let environment = scene.lightingEnvironment();
            environment.setContents(image(studio()).as_deref().map(|image| image.as_ref()));
            environment.setIntensity(1.5);
            let root = scene.rootNode();

            let camera = SCNNode::new();
            let lens = SCNCamera::new();
            lens.setFieldOfView(FIELD_OF_VIEW.into());
            camera.setCamera(Some(&lens));
            root.addChildNode(&camera);

            let (w, h) = body.size();
            let shade = constant();
            shade.diffuse().setContents(image(shadow(w / h)).as_deref().map(|image| image.as_ref()));
            shade.setWritesToDepthBuffer(false);
            let plane = SCNPlane::planeWithWidth_height((w * SHADOW).into(), (h + w * (SHADOW - 1.0)).into());
            plane.setFirstMaterial(Some(&shade));
            let shadow = SCNNode::nodeWithGeometry(Some(&plane));
            shadow.setRenderingOrder(-1);
            root.addChildNode(&shadow);

            let node = SCNNode::new();
            root.addChildNode(&node);
            let meshes = body.meshes();
            let metal = finish([0.80, 0.79, 0.78], 1.0, 0.30);
            let glass = finish([0.012, 0.012, 0.014], 0.0, 0.12);
            // Its reflections, kept faint: the picture is what one looks at.
            glass.multiply().setContents(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.55, 0.55, 0.56, 1.0)));
            let matte = finish([0.60, 0.60, 0.62], 0.75, 0.36);
            let black = constant();
            black.diffuse().setContents(Some(&NSColor::blackColor()));
            let picture = constant();
            let diffuse = picture.diffuse();
            diffuse.setMinificationFilter(SCNFilterMode::Linear);
            diffuse.setMipFilter(SCNFilterMode::Linear);
            diffuse.setMaxAnisotropy(16.0);
            picture.setBlendMode(SCNBlendMode::Replace);
            diffuse.setContents(Some(&NSColor::blackColor()));
            let model = model.map(|source| source.load(&body)).transpose()?;
            for (mesh, material, own) in [
                (&meshes.frame, &metal, true),
                (&meshes.front, &glass, true),
                (&meshes.back, &matte, true),
                (&meshes.bump, &matte, true),
                (&meshes.picture, &picture, false),
                (&meshes.sensors, &black, false),
            ] {
                if mesh.triangles.is_empty() || own && model.is_some() {
                    continue;
                }
                node.addChildNode(&SCNNode::nodeWithGeometry(Some(&geometry(mesh, material))));
            }

            let (mut lenses, radius) = body.lenses();
            if let Some(model) = &model {
                node.addChildNode(model);
                lenses.clear();
            }
            let lens = finish([0.05, 0.06, 0.13], 0.6, 0.12);
            for at in lenses {
                for (radius, height, material) in [
                    (radius, 7.0, &metal),
                    (radius * 0.86, 8.0, &glass),
                    (radius * 0.50, 8.6, &metal),
                    (radius * 0.46, 9.0, &lens),
                ] {
                    let barrel = SCNCylinder::cylinderWithRadius_height(radius.into(), height);
                    barrel.setRadialSegmentCount(96);
                    barrel.setFirstMaterial(Some(material));
                    let barrel = SCNNode::nodeWithGeometry(Some(&barrel));
                    // A cylinder stands along y.
                    barrel.setTransform(placed([[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]], at));
                    node.addChildNode(&barrel);
                }
            }

            let keys = body
                .keys
                .iter()
                // ponytail: a model's buttons don't move when pressed.
                .filter(|_| model.is_none())
                .map(|key| {
                    let [x, y, z] = key.half.map(|half| f64::from(half) * 2.0);
                    let round = x.min(y).min(z) / 2.0;
                    let home = key.half[0] == key.half[1];
                    let shape = match home {
                        true => {
                            let disc = SCNCylinder::cylinderWithRadius_height(x / 2.0, z);
                            disc.setRadialSegmentCount(96);
                            Retained::into_super(disc)
                        }
                        false => Retained::into_super(SCNBox::boxWithWidth_height_length_chamferRadius(x, y, z, round)),
                    };
                    shape.setFirstMaterial(Some(if home { &lens } else { &metal }));
                    let button = SCNNode::nodeWithGeometry(Some(&shape));
                    button.setTransform(placed(standing(home), key.center));
                    node.addChildNode(&button);
                    button
                })
                .collect();

            let renderer = SCNRenderer::rendererWithDevice_options(Some(&device), None);
            renderer.setScene(Some(&scene));
            renderer.setPointOfView(Some(&camera));
            let mut scene =
                Scene { body, device, queue, renderer, camera, node, shadow, picture, keys, screen: None, target: None };
            // Drawn once here: the first time SceneKit takes its time.
            let nothing = device::new_picture(64, 64)?;
            scene.draw(&nothing, Pose::default(), (64.0, 64.0), (64, 64), [0.0; 3], None)?;
            Ok(scene)
        }
    }

    /// A picture of `size` pixels, of a view `view` points large, of the device
    /// turned by `pose` with `screen` on it, and `pressed` pushed in.
    pub fn draw(
        &mut self,
        screen: &CVPixelBuffer,
        pose: Pose,
        view: (f32, f32),
        size: (usize, usize),
        background: Color,
        pressed: Option<usize>,
    ) -> Result<CVPixelBuffer, String> {
        autoreleasepool(|_| {
            self.arrange(pose, view, pressed);
            if self.target.as_ref().is_none_or(|target| target.size != size) {
                self.target = Some(self.target(size)?);
            }
            let commands = self.queue.commandBuffer().ok_or("Metal gave no command buffer.")?;
            self.show(screen, &commands)?;
            let Some(target) = &mut self.target else {
                return Err("There is nothing to draw into.".into());
            };
            target.next ^= 1;
            let (picture, into) = &target.pictures[target.next];
            let pass = MTLRenderPassDescriptor::renderPassDescriptor();
            // SAFETY: attachment 0 always exists.
            let color = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
            color.setTexture(Some(&target.color));
            color.setResolveTexture(Some(into));
            color.setLoadAction(MTLLoadAction::Clear);
            color.setStoreAction(MTLStoreAction::MultisampleResolve);
            // Cleared in linear light, like everything drawn into an sRGB texture.
            let [red, green, blue] = background.map(|c| f64::from(linear(c)));
            color.setClearColor(MTLClearColor { red, green, blue, alpha: 1.0 });
            let depth = pass.depthAttachment();
            depth.setTexture(Some(&target.depth));
            depth.setLoadAction(MTLLoadAction::Clear);
            depth.setStoreAction(MTLStoreAction::DontCare);
            let viewport = CGRect::new(CGPoint::ZERO, CGSize::new(size.0 as f64, size.1 as f64));
            // SAFETY: the textures fit the viewport and live until it is done.
            unsafe {
                // Changes show at once, not at the run loop's next turn.
                SCNTransaction::flush();
                self.renderer.renderAtTime_viewport_commandBuffer_passDescriptor(0.0, viewport, &commands, &pass);
            }
            commands.commit();
            // ponytail: a few milliseconds on the main thread; a fence GPUI waits
            // for, should it ever show.
            commands.waitUntilCompleted();
            match commands.error() {
                Some(error) => Err(format!("Couldn't draw the device: {}", error.localizedDescription())),
                None => Ok(picture.clone()),
            }
        })
    }

    fn arrange(&self, pose: Pose, view: (f32, f32), pressed: Option<usize>) {
        let (w, h) = self.body.size();
        // It lies behind and a little below, and narrows as the device turns away.
        let flat = Pose { yaw: 0.0, pitch: 0.0, ..pose };
        let mut floor = flat.axes();
        let (sin, cos) = pose.roll.sin_cos();
        let narrow = pose.yaw.cos().abs().max(0.25);
        let short = pose.pitch.cos().abs().max(0.25);
        // The view's horizontal is the body's x or y, by how it is rolled.
        floor[0] = floor[0].map(|v| v * (cos.abs() * narrow + sin.abs() * short).min(1.0));
        floor[1] = floor[1].map(|v| v * (sin.abs() * narrow + cos.abs() * short).min(1.0));
        // SAFETY: nodes of this scene, drawn only from this thread.
        unsafe {
            let away = f64::from(self.body.camera(pose, view));
            self.camera.setPosition(SCNVector3 { x: 0.0, y: 0.0, z: away });
            if let Some(lens) = self.camera.camera() {
                // No more depth than the body can take, turned any way: its
                // glass and frame are a hair apart.
                let reach = f64::from(w.hypot(h)) * 0.6;
                lens.setZNear((away - reach).max(10.0));
                lens.setZFar(away + reach);
            }
            self.node.setTransform(placed(pose.axes(), [0.0; 3]));
            self.shadow.setTransform(placed(floor, [0.0, -0.02 * h.min(w * 2.0), -self.body.depth]));
            for (ix, (node, key)) in self.keys.iter().zip(&self.body.keys).enumerate() {
                let home = key.half[0] == key.half[1];
                let push = if pressed == Some(ix) { 1.6 } else { 0.0 };
                let mut at = key.center;
                // Towards the middle of the body, across the side it is on.
                let side = if home { 2 } else if key.half[0] < key.half[1] { 0 } else { 1 };
                at[side] -= at[side].signum() * push;
                node.setTransform(placed(standing(home), at));
            }
        }
    }

    /// Copies the screen to where SceneKit has it, with the smaller sizes it
    /// needs to look clean from afar.
    fn show(&mut self, screen: &CVPixelBuffer, commands: &ProtocolObject<dyn objc2_metal::MTLCommandBuffer>) -> Result<(), String> {
        let from = self.over(screen, MTLTextureUsage::ShaderRead)?;
        let size = (from.width(), from.height());
        let to = match self.screen.take().filter(|t| (t.width(), t.height()) == size) {
            Some(texture) => texture,
            None => {
                // SAFETY: a plain description of a texture.
                let plan = unsafe {
                    MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(FORMAT, size.0, size.1, true)
                };
                plan.setStorageMode(MTLStorageMode::Private);
                plan.setUsage(MTLTextureUsage::ShaderRead | MTLTextureUsage::RenderTarget);
                let texture = self.device.newTextureWithDescriptor(&plan).ok_or("No room for the screen's texture.")?;
                // SAFETY: a texture is a material's contents.
                unsafe { self.picture.diffuse().setContents(Some(texture.as_ref())) };
                texture
            }
        };
        let blit = commands.blitCommandEncoder().ok_or("Metal gave no encoder.")?;
        // SAFETY: both textures are of one size and format.
        unsafe { blit.copyFromTexture_sourceSlice_sourceLevel_toTexture_destinationSlice_destinationLevel_sliceCount_levelCount(&from, 0, 0, &to, 0, 0, 1, 1) };
        blit.generateMipmapsForTexture(&to);
        blit.endEncoding();
        self.screen = Some(to);
        Ok(())
    }

    fn target(&self, size: (usize, usize)) -> Result<Target, String> {
        let samples = |format| {
            // SAFETY: a plain description of a texture.
            let plan = unsafe {
                let plan = MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(format, size.0, size.1, false);
                plan.setTextureType(MTLTextureType::Type2DMultisample);
                plan.setSampleCount(SAMPLES);
                plan
            };
            plan.setStorageMode(MTLStorageMode::Private);
            plan.setUsage(MTLTextureUsage::RenderTarget);
            self.device.newTextureWithDescriptor(&plan).ok_or("No room to draw the device.")
        };
        let picture = || {
            let buffer = device::new_picture(size.0, size.1)?;
            let texture = self.over(&buffer, MTLTextureUsage::RenderTarget)?;
            Ok::<_, String>((buffer, texture))
        };
        Ok(Target { size, color: samples(FORMAT)?, depth: samples(DEPTH)?, pictures: [picture()?, picture()?], next: 0 })
    }

    /// A texture over a BGRA buffer's own memory.
    fn over(&self, buffer: &CVPixelBuffer, usage: MTLTextureUsage) -> Result<Texture, String> {
        // SAFETY: a plain description of a texture.
        let plan = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                FORMAT,
                buffer.get_width(),
                buffer.get_height(),
                false,
            )
        };
        plan.setUsage(usage);
        device::texture(&self.device, &plan, buffer).ok_or_else(|| "Metal can't use the simulator's screen.".into())
    }
}

/// How much wider than the device its shadow spreads.
const SHADOW: f32 = 1.5;

/// A box stands as the body does; the home button's cylinder lies flat.
fn standing(home: bool) -> [Vec3; 3] {
    match home {
        true => [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]],
        false => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    }
}

/// The transform that points x, y and z along `axes`, at `at`.
pub fn placed([x, y, z]: [Vec3; 3], at: Vec3) -> SCNMatrix4 {
    let [x, y, z, at] = [x, y, z, at].map(|v| v.map(f64::from));
    SCNMatrix4 {
        m11: x[0], m12: x[1], m13: x[2], m14: 0.0,
        m21: y[0], m22: y[1], m23: y[2], m24: 0.0,
        m31: z[0], m32: z[1], m33: z[2], m34: 0.0,
        m41: at[0], m42: at[1], m43: at[2], m44: 1.0,
    }
}

fn linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

unsafe fn finish(color: Color, metalness: f64, roughness: f64) -> Retained<SCNMaterial> {
    let [r, g, b] = color.map(f64::from);
    unsafe {
        let material = SCNMaterial::new();
        material.setLightingModelName(SCNLightingModelPhysicallyBased);
        material.diffuse().setContents(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0)));
        material.metalness().setContents(Some(&NSNumber::new_f64(metalness)));
        material.roughness().setContents(Some(&NSNumber::new_f64(roughness)));
        material
    }
}

/// Unlit: its own colors, as they are.
unsafe fn constant() -> Retained<SCNMaterial> {
    unsafe {
        let material = SCNMaterial::new();
        material.setLightingModelName(SCNLightingModelConstant);
        material
    }
}

unsafe fn geometry(mesh: &Mesh, material: &SCNMaterial) -> Retained<SCNGeometry> {
    let vectors = |from: &[Vec3]| -> Vec<SCNVector3> {
        from.iter().map(|v| v.map(f64::from)).map(|[x, y, z]| SCNVector3 { x, y, z }).collect()
    };
    let (mut points, mut normals) = (vectors(&mesh.points), vectors(&mesh.normals));
    let mut texture: Vec<CGPoint> = mesh.texture.iter().map(|&(x, y)| CGPoint::new(x.into(), y.into())).collect();
    let indices: Vec<u8> = mesh.triangles.iter().flatten().flat_map(|ix| ix.to_ne_bytes()).collect();
    let count = points.len() as isize;
    let first = |vectors: &mut Vec<SCNVector3>| std::ptr::NonNull::from(vectors.as_mut_slice()).cast();
    unsafe {
        let sources = NSArray::from_retained_slice(&[
            SCNGeometrySource::geometrySourceWithVertices_count(first(&mut points), count),
            SCNGeometrySource::geometrySourceWithNormals_count(first(&mut normals), count),
            SCNGeometrySource::geometrySourceWithTextureCoordinates_count(
                std::ptr::NonNull::from(texture.as_mut_slice()).cast(),
                count,
            ),
        ]);
        let element = SCNGeometryElement::geometryElementWithData_primitiveType_primitiveCount_bytesPerIndex(
            Some(&NSData::with_bytes(&indices)),
            SCNGeometryPrimitiveType::Triangles,
            mesh.triangles.len() as isize,
            4,
        );
        let geometry = SCNGeometry::geometryWithSources_elements(&sources, Some(&NSArray::from_retained_slice(&[element])));
        geometry.setFirstMaterial(Some(material));
        geometry
    }
}

fn image(pixels: image::RgbaImage) -> Option<Retained<NSImage>> {
    let mut png = std::io::Cursor::new(Vec::new());
    pixels.write_to(&mut png, image::ImageFormat::Png).ok()?;
    NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png.get_ref()))
}

/// The room reflected in the device, all around: dim, with a soft light above
/// and one to each side.
fn studio() -> image::RgbaImage {
    let (w, h) = (256u32, 128u32);
    image::RgbaImage::from_fn(w, h, |x, y| {
        // Around from behind the camera's back, and down from the ceiling.
        let (around, down) = (x as f32 / w as f32, y as f32 / h as f32);
        let soft = |at: f32, middle: f32, half: f32, blur: f32| {
            let away = (at - middle).abs().min(1.0 - (at - middle).abs());
            let t = ((half + blur - away) / blur).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let walls = 0.52 + 0.24 * (1.0 - down);
        let ceiling = soft(down, 0.08, 0.10, 0.10) * 0.75;
        let sides = (soft(around, 0.30, 0.035, 0.05) + 0.7 * soft(around, 0.72, 0.03, 0.05)) * soft(down, 0.45, 0.22, 0.12);
        let light = (walls + ceiling + sides * 0.8).min(1.0);
        let level = |tint: f32| (light * tint * 255.0) as u8;
        image::Rgba([level(0.98), level(0.99), level(1.0), 255])
    })
}

/// A soft rounded shadow of a body this much wider than tall.
fn shadow(aspect: f32) -> image::RgbaImage {
    let wide = 200.0;
    let (w, h) = (wide * SHADOW, wide / aspect + wide * (SHADOW - 1.0));
    image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
        let blur = wide * (SHADOW - 1.0) / 2.0;
        // From the edge of a body drawn in by half the blur.
        let inside = |at: f32, full: f32| ((at - full / 2.0).abs() - (full / 2.0 - blur * 1.5)).max(0.0);
        let away = inside(x as f32, w).hypot(inside(y as f32, h));
        let t = (1.0 - away / (blur * 1.5)).clamp(0.0, 1.0);
        image::Rgba([0, 0, 0, (t * t * (3.0 - 2.0 * t) * 0.42 * 255.0) as u8])
    })
}
