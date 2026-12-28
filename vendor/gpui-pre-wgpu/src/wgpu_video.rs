//! Video surfaces for the wgpu renderer: frames drawn straight from their
//! planes, converted to RGB in `fs_surface`.
//!
//! Each stream keeps its planes' textures for as long as it is painted every
//! frame: three `R8Unorm` textures for I420 (Y at full size, U and V at half),
//! an `R8Unorm` and an `Rg8Unorm` texture for NV12. A frame's planes are
//! uploaded only when its generation is newer than the last one uploaded for
//! the stream, so a window repainting at its refresh rate re-uploads a 30 fps
//! stream 30 times a second, not 144. The decoder's stride goes to
//! `write_texture` as it is; wgpu stages the rows into its own upload buffer,
//! which is the only CPU copy between the decoder and the GPU.
//!
//! On Linux a frame in a GPU buffer is not copied at all: each of its planes
//! is imported as a texture over the buffer's own memory.

use collections::FxHashMap;
#[cfg(target_os = "linux")]
use gpui::GpuNv12;
use gpui::{PaintSurface, ScaledPixels, SurfaceSource, VideoFrame, VideoPixels};
use std::num::NonZeroU64;
#[cfg(target_os = "linux")]
use std::sync::Arc;

/// `SurfaceParams` in `shaders.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct SurfaceParams {
    bounds: [f32; 4],
    content_mask: [f32; 4],
    picture_bounds: [f32; 4],
    corner_radii: [f32; 4],
    /// Rows taking a point of the picture to the frame's texture.
    texture: [[f32; 4]; 2],
    /// Rows of the 3×4 matrix taking `(y, u, v, 1)` to RGB.
    yuv_to_rgb: [[f32; 4]; 3],
    /// First: 1 when the chroma texture holds Cb and Cr interleaved, 0 when
    /// each has a texture of its own.
    chroma: [f32; 4],
}

pub(crate) const SURFACE_PARAMS_SIZE: u64 = std::mem::size_of::<SurfaceParams>() as u64;

const MIN_PARAM_SLOTS: u64 = 8;

/// The textures holding one stream's frame.
enum Planes {
    /// Y, U and V, uploaded from an I420 frame.
    Planar([wgpu::Texture; 3]),
    /// Y, and Cb with Cr, uploaded from an NV12 frame.
    Biplanar([wgpu::Texture; 2]),
    /// Y, and Cb with Cr, over the memory of the GPU buffer `_picture`
    /// keeps: it is held for as long as the textures can be drawn.
    #[cfg(target_os = "linux")]
    Imported {
        textures: [wgpu::Texture; 2],
        _picture: Arc<dyn GpuNv12>,
    },
}

impl Planes {
    /// Textures for a frame of `pixels`' layout, `width` by `height`, to
    /// upload into; `None` for a GPU buffer, whose textures are imported
    /// with each frame.
    fn to_upload_into(
        device: &wgpu::Device,
        pixels: &VideoPixels,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
        let luma = plane_texture(device, wgpu::TextureFormat::R8Unorm, width, height);
        let chroma =
            |format| plane_texture(device, format, chroma_width, chroma_height);
        match pixels {
            VideoPixels::I420(_) => Some(Self::Planar([
                luma,
                chroma(wgpu::TextureFormat::R8Unorm),
                chroma(wgpu::TextureFormat::R8Unorm),
            ])),
            VideoPixels::Nv12(_) => {
                Some(Self::Biplanar([luma, chroma(wgpu::TextureFormat::Rg8Unorm)]))
            }
            #[cfg(target_os = "linux")]
            VideoPixels::Gpu(_) => None,
        }
    }

    /// Whether these textures take an upload of a frame of `pixels`' layout.
    fn takes(&self, pixels: &VideoPixels) -> bool {
        matches!(
            (self, pixels),
            (Self::Planar(_), VideoPixels::I420(_)) | (Self::Biplanar(_), VideoPixels::Nv12(_))
        )
    }

