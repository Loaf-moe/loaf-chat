//! A connection to the X server, with what the capture needs of it.

use core::fmt;
use std::collections::HashMap;
use std::fs;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::path::{Path, PathBuf};

use loaf_codecs::{GpuPlane, GpuRgbPicture, RgbLayout, Size};
use loaf_core::calls::{ShareError, ShareStep};
use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::errors::{ConnectError, ConnectionError, ReplyError, ReplyOrIdError};
use x11rb::protocol::composite::ConnectionExt as _;
use x11rb::protocol::damage::ConnectionExt as _;
use x11rb::protocol::dri3::ConnectionExt as _;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::render::{self, ConnectionExt as _, PictType, Pictformat, QueryPictFormatsReply};
use x11rb::protocol::sync::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, Pixmap, Visualid, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::x11_utils::X11Error;
use x11rb::{protocol, protocol::damage, protocol::sync, protocol::xfixes, protocol::xinput};

use crate::platform::screen_capture::picks::Monitor;

/// The render node of the DRM device `device` is open on: the device
/// itself when it is one, else the render node beside its card node.
fn render_node_of(device: &OwnedFd) -> Option<PathBuf> {
    let path = fs::read_link(format!("/proc/self/fd/{}", device.as_raw_fd())).ok()?;
    let name = path.file_name()?.to_str()?;
    if name.starts_with("renderD") {
        return Some(path);
    }
    fs::read_dir(Path::new("/sys/class/drm").join(name).join("device/drm"))
        .ok()?
        .filter_map(Result::ok)
        .find_map(|entry| {
            let node = entry.file_name().into_string().ok()?;
            node.starts_with("renderD").then(|| Path::new("/dev/dri").join(node))
        })
}

/// The depth of the pictures the capture takes: 8 bits of red, green and
/// blue in a 32-bit pixel.
pub(super) const DEPTH: u8 = 24;

/// The X server refused a request, or went away.
#[derive(Debug)]
pub(super) enum XError {
    /// The connection was lost.
    Lost,
    /// The server answered `request` with an error.
    Refused {
        /// The request, such as `CopyArea`.
        request: &'static str,
        /// The X error's code.
        code: u8,
        /// The X error's kind.
        text: String,
    },
    /// The server's answer to `request` isn't one the capture takes, or
    /// the request couldn't be made.
    Unexpected {
        /// The request.
        request: &'static str,
        /// What is wrong with the answer.
        text: String,
    },
}

impl XError {
    /// The capture failed with this at `step`.
    pub(super) fn at(self, step: ShareStep) -> ShareError {
        match self {
            Self::Lost => ShareError::CaptureLost,
            Self::Refused { request, code, text } => ShareError::Failed {
                step,
                domain: format!("X11 {request}"),
                code: i64::from(code),
                text,
            },
            Self::Unexpected { request, text } => ShareError::Failed {
                step,
                domain: format!("X11 {request}"),
                code: 0,
                text,
            },
        }
    }
}

/// What can go wrong with a request, before it is named.
pub(super) enum RequestError {
    /// The connection was lost.
    Lost,
    /// The server answered with this error.
    Refused(X11Error),
    /// The request couldn't be made, for this reason.
    Unmade(String),
}

impl From<ConnectionError> for RequestError {
    fn from(error: ConnectionError) -> Self {
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "only a broken socket means the server went away; every other kind, those to come too, keeps its text"
        )]
        match error {
            ConnectionError::IoError(_) => Self::Lost,
            other => Self::Unmade(other.to_string()),
        }
    }
}

impl From<ReplyError> for RequestError {
    fn from(error: ReplyError) -> Self {
        match error {
            ReplyError::ConnectionError(error) => error.into(),
            ReplyError::X11Error(error) => Self::Refused(error),
        }
    }
}

impl From<ReplyOrIdError> for RequestError {
    fn from(error: ReplyOrIdError) -> Self {
        match error {
            ReplyOrIdError::ConnectionError(error) => error.into(),
            ReplyOrIdError::IdsExhausted => Self::Unmade("the connection ran out of ids".to_owned()),
            ReplyOrIdError::X11Error(error) => Self::Refused(error),
        }
    }
}

