// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Turns a device's "Online" announcements into `on_connected` callbacks.

use std::sync::Weak;

use tokio::sync::watch;

use crate::state::DeviceState;
use crate::subscription::{Availability, CallbackRegistry};

/// Notifies `on_connected` callbacks each time the device announces itself.
///
/// The callbacks receive the device's state, which has to be queried. This runs
/// in its own task because the broker event loop must stay free to deliver the
/// responses to that query.
///
/// If the device goes offline, or announces itself again, while its state is
/// being queried, the query is abandoned. A connection is therefore never
/// reported after a more recent disconnection.
///
/// `query` returns `None` when the device can no longer be queried. The task
/// ends when the callback registry is dropped.
pub(super) async fn notify_when_online<Q, Fut>(
    mut availability: watch::Receiver<Availability>,
    callbacks: Weak<CallbackRegistry>,
    query: Q,
) where
    Q: Fn() -> Fut,
    Fut: Future<Output = Option<DeviceState>>,
{
    while availability.changed().await.is_ok() {
        while *availability.borrow_and_update() == Availability::Online {
            let is_observed = callbacks
                .upgrade()
                .is_some_and(|registry| registry.has_connected_callbacks());
            if !is_observed {
                break;
            }

            let state = tokio::select! {
                biased;
                // Outdated: go back and look at the new availability.
                changed = availability.changed() => match changed {
                    Ok(()) => continue,
                    Err(_) => return,
                },
                state = query() => state,
            };

            // Holding this borrow blocks availability updates, so a disconnection
            // cannot be dispatched until the connected callbacks have returned.
            let current = availability.borrow();
            if current.has_changed() {
                continue;
            }
            if let (Some(state), Some(registry)) = (state, callbacks.upgrade()) {
                registry.dispatch_connected(&state);
            }
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PowerState;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;
    use tokio::sync::mpsc;
    use tokio::task::JoinHandle;
    use tokio::time::{sleep, timeout};

    /// Time taken by the simulated state query. Tests run on a paused clock.
    const QUERY_TIME: Duration = Duration::from_secs(1);

    #[derive(Debug, PartialEq)]
    enum Event {
        Connected(Option<PowerState>),
        Disconnected,
    }

    struct Fixture {
        registry: Arc<CallbackRegistry>,
        queries: Arc<AtomicU32>,
        task: JoinHandle<()>,
    }

    fn start() -> Fixture {
        let registry = Arc::new(CallbackRegistry::new());
        let queries = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&queries);
        let query = move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async {
                sleep(QUERY_TIME).await;
                let mut state = DeviceState::new();
                state.set_power(1, PowerState::On);
                Some(state)
            }
        };
        let task = tokio::spawn(notify_when_online(
            registry.watch_availability(),
            Arc::downgrade(&registry),
            query,
        ));
        Fixture {
            registry,
            queries,
            task,
        }
    }

    fn record_events(registry: &CallbackRegistry) -> mpsc::UnboundedReceiver<Event> {
        let (tx, rx) = mpsc::unbounded_channel();
        let connected_tx = tx.clone();
        registry.on_connected(move |state| {
            connected_tx.send(Event::Connected(state.power(1))).unwrap();
        });
        registry.on_disconnected(move || tx.send(Event::Disconnected).unwrap());
        rx
    }

    fn drain(rx: &mut mpsc::UnboundedReceiver<Event>) -> Vec<Event> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn reports_queried_state_when_device_comes_online() {
        let fixture = start();
        let mut events = record_events(&fixture.registry);

        fixture.registry.announce_online(false);
        sleep(QUERY_TIME * 2).await;

        assert_eq!(drain(&mut events), [Event::Connected(Some(PowerState::On))]);
    }

    #[tokio::test(start_paused = true)]
    async fn reports_every_announcement() {
        let fixture = start();
        let mut events = record_events(&fixture.registry);

        // A device that restarts quickly announces itself without going offline.
        for _ in 0..2 {
            fixture.registry.announce_online(false);
            sleep(QUERY_TIME * 2).await;
        }

        assert_eq!(drain(&mut events).len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn ignores_retained_announcements_already_known() {
        let fixture = start();
        let mut events = record_events(&fixture.registry);

        for _ in 0..2 {
            fixture.registry.announce_online(true);
            sleep(QUERY_TIME * 2).await;
        }
        for _ in 0..2 {
            fixture.registry.announce_offline(true);
        }

        assert_eq!(
            drain(&mut events),
            [Event::Connected(Some(PowerState::On)), Event::Disconnected]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn retained_announcements_count_again_after_the_loss_of_the_broker() {
        let fixture = start();
        let mut events = record_events(&fixture.registry);

        fixture.registry.announce_online(true);
        sleep(QUERY_TIME * 2).await;
        fixture.registry.dispatch_disconnected();
        fixture.registry.announce_online(true);
        sleep(QUERY_TIME * 2).await;

        assert_eq!(drain(&mut events).len(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn abandons_query_when_device_goes_offline_again() {
        let fixture = start();
        let mut events = record_events(&fixture.registry);

        fixture.registry.announce_online(false);
        sleep(QUERY_TIME / 2).await;
        fixture.registry.dispatch_disconnected();
        sleep(QUERY_TIME * 2).await;

        assert_eq!(fixture.queries.load(Ordering::SeqCst), 1);
        assert_eq!(drain(&mut events), [Event::Disconnected]);
    }

    #[tokio::test(start_paused = true)]
    async fn reports_once_when_announced_again_during_query() {
        let fixture = start();
        let mut events = record_events(&fixture.registry);

        fixture.registry.announce_online(false);
        sleep(QUERY_TIME / 2).await;
        fixture.registry.announce_online(false);
        sleep(QUERY_TIME * 3).await;

        assert_eq!(fixture.queries.load(Ordering::SeqCst), 2);
        assert_eq!(drain(&mut events).len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn does_not_query_without_connected_callback() {
        let fixture = start();

        fixture.registry.announce_online(false);
        sleep(QUERY_TIME * 2).await;

        assert_eq!(fixture.queries.load(Ordering::SeqCst), 0);
        assert!(!fixture.task.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn ends_when_registry_is_dropped() {
        let Fixture { registry, task, .. } = start();
        tokio::task::yield_now().await;
        assert!(!task.is_finished());

        drop(registry);

        timeout(QUERY_TIME, task).await.unwrap().unwrap();
    }
}
