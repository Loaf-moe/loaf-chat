//! Loaf: decoded video frames for the Metal renderer. A frame is drawn
//! straight from its planes: an I420 frame is converted to RGB in
//! `surface_planar_fragment`, an NV12 frame in `surface_fragment`.
//!
//! Each stream keeps a texture for each of its planes (`R8Unorm`, and
//! `RG8Unorm` for NV12's chroma) for as long as it is painted every frame. A frame's planes are copied in only when its
//! generation differs from the one the stream's textures hold, so a window
//! repainting at its refresh rate copies a 30 fps stream 30 times a second.
//! That copy, from the decoder's buffer into the texture, is the only one
//! between the decoder and the GPU.

use anyhow::{Context as _, Result};
use collections::FxHashMap;
use gpui::{PaintSurface, SurfaceSource, VideoFrame, VideoPixels};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{
    MTLDevice, MTLOrigin, MTLPixelFormat, MTLRegion, MTLSize, MTLStorageMode, MTLTexture,
    MTLTextureDescriptor, MTLTextureUsage,
};
use std::ptr::NonNull;

type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

/// The textures holding one frame.
pub(crate) enum Planes {
    /// Y, U and V, from an I420 frame.
    Planar([Texture; 3]),
    /// Y, and Cb with Cr, from an NV12 frame.
    Biplanar([Texture; 2]),
}

impl Planes {
    /// Textures for a `width` by `height` frame of `pixels`' layout.
    fn new(
        device: &ProtocolObject<dyn MTLDevice>,
        pixels: &VideoPixels,
        width: u32,
        height: u32,
        shared_storage: bool,
    ) -> Result<Self> {
        let texture =
            |format, width, height| plane_texture(device, format, width, height, shared_storage);
        let luma = texture(MTLPixelFormat::R8Unorm, width, height)?;
        let chroma = |format| texture(format, width.div_ceil(2), height.div_ceil(2));
        Ok(match pixels {
            VideoPixels::I420(_) => Self::Planar([
                luma,
                chroma(MTLPixelFormat::R8Unorm)?,
                chroma(MTLPixelFormat::R8Unorm)?,
            ]),
            VideoPixels::Nv12(_) => Self::Biplanar([luma, chroma(MTLPixelFormat::RG8Unorm)?]),
        })
    }

    /// Whether these textures take a frame of `pixels`' layout.
    fn takes(&self, pixels: &VideoPixels) -> bool {
        matches!(
            (self, pixels),
            (Self::Planar(_), VideoPixels::I420(_)) | (Self::Biplanar(_), VideoPixels::Nv12(_))
        )
    }

    /// Copies `pixels`' planes in.
    fn upload(&self, pixels: &VideoPixels) {
        match (self, pixels) {
            (Self::Planar(textures), VideoPixels::I420(planes)) => {
                for (index, texture) in textures.iter().enumerate() {
                    let (data, stride) = planes.plane(index);
                    write_plane(texture, data, stride);
                }
            }
            (Self::Biplanar(textures), VideoPixels::Nv12(planes)) => {
                for (index, texture) in textures.iter().enumerate() {
                    let (data, stride) = planes.plane(index);
                    write_plane(texture, data, stride);
                }
            }
            // `planes_of` makes the textures anew for a frame they do not take.
            (Self::Planar(_), VideoPixels::Nv12(_)) | (Self::Biplanar(_), VideoPixels::I420(_)) => {}
        }
    }
}

struct StreamTextures {
    width: u32,
    height: u32,
    uploaded_generation: u64,
    /// Two sets of the frame's textures. A newer frame is copied into the set
    /// the frame before it was not drawn from, so the CPU never writes the
    /// textures the newest command buffer reads. A command buffer older
    /// than that which the GPU hasn't finished can show a torn frame.
    sets: [Planes; 2],
    /// The set holding `uploaded_generation`.
    current: usize,
}

/// The textures of every stream the last scene painted.
pub(crate) struct VideoTextures {
    streams: FxHashMap<u64, StreamTextures>,
    /// Whether the GPU can share a texture's memory with the CPU. Only Apple
    /// GPUs can on macOS; an Intel Mac's textures are managed.
    shared_storage: bool,
}

impl VideoTextures {
    pub(crate) fn new(shared_storage: bool) -> Self {
        Self {
            streams: FxHashMap::default(),
            shared_storage,
        }
    }

    /// Frees the textures of the streams `surfaces` does not paint.
    pub(crate) fn keep_streams_of(&mut self, surfaces: &[PaintSurface]) {
        self.streams.retain(|id, _| {
            surfaces.iter().any(|surface| match &surface.source {
                SurfaceSource::Frame(frame) => frame.stream().as_u64() == *id,
                SurfaceSource::Surface(..) => false,
            })
        });
    }

    /// The textures holding `frame`, after copying its planes in if the
    /// stream's textures hold another frame.
    pub(crate) fn planes_of(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        frame: &VideoFrame,
    ) -> Result<&Planes> {
        let id = frame.stream().as_u64();
        let (width, height) = (frame.width(), frame.height());
        let fits = self.streams.get(&id).is_some_and(|textures| {
            textures.width == width
                && textures.height == height
                && textures.sets[textures.current].takes(frame.pixels())
        });
        if !fits {
            let set = || Planes::new(device, frame.pixels(), width, height, self.shared_storage);
            let textures = StreamTextures {
                width,
                height,
                uploaded_generation: 0,
                sets: [set()?, set()?],
                current: 0,
            };
            self.streams.insert(id, textures);
        }
        let textures = self
            .streams
            .get_mut(&id)
            .context("the stream's textures were just inserted")?;
        if textures.uploaded_generation != frame.generation() {
            textures.current = 1 - textures.current;
            textures.sets[textures.current].upload(frame.pixels());
            textures.uploaded_generation = frame.generation();
        }
        Ok(&textures.sets[textures.current])
    }
}

fn plane_texture(
    device: &ProtocolObject<dyn MTLDevice>,
    format: MTLPixelFormat,
    width: u32,
    height: u32,
    shared_storage: bool,
) -> Result<Texture> {
    let descriptor = MTLTextureDescriptor::new();
    // SAFETY: A frame's width and height are checked to be non-zero
    // when it is made, so each plane is at least one pixel in both directions.
    unsafe {
        descriptor.setWidth(width as usize);
        descriptor.setHeight(height as usize);
    }
    descriptor.setPixelFormat(format);
    descriptor.setUsage(MTLTextureUsage::ShaderRead);
    descriptor.setStorageMode(if shared_storage {
        MTLStorageMode::Shared
    } else {
        MTLStorageMode::Managed
    });
    device
        .newTextureWithDescriptor(&descriptor)
        .context("allocating a video plane texture")
}

/// Copies the rows of one plane, `stride` bytes apart in `data`, into `texture`.
fn write_plane(texture: &Texture, data: &[u8], stride: u32) {
    let region = MTLRegion {
        origin: MTLOrigin { x: 0, y: 0, z: 0 },
        size: MTLSize {
            width: texture.width(),
            height: texture.height(),
            depth: 1,
        },
    };
    // SAFETY: The frame's constructor checked that the plane's stride is at
    // least its row's bytes and its data at least `stride * rows` long, and
    // the texture was made with the plane's width and rows, so Metal reads
    // only inside `data`, which is borrowed for the whole copy.
    unsafe {
        texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
            region,
            0,
            NonNull::from(data).cast(),
            stride as usize,
        );
    }
}
