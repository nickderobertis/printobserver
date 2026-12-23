//! An event log and an image store that can refuse what a periodic
//! observation writes, every event of one kind, or a read asking for one
//! kind, under a running server.
//!
//! Everything else is the durable store's own answer: this stands between the
//! server and that store, passing every call through, so that a journey can
//! refuse one print's observation, hold one in flight while an alert arrives
//! for the same print, hold the next event of one kind in flight and then
//! write it, or refuse the frame an observation takes — and watch the running
//! server carry on once the store answers again.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use printobserver_core::ImageRecord;
use printobserver_core::store::{
    AuditPage, BoxFuture, EventDraft, EventStore, HistoryQuery, ImageDraft, ImageLookup,
    ImageStore, StoreError, StoredQuery, StoredSignal, Stores,
};
use printobserver_types::{EventId, EventRecord, ImageId, PrintId, RawBytes};
use tokio::sync::Notify;

/// What the store says when it refuses an image: its bytes could not be
/// written.
pub const DETAIL: &str = "the disk is full";

/// What the store says when it refuses an event.
pub const EVENT_DETAIL: &str = "the database is locked";

/// The kind of event a periodic observation is written down as.
const OBSERVATION: &str = "periodic_observation";

/// An event log and an image store passing every call to the durable store's,
/// but for the writes a journey has told it to refuse.
pub struct HeldEvents {
    /// The event log every call is passed to.
    events: Arc<dyn EventStore>,
    /// The image store every call is passed to.
    images: Arc<dyn ImageStore>,
    /// The prints whose observations are refused.
    refused: Mutex<HashSet<PrintId>>,
    /// Whether the next observation is held until released, and then refused.
    holding: AtomicBool,
    /// Signalled when an observation is being held.
    held: Notify,
    /// Signalled to let a held observation go, refused.
    released: Notify,
    /// Whether every image is refused.
    refusing_images: AtomicBool,
    /// The event kinds whose every append is refused.
    refused_kinds: Mutex<HashSet<String>>,
    /// The event kinds a history read asking for is refused.
    refused_reads: Mutex<HashSet<String>>,
    /// The kind whose next append is held in flight until let through.
    holding_kind: Mutex<Option<String>>,
    /// Signalled when an append of that kind is being held.
    kind_held: Notify,
    /// Signalled to let the held append of that kind through.
    kind_let_through: Notify,
}

impl HeldEvents {
    /// Stand between the server and `stores`' event log and image store,
    /// refusing nothing yet.
    #[must_use]
    pub fn over(mut stores: Stores) -> (Stores, Arc<Self>) {
        let held = Arc::new(Self {
            events: Arc::clone(&stores.events),
            images: Arc::clone(&stores.images),
            refused: Mutex::new(HashSet::new()),
            holding: AtomicBool::new(false),
            held: Notify::new(),
            released: Notify::new(),
            refusing_images: AtomicBool::new(false),
            refused_kinds: Mutex::new(HashSet::new()),
            refused_reads: Mutex::new(HashSet::new()),
            holding_kind: Mutex::new(None),
            kind_held: Notify::new(),
            kind_let_through: Notify::new(),
        });
        stores.events = Arc::clone(&held) as Arc<dyn EventStore>;
        stores.images = Arc::clone(&held) as Arc<dyn ImageStore>;
        (stores, held)
    }

    /// Refuse one print's observations from now on, or stop refusing them.
    pub fn refusing_observations_of(&self, print_id: PrintId, refusing: bool) {
        let mut refused = self.refused.lock().expect("the set is not poisoned");
        if refusing {
            refused.insert(print_id);
        } else {
            refused.remove(&print_id);
        }
    }

    /// Hold the next observation written until [`Self::release`], then refuse
    /// it; answer once one is being held.
    pub async fn hold_the_next_observation(&self) {
        self.holding.store(true, Ordering::SeqCst);
        self.held.notified().await;
    }

    /// Let the observation being held go, refused, and hold no more.
    pub fn release(&self) {
        self.holding.store(false, Ordering::SeqCst);
        self.released.notify_one();
    }

    /// Hold the next append of one kind in flight, until
    /// [`Self::let_through`] writes it.
    pub fn hold_the_next(&self, kind: &str) {
        *self.holding_kind.lock().expect("the kind is not poisoned") = Some(kind.to_owned());
    }

    /// Answer once the append [`Self::hold_the_next`] named is being held.
    pub async fn holding(&self) {
        self.kind_held.notified().await;
    }

    /// Write the append being held, as the durable store writes it — or refuse
    /// it, when [`Self::refusing_kind`] refuses its kind by now.
    pub fn let_through(&self) {
        self.kind_let_through.notify_one();
    }

    /// Refuse every append of one kind from now on, or stop refusing them.
    pub fn refusing_kind(&self, kind: &str, refusing: bool) {
        let mut refused = self.refused_kinds.lock().expect("the set is not poisoned");
        if refusing {
            refused.insert(kind.to_owned());
        } else {
            refused.remove(kind);
        }
    }

