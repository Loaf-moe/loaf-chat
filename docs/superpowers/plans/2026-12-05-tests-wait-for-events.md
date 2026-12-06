# Tests wait for events, not time — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** No test in `loaf-core` or `loaf-desktop` sleeps, or delays a mock
response, to guess when the code has reached a point; each waits for the
event it means.

**Architecture:** One test helper per crate, `HeldResponse`: a wiremock
responder that tells the test when its request arrives and answers only
once the test releases it. Tests that "act while X is in flight" act between
`arrived()` and `release()`. Tests that "prove X didn't happen" wait for
the event that would have caused it (the store closing as the task drops,
a failed write, a later change the same task handles, the stale request's
connection closing), then assert. `FakeSecretStore` gains a
failed-write signal; `loaf-desktop` gains a `HangingServer` that reports
when a client abandons its request.

**Tech Stack:** Rust 1.100, tokio, wiremock 0.6.5 (`Respond`, `Mock`,
`up_to_n_times`), std `mpsc` (wiremock runs each server on its own thread
with its own runtime, so a responder may block).

**Spec:** none; this fixes test code found racy while porting
`loaf-desktop` to Linux (`2026-12-04-desktop-linux.md`). The rule:
a test waits for an event, never a length of time.

## Global Constraints

- No production behaviour changes. Test code only, plus `fakes.rs`
  (`#[cfg(test)]`-only fakes in `loaf-core`).
