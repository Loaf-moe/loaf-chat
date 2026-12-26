# Sign-in and session: Core

Phase 1, step 1 of the rewrite (architecture spec, "Order of work"): the
session area of `loaf-core` over matrix-sdk, plus the `SecretStore` and
`AuthBrowser` platform ports with a test double for each. Desktop, iOS and CI
are later steps with their own specs; this one defines only the API they call
and the two ports they implement.

Built from scratch: the Dart app is not a reference. The rules below are
this design's own, on the Matrix spec.

## Why

Every later feature needs a signed-in matrix-sdk `Client`. This step gives
the shells one: find a server, sign in to it by browser or password, keep the
session across launches, and sign out.

## Shape

The core answers questions and makes transitions. It reports valid state and
offers only the transitions that state allows; its types rule out the rest.
It does no waiting or queuing for the UI: debouncing input, counting down a
rate limit, re-pointing to the server in a typed user id, and cancelling are
the UI's job. The UI reacts to state and calls transitions.

matrix-sdk is used directly. It is tested on its own mock server
(`MatrixMockServer`, feature `testing`), so the core has no Matrix trait of
its own.

## Goals

- Sign in to any homeserver by OAuth 2.0, SSO or password.
- Make invalid sign-ins unrepresentable: no sign-in before discovery, no
  password on a server that doesn't take one, OAuth and SSO never offered
  together.
- Restore a stored session at start, signed in, with no network.
- Keep tokens in the platform keychain and the SDK store encrypted at rest.
- Sign out, wiping local data even when the server can't be reached.

## Non-goals

| | Where it goes |
|---|---|
| Debounce, countdown, re-pointing from a typed user id, cancel buttons | The shells: they react to the state and errors below |
| Starting `SyncService`, sync state, MSC4186 | Sync and the room list (phase 2) |
| `trust` on `SignedIn` | Sync: device keys only load once sync runs |
| `SoftLoggedOut` and `SessionRevoked` | Sync: they're detected on authenticated requests. Until then a token the server refuses to refresh signs out |
| Removing the pusher on sign-out | iOS push |
| Clearing downloaded media on sign-out | Media |
| The SDK's cross-process refresh lock | The Notification Service Extension |
| Log files | The shells' steps; this step only emits `tracing` events |
| Screens, copy, device names, platform `SecretStore`/`AuthBrowser` | Desktop and iOS steps |

## Approaches

| | Shape | Trade-off |
|---|---|---|
| A | Sign-in and session keeping over a Matrix port; the adapter wraps matrix-sdk, a fake drives the logic tests | A trait and a fake buy deterministic timing tests on paused tokio time |
| **B (chosen)** | The session calls matrix-sdk directly; every test goes through matrix-sdk's mock server | Fewer types; the mock server is a real socket on real time |
| C | A, with discovery over hand-rolled HTTP | Only needed to tell discovery failures apart, which isn't wanted: one "couldn't reach" is enough |

A was chosen first, for paused-time tests of debounce, countdown, cancel and
late answers. Those moved to the UI ("Shape"), so the core has no timing left
for paused time to test, and A's port and fake would only restate
matrix-sdk. B is chosen. The architecture spec's "Platform ports" now keeps
ports for what differs per platform only.

## Public surface

```rust
let core = Core::start(CoreConfig {
    data_dir,                // each matrix-sdk store is a directory in it
    device_name,             // shown to other sessions; the shell builds it
    platform: Platform { secrets, auth_browser },
}).await?;                   // Result<Arc<Core>, StartError>; restore is done
let session = core.session();
session.set_app_state(state).await   // Foreground | Background; Background closes the store

let states = session.state();         // SessionStates
states.get()                 // SessionState, now
states.next().await          // Option<SessionState>; the first is the current state, then each change

signed_out.discover(input).await     // Result<Server, DiscoverError>

account.user()               // &UserId
account.device()             // &DeviceId
account.sign_out().await             // never fails visibly
account.device_key()         // &str: this device's ed25519 key
account.display_name().await         // Result<Option<String>, ProfileError>

server.name()                // the host as typed, never the delegated base URL
server.password_sign_in()    // Option<PasswordSignIn>, a clone
server.browser_sign_ins()    // Vec<BrowserSignIn>, clones

password.sign_in(user, password).await   // Result<(), PasswordError>
browser.name()                            // provider name, or the server's for OAuth
browser.sign_in().await                   // Result<(), BrowserError>

UserId::try_from(text)       // Result<UserId, InvalidUserId>; whitespace around it ignored
user_id.server_name()        // "example.org", with any port: what the UI prefills
```

