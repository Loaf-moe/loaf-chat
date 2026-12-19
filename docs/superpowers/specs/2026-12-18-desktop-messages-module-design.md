# Desktop messages module

**Why.** The desktop app's on-screen text is in three `copy.rs` files (sign-in,
first sync, shell) and typed into a few views. One place to read and change
everything the app says.

**Goal.** Every label and sentence the desktop app shows is in
`crates/loaf-desktop/src/messages.rs`.

**Not in this change.** Translations or a locale setting. Core's error
`Display` text, which goes to logs. Any change to what the app says.

## Approaches

- **One Rust module** (chosen). A typo or a missing message fails the build,
  and it adds no dependency.
- **A YAML file read through `rust-i18n`.** gpui-component already brings the
  crate in, and another language would be more entries. A missing key shows
  on screen as the key. Chris chose the module; moving it into YAML later is
  a second pass over one file.

## Design

- `messages.rs` is a public module of `loaf-desktop` with one section per
  screen, in the order the app shows them: start failure, sign-in, first
  sync, shell.
- A message with nothing filled in is a `pub const`. A message that names
  something (a server, a provider, a count) is a `pub fn` taking it and
  returning the `String`.
- A message chosen by an error is a function taking the error:
  `password_error`, `browser_error`, `discover_error`, `discover_banner`,
  `restore_banner`, `lacks_feature`. Their matches move from `copy.rs` as
  they are.
- The three `copy.rs` files are deleted. `lookup_host` and `username_prefill`
  read a typed user id and say nothing, so they move to `features/sign_in`.
- Text typed into views moves in: the sign-in titles and buttons
  ("finish in your browser", "which server?", "cancel", "back", "continue",
  "back to <home>", "sign in", "signing in"), the countdown's
  "try again in <n>s", and the start-failure headings.
- Names a person never reads stay where they are: element ids, debug
  selectors, log lines.
- Integration tests name on-screen text through `loaf_desktop::messages`
  where the text is the app's own. Text a test's mock server supplies stays
  in the test.

## Tests

No new tests: the change moves text. `mise run check` passes with the tests
there are.
