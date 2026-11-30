//! The username and password form.

use alloc::rc::Rc;

use gpui::{AppContext as _, Context, Entity, Focusable as _, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use loaf_core::session::{EmptyFields, Failed, FinishError, PasswordError, PasswordSignIn, Server};

use super::countdown::Countdown;
use super::{Screen, SignInScreen, copy};
use crate::bridge::Bridge;

/// The form's state; the screen owns it while it shows.
pub struct PasswordForm {
    /// The server signed in to.
    pub server: Rc<Server>,
    /// The username field.
    pub username: Entity<InputState>,
    /// The password field, masked.
    pub password: Entity<InputState>,
    /// Why the last try failed.
    pub error: Option<String>,
    /// The sign-in in flight; the controls are disabled while it runs.
    pub running: Option<Task<()>>,
    /// The rate-limit countdown, while the server asks to wait.
    pub retry: Option<Entity<Countdown>>,
    /// Enter in either field, and the countdown's ticks.
    pub subscriptions: Vec<Subscription>,
}

impl PasswordForm {
    /// "sign in", "signing in…", or the countdown, for the button.
    pub fn button_label(&self, cx: &gpui::App) -> (String, bool) {
        if let Some(label) = self.retry.as_ref().and_then(|retry| retry.read(cx).label()) {
            (label, false)
        } else if self.running.is_some() {
            ("signing in…".to_owned(), false)
        } else {
            ("sign in".to_owned(), true)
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
            let mut field = InputState::new(window, cx).placeholder("username");
            if let Some(prefill) = prefill {
                field.set_value(prefill, window, cx);
            }
            field
        });
        let password = cx.new(|cx| InputState::new(window, cx).placeholder("password").masked(true));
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
        let attempt = cx.global::<Bridge>().run(cx, sign_in(handle, user, password));
        form.error = None;
        form.running = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = attempt.await;
            drop(this.update_in(cx, |this, window, cx| this.password_answered(outcome, window, cx)));
        }));
        cx.notify();
    }

    /// Shows how a password try went; success needs nothing, as the root
    /// switches to the signed-in screen.
    fn password_answered(
        &mut self,
        outcome: Option<Result<(), Failed<PasswordSignIn, PasswordError>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Screen::Password(form) = &mut self.screen else {
            return;
        };
        form.running = None;
        let error = match outcome {
            Some(Ok(())) => return,
            Some(Err(Failed { handle: _, error })) => error,
            None => PasswordError::CouldntFinish(FinishError::Sdk {
                message: "the sign-in stopped unexpectedly".to_owned(),
            }),
        };
        form.error = Some(copy::password_error(form.server.name(), &error));
        if let PasswordError::RateLimited { retry_after } = &error {
            let seconds = retry_after.as_secs().max(1);
            let countdown = cx.new(|cx| Countdown::start(seconds, cx));
            form.subscriptions.push(cx.observe(&countdown, |_, _, cx| cx.notify()));
            form.retry = Some(countdown);
        }
        let field = match error {
            PasswordError::Empty(EmptyFields::Username | EmptyFields::Both) | PasswordError::InvalidUsername => {
                &form.username
            }
            PasswordError::Empty(EmptyFields::Password)
            | PasswordError::Busy
            | PasswordError::NotSignedOut
            | PasswordError::WrongPassword
            | PasswordError::Account(_)
            | PasswordError::RateLimited { retry_after: _ }
            | PasswordError::Refused { code: _, message: _ }
            | PasswordError::CouldntReach(_)
            | PasswordError::CouldntFinish(_) => &form.password,
        };
        field.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}

/// One password try, owning its inputs so it can run on the core's runtime.
#[expect(
    clippy::result_large_err,
    reason = "Core's Failed hands the sign-in handle back with the error"
)]
async fn sign_in(
    handle: PasswordSignIn,
    user: String,
    password: String,
) -> Result<(), Failed<PasswordSignIn, PasswordError>> {
    handle.sign_in(&user, &password).await
}
