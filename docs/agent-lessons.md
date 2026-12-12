# Lessons for agents

What went wrong on the Linux desktop polish (title bar, icon, single
instance): eight review rounds and a night of tokens for a title bar. Read
this before starting UI work or a review loop.

## Look in the dependencies first

Most of the rework was building what gpui-component already had:

- `TitleBar` draws the Linux window buttons, follows the desktop's button
  layout and hides itself under server decorations. A hand-drawn band with
  controls came first and was thrown away.
- `gpui_component::Root` already wraps every window in `window_border`
  (shadow, resize edges). Adding it again doubled it.
- gpui-component derives its colours (lists, hover shades, scrollbars) only
  when a `ThemeConfig` is applied. Painting colours afterwards misses most of
  them. Register Loaf's themes as `ThemeConfig`s (`Theme::register`).

Before writing a widget or a theme path, read the dependency's source under
`~/.cargo/registry/src/`. Our control variants wrap gpui-component's, so the
theme must reach gpui-component globally.

## Write it the way review will ask for, the first time

These came back as findings round after round. Apply them while writing:

- A component decides its own domain: whether it shows, what it reads, when
  it redraws. The parent adds it without conditions.
- Conversions are `From` impls; types build themselves; no adjacent
  positional bools (use a small struct).
- No parameter that every caller fills the same way, and none the callee
  ignores.
- A test asserts on output. A test that only "doesn't panic" is a finding.
- Workspace lints deny float arithmetic, `as` casts and
  unwrap/expect/panic outside tests. Plan colour or number conversions
  around that, or use the dependency's own (gpui-component's `to_hex`).

## Get decisions up front, in one batch

Ask the user every design question at the start: what the chrome looks
like, how tilers are detected (a name list, not runtime signals), how the
theme reaches gpui-component. Deciding them mid-review reversed earlier
fixes and cost whole rounds. An approval of a plan is a cursory read, not an
endorsement of every detail.

## Review loop: two rounds, then stop

- Round one: correctness, code quality and performance in parallel. Fix
  every Critical and Important finding and the cheap Minor ones in one
  batch, decided by the user in one question.
- Round two only if those fixes added behaviour, and scoped to the diff
  since round one, not the whole branch. A whole-branch review finds fresh
  nits every time.
- Stop when a round returns only nits. Fix the nits without another round.
  Never re-review wording.
- Check a reviewer's claim against the source before putting it to the
  user; several were half right.

## Run the gate once per batch

`mise run check` takes about three minutes. Run single tests while working
and the gate once before handing back, not after every step.
