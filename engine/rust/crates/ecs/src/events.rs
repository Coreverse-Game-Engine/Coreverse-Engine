//! Events: values that systems send to each other, and the bridge to the `event` crate's bus.
//!
//! # Events between systems
//!
//! An event is any `Send + Sync + 'static` value. A system sends events with an [`EventWriter<E>`] and reads them
//! with an [`EventReader<E>`]. The events of one type live in a queue of the world ([`Events<E>`]) that the
//! scheduler makes when a system that uses the type is first run. Reading and writing the queue is a use of a
//! resource, so it takes part in the conflict graph like any other: two writers of one type, or a writer and a
//! reader, never run at the same time and keep the order in which they were added; any number of readers may.
//!
//! * **Lifetime:** a queue has two buffers. Every [`Schedule::run`](crate::Schedule::run) (one frame) starts by
//!   dropping the events of the frame before the last and keeping the events of the last frame, so an event is
//!   readable in the frame it was sent (by the systems that run after the writer) and in the next one (by all of
//!   them), and then it is gone.
//! * **Cursors:** every `EventReader` parameter remembers what it has read, so a reader that runs in both
//!   frames sees an event once. A system that is skipped, or does not run for two frames, misses what was dropped
//!   in between.
//!
//! # The bridge to the `event` bus
//!
//! The bus of [`Scene::set_event_bus`](object_system::Scene::set_event_bus) is for code outside the world (the
//! editor, tools), and it calls handlers at once, which a system cannot do. The two are joined on request, per
//! event type, in both directions:
//!
//! * [`World::forward_events`] publishes the events that systems (or [`World::send_event`]) send on the bus, once
//!   each, in sending order, at the end of every stage;
//! * [`World::receive_events`] subscribes to the bus and turns every event published on it (from any thread, also
//!   the events of `object-system` like `ObjectCreated`) into an event of the world at the start of the next
//!   frame.
//!
//! One type cannot have both directions (an event would go round forever), see [`BridgeError`].

use std::any::TypeId;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use event::{EventBus, Subscription};

use crate::resource::{Resources, Stored};
use crate::world::World;

/// The events of one type that a world keeps: those sent in the last frame and in the one before.
pub struct Events<E> {
    previous: Vec<E>,
    current: Vec<E>,
    /// The number of events that were dropped so far; the index of the first event of `previous`.
    base: u64,
}

impl<E> Default for Events<E> {
    fn default() -> Self {
        Self {
            previous: Vec::new(),
            current: Vec::new(),
            base: 0,
        }
    }
}

impl<E> Events<E> {
    /// An empty queue.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an event.
    pub fn send(&mut self, event: E) {
        self.current.push(event);
    }

    /// The number of events kept (those of the last two frames).
    #[must_use]
    pub fn len(&self) -> usize {
        self.previous.len() + self.current.len()
    }

    /// Whether no event is kept.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.previous.is_empty() && self.current.is_empty()
    }

    /// The number of events ever sent to this queue (kept or dropped).
    #[must_use]
    pub fn total(&self) -> u64 {
        self.base + self.len() as u64
    }

    /// The events that are kept, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &E> {
        self.previous.iter().chain(&self.current)
    }

    /// The kept events with an index of `from` or more (the index counts events from the first one ever sent).
    pub fn iter_since(&self, from: u64) -> impl Iterator<Item = &E> {
        let skip = usize::try_from(from.saturating_sub(self.base)).unwrap_or(usize::MAX);
        self.iter().skip(skip)
    }

    /// Drops every event.
    pub fn clear(&mut self) {
        self.base = self.total();
        self.previous.clear();
        self.current.clear();
    }
}

impl<E: Send + Sync + 'static> Stored for Events<E> {
    fn advance(&mut self) {
        self.base += self.previous.len() as u64;
        std::mem::swap(&mut self.previous, &mut self.current);
        self.current.clear();
    }
}