    /// The textures the shader samples Y, U and V from.
    fn sampled(&self) -> [&wgpu::Texture; 3] {
        match self {
            Self::Planar([y, u, v]) => [y, u, v],
            Self::Biplanar([y, chroma]) => [y, chroma, chroma],
            #[cfg(target_os = "linux")]
            Self::Imported {
                textures: [y, chroma],
                ..
            } => [y, chroma, chroma],
        }
    }

    /// `SurfaceParams::chroma` for these textures.
    fn chroma(&self) -> [f32; 4] {
        match self {
            Self::Planar(_) => [0.0; 4],
            Self::Biplanar(_) => [1.0, 0.0, 0.0, 0.0],
            #[cfg(target_os = "linux")]
            Self::Imported { .. } => [1.0, 0.0, 0.0, 0.0],
        }
    }
}

struct StreamTextures {
    width: u32,
    height: u32,
    uploaded_generation: u64,
    planes: Planes,
    bind_group: wgpu::BindGroup,
}

/// Textures and per-draw parameters for every stream in the current scene.
pub(crate) struct VideoResources {
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    param_slots: u64,
    param_stride: u64,
    streams: FxHashMap<u64, StreamTextures>,
    /// Whether a GPU buffer that could not be imported has been logged, so a
    /// stream of them is reported once.
    #[cfg(target_os = "linux")]
    import_failure_logged: bool,
}

/// Whether `device` draws a frame from a GPU buffer: Vulkan on Linux, with
/// DMA-BUF import.
pub(crate) fn imports_gpu_buffers(device: &wgpu::Device) -> bool {
    cfg!(target_os = "linux")
        && device
            .features()
            .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
}

impl VideoResources {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let param_stride = SURFACE_PARAMS_SIZE
            .next_multiple_of(u64::from(device.limits().min_uniform_buffer_offset_alignment));
        Self {
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("video_sampler"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            params: params_buffer(device, MIN_PARAM_SLOTS * param_stride),
            param_slots: MIN_PARAM_SLOTS,
            param_stride,
            streams: FxHashMap::default(),
            #[cfg(target_os = "linux")]
            import_failure_logged: false,
        }
    }

