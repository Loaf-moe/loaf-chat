//! The VideoToolbox, CoreMedia and CoreVideo calls no crate wraps safely.

#![expect(
    unsafe_code,
    reason = "the VideoToolbox, CoreMedia and CoreVideo calls that no crate wraps safely"
)]

use core::ffi::c_void;
use core::fmt;
use core::ptr::{self, NonNull};
#[cfg(test)]
use core::slice;

#[cfg(test)]
use apple_cf::cv::CVAttachmentMode;

use apple_cf::cf::{CFData, CFDictionary, CFString};
use apple_cf::cm::{CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime};
use apple_cf::cv::{CVBuffer, CVPixelBuffer as AppleCfPixelBuffer};
use apple_cf::iosurface::IOSurface;
use apple_cf::raw;
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;
use videotoolbox::ffi;

use crate::colour::{Colour, Matrix, Range};
use crate::error::{BackendError, PixelBufferError};
use crate::picture::{Codec, Nv12Picture, Plane, Size, Timestamp};

/// A codec by the four characters CoreMedia knows it by.
pub(crate) type FourCc = u32;

/// H.264, `avc1`.
pub(crate) const H264: FourCc = 0x6176_6331;
/// VP9, `vp09`.
pub(crate) const VP9: FourCc = 0x7670_3039;
/// AV1, `av01`.
pub(crate) const AV1: FourCc = 0x6176_3031;

/// NV12 with full-range samples, `420f`: what the renderer draws.
pub(crate) const FULL_RANGE_NV12: u32 = 0x3432_3066;
/// NV12 with video-range samples, `420v`.
const VIDEO_RANGE_NV12: u32 = 0x3432_3076;

/// How many bytes hold the length of each unit in the H.264 samples built
/// here.
const LENGTH_BYTES: i32 = 4;

/// A picture in a CoreVideo pixel buffer, which a camera fills, VideoToolbox
/// encodes from and decodes into, and the renderer draws.
#[derive(Clone)]
pub struct PixelBuffer {
    /// The buffer.
    buffer: CFRetained<CVPixelBuffer>,
    /// How its samples stand for colours.
    colour: Colour,
}

/// The attachment a pixel buffer names its matrix in,
/// `kCVImageBufferYCbCrMatrixKey`.
const MATRIX_KEY: &str = "CVImageBufferYCbCrMatrix";

/// The matrices drawn here, each by the name CoreVideo and VideoToolbox
/// know it by.
const MATRIX_NAMES: [(&str, Matrix); 4] = [
    ("ITU_R_601_4", Matrix::Bt601),
    ("ITU_R_709_2", Matrix::Bt709),
    ("ITU_R_2020", Matrix::Bt2020),
    ("SMPTE_240M_1995", Matrix::Smpte240m),
];

/// The name CoreVideo and VideoToolbox know `matrix` by.
pub(crate) fn name_of(matrix: Matrix) -> &'static str {
    MATRIX_NAMES
        .iter()
        .find_map(|(name, named)| (*named == matrix).then_some(*name))
        .unwrap_or("ITU_R_709_2")
}

/// The range of the samples of a buffer whose pixel format is `format`.
const fn range_of(format: u32) -> Result<Range, PixelBufferError> {
    match format {
        FULL_RANGE_NV12 => Ok(Range::Full),
        VIDEO_RANGE_NV12 => Ok(Range::Limited),
        _ => Err(PixelBufferError::NotNv12 { format }),
    }
}

// SAFETY: a pixel buffer is a reference-counted CoreFoundation object. Its
// retain and release are atomic, its properties never change, and its
// samples are read only between CoreVideo's own lock and unlock.
unsafe impl Send for PixelBuffer {}
// SAFETY: as for `Send`; no method here writes through a shared reference.
unsafe impl Sync for PixelBuffer {}

impl fmt::Debug for PixelBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PixelBuffer").field("size", &self.size()).finish()
    }
}

impl TryFrom<CFRetained<CVPixelBuffer>> for PixelBuffer {
    type Error = PixelBufferError;

