![loaf chat in light and dark: signing in, a channel's messages, and a voice call](docs/images/banner.png)

# loaf chat

loaf chat is a high-performance, opinionated [Matrix](https://matrix.org)
client, written in Rust.

We fork dependencies before we accept mediocrity.

loaf is early in its life, and it doesn't support many of Matrix's features.
Before you build on it or move your people to it, know that:

- **Some features may never come.** loaf supports the parts of Matrix we want to
  use.
- **loaf may break the specification** where we disagree with it.
- **loaf may add its own protocols** on top of Matrix.
- **loaf doesn't aim to be fully compatible with other clients.** Some of what
  you do in loaf may not show up, or work, for people using something else.
- **loaf may weaken Matrix's privacy guarantees around anonymity.** For example,
  we plan to show YouTube previews and play GIFs inline. Loading those can show
  your IP address to the site they come from.

Security is where we don't improvise. loaf will never implement security
protocols itself, and will never change the cryptography in a dependency it
forks.

## Releases and platforms

loaf ships small upgrades, often. Treat every build as experimental.

| Platform | Support |
|---|---|
| macOS (Apple silicon) | Full |
| Linux | Full |
| Windows | Best effort: builds may break more often. The Rust app doesn't run there yet; that's in progress. |
| iOS | Planned |

## How it's written

loaf is written by real software engineers using AI. Code quality matters to us,
and every pull request from here on is read by a human.

Some of the early code wasn't fully reviewed, so expect a lot of churn as we
improve it.

## What works today

- **Signing in** with your browser (OAuth 2.0 or SSO) or a password, whichever
  your server offers.
- **Spaces, channels and direct messages**, kept up to date as they change.
- **Plain text messages**: read a room's history, send, and retry a message that
  failed.
- **Voice channels**: see who's in a call, hop in, and set the volume of each
  person. Encrypted rooms have encrypted calls.
- **Webcams and screen sharing**, with the screen's sound. Sharing from Linux needs
  Wayland. Video is encoded and decoded in hardware where your machine can do it.
- **Updates** that download quietly and go in when you restart.

Missing today: images and files, replies, reactions, editing, notifications,
unread counts, and verifying a device or recovering its encryption keys. A
message loaf can't draw shows as its raw JSON.

## Get it

Downloads are at **[get.loaf.moe](https://get.loaf.moe)**. The version there now,
0.1.33, is the older Flutter app, whose code is on the
[`main`](https://github.com/Loaf-moe/loaf-chat/tree/main) branch. The first
release of this Rust app will replace it on macOS and Linux. Until then, build it
from source.

## What your server needs

| | Needed for |
|---|---|
| Simplified Sliding Sync (MSC4186) | Everything: loaf can't sync without it |
| A LiveKit call backend (MSC4143, MSC4195) | Joining calls |

[docs/mscs.md](docs/mscs.md) lists every MSC loaf uses.

## Build it

[mise](https://mise.jdx.dev) installs the toolchain and runs every task.

```sh
git clone https://github.com/Loaf-moe/loaf-chat.git
cd loaf-chat
mise trust
mise install
```

Then install the system libraries, once.

On macOS, with Xcode and [Homebrew](https://brew.sh) installed:

```sh
mise run macos-deps
```

On Linux (this task is for Ubuntu, and lists the packages to look for on other
distributions):

```sh
mise run linux-deps
```

And run the app:

```sh
mise run desktop
```

## Work on it

| Task | What it does |
|---|---|
| `mise run setup` | Runs the checks before every commit |
| `mise run check` | Formatting, lints, build and tests: the same checks as CI |
| `mise run test` | The tests alone |
| `mise run fmt` | Formats the code |
| `mise tasks` | Lists everything else |

| Where | What's in it |
|---|---|
| `crates/loaf-core` | Everything that talks to Matrix: sign-in, rooms, messages, calls. No UI. |
| `crates/loaf-desktop` | The desktop app, drawn with [GPUI](https://www.gpui.rs) |
| `crates/loaf-codecs` | Video encoding and decoding, and call audio |
| `crates/loaf-ffi` | Where the Swift bindings for the iOS app will go |
| `crates/loaf-release` | Writes and signs the update feed |
| `vendor` | Dependencies we've forked |

Start with the
[architecture](docs/superpowers/specs/2026-11-21-rust-rewrite-architecture-design.md),
then the [Rust style](docs/rust-style.md) and
[documentation](docs/documentation.md) guides. Each feature has its own design in
[docs/superpowers/specs](docs/superpowers/specs).

## License

[AGPL-3.0-only](LICENSE). Copyright © 2026 Christopher Thomas and Christian
Hoeppner. The code in `vendor` is Apache-2.0.
