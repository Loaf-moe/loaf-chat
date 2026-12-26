# One emoji appearance: design

Status: approved 2026-12-22.
Card: https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10629366359

## Intent

People's emoji look the same in Loaf Chat on every platform. Today the
desktop app draws them with whichever emoji font the operating system has
(Apple's on macOS, anything or nothing on Linux), so one message looks
different on each machine, and on Linux some emoji come out as one-colour
outlines.

Loaf ships Google's Noto Color Emoji and draws every emoji with it.

## Goals

- Every emoji Loaf draws, in any text (messages, names, the channel list,
  avatars, fields people type in), is Noto's.
- Emoji stay text: they select, copy as their Unicode, and wrap like any
  other character. Sequences (families, skin tones, flags, keycaps) stay
  whole.
- An emoji Noto does not have still shows, drawn by the system's font.

## Non-goals

- An emoji picker, shortcodes, reactions.
- Windows. The desktop crate builds as an empty binary there today; the
  Windows text backend gets its share of this when the app runs there.
- iOS. The same font file works with Core Text there; that app is later.

## What was found

Read from gpui-pre 0.3.14's source:

- macOS (`gpui-pre-apple/src/text_system.rs`): a glyph is painted in
  colour only when its font's PostScript name is `AppleColorEmoji`.
  A font's fallback list is resolved by family name through Core Text,
  which cannot see fonts loaded from memory.
- Linux (`gpui-pre-wgpu/src/cosmic_text_system.rs`): colour only for a
  font named `NotoColorEmoji`. swash rasterises bitmap (CBDT) and COLRv0
  glyphs, not COLRv1. A fallback family with no letter `m` is dropped from
  the fallback list, which drops every emoji font.

Run on macOS 27.0.1 (throwaway probes, not kept):

- With GPUI unpatched, an embedded font named as a fallback is ignored,
  and an emoji font asked for as a run's own font resolves to Helvetica.
- Core Text refuses to load `NotoColorEmoji.ttf` (CBDT): it has no outline
  table.
- Core Text loads `Noto-COLRv1.ttf` and draws it in full colour, gradients
  included. Put first in Outfit's cascade list by its own descriptor, it
  takes every emoji ahead of Apple Color Emoji: a smiley, a family, a
  skin-toned thumb, a flag, a keycap, a text-style `☺` and `❤`, and an
  Emoji 16 face, each as one glyph. Letters and digits stay in Outfit.

Noto Color Emoji (googlefonts/noto-emoji, release
`v2026-09-24-unicode18_0`, font version 2.057, Emoji 18, OFL 1.1, no
reserved font name) publishes two builds that matter here:

| File | Format | Size | Drawn by |
|---|---|---|---|
| `Noto-COLRv1.ttf` | COLRv1 vectors | 5.0 MB | Core Text (macOS, iOS) |
| `NotoColorEmoji.ttf` | CBDT bitmaps, 136 px | 10.7 MB | swash (Linux) |

Both carry the PostScript name `NotoColorEmoji` and the family name
`Noto Color Emoji`, and are the same artwork.

## Approaches

1. **Inline images.** Loaf's text component finds each emoji and draws
   Noto's picture in its place. No GPUI change, but only the places we
   convert are covered (a field being typed in is not), and selection and
   copy across an emoji become our code.
2. **The font, through the GPUI fork.** Chosen. Emoji stay text, so every
   text Loaf draws is covered at once and select, copy and wrapping are
   GPUI's. It needs GPUI changed, and the architecture spec already plans
   an in-repo fork (`vendor/`, `[patch.crates-io]`) for video; this work
   starts it.
3. **A converted font in the one format GPUI draws everywhere (COLRv0).**
   Dropped: COLRv0 has no gradients, so it would not look like Noto, nobody
   publishes one, and macOS would still need the same GPUI changes.

## Design

### The font files

- `crates/loaf-desktop/assets/fonts/` gains `Noto-COLRv1.ttf`,
  `NotoColorEmoji.ttf` and `OFL-NotoColorEmoji.txt` (the licence text with
  Noto's copyright line), beside the other families and their OFL texts.
- `ui/fonts.rs` embeds one of them per platform: the COLRv1 build on
  macOS, the CBDT build on Linux. A macOS binary grows by 5.0 MB, a Linux
  binary by 10.7 MB.
- `fonts.rs` names the family (`EMOJI`), next to `DISPLAY`, `BODY` and
  `MONO`.

### Where it applies

`Surface`, which every screen sits on, sets the emoji family as the font
fallback of all the text it holds: every Loaf type style, in any family,
and text drawn by gpui-component (a field's contents). GPUI draws a
tooltip outside the surface, so `ui/tooltip.rs` builds Loaf's tooltips
with the same fallback. Feature code changes nowhere.

A character the style's own font has (a digit, `©`, `#`) stays in that
font. A character it lacks and Noto has is Noto's, which includes
text-style symbols such as `☺` and `❤`: they show as Noto's colour emoji.

### The GPUI fork

`vendor/gpui-pre-apple` and `vendor/gpui-pre-wgpu` are the crates.io
0.3.14 sources, applied with `[patch.crates-io]` as the architecture spec
describes. The patch:

- **macOS, fallbacks.** A fallback family that names a font loaded from
  memory is put in the cascade list by that font's own descriptor.
- **macOS, colour.** A glyph is an emoji when its font has Core Text's
  colour-glyphs trait.
- **Linux, fallbacks.** A family loaded as a fallback is kept whether or
  not it has a letter `m`; as a primary font it is still refused.
- **Linux, sequences.** A grapheme goes to the first font that has every
  character of it, so a keycap (a digit, a variation selector and an
  enclosing mark) is drawn whole by the emoji font.
- **Linux, one font per name.** The fonts one `add_fonts` call adds
  replace earlier faces of the same family, so an installed Noto of
  another version never draws in place of the embedded one. The app adds
  all of its fonts in one call.

Linux needs no colour change: the embedded font's name is the one GPUI
already paints in colour.

`crates/gpui-fork-tests` (named by the architecture spec) holds the
fork's tests: against each patched text system, a line with an emoji
sequence resolves to the embedded font, is marked as emoji, and
rasterises to coloured pixels.

### When something is missing

- **An emoji newer than the embedded Noto** falls to the system's own
  fallback, as any uncovered character does today. On Linux an installed
  Noto Color Emoji is not among those fonts: the embedded one replaces it.
- **A sequence Noto has no single glyph for** shows as its parts side by
  side, which is how Unicode defines the fallback.
- **The font file fails to load**: `fonts::register` already returns
  `FontError` and startup reports it.

### Updates

A new Noto release is two new font files. The fork moves only when gpui-component moves, by re-vendoring and
replaying the patch, gated on the fork's tests.

## Testing

- Fork tests, as above. The Linux text system is plain Rust and its tests
  run on macOS and in CI (the job is Linux); the macOS ones run on macOS.
- Fork tests also cover what a font lacks (an unknown emoji between two
  known ones, a ZWJ sequence with no glyph, a flag made of tags) and that
  the pointer reaches only the edges of whole emoji in a laid-out line.
- Desktop: text in another family on a `Surface` falls back to the emoji
  family, and a line of emoji sequences copies as its Unicode.
- Screenshots of the running macOS app: a message with a ZWJ sequence, a
  skin tone and a flag.

## Not verified from this Mac

- The Linux app on screen. The Linux text system's tests pass on this
  Mac, colour included; the Linux window is seen only when someone runs
  the Linux build.
- macOS versions before 27. Core Text draws COLRv1 on 27.0.1; which
  release first did is not established, and the app declares no minimum.

## Decided with this design

1. App size: +5.0 MB on macOS, +10.7 MB on Linux.
2. The fork starts here, in `vendor/`, and CI builds with it.
3. Text-style symbols (`☺`, `❤`) show as Noto's colour emoji.

## Open

- Who records Noto as Loaf's emoji set in the design system.