    /// The picture in `buffer`, as what filled the buffer describes it:
    /// its range by its pixel format, and its matrix by the attachment
    /// every camera and screen capture sets.
    fn try_from(buffer: CFRetained<CVPixelBuffer>) -> Result<Self, PixelBufferError> {
        let shared = shared(&buffer);
        let range = range_of(shared.pixel_format())?;
        let named = CVBuffer::from_pixel_buffer(&shared)
            .and_then(|attached| attached.attachment(&CFString::new(MATRIX_KEY)))
            .ok_or(PixelBufferError::NoMatrix)?;
        let matrix = MATRIX_NAMES
            .iter()
            .find_map(|(name, matrix)| (named == CFString::new(name).into_cf_type()).then_some(*matrix))
            .ok_or_else(|| PixelBufferError::MatrixNotDrawn {
                name: named.description(),
            })?;
        Ok(Self {
            buffer,
            colour: Colour::new(matrix, range),
        })
    }
}

impl From<PixelBuffer> for CFRetained<CVPixelBuffer> {
    fn from(buffer: PixelBuffer) -> Self {
        buffer.buffer
    }
}

/// `buffer` as the type VideoToolbox's crate takes.
fn shared(buffer: &CFRetained<CVPixelBuffer>) -> AppleCfPixelBuffer {
    let raw = CFRetained::as_ptr(buffer).as_ptr().cast::<c_void>();
    // SAFETY: `raw` is a live `CVPixelBufferRef`, since `buffer` holds a
    // reference to it for the whole call. `from_raw_borrowed` retains it,
    // which the returned handle's drop releases.
    let shared = unsafe { AppleCfPixelBuffer::from_raw_borrowed(raw) };
    // It is `None` only for a null pointer, which `CFRetained` never holds.
    shared.unwrap_or_else(unreachable_null)
}

impl PixelBuffer {
    /// The buffer as CoreVideo's own type.
    #[must_use]
    pub const fn as_retained(&self) -> &CFRetained<CVPixelBuffer> {
        &self.buffer
    }

    /// How the picture's samples stand for colours.
    #[must_use]
    pub const fn colour(&self) -> Colour {
        self.colour
    }

    /// The picture's size; `None` for a buffer with an empty side.
    #[must_use]
    pub fn size(&self) -> Option<Size> {
        let buffer = self.shared();
        Size::new(
            u32::try_from(buffer.width()).ok()?,
            u32::try_from(buffer.height()).ok()?,
        )
    }

    /// The surface the buffer's samples are in; `None` for a buffer in
    /// plain memory.
    pub(crate) fn surface(&self) -> Option<IOSurface> {
        self.shared().io_surface()
    }

    /// The same buffer as the type VideoToolbox's crate takes.
    fn shared(&self) -> AppleCfPixelBuffer {
        shared(&self.buffer)
    }

    /// The buffer `decoded` holds, sharing it: a picture VideoToolbox
    /// decoded with the stream's `matrix`, in the range its pixel format
    /// says. `None` for a buffer that is not NV12.
    pub(crate) fn sharing(decoded: &AppleCfPixelBuffer, matrix: Matrix) -> Option<Self> {
        let range = range_of(decoded.pixel_format()).ok()?;
        let buffer = NonNull::new(decoded.as_ptr().cast::<CVPixelBuffer>())?;
        Some(Self {
            // SAFETY: `buffer` is a live `CVPixelBufferRef`, since `decoded`
            // holds a reference to it for the whole call. `retain` takes a
            // reference of its own, which `CFRetained`'s drop releases.
            buffer: unsafe { CFRetained::retain(buffer) },
            colour: Colour::new(matrix, range),
        })
    }

