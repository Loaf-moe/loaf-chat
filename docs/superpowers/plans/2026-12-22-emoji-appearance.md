# One Emoji Appearance Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every emoji Loaf draws is Noto Color Emoji, on macOS and Linux, and stays selectable text.

**Architecture:** Noto ships embedded (COLRv1 on macOS, CBDT on Linux) and is the first font fallback of every Loaf type style. GPUI's macOS and Linux text systems are forked in `vendor/` so an embedded font can be a fallback and is painted in colour.

**Tech Stack:** Rust, gpui-pre 0.3.14 (Core Text on macOS, cosmic-text and swash on Linux), `[patch.crates-io]`.

**Spec:** `docs/superpowers/specs/2026-12-22-emoji-appearance-design.md`

## Global Constraints

- Workspace lints: no `unwrap`/`expect`/`panic`, float arithmetic or `as` casts outside tests; no `unsafe` in our crates (the vendored crates keep their own lints).
- Vendored sources are crates.io `gpui-pre-apple` and `gpui-pre-wgpu` 0.3.14, byte for byte, in the commit before the patch commit.
- Font files: `Noto-COLRv1.ttf` and `NotoColorEmoji.ttf` from googlefonts/noto-emoji `2D/fonts/`, font version 2.057. Family name `Noto Color Emoji`.
- A test checks something the code works out, never a constant against its literal.
- Comments and commits say what the thing does.

## Review Focus

- A text-style symbol the style's font lacks (`☺`) is drawn by Noto: Task 2 and 3 tests include it.
- An emoji followed by a letter: the letter returns to the style's own font (Tasks 2, 3).
- A fallback family that is not loaded at all still lets the primary font load (Tasks 2, 3).
- A character neither the style's font nor Noto has (`Ж` in Outfit) still gets a system font (Task 2).
- Copying a selected emoji sequence yields its Unicode (Task 4).

---

### Task 1: Vendor the fork, unpatched

**Files:**
- Create: `vendor/gpui-pre-apple/`, `vendor/gpui-pre-wgpu/` (copied from `~/.cargo/registry/src/*/gpui-pre-{apple,wgpu}-0.3.14`)
- Create: `crates/gpui-fork-tests/Cargo.toml`, `crates/gpui-fork-tests/src/lib.rs`
- Modify: `Cargo.toml` (`[patch.crates-io]`, workspace `exclude = ["vendor"]`)

- [ ] Copy both crates; add the patch entries; `cargo build -p loaf-desktop` succeeds with `Cargo.lock` naming the path sources.
- [ ] Confirm `mise run lint` leaves `vendor/` untouched (formatting and clippy cover workspace members only); if `cargo fmt --all` reaches it, say so before changing the task.
- [ ] Add the empty `gpui-fork-tests` crate (workspace member, `publish = false`, dev-dependencies on `gpui-pre`, `gpui-pre-wgpu`, and `gpui-pre-apple` on macOS).
- [ ] Commit: `build: vendor gpui-pre-apple and gpui-pre-wgpu 0.3.14 as the GPUI fork`.

### Task 2: macOS: an embedded font is a fallback and is painted in colour

**Files:**
- Add: `crates/loaf-desktop/assets/fonts/Noto-COLRv1.ttf`, `NotoColorEmoji.ttf`, `OFL-NotoColorEmoji.txt`
- Modify: `vendor/gpui-pre-apple/src/text_system.rs`, `vendor/gpui-pre-apple/src/open_type.rs`
- Test: `crates/gpui-fork-tests/tests/apple.rs` (`#![cfg(target_os = "macos")]`)

**Interfaces:**
- Produces: `apply_features_and_fallbacks` takes the memory source's fonts so `generate_fallback_array` uses a loaded font's own descriptor for a family it holds; `AppleTextSystemState::is_emoji` answers from the font's colour-glyphs trait.

- [ ] Write failing tests against `AppleTextSystem` with Outfit and `Noto-COLRv1.ttf` added and Outfit's fallbacks set to `Noto Color Emoji`, laying out `"a😀👨‍👩‍👧👍🏽🇯🇵1️⃣☺bЖ"`:
  - `an_embedded_fallback_draws_the_emoji`: every emoji glyph's run resolves to the Noto font id, `is_emoji` is true on each, one glyph per sequence; `a` and `b` are Outfit's and not emoji.
  - `a_character_neither_font_has_gets_a_system_font`: `Ж`'s run is neither Outfit nor Noto.
  - `an_emoji_rasterises_in_colour`: `rasterize_glyph` with `is_emoji` for 😀 returns pixels where some pixel has differing colour channels.
  - `a_missing_fallback_family_leaves_the_primary_font`: fallbacks `["No Such Family"]` still resolves Outfit and lays out `a`.
- [ ] Run them; they fail on the Noto assertions.
- [ ] Patch `open_type.rs` and `text_system.rs` as the Interfaces block says.
- [ ] Tests pass. Commit: `feat(gpui-fork): macOS draws an embedded colour font as a fallback`.

### Task 3: Linux: an embedded emoji font is kept as a fallback and picked first

**Files:**
- Modify: `vendor/gpui-pre-wgpu/src/cosmic_text_system.rs`
- Test: `crates/gpui-fork-tests/tests/cosmic.rs`

**Interfaces:**
- Produces: `load_family` keeps a family loaded as a fallback when it has no `m`; among faces of one family name, those from a binary source come first.

- [ ] Write failing tests against `CosmicTextSystem::new_without_system_fonts` with Outfit and `NotoColorEmoji.ttf` added, same text and same four behaviours as Task 2 (the system-font case becomes: `Ж` yields no Noto glyph and the line still lays out). Add `an_embedded_face_is_picked_over_an_installed_one` if a second face of the same family can be added from bytes with a different source; otherwise unit-test the ordering function inside the vendored file.
- [ ] Run; fail. Patch. Pass on this Mac if the crate builds here; otherwise state that CI is the first run.
- [ ] Commit: `feat(gpui-fork): Linux keeps an embedded emoji font as a fallback`.

### Task 4: Loaf text falls back to Noto

**Files:**
- Modify: `crates/loaf-desktop/src/ui/fonts.rs` (`pub const EMOJI: &str = "Noto Color Emoji"`, one more embedded file per platform, `pub fn emoji_fallbacks() -> FontFallbacks`)
- Modify: `crates/loaf-desktop/src/ui/text.rs` (`TextStyle::apply` sets the fallbacks), the window root in `ui/` (sets them for inherited text)
- Test: unit tests in `ui/text.rs` and `ui/selectable_text.rs`

- [ ] Failing tests: `a_type_style_falls_back_to_the_emoji_family` (an element styled by `TextStyle::Body.apply` resolves a text style whose fallbacks hold `fonts::EMOJI`); `an_emoji_sequence_copies_as_its_unicode` (select all of `"hi 👨‍👩‍👧"` in a `SelectableText`, selected text equals the input).
- [ ] Implement; pass. Commit: `feat(desktop): every type style draws emoji in Noto Color Emoji`.

### Task 5: Records and the gate

- [ ] Architecture spec: "The GPUI fork" lists `vendor/gpui-pre-apple` and the text-system patch. Design doc status: approved.
- [ ] `mise run lint`, build, and the nextest command from the brief: all pass.
- [ ] Bundle and run the macOS app (after `pgrep`), screenshot a message with a ZWJ sequence, a skin tone and a flag.
- [ ] Commit docs; request code review over every commit; fix findings.
