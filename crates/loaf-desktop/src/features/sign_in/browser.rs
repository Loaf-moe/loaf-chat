//! The browser step: "finish in your browser" while the sheet is up.

use alloc::rc::Rc;

use gpui::{Context, Window};
use loaf_core::session::{BrowserError, BrowserSignIn, Failed, FinishError};

use super::{Screen, SignInScreen, copy};
use crate::bridge::Bridge;

impl SignInScreen {
    /// Starts the browser sign-in at `index` in the server's list. The
    /// choices give way to "finish in your browser" at once, so a second
    /// press finds nothing to press.
    pub fn start_browser(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Choose {
            server,
            error: _,
            prefill,
        } = &self.screen
        else {
            return;
        };
        let Some(handle) = server.browser_sign_ins().into_iter().nth(index) else {
            return;
        };
        let (server, prefill) = (Rc::clone(server), prefill.clone());
        let name = handle.name().to_owned();
        let attempt = cx.global::<Bridge>().run(cx, handle.sign_in());
        let task = cx.spawn_in(window, async move |this, cx| {
            let outcome = attempt.await;
            drop(this.update(cx, |this, cx| this.browser_answered(outcome, cx)));
        });
        self.screen = Screen::Browser {
            server,
            name,
            prefill,
            _task: task,
        };
        cx.notify();
    }

    /// Stops the browser step: the task's drop closes the sheet.
    pub fn cancel_browser(&mut self, cx: &mut Context<Self>) {
        if let Screen::Browser {
            server,
            name: _,
            prefill,
            _task: _,
        } = &self.screen
        {
            self.screen = Screen::Choose {
                server: Rc::clone(server),
                error: None,
                prefill: prefill.clone(),
            };
            cx.notify();
        }
    }

    /// Shows how the browser step went; success needs nothing, as the root
    /// switches to the signed-in screen.
    fn browser_answered(
        &mut self,
        outcome: Option<Result<(), Failed<BrowserSignIn, BrowserError>>>,
        cx: &mut Context<Self>,
    ) {
        let Screen::Browser {
            server,
            name,
            prefill,
            _task: _,
        } = &self.screen
        else {
            return;
        };
        let error = match outcome {
            Some(Ok(())) => return,
            Some(Err(Failed { handle: _, error })) => error,
            None => BrowserError::CouldntFinish(FinishError::Sdk {
                message: "the sign-in stopped unexpectedly".to_owned(),
            }),
        };
        let error = copy::browser_error(server.name(), name, &error);
        self.screen = Screen::Choose {
            server: Rc::clone(server),
            error,
            prefill: prefill.clone(),
        };
        cx.notify();
    }
}