    /// A copy of the picture in memory, for an encoder that reads memory.
    pub(crate) fn copied_to_memory(&self) -> Result<Nv12Picture, BackendError> {
        let buffer = self.shared();
        let format = buffer.pixel_format();
        if format != FULL_RANGE_NV12 && format != VIDEO_RANGE_NV12 {
            return Err(BackendError::NotNv12 { format });
        }
        let guard = buffer.lock_read_only().map_err(|status| BackendError::Os {
            call: "CVPixelBufferLockBaseAddress",
            status,
        })?;
        let copy_of = |plane: usize| {
            // SAFETY: the buffer stays allocated and locked for reading
            // while `guard` lives, and the slice is copied before `guard`
            // is dropped.
            let bytes = unsafe { guard.plane_data(plane) }?;
            let stride = u32::try_from(guard.bytes_per_row_of_plane(plane)).ok()?;
            Some(Plane::lent_by(bytes.to_vec(), stride))
        };
        self.size()
            .and_then(|size| Nv12Picture::new(size, self.colour, copy_of(0)?, copy_of(1)?))
            .ok_or(BackendError::NotNv12 { format })
    }
}

/// Stops on a null pointer where the type system rules one out.
#[expect(clippy::panic, reason = "a `CFRetained` is never null")]
fn unreachable_null() -> AppleCfPixelBuffer {
    panic!("a retained pixel buffer was null")
}

/// Registers VideoToolbox's decoder for `codec`, which it does not load
/// until asked for VP9 and AV1. It does nothing where there is none.
pub(crate) fn register_supplemental_decoder(codec: FourCc) {
    // SAFETY: the call takes a codec's four characters by value, has no
    // preconditions, and may be made any number of times from any thread.
    unsafe { ffi::VTRegisterSupplementalVideoDecoderIfAvailable(codec) }
}

/// Whether this machine decodes `codec` in hardware.
pub(crate) fn decodes_in_hardware(codec: Codec) -> bool {
    let four_cc = match codec {
        Codec::H264 => H264,
        Codec::Vp9 => VP9,
        Codec::Av1 => AV1,
        Codec::Vp8 => return false,
    };
    // SAFETY: the call takes a codec's four characters by value and only
    // answers a question.
    unsafe { ffi::VTIsHardwareDecodeSupported(four_cc) != 0 }
}

/// The description of an H.264 stream with the parameter sets `sequence`
/// and `picture`, whose samples write each unit's length in four bytes.
pub(crate) fn format_description_for_h264(
    sequence: &[u8],
    picture: &[u8],
) -> Result<CMFormatDescription, BackendError> {
    let sets = [sequence.as_ptr(), picture.as_ptr()];
    let lengths = [sequence.len(), picture.len()];
    let mut description: raw::CMFormatDescriptionRef = ptr::null();
    // SAFETY: `sets` and `lengths` each have the two entries the count
    // states, and each pointer is to a slice of its stated length that
    // lives through the call; CoreMedia copies the sets. `description` is a
    // valid place to write the result, and a null allocator is the default.
    let status = unsafe {
        raw::CMVideoFormatDescriptionCreateFromH264ParameterSets(
            ptr::null(),
            sets.len(),
            sets.as_ptr(),
            lengths.as_ptr(),
            LENGTH_BYTES,
            &raw mut description,
        )
    };
    adopted_description(
        "CMVideoFormatDescriptionCreateFromH264ParameterSets",
        status,
        description,
    )
}

/// The description of a stream of `codec` at `size` whose configuration is
/// the sample-description atom `name` holding `payload`.
pub(crate) fn format_description_with_atom(
    codec: FourCc,
    size: Size,
    name: &str,
    payload: &[u8],
) -> Result<CMFormatDescription, BackendError> {
    let atoms = CFDictionary::from_pairs(&[(&CFString::new(name), &CFData::from_bytes(payload))]);
    let extensions = CFDictionary::from_pairs(&[(&CFString::new("SampleDescriptionExtensionAtoms"), &atoms)]);
    let width = i32::try_from(size.width()).unwrap_or(i32::MAX);
    let height = i32::try_from(size.height()).unwrap_or(i32::MAX);
    let mut description: raw::CMVideoFormatDescriptionRef = ptr::null();
    // SAFETY: `extensions` is a live dictionary through the call, and
    // CoreMedia retains what it keeps of it. `description` is a valid place
    // to write the result, and a null allocator is the default.
    let status = unsafe {
        raw::CMVideoFormatDescriptionCreate(
            ptr::null(),
            codec,
            width,
            height,
            extensions.as_ptr().cast_const().cast(),
            &raw mut description,
        )
    };
    adopted_description("CMVideoFormatDescriptionCreate", status, description)
}

