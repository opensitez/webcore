//! Shared ownership of a live DOM between a browser context and its host bridge.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::Document;

#[derive(Clone)]
pub struct BrowserDocument {
    document: Arc<Mutex<Document>>,
    resources_dirty: Arc<AtomicBool>,
    external_writes_pending: Arc<AtomicBool>,
    wake: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
}

impl BrowserDocument {
    pub fn new(document: Document) -> Self {
        Self {
            document: Arc::new(Mutex::new(document)),
            resources_dirty: Arc::new(AtomicBool::new(true)),
            external_writes_pending: Arc::new(AtomicBool::new(false)),
            wake: Arc::new(Mutex::new(None)),
        }
    }

    pub fn read(&self) -> DocumentRead<'_> {
        DocumentRead::Shared(
            self.document
                .lock()
                .expect("browser document lock poisoned"),
        )
    }

    pub fn write(&self) -> DocumentWrite<'_> {
        DocumentWrite::ExternalShared {
            document: Some(self.document.lock().expect("browser document lock poisoned")),
            changed: false,
            pending: &self.external_writes_pending,
            wake: &self.wake,
        }
    }

    pub(crate) fn write_trusted(&self) -> DocumentWrite<'_> {
        DocumentWrite::Shared(
            self.document
                .lock()
                .expect("browser document lock poisoned"),
        )
    }

    /// Consume while holding a document guard, so all observed writes are complete.
    pub(crate) fn take_external_writes(&self) -> bool {
        self.external_writes_pending.swap(false, Ordering::AcqRel)
    }

    pub fn resources_changed(&self) {
        self.resources_dirty.store(true, Ordering::Release);
    }

    pub(crate) fn set_wake_callback(&self, wake: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.wake.lock().expect("browser wake lock poisoned") = wake;
    }

    /// Wake the browser after an external producer queues document work.
    pub fn notify_pending_tasks(&self) {
        let wake = self.wake.lock().expect("browser wake lock poisoned").clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    pub(crate) fn take_resource_changes(&self) -> bool {
        self.resources_dirty.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn same_document(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.document, &other.document)
    }
}

pub enum DocumentRead<'a> {
    Borrowed(&'a Document),
    Shared(MutexGuard<'a, Document>),
}

impl Deref for DocumentRead<'_> {
    type Target = Document;
    fn deref(&self) -> &Document {
        match self {
            Self::Borrowed(document) => document,
            Self::Shared(document) => document,
        }
    }
}

pub enum DocumentWrite<'a> {
    Borrowed(&'a mut Document),
    ExternalBorrowed {
        document: Option<&'a mut Document>,
        changed: bool,
        pending: &'a mut bool,
        wake: Option<&'a Arc<dyn Fn() + Send + Sync>>,
    },
    Shared(MutexGuard<'a, Document>),
    ExternalShared {
        document: Option<MutexGuard<'a, Document>>,
        changed: bool,
        pending: &'a AtomicBool,
        wake: &'a Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    },
}

impl Deref for DocumentWrite<'_> {
    type Target = Document;
    fn deref(&self) -> &Document {
        match self {
            Self::Borrowed(document) => document,
            Self::Shared(document) => document,
            Self::ExternalBorrowed { document, .. } => document.as_deref().expect("live document guard"),
            Self::ExternalShared { document, .. } => document.as_deref().expect("live document guard"),
        }
    }
}

impl DerefMut for DocumentWrite<'_> {
    fn deref_mut(&mut self) -> &mut Document {
        match self {
            Self::Borrowed(document) => document,
            Self::Shared(document) => document,
            Self::ExternalBorrowed { document, changed, .. } => {
                *changed = true;
                document.as_deref_mut().expect("live document guard")
            }
            Self::ExternalShared { document, changed, .. } => {
                *changed = true;
                document.as_deref_mut().expect("live document guard")
            }
        }
    }
}

