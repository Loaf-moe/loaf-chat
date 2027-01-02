# Loaf Chat

Before UI work or a review loop, read `docs/agent-lessons.md`.

## Design rules

### Types

- **Errors are rich, everywhere.** Every outcome a caller would handle differently is its own variant: a typed enum, never a string to parse. Whatever has no variant of its own still arrives whole (code and text), so nothing is lost.
- **Bad states are unrepresentable.** Convert values into types that can only hold valid states, rather than checking flags or options at each use.
- **Types construct themselves.** A type builds itself from its inputs (`new`, `from_*`, `TryFrom`) rather than being assembled field by field by its callers.
- **Conversions go through `From`.** Mapping one type into another (an SDK error into a core error, a port error into a sign-in error) is a `From`/`TryFrom` impl, so `?` and `.into()` do the work.

### Names

- **Things are nouns.** A type, a component, and the module or file that holds it are named with the noun for the thing: `TitleBar` in `title_bar.rs`. Never a verb or a participle (`titled`, `Listed`).
- **Functions are verbs.** A function is named for what it does (`tell_running_copy`), never for the event that calls it (`password_answered`).
- **Our types get the plain name.** A Loaf type is named for what it is even when a dependency has a type of that name; the dependency's is written by its path (`gpui_component::TitleBar`, `matrix_sdk::Room`).

### Layers

- **Core** (`loaf-core`) holds the interfaces that report state and talk to Matrix. Its API is rich, so the UIs can build custom features on it without re-deriving Matrix rules.
- **Apps** render the UI and own UI state: debouncing, countdowns, navigation, what each screen shows.
- **Desktop features use Loaf components only.** Code under `features/` draws with components from `ui/`, never with gpui-component's widgets. Holding state a Loaf component runs on (gpui-component's `InputState` for an `Input`) is fine: that is state, and nothing is drawn with it. Loaf components in `ui/` build on gpui-component where it makes sense: look there first, and draw from GPUI primitives only where its widget doesn't fit the design system.

### Product

- **Errors say what failed.** Every error the user sees names the thing that failed and the cause, in its real terms (the server's name, the missing feature and its MSC, the error code): "loaf.example doesn't support Simplified Sliding Sync (MSC4186)". Someone who knows the system can fix it from the text alone; someone who doesn't can paste it to whoever does. Loaf's playful voice is for everything else. Be specific where it changes what someone would do: a connection that failed is "can't reach loaf.example", whether it timed out, was reset or failed DNS.