`UserId` is always a well-formed id: built from typed text through
`TryFrom<&str>`, from the server through matrix-sdk's checked id, and from
the secret store through the same `TryFrom` (one that fails is a corrupt
session). A plain username is `Err(MissingAt)`, so a UI prefilling the server
uses `.ok()`.

```rust
enum SessionState {
    SignedOut(SignedOut),    // where signing in starts
    SignedIn(Account),       // the account, and what can be done with it
}

signed_out.restore_error()   // Option<RestoreError>: why the stored session didn't sign in at start
```

`restore_error` is why the session stored on this device didn't sign in when
the core started, read from the session's state each time it is called, so a
`SignedOut` handed out earlier gives the current answer. It is `None` on a
first launch and after any later sign-out. A sign-in attempt clears the
restore error as it starts, whether it then succeeds, fails or is dropped;
the session publishes `SignedOut` with none, and publishes nothing when
there was none. An attempt that returns before it starts (another sign-in
under way, empty fields) leaves it in place. The session publishes either
signed in with a login or signed out with an optional `RestoreError`, so a
signed-in state holds none.

**Each state carries its handle.** `discover` is on `SignedOut`, and
`sign_out`, `device_key` and `display_name` are on `Account`, so the only way
to reach a call is to be handed the state it is valid in. A handle can
outlive its state: the UI may keep an `Account` after the server ended the
session, or a `SignedOut` after signing in. Its calls then say so
(`ProfileError::SignedOut`, `DiscoverError::NotSignedOut`), and `sign_out`
does nothing. What an `Account` carries itself (`user`, `device`,
`device_key`) is what it was signed in with, and never fails. An `Account` is one sign-in, told
apart by its device id: after signing out and in again, the old `Account`
is still signed out, and its `sign_out` leaves the new one alone.

**Errors are rich.** Every answer a UI acts on differently is its own variant,
so no UI parses a string; whatever has no variant still arrives whole. Causes
shared between operations are shared types, converted with `From`.

