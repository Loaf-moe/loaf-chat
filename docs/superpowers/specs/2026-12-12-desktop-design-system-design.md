# Desktop: the Loaf design system

The Rust desktop app moves onto the Loaf design system: Matcha tokens in light
and dark, every design-system component in the UI kit ready for use, and the
sign-in screens matching the wires.

Basecamp: [Rust rewrite: Loaf design system on desktop](https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10600943856).

## Why

The desktop app still wears the navy and red palette, and its sign-in screens
predate the design system: "Sign *in*" display headings, underlined links, an
error note above the form. The channel list is next, and it should be built
from finished components, not from a kit that is about to change.

## Sources

The Loaf Design System session maintains the design system; this work reads it.
The wires are ours.

- The design system: <https://claude.ai/artifact/VLqWvdRRxLSKTmU7Gy7Bkx>.
  `project/README.md`, `project/tokens.json`, `project/motion.md`,
  `project/voice.md` and each `project/components/*/README.md`.
- The wires: the Sign in page of <https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf>.

## Goals

- Every colour, type style, space, radius, shadow, size, opacity and motion
  value comes from the design system's `tokens.json`, in both themes.
- The UI kit has the design system's components, drawn by us on GPUI, each
  with every variant, size and state its page lists.
- Every sign-in screen matches its wire. The four screens added to the wires
  on 2026-12-12 (looking for the server, no way in, app couldn't start,
  signed in) match theirs.
- Motion matches the design system, with the one exception below.

## Non-goals

| | Where it goes |
|---|---|
| The channel list, first sync, the loading loaf | The channel list work, which uses this kit |
| Sheets, dialogs, menus, toasts | The first screen that shows one |
| A gallery or storybook app | Not planned; the kit's tests render every component |
| Changing the design system | The Loaf Design System session |

## Anti-goals

- Feature code that reads a token, sets a font, size, colour or radius, or
  uses gpui-component directly. Features lay out kit components.
- A looping spinner. The design system's only loop is the loading loaf.
- Emoji or loaf jokes in errors. The voice rules apply to every string.

## Approaches

**Components: ours on GPUI, or wrappers around gpui-component.**
The rule: feature work uses Loaf components only, and Loaf components build
on gpui-component where it makes sense. For this kit, gpui-component's
checkbox, switch, tabs, avatar and badge each have their own geometry and
motion to fight, so Chris chose to draw those ourselves with GPUI primitives.
The kit builds on gpui-component for text editing inside Input, icons, the
icon button's tooltip, the Linux title bar, and `Root`'s window border.

**Tokens: Rust values checked by a test, a build script, or runtime JSON.**
A build script guarantees no drift but adds a build step and generated code
that is harder to read; runtime JSON turns a bad file into a startup failure
and every lookup into a string. Chosen (my call, stated to Chris and not
objected to): hand-written Rust values plus a unit test that reads a vendored
copy of `tokens.json` and fails on any token that differs or is missing.

**Press animation.** GPUI can scale an SVG but not a filled box. Chris chose
the full match (below) over 1px-down only or a stock curve.

**Page to page.** The design system reveals a new page through a circle
growing from the bottom-right corner. GPUI clips only to rectangles and can't
draw a page off screen, so the circle can't be built without patching GPUI's
renderers. Chris chose a cross-fade for now; the circle comes with the GPUI
patch that letter spacing and voice chat also need (Basecamp card "Rust
rewrite: page rise transition in GPUI").

## Design

### Tokens

The tokens go into the existing theme system, `ui/theme.rs`, reshaped around
Chris's definition: **every theme is a set of colour schemes, a light and a
dark variant.**

- `Scheme`: one variant. Its fields are the design system's colour tokens
  (`bg`, `surface`, `surface_sunken`, `surface_ink`, `ink`, `ink_body`,
  `accent`, `selection`, …) and its shadows. Components read the current
  `Scheme`.
- `Theme`: a name and its `light` and `dark` schemes. Matcha is the first and
  the default, `Theme::MATCHA`, its schemes from `tokens.json`'s `light` and
  `dark` values.
- The chosen theme is a global; applying an appearance sets the current
  `Scheme` to that theme's light or dark variant. Only Matcha exists, so
  settings pick no theme, only light or dark.

Tokens that are the same in every theme and variant (spacing, radii, sizes,
opacity, durations, curves) are constants in the same module (`SPACE_4`,
`RADIUS_LG`, `CONTROL_MD`, `DURATION_RISE`, …). Names follow the design
system's, with `-` becoming `_`. The illustration ramps (`forest-*`,
`terracotta-*`, `cream-*`) are left out: the design system reserves them for
marketing.

