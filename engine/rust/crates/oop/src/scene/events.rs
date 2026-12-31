//! Events between behaviours, and from an [`EventBus`] to behaviours.
//!
//! What is sent is kept aside until the next update starts, and then every behaviour can read it for that whole
//! update. So who hears an event does not depend on who runs first.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use event::{EventBus, Subscription};

use super::OopScene;

/// The events of one type.
struct Queue<E> {
    /// What this update reads.
    readable: Vec<E>,
    /// What the next one will.
    sent: Vec<E>,
    /// What the bus delivered, if the scene listens to one.
    inbox: Option<(Arc<Mutex<Vec<E>>>, Subscription)>,
}

impl<E> Default for Queue<E> {
    fn default() -> Self {
        Self {
            readable: Vec::new(),
            sent: Vec::new(),
            inbox: None,
        }
    }
}

trait AnyQueue: Send + Sync {
    fn advance(&mut self);
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<E: Send + Sync + 'static> AnyQueue for Queue<E> {
    fn advance(&mut self) {
        if let Some((inbox, _)) = &self.inbox {
            self.sent
                .append(&mut inbox.lock().unwrap_or_else(PoisonError::into_inner));
        }
        self.readable.clear();
        std::mem::swap(&mut self.readable, &mut self.sent);
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[derive(Default)]
pub(super) struct EventQueues(HashMap<TypeId, Box<dyn AnyQueue>>);

impl EventQueues {
    /// Makes what was sent readable and forgets what was.
    pub(super) fn advance(&mut self) {
        for queue in self.0.values_mut() {
            queue.advance();
        }
    }

    fn queue<E: Send + Sync + 'static>(&mut self) -> Option<&mut Queue<E>> {
        self.0
            .entry(TypeId::of::<E>())
            .or_insert_with(|| Box::new(Queue::<E>::default()))
            .as_any_mut()
            .downcast_mut()
    }
}

impl OopScene {
    /// Sends an event to the behaviours: they can read it during the next update.
    pub fn send_event<E: Send + Sync + 'static>(&mut self, event: E) {
        if let Some(queue) = self.events.queue::<E>() {
            queue.sent.push(event);
        }
    }

    /// The events of this type sent before the running update started (after an update: the ones it could read),
    /// in the order they were sent.
    #[must_use]
    pub fn events<E: Send + Sync + 'static>(&self) -> &[E] {
        self.events
            .0
            .get(&TypeId::of::<E>())
            .and_then(|queue| queue.as_any().downcast_ref::<Queue<E>>())
            .map_or(&[], |queue| &queue.readable)
    }

    /// Makes the events of this type that are published on `bus` readable to the behaviours, from the next
    /// update after they were published. They come after the events sent with [`send_event`](Self::send_event).
    ///
    /// This is how behaviours hear what an [`EventBus`] delivers, including this scene's own events: a handler of
    /// the bus cannot reach the scene. Calling it again for the same type replaces the bus.
    pub fn receive_bus_events<E: Clone + Send + Sync + 'static>(&mut self, bus: &EventBus) {
        let inbox = Arc::new(Mutex::new(Vec::new()));
        let target = Arc::clone(&inbox);
        let subscription = bus.subscribe(move |event: &E| {
            target
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(event.clone());
        });
        if let Some(queue) = self.events.queue::<E>() {
            queue.inbox = Some((inbox, subscription));
        }
    }

    /// Stops listening to the bus for this type, and drops what it delivered and was not read yet.
    pub fn stop_receiving_bus_events<E: Send + Sync + 'static>(&mut self) {
        if let Some(queue) = self.events.queue::<E>() {
            queue.inbox = None;
        }
    }
}