    /// Refuse every history read asking for one kind from now on, or stop
    /// refusing them.
    pub fn refusing_reads_of(&self, kind: &str, refusing: bool) {
        let mut refused = self.refused_reads.lock().expect("the set is not poisoned");
        if refusing {
            refused.insert(kind.to_owned());
        } else {
            refused.remove(kind);
        }
    }

    /// Refuse every image from now on, or stop refusing them.
    pub fn refusing_images(&self, refusing: bool) {
        self.refusing_images.store(refusing, Ordering::SeqCst);
    }
}

/// The refusal this store answers a refused image with: its bytes could not
/// be written, which is how a full disk refuses one.
fn refusal<T>() -> Result<T, StoreError> {
    Err(StoreError::Io {
        detail: DETAIL.to_owned(),
    })
}

/// The refusal this store answers a refused event with: the database's own,
/// so that nothing reads it as a frame that could not be kept.
fn event_refusal<T>() -> Result<T, StoreError> {
    Err(StoreError::Database {
        detail: EVENT_DETAIL.to_owned(),
    })
}

impl HeldEvents {
    /// Whether a journey has told this store to refuse this draft's kind.
    fn refuses(&self, draft: &EventDraft) -> bool {
        self.refused_kinds
            .lock()
            .expect("the set is not poisoned")
            .contains(draft.kind().as_str())
    }

    /// Pass one append through `write`, unless a journey has told this store
    /// to refuse or hold it.
    fn gated<'a>(
        &'a self,
        draft: EventDraft,
        write: impl FnOnce(EventDraft) -> BoxFuture<'a, Result<EventRecord, StoreError>> + Send + 'a,
    ) -> BoxFuture<'a, Result<EventRecord, StoreError>> {
        if self.refuses(&draft) {
            return Box::pin(async { event_refusal() });
        }
        let held_kind = {
            let mut holding = self.holding_kind.lock().expect("the kind is not poisoned");
            let held = holding.as_deref() == Some(draft.kind().as_str());
            if held {
                *holding = None;
            }
            held
        };
        if held_kind {
            return Box::pin(async move {
                self.kind_held.notify_one();
                self.kind_let_through.notified().await;
                if self.refuses(&draft) {
                    return event_refusal();
                }
                write(draft).await
            });
        }
        if draft.kind().as_str() != OBSERVATION {
            return write(draft);
        }
        if self.holding.swap(false, Ordering::SeqCst) {
            return Box::pin(async {
                self.held.notify_one();
                self.released.notified().await;
                event_refusal()
            });
        }
        let refused = draft.print_id.is_some_and(|print_id| {
            self.refused
                .lock()
                .expect("the set is not poisoned")
                .contains(&print_id)
        });
        if refused {
            return Box::pin(async { event_refusal() });
        }
        write(draft)
    }
}

impl EventStore for HeldEvents {
    fn append_event(&self, draft: EventDraft) -> BoxFuture<'_, Result<EventRecord, StoreError>> {
        self.gated(draft, |draft| self.events.append_event(draft))
    }

    // An event written with its frame is refused whole when either half
    // would be: the event as an append is, or its frame as an image is.
    fn append_event_with_image(
        &self,
        draft: EventDraft,
        image: ImageDraft,
    ) -> BoxFuture<'_, Result<EventRecord, StoreError>> {
        if self.refusing_images.load(Ordering::SeqCst) {
            return Box::pin(async { refusal() });
        }
        self.gated(draft, move |draft| {
            self.events.append_event_with_image(draft, image)
        })
    }

    fn history(&self, query: HistoryQuery) -> BoxFuture<'_, Result<Vec<EventRecord>, StoreError>> {
        let refused = self.refused_reads.lock().expect("the set is not poisoned");
        if query
            .kinds
            .iter()
            .any(|kind| refused.contains(kind.as_str()))
        {
            return Box::pin(async { event_refusal() });
        }
        drop(refused);
        self.events.history(query)
    }

    fn audit_page(
        &self,
        print_id: PrintId,
        after: Option<EventId>,
        page_size: u32,
    ) -> BoxFuture<'_, Result<AuditPage, StoreError>> {
        self.events.audit_page(print_id, after, page_size)
    }

    fn stored_after(
        &self,
        query: StoredQuery,
    ) -> BoxFuture<'_, Result<Vec<EventRecord>, StoreError>> {
        self.events.stored_after(query)
    }

    fn newest_stored(&self) -> BoxFuture<'_, Result<Option<EventId>, StoreError>> {
        self.events.newest_stored()
    }

    fn on_stored(&self, signal: StoredSignal) {
        self.events.on_stored(signal);
    }
}

impl ImageStore for HeldEvents {
    fn put_image(
        &self,
        print_id: PrintId,
        event_id: EventId,
        source_url: Option<String>,
        content_type: String,
        bytes: RawBytes,
    ) -> BoxFuture<'_, Result<ImageRecord, StoreError>> {
        if self.refusing_images.load(Ordering::SeqCst) {
            return Box::pin(async { refusal() });
        }
        self.images
            .put_image(print_id, event_id, source_url, content_type, bytes)
    }

    fn image(&self, image_id: ImageId) -> BoxFuture<'_, Result<ImageLookup, StoreError>> {
        self.images.image(image_id)
    }
}
