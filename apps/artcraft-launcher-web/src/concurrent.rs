//! Bounded single-threaded async combinators for browser network requests.
//!
//! Pure `std::future` without extra dependencies so the same helpers compile on `wasm32` and run
//! under host unit tests.

use std::future::{Future, poll_fn};
use std::ops::ControlFlow;
use std::pin::Pin;
use std::task::Poll;

/// Polls two fallible futures concurrently until both succeed or either fails.
pub async fn try_join2<T, U, E, F1, F2>(first: F1, second: F2) -> Result<(T, U), E>
where
    F1: Future<Output = Result<T, E>>,
    F2: Future<Output = Result<U, E>>,
{
    let mut first = std::pin::pin!(first);
    let mut second = std::pin::pin!(second);
    let mut out1: Option<T> = None;
    let mut out2: Option<U> = None;

    poll_fn(|cx| {
        if out1.is_none()
            && let Poll::Ready(res) = first.as_mut().poll(cx)
        {
            match res {
                Ok(value) => out1 = Some(value),
                Err(err) => return Poll::Ready(Err(err)),
            }
        }
        if out2.is_none()
            && let Poll::Ready(res) = second.as_mut().poll(cx)
        {
            match res {
                Ok(value) => out2 = Some(value),
                Err(err) => return Poll::Ready(Err(err)),
            }
        }
        if out1.is_some()
            && out2.is_some()
            && let (Some(v1), Some(v2)) = (out1.take(), out2.take())
        {
            return Poll::Ready(Ok((v1, v2)));
        }
        Poll::Pending
    })
    .await
}

