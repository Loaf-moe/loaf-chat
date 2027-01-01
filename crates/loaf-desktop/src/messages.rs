//! Everything the app says on screen, by where it shows. An error's own
//! `Display` text, shown whole as a detail, is the error's, and the app's name
//! in the window title and the app menu is `identity::APP_NAME`. Labels and
//! headers are lowercase; sentences are capitalised and punctuated.

use std::path::Path;

use chrono::{NaiveDate, Timelike as _};
use loaf_core::calls::{AudioDirection, CallError, CameraError, CameraStep, SessionPart, ShareError, ShareStep};
use loaf_core::ports::settings_store::SettingsStoreError;
use loaf_core::ports::web_pages::WebPageError;
use loaf_core::rooms::RequiredFeature;
use loaf_core::session::{
    AccountError, BrowserError, DiscoverError, EmptyFields, FinishError, NotStarted, PasswordError, Refusal,
    RestoreError, Unreachable,
};
use loaf_core::timeline::{Date, LoadError, MediaError, SendError, SourceError, Timestamp};

use crate::platform::system_settings::Unavailable;

/// Wording on Linux.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use self::linux::*;

/// Wording on macOS.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use self::macos::*;

// Everywhere.

/// The button that tries a failed step again.
pub const TRY_AGAIN: &str = "try again";
/// The tooltip of the button that closes a banner.
pub const DISMISS: &str = "dismiss";
/// The line under the can't-reach banner's title.
pub const TRYING_AGAIN: &str = "Trying again.";

/// The title of the banner for `server` giving no answer.
#[must_use]
pub fn cant_reach(server: &str) -> String {
    format!("can't reach {server}")
}

/// The app menu's item that quits `app`.
#[must_use]
pub fn quit_item(app: &str) -> String {
    format!("Quit {app}")
}

// The brand panel.

/// The wordmark's first word.
pub const LOAF: &str = "loaf";
/// The wordmark's second word, the product.
pub const CHAT: &str = "chat";
/// The brand panel's heading before its emphasis.
pub const YOUR_CREW_IS: &str = "your crew is";
/// The brand panel's emphasised last word.
pub const WAITING: &str = "waiting";
/// The line under the brand panel's heading.
pub const CHAT_FOR_FRIENDS_AND_FAMILY: &str = "Chat for friends and family.";

// A person's status.

/// A person who is here.
pub const ONLINE: &str = "online";
/// A person who asked not to be disturbed.
pub const BUSY: &str = "busy";
/// A person whose devices aren't verified.
pub const UNVERIFIED: &str = "unverified";
/// A person who is away.
pub const OFFLINE: &str = "offline";

// A start that failed.

/// The heading when the data folder at `folder` couldn't be made.
#[must_use]
pub fn couldnt_create_data_folder(folder: &Path) -> String {
    format!("couldn't create the data folder at {}", folder.display())
}

/// The heading when the app's runtime couldn't start.
pub const LOAF_COULDNT_START: &str = "loaf couldn't start";

// Sign-in.

/// The title while the browser step runs.
pub const FINISH_IN_YOUR_BROWSER: &str = "finish in your browser";
/// The button that stops the browser step.
pub const CANCEL: &str = "cancel";
/// The way back to a server's choices.
pub const BACK: &str = "back";
/// The server field's title.
pub const WHICH_SERVER: &str = "which server?";
/// The button that goes on to the server found.
pub const CONTINUE: &str = "continue";
/// The server field's label.
pub const SERVER: &str = "server";
/// The username field's label.
pub const USERNAME: &str = "username";
/// The password field's label.
pub const PASSWORD: &str = "password";
/// The password form's button.
pub const SIGN_IN: &str = "sign in";
/// The password form's button while it runs.
pub const SIGNING_IN: &str = "signing in";

/// What the empty server field shows, with `home` as its first example.
#[must_use]
pub fn server_examples(home: &str) -> String {
    format!("{home}, https://… or @you:server")
}

/// The way back to `home` from the server field.
#[must_use]
pub fn back_to(home: &str) -> String {
    format!("back to {home}")
}

/// The password form's button while a rate limit has `seconds` left.
#[must_use]
pub fn try_again_in(seconds: u64) -> String {
    format!("try again in {seconds}s")
}

/// A sign-in already running.
const ALREADY_SIGNING_IN: &str = "Already signing in.";
/// Signed in already.
const ALREADY_SIGNED_IN: &str = "You're already signed in.";

/// The way to the server field.
pub const USE_ANOTHER_SERVER: &str = "use another server";
/// The way to the password form.
pub const USE_A_PASSWORD: &str = "use a password";
/// The title of a failed browser sign-in's banner.
pub const COULDNT_SIGN_IN: &str = "couldn't sign in";
/// Why a server that answers can't be used.
pub const OFFERS_NO_WAY_IN: &str = "It offers no way in that loaf supports.";

/// The heading naming the server being signed in to.
#[must_use]
pub fn sign_in_to(name: &str) -> String {
    format!("sign in to {name}")
}

/// The line while `name` is being looked up.
#[must_use]
pub fn looking_for(name: &str) -> String {
    format!("looking for {name}")
}

/// The hint once `name` is found.
#[must_use]
pub fn found(name: &str) -> String {
    format!("Found {name}.")
}

/// The line while the browser step runs at `provider`.
#[must_use]
pub fn sign_in_on(provider: &str) -> String {
    format!("Sign in on {provider}, then come back here.")
}

/// The button that signs in through `provider`'s browser sign-in.
#[must_use]
pub fn continue_with(provider: &str) -> String {
    format!("continue with {provider}")
}

/// The banner title for a server with no way in.
#[must_use]
pub fn cant_sign_in_to(name: &str) -> String {
    format!("can't sign in to {name}")
}

/// Why a server gave no answer, as a sentence.
fn unreachable_cause(cause: Unreachable) -> String {
    match cause {
        Unreachable::Connect | Unreachable::Timeout => "Check your connection, then try again.".to_owned(),
        Unreachable::NotMatrix => "It isn't answering as a Matrix server.".to_owned(),
        Unreachable::Status { code } => format!("It answered with error {code}."),
    }
}

/// What to say, in one sentence, when `name` couldn't be found or used.
#[must_use]
pub fn discover_error(name: &str, error: &DiscoverError) -> String {
    match error {
        DiscoverError::NotAServer => "That doesn't look like a server.".to_owned(),
        DiscoverError::CouldntReach(cause) => couldnt_reach(name, *cause),
        DiscoverError::NotSignedOut => ALREADY_SIGNED_IN.to_owned(),
    }
}

/// A banner's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerText {
    /// The banner's title.
    pub title: String,
    /// The line under the title.
    pub body: String,
}

impl BannerText {
    /// The banner for `name` that couldn't be found or used.
    #[must_use]
    pub fn for_discover(name: &str, error: &DiscoverError) -> Self {
        let (title, body) = match error {
            DiscoverError::CouldntReach(cause) => (cant_reach(name), unreachable_cause(*cause)),
            DiscoverError::NotAServer => (cant_use(name), discover_error(name, error)),
            DiscoverError::NotSignedOut => (cant_sign_in_to(name), discover_error(name, error)),
        };
        Self { title, body }
    }

    /// The banner for a stored session that didn't restore.
    #[must_use]
    pub fn for_restore(error: &RestoreError) -> Self {
        Self {
            title: COULDNT_RESTORE_SESSION.to_owned(),
            body: restore_cause(error),
        }
    }
}

/// The title of the banner for a stored session that didn't restore.
pub const COULDNT_RESTORE_SESSION: &str = "couldn't restore your session";

/// The title of the banner for `name` when it isn't a server.
fn cant_use(name: &str) -> String {
    format!("can't use {name}")
}

