//! A monitor or a window, copied on the GPU into a pixmap the encoder
//! reads.

use loaf_codecs::{GpuRgbPicture, Size};
use x11rb::NONE;
use x11rb::connection::Connection as _;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::damage::{ConnectionExt as _, Damage, ReportLevel};
use x11rb::protocol::render::{Color, ConnectionExt as _, CreatePictureAux, PictOp, Pictformat, Picture};
use x11rb::protocol::sync::{ConnectionExt as _, Fence};
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConnectionExt as _, CreateGCAux, EventMask, ImageFormat, ImageOrder, MapState, Pixmap,
    Rectangle, SubwindowMode, Window,
};

use super::super::SoundSource;
use super::display::{DEPTH, Display, Named as _, XError, unless_lost};
use crate::platform::screen_capture::picks::{Monitor, SharedWindow};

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

/// A window being captured.
struct WindowArea {
    /// The window.
    window: SharedWindow,
    /// Its ancestor among the root's children, such as the window
    /// manager's frame around it; the window itself when it has none.
    frame: Window,
    /// Whether it is on screen, so it has a picture.
    viewable: bool,
    /// Whether it was closed; its last picture stays in the pixmap.
    gone: bool,
    /// The process its app runs as, when it says.
    pid: Option<u32>,
}

/// What a grab captures.
#[derive(Clone, Debug)]
pub(super) enum Source {
    /// A monitor.
    Monitor(Monitor),
    /// A window.
    Window(SharedWindow),
}

/// What a grab copies.
enum Area {
    /// A monitor's part of the screen.
    Monitor(Monitor),
    /// A window's own picture, whatever covers it.
    Window(WindowArea),
}

/// A monitor or a window being captured.
pub(super) struct Grab {
    /// What is copied.
    area: Area,
    /// The size copied.
    size: (u16, u16),
    /// What is copied, as RENDER reads it.
    source: Picture,
    /// Reports changes to what is copied.
    damage: Damage,
    /// The pixmap it is copied into.
    pixmap: Pixmap,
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
    /// Starts capturing `target`.
    ///
    /// # Errors
    ///
    /// The server refused a request, such as for a window that is gone,
    /// or went away.
    pub(super) fn new(display: &Display, target: Source) -> Result<Self, XError> {
        let conn = &display.conn;
        let (area, size, drawable, format, sized_by) = match target {
            Source::Monitor(monitor) => {
                let size = (monitor.width, monitor.height);
                (
                    Area::Monitor(monitor),
                    size,
                    display.root,
                    display.opaque_format,
                    "RRGetMonitors",
                )
            }
            Source::Window(window) => {
                let (area, size, format) = open_window(display, window)?;
                let id = area.window.id;
                (Area::Window(area), size, id, format, "GetGeometry")
            }
        };
        let picture_size = Size::new(u32::from(size.0), u32::from(size.1)).ok_or(XError::Unexpected {
            request: sized_by,
            text: "what is shared has an empty side".to_owned(),
        })?;
        let source = conn.generate_id().named("RenderCreatePicture")?;
        conn.render_create_picture(
            source,
            drawable,
            format,
            &CreatePictureAux::new().subwindowmode(SubwindowMode::INCLUDE_INFERIORS),
        )
        .named("RenderCreatePicture")?
        .check()
        .named("RenderCreatePicture")?;
        let damage = conn.generate_id().named("DamageCreate")?;
        conn.damage_create(damage, drawable, ReportLevel::NON_EMPTY)
            .named("DamageCreate")?
            .check()
            .named("DamageCreate")?;
        let pixmap = conn.generate_id().named("CreatePixmap")?;
        conn.create_pixmap(DEPTH, pixmap, display.root, size.0, size.1)
            .named("CreatePixmap")?;
        let target = conn.generate_id().named("RenderCreatePicture")?;
        conn.render_create_picture(target, pixmap, display.opaque_format, &CreatePictureAux::new())
            .named("RenderCreatePicture")?;
        // A window shared while it is off screen shows black until it is
        // back.
        conn.render_fill_rectangles(
            PictOp::SRC,
            target,
            Color {
                red: 0,
                green: 0,
                blue: 0,
                alpha: u16::MAX,
            },
            &[Rectangle {
                x: 0,
                y: 0,
                width: size.0,
                height: size.1,
            }],
        )
        .named("RenderFillRectangles")?;
        let fence = conn.generate_id().named("SyncCreateFence")?;
        conn.sync_create_fence(pixmap, fence, false).named("SyncCreateFence")?;
        let picture = display.export(pixmap, picture_size)?;
        Ok(Self {
            area,
            size,
            source,
            damage,
            pixmap,
            target,
            fence,
            picture,
            cursor: None,
            cursor_changed: true,
        })
    }

