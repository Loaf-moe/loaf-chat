//! The username and password form.

use alloc::rc::Rc;

use gpui::{AppContext as _, Context, Entity, Focusable as _, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use loaf_core::session::{EmptyFields, PasswordError, PasswordSignIn, Server, Username};

use super::countdown::Countdown;
use super::{Screen, SignInScreen};

use crate::messages;

/// The form's state; the screen owns it while it shows.
pub struct PasswordForm {
    /// The server signed in to.
    pub server: Rc<Server>,
    /// The username field.
    pub username: Entity<InputState>,
    /// The password field, masked.
    pub password: Entity<InputState>,
    /// Why the last try failed.
    pub error: Option<FormError>,
    /// The sign-in in flight; the controls are disabled while it runs.
    pub running: Option<Task<()>>,
    /// The rate-limit countdown, while the server asks to wait.
    pub retry: Option<Entity<Countdown>>,
    /// Enter in either field, and the countdown's ticks.
    pub subscriptions: Vec<Subscription>,
}

/// The form's two fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordField {
    /// The username.
    Username,
    /// The password.
    Password,
}

/// Where a failed try's error shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorPlace {
    /// Under the field it's about.
    Field(PasswordField),
    /// Above the form, for an error about neither field.
    Form,
}

impl From<&PasswordError> for ErrorPlace {
    fn from(error: &PasswordError) -> Self {
        match error {
            PasswordError::Empty(EmptyFields::Username | EmptyFields::Both)
            | PasswordError::InvalidUsername
            | PasswordError::OtherServer { user: _, server: _ } => Self::Field(PasswordField::Username),
            PasswordError::Empty(EmptyFields::Password) | PasswordError::WrongPassword => {
                Self::Field(PasswordField::Password)
            }
            PasswordError::NotStarted(_)
            | PasswordError::Account(_)
            | PasswordError::RateLimited { retry_after: _ }
            | PasswordError::Refused(_)
            | PasswordError::CouldntReach(_)
            | PasswordError::CouldntFinish(_) => Self::Form,
        }
    }
}

/// Why a try failed, and where it shows.
pub struct FormError {
    /// Where it shows.
    pub place: ErrorPlace,
    /// What went wrong, as a sentence.
    pub text: String,
}

impl FormError {
    /// The error for `error` on a try at `server` as `username`.
    fn new(server: &str, username: &str, error: &PasswordError) -> Self {
        Self {
            place: error.into(),
            text: messages::password_error(server, &user_id(server, username), error),
        }
    }
}

/// The full id for `username` on `server`, as the server reads it: the `@` is
/// optional, and a typed server is kept.
fn user_id(server: &str, username: &str) -> String {
    Username::parse(username).map_or_else(|| username.trim().to_owned(), |username| username.full_id(server))
}

impl PasswordForm {
    /// The error to show under `field`, if it has one.
    pub fn error_for(&self, field: PasswordField) -> Option<String> {
        self.error_at(ErrorPlace::Field(field))
    }

    /// The error about neither field, if there is one.
    pub fn form_error(&self) -> Option<String> {
        self.error_at(ErrorPlace::Form)
    }

    /// The error shown at `place`, if any.
    fn error_at(&self, place: ErrorPlace) -> Option<String> {
        self.error
            .as_ref()
            .filter(|error| error.place == place)
            .map(|error| error.text.clone())
    }

    /// "sign in", "signing in", or the countdown, for the button.
    pub fn button_label(&self, cx: &gpui::App) -> (String, bool) {
        if let Some(label) = self.retry.as_ref().and_then(|retry| retry.read(cx).label()) {
            (label, false)
        } else if self.running.is_some() {
            (messages::SIGNING_IN.to_owned(), false)
        } else {
            (messages::SIGN_IN.to_owned(), true)
        }
    }
}