/// What to say when a password sign-in to `name` as `user_id` failed.
#[must_use]
pub fn password_error(name: &str, user_id: &str, error: &PasswordError) -> String {
    match error {
        PasswordError::NotStarted(why) => not_started(*why),
        PasswordError::Empty(EmptyFields::Username) => "Enter your username.".to_owned(),
        PasswordError::Empty(EmptyFields::Password) => "Enter your password.".to_owned(),
        PasswordError::Empty(EmptyFields::Both) => "Enter your username and password.".to_owned(),
        PasswordError::WrongPassword => format!("That password is wrong for {user_id}."),
        PasswordError::InvalidUsername => format!("That username isn't valid on {name}."),
        PasswordError::OtherServer { user, server } => {
            format!("{user} is a {server} account. Sign in to {server} to use it.")
        }
        PasswordError::Account(account) => account_error(name, account),
        PasswordError::RateLimited { retry_after: _ } => "Too many tries. Wait a moment, then try again.".to_owned(),
        PasswordError::Refused(Refusal { code, message }) => {
            format!("{name} refused the sign-in: {message} ({code}).")
        }
        PasswordError::CouldntReach(cause) => couldnt_reach(name, *cause),
        PasswordError::CouldntFinish(finish) => finish_error(finish),
    }
}

/// What to say when a browser sign-in to `name` through `provider` failed;
/// nothing for a browser the person closed.
#[must_use]
pub fn browser_error(name: &str, provider: &str, error: &BrowserError) -> Option<String> {
    let message = match error {
        BrowserError::Cancelled => return None,
        BrowserError::NotStarted(why) => not_started(*why),
        BrowserError::BrowserDidntOpen { message: _ } => "Couldn't open your browser.".to_owned(),
        BrowserError::Declined => format!("Sign-in was declined on {provider}."),
        BrowserError::RegistrationRefused => format!("{name} doesn't let loaf sign in through the browser."),
        BrowserError::Account(account) => account_error(name, account),
        BrowserError::ProviderDidntFinish => format!("{provider} didn't finish signing you in."),
        BrowserError::CouldntReach(cause) => couldnt_reach(name, *cause),
        BrowserError::CouldntFinish(finish) => finish_error(finish),
    };
    Some(message)
}

/// Why a sign-in didn't start.
fn not_started(why: NotStarted) -> String {
    match why {
        NotStarted::Busy => ALREADY_SIGNING_IN.to_owned(),
        NotStarted::NotSignedOut => ALREADY_SIGNED_IN.to_owned(),
    }
}

/// That `name` gave no answer, and why.
fn couldnt_reach(name: &str, cause: Unreachable) -> String {
    format!("Can't reach {name}. {}", unreachable_cause(cause))
}

/// What the server said about the account.
fn account_error(name: &str, error: &AccountError) -> String {
    match error {
        AccountError::Deactivated => "This account has been deactivated.".to_owned(),
        AccountError::Locked => format!("This account is locked. Ask {name}'s admin to unlock it."),
        AccountError::ServerFull { admin_contact } => format!("{name} is full right now. Contact {admin_contact}."),
    }
}

/// Why the stored session didn't restore, as a sentence.
fn restore_cause(error: &RestoreError) -> String {
    match error {
        RestoreError::SecretStore(error) => secret_store_cause(error),
        RestoreError::SyncSetup(_) | RestoreError::SessionRefused { message: _ } => sentence(&error.to_string()),
        RestoreError::Unreadable(cause) => format!("The saved session is unreadable: {cause}."),
        RestoreError::NoPassphrase => "The saved session's passphrase is missing.".to_owned(),
        RestoreError::StoreWontOpen { message } => format!("The saved session wouldn't open: {message}."),
        RestoreError::KeysMissing => "The saved session's encryption keys are missing.".to_owned(),
    }
}

/// `text` as a sentence: its first letter capitalised, and a full stop.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(char::to_uppercase).into_iter().flatten();
    format!("{}{}.", first.collect::<String>(), chars.as_str())
}

/// Why an accepted sign-in couldn't be kept on this device.
fn finish_error(error: &FinishError) -> String {
    match error {
        FinishError::Sdk { message } => format!("Couldn't set up this device: {message}."),
        FinishError::SyncSetup(error) => format!("Couldn't set up this device: {error}."),
        FinishError::Secrets(error) => {
            let cause = secret_store_cause(error);
            let mut chars = cause.chars();
            let first = chars.next().map(char::to_lowercase).into_iter().flatten();
            format!(
                "Couldn't save your sign-in: {}{}",
                first.collect::<String>(),
                chars.as_str()
            )
        }
    }
}

// First sync.

/// The heading's words before its emphasis.
pub const YOUR_LOAF_IS: &str = "Your loaf is";
/// The heading's emphasised last word.
pub const RISING: &str = "rising";
/// The way off the page.
pub const SIGN_OUT: &str = "sign out";

/// The settings page's heading, and the gear that opens it.
pub const SETTINGS: &str = "settings";
/// The app menu's item that opens settings.
pub const SETTINGS_ITEM: &str = "Settings…";
/// The settings section and choice for light or dark.
pub const APPEARANCE: &str = "appearance";
/// The light appearance.
pub const LIGHT: &str = "light";
/// The dark appearance.
pub const DARK: &str = "dark";
/// The system's appearance.
pub const SYSTEM: &str = "system";
/// The settings section and choice for whether transitions move.
pub const MOTION: &str = "motion";
/// Transitions move.
pub const FULL: &str = "full";
/// Transitions jump.
pub const REDUCED: &str = "reduced";
/// The settings section and switch for previews of link-only messages.
pub const LINK_PREVIEWS: &str = "link previews";
/// What switching link previews on means.
pub const LINK_PREVIEWS_HINT: &str =
    "Loaf fetches a link-only message's page itself, so the site sees your IP address.";
/// The settings section and switch for the tools for looking inside Loaf.
pub const DEV_MODE: &str = "dev mode";
/// What switching dev mode on means.
pub const DEV_MODE_HINT: &str = "Shows tools for looking inside Loaf, like a message's source.";
/// The menu row that shows a message's event as the server sent it.
pub const VIEW_SOURCE: &str = "View source";
/// The action, and the message menu's row, that starts a reply to a
/// message.
pub const REPLY: &str = "Reply";
/// What leads the name of the person a reply is to, over the box.
pub const REPLYING_TO: &str = "Replying to ";
/// The switch over the box while a reply mentions its author.
pub const PING_ON: &str = "@ ON";
/// The switch over the box while a reply leaves its author unmentioned.
pub const PING_OFF: &str = "@ OFF";
/// The button that stops writing a reply, keeping what was typed.
pub const CANCEL_REPLY: &str = "Cancel reply";
/// Over a message's event in its source.
pub const EVENT_SOURCE: &str = "Source";
/// Over the latest edit of a message in its source.
pub const LATEST_EDIT: &str = "Latest edit";
/// The button that closes a message's source.
pub const CLOSE: &str = "close";
/// The button that copies a message's event.
pub const COPY_SOURCE: &str = "copy source";
/// The button that copies a message's latest edit.
pub const COPY_EDIT: &str = "copy latest edit";
/// A copy button once it has copied.
pub const COPIED: &str = "copied";
/// Beside the name of someone a bridge brings in from Discord.
pub const FROM_DISCORD: &str = "from Discord";
/// While a message's source loads.
pub const SOURCE_LOADING: &str = "Loading the source…";

/// Why a message's source isn't shown.
#[must_use]
pub fn source_not_shown(error: &SourceError) -> String {
    match error {
        SourceError::Ended => "Couldn't show the source: the room's timeline has closed.".to_owned(),
        SourceError::NotInTimeline => {
            "Couldn't show the source: the room's timeline no longer holds the event.".to_owned()
        }
        SourceError::NotEchoed => {
            "Couldn't show the source: the server hasn't sent its copy of the event back yet.".to_owned()
        }
        SourceError::NotHeld => "Couldn't show the source: the event was deleted, so its copy isn't held.".to_owned(),
    }
}

