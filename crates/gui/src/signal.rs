//! A flag another thread raises and a foreground task awaits, so the main
//! thread sleeps until something happened instead of polling. Raises that
//! come before the task looks are one.

use std::future::poll_fn;
use std::sync::Mutex;
use std::task::{Poll, Waker};

#[derive(Default)]
pub(crate) struct Signal {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    raised: bool,
    waker: Option<Waker>,
}

impl Signal {
    pub(crate) fn raise(&self) {
        let waker = {
            let mut state = self.state.lock().unwrap();
            state.raised = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Returns once the flag is raised, and lowers it.
    pub(crate) async fn wait(&self) {
        poll_fn(|task| {
            let mut state = self.state.lock().unwrap();
            if std::mem::take(&mut state.raised) {
                Poll::Ready(())
            } else {
                state.waker = Some(task.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }
}