```rust
enum DiscoverError { NotAServer, CouldntReach(Unreachable), NotSignedOut }

enum InvalidUserId { MissingAt, EmptyUsername, MissingServer, HasSpaces }

/// Why a sign-in didn't start, the same for every way of signing in.
enum NotStarted { Busy, NotSignedOut }

enum PasswordError {
    NotStarted(NotStarted),
    Empty(EmptyFields),                    // Username | Password | Both; nothing sent
    WrongPassword,                         // M_FORBIDDEN
    InvalidUsername,                       // M_INVALID_USERNAME
    Account(AccountError),
    RateLimited { retry_after: Duration }, // M_LIMIT_EXCEEDED
    Refused(Refusal),
    CouldntReach(Unreachable), CouldntFinish(FinishError),
}

enum BrowserError {
    NotStarted(NotStarted),
    Cancelled,
    BrowserDidntOpen { message: String },  // the platform's reason, kept whole
    Declined,                              // OAuth access_denied on the provider's page
    RegistrationRefused,                   // no dynamic registration, or loaf refused
    Account(AccountError),
    ProviderDidntFinish,                   // token, code or callback refused
    CouldntReach(Unreachable), CouldntFinish(FinishError),
}

/// Why the server gave no Matrix answer.
enum Unreachable {
    Connect,                               // DNS, refused, or TLS
    Timeout,
    NotMatrix,                             // something answered, not as Matrix
    Status { code: u16 },                  // e.g. 502 from its proxy
}

/// Why a sign-in the server may have accepted couldn't be kept here.
enum FinishError {
    Sdk { message: String },               // matrix-sdk's store or session set-up
    Secrets(SecretStoreError),
    SyncSetup(SyncSetupError),             // sync couldn't be set up on the new store
}

/// Why the session stored on this device didn't sign in at start.
enum RestoreError {
    SecretStore(SecretStoreError),         // reading the session or passphrase errored
    Unreadable(CorruptSession),            // how and where it doesn't parse; never a stored value
    NoPassphrase,                          // the session is stored, its store's passphrase isn't
    StoreWontOpen { message: String },     // the Matrix store wouldn't open
    SessionRefused { message: String },    // the open store wouldn't take the session
    KeysMissing,                           // the Matrix store lacks the session's keys
    SyncSetup(SyncSetupError),             // sync couldn't be set up on the store
}

/// What is wrong with the stored session's text.
enum CorruptSession {
    Json(JsonFault),                       // { problem, line, column }
    UserId(UserIdFault),                   // { reason }: the rule its user id breaks
}
enum JsonProblem { Unread, NotJson, WrongShape, CutShort }

/// Why sync couldn't be set up on the account's store, by what failed,
/// each with the SDK's own text.
enum SyncSetupError {
    SyncService(SyncFailure),              // RoomList, EncryptionSync or Supervisor { message }
    RoomList { message: String },
    Store { message: String },
}

enum ProfileError {
    SignedOut,                             // the account's handle outlived it
    CouldntReach(Unreachable),
    Refused(Refusal),
    Sdk { message: String },
}

/// A server's refusal that has no variant of its own, kept whole.
struct Refusal { pub code: String, pub message: String }

enum StartError { Runtime(io::Error), DataDir(io::Error) }

/// What the server said about the account itself, the same for every way
/// of signing in, mapped in one place.
enum AccountError {
    Deactivated,                           // M_USER_DEACTIVATED
    Locked,                                // M_USER_LOCKED
    ServerFull { admin_contact: String },  // M_RESOURCE_LIMIT_EXCEEDED
}
```

`Core::start` is async and resolves once restore has finished, so a shell
opens on the right screen with no flash of sign-in. `Core` has only
`session()`; the session has `set_app_state`: `Background` closes the Matrix store
(`Client::pause`) and `Foreground` reopens it. The session keeps the state
last reported. A sign-in under way keeps its store open, since it needs it;
one that finishes in the background closes its store as it publishes
`SignedIn`. iOS must report `Background` before it suspends the app, and a
shell reports it on quit.

**Runtime.** `Core::start` builds a multi-threaded tokio runtime the core
owns (architecture spec, "Runtime"). Every public `async fn` spawns its work
there and awaits the task, so its future runs on any executor, GPUI's and
Swift's included, and none needs tokio. Dropping that future aborts the task
(`discover`, `display_name`, and a sign-in the server hasn't
answered yet); `Core::start`, `sign_out`, `set_app_state` and a sign-in the
server has answered go to the end even if the caller stops waiting. Background tasks (the token watcher) spawn on it too. Dropping the
last `Arc<Session>` drops the signed-in client inside the runtime's context,
since matrix-sdk's store pool needs a reactor to close, then stops the
runtime without waiting (`shutdown_background`), so the core can be dropped
on any thread.

`device_key` and `display_name` are what a settings screen shows for the
account: the session key other clients list for this device, and the
account's name. The key is read from the store once, at sign-in, and kept
with the session. `display_name` is an authenticated request, so it is also
how the token refresh below is reached until sync exists.

