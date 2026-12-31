//! How a picture's luma and chroma samples stand for colours.

use core::fmt;

use crate::picture::Size;

/// The weights a picture's luma and chroma were made from red, green and
/// blue with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matrix {
    /// ITU-R BT.601, which SMPTE 170M and BT.470 System B/G share.
    Bt601,
    /// ITU-R BT.709.
    Bt709,
    /// ITU-R BT.2020 with non-constant luminance.
    Bt2020,
    /// SMPTE 240M.
    Smpte240m,
}

impl Matrix {
    /// The matrix a stream names by `code`, a `MatrixCoefficients` number
    /// of ITU-T H.273, which H.264 and AV1 write and VP9's own numbers map
    /// onto: `Ok(None)` for a stream that says its matrix is unspecified.
    ///
    /// # Errors
    ///
    /// [`MatrixNotDrawn`] for a matrix that is none of these.
    pub(crate) const fn named_by(code: u8) -> Result<Option<Self>, MatrixNotDrawn> {
        match code {
            1 => Ok(Some(Self::Bt709)),
            2 => Ok(None),
            5 | 6 => Ok(Some(Self::Bt601)),
            7 => Ok(Some(Self::Smpte240m)),
            9 => Ok(Some(Self::Bt2020)),
            _ => Err(MatrixNotDrawn { code }),
        }
    }

    /// The matrix's `MatrixCoefficients` number in ITU-T H.273.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Bt709 => 1,
            Self::Bt601 => 6,
            Self::Smpte240m => 7,
            Self::Bt2020 => 9,
        }
    }
}

impl fmt::Display for Matrix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bt601 => "BT.601",
            Self::Bt709 => "BT.709",
            Self::Bt2020 => "BT.2020",
            Self::Smpte240m => "SMPTE 240M",
        })
    }
}

/// A stream names a matrix that nothing here draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MatrixNotDrawn {
    /// The matrix's `MatrixCoefficients` number in ITU-T H.273.
    pub code: u8,
}

/// Which sample values black and white are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    /// Luma from 16 to 235 and chroma from 16 to 240.
    Limited,
    /// Every value from 0 to 255.
    Full,
}

impl Range {
    /// The range a stream's full-range flag says.
    pub(crate) const fn from_full_range_flag(is_full: bool) -> Self {
        if is_full { Self::Full } else { Self::Limited }
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Limited => "limited range",
            Self::Full => "full range",
        })
    }
}

/// How a picture's luma and chroma samples stand for colours. Every
/// picture has one, given by what made the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour {
    /// The weights the samples were made with.
    pub matrix: Matrix,
    /// Which sample values black and white are.
    pub range: Range,
}

impl Colour {
    /// Samples made with `matrix` in `range`.
    #[must_use]
    pub const fn new(matrix: Matrix, range: Range) -> Self {
        Self { matrix, range }
    }

    /// The colour the pictures of a stream that states none are taken to
    /// have, by their `size`: BT.601 up to 576 rows and BT.709 above, in
    /// limited range. The codecs leave an unlabelled stream to what shows
    /// it, and this is the rule the hardware encoders' own library labels
    /// by. It is the one place a colour is taken for granted.
    #[must_use]
    pub(crate) const fn of_an_unlabelled_stream(size: Size) -> Self {
        let matrix = if size.height() <= 576 {
            Matrix::Bt601
        } else {
            Matrix::Bt709
        };
        Self::new(matrix, Range::Limited)
    }
}

impl fmt::Display for Colour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} in {}", self.matrix, self.range)
    }
}

/// What a stream says of its pictures' colour: each part is `None` where
/// the stream does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StreamColour {
    /// The matrix it names.
    pub matrix: Option<Matrix>,
    /// The range it names.
    pub range: Option<Range>,
}

impl StreamColour {
    /// A stream that says nothing of its colour.
    pub(crate) const UNSTATED: Self = Self {
        matrix: None,
        range: None,
    };

    /// The colour of the stream's pictures of `size`: what the stream
    /// says, and for what it doesn't say, what an unlabelled stream is
    /// taken to have.
    pub(crate) fn of_pictures(self, size: Size) -> Colour {
        let unlabelled = Colour::of_an_unlabelled_stream(size);
        Colour::new(
            self.matrix.unwrap_or(unlabelled.matrix),
            self.range.unwrap_or(unlabelled.range),
        )
    }
}

impl From<Colour> for StreamColour {
    fn from(colour: Colour) -> Self {
        Self {
            matrix: Some(colour.matrix),
            range: Some(colour.range),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn an_unlabelled_stream_is_taken_by_its_rows() {
        let small = Colour::of_an_unlabelled_stream(Size::new(1024, 576).unwrap());
        let large = Colour::of_an_unlabelled_stream(Size::new(1024, 578).unwrap());

        assert_eq!(small, Colour::new(Matrix::Bt601, Range::Limited));
        assert_eq!(large, Colour::new(Matrix::Bt709, Range::Limited));
    }

    #[test]
    fn what_a_stream_states_is_kept_and_the_rest_is_taken_by_its_rows() {
        let size = Size::new(1920, 1080).unwrap();
        let full_only = StreamColour {
            matrix: None,
            range: Some(Range::Full),
        };
        let matrix_only = StreamColour {
            matrix: Some(Matrix::Bt2020),
            range: None,
        };

        assert_eq!(full_only.of_pictures(size), Colour::new(Matrix::Bt709, Range::Full));
        assert_eq!(
            matrix_only.of_pictures(size),
            Colour::new(Matrix::Bt2020, Range::Limited)
        );
    }
}