    /// What is shared.
    pub(super) fn source(&self) -> Source {
        match &self.area {
            Area::Monitor(monitor) => Source::Monitor(monitor.clone()),
            Area::Window(area) => Source::Window(area.window.clone()),
        }
    }

    /// Notes that the window shared was closed: nothing is copied from
    /// here on, and its last picture stays.
    pub(super) const fn let_window_go(&mut self) {
        if let Area::Window(area) = &mut self.area {
            area.viewable = false;
            area.gone = true;
        }
    }

    /// The monitor shared; `None` for a window.
    pub(super) const fn monitor(&self) -> Option<&Monitor> {
        match &self.area {
            Area::Monitor(monitor) => Some(monitor),
            Area::Window(_) => None,
        }
    }

    /// Whose sound goes with it: a window's app's, or every app's for a
    /// monitor or a window that doesn't say its process.
    pub(super) fn sound_source(&self) -> SoundSource {
        match &self.area {
            Area::Monitor(_) => SoundSource::Apps,
            Area::Window(area) => area.pid.map_or(SoundSource::Apps, SoundSource::Process),
        }
    }

    /// The window shared and its frame; `None` for a monitor.
    pub(super) const fn window(&self) -> Option<(Window, Window)> {
        match &self.area {
            Area::Monitor(_) => None,
            Area::Window(area) => Some((area.window.id, area.frame)),
        }
    }

    /// What is shared, by its name: a monitor's output or a window's
    /// title.
    pub(super) fn name(&self) -> &str {
        match &self.area {
            Area::Monitor(monitor) => &monitor.output,
            Area::Window(area) => &area.window.title,
        }
    }

    /// Where damage to what is copied counts, in its drawable's pixels.
    pub(super) const fn area(&self) -> Rectangle {
        let (x, y) = match &self.area {
            Area::Monitor(monitor) => (monitor.x, monitor.y),
            Area::Window(_) => (0, 0),
        };
        Rectangle {
            x,
            y,
            width: self.size.0,
            height: self.size.1,
        }
    }

    /// The size copied.
    pub(super) const fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Reports changes to what is copied.
    pub(super) const fn damage(&self) -> Damage {
        self.damage
    }

    /// Whether what is shared is on screen, so it has a picture.
    pub(super) const fn viewable(&self) -> bool {
        match &self.area {
            Area::Monitor(_) => true,
            Area::Window(area) => area.viewable,
        }
    }

    /// Asks the server whether the window shared is on screen now.
    ///
    /// # Errors
    ///
    /// The server refused to say, such as for a window that is gone.
    pub(super) fn check_viewable(&mut self, display: &Display) -> Result<(), XError> {
        if let Area::Window(area) = &mut self.area
            && !area.gone
        {
            area.viewable = is_viewable(display, area.window.id)?;
        }
        Ok(())
    }

    /// The picture the encoder reads.
    pub(super) const fn picture(&self) -> &GpuRgbPicture {
        &self.picture
    }

    /// Notes that the cursor's image changed.
    pub(super) const fn cursor_changed(&mut self) {
        self.cursor_changed = true;
    }

    /// Where the cursor is now drawn in the picture; `None` when it isn't
    /// over what is shared.
    ///
    /// # Errors
    ///
    /// The server refused to say where the pointer is.
    pub(super) fn cursor_spot(&self, display: &Display) -> Result<CursorSpot, XError> {
        let (over, left, top) = match &self.area {
            Area::Monitor(monitor) => (display.root, monitor.x, monitor.y),
            // A window that was closed has no pointer over it.
            Area::Window(area) if area.gone => return Ok(None),
            Area::Window(area) => (area.window.id, 0, 0),
        };
        let pointer = display
            .conn
            .query_pointer(over)
            .named("QueryPointer")?
            .reply()
            .named("QueryPointer")?;
        if !pointer.same_screen {
            return Ok(None);
        }
        let (Some(x), Some(y)) = (pointer.win_x.checked_sub(left), pointer.win_y.checked_sub(top)) else {
            return Ok(None);
        };
        let inside = u16::try_from(x).is_ok_and(|x| x < self.size.0) && u16::try_from(y).is_ok_and(|y| y < self.size.1);
        Ok(inside.then_some((x, y)))
    }