/// A system parameter that sends events of type `E`.
pub struct EventWriter<'w, E: Send + Sync + 'static>(pub(crate) &'w mut Events<E>);

impl<E: Send + Sync + 'static> EventWriter<'_, E> {
    /// Sends one event.
    pub fn send(&mut self, event: E) {
        self.0.send(event);
    }

    /// Sends several events, in order.
    pub fn send_batch(&mut self, events: impl IntoIterator<Item = E>) {
        self.0.current.extend(events);
    }
}

/// A system parameter that reads the events of type `E` that it has not seen yet.
pub struct EventReader<'w, E: Send + Sync + 'static> {
    pub(crate) events: &'w Events<E>,
    pub(crate) cursor: Arc<AtomicU64>,
}

impl<E: Send + Sync + 'static> EventReader<'_, E> {
    /// The events this parameter has not read yet, oldest first. They count as read from now on, whether or not
    /// the iterator is walked to its end.
    pub fn read(&mut self) -> impl Iterator<Item = &E> {
        let from = self.cursor.swap(self.events.total(), Ordering::Relaxed);
        self.events.iter_since(from)
    }

    /// The number of events not read yet.
    #[must_use]
    pub fn len(&self) -> usize {
        let from = self.cursor.load(Ordering::Relaxed);
        self.events.iter_since(from).count()
    }

    /// Whether there is nothing to read.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Marks everything as read.
    pub fn clear(&mut self) {
        self.cursor.store(self.events.total(), Ordering::Relaxed);
    }
}

/// Why an event type could not be bridged to the bus.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BridgeError {
    /// The type is bridged in the other direction already; both together would send each event round forever.
    #[error("the event type `{event}` is already bridged in the other direction")]
    EchoLoop {
        /// The name of the event type.
        event: &'static str,
    },
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Direction {
    ToBus,
    FromBus,
}

pub(crate) struct BridgeEntry {
    direction: Direction,
    event: TypeId,
    bridge: Box<dyn Bridge>,
}

pub(crate) trait Bridge: Send {
    /// Connects to the world's bus (or disconnects, for `None`).
    fn attach(&mut self, bus: Option<&EventBus>);
    /// Moves what arrived on the bus into the world's queue (`FromBus`).
    fn pull(&mut self, resources: &mut Resources);
    /// Publishes what was sent to the world's queue since the last time (`ToBus`).
    fn push(&mut self, resources: &Resources, bus: &EventBus);
}

struct ToBus<E> {
    next: u64,
    _event: std::marker::PhantomData<fn() -> E>,
}

impl<E: Send + Sync + 'static> Bridge for ToBus<E> {
    fn attach(&mut self, _: Option<&EventBus>) {}

    fn pull(&mut self, _: &mut Resources) {}

    fn push(&mut self, resources: &Resources, bus: &EventBus) {
        let Some(events) = resources.get_stored::<Events<E>>(TypeId::of::<Events<E>>()) else {
            return;
        };
        let from = self.next.max(events.base);
        for event in events.iter_since(from) {
            bus.publish(event);
        }
        self.next = events.total();
    }
}

struct FromBus<E> {
    inbox: Arc<Mutex<Vec<E>>>,
    subscription: Option<Subscription>,
}

impl<E: Clone + Send + Sync + 'static> Bridge for FromBus<E> {
    fn attach(&mut self, bus: Option<&EventBus>) {
        // Dropping the old subscription unsubscribes it.
        self.subscription = bus.map(|bus| {
            let inbox = Arc::clone(&self.inbox);
            bus.subscribe(move |event: &E| {
                inbox
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(event.clone());
            })
        });
    }

    fn pull(&mut self, resources: &mut Resources) {
        let arrived =
            std::mem::take(&mut *self.inbox.lock().unwrap_or_else(PoisonError::into_inner));
        if arrived.is_empty() {
            return;
        }
        let events =
            resources.stored_or_insert_with(TypeId::of::<Events<E>>(), Events::<E>::default);
        events.current.extend(arrived);
    }

    fn push(&mut self, _: &Resources, _: &EventBus) {}
}