/// The description `call` wrote, or its failure.
fn adopted_description(
    call: &'static str,
    status: i32,
    description: raw::CMFormatDescriptionRef,
) -> Result<CMFormatDescription, BackendError> {
    if status != 0_i32 {
        return Err(BackendError::Os { call, status });
    }
    // SAFETY: a successful create call wrote a description holding one
    // reference that is the caller's to release; the wrapper takes it over.
    unsafe { CMFormatDescription::from_raw(description.cast_mut().cast()) }.ok_or(BackendError::Os { call, status })
}

/// One compressed frame of the stream `format` describes, shown at `at`,
/// as VideoToolbox takes it. The frame's bytes are copied.
pub(crate) fn sample_buffer(
    frame: &[u8],
    format: &CMFormatDescription,
    at: Timestamp,
) -> Result<CMSampleBuffer, BackendError> {
    /// The name of the call that fails.
    const CALL: &str = "CMSampleBufferCreateReady";
    let block = CMBlockBuffer::create(frame).ok_or(BackendError::Os {
        call: "CMBlockBufferCreateWithMemoryBlock",
        status: -1_i32,
    })?;
    let timing = raw::CMSampleTimingInfo {
        duration: raw_time(CMTime::INVALID),
        presentationTimeStamp: raw_time(CMTime::new(at.micros(), 1_000_000)),
        decodeTimeStamp: raw_time(CMTime::INVALID),
    };
    let size = frame.len();
    let mut sample: raw::CMSampleBufferRef = ptr::null_mut();
    // SAFETY: `block` and `format` live through the call, and the sample
    // buffer retains both. `timing` and `size` are one entry each, as the
    // counts state. `sample` is a valid place to write the result.
    let status = unsafe {
        raw::CMSampleBufferCreateReady(
            ptr::null(),
            block.as_ptr().cast(),
            format.as_ptr().cast_const().cast(),
            1_i64,
            1_i64,
            &raw const timing,
            1_i64,
            &raw const size,
            &raw mut sample,
        )
    };
    if status != 0_i32 {
        return Err(BackendError::Os { call: CALL, status });
    }
    // SAFETY: a successful create call wrote a sample buffer holding one
    // reference that is the caller's to release; the wrapper takes it over.
    unsafe { CMSampleBuffer::from_raw(sample.cast()) }.ok_or(BackendError::Os { call: CALL, status })
}

/// `time` as the plain struct CoreMedia's functions take.
const fn raw_time(time: CMTime) -> raw::CMTime {
    raw::CMTime {
        value: time.value,
        timescale: time.timescale,
        flags: time.flags,
        epoch: time.epoch,
    }
}

#[cfg(test)]
impl PixelBuffer {
    /// [`patterned_as`](Self::patterned_as) for a picture that says it is
    /// BT.709.
    pub(crate) fn patterned(size: Size, seed: u8) -> Self {
        Self::patterned_as(size, Matrix::Bt709, seed)
    }

    /// A full-range NV12 picture on a surface, as a camera gives one, that
    /// names `matrix` as a camera's buffer does, with a pattern that moves
    /// with `seed`.
    pub(crate) fn patterned_as(size: Size, matrix: Matrix, seed: u8) -> Self {
        let buffer = Self::unlabelled(size, seed);
        CVBuffer::from_pixel_buffer(&shared(&buffer)).unwrap().set_attachment(
            &CFString::new(MATRIX_KEY),
            &CFString::new(name_of(matrix)),
            CVAttachmentMode::ShouldPropagate,
        );
        Self::try_from(buffer).unwrap()
    }