impl SignInScreen {
    /// Shows the password form for `server`, the username filled from a
    /// typed user id.
    pub fn show_password(
        &mut self,
        server: Rc<Server>,
        prefill: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let username = cx.new(|cx| {
            let mut field = InputState::new(window, cx);
            if let Some(prefill) = prefill {
                field.set_value(prefill, window, cx);
            }
            field
        });
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let submit_on_enter = |this: &mut Self,
                               _: &Entity<InputState>,
                               event: &InputEvent,
                               window: &mut Window,
                               cx: &mut Context<Self>| {
            if matches!(event, InputEvent::PressEnter { secondary: _, shift: _ }) {
                this.submit_password(window, cx);
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(&username, window, submit_on_enter),
            cx.subscribe_in(&password, window, submit_on_enter),
        ];
        username.read(cx).focus_handle(cx).focus(window, cx);
        self.screen = Screen::Password(PasswordForm {
            server,
            username,
            password,
            error: None,
            running: None,
            retry: None,
            subscriptions,
        });
        cx.notify();
    }

    /// Signs in with what the fields hold, unless a try is running or the
    /// server asked to wait.
    pub fn submit_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Password(form) = &mut self.screen else {
            return;
        };
        let waiting = form
            .retry
            .as_ref()
            .is_some_and(|retry| retry.read(cx).label().is_some());
        if form.running.is_some() || waiting {
            return;
        }
        let Some(handle) = form.server.password_sign_in() else {
            return;
        };
        let user = form.username.read(cx).value().to_string();
        let password = form.password.read(cx).value().to_string();
        let attempt = cx.background_executor().spawn(sign_in(handle, user, password));
        form.error = None;
        form.running = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = attempt.await;
            drop(this.update_in(cx, |this, window, cx| this.show_password_outcome(outcome, window, cx)));
        }));
        cx.notify();
    }

    /// Shows how a password try went; success needs nothing, as the root
    /// switches to the signed-in screen.
    fn show_password_outcome(
        &mut self,
        outcome: Result<(), PasswordError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Screen::Password(form) = &mut self.screen else {
            return;
        };
        form.running = None;
        let Err(error) = outcome else {
            return;
        };
        let username = form.username.read(cx).value().to_string();
        if let PasswordError::RateLimited { retry_after } = &error {
            let seconds = retry_after.as_secs().max(1);
            let countdown = cx.new(|cx| Countdown::start(seconds, cx));
            form.subscriptions.push(cx.observe(&countdown, |_, _, cx| cx.notify()));
            form.retry = Some(countdown);
        }
        let error = FormError::new(form.server.name(), &username, &error);
        // An error about neither field leaves the password ready to try again.
        let input = match error.place {
            ErrorPlace::Field(PasswordField::Username) => &form.username,
            ErrorPlace::Field(PasswordField::Password) | ErrorPlace::Form => &form.password,
        };
        form.error = Some(error);
        input.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}

/// One password try, owning its inputs so it can run on the core's runtime.
async fn sign_in(handle: PasswordSignIn, user: String, password: String) -> Result<(), PasswordError> {
    handle.sign_in(&user, &password).await
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;

    use loaf_core::session::{EmptyFields, PasswordError, Unreachable};

    use super::*;

    #[test]
    fn errors_sit_under_the_field_theyre_about() {
        let cases = [
            (
                PasswordError::Empty(EmptyFields::Username),
                ErrorPlace::Field(PasswordField::Username),
            ),
            (
                PasswordError::Empty(EmptyFields::Both),
                ErrorPlace::Field(PasswordField::Username),
            ),
            (
                PasswordError::InvalidUsername,
                ErrorPlace::Field(PasswordField::Username),
            ),
            (
                PasswordError::OtherServer {
                    user: "@sam:matrix.org".to_owned(),
                    server: "matrix.org".to_owned(),
                },
                ErrorPlace::Field(PasswordField::Username),
            ),
            (
                PasswordError::Empty(EmptyFields::Password),
                ErrorPlace::Field(PasswordField::Password),
            ),
            (PasswordError::WrongPassword, ErrorPlace::Field(PasswordField::Password)),
            (PasswordError::CouldntReach(Unreachable::Connect), ErrorPlace::Form),
            (
                PasswordError::RateLimited {
                    retry_after: Duration::from_secs(3),
                },
                ErrorPlace::Form,
            ),
        ];
        for (error, place) in cases {
            assert_eq!(ErrorPlace::from(&error), place, "{error:?}");
        }
    }
}