- Polling helpers (`eventually` in both crates) stay: they wait on a real
  condition. A deadline (`timeout(5 s)`, `eventually`'s 30 s) is a failure
  bound, not a timing guess, and stays.
- Each rewritten test is shown to still catch the bug it guards: a
  temporary mutation of the production code makes it fail, then is
  reverted. Nothing of the mutation is committed.
- Workspace lints (`-D warnings`, restriction); `unwrap` is fine in tests.
- Done means: `grep -rnE "sleep\(|set_delay\(" crates` finds only the two
  `eventually` poll loops, 10 full `cargo nextest run --workspace` runs
  are green, and `mise run check` passes.

## Files

| File | Change |
|---|---|
| `crates/loaf-core/src/session/tests.rs` | `HeldLogin` → `HeldResponse`; 6 tests rewritten |
| `crates/loaf-core/src/fakes.rs` | `FakeSecretStore::set_failed()` signal |
| `crates/loaf-desktop/src/test_support.rs` | `HeldResponse`, `HangingServer` |
| `crates/loaf-desktop/src/features/sign_in/tests/{password,browser,another_server}.rs` | 3 tests rewritten |

---

### Task 1: `HeldResponse` in `loaf-core`

`HeldLogin` (added for `a_login_the_client_wont_take_logs_its_token_out`)
mounts its own mock. The other tests need the hold on logout and refresh
too, mixed with `up_to_n_times`, so the caller builds the `Mock` and the
helper only supplies the responder.

**Files:** Modify `crates/loaf-core/src/session/tests.rs` (replace
`HeldLogin`/`HoldsLogin`).

**Interfaces — Produces:**
- `struct HeldResponse` with `fn new(answer: ResponseTemplate) -> (HeldResponse, HoldsResponse)`,
  `async fn arrived(&self)`, `fn release(&self)`.
- `struct HoldsResponse` implementing `wiremock::Respond`.

- [ ] **Step 1: Replace the helper**

```rust
/// An answer the test holds back: [`HeldResponse::arrived`] resolves once
/// the request reaches the server, and the server answers only after
/// [`HeldResponse::release`]. A test acts in that window knowing the
/// request is in flight, rather than guessing it from a sleep.
struct HeldResponse {
    /// Signalled by the server when the request arrives.
    arrived: Arc<Mutex<Receiver<()>>>,
    /// Lets the server answer.
    release: Sender<()>,
}

impl HeldResponse {
    /// A held `answer`, and the responder to mount it with.
    fn new(answer: ResponseTemplate) -> (Self, HoldsResponse) {
        let (arrived_sender, arrived) = channel();
        let (release, release_receiver) = channel();
        let held = Self {
            arrived: Arc::new(Mutex::new(arrived)),
            release,
        };
        let responder = HoldsResponse {
            answer,
            arrived: Mutex::new(arrived_sender),
            release: Mutex::new(release_receiver),
        };
        (held, responder)
    }

    /// Waits until the request has reached the server.
    async fn arrived(&self) {
        let arrived = Arc::clone(&self.arrived);
        spawn_blocking(move || arrived.lock().unwrap().recv().unwrap())
            .await
            .unwrap();
    }

    /// Lets the server answer.
    fn release(&self) {
        self.release.send(()).unwrap();
    }
}

/// The server side of [`HeldResponse`]. wiremock runs its server on a
/// thread of its own, so blocking here holds only the mock server.
struct HoldsResponse {
    /// What the server answers once released.
    answer: ResponseTemplate,
    /// Tells the test the request arrived.
    arrived: Mutex<Sender<()>>,
    /// Waits for the test to let it answer.
    release: Mutex<Receiver<()>>,
}

impl Respond for HoldsResponse {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        // A test that already failed has dropped its ends; answer anyway.
        self.arrived.lock().unwrap().send(()).unwrap_or_default();
        self.release.lock().unwrap().recv().unwrap_or_default();
        self.answer.clone()
    }
}

/// Mounts a held `login_ok` for `POST /login`.
async fn held_login(homeserver: &MockHomeserver) -> HeldResponse {
    let (held, responder) = HeldResponse::new(login_ok());
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(responder)
        .mount(&homeserver.mock)
        .await;
    held
}
```

In `a_login_the_client_wont_take_logs_its_token_out`, replace
`let login = HeldLogin::mount(&homeserver).await;` with
`let login = held_login(&homeserver).await;`.

- [ ] **Step 2: Run it**

Run: `mise x -- cargo nextest run -p loaf-core a_login_the_client_wont_take_logs_its_token_out`
Expected: PASS.

- [ ] **Step 3: Commit**

```bash
git commit -am "test(core): HeldResponse holds any endpoint, not only login"
```

### Task 2: `loaf-core` tests that act while something is in flight

**Files:** Modify `crates/loaf-core/src/session/tests.rs`.
**Consumes:** `held_login`, `HeldResponse` (Task 1).

- [ ] **Step 1: `sign_in_during_another_is_busy`**

```rust
#[tokio::test]
async fn sign_in_during_another_is_busy() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let login = held_login(&homeserver).await;
    let (core, first) = launch_and_discover_password(&homeserver, &device).await;
    let second = first.clone();

    let (first_result, second_result) = tokio::join!(first.sign_in("alice", PASSWORD), async {
        login.arrived().await;
        let second_result = second.sign_in("alice", PASSWORD).await;
        login.release();
        second_result
    });
    first_result.unwrap();
    assert_eq!(second_result.unwrap_err(), PasswordError::NotStarted(NotStarted::Busy));
    assert!(is_alice(&core));
}
```

- [ ] **Step 2: `a_sign_in_that_finishes_in_the_background_closes_its_store`**

```rust
#[tokio::test]
async fn a_sign_in_that_finishes_in_the_background_closes_its_store() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let login = held_login(&homeserver).await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;

    let (signed_in, ()) = tokio::join!(password.sign_in("alice", PASSWORD), async {
        login.arrived().await;
        core.session().set_app_state(AppState::Background).await;
        login.release();
    });
    signed_in.unwrap();
    assert!(is_alice(&core));
    eventually(async || !device.has_open_store()).await;
}
```

- [ ] **Step 3: `second_sign_out_in_flight_does_nothing`**

```rust
#[tokio::test]
async fn second_sign_out_in_flight_does_nothing() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    let (logout, responder) = HeldResponse::new(empty_ok());
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/logout"))
        .respond_with(responder)
        .expect(1)
        .mount(&homeserver.mock)
        .await;

    let alice = account(&core).unwrap();
    tokio::join!(alice.sign_out(), async {
        logout.arrived().await;
        alice.sign_out().await;
        logout.release();
    });
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}
```

(The second `sign_out` returns at once: `signing_out` is taken. If it
waited instead, it would wait for a logout it holds back, and the test
would hang to nextest's timeout — a failure, not a pass.)

- [ ] **Step 4: Run them**

Run: `mise x -- cargo nextest run -p loaf-core sign_in_during_another_is_busy a_sign_in_that_finishes_in_the_background_closes_its_store second_sign_out_in_flight_does_nothing`
Expected: 3 PASS.

- [ ] **Step 5: Prove each still catches its bug**, one at a time, reverting after each:
  - In `lifecycle.rs` `sign_in_on_fresh_store`, replace the `try_lock_owned` guard's
    `else { return Err(NotStarted::Busy.into()); }` body with `let guard = self.signing_in.clone().lock_owned().await;`-style waiting
    (simplest mutation: comment out the early return and take the lock with `.lock_owned().await`).
    Expected: `sign_in_during_another_is_busy` FAILS (second waits, then gets `NotSignedOut`).
  - In `set_signed_in`, delete the `if *app_state == AppState::Background { client.close_stores().await; }` block.
    Expected: `a_sign_in_that_finishes_in_the_background_closes_its_store` FAILS (eventually times out).
  - In `sign_out`, change `self.signing_out.swap(true, Ordering::SeqCst)` to `false`.
    Expected: `second_sign_out_in_flight_does_nothing` FAILS (logout expected 1, got 2, or the wipe races).

- [ ] **Step 6: Commit**

```bash
git commit -am "test(core): act inside a held request, not after a sleep"
```

### Task 3: `loaf-core` tests that prove something didn't happen

**Files:** Modify `crates/loaf-core/src/session/tests.rs`, `crates/loaf-core/src/fakes.rs`.
**Consumes:** `held_login`, `HeldResponse`.
**Produces:** `FakeSecretStore::set_failed(&self)` (async, resolves once a `set` has failed).

- [ ] **Step 1: `dropping_a_sign_in_before_the_server_answers_stops_it`.**
  The event: dropping the sign-in aborts its task, which drops its client
  and closes the store. Once the store is closed, nothing is left that
  could finish the sign-in; then the held answer is let through.

```rust
#[tokio::test]
async fn dropping_a_sign_in_before_the_server_answers_stops_it() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let login = held_login(&homeserver).await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;

    let sign_in = tokio::spawn(async move { password.sign_in("alice", PASSWORD).await });
    login.arrived().await;
    assert!(device.has_open_store());
    sign_in.abort();
    // The aborted task drops its client: the store closes with it.
    eventually(async || !device.has_open_store()).await;
    login.release();
    assert!(is_signed_out(&core));
    assert!(device.stored_session().await.is_none());
}
```

  `has_open_store` reads `/proc/self/fd`, so it sees the store file
  descriptors close when the client is dropped.

- [ ] **Step 2: `FakeSecretStore::set_failed`.** In `fakes.rs`, add a field
  and method, and notify in `set` where it fails:

```rust
    /// Signalled each time a `set` fails.
    set_failed: Notify,
```

```rust
    /// Resolves once a `set` has failed.
    pub async fn set_failed(&self) {
        self.set_failed.notified().await;
    }
```

```rust
        if failing_key {
            self.set_failed.notify_one();
            return Err(SecretStoreError::Unavailable);
        }
```

  (`notify_one` keeps a permit when nobody waits yet, so a failure that
  happens before the test awaits still resolves it.)

- [ ] **Step 3: `going_to_the_background_writes_tokens_the_secret_store_refused`**

```rust
#[tokio::test]
async fn going_to_the_background_writes_tokens_the_secret_store_refused() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.expires_first_token(refreshed_tokens()).await;
    device.secrets.fail_next_set_of(SESSION_KEY);
    account(&core).unwrap().display_name().await.unwrap();
    device.secrets.set_failed().await;
    assert!(!has_stored_refreshed_tokens(&device).await);

    core.session().set_app_state(AppState::Background).await;
    assert!(has_stored_refreshed_tokens(&device).await);
}
```

  (The first write retry is `FIRST_WRITE_RETRY` later; the assertion runs
  right after the failure, so it can't race the retry. Check the constant
  is at least 1 s; if it's shorter, say so in the report rather than
  sleeping.)

- [ ] **Step 4: `a_refresh_the_server_couldnt_answer_keeps_the_session`.**
  The event: the token watcher handles changes one after another in one
  loop. After the `Rejected` it must have kept the session, a later
  `Refreshed` reaches the secret store; had it signed out, the watcher
  would have returned and nothing would be written.

```rust
#[tokio::test]
async fn a_refresh_the_server_couldnt_answer_keeps_the_session() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    // matrix-sdk's own refresh, then the one that asks why it failed: both
    // reach a gateway error. The third, after the test asks again, works.
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/refresh"))
        .respond_with(ResponseTemplate::new(502).set_body_string("Bad Gateway"))
        .up_to_n_times(2)
        .mount(&homeserver.mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/refresh"))
        .respond_with(refreshed_tokens())
        .mount(&homeserver.mock)
        .await;
    homeserver.answers_display_name_after_an_expired_token().await;

    account(&core).unwrap().display_name().await.unwrap_err();
    eventually(async || homeserver.refreshes_asked().await >= 2).await;
    // Asked again, the token is refreshed; the watcher writes it only if it
    // kept the session through the gateway errors.
    account(&core).unwrap().display_name().await.unwrap();
    eventually(async || has_stored_refreshed_tokens(&device).await).await;
    assert!(is_alice(&core));
    assert!(device.store_dir().exists());
}
```

  `answers_display_name_after_an_expired_token` is the first two mocks of
  `expires_first_token` (401 for the old token, 200 otherwise), split out so
  this test can mount its own refresh answers; `expires_first_token` calls
  it, then mounts its `refresh`:

```rust
    /// Rejects alice's display name with the first access token as expired,
    /// and answers it for any other.
    async fn answers_display_name_after_an_expired_token(&self) {
        Mock::given(method("GET"))
            .and(path_regex(DISPLAY_NAME_PATH))
            .and(header("authorization", format!("Bearer {ACCESS}").as_str()))
            .respond_with(matrix_error(401, "M_UNKNOWN_TOKEN", "Token expired"))
            .mount(&self.mock)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(DISPLAY_NAME_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "displayname": "Alice" })))
            .mount(&self.mock)
            .await;
    }
```

  If the second `display_name` doesn't trigger a third refresh (matrix-sdk
  may treat the earlier failure as final for that token), stop and report
  what it does instead; don't fall back to a sleep.

- [ ] **Step 5: Run them**

Run: `mise x -- cargo nextest run -p loaf-core dropping_a_sign_in_before_the_server_answers_stops_it going_to_the_background_writes_tokens_the_secret_store_refused a_refresh_the_server_couldnt_answer_keeps_the_session refreshed_tokens`
Expected: PASS (the `refreshed_tokens*` tests guard the split helper).

- [ ] **Step 6: Prove each still catches its bug**, reverting after each:
  - In `core.rs` `run`, make `AbortOnDrop::drop` do nothing. Expected:
    `dropping_a_sign_in…` FAILS (store never closes; eventually times out).
  - In `write_refreshed_session`, return `true` without writing. Expected:
    `going_to_the_background…` FAILS.
  - In `watch_token_changes`, make `Rejected` always `return session.sign_out_locally().await;`.
    Expected: `a_refresh_the_server_couldnt_answer…` FAILS.

- [ ] **Step 7: Commit**

```bash
git commit -am "test(core): wait for the event that would have changed things, not a sleep"
```

### Task 4: `loaf-desktop` tests

**Files:** Modify `crates/loaf-desktop/src/test_support.rs`,
`features/sign_in/tests/password.rs`, `tests/browser.rs`, `tests/another_server.rs`.
**Produces:** `test_support::HeldResponse` (same API as Task 1),
`test_support::HangingServer` with `async fn start() -> Self`, `fn uri(&self) -> String`,
`async fn arrived(&self)`, `async fn abandoned(&self)`.

- [ ] **Step 1: `HeldResponse` in `test_support.rs`.** The same code as
  Task 1 Step 1 (`HeldResponse`, `HoldsResponse`), `pub`. `arrived` is
  called through `ports.block_on(...)` from GPUI tests, so it stays async.
  (Two copies: the crates share no test-support crate, and making one for
  60 lines isn't worth it.)

- [ ] **Step 2: `HangingServer`.** A server that accepts connections, never
  answers, and reports when the client hangs up, so a test can see a
  request was abandoned:

```rust
/// A server that never answers. It reports when a request arrives and
/// when the client gives up on it (closes the connection), so a test can
/// see a dropped request was really abandoned.
pub struct HangingServer {
    address: SocketAddr,
    arrived: Arc<Notify>,
    abandoned: Arc<Notify>,
}

impl HangingServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let arrived = Arc::new(Notify::new());
        let abandoned = Arc::new(Notify::new());
        let (on_arrival, on_abandon) = (Arc::clone(&arrived), Arc::clone(&abandoned));
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                on_arrival.notify_one();
                let on_abandon = Arc::clone(&on_abandon);
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 1024];
                    // Reads the request, then waits: 0 is the client hanging up.
                    while stream.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
                    on_abandon.notify_one();
                });
            }
        });
        Self { address, arrived, abandoned }
    }

    pub fn uri(&self) -> String {
        format!("http://{}", self.address)
    }

    pub async fn arrived(&self) {
        self.arrived.notified().await;
    }

    pub async fn abandoned(&self) {
        self.abandoned.notified().await;
    }
}
```

  (Runs on `Ports`' runtime via `ports.block_on(HangingServer::start())`.)

- [ ] **Step 3: `stale_lookup_is_dropped`.** The slow server becomes a
  `HangingServer`; after the fast lookup is found, wait until the slow
  request is abandoned — the stale lookup can then never report.

```rust
#[gpui::test]
fn stale_lookup_is_dropped(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (home, slow, fast) = ports.block_on(async {
        let home = Homeserver::new().await;
        home.offers_password().await;
        let fast = Homeserver::new().await;
        fast.offers_password().await;
        (home, HangingServer::start().await, fast)
    });
    let (screen, field, cx) = server_field(cx, &ports, &home);
    type_in(cx, &field, &slow.uri());
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    ports.block_on(slow.arrived());
    type_in(cx, &field, &fast.address());
    cx.executor().advance_clock(Duration::from_millis(400));
    eventually(cx, |cx| {
        lookup(cx, &screen, |lookup| matches!(lookup, Lookup::Found { .. }))
    });
    ports.block_on(slow.abandoned());
    cx.run_until_parked();
    let found = lookup(cx, &screen, |lookup| match lookup {
        Lookup::Found { server, prefill: _ } => server.name().to_owned(),
        _ => String::new(),
    });
    assert_eq!(found, fast.address().trim_start_matches("http://"));
}
```

  (`advance_clock` is GPUI's fake clock for the 400 ms debounce, not a
  real wait; it stays.)

- [ ] **Step 4: `double_press_starts_one`.** The second press is refused
  synchronously (`start_browser` returns unless the screen is `Choose`),
  so it is checked synchronously; the only later event is the first
  browser opening.

```rust
#[gpui::test]
fn double_press_starts_one(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, screen, cx) = choices(cx, &ports, vec![Step::Hold, Step::Hold]);
    let bounds = cx.debug_bounds("button continue with GitHub").unwrap();
    cx.simulate_click(bounds.center(), Modifiers::none());
    // The first press left the choices at once; the second finds none.
    assert!(cx.read(|cx| matches!(screen.read(cx).screen(), Screen::Browser { .. })));
    cx.simulate_click(bounds.center(), Modifiers::none());
    eventually(cx, |_| ports.browser.opened() == 1);
    assert_eq!(ports.browser.drops(), 0);
}
```

  (`drops() == 0`: a second start would have replaced the screen's task,
  dropping the first browser step. `choices` must return the screen
  entity; if it returns `_screen` today, bind it.)

- [ ] **Step 5: `running_disables_controls`.** Hold the login instead of
  delaying it. `password_form` takes the login answer as a
  `ResponseTemplate`; add `password_form_held(cx, ports) -> (Homeserver, Entity<SignInScreen>, HeldResponse, &mut VisualTestContext)`
  beside it that mounts a `HeldResponse::new(login_ok())` responder on
  `POST /login` the same way `answers_password` does, and:

```rust
#[gpui::test]
fn running_disables_controls(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (server, screen, login, cx) = password_form_held(cx, &ports);
    let (username, password) = fields(cx, &screen);
    type_in(cx, &username, "alice");
    type_in(cx, &password, "pw");
    click(cx, "button sign in");
    ports.block_on(login.arrived());
    cx.run_until_parked();
    assert!(cx.debug_bounds("button signing in…").is_some());
    click(cx, "button signing in…");
    login.release();
    let session = cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().session()));
    eventually(cx, |_| matches!(session.state().get(), SessionState::SignedIn { .. }));
    assert_eq!(ports.block_on(server.logins()), 1);
}
```

- [ ] **Step 6: Run them**

Run: `mise x -- cargo nextest run -p loaf-desktop stale_lookup_is_dropped double_press_starts_one running_disables_controls`
Expected: 3 PASS, and `stale_lookup_is_dropped` in well under a second
(it was 2.5 s+).

- [ ] **Step 7: Prove each still catches its bug**, reverting after each:
  - In `server_entry.rs`, keep the old lookup's task alive when a new one
    starts (e.g. push it into a `Vec` on the screen instead of replacing
    it). Expected: `stale_lookup_is_dropped` FAILS (never abandoned;
    eventually-style hang until nextest's timeout).
  - In `start_browser`, remove the `let Screen::Choose { .. } = &self.screen else { return; }`
    guard (match the server from `Screen::Browser` too). Expected:
    `double_press_starts_one` FAILS.
  - In `password.rs` (feature), skip the "signing in…" state. Expected:
    `running_disables_controls` FAILS.

- [ ] **Step 8: Commit**

```bash
git commit -am "test(desktop): hold requests and watch for abandoned ones, not sleeps"
```

### Task 5: Verify

- [ ] **Step 1:** `grep -rnE "sleep\(|set_delay\(" crates` — only the two
  `eventually` poll loops remain.
- [ ] **Step 2:** 10 full runs: `for i in $(seq 10); do mise x -- cargo nextest run --workspace --locked --no-fail-fast 2>&1 | grep Summary; done` — all green.
- [ ] **Step 3:** `mise run check` passes.
- [ ] **Step 4:** Report: each test's before/after, the suite's wall time
  before and after, and any test where the event couldn't be found (with
  what was tried).

## Deviations found while executing

- **`running_disables_controls`:** no `password_form_held`; `answers_password`
  and `password_form` take any `impl Respond`, so the held responder goes
  through the existing helper. The mutation that proves it is the button
  enabled while running (the `running` check in `submit_password` is a
  second guard behind the disabled button).
- **`stale_lookup_is_dropped`:** waiting for `abandoned()` alone passed
  with the lookup kept alive: the HTTP client's own 30 s timeout closed the
  connection. The wait has a 5 s failure deadline, so only a dropped lookup
  (which closes it at once) passes. The real mutation keeps the old task
  alive in `server_typed`, which replaces `Looking` with `Waiting` before
  `look_up` runs.
- **`double_press_starts_one`:** the second click never reached
  `start_browser`: after the first click the screen has redrawn and the
  button is gone. The test checks that synchronously, then drains with
  cancel. The `start_browser` guard can't be reached by clicks; a same-frame
  second call replaces the first attempt before it starts, which no test
  can tell from one press.
- **`second_sign_out_in_flight_does_nothing`:** disabling `signing_out`
  still passes: the second sign-out finds the client already taken
  (`take_if`) and does nothing. The flag's other job, keeping the token
  watcher's local sign-out out of a sign-out under way, has no test.
