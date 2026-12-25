//! Loaf: decoded video frames for the Metal renderer. An I420 frame is drawn
//! straight from its planes and converted to RGB in `surface_planar_fragment`.
//!
//! Each stream keeps `R8Unorm` textures for its Y, U and V planes for as long
//! as it is painted every frame. A frame's planes are copied in only when its
//! generation differs from the one the stream's textures hold, so a window
//! repainting at its refresh rate copies a 30 fps stream 30 times a second.
//! That copy, from the decoder's buffer into the texture, is the only one
//! between the decoder and the GPU.

use anyhow::{Context as _, Result};
use collections::FxHashMap;
use gpui::{PaintSurface, SurfaceSource, VideoFrame};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{
    MTLDevice, MTLOrigin, MTLPixelFormat, MTLRegion, MTLSize, MTLStorageMode, MTLTexture,
    MTLTextureDescriptor, MTLTextureUsage,
};
use std::ptr::NonNull;

type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

struct StreamTextures {
    width: u32,
    height: u32,
    uploaded_generation: u64,
    /// Two sets of Y, U and V textures. A newer frame is copied into the set
    /// the frame before it was not drawn from, so the CPU never writes the
    /// textures the newest command buffer reads. A command buffer older
    /// than that which the GPU hasn't finished can show a torn frame.
    sets: [[Texture; 3]; 2],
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

    /// The Y, U and V textures holding `frame`, after copying its planes in
    /// if the stream's textures hold another frame.
    pub(crate) fn planes_of(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        frame: &VideoFrame,
    ) -> Result<&[Texture; 3]> {
        let id = frame.stream().as_u64();
        let (width, height) = (frame.width(), frame.height());
        let fits = self
            .streams
            .get(&id)
            .is_some_and(|textures| textures.width == width && textures.height == height);
        if !fits {
            let set = || -> Result<[Texture; 3]> {
                Ok([
                    plane_texture(device, width, height, self.shared_storage)?,
                    plane_texture(device, width.div_ceil(2), height.div_ceil(2), self.shared_storage)?,
                    plane_texture(device, width.div_ceil(2), height.div_ceil(2), self.shared_storage)?,
                ])
            };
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
            upload(&textures.sets[textures.current], frame);
            textures.uploaded_generation = frame.generation();
        }
        Ok(&textures.sets[textures.current])
    }
}

fn plane_texture(
    device: &ProtocolObject<dyn MTLDevice>,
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
    descriptor.setPixelFormat(MTLPixelFormat::R8Unorm);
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

fn upload(planes: &[Texture; 3], frame: &VideoFrame) {
    for (index, texture) in planes.iter().enumerate() {
        let (data, stride) = frame.plane(index);
        let region = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width: texture.width(),
                height: texture.height(),
                depth: 1,
            },
        };
        // SAFETY: `VideoStream::frame` checked that the plane's stride is at
        // least its width and its data at least `stride * rows` long, and the
        // texture was made with the plane's width and rows, so Metal reads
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
}