`crates/loaf-desktop/design/tokens.json` is a copy of the design system's
file. A unit test parses it (serde_json as a dev-dependency) and asserts every
colour, shadow, length, opacity and type style in it, outside the
illustration ramps, has a Rust value equal to it. Updating the design system
means dropping in the new file and fixing what the test names.

The settings page picks the appearance: light, dark, or the system's.
`startup.rs` applies the chosen theme's variant for it on open, whenever the
settings change, and, for the system's, whenever the system switches. Until
one is picked the app wears the system's where the platform reports it, and
light where it doesn't. macOS always reports it. Linux reports it only in a
build with the `portal` feature, through xdg-desktop-portal's settings: the
window opens without waiting, wearing the scheme the portal reported last
launch (cached in `$XDG_CACHE_HOME/moe.loaf.chat/system.json`), and follows
the portal live once it answers. The page offers the system's only where
it's reported. Picked where it isn't, the app wears light, and the page says
why: no portal support in the build, or no portal answering.

The page also picks motion: full, reduced, or the system's, by the same
rules. Full or reduced takes GPUI's reduced-motion flag over through
gpui-component's `set_reduce_motion_preference`, so no system reading
changes it. The system's hands the flag back to gpui-component's own
reader, but only where the system reports; elsewhere the app takes the flag
over as full, so a build without portal support never lets the portal
decide.

`Theme::register` keeps its job: the chosen theme's two schemes become
gpui-component's light and dark `ThemeConfig`s, named for the theme ("Loaf
Matcha light", "Loaf Matcha dark"), so the Input's text editing, the title bar and
scrollbars wear them. `selection`, `on-selection` and an `accent` caret go in
there too.

### Type

A `TextStyle` enum with the design system's thirteen styles (`DisplayXl`
… `Eyebrow`). Each sets family, size, weight and line height in one call.
Letter spacing (display and title -0.02em, eyebrow +0.08em) is not drawn:
GPUI text has no letter-spacing setting. It comes with a patch to GPUI's
text style, made alongside the GPUI patch voice chat needs (Basecamp card
"Rust rewrite: letter spacing in GPUI text"). A `Text` component takes a style, a tone (`ink`, `ink-body`,
`ink-muted`, `on-ink`, `danger` …) and the words. `SelectableText` takes an
id, a style, a tone and the words, and can be selected and copied; it goes
anywhere `Text` goes. It is gpui-base's `SelectableText`, which the window's
root already supports with selection and copy. Banner titles and bodies, field
errors and the start failure's reason use it, so errors can be quoted. Lora,
Outfit and IBM Plex Mono are already embedded.

### Motion

`ui/motion.rs` holds the four curves as cubic-bézier easing functions for
GPUI's animation helper, and the durations. It is the one module allowed
float arithmetic (an `#[expect]` with its reason), since the curves and the
rise geometry are float maths.

- **The rise.** A control's fill is drawn by us with `canvas` and
  `paint_path`: the circle centred on the bottom-right corner, intersected
  with the control's rounded outline (both convex polygons, clipped each
  frame). Rising takes `duration-rise` on `ease-rise`; sinking
  `duration-base` on `ease-in`. Text and icon colour change in place over the
  same time; edges over `duration-quick`. It applies where the design system
  says: button and icon-button hover, checkbox and switch track on, the
  selected tab, selected and hovered rows.
- **Press.** Buttons and interactive cards move down 1px and their fill draws
  inset to 0.985 of the box over `duration-quick` on `ease-out`; the shadow
  drops. The label stays its size: at 0.985 the difference is invisible.
  Icon buttons spring to 0.9 on `ease-spring`: the circle insets and the icon
  SVG scales for real.