    pub(crate) fn bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        let plane = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surfaces_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(SURFACE_PARAMS_SIZE),
                    },
                    count: None,
                },
                plane(1),
                plane(2),
                plane(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        })
    }

    /// Uploads what changed and writes each surface's parameters. Call once
    /// per frame, before encoding, with the scene's surfaces in draw order; a
    /// surface's slot is its index in that slice.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        surfaces: &[PaintSurface],
    ) {
        let needed = surfaces.len() as u64;
        if needed > self.param_slots {
            self.param_slots = needed.next_power_of_two();
            self.params = params_buffer(device, self.param_slots * self.param_stride);
            // Every bind group points at the old buffer: each is made anew
            // over the textures its stream keeps.
            let bind_groups: Vec<(u64, wgpu::BindGroup)> = self
                .streams
                .iter()
                .map(|(id, textures)| (*id, self.bind_group(device, layout, &textures.planes)))
                .collect();
            for (id, bind_group) in bind_groups {
                if let Some(textures) = self.streams.get_mut(&id) {
                    textures.bind_group = bind_group;
                }
            }
        }

        self.streams.retain(|id, _| {
            surfaces
                .iter()
                .any(|surface| frame_of(surface).is_some_and(|frame| frame.stream().as_u64() == *id))
        });

        for (slot, surface) in surfaces.iter().enumerate() {
            let Some(frame) = frame_of(surface) else {
                continue;
            };
            let id = frame.stream().as_u64();
            let current = self.streams.get(&id).is_some_and(|textures| {
                textures.uploaded_generation == frame.generation()
            });
            if !current {
                match frame.pixels() {
                    VideoPixels::I420(_) | VideoPixels::Nv12(_) => {
                        self.upload(device, queue, layout, frame)
                    }
                    #[cfg(target_os = "linux")]
                    VideoPixels::Gpu(picture) => {
                        match import(device, picture) {
                            Ok(planes) => {
                                let bind_group = self.bind_group(device, layout, &planes);
                                self.streams.insert(
                                    id,
                                    StreamTextures {
                                        width: frame.width(),
                                        height: frame.height(),
                                        uploaded_generation: frame.generation(),
                                        planes,
                                        bind_group,
                                    },
                                );
                            }
                            Err(error) => {
                                // The stream draws nothing, where the frame
                                // before this one would be a stale picture,
                                // until its maker sends one from memory.
                                self.streams.remove(&id);
                                picture.mark_not_imported();
                                if !self.import_failure_logged {
                                    self.import_failure_logged = true;
                                    log::error!(
                                        "a video frame's GPU buffer was not imported: {error:#}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
            let Some(textures) = self.streams.get(&id) else {
                continue;
            };

            let params = SurfaceParams {
                bounds: bounds(surface.bounds),
                content_mask: bounds(surface.content_mask.bounds),
                picture_bounds: bounds(surface.picture_bounds),
                corner_radii: [
                    surface.corner_radii.top_left.0,
                    surface.corner_radii.top_right.0,
                    surface.corner_radii.bottom_right.0,
                    surface.corner_radii.bottom_left.0,
                ],
                texture: surface.texture_rows(),
                yuv_to_rgb: frame.rgb_from_yuv(),
                chroma: textures.planes.chroma(),
            };
            queue.write_buffer(
                &self.params,
                slot as u64 * self.param_stride,
                bytemuck::bytes_of(&params),
            );
        }
    }

    /// Draws one surface prepared by [`Self::prepare`]. The caller has set the
    /// surfaces pipeline and the globals bind group.
    pub(crate) fn draw(&self, slot: usize, surface: &PaintSurface, pass: &mut wgpu::RenderPass<'_>) {
        let Some(textures) = frame_of(surface).and_then(|frame| self.streams.get(&frame.stream().as_u64()))
        else {
            return;
        };
        let offset = slot as u64 * self.param_stride;
        // `prepare` sized the buffer for every slot, so the offset fits in a u32
        // unless the scene holds millions of surfaces.
        let Ok(offset) = u32::try_from(offset) else {
            return;
        };
        pass.set_bind_group(1, &textures.bind_group, &[offset]);
        pass.draw(0..4, 0..1);
    }

    /// Copies `frame`'s planes into its stream's textures, made anew when
    /// the stream has none of the frame's size and layout.
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        frame: &VideoFrame,
    ) {
        let id = frame.stream().as_u64();
        let (width, height) = (frame.width(), frame.height());
        let fits = self.streams.get(&id).is_some_and(|textures| {
            textures.width == width
                && textures.height == height
                && textures.planes.takes(frame.pixels())
        });
        if !fits {
            let Some(planes) = Planes::to_upload_into(device, frame.pixels(), width, height)
            else {
                return;
            };
            let bind_group = self.bind_group(device, layout, &planes);
            self.streams.insert(
                id,
                StreamTextures {
                    width,
                    height,
                    uploaded_generation: 0,
                    planes,
                    bind_group,
                },
            );
        }
        let Some(textures) = self.streams.get_mut(&id) else {
            return;
        };
        match (&textures.planes, frame.pixels()) {
            (Planes::Planar(planes), VideoPixels::I420(pixels)) => {
                for (index, texture) in planes.iter().enumerate() {
                    let (data, stride) = pixels.plane(index);
                    write_plane(queue, texture, data, stride);
                }
            }
            (Planes::Biplanar(planes), VideoPixels::Nv12(pixels)) => {
                for (index, texture) in planes.iter().enumerate() {
                    let (data, stride) = pixels.plane(index);
                    write_plane(queue, texture, data, stride);
                }
            }
            _ => return,
        }
        textures.uploaded_generation = frame.generation();
    }

    fn bind_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        planes: &Planes,
    ) -> wgpu::BindGroup {
        let views = planes
            .sampled()
            .map(|t| t.create_view(&Default::default()));
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("video_bind_group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.params,
                        offset: 0,
                        size: NonZeroU64::new(SURFACE_PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }
}

fn params_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("video_params"),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn plane_texture(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("video_plane"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// Copies the rows of one plane, `stride` bytes apart in `data`, into `texture`.
fn write_plane(queue: &wgpu::Queue, texture: &wgpu::Texture, data: &[u8], stride: u32) {
    let rows = texture.height();
    // The frame's constructor checked `data.len() >= stride * rows` and that
    // a row is no wider than `stride`.
    let len = (stride as usize) * (rows as usize);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &data[..len],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(stride),
            rows_per_image: Some(rows),
        },
        texture.size(),
    );
}

/// Textures over the two planes of `picture`'s buffer, which they keep.
#[cfg(target_os = "linux")]
fn import(device: &wgpu::Device, picture: &Arc<dyn GpuNv12>) -> anyhow::Result<Planes> {
    let (width, height) = (picture.width(), picture.height());
    let luma = import_plane(device, picture.as_ref(), 0, wgpu::TextureFormat::R8Unorm, width, height)?;
    let chroma = import_plane(
        device,
        picture.as_ref(),
        1,
        wgpu::TextureFormat::Rg8Unorm,
        width.div_ceil(2),
        height.div_ceil(2),
    )?;
    Ok(Planes::Imported {
        textures: [luma, chroma],
        _picture: Arc::clone(picture),
    })
}

/// A texture of `format`, `width` by `height`, over plane `index` of
/// `picture`'s buffer. Nothing is copied: the texture reads the buffer's
/// memory, so the caller keeps `picture` for as long as the texture is drawn.
#[cfg(target_os = "linux")]
fn import_plane(
    device: &wgpu::Device,
    picture: &dyn GpuNv12,
    index: usize,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> anyhow::Result<wgpu::Texture> {
    use anyhow::Context as _;

    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let (offset, pitch) = picture.plane(index);
    let fd = picture
        .fd()
        .try_clone_to_owned()
        .context("duplicating the buffer's descriptor")?;
    let descriptor = wgpu::hal::TextureDescriptor {
        label: Some("video_plane_imported"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUses::RESOURCE,
        memory_flags: wgpu::hal::MemoryFlags::empty(),
        view_formats: Vec::new(),
    };
    // SAFETY: `as_hal` gives the Vulkan device only when the renderer runs on
    // Vulkan, and `texture_from_dmabuf_fd` refuses a device without the
    // DMA-BUF feature. `fd` is a DMA-BUF this call owns; `GpuNv12` promises
    // the modifier, offset and pitch are the ones the buffer's exporter gave
    // for this plane, and Vulkan checks them against the buffer's size when
    // it binds the memory. The image only reads memory the descriptor keeps
    // alive, so nothing here can outlive what it points at.
    let texture = unsafe {
        let vulkan = device
            .as_hal::<wgpu::hal::api::Vulkan>()
            .context("the renderer does not run on Vulkan")?;
        vulkan.texture_from_dmabuf_fd(
            fd,
            &descriptor,
            picture.modifier(),
            u64::from(pitch),
            u64::from(offset),
        )
    }
    .map_err(|error| {
        anyhow::anyhow!(
            "plane {index} ({format:?}, {width}x{height}, modifier {:#x}, pitch {pitch}, offset {offset}): {error:?}",
            picture.modifier()
        )
    })?;
    // SAFETY: `texture` was made by this device a moment ago with the size,
    // format and usage the descriptor repeats. Its image is in the undefined
    // layout, which `UNINITIALIZED` names; the buffer's exporter wrote its
    // pixels before handing it out.
    Ok(unsafe {
        device.create_texture_from_hal::<wgpu::hal::api::Vulkan>(
            texture,
            &wgpu::TextureDescriptor {
                label: Some("video_plane_imported"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::TextureUses::UNINITIALIZED,
        )
    })
}

fn bounds(b: gpui::Bounds<ScaledPixels>) -> [f32; 4] {
    [b.origin.x.0, b.origin.y.0, b.size.width.0, b.size.height.0]
}

/// The frame `surface` draws; `None` for a platform image buffer, which only
/// the Metal renderer draws.
fn frame_of(surface: &PaintSurface) -> Option<&VideoFrame> {
    match &surface.source {
        SurfaceSource::Frame(frame) => Some(frame),
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        SurfaceSource::Surface(..) => None,
    }
}