/// The banner when a setting couldn't be kept.
pub const COULDNT_SAVE_SETTINGS: &str = "couldn't save your settings";
/// The banner when the kept settings couldn't be read at start.
pub const COULDNT_READ_SETTINGS: &str = "couldn't read your settings";

/// The banner when the system's appearance is picked but can't be followed.
pub const CANT_FOLLOW_SYSTEM_APPEARANCE: &str = "can't follow the system's appearance";

/// The banner when the system's motion is picked but can't be followed.
pub const CANT_FOLLOW_SYSTEM_MOTION: &str = "can't follow the system's reduced motion";

/// Why the system's appearance can't be followed, as a sentence.
#[must_use]
pub fn system_appearance_unavailable(why: &Unavailable) -> String {
    system_unavailable(why, "light")
}

/// Why the system's reduced motion can't be followed, as a sentence.
#[must_use]
pub fn system_motion_unavailable(why: &Unavailable) -> String {
    system_unavailable(why, "full motion")
}

/// Why a system setting can't be followed, and that loaf `shows` its own.
fn system_unavailable(why: &Unavailable, shows: &str) -> String {
    match why {
        Unavailable::NotBuilt => format!(
            "This build of loaf has no desktop portal support (its `portal` feature is off), so it shows {shows}."
        ),
        #[cfg(all(target_os = "linux", feature = "portal"))]
        Unavailable::Portal(error) => sentence(&format!("{}, so loaf shows {shows}", linux::portal_cause(error))),
    }
}

/// Why the settings file couldn't be read or written, as a sentence.
#[must_use]
pub fn settings_store_cause(error: &SettingsStoreError) -> String {
    match error {
        SettingsStoreError::Unreadable { cause } => {
            format!("The settings file is unreadable: {}.", cause.trim_end_matches('.'))
        }
        SettingsStoreError::CouldntRead { message } => {
            format!("Couldn't read the settings file: {}.", message.trim_end_matches('.'))
        }
        SettingsStoreError::CouldntWrite { message } => {
            format!("Couldn't write the settings file: {}.", message.trim_end_matches('.'))
        }
    }
}

/// The count under the bar: `arrived` rooms of `expected`.
#[must_use]
pub fn rooms_arrived(arrived: u32, expected: u32) -> String {
    format!("{arrived} of {expected} rooms")
}

/// The line under the bar until `server` has said how many rooms there are.
#[must_use]
pub fn connecting_to(server: &str) -> String {
    format!("connecting to {server}")
}

/// The unsupported banner's title.
#[must_use]
pub fn cant_sync_with(server: &str) -> String {
    format!("can't sync with {server}")
}

/// The unsupported banner's line: what `server` lacks, by name and MSC.
#[must_use]
pub fn lacks_feature(server: &str, feature: RequiredFeature) -> String {
    let name = match feature {
        RequiredFeature::SimplifiedSlidingSync => "Simplified Sliding Sync",
    };
    format!("{server} doesn't support {name} (MSC{}).", feature.msc())
}

// The shell.

/// Home's name: the column's heading and the rail tile's tooltip.
pub const HOME: &str = "home";
/// Home's section of direct messages.
pub const DIRECT_MESSAGES: &str = "Direct messages";
/// Home's section of named rooms.
pub const ROOMS: &str = "Rooms";
/// A direct room with no name of its own, under its person.
pub const DIRECT_MESSAGE: &str = "direct message";
/// The content while a space is open.
pub const PICK_A_CHANNEL: &str = "Pick a channel.";
/// The content while Home is open.
pub const PICK_A_CONVERSATION: &str = "Pick a conversation.";

/// What the disabled plus on the channel `name` says.
#[must_use]
pub fn join_unavailable(name: &str) -> String {
    format!("Join {name} (not available yet)")
}

// A voice channel.

/// A voice channel's pane with nobody in its call.
pub const NOBODY_IN_CALL: &str = "Nobody is in this call.";

/// Under the first people in a voice channel's call: how many more are in
/// it.
#[must_use]
pub fn more_in_call(count: usize) -> String {
    format!("{count} more")
}

// The account's call.

/// Under the channel's name while its call is being joined.
pub const JOINING: &str = "joining";
/// The label and tooltip of the control that mutes the microphone.
pub const MUTE: &str = "mute";
/// The label and tooltip of the control that unmutes the microphone.
pub const UNMUTE: &str = "unmute";
/// The label and tooltip of the control that turns the camera on.
pub const TURN_CAMERA_ON: &str = "turn camera on";
/// The label and tooltip of the control that turns the camera off.
pub const TURN_CAMERA_OFF: &str = "turn camera off";
/// The label and tooltip of the control that shares the screen.
pub const SHARE_SCREEN: &str = "share screen";
/// The tooltip of the share control on a session that isn't an X session.
pub const NO_X11_SESSION: &str =
    "Can't share the screen: this isn't an X session, and screens are shared on Xorg only.";
/// The tooltip of the share control on an X server that doesn't hand its
/// picture to the GPU.
pub const NO_GPU_EXPORT: &str =
    "Can't share the screen: the X server doesn't hand its picture to the GPU (DRI3 with glamor is off).";
/// The tooltip of the share control once the account has signed out.
pub const SIGNED_OUT_SHARE: &str = "Can't share the screen: the account has signed out.";

/// The tooltip of the share control on a machine with no VA-API encoder
/// for a share on `device`.
#[must_use]
pub fn no_share_encoder(device: &str) -> String {
    format!("Can't share the screen: no VA-API H.264 encoder with video processing on {device}.")
}

/// The title of the picker that asks what to share.
pub const SHARE_YOUR_SCREEN: &str = "share your screen";
/// The label above the picker's monitors.
pub const SCREENS: &str = "screens";
/// The picker's button that shares what is picked.
pub const SHARE: &str = "share";
/// The picker's hint beside its buttons.
pub const DOUBLE_CLICK_SHARES: &str = "double-click shares at once";
/// The picker's group of windows.
pub const WINDOWS: &str = "windows";
/// The picker's tile that shares whichever window is focused.
pub const THE_FOCUSED_WINDOW: &str = "the focused window";
/// The picker's windows group when there is none to share.
pub const NO_OTHER_WINDOWS: &str = "No other windows are open. Open one and it shows here.";
/// The pill on a window that is hidden some other way than on another
/// workspace, such as minimised.
pub const NOT_ON_SCREEN: &str = "not on screen";

/// The pill on a window on another workspace, `name`.
#[must_use]
pub fn on_workspace(name: &str) -> String {
    format!("on workspace {name}")
}

/// The line under a monitor's name in the picker: its size and, when
/// there are others, where it sits among them and whether it stands
/// upright.
#[must_use]
pub fn monitor_detail(width: u16, height: u16, place: Option<&str>) -> String {
    let portrait = if height > width { ", portrait" } else { "" };
    match place {
        Some(place) => format!("{width} × {height} · {place}{portrait}"),
        None if portrait.is_empty() => format!("{width} × {height}"),
        None => format!("{width} × {height} · portrait"),
    }
}

/// The tooltip of the share control on an X server that failed the
/// capture's check: `failure`, in X's terms.
#[must_use]
pub fn x_server_failed(failure: &str) -> String {
    format!("Can't share the screen: the X server failed the capture's check ({failure}).")
}

/// The tooltip of the share control on an X server that lacks the
/// extension `name`.
#[must_use]
pub fn no_x_extension(name: &str) -> String {
    format!("Can't share the screen: the X server lacks the {name} extension.")
}

