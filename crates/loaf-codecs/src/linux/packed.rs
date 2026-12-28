//! NV12 with its rows packed together, as the GPU's encoders take a picture
//! from memory and as a picture read back from the GPU arrives: every luma
//! row and then every chroma row, each exactly as wide as the picture.

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::error::BackendError;
use crate::picture::{Nv12Picture, Plane, Size};

/// Writes `picture` into `packed` as the encoder takes it: every luma row
/// and then every chroma row, each exactly as wide as the picture.
pub(crate) fn pack(picture: &Nv12Picture, packed: &mut Vec<u8>) {
    let size = picture.size();
    packed.clear();
    pack_rows(picture.luma(), size.width(), size.height(), packed);
    pack_rows(
        picture.chroma(),
        size.width().next_multiple_of(2),
        size.height().div_ceil(2),
        packed,
    );
}

/// Appends the first `row_bytes` bytes of each of `plane`'s first `rows` rows.
fn pack_rows(plane: &Plane, row_bytes: u32, rows: u32, packed: &mut Vec<u8>) {
    let width = usize::try_from(row_bytes).unwrap_or(usize::MAX);
    let stride = usize::try_from(plane.stride()).unwrap_or(usize::MAX).max(1);
    for row in plane
        .bytes()
        .chunks(stride)
        .take(usize::try_from(rows).unwrap_or(usize::MAX))
    {
        packed.extend_from_slice(row.get(..width).unwrap_or(row));
    }
}

/// The picture of `size` whose rows `bytes` holds packed together: every
/// luma row, then every chroma row.
pub(crate) fn unpacked(bytes: Vec<u8>, size: Size) -> Result<Nv12Picture, BackendError> {
    let luma_bytes = usize::try_from(u64::from(size.width()).saturating_mul(u64::from(size.height())))
        .ok()
        .ok_or(BackendError::NotEightBit420)?;
    let bytes = Arc::new(bytes);
    let luma = Plane::lent_by(
        Rows {
            bytes: Arc::clone(&bytes),
            from: 0,
            to: luma_bytes,
        },
        size.width(),
    );
    let chroma = Plane::lent_by(
        Rows {
            to: bytes.len(),
            bytes,
            from: luma_bytes,
        },
        size.width().next_multiple_of(2),
    );
    Nv12Picture::new(size, luma, chroma).ok_or(BackendError::NotEightBit420)
}

/// One plane's rows inside a downloaded picture's bytes.
struct Rows {
    /// The whole picture.
    #[expect(
        clippy::rc_buffer,
        reason = "the Vec is the download's own memory, which an Arc<[u8]> would copy"
    )]
    bytes: Arc<Vec<u8>>,
    /// Where the plane starts.
    from: usize,
    /// Where the plane ends.
    to: usize,
}

impl AsRef<[u8]> for Rows {
    fn as_ref(&self) -> &[u8] {
        self.bytes.get(self.from..self.to).unwrap_or(&[])
    }
}
