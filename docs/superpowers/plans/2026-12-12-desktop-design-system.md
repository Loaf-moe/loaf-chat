# Desktop design system Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The desktop app wears the Loaf design system: Matcha tokens in the
theme, every design-system component drawn on GPUI, its motion, and sign-in
matching the wires.

**Architecture:** Tokens live in the existing theme system (`ui/theme.rs`): a
`Theme` is a named pair of light and dark `Scheme`s, Matcha first;
checked against a vendored `tokens.json`. Components are `RenderOnce` types
in `ui/`, drawn with GPUI primitives; a `motion` module owns the curves, the
transition clock and the rise geometry. Features lay out components and never
touch tokens.

**Tech Stack:** Rust 2024, gpui-pre 0.3.14, gpui-component 0.11 (text editing,
title bar, root only), gpui-kit-assets (Lucide icons), serde_json (dev).

**Spec:** `docs/superpowers/specs/2026-12-12-desktop-design-system-design.md`.
Token values: `crates/loaf-desktop/design/tokens.json` (copied in Task 1 from
the design system's `project/tokens.json`). Component behaviour: each
`project/components/<Name>/README.md` and `project/motion.md` in the design
system artifact `e584e9c2-4e22-4919-88ca-7c754d435b2d`.

## Global Constraints

- Feature code (`src/features/**`, `src/app.rs`) never names a token, a font, a
  colour, a size or `gpui_component`; it lays out `ui::` components.
- Workspace lints hold: no `unwrap`/`expect`/`panic` outside tests, no `as`
  casts, no float arithmetic except inside `ui/motion.rs` and `ui/motion/*`,
  which carry `#[expect(clippy::float_arithmetic, reason = "…curves and rise geometry are float maths")]`.
- Every item has a doc comment per `docs/documentation.md`; comments say what a
  thing does.
- Copy follows the design system's `voice.md`: buttons, headers, labels
  lowercase without a full stop; sentences capitalised and punctuated; no
  emoji; errors name what failed.
- Motion values only from the motion constants; under reduced motion every
  animation shows its end state, the rise becomes a `DURATION_QUICK` cross-fade.
- Tests assert on output. Integration tests keep finding elements by
  `button <label>`, `field <name>`, `field <name>: <text>`, `error: <text>`.
- `mise run check` once per batch, not per step.

## Review Focus

- Theme switching light↔dark mid-animation: every frame reads colours from the
  current `Scheme`, so a rise in progress finishes in the new theme's colours.
  Test in Task 5.
- Pointer leaving mid-rise: the fill sinks from its current coverage, never
  jumping to full or empty. Test in Task 3.
- Long text: a 60-character server name in a banner, a hint and a button
  wraps (banner, hint) or truncates with an ellipsis (button) inside the 340px
  column. Test in Task 12.
- Reduced motion switched on while a transition runs: it lands at its end
  state on the next frame. Test in Task 3.
- Counts and initials at the edges: Count 0 hides, 99 shows "99", 100 shows
  "99+"; initials for `@🍞:x`, `@a:x` and `@:x` never panic and show one or
  two letters. Tests in Task 9.

---

### Task 1: Themes, schemes and the Matcha tokens

**Files:**
- Create: `crates/loaf-desktop/design/tokens.json` (verbatim copy of the design system's `project/tokens.json`)
- Modify: `crates/loaf-desktop/src/ui/theme.rs`
- Modify: every `ui/*.rs` and `features/**` use of the old fields (rename only; replaced in later tasks)
- Modify: `crates/loaf-desktop/Cargo.toml` (dev-dependency `serde_json` already present; confirm)

**Interfaces:**
- Produces: `Scheme` (Global, `Copy`; one variant) with one `Hsla` field per
  colour token, snake_case: `bg, surface, surface_sunken, surface_ink,
  surface_ink_hover, neutral_soft, ink, ink_body, ink_muted, on_ink, border,
  border_strong, focus, accent, accent_strong, accent_soft, on_accent,
  accent_on_ink, selection, on_selection, success, success_soft, warning,
  warning_soft, danger, danger_soft, logo_tile, logo_glyph, logo_dot`; shadow
  fields `shadow_sm, shadow_md, shadow_lg, shadow_xl, shadow_accent,
  shadow_inset: BoxShadow`.
- Produces: `Theme` (Global, `Copy`): `name: &'static str, light: Scheme,
  dark: Scheme`; `Theme::MATCHA` (name "Matcha"); `fn scheme(&self,
  appearance: WindowAppearance) -> Scheme` (vibrant reads as plain).
  `Theme::register(cx)` sets `Theme::MATCHA` as the chosen theme if none is
  set and registers its schemes with gpui-component as "Loaf {name} light" /
  "Loaf {name} dark"; `Theme::apply(appearance, cx)` sets the `Scheme` global
  from the chosen theme. Every `cx.global::<Theme>()` in components becomes
  `cx.global::<Scheme>()`.
- Produces constants in `ui/theme.rs`: `SPACE_1..SPACE_24`, `RADIUS_SM..RADIUS_FULL`,
  `CONTROL_SM/MD/LG`, `TOUCH_MIN`, `ICON_SM/MD/LG`, `LINE_HAIRLINE`,
  `LINE_CONTROL`, `LINE_FOCUS` (all `Pixels`), `OPACITY_DISABLED: f32`.
  Motion tokens are Task 3's.

- [ ] **Step 1: Copy the token file** from the design system (read it with the
  artifacts tool, `project/tokens.json`) to `crates/loaf-desktop/design/tokens.json`.
- [ ] **Step 2: Write the failing test** `tokens_match_the_design_system` in
  `ui/theme.rs`'s tests: parse the JSON; for each colour token not starting
  `forest-`, `terracotta-`, `cream-`, assert `Theme::MATCHA.light.<field>` and
  `Theme::MATCHA.dark.<field>` equal its `light`/`dark` hex (one `match` from token
  name to field, so a token with no arm fails with its name); same for every
  spacing, radius, size and opacity token against the constants, and shadows
  parsed from their CSS (`x y blur [spread] rgba(...)`, `inset` prefix).
- [ ] **Step 3: Run it to see it fail.** `cargo nextest run -p loaf-desktop tokens_match` → FAIL (fields missing).
- [ ] **Step 4: Replace the fields and values** with the token set above, light
  and dark from the JSON. Map gpui-component's `ThemeConfigColors` from the new
  names: `background=bg`, `foreground=ink`, `muted=surface_sunken`,
  `muted_foreground=ink_muted`, `popover=surface`, `border=border`,
  `input=border_strong`, `ring=focus`, `caret=accent`, `selection=selection`,
  `primary=accent`, `primary_foreground=on_accent`, `danger=danger`,
  `danger_foreground=on_accent`, `secondary=surface`, `accent=neutral_soft`,
  `title_bar=bg`, `title_bar_border=border`, `window_border=border_strong`,
  `scrollbar_thumb=border_strong`, `link=accent`. Rename uses elsewhere so the crate builds.
- [ ] **Step 5: Update the two existing theme tests** to the new names and run
  `cargo nextest run -p loaf-desktop theme` → PASS.
- [ ] **Step 6: Commit** `feat(theme): Matcha tokens from the design system`.

### Task 2: Type styles and Text

**Files:**
- Create: `crates/loaf-desktop/src/ui/text.rs`
- Modify: `src/ui.rs` (module), `ui/theme.rs` test (type tokens)

**Interfaces:**
- Produces: `pub enum TextStyle { DisplayXl, DisplayLg, DisplayMd, TitleLg,
  TitleMd, TitleSm, BodyLg, Body, BodySm, Label, Caption, Code, Eyebrow }` with
  `fn apply<E: Styled>(self, element: E) -> E` (family, size, weight, line
  height, letter spacing; `Eyebrow` uppercases its text in `Text`).
- Produces: `pub enum Tone { Ink, Body, Muted, OnInk, Accent, Danger, Success, Warning }`
  and `pub struct Text` (`RenderOnce`): `Text::new(style, text)`, `.tone(Tone)`,
  default tone `Ink`. Text is selectable where the design system says (messages,
  names, addresses, error text): `.selectable(true)`; labels are not.

- [ ] **Step 1: Failing test** `type_styles_match_the_design_system`: for each
  `type.groups[].styles[]` in the JSON, the matching `TextStyle` yields the same
  family (`fonts::DISPLAY/BODY/MONO`), size, weight and line height.
- [ ] **Step 2:** run → FAIL. **Step 3:** implement. **Step 4:** run → PASS.
- [ ] **Step 5: Commit** `feat(ui): the design system's type styles`.

### Task 3: Motion: curves, transitions, reduced motion

**Files:**
- Create: `crates/loaf-desktop/src/ui/motion.rs`, `ui/motion/reduced.rs` (OS setting), `ui/motion/reduced/macos.rs`, `ui/motion/reduced/linux.rs`
- Modify: `src/startup.rs` (read the setting at start and on change)

**Interfaces:**
- Produces: `DURATION_QUICK/BASE/RISE/SLOW/PROOF: Duration` (120, 200, 360,
  480, 2400 ms); `pub enum Curve { Out, Rise, In, Spring }` with
  `fn ease(self, t: f32) -> f32` (cubic-bézier, control points from the JSON:
  Out `0.22,1,0.36,1`, Rise `0.2,0.8,0.2,1`, In `0.4,0,1,1`, Spring
  `0.34,1.56,0.64,1`; solve x→t by Newton then bisection).
- Produces: `pub struct Transition` — a value moving between 0 and 1:
  `Transition::at(value: f32)`, `fn set_target(&mut self, target: f32, rising: Timing, sinking: Timing, now: Instant)`
  where `pub struct Timing { duration: Duration, curve: Curve }`;
  `fn value(&self, now: Instant, reduce_motion: bool) -> f32`;
  `fn running(&self, now: Instant) -> bool`. Retargeting mid-flight starts from
  the current value.
- Produces: `pub fn watch_reduced_motion(cx: &mut App)` sets
  `App::set_reduce_motion` from the OS and keeps it current. macOS:
  `NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()`
  via `objc2-app-kit`, refreshed on
  `NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification`. Linux: the
  XDG settings portal (`org.freedesktop.appearance` `reduced-motion` where
  offered, else `org.gnome.desktop.interface` `enable-animations`), watched
  through the portal's `SettingChanged`; use a crate (zbus is already in the
  tree via secret-service) rather than unsafe. If the macOS call is `unsafe`
  in objc2-app-kit, stop and ask Chris (crates before unsafe).

- [ ] **Step 1: Failing tests** in `motion.rs`: `curves_hit_their_ends`
  (each `ease(0)=0`, `ease(1)=1` within 1e-4); `spring_overshoots`
  (`Spring.ease(0.5) > 1.0`); `ease_out_matches_css` (`Out.ease(0.5)` within
  1e-3 of 0.9036); `a_transition_reaches_its_target_at_its_duration`;
  `retargeting_mid_rise_sinks_from_where_it_is` (rise 360ms, at 180ms retarget
  to 0: value at that instant unchanged, then falls); `reduced_motion_jumps_to_the_target`.
- [ ] **Step 2:** run → FAIL. **Step 3:** implement. **Step 4:** run → PASS.
- [ ] **Step 5:** wire `watch_reduced_motion` into `startup.rs` next to the
  appearance observer; a unit test sets the flag directly and asserts
  `Transition::value` returns the target.
- [ ] **Step 6: Commit** `feat(ui): motion curves, transitions and reduced motion`.

### Task 4: The rise fill

**Files:**
- Create: `crates/loaf-desktop/src/ui/motion/rise.rs`

**Interfaces:**
- Consumes: `Transition`, `Curve`, `Timing`, `Scheme`.
- Produces: `pub fn rise_outline(bounds: Bounds<Pixels>, radius: Pixels, coverage: f32) -> Vec<Point<Pixels>>`
  — the polygon of a circle centred on `bounds`' bottom-right corner, radius
  `coverage × 1.5 × half-diagonal`, clipped to the rounded rectangle (both
  approximated as convex polygons, 48 segments for the circle and 8 per corner;
  Sutherland–Hodgman clip).
- Produces: `pub struct RiseFill { from: Hsla, to: Hsla, coverage: f32, radius: Pixels, inset: f32 }`
  (`RenderOnce`, absolutely fills its parent): paints `from` as a rounded quad,
  then `to` as the clipped polygon via `canvas` + `paint_path`. Under reduced
  motion it paints one quad mixing `from`→`to` by `coverage`. `inset` (0 to
  0.015 for presses, up to 0.1 for icon buttons) shrinks the painted box about
  its centre.
- Produces: `pub fn rise_timings() -> (Timing, Timing)` = rising
  `(DURATION_RISE, Rise)`, sinking `(DURATION_BASE, In)`.

- [ ] **Step 1: Failing tests:** `empty_coverage_is_empty`;
  `full_coverage_is_the_outline` (every outline point within 0.5px of the
  rounded rect); `half_coverage_starts_at_the_bottom_right` (polygon contains
  a point 2px in from bottom-right, not one 2px in from top-left);
  `nothing_leaves_the_rounded_corners` (no point outside the rounded rect).
- [ ] **Step 2–4:** fail, implement, pass.
- [ ] **Step 5: Commit** `feat(ui): the rise fill`.

### Task 5: Focus ring and Button

**Files:**
- Create: `ui/focus_ring.rs`; Rewrite: `ui/button.rs`
- Test: the gallery in `ui.rs` tests

**Interfaces:**
- Produces: `pub struct FocusRing` — wraps a child with a `LINE_FOCUS` ring in
  `focus` at a `LINE_FOCUS` offset when its `FocusHandle` is focused
  (`FocusRing::new(handle, radius, child)`).
- Produces: `Button::new(id, label).variant(Variant).size(Size).icon(IconName).disabled(bool).on_click(..)`;
  `pub enum Variant { Primary, Secondary, Outline, Ghost, Danger }`;
  `pub enum Size { Sm, Md, Lg }` (shared by IconButton, Input, Tabs);
  `.full_width()`. Busy is a disabled button with the busy label; there is no
  separate busy API. Hover state and press state are `Transition`s in
  `window.use_keyed_state(id, …)`; hover rises the variant's hover fill
  (Primary→`accent_strong`, Secondary→`surface_ink_hover`, Outline→`surface_sunken`,
  Ghost→`neutral_soft`, Danger→`danger_soft`); press moves 1px down, insets the
  fill to 0.985 and drops the shadow over `DURATION_QUICK`/`Out`. Heights and
  padding: Sm 32/12/13px label, Md 40/18/15, Lg 48/26/17. `TRY_AGAIN` stays.
- Debug selector stays `button <label>`; add `button <label> fill <hex>` for
  the fill currently painted at full coverage, so tests can read variants.

- [ ] **Step 1: Failing tests:** each variant paints its fill (`button go fill #be4628` light);
  `primary_in_dark_paints_dark_accent` (#f0876b); disabled ignores clicks
  (existing test kept); `sizes_are_control_heights` (32/40/48);
  `theme_switch_mid_hover_finishes_in_the_new_colours`.
- [ ] **Step 2–4:** fail, implement, pass.
- [ ] **Step 5: Commit** `feat(ui): Button with the rise and the press`.

### Task 6: IconButton and Icon

**Files:** Create `ui/icon.rs`, `ui/icon_button.rs`

**Interfaces:**
- Produces: `Icon::new(IconName).size(IconSize).tone(Tone)` drawing the Lucide
  SVG from gpui-kit-assets with `svg().path(..)`; `pub enum IconSize { Sm, Md, Lg }` (16/20/24).
- Produces: `IconButton::new(id, icon, label).variant(IconVariant).size(Size).active(bool).disabled(bool).on_click(..)`;
  `pub enum IconVariant { Ghost, Outline, Solid, Accent }`. Press springs to
  0.9: fill inset 0.1 and the icon SVG scaled with `with_transformation`,
  `Spring` curve. `label` is the tooltip and the debug selector `icon-button <label>`.

- [ ] **Steps:** failing tests `accent_paints_accent_with_shadow`, `active_ghost_paints_neutral_soft`,
  `label_is_its_tooltip`; implement; pass; commit `feat(ui): IconButton`.

### Task 7: Input

**Files:** Rewrite `ui/text_field.rs` → `ui/input.rs`

**Interfaces:**
- Produces: `Input::new(name, &Entity<InputState>).label(str).hint(str).error(Option<str>).icon(IconName).size(Size).disabled(bool)`.
  Frame: `surface`, `LINE_CONTROL` edge `border_strong`, `RADIUS_LG`,
  `shadow_inset`; focus turns the edge `focus` and adds the `FocusRing`; error
  turns the edge `danger` and shows `BodySm` `danger` text with
  `IconName::CircleAlert` under the field, replacing the hint; disabled is
  `surface_sunken` at `OPACITY_DISABLED`. Edge colour changes over `DURATION_QUICK`.
  Selectors kept: `field <name>`, `field <name>: <text>`; error also `error: <text>`.

- [ ] **Steps:** failing tests `error_replaces_the_hint`, `focused_edge_is_focus`,
  `label_is_always_shown`; implement; pass; commit `feat(ui): Input`.

### Task 8: Banner, arriving and leaving

**Files:** Create `ui/banner.rs`, `ui/motion/arrive.rs`

**Interfaces:**
- Produces: `Banner::new(Tone4, title).body(str).icon(IconName).on_dismiss(..)`,
  `pub enum BannerTone { Info, Success, Warning, Danger }` with fills and icon
  colours from the Banner README; padding 14×`SPACE_4`, `RADIUS_LG`, icon box
  and title line both 20 tall sharing a top edge. Selector `banner <title>`;
  danger also `error: <title> <body>`.
- Produces: `Arrive` wrapper: fades in while rising `SPACE_2` over
  `DURATION_RISE`/`Rise` the first frame it shows (keyed state).

- [ ] **Steps:** failing tests `danger_banner_paints_danger_soft`,
  `arrives_from_space_2_below`; implement; pass; commit `feat(ui): Banner`.

### Task 9: Badge, Count, Avatar

**Files:** Create `ui/badge.rs`, `ui/avatar.rs`

**Interfaces:**
- Produces: `Badge::new(text).tone(BadgeTone).small(bool)`, `BadgeTone { Neutral, Accent, Ink, Success, Warning, Danger }`;
  `Badge::presence(Presence)` with the leading 7px dot (`Presence { Online, Busy, Unverified, Offline }`, Offline a hollow ring).
  `Count::new(n: u32).quiet(bool)`: hidden at 0, "99+" past 99, 18px tall.
- Produces: `Avatar::person(id, name)` / `Avatar::room(id, name)` with
  `.image(ImageSource).size(AvatarSize).presence(Presence)`;
  `AvatarSize { Xs24, Sm32, Md40, Lg52, Xl72 }`. Initials: first two
  alphanumeric graphemes of the name (else of the id's localpart), Lora 600 at
  40%; colour pair picked by a stable hash of the id over the five pairs in the
  Avatar README.

- [ ] **Steps:** failing tests: `count_hides_at_zero`, `count_caps_at_99_plus`,
  `offline_dot_is_a_ring`, `initials_survive_odd_ids` (`@🍞:x`, `@a:x`, `@:x`),
  `same_id_same_colour`; implement; pass; commit `feat(ui): Badge, Count and Avatar`.

### Task 10: Card, Checkbox, Switch, Tabs

**Files:** Create `ui/card.rs`, `ui/checkbox.rs`, `ui/switch.rs`, `ui/tabs.rs`

**Interfaces:**
- Produces: `Card::new(child).padding(CardPadding).elevated().interactive(on_click).accent()`;
  interactive lifts 2px and deepens to `shadow_lg` over `DURATION_BASE`, presses to 0.985.
- Produces: `Checkbox::new(id, label, checked).disabled(bool).on_toggle(Fn(bool))`;
  22px, `RADIUS_SM`; accent rises in when checked; whole row clickable.
- Produces: `Switch::new(id, label, on).disabled(bool).on_toggle(Fn(bool))`;
  44×26 track, 20px knob sliding over `DURATION_BASE`/`Spring`, accent rising
  across the track.
- Produces: `Tabs::new(id, labels: Vec<SharedString>, selected: usize).counts(Vec<Option<Count>>).on_select(Fn(usize))`;
  the selected `surface` pill rises in.

- [ ] **Steps:** failing tests `checkbox_toggles_from_its_label`,
  `switch_knob_ends_on_the_right_when_on`, `tabs_select_by_click`,
  `accent_card_has_one_top_bar`; implement; pass; commit
  `feat(ui): Card, Checkbox, Switch and Tabs`.

### Task 11: Logo and Heading

**Files:**
- Create: `crates/loaf-desktop/assets/logo/cat.svg` (the mark path and eye mask from the design system's Logo, viewBox `1.5 11 59 46.5`, without the dot), `ui/assets.rs`, `ui/logo.rs`, `ui/heading.rs` (rewrite)
- Modify: `startup.rs` (`with_assets(ui::assets::Assets)`)

**Interfaces:**
- Produces: `Assets` (`AssetSource`): `logo/*` from Loaf's embedded files,
  everything else from `gpui_kit_assets::Assets`.
- Produces: `Logo::lockup(product).size(Pixels)`, `Logo::mark`,
  `Logo::wordmark`, `Logo::app_icon`, `.single_ink()`, `.on_ink()`;
  `product` is the second word (`"chat"`). Geometry from the Logo README:
  mark 0.755em tall × 0.958em, dots 0.17em, gap 0.32em, both dots round on the
  baseline, `loaf` in `ink`, second word `ink_muted`, dots `accent`
  (`logo_dot` on the ink panel as the wires do).
- Produces: `Heading::new(style, text).emphasis(word)`: display style; the
  emphasised word italic 500 in `accent` (`accent_on_ink` with `.on_ink()`).

- [ ] **Steps:** failing tests `assets_serve_the_cat_and_lucide`,
  `lockup_dots_match`, `emphasis_word_is_accent`; implement; pass; commit
  `feat(ui): Logo and Heading`.

### Task 12: Sign-in on the new kit

**Files:**
- Rewrite: `features/sign_in/view.rs`, `features/sign_in/copy.rs`, `ui/brand_panel.rs`
- Modify: `features/sign_in/password.rs` (error goes under its field), `features/sign_in.rs` (page fade)
- Delete: `ui/error_note.rs`, `ui/field_note.rs`, `ui/eyebrow.rs`, `ui/subtitle.rs`, `ui/user_id_title.rs`, `ui/spinner.rs`, `ui/text_field.rs`
- Test: `tests/integration/*.rs`, `copy.rs` tests

**Interfaces:**
- Consumes: everything above.
- Produces: `PageFade` wrapper in `ui/motion/arrive.rs`: keyed on a page id,
  fades in from opacity 0 over `DURATION_QUICK` when the id changes. `SignInScreen`
  gives each `Screen` variant its id.

Screen layouts are the spec's table. Exact copy:

| Where | Text |
|---|---|
| Heading (all but browser, server entry) | `sign in to {server}` |
| Discovering | `looking for {server}` (Body, Muted) |
| Choose buttons | `continue with {provider}` (first Primary, rest Secondary), `use a password` (Outline), `use another server` (Ghost) |
| Browser | heading `finish in your browser`; body `Sign in on {provider}, then come back here.`; Outline `cancel` |
| Browser failed (banner on Choose) | title `couldn't sign in`; body from `browser_error` |
| Password | labels `username`, `password`; Primary `sign in` / busy `signing in` / countdown `try again in {n}s`; Ghost `back` (to choices) or `use another server` |
| Server entry | heading `which server?`; label `server`; hints `looking for {host}`, `Found {server}.`; Primary `continue`; Ghost `back to {home}` |
| Unreachable | banner title `can't reach {server}`; Primary `try again`; Ghost `use another server` |
| No way in | banner `can't sign in to {server}` / `It offers no way in that loaf supports.`; Primary `use another server` |

`copy.rs` strings (sentences):
- Unreachable cause: Connect, Timeout → `Check your connection, then try again.`;
  NotMatrix → `It isn't answering as a Matrix server.`; Status → `It answered with error {code}.`
- Discover: NotAServer → `That doesn't look like a server.`; Unreachable → `Can't reach {name}. {cause}`
- Password: `Enter your username.` / `Enter your password.` /
  `Enter your username and password.`; WrongPassword →
  `That password is wrong for @{username}:{name}.` (`password_error` gains the
  typed username); InvalidUsername → `That username isn't valid on {name}.`;
  RateLimited → `Too many tries. Wait a moment, then try again.`; Refused →
  `{name} refused the sign-in: {message} ({code}).`; Busy → `Already signing in.`;
  AlreadySignedIn → `You're already signed in.`; Deactivated →
  `This account has been deactivated.`; Locked → `This account is locked. Ask {name}'s admin to unlock it.`;
  ServerFull → `{name} is full right now. Contact {admin_contact}.`;
  Sdk → `Couldn't set up this device: {message}.`; keychain locked →
  `Couldn't save your sign-in: your keychain is locked.`; denied →
  `Couldn't save your sign-in: keychain access was denied.`; other →
  `Couldn't save your sign-in: {message}.`
- Browser: `Couldn't open your browser.`; `Sign-in was declined on {provider}.`;
  `{name} doesn't let loaf sign in through the browser.`;
  `{provider} didn't finish signing you in.`

A password error shows under the field the existing code focuses (username
for empty-username and invalid-username, password otherwise).

- [ ] **Step 1: Update tests first:** `copy.rs` expectations to the strings
  above; integration tests' clicked labels (`use a username and password` →
  `use a password`) and expected errors; add `a_long_server_name_fits_the_column`
  (60-char host: banner and hint bounds stay within 340px, button text truncates).
- [ ] **Step 2:** run `mise run test` → FAIL on copy and labels.
- [ ] **Step 3:** rebuild `view.rs`, `brand_panel.rs` (Logo lockup `chat` on
  `surface_ink`, Heading `DisplayMd` "your crew is" + emphasis `waiting` on ink,
  `Chat for friends and family.` at 0.8 opacity), copy and the page fade; delete
  the old components.
- [ ] **Step 4:** run `mise run test` → PASS.
- [ ] **Step 5: Commit** `feat(sign-in): the screens on the design system`.

### Task 13: Start failure and the signed-in placeholder

**Files:** Modify `src/app.rs` (Failed), `features/signed_in.rs`

- Start failure: centred column, `TitleLg` heading (Failure.heading),
  `Body`/`Body` tone detail, Primary `try again`, per wire "App couldn't start".
- Signed in: `Eyebrow` `SIGNED IN` Muted, `TitleLg` `@local` + Muted
  `:server`, Body `The rest of your loaf is still rising.`, Outline
  `sign out` / busy `signing out`.

- [ ] **Steps:** update the signed-in integration test's expected text; run
  → FAIL; implement; run → PASS; commit `feat(desktop): start failure and signed-in on the kit`.

### Task 14: Gate and look

- [ ] **Step 1:** `mise run check` → all green.
- [ ] **Step 2:** build the bundle, open the app on macOS (computer use),
  screenshot sign-in light and dark, compare with the wires; fix what differs.
  Linux check rides with the next Linux session.
- [ ] **Step 3:** move the Basecamp card to Code Review when the PR opens
  against `rust`, with the card URL in the PR body.