/// The label and tooltip of the control that opens the share settings
/// panel.
pub const SHARE_SETTINGS: &str = "share settings";
/// The label and tooltip of the control that opens the call settings
/// panel.
pub const CALL_SETTINGS: &str = "call settings";
/// The label and tooltip of the control that leaves the call.
pub const LEAVE_CALL: &str = "leave call";
/// The banner's title while the call's connection is being made again.
pub const LOST_CONNECTION: &str = "lost connection";
/// The line under [`LOST_CONNECTION`], [`SOUND_DROPPED_OUT`] and
/// [`MICROPHONE_DROPPED_OUT`].
pub const RECONNECTING: &str = "Reconnecting.";
/// The notice's title while the call's sound is played again, over
/// [`RECONNECTING`].
pub const SOUND_DROPPED_OUT: &str = "sound dropped out";
/// The notice's title while the microphone is captured again, over
/// [`RECONNECTING`].
pub const MICROPHONE_DROPPED_OUT: &str = "microphone dropped out";
/// Why the audio of a machine with nothing to play on, or nothing to
/// capture from, can't be opened.
#[must_use]
pub const fn no_device_found(direction: AudioDirection) -> &'static str {
    match direction {
        AudioDirection::Input => "no input device was found",
        AudioDirection::Output => "no output device was found",
    }
}
/// The banner's title when an error ends a call the account was in.
pub const CALL_ENDED: &str = "call ended";
/// The banner's title when the people on one call backend can't be heard.
pub const CANT_HEAR_EVERYONE: &str = "can't hear everyone";

/// The banner's title when macOS refuses this app the microphone.
pub const MICROPHONE_BLOCKED: &str = "microphone blocked";
/// The line under [`MICROPHONE_BLOCKED`].
pub const MICROPHONE_REFUSED: &str = "macOS denied loaf access to the microphone.";
/// The button under [`MICROPHONE_REFUSED`]: it opens the system's settings
/// at the microphone's page.
pub const OPEN_SETTINGS: &str = "open settings";
/// The banner's title when the machine has no microphone to capture from.
pub const NO_MICROPHONE: &str = "no microphone";
/// The banner's title when the microphone isn't sent and the call goes on.
pub const CANT_BE_HEARD: &str = "you can't be heard";
/// The banner's title when the call's key didn't reach some people's
/// devices.
pub const NOT_EVERYONE_HEARS: &str = "not everyone can hear you";
/// The banner's title when the machine's audio devices can't be listed.
pub const COULDNT_LIST_DEVICES: &str = "couldn't list audio devices";
/// The banner's title when the operating system refused the camera.
pub const CAMERA_BLOCKED: &str = "camera blocked";
/// The line under [`CAMERA_BLOCKED`].
pub const CAMERA_REFUSED: &str = "macOS denied loaf access to the camera.";
/// The banner's title when the machine has no camera.
pub const NO_CAMERA: &str = "no camera";
/// The banner's title when the camera couldn't be opened or sent.
pub const CAMERA_DIDNT_START: &str = "camera didn't start";

/// The line under [`CAMERA_DIDNT_START`] when macOS asked the person for
/// the camera and got no answer.
pub const CAMERA_UNANSWERED: &str = "macOS asked for the camera and got no answer.";
/// The line under [`CAMERA_DIDNT_START`] for a capture that ended without
/// reporting why.
pub const CAMERA_CAPTURE_LOST: &str = "The camera's capture ended without reporting an error.";

/// Why a camera isn't captured, for `error`: the line under its banner's
/// title.
#[must_use]
pub fn camera_error(error: &CameraError) -> String {
    match error {
        CameraError::AccessRefused => CAMERA_REFUSED.to_owned(),
        CameraError::AccessNotAsked { text } => {
            format!(
                "macOS couldn't be asked for the camera: {}.",
                text.trim_end_matches('.')
            )
        }
        CameraError::AccessUnanswered => CAMERA_UNANSWERED.to_owned(),
        CameraError::NoCamera => NO_CAMERA_HERE.to_owned(),
        CameraError::NotPermitted { path } => format!("Linux denied loaf access to the camera at {path}."),
        CameraError::InUse { camera } => format!("{camera} is in use by another app."),
        CameraError::Disconnected { camera } => format!("{camera} was disconnected."),
        CameraError::WrongFormat { camera, format } => {
            format!("{camera} gives {format} pictures, which loaf doesn't capture.")
        }
        CameraError::UnusableFrameSize {
            camera,
            width,
            height,
            stride,
        } => {
            format!("{camera} gives frames of {width} by {height} with {stride}-byte rows, which no frame has.")
        }
        CameraError::SessionRefused { camera, part } => match part {
            SessionPart::Input => format!("{camera} couldn't be set up: the capture session refused its input."),
            SessionPart::Output => format!("{camera} couldn't be set up: the capture session refused its output."),
        },
        CameraError::Failed {
            camera,
            step,
            code,
            text,
        } => {
            let text = text.trim_end_matches('.');
            match step {
                CameraStep::Open => format!("{camera} couldn't be opened: {text} ({code})."),
                CameraStep::Configure => format!("{camera} couldn't be set up: {text} ({code})."),
                CameraStep::Capture => format!("{camera} stopped: {text} ({code})."),
            }
        }
        CameraError::ShortFrame { camera, bytes, whole } => {
            format!("{camera} stopped: it gave a frame of {bytes} bytes, not {whole}.")
        }
        CameraError::StoppedWithoutError { camera } => format!("{camera} stopped: the system gave no error."),
        CameraError::ThreadNotStarted { camera, text } => {
            format!(
                "{camera} couldn't be opened: the thread that reads it didn't start ({}).",
                text.trim_end_matches('.')
            )
        }
        CameraError::CaptureLost => CAMERA_CAPTURE_LOST.to_owned(),
        CameraError::NotEncoded { message } => {
            format!(
                "The camera's video can't be encoded: {}.",
                message.trim_end_matches('.')
            )
        }
    }
}

/// The line under [`CAMERA_DIDNT_START`] for a camera the call backend at
/// `host` didn't take, in the media engine's own `text`.
#[must_use]
pub fn camera_not_sent(host: &str, text: &str) -> String {
    format!("{host} didn't take the camera: {}.", text.trim_end_matches('.'))
}

/// The line under [`CAMERA_DIDNT_START`] for a camera the call backend at
/// `host` no longer has after the connection to it came back.
#[must_use]
pub fn camera_not_sent_again(host: &str) -> String {
    format!("{host} has no camera from this device after reconnecting.")
}

/// The banner's title when a screen share couldn't be started.
pub const SHARE_DIDNT_START: &str = "screen share didn't start";
/// The banner's title when a running screen share was stopped by a
/// failure.
pub const SHARE_STOPPED: &str = "screen share stopped";

/// Why a screen isn't captured, for `error`: the line under its banner's
/// title.
#[must_use]
pub fn share_error(error: &ShareError) -> String {
    match error {
        ShareError::Failed {
            step,
            domain,
            code,
            text,
        } => {
            let text = text.trim_end_matches('.');
            match step {
                ShareStep::Pick => format!("macOS couldn't show the screen picker: {text} ({domain} error {code})."),
                ShareStep::Start => {
                    format!("macOS couldn't start the screen capture: {text} ({domain} error {code}).")
                }
                ShareStep::Capture => format!("macOS stopped the screen capture: {text} ({domain} error {code})."),
            }
        }
        ShareError::Unavailable => "loaf doesn't capture the screen on this system.".to_owned(),
        ShareError::CaptureLost => "The screen capture stopped, and macOS gave no error.".to_owned(),
    }
}

