# Documentation

How code is shaped is in [rust-style.md](rust-style.md); this file is how it
is documented.

Every item has a doc comment, public and private alike. The lints enforce
that one exists (rustc `missing_docs`, clippy `missing_docs_in_private_items`);
these rules say what goes in it.

## In general

- **Plain English, concise.** Say it in the fewest words that are still
  exact. One line is right when the name and types leave nothing to add.
- **Say what it does, not what it doesn't.** "Keeps the host and port", not
  "doesn't keep the path". Behaviour that is a no-op in some state is still
  something it does: "Returns at once if a sign-out is already running."
- **Don't restate the signature or narrate the implementation.** The reader
  can see the types and the body; the doc says what they can't see.
- Name other items as links: [`Account::close`].

## Methods and functions

A method's doc covers, in this order, whatever of these isn't obvious from
its name and types:

1. **What it does**: the first sentence, present tense, third person
   ("Signs out", "Returns the host").
2. **Inputs**: what each parameter means, its units, and what it accepts.
3. **Output**: what it returns, and what `None` or an empty value means.
4. **Side effects**: I/O, network requests, state it changes, observables it
   publishes, tasks it spawns, how long it can wait.
5. **`# Errors`**: for a `Result`, each case that returns `Err`.
6. **`# Requires`**: anything the caller must uphold that the type system
   doesn't enforce, and what happens if they don't.

```rust
/// Returns the host, with any port, lowercased, that `input` names. `input`
/// is a server name, a URL or a full user id, possibly half-typed; returns
/// `None` until it holds a plausible host.
pub fn parse_server(input: &str) -> Option<String>
```

```rust
/// Signs out. Logs this device out on the server, waiting at most 15 s, then
/// closes and deletes the account's store, deletes both secrets and
/// publishes `SignedOut`, whether or not the server answered. Returns at
/// once if a sign-out is already running.
pub async fn sign_out(&self)
```

```rust
/// Deletes the account's store.
///
/// # Errors
///
/// The store exists but couldn't be deleted.
///
/// # Requires
///
/// The account is closed ([`Account::close`]). On Windows an open store
/// can't be deleted, and this fails after retrying for 5 s.
async fn wipe(&self) -> Result<(), MatrixError>;
```

A trait method's doc is the contract every implementation keeps. An
implementation documents only what it adds to it.

## Types

- **Struct or enum**: what it represents or is for, in one line. Then any
  invariant it keeps that its fields' types don't express.
- **Field**: what it holds, with units; for an `Option`, what `None` means.
- **Variant**: the situation it stands for.
- **Constant**: what the value is used for, with its unit.

```rust
/// A signed-in session, as kept in the `SecretStore` under `session`.
pub struct StoredSession {
    /// The homeserver's base URL, after discovery.
    pub homeserver: Url,
    /// The refresh token; `None` when the server issued none.
    pub refresh_token: Option<String>,
}

/// How long a best-effort logout waits for the server.
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(15);
```

## Modules

Each file starts with a `//!` line saying what the module holds.
