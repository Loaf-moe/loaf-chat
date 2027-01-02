# Rust style

Rules for how code here is shaped, beyond what the lints check. How it is
documented is in [documentation.md](documentation.md).

## Make invalid states unrepresentable

A type can't be constructed from bad data. Its constructors (`new`,
`TryFrom`) check what they are given and return a `Result` saying why it was
refused, so every value of the type that exists is valid and nothing after
it checks again. `UserId` is the example: the only ways to make one check
it, so a `UserId` is always a well-formed id.

A type is never a partial version of a thing: no big object whose fields are
`Option`s waiting to be filled in, or whose methods only work once something
else has happened. A thing still being put together is a builder, which
becomes the real type once it has everything.

An operation is reachable only where it is valid. The handle that does
something comes from the state in which it can be done: a `PasswordSignIn`
comes from a `Server` that takes a password, and the `Account` that reads
the profile or lists rooms comes inside `SessionState::SignedIn`. There is
no way to get hold of it while signed out.

A handle can outlive its state, since Rust and Swift callers both hold
shared references to it. Its calls then return an error saying so; they
never act on whatever state came next.

Two kinds of thing are two types. A struct never carries an `is_*` flag
saying which kind it is, with fields that only mean something for one of
them: an enum has a variant per kind, and each variant holds only what that
kind has. What a space lists is `Child::Channel(Channel)` or
`Child::Space { space, joined, tree }`, and only the space has a tree under
it. A
`bool` or an `Option` that the rest of the code branches on to learn what
it is holding is a missing enum.

A thing has one type. Before adding a type, look for the one the crate
already has for that thing and use it: a room in a list is a `Channel`
whether Home or a space lists it. A second type that repeats the first with
a raw field or one extra state is the same thing written twice.

A dependency's value becomes ours once, where it is read. That one place
decides everything the SDK's value leaves open: what is left out (a room the
account is only invited to), what stands in for a blank name, which of our
types it is. Everything after it holds finished values and decides nothing
again.

When something can't be ruled out by types (a value from the user, an answer
from a server, a session the server ended after its handle was handed out),
the call returns a `Result` saying why: never ignore it silently.

## Conversions are `From` and `TryFrom`

An obvious conversion between two types is a `From` impl when it can't fail
and a `TryFrom` impl when it can, with the error giving back what couldn't
convert where that's useful: `From<AuthBrowserError> for BrowserError`,
`TryFrom<&str> for UserId` with `type Error = InvalidUserId`. Not
`into_*`/`to_*` methods for these.

A move that does I/O or waits is a method, since conversion traits can't be
async: `discover`, `sign_in`, `sign_out`.

## Constants

A value is a named constant when it is the app's identity (its name and
reverse domain, in `identity.rs`), when it must match something outside the
code (a URL scheme, a Keychain service, a font family, the default server),
or when it is written more than once.

A platform's codes (a Keychain `OSStatus`, an errno, an HTTP status) are
written by the name the platform gives them, taken from the crate that
binds it: `objc2_security::errSecAuthFailed`, never `-25293`.

Everything the desktop app says on screen, except an error's own `Display`
text and the app's name (`identity::APP_NAME`), is in `messages.rs`: a `const`,
or a function for a sentence with a blank in it, `looking_for(name)`. Tests
name the app's text through it.

Constants sit at the top of their file or module, after the `use` lines and
before any other item. `messages.rs` groups its constants and functions by
where they show. Wording that differs by platform is in `messages/macos.rs`,
`messages/linux.rs` and `messages/windows.rs` under the same names, and
`messages` gives out the one that is built.

## No `unsafe`

The workspace forbids `unsafe_code`. A platform API (AppKit, Win32, D-Bus)
is reached through a crate that wraps it. Before any binding is written by
hand, crates.io is searched and the candidates are vetted: age, use, licence
and a read of the source. A young crate is pinned to an exact version.

## Screens are built from components

Everything a screen shows is a component in `ui/`: `Surface`, `Heading`,
`Subtitle`, `Button`, `TextField`. A component owns its colours, fonts, text
sizes and debug label, and reads them from the theme.

Feature code and `app.rs` lay components out (flex, gaps, padding, widths)
and wire their events. They never read a theme token or set a colour, font
or text size. A look with no component yet gets one, even with a single use.

## A type's name says what it is

A type is named with the noun for the thing, in Matrix's word or Loaf's:
`Room`, `Space`, `Channel`, `SyncReport`. A participle or an adjective
(`Listed`, `Kept`, `Observed`, `Open`) names a state, and no reader can say
what the value is.

A prefix is there only for a real difference in what the thing is. A space
inside a space is still a `Space`; where it sits is said by what holds it
(`Child::Space`), with no `Subspace` type beside `Space`. A prefix that says
where the value came from, or which list it sits in, is dropped.

A dependency having a type of the same name changes nothing. Ours gets the
right name, and the dependency's is written by its path where the two meet:
`matrix_sdk::Room`.

## A function's name says what it does

A function is named for its effect, starting with the verb:
`show_password_outcome`, `start_countdown`, `wipe`. The reader learns what
calling it changes without opening the body.

It isn't named for the event that calls it. `password_answered` says when
it runs; `show_password_outcome` says what it does.

A function does one kind of work, and its name covers all of it. Reading a
value, deciding whether it belongs, converting it and laying it out are
four kinds of work and four functions: `is_invite`, `Channel::try_from`,
`child_of`, `SpaceTree::rows`.

A function that needs several kinds of work done is a coordinator. Its body
is the list of steps, each a call to the function that does that step, and
it does none of the work itself:

```rust
SpaceTree {
    children: listed
        .filter(|room| !is_invite(room))
        .filter_map(|room| child_of(room, children, path))
        .collect(),
}
```

A body that filters, converts and recurses inline, with `continue`s between
them, is several functions that haven't been taken apart yet. A function
that lays rows out in order does only that: it doesn't also drop some,
rename others or guard against loops.

The name says what the caller gets, in the words of the thing: a tree's
`rows()`. A word for the mechanics (`flatten`, `process`, `handle`) says
how and leaves out what.

What a type can produce from itself is its method: `tree.rows()`, with no
free function taking the tree.

A getter is the noun it returns (`state`, `server`); a question starts with
`is_` or `has_`.

## Tests

Two kinds, and where a test lives says which it is.

A **unit test** checks one module's code on its own: no homeserver, no core,
no window. It sits at the bottom of that module, in
`#[cfg(test)] mod unit_tests`, and may use the module's private items.

An **integration test** starts the real core (and, in a shell, its window) on
test ports against a mock homeserver. It lives in the crate's
`tests/integration/` folder and sees only the crate's public API, as the
shells do. A check that needs a private item is a unit test of that item, or
the item is something the API should show.

Each crate has one integration test binary: `tests/integration/main.rs`
declares a module per flow (`password.rs`, `browser.rs`), and what they share
is in `support.rs`. Every other file directly in `tests/` would be another
binary to link. Fakes of the platform ports are public behind the crate's
`test-support` feature, which its own dev-dependency on itself turns on.

A shell's integration tests open the app's real window and read it as a
person does: they find buttons, fields and errors by their debug labels
(`button sign in`, `field username: alice`, `error: …`), never a view's
fields.

A test checks something the code works out: a branch, a calculation, a change
of state. A constant's value is stated once, where it is defined.

A test's name says the behaviour it checks: `wrong_password_says_so`.
`mise run test:unit` and `mise run test:integration` run each kind;
`mise run test` runs both.
