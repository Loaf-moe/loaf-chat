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
or when it is written more than once. A repeated sentence with a blank in it
is a function in the feature's `copy.rs`: `looking_for(name)`.

Text shown in one place stays inline, beside the view that shows it.

Constants sit at the top of their file or module, after the `use` lines and
before any other item.