/// The line under [`SHARE_DIDNT_START`] for a share the call backend at
/// `host` didn't take, in the media engine's own `text`.
#[must_use]
pub fn share_not_sent(host: &str, text: &str) -> String {
    format!("{host} didn't take the screen share: {}.", text.trim_end_matches('.'))
}

/// The line under [`SHARE_STOPPED`] for a share the call backend at `host`
/// no longer has after the connection to it came back.
#[must_use]
pub fn share_not_sent_again(host: &str) -> String {
    format!("{host} has no screen share from this device after reconnecting.")
}

/// A call backend at `host` that gave no answer.
#[must_use]
pub fn backend_unreachable(host: &str) -> String {
    format!("Can't reach {host}.")
}

/// The machine's input couldn't be opened, in the media engine's words
/// `text`.
#[must_use]
pub fn input_not_opened(text: &str) -> String {
    match text.trim_end_matches('.') {
        "" => "Couldn't open the audio input.".to_owned(),
        text => format!("Couldn't open the audio input: {text}."),
    }
}

/// The machine's audio couldn't be opened to read its devices, in the media
/// engine's words `text`.
#[must_use]
pub fn devices_not_listed(text: &str) -> String {
    match text.trim_end_matches('.') {
        "" => "Couldn't open the audio system.".to_owned(),
        text => format!("Couldn't open the audio system: {text}."),
    }
}

/// The backend at `host` didn't take the microphone, in the media
/// engine's words `text`.
#[must_use]
pub fn microphone_not_sent(host: &str, text: &str) -> String {
    format!("{host} didn't take the microphone: {}.", text.trim_end_matches('.'))
}

/// Whose devices didn't get the call's key: the people `names`, one or two
/// by name and more by their number.
#[must_use]
pub fn keys_missed(names: &[String]) -> String {
    match names {
        [one] => format!("{one}'s device didn't get the call's key."),
        [one, other] => format!("{one} and {other}'s devices didn't get the call's key."),
        _ => format!("{} people's devices didn't get the call's key.", names.len()),
    }
}

/// The banner's title when the device named `device` went away mid-call.
#[must_use]
pub fn device_disconnected(device: &str) -> String {
    format!("{device} disconnected")
}

/// The banner's title when the chosen device named `device` is in use
/// again mid-call.
#[must_use]
pub fn device_returned(device: &str) -> String {
    format!("{device} is back")
}

/// The line under [`device_disconnected`] and [`device_returned`]: the
/// device in use now.
#[must_use]
pub fn using_device(device: &str) -> String {
    format!("Using {device}.")
}

// The call settings panel and a person's volume.

/// The title over the microphone's settings.
pub const MICROPHONE: &str = "microphone";
/// The title over the output device and the playback volume.
pub const SOUND: &str = "sound";
/// The label of the slider that sets how loud the microphone is sent.
pub const MICROPHONE_VOLUME: &str = "microphone volume";
/// The label of the slider that sets how loud every call is heard.
pub const SOUND_VOLUME: &str = "sound volume";
/// The title over the camera a call captures from.
pub const CAMERA: &str = "camera";
/// The camera select on a machine with no camera.
pub const NO_CAMERA_DEVICE: &str = "No camera";
/// The input select on a machine with no input device.
pub const NO_INPUT_DEVICE: &str = "No input device";
/// The output select on a machine with no output device.
pub const NO_OUTPUT_DEVICE: &str = "No output device";

/// A device select's first row: the system's default, with the name of the
/// `device` that is.
#[must_use]
pub fn system_default(device: Option<&str>) -> String {
    device.map_or_else(
        || "System default".to_owned(),
        |device| format!("System default ({device})"),
    )
}

/// The label of the slider that sets how loud the person named `name` is
/// heard.
#[must_use]
pub fn volume_of(name: &str) -> String {
    format!("{name}'s volume")
}

/// What the screen share of the person named `name` is called.
#[must_use]
pub fn screen_of(name: &str) -> String {
    format!("{name}'s screen")
}

/// The label of the slider that sets how loud the screen share of the
/// person named `name` is heard.
#[must_use]
pub fn share_volume_of(name: &str) -> String {
    format!("{name}'s screen volume")
}

/// What this device's own screen share is called.
pub const YOUR_SCREEN: &str = "your screen";
/// The title over the largest picture a share is sent at.
pub const RESOLUTION: &str = "resolution";
/// The resolution of 720 rows.
pub const P720: &str = "720p";
/// The resolution of 1080 rows.
pub const P1080: &str = "1080p";
/// The resolution of 1440 rows.
pub const P1440: &str = "1440p";
/// The resolution that is the shared content's own size.
pub const SOURCE: &str = "source";
/// Why "source" can't be chosen for content larger than the hardware
/// encoder takes.
pub const SOURCE_TOO_LARGE: &str =
    "This is larger than the hardware encoder takes (4096 pixels a side), so it is sent at 1440p.";
/// The share settings panel's note while the shared window is off screen.
pub const WINDOW_OFF_SCREEN: &str = "This window isn't on screen. Others see its last picture until you show it again.";
/// The share settings panel's note while the window a share that follows
/// the focus shows is off screen, or was closed.
pub const FOCUSED_WINDOW_OFF_SCREEN: &str =
    "This window isn't on screen. Others see its last picture until you focus another one.";
/// The line under the share settings panel's title while the share
/// follows the focus.
pub const FOLLOWS_FOCUS: &str = "follows the focused window";
/// The pill on the sharer's own tile while the shared window is off screen.
pub const WINDOW_NOT_ON_SCREEN: &str = "window not on screen";
/// The pill on a paused screen share's tile, and beside the share
/// settings panel's title while the share is paused.
pub const PAUSED: &str = "paused";
/// The share settings panel's note while the share is paused.
pub const SHARE_PAUSED: &str = "Nothing is captured or sent. Others see your last picture, marked paused.";
/// The share settings panel's button that pauses the share.
pub const PAUSE_SHARE: &str = "pause";
/// The share settings panel's button that resumes a paused share.
pub const RESUME_SHARE: &str = "resume";
/// The title over the most frames a second a share is sent at.
pub const FRAME_RATE: &str = "frame rate";
/// 15 frames a second.
pub const FPS_15: &str = "15";
/// 30 frames a second.
pub const FPS_30: &str = "30";
/// 60 frames a second.
pub const FPS_60: &str = "60";
/// The share settings switch that draws the cursor in the shared picture.
pub const SHOW_CURSOR: &str = "show cursor";

/// The share settings switch that sends the shared apps' sound.
pub const SHARE_SOUND: &str = "share sound";
/// The button that asks again what to share.
pub const SHARE_SOMETHING_ELSE: &str = "share something else";
/// The button that stops the screen share.
pub const STOP_SHARING: &str = "stop sharing";

/// What the choice of how a picture sits in its tile is called.
pub const PICTURE_FIT: &str = "picture";
/// The choice that crops a picture to cover its tile.
pub const FILL: &str = "fill";
/// The choice that shows a picture whole, with bars.
pub const FIT: &str = "fit";

/// The banner's title when the call of `channel` couldn't be joined.
#[must_use]
pub fn couldnt_join(channel: &str) -> String {
    format!("couldn't join {channel}")
}

