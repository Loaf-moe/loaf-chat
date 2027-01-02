# Desktop messages module

**Why.** One place to read and change everything the app says.

**Goal.** Every label and sentence the desktop app shows is in
`crates/loaf-desktop/src/messages.rs`.

**Not in this change.** Translations or a locale setting. Any change to
what the app says. An error's own `Display` text, core's and the bridge's:
it goes to logs, and the start-failure page shows it whole as the detail
under the heading. The device name the homeserver stores
(`startup.rs`), which other clients show. The app's name in the window
title and the app menu (`identity::APP_NAME`).

## Approaches

- **One Rust module** (chosen). A typo or a missing message fails the build,
  and it adds no dependency.
- **A YAML file read through `rust-i18n`.** gpui-component already brings the
  crate in, and another language would be more entries. A missing key shows
  on screen as the key. Chris chose the module; moving it into YAML later is
  a second pass over one file.

## Design

- `messages.rs` is a public module of `loaf-desktop` in sections: text used
  everywhere (the retry button, a banner's dismiss tooltip, the menu's quit
  item), the brand panel, a person's status, then one per screen in the
  order the app shows them: start failure, sign-in, first sync, shell.
- Wording that differs by platform (the keychain's, the Secret Service's
  or Credential Manager's causes, "This Mac" or "This computer") is in
  `messages/macos.rs`, `messages/linux.rs` and `messages/windows.rs` under
  the same names. `messages.rs` declares each behind its `cfg` and gives
  out the one that is built, so a caller reads `messages::NO_CAMERA_HERE`
  on every platform.
- A message with nothing filled in is a `pub const`. A message that names
  something (a server, a provider, a count) is a `pub fn` taking it and
  returning the `String`.
- A message chosen by an error is a function taking the error:
  `password_error`, `browser_error`, `discover_error`, `discover_banner`,
  `restore_banner`. Each holds the match from the error's variants to
  their sentences. `lacks_feature` does the same for a missing feature.
- Views, startup, the app menu and the components in `ui/` that say
  something (the brand panel, a person's status, the rail's Home tile, a
  banner's dismiss button) read their text from it.
- `lookup_host` and `username_prefill` read a typed user id and say
  nothing; they are in `features/sign_in/server_entry.rs`.
- Names a person never reads stay where they are: element ids, debug
  selectors, log lines.
- Tests name the app's own text through `loaf_desktop::messages`; the
  integration tests' `support.rs` builds an element's debug label from its
  kind and the message. Text a test's mock server or fixture supplies is
  typed in the test.

## Tests

The module's unit tests cover what it works out: a wrong password names the
id as the server reads it, and a cause from core becomes a sentence.
