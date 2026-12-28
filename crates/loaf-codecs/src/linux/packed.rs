//! NV12 with its rows packed together, as the GPU's encoders take a picture
//! from memory: every luma row and then every chroma row, each exactly as
//! wide as the picture.

use alloc::vec::Vec;

use crate::picture::{Nv12Picture, Plane};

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

/// `picture` as the encoder takes it: its own rows where it was made
/// packed, and otherwise a copy of them written into `scratch`.
pub(crate) fn packed_of<'rows>(picture: &'rows Nv12Picture, scratch: &'rows mut Vec<u8>) -> &'rows [u8] {
    if let Some(rows) = picture.packed() {
        rows
    } else {
        pack(picture, scratch);
        scratch
    }
}