impl World {
    /// The queue of events of type `E`, if a system has used the type or an event of it was sent.
    #[must_use]
    pub fn events<E: Send + Sync + 'static>(&self) -> Option<&Events<E>> {
        self.resources
            .get_stored::<Events<E>>(TypeId::of::<Events<E>>())
    }

    /// Sends an event from outside the systems (to be read by the systems of the current or the next frame).
    /// Makes the queue if the type has none yet.
    pub fn send_event<E: Send + Sync + 'static>(&mut self, event: E) {
        self.events_mut::<E>().send(event);
    }

    /// The queue of events of type `E`, made if it does not exist.
    pub fn events_mut<E: Send + Sync + 'static>(&mut self) -> &mut Events<E> {
        self.resources
            .stored_or_insert_with(TypeId::of::<Events<E>>(), Events::<E>::default)
    }

    /// Starts a new frame for the events: what was sent two frames ago is dropped, what was sent in the last
    /// frame stays readable. [`Schedule::run`](crate::Schedule::run) does this itself; call it only when you
    /// send and read events without a schedule.
    pub fn advance_events(&mut self) {
        self.resources.advance();
    }

    /// Publishes the events of type `E` that are sent in the world on the world's event bus, once each, at the
    /// end of every stage. Idempotent.
    ///
    /// # Errors
    ///
    /// [`BridgeError::EchoLoop`] if [`receive_events`](Self::receive_events) is on for the same type.
    pub fn forward_events<E: Send + Sync + 'static>(&mut self) -> Result<(), BridgeError> {
        let events = self.events_mut::<E>().total();
        self.add_bridge(
            Direction::ToBus,
            TypeId::of::<E>(),
            std::any::type_name::<E>(),
            || {
                Box::new(ToBus::<E> {
                    // Events that exist already are not announced.
                    next: events,
                    _event: std::marker::PhantomData,
                })
            },
        )
    }

    /// Turns every `E` published on the world's event bus into an event of the world, at the start of the next
    /// frame. The bus can be set later or replaced; the subscription follows it. Idempotent.
    ///
    /// # Errors
    ///
    /// [`BridgeError::EchoLoop`] if [`forward_events`](Self::forward_events) is on for the same type.
    pub fn receive_events<E: Clone + Send + Sync + 'static>(&mut self) -> Result<(), BridgeError> {
        self.add_bridge(
            Direction::FromBus,
            TypeId::of::<E>(),
            std::any::type_name::<E>(),
            || {
                Box::new(FromBus::<E> {
                    inbox: Arc::new(Mutex::new(Vec::new())),
                    subscription: None,
                })
            },
        )?;
        let bus = self.bus.clone();
        if let Some(entry) = self
            .bridges
            .iter_mut()
            .find(|entry| entry.direction == Direction::FromBus && entry.event == TypeId::of::<E>())
        {
            entry.bridge.attach(bus.as_ref());
        }
        Ok(())
    }

    fn add_bridge(
        &mut self,
        direction: Direction,
        event: TypeId,
        name: &'static str,
        make: impl FnOnce() -> Box<dyn Bridge>,
    ) -> Result<(), BridgeError> {
        let same = |entry: &&BridgeEntry| entry.event == event;
        if let Some(entry) = self.bridges.iter().find(same) {
            return if entry.direction == direction {
                Ok(())
            } else {
                Err(BridgeError::EchoLoop { event: name })
            };
        }
        self.bridges.push(BridgeEntry {
            direction,
            event,
            bridge: make(),
        });
        Ok(())
    }

    /// Connects every bridge to `bus` (called when the world's bus is set).
    pub(crate) fn attach_bridges(&mut self) {
        let bus = self.bus.clone();
        for entry in &mut self.bridges {
            entry.bridge.attach(bus.as_ref());
        }
    }

    /// What happens at the start of a frame: the queues move on, then what arrived on the bus is added.
    pub(crate) fn begin_frame_events(&mut self) {
        self.resources.advance();
        for entry in &mut self.bridges {
            entry.bridge.pull(&mut self.resources);
        }
    }

    /// Publishes what was sent since the last time, for the types that are forwarded (end of a stage).
    pub(crate) fn publish_forwarded_events(&mut self) {
        let Some(bus) = self.bus.as_ref() else {
            return;
        };
        for entry in &mut self.bridges {
            entry.bridge.push(&self.resources, bus);
        }
    }
}