- **Switch knob** slides over `duration-base` on `ease-spring` while the
  accent rises across the track. **Interactive cards** lift 2px and deepen to
  `shadow-lg` over `duration-base` on hover.
- **Arriving and leaving.** Banners fade in while rising `space-2` over
  `duration-rise` on `ease-rise`, and fade out over `duration-base` on
  `ease-in`. A banner that comes and goes on one page sits in a
  `BannerSlot`, which remembers the last banner and keeps drawing it while
  it fades; an empty slot takes no room. With reduced motion it goes at once.
- **Page to page.** The incoming page fades in over `duration-quick`. GPUI
  can't keep the old page as a picture, so the old page is not drawn under
  it; the fade is from the window background. On sign-in this is each change
  of step.
- **Reduced motion.** GPUI's `App::set_reduce_motion` turns its animations
  into their end state. Unless the settings page picks otherwise,
  gpui-component reads the OS setting at start and as it changes: macOS's
  accessibility "reduce motion", read again each time the window becomes
  active, and on Linux xdg-desktop-portal's `reduced-motion`. Under it the rise becomes a cross-fade in place over
  `duration-quick`, presses don't scale, the knob changes sides without
  sliding, and arrivals only fade.

### Components

Each is a `RenderOnce` (or a small entity where it keeps hover or press
state) in `ui/`, named for the design system's component. The consumer
provides what its page's last line lists, and nothing else.

| Component | What it covers | GPUI notes |
|---|---|---|
| Button | primary, secondary, outline, ghost, danger; sm, md, lg; leading icon; disabled; busy label | Rise on hover, press inset |
| IconButton | ghost, outline, solid, accent, danger; sm, md, lg; active; disabled; tooltip label | Spring press scales the SVG |
| Input | label, value, placeholder, hint, error with alert icon, leading icon; sm, md, lg; disabled | Our frame and states around gpui-component's text editing |
| Banner | info, success, warning, danger; title, body, icon, dismiss when safe | Arrives and leaves |
| Badge | neutral, accent, ink, success, warning, danger; md, sm; person-status dot; Count with 99+ | |
| Avatar | person (round) or room (28% radius); 24 to 72; image or initials from the id's colour pair (a name without letters shows its first emoji, whole), lowercase on a room, one initial at 24; presence dot | Image through GPUI's `img` |
| Card | no, small, default, large padding; elevated; interactive; accent bar | Lift and press |
| Checkbox | label, checked, disabled; whole row is the target | Accent rises in |
| Switch | label, on, disabled | Knob springs, track rises |
| Tabs | 2 to 5 labels, selected, optional Count | Selected pill rises in |
| Logo | lockup, mark, wordmark, app icon, single ink; second word; size | Cat SVG from the design system's Logo (the Dart app's artwork) |
| Heading | display style with one emphasised italic accent word | `accent-on-ink` on ink panels |
| ListRow | name; leading icon, 24px avatar or nothing; highlighted, selected, nested, muted, focused; trailing control; section header (`ListSection`), closer to the top when first | Fill changes at once; the focus ring is an inset shadow |
| RowList | sections and rows from a `RowListState` entity; selection by row key, kept across updates; up and down move a highlight, skipping sections and rows that can't be picked, and Enter opens the row it is at as a click does | gpui-component's `v_virtual_list` and scrollbar, and the up, down and Enter keys it binds in its `List` context |
| SpaceRail | Home icon button, divider, one 40px room avatar per space; current marker; tooltip names | |
| CallSection | the call's channel; joining or joined; encrypted; the leave action | |
| Progress | arrived of expected; 0 of 0 is empty | gpui-component's `Progress` at 6px in `ink` |
| InsetPanel, Divider | the `surface` panel with a hairline top and leading edge and a `radius-xl` corner; hairlines across and down | |
| TitleBarRow | the empty 44px row the window chrome sits over | |

