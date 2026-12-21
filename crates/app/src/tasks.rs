//! The interface runs on one thread. What takes time (git, the disk) runs on others and is awaited with these.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Poll, Waker};
use std::time::Duration;

/// Runs `future` on the interface's thread, without waiting for it.
pub fn spawn(future: impl Future<Output = ()> + 'static) {
    slint::spawn_local(future).expect("tasks start on the interface's thread");
}

/// The result of `work`, which runs on its own thread.
pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let state: Arc<Mutex<(Option<T>, Option<Waker>)>> = Arc::new(Mutex::new((None, None)));
    let shared = state.clone();
    std::thread::spawn(move || {
        let result = work();
        let mut state = shared.lock().unwrap_or_else(PoisonError::into_inner);
        state.0 = Some(result);
        if let Some(waker) = state.1.take() {
            waker.wake();
        }
    });
    poll_fn(move |context| {
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        match state.0.take() {
            Some(result) => Poll::Ready(result),
            None => {
                state.1 = Some(context.waker().clone());
                Poll::Pending
            }
        }
    })
    .await
}

pub async fn sleep(duration: Duration) {
    let signal = Rc::new(Signal::default());
    let elapsed = signal.wait();
    slint::Timer::single_shot(duration, move || signal.notify());
    elapsed.await;
}

/// Something that happens from time to time and can be waited for.
#[derive(Default)]
pub struct Signal {
    count: Cell<u64>,
    waiting: RefCell<Vec<Waker>>,
}

impl Signal {
    pub fn notify(&self) {
        self.count.set(self.count.get() + 1);
        for waker in self.waiting.take() {
            waker.wake();
        }
    }

    /// Ends the next time it happens, counting from this call.
    pub fn wait(self: &Rc<Self>) -> impl Future<Output = ()> + 'static {
        let signal = self.clone();
        let count = signal.count.get();
        poll_fn(move |context| {
            if signal.count.get() != count {
                return Poll::Ready(());
            }
            signal.waiting.borrow_mut().push(context.waker().clone());
            Poll::Pending
        })
    }
}

/// Lets the tasks that `enter` it go through one at a time, in order.
#[derive(Default)]
pub struct Queue {
    busy: Cell<bool>,
    waiting: RefCell<VecDeque<Waker>>,
}

pub struct Turn(Rc<Queue>);

impl Queue {
    pub async fn enter(self: &Rc<Self>) -> Turn {
        poll_fn(|context| {
            if !self.busy.replace(true) {
                return Poll::Ready(());
            }
            self.waiting.borrow_mut().push_back(context.waker().clone());
            Poll::Pending
        })
        .await;
        Turn(self.clone())
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.busy.set(false);
        if let Some(waker) = self.0.waiting.borrow_mut().pop_front() {
            waker.wake();
        }
    }
}

/// Runs `body` for each item, at most `limit` at a time, and waits for all.
pub async fn for_each<T: 'static, F: Future<Output = ()> + 'static>(
    items: Vec<T>, limit: usize, body: impl Fn(T) -> F + 'static,
) {
    let count = limit.min(items.len());
    let items = Rc::new(RefCell::new(items.into_iter()));
    let body = Rc::new(body);
    let pending = Rc::new(Cell::new(count));
    let finished = Rc::new(Signal::default());
    let end = finished.wait();
    if count == 0 {
        return;
    }
    for _ in 0..count {
        let (items, body, pending, finished) = (items.clone(), body.clone(), pending.clone(), finished.clone());
        spawn(async move {
            loop {
                let item = items.borrow_mut().next();
                let Some(item) = item else { break };
                body(item).await;
            }
            pending.set(pending.get() - 1);
            if pending.get() == 0 {
                finished.notify();
            }
        });
    }
    end.await;
}