**Handles are shared.** Every handle's calls take `&self`, so a sign-in that
failed is tried again on the same handle, and the same API works from Swift,
where a handle is always a shared reference (UniFFI objects are `Arc`s):
`loaf-ffi` exports the handles as they are. The provider's name is on the
handle (`browser.name()`), so errors don't repeat it. The `Server` and its
handles are plain values; the UI drops what it no longer needs. A sign-in
handle used once an account is signed in is `NotSignedOut`. Dropping a
`sign_in` future cancels it until the server answers; after that the sign-in
completes and the UI learns of it from `SessionState` ("Keeping the
session").

## Rules

**Server input.** `discover` takes a server name, a URL, or a full user id.
It keeps only the host (with any port as typed), lowercased: from a URL, the
authority; from a user id, the part after the first `:`. Input with no
plausible host (empty, no dot and not `localhost`, containing spaces) is
`DiscoverError::NotAServer`, with no network call. The server is reached over
https, except in debug builds, where input starting with `http://` is reached
over http (a homeserver on the local network, or the tests' mock server).
Release builds never use http.

**Discovery** resolves the server with matrix-sdk and reads `/login` and the
OAuth server metadata, on a client with no store. A 404 for the metadata,
whatever its body, means the server has no OAuth: a proxy in front of the
server often answers a bare 404 instead of `M_UNRECOGNIZED`. Any other failure
is `CouldntReach` with its `Unreachable` cause: `Connect` or `Timeout` for a
network failure (found anywhere in the error's causes), `Status` for a 5xx or
a Matrix error, `NotMatrix` when what answered isn't a homeserver. A server that answers but offers no method loaf can use is a
`Server` with no password and no browser methods. `discover` on a
`SignedOut` kept from before signing in is `NotSignedOut`.

**Authentication methods.**
- **OAuth 2.0** (Matrix v1.15) when the server publishes its metadata. It is
  then the only browser method, named after the server, and any
  `m.login.sso` providers are not offered.
- Otherwise **SSO**, one `BrowserSignIn` per `identity_providers` entry, in
  the server's order, named by `name` or else `id`. `m.login.sso` listing no
  providers is one method, named after the server, with no provider id
  (`BrowserMethod::Sso`; a listed provider is `SsoProvider { id, name }`).
- **Password** wherever `/login` offers `m.login.password`.

**One sign-in at a time.** A `sign_in` that starts while another is running
fails at once with `NotStarted(Busy)`, and one that starts while signed in
fails with `NotStarted(NotSignedOut)`. Nothing waits.

**Password sign-in** signs in as `m.id.user` with the trimmed username and
requests a refresh token. An empty trimmed username, empty password or both
is `Empty` naming which, without a network call.
- `M_FORBIDDEN` → `WrongPassword`; `M_INVALID_USERNAME` → `InvalidUsername`.
- `M_USER_DEACTIVATED`, `M_USER_LOCKED`, `M_RESOURCE_LIMIT_EXCEEDED` →
  `Account(..)`, the last with the server's `admin_contact`.
- `M_LIMIT_EXCEEDED` → `RateLimited { retry_after }`: the server's delay
  (`retry_after_ms`, or the `Retry-After` header as a delay or a date)
  rounded up to whole seconds, at least 1 s, 30 s if it names none. The core
  sends `/login` itself with retrying off, once, and signs the client in from
  the response; matrix-sdk's login builder retries on its own, which would
  hide the limit from the UI. Sign-in clients keep retrying off until the
  next launch.
- Other server errors → `Refused(Refusal { code, message })`: the `errcode` (custom
  codes included) and the server's own text, or the HTTP status and its
  reason for a 4xx body that isn't a Matrix error. A 5xx body that isn't a
  Matrix error (a proxy's error page) or a network failure →
  `CouldntReach(..)`; a failure of matrix-sdk on this device →
  `CouldntFinish(Sdk)`.

**Browser sign-in** asks the `AuthBrowser` for its redirect URI, then:
- OAuth: registers loaf as a public client dynamically (each sign-in;
  nothing cached), opens the authorization URL, and finishes from the
  callback.
  OAuth has no device display name, so the server names the device from
  `client_name`.
- SSO: opens `/login/sso/redirect[/{idp}]` with the redirect, and signs in
  with the `loginToken` the callback carries (`m.login.token`), sent the same
  way as a password `/login`.

A browser the person closed is `Cancelled`; one that couldn't open is
`BrowserDidntOpen`; an OAuth callback with `access_denied` is `Declined`; a
server without dynamic registration, or one refusing loaf's, is
`RegistrationRefused` (before any page opens); a login token answered with one
of the account codes above is `Account(..)`; any other login token,
authorization code or callback the server refused, with a Matrix error or
without one, is `ProviderDidntFinish`.
Network failures are `CouldntReach(..)` as for passwords.

**OAuth client metadata:** `application_type: native`, `client_name: "Loaf
Chat"`, `client_uri: https://loaf.moe`, the authorization-code grant with the
redirect URI. A loopback redirect (`127.0.0.1`, `[::1]`, `localhost`) is
registered without its port, as the Matrix spec requires of native clients;
the authorization request uses the port. The shells' redirects: desktop
`http://127.0.0.1:<port>/callback/<secret>`; Apple `moe.loaf.chat:/callback`.

## Keeping the session

**Signing in.** Each sign-in attempt makes its store in a new directory of
the data directory, `matrix-` and 16 random letters and digits (about 82
random bits on a file system that ignores case), so no name is used twice
and an attempt never touches the store the stored session names. It signs in
on a client with its SQLite store there, end-to-end encryption on, encrypted
with a fresh random passphrase. The device's keys are made there at sign-in.
Starting an attempt clears the restore error, whatever the attempt then
does.

**The server's answer is the point of no return.** Before it, dropping the
sign-in stops it: nothing was issued, and its store stays in its directory
until the next launch or accepted sign-in deletes it. From the answer on
(the `/login` response, or the browser's callback for OAuth) a token may
exist on the server, so the rest runs in a task of its own to the end, and
the session is kept even if nobody is waiting any more. That task is spawned
with no `.await` after the answer arrives, so an abort can't land in
between. Once the server accepts:
1. Set the sync up on the new store.
2. Write `session`, which names the store's directory and holds its
   passphrase. This one write moves the stored session to the new store:
   before it, the old session and its store are as they were; after it, no
   other store is needed.
3. Delete every other store directory and the `store-passphrase` secret.
4. Publish `SignedIn`.

A failure in steps 1 or 2 logs the new token out (best effort, 15 s),
deletes the new store and is `CouldntFinish(..)`. A failed write in step 2
may still have replaced the old `session` in the secret store, and that one
can't come back.

A `/login` the server answers but the client won't take (matrix-sdk fails
to set the session up locally) logs out the token from that answer (best
effort, 15 s) before `CouldntFinish(Sdk { .. })`, so no token stays valid on
the server with nothing here to log it out.

Any other failure (refused, cancelled, the browser failing) closes the
attempt's client and deletes its store before returning.

**A crash** at any point leaves a state the next launch handles. Before
step 2 the old session restores from its store, and the attempt's
directory is deleted as a leftover. After step 2 the new session restores
from the new store, and the old directory is the leftover. A session is
never paired with another store's passphrase, since it holds its own.

**Store directories.** A store directory is `matrix` (a session stored
before sessions named their store) or `matrix-` and letters and digits.
`StoreName` holds only such names, so a name read back from the secret store
is always one plain path component inside the data directory. The core
deletes every directory in the data directory named like a store, whoever
made it. A launch deletes every store directory but the one the stored
session names, once it has read the session. When the secret store errors or
the session is unreadable, it deletes none. Sign-out, a lost token and a
launch with no session stored delete all of them and both secrets.

**A store the core deletes while its client is held is closed first**
(`Client::pause`, which waits for operations in flight). A dropped
attempt's client is never closed this way: its connections close when it
is dropped, and its directory is deleted later. A connection can outlive
either, and SQLite deletes a database's `-wal` and `-shm` files by path as
it closes; no directory name is used twice, so such a delete never reaches
another store. On Windows a delete while a file is still open fails, and
the next launch or accepted sign-in deletes what is left.

What `SecretStore` holds: `session` as JSON: the homeserver URL, user id,
device id, the device's ed25519 key, either the access and refresh tokens
or, for OAuth, the client id and its tokens, the store's directory name and
its passphrase. A session stored without the last two names `matrix`, and
its passphrase is under `store-passphrase`. A session that won't serialise
fails the write like any other `SecretStoreError`; nothing empty is stored.

**Restoring at start.** If `session` is present, build the client on the
store it names, restore it and set the sync up on it: `SignedIn` with no
network.
With no `session` stored, the core wipes whatever is left and starts
`SignedOut` with no `restore_error`. With a `session` stored, a launch
deletes nothing but the store directories other attempts left, whatever
stops the restore: it starts `SignedOut` with the
`RestoreError` and logs it, and the next launch tries again. A store that is
only locked (another copy of the app holding it) fails as `StoreWontOpen` or
`KeysMissing` and restores once it is free. The outcomes are a secret store
that errors (`SecretStore`: a store not running, missing its default
collection, not yet unlocked, or refused), a corrupt `session`
(`Unreadable`, which says how and where it failed
to parse, or the rule its user id breaks, and never quotes a value from the
session, which holds the tokens), a missing passphrase (`NoPassphrase`), a
store that won't open (`StoreWontOpen`) or won't take the session
(`SessionRefused`), a store whose device key isn't the
one in `session` (`KeysMissing`), and a store the sync can't be set up on
(`SyncSetup`). A store that is missing, or missing its key database, is what
a sign-out that couldn't delete the secrets, or a half-finished delete,
leaves behind; matrix-sdk restores onto it as a new, empty store and makes
new keys under the old device id, which the key check catches at this
launch and every later one, so the core never signs in on keys that aren't
the session's. Such a launch says `KeysMissing` until a sign-in, which
starts on a fresh store.

**Token refresh** is matrix-sdk's (`handle_refresh_tokens`). On the client's
session changes, refreshed tokens are written to `SecretStore` at once.
matrix-sdk doesn't persist tokens, so `SecretStore` holds the only copy: a
write that fails keeps the session and is tried again after 1 s, then at
twice the wait each time up to 60 s, on the next refresh, and when the app
goes to the `Background`, always with the tokens the client holds then.

matrix-sdk reports a rejected token the same way whether the server refused
the refresh or was never reached (for password and SSO sessions). So on that
report the core refreshes once more to learn which. Only a refusal wipes
local data and publishes `SignedOut`: a Matrix error with status 401 or 403,
OAuth's `invalid_grant`, or a rejected token with no refresh token to try.
Anything else (no connection, a timeout, a 5xx, a rate limit) keeps the
session, and the next authenticated request refreshes again.
A refresh in flight never changes `SessionState`.

**Signing out.** A second call while one is in flight does nothing, as does
one on an `Account` that is already signed out, and a sign-out runs to the
end even if its caller stops waiting. The core
logs out on the server (best effort, 15 s timeout), then always deletes
every store directory and both `SecretStore` entries and publishes `SignedOut`. A
wipe step that fails is logged and the rest still run.

## Platform ports

In `loaf-core::ports`, held as `Arc<dyn Trait + Send + Sync>`, using
`async-trait` (UniFFI's documented form for async traits). They exist because
the keychain and the system browser differ per platform and matrix-sdk
provides neither.

```rust
trait SecretStore {
    async fn get(&self, key: &str) -> Result<Option<String>, SecretStoreError>;
    async fn set(&self, key: &str, value: &str) -> Result<(), SecretStoreError>;
    async fn delete(&self, key: &str) -> Result<(), SecretStoreError>;
}

/// Why the platform's secret store couldn't be used.
enum SecretStoreError {
    NotRunning,                 // no store service to talk to
    NoDefault,                  // no default collection or keychain
    Locked,                     // still locked after asking to unlock
    Denied,                     // the person or platform refused access
    PromptFailed,               // the unlock prompt ended without an answer
    Other { message: String },  // anything else, in the platform's words
}

trait AuthBrowser {
    /// Where the provider sends the browser back to. Desktop binds its
    /// loopback listener here, so the port is known; Apple returns its
    /// callback scheme.
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError>;
    /// Opens `url` and resolves with the URL the browser came back to.
    /// Dropping the future closes the pending page.
    async fn authenticate(&self, url: Url) -> Result<Url, AuthBrowserError>;
}

/// `message` says why, from the platform's own error.
enum AuthBrowserError { Cancelled, CouldntOpen { message: String } }
```

## Inside

- `session.rs`: ids and the public re-exports.
- `session/state.rs`: `SessionState`, `SessionStates`, and the handles the
  states carry, `SignedOut` and `Account`.
- `session/server.rs`: input parsing and the method rules (pure).
- `session/sign_in.rs`: `Server`, `PasswordSignIn`, `BrowserSignIn`.
- `session/error.rs`: every public error type.
- `core.rs`: `Core`, `AppState`, and the runtime the core owns.
- `session/sdk.rs`: the only file that touches matrix-sdk types: building
  clients, discovery, the sign-ins, error mapping, session conversion, and
  `MatrixClient`, which the rest of the core holds in place of `Client`: its
  stores, logout, device key, display name and token changes (`TokenChange`:
  `Refreshed` or `Rejected`).
- `session/lifecycle.rs`: `Session` itself, the account on this device:
  `discover`, committing a sign-in, restore, refresh persistence and
  sign-out. It publishes who is signed in; `SessionStates` turns that into
  `SessionState`s with their handles.
  `Core` holds it as `Arc<Session>`; every handle holds the same `Arc`.
- `session/stored.rs`: the `session` secret and `StoreName`.
- `ports/`: `SecretStore`, `AuthBrowser`.

SDK errors are mapped to the error enums above in one place. The scaffold's
lint policy applies. Tokens, passwords and the store passphrase are never
logged.

**Dependencies:** `matrix-sdk` 0.19.1 (`e2e-encryption`, `sqlite`,
`bundled-sqlite`, `rustls-aws-lc-rs`, defaults off), `tokio` (with
`rt-multi-thread`), `eyeball`,
`thiserror`, `tracing`, `url`, `serde`/`serde_json`, `rand`, `async-trait`;
dev: `matrix-sdk`'s `testing` feature, `wiremock`, `tempfile`,
`tracing-subscriber`.

## Tests

Integration tests in `crates/loaf-core/tests/integration/`, one file per
flow, run against `MatrixMockServer` with real clients on temp dirs, plus
in-memory doubles for `SecretStore` and `AuthBrowser` (`loaf_core::fakes`,
behind the `test-support` feature). They drive the core through its public
surface only. The `session` secret is read as the JSON it is saved as, so the
tests pin the saved format that later versions must still read. The pure
helpers `retry_after` and `registered_redirect`, `UserId` and `EmptyFields`
are unit tests in their own modules. The doubles expose only their port: what a test
reads from the secret store it reads through `get`, and what it checks of
a page the browser opens it checks in that page's scripted step. Each test
checks one behaviour, and each rule gets at least one test.

Dependencies build optimized in the dev profile: unoptimized, the store's
PBKDF2 key (200,000 rounds), Olm key generation and SQLite take seconds per
sign-in, and the suite takes about twenty seconds instead of three.

**Server input:** names, URLs and user ids give the host; ports are kept as
typed; case and whitespace normalised; every prefix of a typed name, URL or
id gives `NotAServer` or a plausible host, never a panic.

**Server input** also: `http://` input is http only in debug builds.

**Discovery and methods:** a found server reports OAuth, SSO providers and
password as offered; OAuth hides SSO; SSO keeps the server's order and falls
back to the id for a name; no providers is one method; password only when
offered; a bare 404 for the OAuth metadata is a server without OAuth; an
unreachable server is `CouldntReach(Connect)`; a web server that isn't a
homeserver is `CouldntReach(NotMatrix)`; discover on a `SignedOut` from
before signing in is `NotSignedOut`.

**Password:** right credentials sign in and publish `SignedIn`; each empty
field case is `Empty` naming it, without a request; `M_FORBIDDEN` is
`WrongPassword`, and the same handle then signs in; `M_INVALID_USERNAME` is
`InvalidUsername`; each account code is its `Account` error;
`M_LIMIT_EXCEEDED` is `RateLimited` with the rounding above (and the request
is made once); other errors are `Refused` with the code (standard, custom, or
the HTTP status) and the text; a proxy's 502 page is
`CouldntReach(Status { code: 502 })`; `EmptyFields::of` names each case.

**Browser:** SSO and OAuth each sign in through the `AuthBrowser` double; a
closed browser is `Cancelled`; one that won't open is `BrowserDidntOpen`; a
refused login token is `ProviderDidntFinish`, with a Matrix error or a bare
403; a login token answered with an account code is `Account`; `access_denied` is `Declined`; a server without
dynamic registration is `RegistrationRefused` before any page opens; OAuth
retried after a cancel signs in; a loopback redirect registers without its
port.

**One at a time:** a sign-in during another is `Busy`; a sign-in after
success with another handle is `NotSignedOut`; dropping a sign-in before the
server answers stops it; one dropped after the answer is kept.

**App state:** `Background` closes the signed-in store; `Foreground` after
it opens the store again and `display_name` answers; a sign-in that finishes
in the background closes its store. A store is open while the process
holds a file in the store's directory open, which tests read from
`/proc/self/fd` on Linux and from `lsof` on macOS (its `/dev/fd` entries
don't link to their files). The files themselves don't tell: SQLite can leave a `-shm`
file behind after the last connection has closed. matrix-sdk hands each
connection to another thread to close, so the last file closes a moment
after `Client::pause` returns, and the tests wait for it.

**Keeping the session:** nothing stored starts signed out with no restore
error; a stored session restores signed in with the server unreachable and
keeps the device key made at sign-in; an `Account` that was signed out
answers `display_name` with `SignedOut`, and its `sign_out` leaves a later
sign-in alone; a first sign-in whose session write the secret store refuses
is `CouldntFinish(Secrets(..))`, logs the token out and leaves nothing; a
`/login` the client won't take (its store broken while the server answers)
logs that token out and is `CouldntFinish(Sdk)`; a `SecretStore` error at
start, a corrupt session, a missing passphrase, secrets with no store, a
store that lost its key database, or a store that won't restore each sign
out and leave the store and secrets alone; secrets with no store, or a store
without its key database, say `KeysMissing` at a second launch too; a store
held locked by another connection restores once it is free, with the same
device key; each failed restore gives its exact `RestoreError`; signing in
and out after a failed restore clears it, a sign-in the server refuses
clears it (for the `SignedOut` handed out before it too), and a sign-in with
an empty field keeps it; logs of a failed restore carry no token from the
stored session; refreshed tokens reach `SecretStore` (reached through
`display_name`); a refused write of them is tried again, and going to the
background writes them; a refresh the server couldn't answer keeps the
session; an unrefreshable token signs out and wipes; signing out wipes even
when server logout fails; a second sign-out in flight does nothing; signing
in again after signing out works; a signed-in core, fresh or restored, can
be dropped on a thread with no runtime.

**Store directories:** after a restore that failed on a locked store, a
refused password, a dropped attempt and a failed browser sign-in each leave
a device the next launch restores with the same device key; the dropped
attempt's directory is there until that launch, which deletes it; an
accepted sign-in leaves only its own store; a first sign-in that fails
leaves nothing; a session write the secret store refuses after a locked
restore is `CouldntFinish(Secrets(..))` and the next launch restores the
old session with the same device key; a session stored without a store name restores from
`matrix` with its passphrase under `store-passphrase`, and again after its
first refresh; an accepted sign-in after such a session leaves no `matrix`
directory and no `store-passphrase` secret; a `StoreName` is
`matrix` or `matrix-` and letters and digits, and nothing else (empty,
`.`, `..`, separators, absolute paths) parses; new names never repeat.

**Logs:** the `tracing` output of a password sign-in, refresh and sign-out,
an SSO sign-in and an OAuth sign-in contains no token, password, login
token, authorization code or passphrase.