impl Drop for DocumentWrite<'_> {
    fn drop(&mut self) {
        if let Self::ExternalBorrowed { document, changed, pending, wake } = self {
            drop(document.take());
            if *changed && !**pending {
                **pending = true;
                if let Some(callback) = wake { callback(); }
            }
        }
        if let Self::ExternalShared { document, changed, pending, wake } = self {
            drop(document.take());
            if *changed && !pending.swap(true, Ordering::AcqRel) {
                let callback = wake.lock().expect("browser wake lock poisoned").clone();
                if let Some(callback) = callback { callback(); }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_progress_external_writes_publish_after_unlock_and_coalesce() {
        let document = BrowserDocument::new(crate::parse_html("<body><div id=status>Before</div></body>"));
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = wakes.clone();
        let dom = document.document.clone();
        let wake_slot = document.wake.clone();
        document.set_wake_callback(Some(Arc::new(move || {
            assert!(wake_slot.try_lock().is_ok());
            let doc = dom.try_lock().expect("wake runs after document unlock");
            let status = doc.get_element_by_id("status").unwrap();
            assert_eq!(doc.text_content(status), "After");
            observed.fetch_add(1, Ordering::SeqCst);
        })));
        let status = document.read().get_element_by_id("status").unwrap();
        {
            let mut doc = document.write();
            doc.set_text_content(status, "After");
            assert!(!document.external_writes_pending.load(Ordering::Acquire));
            assert_eq!(wakes.load(Ordering::SeqCst), 0);
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        for _ in 0..10 { document.write().set_text_content(status, "After"); }
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "unconsumed writes coalesce");
        {
            let _doc = document.read();
            assert!(document.take_external_writes());
            assert!(!document.take_external_writes());
        }
        for _ in 0..10 { document.write_trusted().set_text_content(status, "After"); }
        assert!(!document.external_writes_pending.load(Ordering::Acquire));
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "internal presentation does not wake");
        drop(document.write());
        assert!(!document.external_writes_pending.load(Ordering::Acquire), "read-only guard is not a mutation");
        document.write().set_text_content(status, "After");
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn external_task_notification_wakes_shared_browser_without_holding_the_lock() {
        let document = BrowserDocument::new(crate::parse_html("<body>Tasks</body>"));
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = wakes.clone();
        let wake_slot = document.wake.clone();
        document.set_wake_callback(Some(Arc::new(move || {
            assert!(wake_slot.try_lock().is_ok());
            observed.fetch_add(1, Ordering::SeqCst);
        })));
        document.clone().notify_pending_tasks();
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        document.set_wake_callback(None);
        document.notify_pending_tasks();
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn registration_preserves_shared_dom_and_does_not_lock_other_documents() {
        let handle = BrowserDocument::new(crate::parse_html(
            "<body><div id='shared'>Before</div></body>",
        ));
        let id = crate::dom::registry::register_document(handle.clone());
        assert_eq!(crate::dom::registry::register_document(handle.clone()), id);
        let other = crate::dom::registry::new_document("Other");
        crate::dom::registry::with_document(id, |doc| {
            let node = doc.get_element_by_id("shared").unwrap();
            doc.set_text_content(node, "After");
            assert_eq!(
                crate::dom::registry::with_document(other, |doc| doc.title()),
                Some("Other".into())
            );
        });
        let doc = handle.read();
        let node = doc.get_element_by_id("shared").unwrap();
        assert_eq!(doc.text_content(node), "After");
        drop(doc);
        crate::dom::registry::close_document(id);
        crate::dom::registry::close_document(other);
    }

    #[test]
    fn resource_changes_coalesce_between_browser_frames() {
        let document = BrowserDocument::new(crate::parse_html("<body></body>"));
        assert!(document.take_resource_changes());
        assert!(!document.take_resource_changes());
        document.resources_changed();
        document.resources_changed();
        assert!(document.take_resource_changes());
        assert!(!document.take_resource_changes());
    }
}