/// What failed in a call, and why, in one sentence. `channel` is the voice
/// channel's name.
#[must_use]
pub fn call_error(channel: &str, error: &CallError) -> String {
    match error {
        CallError::NoBackend { server } => format!("{server} advertises no call backend (MSC4143)."),
        CallError::InvalidBackend { server, url } => {
            format!("{server} advertises a call backend with an invalid URL: {url}.")
        }
        CallError::TokenRefused { service, code, text } => {
            format!("{service} refused the call token: {}.", refusal(code, text))
        }
        CallError::TokenUnreadable { service } => format!("{service} answered with no call token."),
        CallError::MembershipRefused { server, code, text } => {
            format!("{server} refused the call membership: {}.", refusal(code, text))
        }
        CallError::Removed { host } => format!("{host} removed this device from the call."),
        CallError::CallClosed { host } => format!("{host} closed the call."),
        CallError::JoinedElsewhere { host } => format!("This device joined the call on {host} a second time."),
        CallError::BackendFailed { host, text } => {
            format!("The call on {host} failed: {}.", text.trim_end_matches('.'))
        }
        CallError::HomeserverFailed { server, code, text } => {
            format!("{server} answered with an error: {}.", refusal(code, text))
        }
        CallError::HomeserverUnreachable { server: unreachable }
        | CallError::TokenServiceUnreachable { service: unreachable }
        | CallError::BackendUnreachable { host: unreachable } => backend_unreachable(unreachable),
        CallError::PersonWithoutBackend { user } => {
            format!("{}'s call membership names no call backend.", user.as_str())
        }
        CallError::PersonWithInvalidBackend { user, url } => {
            format!(
                "{}'s call membership names a call backend with an invalid URL: {url}.",
                user.as_str()
            )
        }
        CallError::NoAudioOutput { text } => match text.trim_end_matches('.') {
            "" => "Couldn't open the audio output.".to_owned(),
            text => format!("Couldn't open the audio output: {text}."),
        },
        CallError::NotAVoiceChannel => "It isn't a voice channel you've joined.".to_owned(),
        CallError::LeftRoom => format!("You're no longer in {channel}."),
        CallError::Sdk { text } => format!("The call failed in matrix-sdk: {}.", text.trim_end_matches('.')),
    }
}

/// An error's own `text` and its `code`: "Not on the list (`M_FORBIDDEN`)";
/// the code alone when it came with no text.
fn refusal(code: &str, text: &str) -> String {
    match text.trim_end_matches('.') {
        "" => code.to_owned(),
        text => format!("{text} ({code})"),
    }
}

// A channel's messages.

/// A channel that holds no messages.
pub const NO_MESSAGES_YET: &str = "No messages yet.";
/// Beside the small loading loaf while an older page loads.
pub const LOADING_OLDER_MESSAGES: &str = "loading older messages";
/// The day label over today's messages.
const TODAY: &str = "Today";
/// The day label over yesterday's messages.
const YESTERDAY: &str = "Yesterday";

/// When a message was sent, in this device's time zone on a 12-hour clock:
/// "9:12 AM". A moment the calendar can't hold reads as now.
#[must_use]
pub fn clock_time(sent: Timestamp) -> String {
    let local = sent.local();
    twelve_hour(local.hour(), local.minute())
}

/// `hour` (0 to 23) and `minute` on a 12-hour clock: "9:12 AM".
fn twelve_hour(hour: u32, minute: u32) -> String {
    let half = if hour < 12 { "AM" } else { "PM" };
    let shown = match hour.checked_rem(12) {
        Some(0) | None => 12,
        Some(other) => other,
    };
    format!("{shown}:{minute:02} {half}")
}

/// The label over `day`'s messages when it is `today` or the day before:
/// "Today", "Yesterday". Any other day shows as [`written_date`].
#[must_use]
pub fn near_day_label(day: Date, today: Date) -> Option<&'static str> {
    if day == today {
        Some(TODAY)
    } else if today.previous() == Some(day) {
        Some(YESTERDAY)
    } else {
        None
    }
}

/// `day` written as the label over its messages: "Dec 10, 2026".
#[must_use]
pub fn written_date(day: Date) -> String {
    NaiveDate::from(day).format("%b %-d, %Y").to_string()
}

/// Why `server` didn't hand over a channel's newest messages.
#[must_use]
pub fn couldnt_load_messages(server: &str, error: &LoadError) -> String {
    format!("Couldn't load messages: {}.", request_cause(server, error))
}

/// Why `server` didn't hand over a page of older messages.
#[must_use]
pub fn couldnt_load_older_messages(server: &str, error: &LoadError) -> String {
    format!("Couldn't load older messages: {}.", request_cause(server, error))
}

/// What the line above a reply says while the message it answers loads.
pub const REPLY_LOADING: &str = "Loading the message this replies to…";
/// What the line above a reply says when the message it answers was
/// deleted.
pub const REPLY_DELETED: &str = "Replying to a deleted message";
/// What a reply's line shows for an image it answers.
pub const REPLY_IMAGE: &str = "image";
/// What a reply's line shows for a message it can't glimpse.
pub const REPLY_OTHER: &str = "a message";

/// Why `server` didn't hand over the message a reply answers.
#[must_use]
pub fn couldnt_load_replied_to(server: &str, error: &LoadError) -> String {
    format!(
        "Couldn't load the message this replies to: {}.",
        request_cause(server, error)
    )
}

/// What a reply's line shows for an emote it answers: `name`'s `action`.
#[must_use]
pub fn replied_emote(name: &str, action: &str) -> String {
    format!("* {name} {action}")
}

/// The button that takes a message list back to its newest message.
pub const JUMP_TO_LATEST: &str = "Jump to latest";
/// The send button's label.
pub const SEND: &str = "Send";
/// The button that takes a failed message out of the queue.
pub const DELETE: &str = "delete";

/// What an empty message box reads in the channel named `name`.
#[must_use]
pub fn channel_placeholder(name: &str) -> String {
    format!("write to #{name}")
}

/// What an empty message box reads in the conversation shown as `name`.
#[must_use]
pub fn conversation_placeholder(name: &str) -> String {
    format!("write to {name}")
}

/// Why a message didn't reach `server`.
#[must_use]
pub fn couldnt_send(server: &str, error: &SendError) -> String {
    format!("Couldn't send: {}.", request_cause(server, error))
}

/// Why a message wasn't put in the room's queue: its store's `cause`.
#[must_use]
pub fn couldnt_queue(cause: &str) -> String {
    format!("Couldn't send: {}.", cause.trim_end_matches('.'))
}

/// Why a failed message wasn't taken out of the room's queue: its
/// store's `cause`.
#[must_use]
pub fn couldnt_delete(cause: &str) -> String {
    format!("Couldn't delete: {}.", cause.trim_end_matches('.'))
}

/// Why the image `caption` a message shows didn't come from `server`.
#[must_use]
pub fn image_not_loaded(caption: &str, server: &str, error: &MediaError) -> String {
    let cause = match error {
        MediaError::Undecryptable { message } => {
            return format!("Couldn't decrypt {caption}: {}.", message.trim_end_matches('.'));
        }
        MediaError::CouldntReach(_) => RequestCause::CouldntReach,
        MediaError::Refused(refusal) => RequestCause::Refused(refusal),
        MediaError::Sdk { message } => RequestCause::Sdk(message),
        MediaError::OutsideServer { host, server } => {
            return format!(
                "Couldn't load {caption}: Loaf loads GIFs only from {server} and its subdomains, not {host}."
            );
        }
        MediaError::Web(error) => return format!("Couldn't load {caption}: {}.", web_page_cause(error)),
    };
    format!("Couldn't load {caption}: {}.", request_cause(server, cause))
}

/// What stopped a fetch of a page or its image.
fn web_page_cause(error: &WebPageError) -> String {
    match error {
        WebPageError::CouldntReach { host } => format!("can't reach {host}"),
        WebPageError::Refused { host, status } => format!("{host} answered {status}"),
        WebPageError::PrivateAddress { host } => {
            format!("{host} is on a private network, which a message can't make Loaf fetch from")
        }
        WebPageError::NotAPage { host } => format!("{host} didn't answer with a web page"),
        WebPageError::NotAnImage { host } => format!("{host} didn't answer with an image"),
        WebPageError::TooBig { host, limit_mib } => format!("{host}'s image is over {limit_mib} MiB"),
    }
}

