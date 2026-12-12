# 日本 theme — design

A sakura theme lifted from the "日本 Again" trip checklist artifact, with
drifting petals and a little Shinkansen. Settings has an appearance section
to pick it by hand.

**The seasonal easter egg is off (2026-12-12).** 日本 no longer turns on by
itself from Oct 16 to Nov 6; the theme the app wears is always the one picked.
The season window, the easter eggs checkbox, the override note and the
midnight timer are gone from the code. The sections below are updated to
match.

## Decisions

- **Two themes.** `Loaf Dark` (the Matcha dark palette) and `日本` (the
  artifact's dark plum palette). The light palette stays a design-time
  Ctrl+T flip and is not offered in settings.
- **The pick wins.** The app wears the theme chosen in settings, all year.
- **Fonts unchanged.** Outfit and Lora; no Japanese display face is bundled.
- **Same on every platform.** Desktop and phone both get the decor.

## Model — `lib/ui/theme/appearance.dart`

- `enum LoafThemeId { loafDark('Loaf Dark'), nihon('日本') }` with a `label`.
- `abstract interface class AppearanceStore { Future<AppearanceSettings?>
  load(); Future<void> save(AppearanceSettings); }`, with
  - `FileAppearanceStore` — `appearance.json` in
    `getApplicationSupportDirectory()` (already a dependency). A missing or
    unreadable file loads as null; unknown theme names fall back to Loaf Dark.
  - `MemoryAppearanceStore` — for tests and the mock backend.
- `AppearanceSettings { LoafThemeId theme; }`, JSON `{"theme": "loafDark"}`.
  An `easterEggs` key left in an old file is ignored.
- `class AppearanceController extends ChangeNotifier`
  - constructed with a store.
  - `chosen`, `choose(id)` — a change notifies and saves.
  - `static Future<AppearanceController> load(store)` restores
    before the first frame, like the session does.
- `class AppearanceScope extends InheritedNotifier<AppearanceController>`
  with `maybeOf(context)`. It wraps `MaterialApp`, so the settings dialog
  (a root-navigator route) can see it.

## Palette — `lib/ui/theme/loaf_theme.dart`

`LoafTokens` gains `final LoafDecor decor;` (`enum LoafDecor { none, sakura
}`), copied in `copyWith` and switched at `t < 0.5` in `lerp`. Light and
Loaf Dark tokens carry `none`.

`_nihonTokens` (dark plum, from the artifact):

| token | value | note |
|---|---|---|
| rail | `#140f12` | darkest plum step |
| onRail | `#f6e9ec` | |
| sidebar | `#191417` | |
| page | `#1f1a1d` | artifact `--paper` |
| sunken | `#171215` | |
| card | `#2a2327` | `--card` |
| border | `#3d3237` | `--line` |
| borderStrong | `#4d3f45` | |
| textStrong | `#f6e9ec` | `--ink` |
| textBody | `#e6d3d8` | |
| textMuted | `#bfa6ad` | `--muted` |
| textOnAccent | `#1f1a1d` | dark ink on pink reads; white does not |
| accent | `#f29bb5` | `--sakura-deep` |
| accentHover | `#ff6b73` | `--hanko` |
| accentSoft | `#3a2a31` | `--chip` |
| nameModerator | `#ff6b73` | |
| online | `#a9c88a` | `--matcha` |
| idle | `#d97b2a` | shared warning |
| shadows | as Loaf Dark; `shadowAccent` tinted `#f29bb5` | |
| decor | `sakura` | |

`ThemeData loafNihonTheme()` and `ThemeData loafTheme(LoafThemeId)`. The
ColorScheme's `secondary` comes from tokens rather than the navy constant
(`secondary: t.card`, `onSecondary: t.textStrong` for 日本; Loaf keeps navy) —
done by adding `secondary`/`onSecondary` params to `_theme`.

## Wiring — `lib/main.dart`

`main` loads `AppearanceController` (file store for matrix, memory store for
mock) before `runApp`. `LoafApp` wraps `MaterialApp` in `AppearanceScope` and
a `ListenableBuilder` on both the controller and `themeMode`:

- effective `nihon` → `theme: loafNihonTheme(), darkTheme: loafNihonTheme()`.
- effective `loafDark` → today's behaviour (light/dark + Ctrl+T).

## Decor — `lib/ui/theme/sakura.dart`

Both only exist when `LoafTokens.of(context).decor == LoafDecor.sakura`;
both sit in `IgnorePointer` and `ExcludeSemantics`.

- **`SakuraPetals`** — a `StatefulWidget` with a `Ticker` and a
  `CustomPainter`: 18 petals (seeded `Random`, so tests are stable), size
  6–13 logical px, fall speed 0.04–0.10 of height per second, sideways sway
  `sin(t/1.6s + phase)`, slow spin; same two-bezier petal shape as the
  artifact; `accent` at 55% opacity. Wraps around when a petal leaves the
  bottom.
- **`ShinkansenRail`** — a 46px-high strip: dashed rail (`textMuted` at 45%,
  14px dash / 8px gap) 6px from its bottom; the train, painted from the
  artifact's SVG geometry (300×34 viewBox: three cars, long nose, `card`
  body with `textStrong` stroke, `accent` stripe, `textStrong` 80% windows
  and wheels), scaled to 34px tall. It crosses from `-train width` to `width
  + 20` every 14 s, linear, with a 1px bob every 0.5 s.
- **Reduced motion** (`MediaQuery.disableAnimationsOf`): no petals; the train
  is drawn still, right-aligned 16px from the end.
- **Placement** — `channel_view.dart`: the timeline's `Expanded` becomes a
  `Stack` of `SakuraPetals` (behind) and the timeline; `ShinkansenRail` sits
  in the `Column` directly above the composer (only when the composer
  shows). Under Loaf Dark both widgets build `SizedBox.shrink()`, so the
  layout is unchanged.

## Settings — `lib/ui/settings/appearance_section.dart`

- `SettingsSection.appearance('appearance', LucideIcons.palette)`, listed
  after account, only when `AppearanceScope.maybeOf(context)` is non-null
  (no controller → nothing behind it → not listed, per the settings rule).
- **Theme** — two selectable rows, styled like the rest of settings: a
  swatch (page + accent of that theme), the label, and a check on the
  `chosen` one. Tapping calls `choose`.
- The existing "lists only sections that do something" test drops
  `appearance` from its gone-list; it is present with a scope and absent
  without one.

## Testing

- `test/appearance_test.dart` — `choose` notifies and saves; a file that
  still carries `easterEggs` loads with its pick; file store round-trip,
  missing file, garbage file, unknown theme.
- `test/sakura_test.dart` — decor absent under Loaf Dark; present under
  日本; with `disableAnimations` there are no petals and the train is
  static (pumping time moves nothing, no pending ticker).
- `test/appearance_section_test.dart` — rows drive the controller.
- `test/loaf_theme_test.dart` — the font-axis check covers the 日本 theme.