/// Names the request a result is the answer to.
pub(super) trait Named<T> {
    /// The result, its error naming `request`.
    fn named(self, request: &'static str) -> Result<T, XError>;
}

impl<T, E: Into<RequestError>> Named<T> for Result<T, E> {
    fn named(self, request: &'static str) -> Result<T, XError> {
        self.map_err(|error| match error.into() {
            RequestError::Lost => XError::Lost,
            RequestError::Refused(error) => XError::refused(request, &error),
            RequestError::Unmade(text) => XError::Unexpected { request, text },
        })
    }
}

/// The picture format of each visual in `formats`, by the visual's id.
fn visual_formats(formats: &QueryPictFormatsReply) -> HashMap<Visualid, Pictformat> {
    formats
        .screens
        .iter()
        .flat_map(|screen| &screen.depths)
        .flat_map(|depth| &depth.visuals)
        .map(|visual| (visual.visual, visual.format))
        .collect()
}

/// `result`'s value; `None` when the server refused the request, such as
/// for a window that is gone.
///
/// # Errors
///
/// The server went away.
pub(super) fn unless_lost<T>(result: Result<T, XError>) -> Result<Option<T>, XError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(XError::Lost) => Err(XError::Lost),
        Err(
            XError::Refused {
                request: _,
                code: _,
                text: _,
            }
            | XError::Unexpected { request: _, text: _ },
        ) => Ok(None),
    }
}

impl fmt::Display for XError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lost => f.write_str("the connection to the X server was lost"),
            Self::Refused { request, code, text } => write!(f, "X11 {request} error {code}: {text}"),
            Self::Unexpected { request, text } => write!(f, "X11 {request}: {text}"),
        }
    }
}

impl XError {
    /// The server's `error`, answering `request` unless it names its own.
    pub(super) fn refused(request: &'static str, error: &X11Error) -> Self {
        Self::Refused {
            request: error.request_name.unwrap_or(request),
            code: error.error_code,
            text: format!("{:?}", error.error_kind),
        }
    }
}

/// Why the X server can't be captured.
#[derive(Debug)]
pub(super) enum NotOpened {
    /// There is no X server, or it is `XWayland`.
    NoX11Session,
    /// The server lacks this extension.
    Missing(&'static str),
    /// The server names no GPU with a render node.
    NoGpu,
    /// The server refused a request, or went away.
    Refused(XError),
}

impl From<XError> for NotOpened {
    fn from(error: XError) -> Self {
        Self::Refused(error)
    }
}

x11rb::atom_manager! {
    /// The atoms the capture reads windows' properties by.
    pub Atoms: AtomsCookie {
        _NET_CLIENT_LIST,
        _NET_ACTIVE_WINDOW,
        _NET_WM_PID,
        _NET_WM_NAME,
        _NET_WM_ICON,
        _NET_WM_DESKTOP,
        _NET_DESKTOP_NAMES,
        UTF8_STRING,
    }
}

/// The extensions the capture uses, by their X names.
const EXTENSIONS: [&str; 8] = [
    protocol::composite::X11_EXTENSION_NAME,
    protocol::dri3::X11_EXTENSION_NAME,
    sync::X11_EXTENSION_NAME,
    damage::X11_EXTENSION_NAME,
    xfixes::X11_EXTENSION_NAME,
    render::X11_EXTENSION_NAME,
    protocol::randr::X11_EXTENSION_NAME,
    xinput::X11_EXTENSION_NAME,
];

/// A connection to the X server.
pub(super) struct Display {
    /// The connection.
    pub conn: RustConnection,
    /// The root window, which holds every monitor.
    pub root: Window,
    /// The picture format of a pixmap of [`DEPTH`].
    pub opaque_format: Pictformat,
    /// The picture format of a pixmap with alpha, as cursors are.
    pub alpha_format: Pictformat,
    /// The picture format of each visual, by the visual's id.
    pub visual_formats: HashMap<Visualid, Pictformat>,
    /// The atoms of the properties windows are read by.
    pub atoms: Atoms,
    /// The render node of the GPU the server draws with, which holds the
    /// buffers it hands over.
    pub render_node: PathBuf,
}

impl Display {
    /// Connects to the X server `DISPLAY` names.
    ///
    /// # Errors
    ///
    /// Why the server can't be captured.
    pub(super) fn open() -> Result<Self, NotOpened> {
        // Whatever stops the connection, there is no X server to capture.
        let (conn, screen) = x11rb::connect(None).map_err(|_unconnected: ConnectError| NotOpened::NoX11Session)?;
        if conn
            .extension_information("XWAYLAND")
            .named("QueryExtension")?
            .is_some()
        {
            return Err(NotOpened::NoX11Session);
        }
        for name in EXTENSIONS {
            if conn.extension_information(name).named("QueryExtension")?.is_none() {
                return Err(NotOpened::Missing(name));
            }
        }
        let (root, root_depth) = conn
            .setup()
            .roots
            .get(screen)
            .map(|root| (root.root, root.root_depth))
            .ok_or(XError::Unexpected {
                request: "Setup",
                text: format!("it has no screen {screen}"),
            })?;
        if root_depth != DEPTH {
            return Err(XError::Unexpected {
                request: "Setup",
                text: format!("its screen is {root_depth} bits deep, and only {DEPTH} is captured"),
            }
            .into());
        }
        conn.composite_query_version(0, 4)
            .named("CompositeQueryVersion")?
            .reply()
            .named("CompositeQueryVersion")?;
        conn.dri3_query_version(1, 0)
            .named("DRI3QueryVersion")?
            .reply()
            .named("DRI3QueryVersion")?;
        conn.sync_initialize(3, 1)
            .named("SyncInitialize")?
            .reply()
            .named("SyncInitialize")?;
        conn.damage_query_version(1, 1)
            .named("DamageQueryVersion")?
            .reply()
            .named("DamageQueryVersion")?;
        conn.xfixes_query_version(5, 0)
            .named("XFixesQueryVersion")?
            .reply()
            .named("XFixesQueryVersion")?;
        conn.randr_query_version(1, 5)
            .named("RRQueryVersion")?
            .reply()
            .named("RRQueryVersion")?;
        conn.xinput_xi_query_version(2, 0)
            .named("XIQueryVersion")?
            .reply()
            .named("XIQueryVersion")?;
        let formats = conn
            .render_query_pict_formats()
            .named("RenderQueryPictFormats")?
            .reply()
            .named("RenderQueryPictFormats")?;
        let format = |depth: u8, alpha: u16| {
            formats
                .formats
                .iter()
                .find(|format| {
                    format.type_ == PictType::DIRECT
                        && format.depth == depth
                        && format.direct.alpha_mask == alpha
                        && format.direct.red_shift == 16
                        && format.direct.green_shift == 8
                        && format.direct.blue_shift == 0
                })
                .map(|format| format.id)
                .ok_or(XError::Unexpected {
                    request: "RenderQueryPictFormats",
                    text: format!("it has no {depth}-bit RGB format"),
                })
        };
        // DRI3 names the device by a file it opens for the client.
        let device = conn
            .dri3_open(root, 0)
            .named("DRI3Open")?
            .reply()
            .map_err(|_refused| NotOpened::NoGpu)?
            .device_fd;
        let render_node = render_node_of(&device).ok_or(NotOpened::NoGpu)?;
        let visual_formats = visual_formats(&formats);
        let atoms = Atoms::new(&conn).named("InternAtom")?.reply().named("InternAtom")?;
        Ok(Self {
            opaque_format: format(DEPTH, 0)?,
            render_node,
            alpha_format: format(32, 0xff)?,
            visual_formats,
            atoms,
            conn,
            root,
        })
    }