/// An image `caption` that came but doesn't decode.
#[must_use]
pub fn image_undrawable(caption: &str) -> String {
    format!("{caption} isn't an image Loaf can draw.")
}

/// An image `caption` that came but needs more memory than Loaf gives one
/// image.
#[must_use]
pub fn image_too_big(caption: &str) -> String {
    format!("{caption} is too big for Loaf to draw.")
}

/// What stopped a request to a server.
enum RequestCause<'error> {
    /// The server gave no Matrix answer.
    CouldntReach,
    /// The server's answer.
    Refused(&'error Refusal),
    /// matrix-sdk's own text.
    Sdk(&'error str),
}

impl<'error> From<&'error LoadError> for RequestCause<'error> {
    fn from(error: &'error LoadError) -> Self {
        match error {
            LoadError::CouldntReach(_) => Self::CouldntReach,
            LoadError::Refused(refusal) => Self::Refused(refusal),
            LoadError::Sdk { message } => Self::Sdk(message),
        }
    }
}

impl<'error> From<&'error SendError> for RequestCause<'error> {
    fn from(error: &'error SendError) -> Self {
        match error {
            SendError::CouldntReach(_) => Self::CouldntReach,
            SendError::Refused(refusal) => Self::Refused(refusal),
            SendError::Sdk { message } => Self::Sdk(message),
        }
    }
}

