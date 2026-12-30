//! One monitor, copied on the GPU into a pixmap the encoder reads.

use loaf_codecs::{GpuRgbPicture, Size};
use x11rb::NONE;
use x11rb::connection::Connection as _;
use x11rb::protocol::render::{ConnectionExt as _, CreatePictureAux, PictOp, Picture};
use x11rb::protocol::sync::{ConnectionExt as _, Fence};
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{
    ConnectionExt as _, CreateGCAux, Gcontext, ImageFormat, ImageOrder, Pixmap, SubwindowMode,
};

use super::display::{DEPTH, Display, Named as _, XError};
use crate::platform::screen_capture::picks::Monitor;

/// The cursor as it was last drawn in.
struct Cursor {
    /// The server's number for its image.
    serial: u32,
    /// The image, with alpha.
    picture: Picture,
    /// The pixmap the image is in.
    pixmap: Pixmap,
    /// Its width, in pixels.
    width: u16,
    /// Its height, in pixels.
    height: u16,
    /// Its hot spot, from its left edge.
    xhot: u16,
    /// Its hot spot, from its top edge.
    yhot: u16,
}

/// Where the cursor is drawn in a picture, from its left and top edges.
pub(super) type CursorSpot = Option<(i16, i16)>;

/// A monitor being captured.
pub(super) struct Grab {
    /// The monitor.
    monitor: Monitor,
    /// The pixmap it is copied into.
    pixmap: Pixmap,
    /// Copies the screen with the windows on it.
    gc: Gcontext,
    /// The pixmap, as RENDER draws on it.
    target: Picture,
    /// Triggered once the copy is done, so the encoder reads it whole.
    fence: Fence,
    /// The pixmap's GPU buffer.
    picture: GpuRgbPicture,
    /// The cursor's image, once it was fetched.
    cursor: Option<Cursor>,
    /// Whether the cursor's image changed since it was fetched.
    cursor_changed: bool,
}

impl Grab {
    /// Starts capturing `monitor`.
    ///
    /// # Errors
    ///
    /// The server refused to make the pixmap or hand over its buffer.
    pub(super) fn new(display: &Display, monitor: Monitor) -> Result<Self, XError> {
        let conn = &display.conn;
        let size = Size::new(u32::from(monitor.width), u32::from(monitor.height)).ok_or(XError::Unexpected {
            request: "RRGetMonitors",
            text: format!("{} has an empty side", monitor.output),
        })?;
        let pixmap = conn.generate_id().named("CreatePixmap")?;
        conn.create_pixmap(DEPTH, pixmap, display.root, monitor.width, monitor.height)
            .named("CreatePixmap")?;
        let gc = conn.generate_id().named("CreateGC")?;
        conn.create_gc(
            gc,
            pixmap,
            &CreateGCAux::new().subwindow_mode(SubwindowMode::INCLUDE_INFERIORS),
        )
        .named("CreateGC")?;
        let target = conn.generate_id().named("RenderCreatePicture")?;
        conn.render_create_picture(target, pixmap, display.opaque_format, &CreatePictureAux::new())
            .named("RenderCreatePicture")?;
        let fence = conn.generate_id().named("SyncCreateFence")?;
        conn.sync_create_fence(pixmap, fence, false).named("SyncCreateFence")?;
        let picture = display.export(pixmap, size)?;
        Ok(Self {
            monitor,
            pixmap,
            gc,
            target,
            fence,
            picture,
            cursor: None,
            cursor_changed: true,
        })
    }

    /// The monitor.
    pub(super) const fn monitor(&self) -> &Monitor {
        &self.monitor
    }

    /// The picture the encoder reads.
    pub(super) const fn picture(&self) -> &GpuRgbPicture {
        &self.picture
    }

    /// Notes that the cursor's image changed.
    pub(super) const fn cursor_changed(&mut self) {
        self.cursor_changed = true;
    }

    /// Where the cursor is now drawn in the monitor's picture; `None` when
    /// it isn't on the monitor.
    ///
    /// # Errors
    ///
    /// The server refused to say where the pointer is.
    pub(super) fn cursor_spot(&self, display: &Display) -> Result<CursorSpot, XError> {
        let pointer = display
            .conn
            .query_pointer(display.root)
            .named("QueryPointer")?
            .reply()
            .named("QueryPointer")?;
        let (Some(x), Some(y)) = (
            pointer.root_x.checked_sub(self.monitor.x),
            pointer.root_y.checked_sub(self.monitor.y),
        ) else {
            return Ok(None);
        };
        let inside = u16::try_from(x).is_ok_and(|x| x < self.monitor.width)
            && u16::try_from(y).is_ok_and(|y| y < self.monitor.height);
        Ok(inside.then_some((x, y)))
    }