    /// The monitors on the screen.
    ///
    /// # Errors
    ///
    /// The server refused to list them, or went away.
    pub(super) fn monitors(&self) -> Result<Vec<Monitor>, XError> {
        let listed = self
            .conn
            .randr_get_monitors(self.root, true)
            .named("RRGetMonitors")?
            .reply()
            .named("RRGetMonitors")?;
        let mut monitors = Vec::with_capacity(listed.monitors.len());
        for monitor in listed.monitors {
            let name = self
                .conn
                .get_atom_name(monitor.name)
                .named("GetAtomName")?
                .reply()
                .named("GetAtomName")?;
            monitors.push(Monitor {
                output: String::from_utf8_lossy(&name.name).into_owned(),
                x: monitor.x,
                y: monitor.y,
                width: monitor.width,
                height: monitor.height,
            });
        }
        Ok(monitors)
    }

    /// `pixmap`, `size` pixels of [`DEPTH`], as a picture in its GPU
    /// buffer.
    ///
    /// # Errors
    ///
    /// The server refused to hand the buffer over, or handed over one the
    /// encoder doesn't read.
    pub(super) fn export(&self, pixmap: Pixmap, size: Size) -> Result<GpuRgbPicture, XError> {
        let exported = self
            .conn
            .dri3_buffers_from_pixmap(pixmap)
            .named("DRI3BuffersFromPixmap")?
            .reply()
            .named("DRI3BuffersFromPixmap")?;
        let unexpected = |text: String| XError::Unexpected {
            request: "DRI3BuffersFromPixmap",
            text,
        };
        if exported.depth != DEPTH || exported.bpp != 32 {
            return Err(unexpected(format!(
                "the buffer is {} bits deep in {}-bit pixels",
                exported.depth, exported.bpp
            )));
        }
        let (Some(&offset), Some(&pitch), Some(fd)) = (
            exported.offsets.first(),
            exported.strides.first(),
            exported.buffers.into_iter().next(),
        ) else {
            return Err(unexpected("it handed over no buffer".to_owned()));
        };
        GpuRgbPicture::new(
            fd,
            size,
            RgbLayout::Xrgb8888,
            exported.modifier,
            GpuPlane { offset, pitch },
        )
        .map_err(|error| unexpected(error.to_string()))
    }
}