/// What stopped a request to `server`, with no full stop.
fn request_cause<'error>(server: &str, cause: impl Into<RequestCause<'error>>) -> String {
    match cause.into() {
        RequestCause::CouldntReach => cant_reach(server),
        RequestCause::Refused(refusal) => format!(
            "{server} answered {}: {}",
            refusal.code,
            refusal.message.trim_end_matches('.')
        ),
        RequestCause::Sdk(message) => message.trim_end_matches('.').to_owned(),
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::ports::secret_store::SecretStoreError;
    use loaf_core::session::UserId;

    use super::*;

    #[test]
    fn a_cameras_failure_says_what_it_was_doing_and_ends_with_one_full_stop() {
        let failed_to = |step| {
            camera_error(&CameraError::Failed {
                camera: "FaceTime HD Camera".to_owned(),
                step,
                code: "os error 5".to_owned(),
                text: "Input/output error.".to_owned(),
            })
        };
        assert_eq!(
            failed_to(CameraStep::Open),
            "FaceTime HD Camera couldn't be opened: Input/output error (os error 5)."
        );
        assert_eq!(
            failed_to(CameraStep::Configure),
            "FaceTime HD Camera couldn't be set up: Input/output error (os error 5)."
        );
        assert_eq!(
            failed_to(CameraStep::Capture),
            "FaceTime HD Camera stopped: Input/output error (os error 5)."
        );
    }

    /// Every case a secret store reports.
    pub(super) fn secret_store_errors() -> [SecretStoreError; 6] {
        [
            SecretStoreError::NotRunning,
            SecretStoreError::NoDefault,
            SecretStoreError::Locked,
            SecretStoreError::Denied,
            SecretStoreError::PromptFailed,
            SecretStoreError::Other {
                message: "its words.".to_owned(),
            },
        ]
    }

    #[test]
    fn a_secret_store_cause_is_one_sentence() {
        for error in secret_store_errors() {
            let cause = secret_store_cause(&error);
            assert!(cause.starts_with(char::is_uppercase), "{cause}");
            assert!(cause.ends_with('.') && !cause.ends_with(".."), "{cause}");
        }
    }

    #[test]
    fn a_session_the_store_kept_back_says_why() {
        for error in secret_store_errors() {
            assert_eq!(
                restore_cause(&RestoreError::SecretStore(error.clone())),
                secret_store_cause(&error)
            );
        }
    }

    #[test]
    fn a_sign_in_the_store_wouldnt_keep_says_why() {
        let error = SecretStoreError::NoDefault;
        let cause = secret_store_cause(&error);

        let text = finish_error(&FinishError::Secrets(error));

        let rest = text.strip_prefix("Couldn't save your sign-in: ").unwrap();
        assert_eq!(rest.get(1..), cause.get(1..));
        assert!(rest.starts_with(char::is_lowercase), "{text}");
    }

    #[test]
    fn a_build_without_portal_support_names_the_feature() {
        let why = system_appearance_unavailable(&Unavailable::NotBuilt);
        assert!(why.contains("`portal`"), "{why}");
    }

    #[test]
    fn a_settings_file_failure_is_one_sentence_with_the_stores_words() {
        let errors = [
            SettingsStoreError::Unreadable {
                cause: "/data/settings.json: expected value".to_owned(),
            },
            SettingsStoreError::CouldntRead {
                message: "/data/settings.json: Permission denied (os error 13).".to_owned(),
            },
            SettingsStoreError::CouldntWrite {
                message: "/data/settings.json: No space left on device (os error 28)".to_owned(),
            },
        ];
        for error in errors {
            let cause = settings_store_cause(&error);
            assert!(cause.contains("/data/settings.json: "), "{cause}");
            assert!(cause.starts_with(char::is_uppercase), "{cause}");
            assert!(cause.ends_with('.') && !cause.ends_with(".."), "{cause}");
        }
    }

    #[test]
    fn a_sentence_starts_with_a_capital_and_ends_with_a_full_stop() {
        assert_eq!(
            sentence("couldn't set up sync: database is locked"),
            "Couldn't set up sync: database is locked."
        );
    }

    #[test]
    fn twelve_hour_wraps_noon_and_midnight() {
        assert_eq!(twelve_hour(0, 5), "12:05 AM");
        assert_eq!(twelve_hour(12, 0), "12:00 PM");
        assert_eq!(twelve_hour(9, 12), "9:12 AM");
        assert_eq!(twelve_hour(21, 48), "9:48 PM");
    }

    #[test]
    fn a_day_reads_today_yesterday_or_its_date() {
        fn date(year: i32, month: u32, day: u32) -> Date {
            NaiveDate::from_ymd_opt(year, month, day).unwrap().into()
        }
        let today = date(2026, 12, 19);
        assert_eq!(near_day_label(date(2026, 12, 19), today), Some("Today"));
        assert_eq!(near_day_label(date(2026, 12, 18), today), Some("Yesterday"));
        assert_eq!(near_day_label(date(2026, 12, 10), today), None);
        assert_eq!(near_day_label(date(2026, 12, 20), today), None);
        assert_eq!(near_day_label(date(2026, 11, 30), date(2026, 12, 1)), Some("Yesterday"));
        assert_eq!(near_day_label(date(2026, 12, 31), date(2027, 1, 1)), Some("Yesterday"));
        assert_eq!(written_date(date(2026, 12, 10)), "Dec 10, 2026");
    }

    #[test]
    fn a_send_error_names_the_server_and_its_answer() {
        const NAME: &str = "loaf.moe";
        let refused = couldnt_send(
            NAME,
            &SendError::Refused(Refusal {
                code: "M_FORBIDDEN".to_owned(),
                message: "You can't post here.".to_owned(),
            }),
        );
        let unreachable = couldnt_send(NAME, &SendError::CouldntReach(Unreachable::Timeout));
        assert_eq!(
            refused,
            "Couldn't send: loaf.moe answered M_FORBIDDEN: You can't post here."
        );
        assert_eq!(unreachable, "Couldn't send: can't reach loaf.moe.");
    }

    #[test]
    fn an_image_that_didnt_load_names_the_file_and_its_cause() {
        const NAME: &str = "loaf.moe";
        let refused = image_not_loaded(
            "image.png",
            NAME,
            &MediaError::Refused(Refusal {
                code: "M_NOT_FOUND".to_owned(),
                message: "Not found".to_owned(),
            }),
        );
        let unreachable = image_not_loaded("image.png", NAME, &MediaError::CouldntReach(Unreachable::Timeout));
        let undecryptable = image_not_loaded(
            "image.png",
            NAME,
            &MediaError::Undecryptable {
                message: "the hash doesn't match.".to_owned(),
            },
        );
        assert_eq!(
            refused,
            "Couldn't load image.png: loaf.moe answered M_NOT_FOUND: Not found."
        );
        assert_eq!(unreachable, "Couldn't load image.png: can't reach loaf.moe.");
        assert_eq!(undecryptable, "Couldn't decrypt image.png: the hash doesn't match.");
    }

    #[test]
    fn a_gif_link_outside_the_server_names_the_hosts_loaf_loads_from() {
        let outside = image_not_loaded(
            "https://gifs.example.com/dog.gif",
            "loaf.moe",
            &MediaError::OutsideServer {
                host: "gifs.example.com".to_owned(),
                server: "loaf.moe".to_owned(),
            },
        );

        assert_eq!(
            outside,
            "Couldn't load https://gifs.example.com/dog.gif: Loaf loads GIFs only from loaf.moe and its subdomains, not gifs.example.com."
        );
    }

    #[test]
    fn a_gif_link_that_didnt_load_names_its_host_and_cause() {
        let refused = image_not_loaded(
            "https://gifs.loaf.moe/dog.gif",
            "loaf.moe",
            &MediaError::Web(WebPageError::Refused {
                host: "gifs.loaf.moe".to_owned(),
                status: 404,
            }),
        );

        assert_eq!(
            refused,
            "Couldn't load https://gifs.loaf.moe/dog.gif: gifs.loaf.moe answered 404."
        );
    }

    #[test]
    fn an_image_too_big_to_hold_names_the_file() {
        assert_eq!(image_too_big("image.gif"), "image.gif is too big for Loaf to draw.");
    }

    #[test]
    fn a_load_error_names_its_cause() {
        const NAME: &str = "loaf.moe";
        let unreachable = couldnt_load_messages(NAME, &LoadError::CouldntReach(Unreachable::Timeout));
        let refused = couldnt_load_messages(
            NAME,
            &LoadError::Refused(Refusal {
                code: "M_FORBIDDEN".to_owned(),
                message: "You are not in this room.".to_owned(),
            }),
        );
        let sdk = couldnt_load_messages(
            NAME,
            &LoadError::Sdk {
                message: "database is locked".to_owned(),
            },
        );
        assert_eq!(unreachable, "Couldn't load messages: can't reach loaf.moe.");
        assert_eq!(
            refused,
            "Couldn't load messages: loaf.moe answered M_FORBIDDEN: You are not in this room."
        );
        assert_eq!(sdk, "Couldn't load messages: database is locked.");
    }

    #[test]
    fn a_missed_key_names_one_or_two_people_and_counts_more() {
        let names = |count: usize| ["Myra", "Juno", "Adalind", "Juniper"].map(str::to_owned)[..count].to_vec();
        assert_eq!(keys_missed(&names(1)), "Myra's device didn't get the call's key.");
        assert_eq!(
            keys_missed(&names(2)),
            "Myra and Juno's devices didn't get the call's key."
        );
        assert_eq!(keys_missed(&names(4)), "4 people's devices didn't get the call's key.");
    }

    #[test]
    fn each_call_error_names_what_failed() {
        const NAME: &str = "loaf.moe";
        let carol = UserId::try_from("@carol:loaf.example").unwrap();
        let owned = str::to_owned;
        let refused = || (owned("M_FORBIDDEN"), owned("Not on the list"));
        let (service, host) = ("livekit-jwt.loaf.example", "livekit.loaf.example:7880");
        let errors: [(CallError, &[&str]); 18] = [
            (CallError::NoBackend { server: owned(NAME) }, &[NAME, "MSC4143"]),
            (
                CallError::InvalidBackend {
                    server: owned(NAME),
                    url: owned("livekit"),
                },
                &[NAME, "URL", "livekit"],
            ),
            (
                CallError::TokenUnreadable {
                    service: owned(service),
                },
                &[service],
            ),
            (
                CallError::TokenRefused {
                    service: owned(service),
                    code: refused().0,
                    text: refused().1,
                },
                &[service, "token", "M_FORBIDDEN", "Not on the list"],
            ),
            (
                CallError::MembershipRefused {
                    server: owned(NAME),
                    code: refused().0,
                    text: refused().1,
                },
                &[NAME, "membership", "M_FORBIDDEN", "Not on the list"],
            ),
            (CallError::Removed { host: owned(host) }, &[host]),
            (CallError::CallClosed { host: owned(host) }, &[host]),
            (CallError::JoinedElsewhere { host: owned(host) }, &[host]),
            (
                CallError::BackendFailed {
                    host: owned(host),
                    text: owned("protocol mismatch"),
                },
                &[host, "protocol mismatch"],
            ),
            (
                CallError::HomeserverFailed {
                    server: owned(NAME),
                    code: refused().0,
                    text: refused().1,
                },
                &[NAME, "M_FORBIDDEN", "Not on the list"],
            ),
            (CallError::HomeserverUnreachable { server: owned(NAME) }, &[NAME]),
            (
                CallError::TokenServiceUnreachable {
                    service: owned(service),
                },
                &[service],
            ),
            (CallError::BackendUnreachable { host: owned(host) }, &[host]),
            (
                CallError::PersonWithoutBackend { user: carol.clone() },
                &[carol.as_str()],
            ),
            (
                CallError::PersonWithInvalidBackend {
                    user: carol.clone(),
                    url: owned("livekit"),
                },
                &[carol.as_str(), "URL", "livekit"],
            ),
            (
                CallError::NoAudioOutput {
                    text: owned("no output device"),
                },
                &["audio output", "no output device"],
            ),
            (CallError::LeftRoom, &["hangout"]),
            (
                CallError::Sdk {
                    text: owned("database is locked"),
                },
                &["database is locked"],
            ),
        ];
        for (error, names) in errors {
            let sentence = call_error("hangout", &error);
            for name in names {
                assert!(sentence.contains(name), "{sentence:?} doesn't name {name:?}");
            }
            assert!(
                sentence.starts_with(|first: char| !first.is_lowercase()) || sentence.starts_with(names[0]),
                "{sentence:?}"
            );
            assert_eq!(sentence.matches(". ").count(), 0, "one sentence: {sentence:?}");
            assert!(sentence.ends_with('.') && !sentence.ends_with(".."), "{sentence:?}");
        }
    }

    #[test]
    fn a_refusal_with_no_text_gives_its_code_alone() {
        let refused = call_error(
            "hangout",
            &CallError::TokenRefused {
                service: "livekit-jwt.loaf.example".to_owned(),
                code: "M_FORBIDDEN".to_owned(),
                text: String::new(),
            },
        );
        assert_eq!(refused, "livekit-jwt.loaf.example refused the call token: M_FORBIDDEN.");
    }

    #[test]
    fn an_audio_failure_with_no_text_ends_at_what_failed() {
        for text in ["", "."] {
            let failed = call_error("hangout", &CallError::NoAudioOutput { text: text.to_owned() });
            assert_eq!(failed, "Couldn't open the audio output.");
        }
    }

    #[test]
    fn a_refusal_whose_text_ends_in_a_full_stop_has_one() {
        const NAME: &str = "loaf.moe";
        let refused = call_error(
            "hangout",
            &CallError::MembershipRefused {
                server: NAME.to_owned(),
                code: "M_FORBIDDEN".to_owned(),
                text: "You are not in this room.".to_owned(),
            },
        );
        assert_eq!(
            refused,
            "loaf.moe refused the call membership: You are not in this room (M_FORBIDDEN)."
        );
    }
}