    /// Copies the monitor into the pixmap, with the cursor drawn in at
    /// `cursor` when it is on the monitor, and waits until the copy is
    /// done.
    ///
    /// # Errors
    ///
    /// The server refused a request, or went away.
    pub(super) fn take(&mut self, display: &Display, cursor: CursorSpot) -> Result<(), XError> {
        let conn = &display.conn;
        let monitor = &self.monitor;
        conn.copy_area(
            display.root,
            self.pixmap,
            self.gc,
            monitor.x,
            monitor.y,
            0,
            0,
            monitor.width,
            monitor.height,
        )
        .named("CopyArea")?;
        if let Some((x, y)) = cursor {
            self.draw_cursor(display, x, y)?;
        }
        // A fence triggered after the copy is signalled once the server
        // has flushed it to the GPU; the encoder then reads it whole.
        conn.sync_trigger_fence(self.fence).named("SyncTriggerFence")?;
        conn.sync_query_fence(self.fence)
            .named("SyncQueryFence")?
            .reply()
            .named("SyncQueryFence")?;
        conn.sync_reset_fence(self.fence).named("SyncResetFence")?;
        Ok(())
    }

    /// Draws the cursor in with its hot spot at `x`, `y`, fetching its
    /// image first when it changed.
    fn draw_cursor(&mut self, display: &Display, x: i16, y: i16) -> Result<(), XError> {
        if self.cursor_changed {
            self.cursor_changed = false;
            self.fetch_cursor(display)?;
        }
        let Some(cursor) = &self.cursor else {
            return Ok(());
        };
        let left = x.saturating_sub(i16::try_from(cursor.xhot).unwrap_or(i16::MAX));
        let top = y.saturating_sub(i16::try_from(cursor.yhot).unwrap_or(i16::MAX));
        display
            .conn
            .render_composite(
                PictOp::OVER,
                cursor.picture,
                NONE,
                self.target,
                0,
                0,
                0,
                0,
                left,
                top,
                cursor.width,
                cursor.height,
            )
            .named("RenderComposite")?;
        Ok(())
    }

    /// Fetches the cursor's image into a pixmap of its own, when it is
    /// another than the one held.
    fn fetch_cursor(&mut self, display: &Display) -> Result<(), XError> {
        let conn = &display.conn;
        let image = conn
            .xfixes_get_cursor_image()
            .named("XFixesGetCursorImage")?
            .reply()
            .named("XFixesGetCursorImage")?;
        if self
            .cursor
            .as_ref()
            .is_some_and(|cursor| cursor.serial == image.cursor_serial)
        {
            return Ok(());
        }
        if let Some(old) = self.cursor.take() {
            conn.render_free_picture(old.picture).named("RenderFreePicture")?;
            conn.free_pixmap(old.pixmap).named("FreePixmap")?;
        }
        if image.width == 0 || image.height == 0 {
            return Ok(());
        }
        let pixmap = conn.generate_id().named("CreatePixmap")?;
        conn.create_pixmap(32, pixmap, display.root, image.width, image.height)
            .named("CreatePixmap")?;
        let gc = conn.generate_id().named("CreateGC")?;
        conn.create_gc(gc, pixmap, &CreateGCAux::new()).named("CreateGC")?;
        // Premultiplied ARGB, one pixel to a 32-bit word in the server's
        // byte order.
        let server_order = conn.setup().image_byte_order;
        #[expect(
            clippy::little_endian_bytes,
            clippy::big_endian_bytes,
            reason = "the server reads the image in its own byte order"
        )]
        let bytes: Vec<u8> = image
            .cursor_image
            .iter()
            .flat_map(|pixel| {
                if server_order == ImageOrder::LSB_FIRST {
                    pixel.to_le_bytes()
                } else {
                    pixel.to_be_bytes()
                }
            })
            .collect();
        conn.put_image(
            ImageFormat::Z_PIXMAP,
            pixmap,
            gc,
            image.width,
            image.height,
            0,
            0,
            0,
            32,
            &bytes,
        )
        .named("PutImage")?;
        conn.free_gc(gc).named("FreeGC")?;
        let picture = conn.generate_id().named("RenderCreatePicture")?;
        conn.render_create_picture(picture, pixmap, display.alpha_format, &CreatePictureAux::new())
            .named("RenderCreatePicture")?;
        self.cursor = Some(Cursor {
            serial: image.cursor_serial,
            picture,
            pixmap,
            width: image.width,
            height: image.height,
            xhot: image.xhot,
            yhot: image.yhot,
        });
        Ok(())
    }

    /// Frees what the grab holds on the server.
    ///
    /// # Errors
    ///
    /// The server went away.
    pub(super) fn free(self, display: &Display) -> Result<(), XError> {
        let conn = &display.conn;
        if let Some(cursor) = self.cursor {
            conn.render_free_picture(cursor.picture).named("RenderFreePicture")?;
            conn.free_pixmap(cursor.pixmap).named("FreePixmap")?;
        }
        conn.sync_destroy_fence(self.fence).named("SyncDestroyFence")?;
        conn.render_free_picture(self.target).named("RenderFreePicture")?;
        conn.free_gc(self.gc).named("FreeGC")?;
        conn.free_pixmap(self.pixmap).named("FreePixmap")?;
        Ok(())
    }
}