Focus everywhere is a 2px `focus` ring at a 2px offset, drawn as an outer
rounded border. Disabled is `opacity-disabled` on the whole control.
Icons are Lucide through `gpui-kit-assets`; the cat mark is our own SVG,
served by an asset source that adds Loaf's files to the kit's. Lucide icons
outside the kit's default set (house, hash, lock, phone-off and others) are copied under `assets/icons/`
and served the same way.

What goes: `brand_panel` (rebuilt from Logo, Heading and Text), `error_note`
and `field_note` (Input's error and hint, Banner), `eyebrow`, `heading`,
`subtitle` and `user_id_title` (Text and Heading), `spinner`, and
`text_field` (Input). `surface` stays as the window ground.

### Sign-in screens

Layout as the wires: the 38% ink brand panel (lockup `loaf.chat`, "your crew
is *waiting*", "Chat for friends and family."), the form in a 340px column
with `space-3` gaps, the title `title-lg` with `space-2` under it.

| State | Wire | Shows |
|---|---|---|
| Discovering | Looking for the server | "sign in to {server}", muted "looking for {server}" |
| Choose | Sign in | "sign in to {server}"; primary per browser method ("continue with {provider}"), outline "use a password", ghost "use another server" |
| Choose, after a failed browser try | Server didn't answer (pattern) | Danger banner with the error above the buttons |
| Browser | Finish in your browser | "finish in your browser", "Sign in on {provider}, then come back here.", outline "cancel" |
| Password | Username and password | Labelled username and password inputs, primary "sign in", ghost "back" |
| Password, failed | Wrong password | The error under the field it belongs to; an error about neither field (a rate limit, an unreachable server, a locked keychain) is a danger banner "couldn't sign in" above the fields; a rate limit's countdown is the button's busy label |
| Server entry | Another server, found / looking | "which server?", input "server" with the lookup as its hint, primary "continue" disabled until found, ghost "back to {home}" |
| Unreachable | Server didn't answer | Danger banner "can't reach {server}" with the cause, primary "try again", ghost "use another server" |
| No way in | No way in | Danger banner, primary "use another server" |

Outside sign-in: the start failure is "App couldn't start" (heading, reason,
"try again"), and the signed-in placeholder is "Signed in, before the channel
list".

The password form's ghost "back" returns to the server's choices; where the
server has no browser method it is "use another server", as today.

The server field's lookup is its hint while it looks and once it finds the
server; a failed lookup is the field's error. The unreachable screen's banner
names what failed: "can't reach {server}" with the cause, "can't use
{server}" for text that isn't a server, "can't sign in to {server}" when
already signed in. The core reads the username (`Username`): `sam`, `@sam`,
`sam:loaf.moe` and `@sam:loaf.moe` all mean sam, and a typed server is kept.
An id on another server than the one signing in to (known when discovery went
through its well-known) sends nothing and shows under the username:
"@sam:matrix.org is a matrix.org account. Sign in to matrix.org to use it."
A wrong password names the full id as the server reads it. Each sign-in state
is its own page and cross-fades in.

Buttons sized to their label shrink to their room and end a long label in
"…"; they never grow past their parent.

### Copy

Strings follow `voice.md`: labels and headers lowercase, sentences
capitalised and punctuated, errors naming what failed. The wired strings are
used as written. `messages.rs` follows the same rules, for example
"That password is wrong for @chris:loaf.moe." and "Can't reach loaf.moe.
Check your connection, then try again." Network causes collapse to "can't
reach" (the voice rules don't split timeouts from resets); "isn't answering
as a Matrix server" and an HTTP status stay distinct, since they mean the
address is wrong rather than the connection.

### Tests

The kit's tests render every component in light and dark and assert on
output: bounds, which variant's fill a button paints, a disabled button
ignoring clicks, the rise reaching full cover at its duration and starting
from the bottom-right, reduced motion giving the end state at once. The token
test above. Sign-in's integration tests keep finding elements by
`button <label>`, `field <name>` and `error: <text>`, with their expected
strings updated to the new copy.

## Left to the builder

- How `Text`, tones and component builders are spelled, within the layer rule
  that features never touch tokens.
- The polygon resolution for the rise.
- Which tests run per component, within "assert on output".
