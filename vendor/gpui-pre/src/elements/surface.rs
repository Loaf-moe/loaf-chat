use crate::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, ObjectFit,
    Pixels, Style, StyleRefinement, Styled, Window,
};
#[cfg(any(target_os = "macos", target_os = "ios"))]
use objc2_core_foundation::CFRetained;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth};
use refineable::Refineable;
use std::sync::Arc;

/// A source of a surface's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceSource {
    /// A CoreVideo image buffer, and the turn that shows it upright.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    Surface(CFRetained<CVPixelBuffer>, crate::VideoRotation),
    /// A decoded I420 frame, converted to RGB on the GPU.
    Frame(Arc<crate::VideoFrame>),
}

// SAFETY: A decoded frame is `Send + Sync` already. A pixel buffer is a Core
// Foundation object whose retain, release and size reads are safe from any
// thread; capture and decode hand these buffers between threads themselves.
// A `SurfaceSource` only retains the buffer and reads its size; its pixels
// are read by the renderer on the thread that draws.
#[cfg(any(target_os = "macos", target_os = "ios"))]
unsafe impl Send for SurfaceSource {}
// SAFETY: As above.
#[cfg(any(target_os = "macos", target_os = "ios"))]
unsafe impl Sync for SurfaceSource {}

impl From<Arc<crate::VideoFrame>> for SurfaceSource {
    fn from(value: Arc<crate::VideoFrame>) -> Self {
        SurfaceSource::Frame(value)
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
impl From<CFRetained<CVPixelBuffer>> for SurfaceSource {
    fn from(value: CFRetained<CVPixelBuffer>) -> Self {
        SurfaceSource::Surface(value, crate::VideoRotation::None)
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
impl SurfaceSource {
    /// `buffer`, shown upright by `rotation`, as a surface's content when it
    /// is in the format the renderer draws pixel buffers in (two planes, 8
    /// bits, full range); `None` for a buffer in any other format, which has
    /// to be converted first.
    pub fn drawable(
        buffer: CFRetained<CVPixelBuffer>,
        rotation: crate::VideoRotation,
    ) -> Option<Self> {
        use objc2_core_video::{
            CVPixelBufferGetPixelFormatType, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
        };
        (CVPixelBufferGetPixelFormatType(&buffer)
            == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)
            .then_some(SurfaceSource::Surface(buffer, rotation))
    }
}

/// A surface element.
pub struct Surface {
    source: SurfaceSource,
    object_fit: ObjectFit,
    mirrored: bool,
    style: StyleRefinement,
}

/// Create a new surface element.
pub fn surface(source: impl Into<SurfaceSource>) -> Surface {
    Surface {
        source: source.into(),
        object_fit: ObjectFit::Contain,
        mirrored: false,
        style: Default::default(),
    }
}

impl Surface {
    /// Set the object fit for the image.
    pub fn object_fit(mut self, object_fit: ObjectFit) -> Self {
        self.object_fit = object_fit;
        self
    }

    /// Flip the picture left to right, as a mirror shows it.
    pub fn mirrored(mut self, mirrored: bool) -> Self {
        self.mirrored = mirrored;
        self
    }
}

impl Element for Surface {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.refine(&self.style);
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        _: &mut App,
    ) {
        let picture_size = match &self.source {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            SurfaceSource::Surface(surface, rotation) => rotation.upright(crate::size(
                CVPixelBufferGetWidth(surface).into(),
                CVPixelBufferGetHeight(surface).into(),
            )),
            SurfaceSource::Frame(frame) => frame.display_size(),
        };
        let mut style = Style::default();
        style.refine(&self.style);
        window.paint_surface_source(
            bounds,
            self.object_fit.get_bounds(bounds, picture_size),
            style.corner_radii.to_pixels(window.rem_size()),
            self.mirrored,
            self.source.clone(),
        );
    }
}

impl Styled for Surface {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}