    /// Copies what is shared into the pixmap, with the cursor drawn in at
    /// `cursor` when it is over it, and waits until the copy is done.
    ///
    /// # Errors
    ///
    /// The server refused a request, or went away.
    pub(super) fn take(&mut self, display: &Display, cursor: CursorSpot) -> Result<(), XError> {
        let conn = &display.conn;
        let (left, top) = match &self.area {
            Area::Monitor(monitor) => (monitor.x, monitor.y),
            Area::Window(_) => (0, 0),
        };
        conn.render_composite(
            PictOp::SRC,
            self.source,
            NONE,
            self.target,
            left,
            top,
            0,
            0,
            0,
            0,
            self.size.0,
            self.size.1,
        )
        .named("RenderComposite")?;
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

    /// Frees what the grab holds on the server. What belongs to a shared
    /// window that is gone went with it.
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
        conn.free_pixmap(self.pixmap).named("FreePixmap")?;
        let window_requests = [
            conn.render_free_picture(self.source)
                .named("RenderFreePicture")?
                .check(),
            conn.damage_destroy(self.damage).named("DamageDestroy")?.check(),
        ];
        let mut let_go = Vec::new();
        if let Area::Window(area) = &self.area {
            let_go.push(
                conn.composite_unredirect_window(area.window.id, Redirect::AUTOMATIC)
                    .named("CompositeUnredirectWindow")?
                    .check(),
            );
            // Its changes, and its frame's, are no longer reported.
            for watched in [area.window.id, area.frame] {
                let_go.push(
                    conn.change_window_attributes(
                        watched,
                        &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
                    )
                    .named("ChangeWindowAttributes")?
                    .check(),
                );
            }
        }
        for done in window_requests.into_iter().chain(let_go) {
            unless_lost(done.named("FreeWindow"))?;
        }
        Ok(())
    }
}

/// Starts watching `window` for its picture: redirected, so its picture is
/// kept whatever covers it, and its and its frame's changes reported.
fn open_window(display: &Display, window: SharedWindow) -> Result<(WindowArea, (u16, u16), Pictformat), XError> {
    let conn = &display.conn;
    let id = window.id;
    let attributes = conn
        .get_window_attributes(id)
        .named("GetWindowAttributes")?
        .reply()
        .named("GetWindowAttributes")?;
    let geometry = conn
        .get_geometry(id)
        .named("GetGeometry")?
        .reply()
        .named("GetGeometry")?;
    let format = *display
        .visual_formats
        .get(&attributes.visual)
        .ok_or_else(|| XError::Unexpected {
            request: "RenderQueryPictFormats",
            text: format!("no picture format for the window's visual {:#x}", attributes.visual),
        })?;
    let frame = frame_of(display, id)?;
    let pid = super::windows::pid_of(display, id)?;
    conn.composite_redirect_window(id, Redirect::AUTOMATIC)
        .named("CompositeRedirectWindow")?
        .check()
        .named("CompositeRedirectWindow")?;
    for watched in [id, frame] {
        conn.change_window_attributes(
            watched,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        )
        .named("ChangeWindowAttributes")?
        .check()
        .named("ChangeWindowAttributes")?;
    }
    let area = WindowArea {
        window,
        frame,
        viewable: attributes.map_state == MapState::VIEWABLE,
        gone: false,
        pid,
    };
    Ok((area, (geometry.width, geometry.height), format))
}

/// `window`'s ancestor among the root's children; `window` itself when it
/// is one.
fn frame_of(display: &Display, window: Window) -> Result<Window, XError> {
    let mut current = window;
    loop {
        let tree = display
            .conn
            .query_tree(current)
            .named("QueryTree")?
            .reply()
            .named("QueryTree")?;
        if tree.parent == display.root || tree.parent == NONE {
            return Ok(current);
        }
        current = tree.parent;
    }
}

/// Whether `window` is on screen.
fn is_viewable(display: &Display, window: Window) -> Result<bool, XError> {
    Ok(display
        .conn
        .get_window_attributes(window)
        .named("GetWindowAttributes")?
        .reply()
        .named("GetWindowAttributes")?
        .map_state
        == MapState::VIEWABLE)
}
