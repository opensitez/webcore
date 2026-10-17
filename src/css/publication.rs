//! Parsed CSS is published per source; only visual commits are frame-batched.

use crate::types::{PendingStylesheetResult, StylesheetUpdateKind};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, mpsc};

#[derive(Hash, PartialEq, Eq)]
struct Source {
    slot: usize,
    url: String,
    media: String,
    inline: Option<(Arc<str>, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(slot: usize, css: &str, replace: bool) -> PendingStylesheetResult {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(css);
        if replace { PendingStylesheetResult::replace(slot, format!("about:sheet-{slot}"), sheet, String::new()) }
        else { PendingStylesheetResult::fragment(slot, format!("about:sheet-{slot}"), sheet, String::new()) }
    }

    #[test]
    fn ready_css_is_published_without_a_channel_send_or_fragment_backlog() {
        let (tx, rx) = mpsc::sync_channel(0);
        let publication = StylesheetPublication::new(tx);
        for index in 0..128 {
            publication.publish(update(0, &format!(".rule-{index} {{ color: red }}"), false));
        }
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(!publication.is_complete(0, "about:sheet-0"));
        let ready = publication.take_ready();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].sheet.rules.len(), 128);
        for (index, rule) in ready[0].sheet.rules.iter().enumerate() {
            assert_eq!(rule.original_selector, format!(".rule-{index}"));
        }
        assert_eq!(ready[0].prepared.as_ref().unwrap().0.rules.len(), 128);
        assert!(publication.take_ready().is_empty());
        publication.complete(0, "about:sheet-0");
        assert!(publication.is_complete(0, "about:sheet-0"));
    }

    #[test]
    fn published_replacements_remove_prefixes_and_retain_later_fragments() {
        let (tx, _rx) = mpsc::sync_channel(0);
        let publication = StylesheetPublication::new(tx);
        publication.publish(update(1, ".obsolete { color: red }", false));
        publication.publish(update(1, ".replacement { color: blue }", true));
        publication.publish(update(1, ".tail { color: green }", false));
        let ready = publication.take_ready();
        assert_eq!(ready.len(), 1);
        assert!(ready[0].kind == StylesheetUpdateKind::Replace);
        assert_eq!(ready[0].sheet.rules.iter().map(|rule| rule.original_selector.as_str())
            .collect::<Vec<_>>(), [".replacement", ".tail"]);
    }

    #[test]
    fn publication_preserves_separate_inline_source_identity_and_document_order() {
        let (tx, _rx) = mpsc::sync_channel(0);
        let publication = StylesheetPublication::new(tx);
        for (slot, source) in [(2, "new"), (1, "current"), (2, "obsolete")] {
            let mut update = update(slot, &format!(".{source} {{ color: red }}"), true);
            update.url.clear();
            update.inline_source = Some((Arc::from(source), "about:document".into(), Arc::new(update.sheet.clone())));
            publication.publish(update);
        }
        let ready = publication.take_ready();
        assert_eq!(ready.len(), 3, "obsolete sources must not overwrite a current source before validation");
        assert_eq!(ready.iter().map(|update| update.slot).collect::<Vec<_>>(), [1, 2, 2]);
        assert_eq!(ready[1].inline_source.as_ref().unwrap().0.as_ref(), "new");
    }

    #[test]
    fn document_installs_all_ready_publications_in_one_commit_despite_legacy_poll_limit() {
        let (tx, rx) = mpsc::sync_channel(0);
        let publication = StylesheetPublication::new(tx);
        let mut document = crate::parse_html("<!doctype html><body><p>Ready</p></body>");
        document.pending_stylesheets = Some(rx);
        document.stylesheet_publication = Some(Arc::downgrade(&publication));
        for slot in 0..24 { publication.publish(update(slot, &format!(".slot-{slot} {{ color: red }}"), false)); }
        assert!(document.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        assert_eq!(document.loaded_stylesheet_slots.len(), 24);
        assert!(!document.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
    }

    #[test]
    fn busy_publication_is_not_mistaken_for_a_drained_publisher() {
        let (tx, _rx) = mpsc::sync_channel(0);
        let publication = StylesheetPublication::new(tx);
        publication.publish(update(0, "p { color: red }", false));
        let held = publication.state.lock().unwrap();
        assert!(publication.take_ready().is_empty(), "UI polling must not block");
        assert!(publication.has_ready(), "a busy publisher cannot be retired");
        drop(held);
        assert_eq!(publication.take_ready().len(), 1);
        assert!(!publication.has_ready());
    }
}

#[derive(Default)]
struct Published {
    changes: HashMap<Source, (u64, PendingStylesheetResult)>,
    complete: HashSet<(usize, String)>,
    expected: HashSet<(usize, String)>,
    sequence: u64,
}

pub(crate) struct StylesheetPublication {
    state: Mutex<Published>,
    // Keep the existing receiver's lifetime contract, without sending payloads
    // or blocking a parser behind a full presentation queue.
    _lifetime: mpsc::SyncSender<PendingStylesheetResult>,
}

impl StylesheetPublication {
    pub(crate) fn new(lifetime: mpsc::SyncSender<PendingStylesheetResult>) -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(Published::default()), _lifetime: lifetime })
    }

    pub(crate) fn publish(&self, mut update: PendingStylesheetResult) {
        // Owned installation copies are prepared by the publishing worker,
        // outside the lock; the UI only moves the consolidated results.
        if update.inline_source.is_none() { update.prepare_owned_copies(); }
        let source = Source {
            slot: update.slot, url: update.url.clone(), media: update.media.clone(),
            inline: update.inline_source.as_ref().map(|(text, base, _)| (text.clone(), base.clone())),
        };
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.sequence = state.sequence.wrapping_add(1);
        let sequence = state.sequence;
        match state.changes.entry(source) {
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                if update.kind == StylesheetUpdateKind::Fragment {
                    let (last, current) = entry.get_mut();
                    *last = sequence;
                    if let (Some((author, slot)), Some((next_author, next_slot))) =
                        (current.prepared.as_mut(), update.prepared.take())
                    {
                        author.append_fragment(next_author);
                        slot.append_fragment(next_slot);
                    }
                    current.sheet.append_fragment(update.sheet);
                } else {
                    entry.insert((sequence, update));
                }
            }
            std::collections::hash_map::Entry::Vacant(entry) => { entry.insert((sequence, update)); }
        }
    }

    pub(crate) fn complete(&self, slot: usize, url: &str) {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
            .complete.insert((slot, url.to_owned()));
    }

    pub(crate) fn begin(&self, slot: usize, url: &str) {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
            .expected.insert((slot, url.to_owned()));
    }

    pub(crate) fn is_pending(&self, slot: usize, url: &str) -> bool {
        self.state.try_lock().map_or(true, |state| {
            let key = (slot, url.to_owned());
            state.expected.contains(&key) && (!state.complete.contains(&key)
                || state.changes.keys().any(|source| source.slot == slot && source.url == url))
        })
    }

    #[cfg(test)]
    pub(crate) fn is_complete(&self, slot: usize, url: &str) -> bool {
        self.state.try_lock().is_ok_and(|state| state.complete.contains(&(slot, url.to_owned())))
    }

    pub(crate) fn take_ready(&self) -> Vec<PendingStylesheetResult> {
        let Ok(mut state) = self.state.try_lock() else { return Vec::new(); };
        let mut ready: Vec<_> = std::mem::take(&mut state.changes).into_values().collect();
        drop(state);
        ready.sort_by_key(|(sequence, update)| (update.slot, *sequence));
        ready.into_iter().map(|(_, update)| update).collect()
    }

    pub(crate) fn has_ready(&self) -> bool {
        self.state.try_lock().map_or(true, |state| !state.changes.is_empty())
    }

}