    /// A full-range NV12 buffer on a surface that names no matrix, with a
    /// pattern that moves with `seed`.
    #[expect(clippy::arithmetic_side_effects, reason = "a test's picture")]
    pub(crate) fn unlabelled(size: Size, seed: u8) -> CFRetained<CVPixelBuffer> {
        use objc2_core_foundation::{CFDictionary as Dictionary, CFString as Text, CFType};

        let no_properties = Dictionary::<Text, CFType>::empty();
        // SAFETY: the key is a constant string CoreVideo exports.
        let surface_key = unsafe { objc2_core_video::kCVPixelBufferIOSurfacePropertiesKey };
        let value: &CFType = no_properties.as_ref();
        let attributes = Dictionary::from_slices(&[surface_key], &[value]);
        let mut created: *mut CVPixelBuffer = ptr::null_mut();
        // SAFETY: `attributes` lives through the call and `created` is a
        // valid place to write the result.
        unsafe {
            objc2_core_video::CVPixelBufferCreate(
                None,
                usize::try_from(size.width()).unwrap(),
                usize::try_from(size.height()).unwrap(),
                FULL_RANGE_NV12,
                Some(attributes.as_opaque()),
                NonNull::from(&mut created),
            );
        }
        // SAFETY: a successful create wrote a buffer holding one reference
        // that is the caller's to release.
        let buffer = unsafe { CFRetained::from_raw(NonNull::new(created).unwrap()) };

        let shared = shared(&buffer);
        let mut guard = shared.lock_read_write().unwrap();
        for plane in 0..2 {
            let rows = guard.height_of_plane(plane);
            let stride = guard.bytes_per_row_of_plane(plane);
            let base = guard.base_address_of_plane_mut(plane).unwrap();
            // SAFETY: the buffer is locked for writing while `guard` lives,
            // and a plane is its rows times its stride long.
            let samples = unsafe { slice::from_raw_parts_mut(base, rows * stride) };
            for (row, line) in samples.chunks_mut(stride).enumerate() {
                for (column, sample) in line.iter_mut().enumerate() {
                    let moved = u8::try_from((column + row) & 0xFF).unwrap();
                    *sample = moved.wrapping_mul(3).wrapping_add(seed.wrapping_mul(17));
                }
            }
        }
        drop(guard);
        buffer
    }

    /// Whether the buffer is full-range NV12 on a surface.
    pub(crate) fn is_full_range_nv12_on_a_surface(&self) -> bool {
        let buffer = self.shared();
        buffer.pixel_format() == FULL_RANGE_NV12 && buffer.is_backed_by_io_surface()
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::picture::Size;
    use crate::samples;

    #[test]
    fn a_pixel_buffer_is_copied_to_memory_as_nv12() {
        let size = Size::new(64, 48).unwrap();
        let buffer = PixelBuffer::patterned(size, 3);

        let picture = buffer.copied_to_memory().unwrap();

        assert_eq!(picture.size(), size);
        // The pattern's first row starts at three times the seed times 17.
        assert_eq!(picture.luma().bytes()[..2], [51, 54]);
        assert!(samples::mean_of(picture.luma(), size) > 1.0_f64);
    }

    #[test]
    fn a_pixel_buffer_says_the_colour_its_format_and_attachment_name() {
        let size = Size::new(64, 48).unwrap();

        let colours = [Matrix::Bt601, Matrix::Bt709, Matrix::Bt2020, Matrix::Smpte240m]
            .map(|matrix| PixelBuffer::patterned_as(size, matrix, 0).colour().matrix);

        assert_eq!(
            colours,
            [Matrix::Bt601, Matrix::Bt709, Matrix::Bt2020, Matrix::Smpte240m]
        );
        // The pattern's buffers are `420f`.
        assert_eq!(PixelBuffer::patterned(size, 0).colour().range, Range::Full);
        assert_eq!(
            PixelBuffer::patterned(size, 0).copied_to_memory().unwrap().colour(),
            Colour::new(Matrix::Bt709, Range::Full)
        );
    }

    #[test]
    fn a_pixel_buffer_that_names_no_matrix_is_refused() {
        let unlabelled = PixelBuffer::unlabelled(Size::new(64, 48).unwrap(), 0);

        let refused = PixelBuffer::try_from(unlabelled).unwrap_err();

        assert!(matches!(refused, PixelBufferError::NoMatrix), "{refused}");
    }

    #[test]
    fn a_pixel_buffer_knows_its_size() {
        let size = Size::new(64, 48).unwrap();

        assert_eq!(PixelBuffer::patterned(size, 0).size(), Some(size));
    }
}
