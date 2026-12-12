# Desktop polish on Linux: icon, single instance, window chrome

The Linux half of `2026-12-08-desktop-polish-design.md`, which did macOS.
Same three goals, built on what Linux desktops offer instead of a bundle.

## Goals

- The window shows the Loaf Chat icon and name in the dock, task switcher
  and launcher.
- Launching the app while it runs brings its window forward and starts no
  second copy.
- On desktops that draw title bars (KDE, GNOME), Loaf's screens run to the
  top edge, with minimise, maximise and close in an unpainted band across
  the top, in Loaf's theme. On compositors that draw no title bars (Hyprland, Niri,
  Umbriel), Loaf draws no controls either.

## Non-goals

| | Where it goes |
|---|---|
| Flatpak, AppImage, a system package | Releases |
| D-Bus activation (`DBusActivatable`) | When the app takes URLs or actions from the launcher |
| Controls folded into channel columns | The room list, when columns exist |

## Anti-goals

- A bar across the top. The band is unpainted, as on macOS.
- Controls on a tiling compositor. Its users close and move windows with
  keys; buttons there are clutter.

## Design

### Icon

The window's Wayland app id (X11 `WM_CLASS`) is `moe.loaf.chat`. The
compositor finds the icon through a desktop entry of the same name:

```
crates/loaf-desktop/linux/
├─ moe.loaf.chat.desktop   Name=Loaf Chat, Icon=moe.loaf.chat, Exec=@EXEC@
└─ moe.loaf.chat.png       512 × 512, from macos/AppIcon.icns
```

`mise run install-desktop-entry` builds the binary and installs the entry
into `~/.local/share/applications`, with `Exec` set to the built binary
(quoted), and the icon into `~/.local/share/icons/hicolor/512x512/apps`.
`mise run desktop` on Linux runs it, then the binary.

### Single instance

Before it opens a display connection, the app connects to a socket at
`$XDG_RUNTIME_DIR/moe.loaf.chat.sock` (the data folder when that's unset or
relative; the folder is created if it's missing). If something answers, a
copy is running: the connection is the whole message, and the new process
exits. If the connection is refused, the file is left from a copy that died:
the app removes it and binds. If there's no file, it binds. Any other error
leaves the file alone. Each later connection brings the window forward; if
accepting fails, the app stops listening and later launches start copies of
their own.

If the socket can't be claimed the app runs anyway, without single instance,
and logs why.

On Wayland, bringing a window forward needs a token from a recent user
input. gpui can't take the second launch's `XDG_ACTIVATION_TOKEN`, so it
asks for its own; KWin and Mutter then mark the window as wanting attention
rather than raising it. X11 raises it.

### Theme

Loaf's components wrap gpui-component's, so its widgets must wear Loaf's
theme. At startup the app registers Loaf's light and dark tokens as
gpui-component's two themes (`Theme::register`), and applies the one for
the current mode: background and text, borders, focus, links, the one red
as primary and danger, quiet controls, the scrollbar thumb. gpui-component
derives every other colour from those when it applies a theme (lists and
tables from the background, hover shades by blending), and applies the one
for the mode at each appearance change. Code keeps gpui-component's own
syntax colours for each mode.

### Window chrome

The window asks for client-side decorations. What the compositor grants,
and the desktop named in `XDG_CURRENT_DESKTOP`, `XDG_SESSION_DESKTOP` or
`DESKTOP_SESSION` (read the first time the chrome draws), decide what Loaf
draws:

| Situation | Loaf draws |
|---|---|
| Server-side granted (Hyprland; Niri with `prefer-no-csd`; KDE if it refuses) | nothing: the compositor's own bar, or none |
| A tiling window manager named in those variables (a list, Wayland and X11; a session file's path counts) | no title bar, whatever was granted |
| Client-side, fullscreen | nothing |
| Client-side, tiled on every side and not maximised (an unlisted tiler) | nothing |
| Client-side otherwise (KDE, GNOME, maximised included) | the title bar |

The title bar is gpui-component's `TitleBar`, wrapped as Loaf's
`WindowChrome`: unpainted, borderless and 44 px tall over the top of the
page. gpui-component handles the drag, double-click to maximise, the
right-click window menu, and the window buttons, which follow the desktop's
button layout and show only what the compositor supports. Their colours
come from the theme above, and their icons from gpui-component's assets,
which the app registers on both platforms (the spinner draws from them
too).

Where a listed tiler grants client-side decorations to a floating window,
Loaf draws no title bar, but the window keeps `window_border`'s shadow,
hairline and resize edges.

Known limits:

- With the buttons on the left, they draw in navy over the sign-in page's
  navy panel in light mode. gpui-component colours them from the theme's
  foreground, with no way to change it per window.
- The top 44 px take the title bar's gestures before the page sees them:
  anything later placed there moves the window when dragged.

Client-side windows get gpui-component's `window_border` (the shadow, the
resize edges and the hairline) from its `Root`, which wraps every window in
it. Under server-side decorations it adds nothing.

## Tests

- The chrome table above, as a function of decorations, maximised,
  fullscreen and the desktop; the desktop from `XDG_CURRENT_DESKTOP`.
- The chrome is 44 px tall; there's none under server-side decorations,
  and it shows under client-side ones.
- gpui-component's colours, derived ones included, take Loaf's tokens,
  light and dark.
- The socket: the first claim binds, a second claim finds it running, a
  stale file is replaced, a socket in a missing folder binds, one it can't
  reach is left alone, and a connection reaches the running copy.
- The socket's path from `XDG_RUNTIME_DIR`.
- A relaunch brings the window forward (the macOS test, now on both).
- The icon, the title bar on KDE and its absence on a tiler are checked by
  running the app. On KDE: the buttons render; drag, double-click,
  right-click menu; resize edges and shadow; half-tiled keeps the bar,
  fullscreen hides it; a left button layout in light mode; the close
  button's hover in the rounded corner; a relaunch marks the window.