/// Drives futures produced from `items` with at most `limit` in flight at once.
///
/// Each result is passed to `on_done` as soon as its future completes. Returning
/// `ControlFlow::Break(())` stops starting new items from `items` while draining futures already
/// in flight; any unstarted items remain in `items` for the caller.
pub async fn for_each_bounded<I, F>(
    items: &mut I,
    limit: usize,
    mut make_future: impl FnMut(I::Item) -> F,
    mut on_done: impl FnMut(F::Output) -> ControlFlow<()>,
) where
    I: Iterator,
    F: Future,
{
    let cap = limit.max(1);
    let mut in_flight: Vec<Pin<Box<F>>> = Vec::with_capacity(cap);
    let mut stopped = false;
    let mut exhausted = false;

    poll_fn(|cx| {
        let mut start = 0;
        loop {
            if !stopped && !exhausted {
                while in_flight.len() < cap {
                    let Some(item) = items.next() else {
                        exhausted = true;
                        break;
                    };
                    in_flight.push(Box::pin(make_future(item)));
                }
            }
            if in_flight.is_empty() {
                return Poll::Ready(());
            }
            if start >= in_flight.len() {
                return Poll::Pending;
            }

            let mut idx = start;
            while let Some(fut) = in_flight.get_mut(idx) {
                match fut.as_mut().poll(cx) {
                    Poll::Ready(output) => {
                        in_flight.swap_remove(idx);
                        if on_done(output).is_break() {
                            stopped = true;
                        }
                    }
                    Poll::Pending => {
                        idx += 1;
                    }
                }
            }
            start = in_flight.len();
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::future::Future;
    use std::ops::ControlFlow;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::task::{Context, Poll, Waker};

    use super::{for_each_bounded, try_join2};

    struct Gate<T> {
        started: Cell<bool>,
        completed: Cell<bool>,
        value: RefCell<Option<T>>,
    }

    impl<T> Gate<T> {
        fn new() -> Rc<Self> {
            Rc::new(Self { started: Cell::new(false), completed: Cell::new(false), value: RefCell::new(None) })
        }

        fn resolve(&self, value: T) {
            *self.value.borrow_mut() = Some(value);
        }
    }

    struct GatedFuture<T> {
        gate: Rc<Gate<T>>,
        active: Option<Rc<Cell<usize>>>,
        peak: Option<Rc<Cell<usize>>>,
    }

    impl<T> Future for GatedFuture<T> {
        type Output = T;

        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            assert!(!self.gate.completed.get(), "completed future must not be polled again");
            if !self.gate.started.replace(true)
                && let (Some(active), Some(peak)) = (&self.active, &self.peak)
            {
                let now = active.get() + 1;
                active.set(now);
                peak.set(peak.get().max(now));
            }
            if let Some(value) = self.gate.value.borrow_mut().take() {
                self.gate.completed.set(true);
                if let Some(active) = &self.active {
                    active.set(active.get() - 1);
                }
                Poll::Ready(value)
            } else {
                Poll::Pending
            }
        }
    }

    #[test]
    fn try_join2_starts_both_concurrently_and_preserves_order() {
        let g1 = Gate::<Result<u32, &'static str>>::new();
        let g2 = Gate::<Result<&'static str, &'static str>>::new();
        let mut fut = std::pin::pin!(try_join2(
            GatedFuture { gate: g1.clone(), active: None, peak: None },
            GatedFuture { gate: g2.clone(), active: None, peak: None },
        ));
        let mut cx = Context::from_waker(Waker::noop());

        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert!(g1.started.get() && g2.started.get(), "both futures must be polled before either resolves");

        // Resolve second before first; second must not be re-polled on the subsequent poll.
        g2.resolve(Ok("sig"));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        g1.resolve(Ok(42));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(Ok((42, "sig"))));
    }

    #[test]
    fn try_join2_fails_without_waiting_for_pending_sibling() {
        let g1 = Gate::<Result<u32, &'static str>>::new();
        let g2 = Gate::<Result<u32, &'static str>>::new();
        let mut fut = std::pin::pin!(try_join2(
            GatedFuture { gate: g1.clone(), active: None, peak: None },
            GatedFuture { gate: g2.clone(), active: None, peak: None },
        ));
        let mut cx = Context::from_waker(Waker::noop());

        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        g2.resolve(Err("boom"));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(Err("boom")));
        assert!(!g1.completed.get(), "still-pending sibling should not block error return");
    }

    #[test]
    fn for_each_bounded_runs_concurrently_within_limit_and_refills_slots() {
        let gates: Vec<_> = (0..7).map(|_| Gate::<usize>::new()).collect();
        let active = Rc::new(Cell::new(0));
        let peak = Rc::new(Cell::new(0));
        let done = Rc::new(RefCell::new(Vec::new()));
        let mut iter = 0..gates.len();

        let done_out = done.clone();
        let active_ref = active.clone();
        let peak_ref = peak.clone();
        let mut fut = std::pin::pin!(for_each_bounded(
            &mut iter,
            3,
            |i| GatedFuture { gate: gates[i].clone(), active: Some(active_ref.clone()), peak: Some(peak_ref.clone()) },
            |i| {
                done_out.borrow_mut().push(i);
                ControlFlow::Continue(())
            },
        ));
        let mut cx = Context::from_waker(Waker::noop());

        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(active.get(), 3);
        assert_eq!(peak.get(), 3);
        assert!(gates[0].started.get() && gates[1].started.get() && gates[2].started.get());
        assert!(!gates[3].started.get());

        // Complete the middle in-flight item first; slot 3 should start immediately on the same poll.
        gates[1].resolve(1);
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(*done.borrow(), vec![1]);
        assert!(gates[3].started.get());
        assert!(!gates[4].started.get());
        assert_eq!(peak.get(), 3);

        // Complete an already-ready item right after refilling to ensure chained refills stay polled.
        gates[4].resolve(4);
        gates[0].resolve(0);
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(*done.borrow(), vec![1, 0, 4]);
        assert!(gates[5].started.get());
        assert!(!gates[6].started.get());

        for i in [2, 3, 5, 6] {
            gates[i].resolve(i);
        }
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(()));
        assert_eq!(done.borrow().len(), gates.len());
        assert_eq!(active.get(), 0);
        assert_eq!(peak.get(), 3);
    }

    #[test]
    fn for_each_bounded_stops_starting_new_items_on_break_and_leaves_remainder() {
        let gates: Vec<_> = (0..6).map(|_| Gate::<usize>::new()).collect();
        let done = Rc::new(RefCell::new(Vec::new()));
        let mut iter = 0..gates.len();

        let done_out = done.clone();
        {
            let mut fut = std::pin::pin!(for_each_bounded(
                &mut iter,
                3,
                |i| GatedFuture { gate: gates[i].clone(), active: None, peak: None },
                |i| {
                    done_out.borrow_mut().push(i);
                    if i == 1 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
                },
            ));
            let mut cx = Context::from_waker(Waker::noop());

            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            gates[1].resolve(1);
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            assert!(!gates[3].started.get(), "no new items may start after Break");

            gates[0].resolve(0);
            gates[2].resolve(2);
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(()));
        }

        let mut completed = done.borrow().clone();
        completed.sort_unstable();
        assert_eq!(completed, vec![0, 1, 2]);
        assert_eq!(iter.collect::<Vec<_>>(), vec![3, 4, 5]);
    }
}
