/// Browser version — bump periodically to stay current with real Chrome releases.
const CHROME_MAJOR: u32 = 131;

static CSS_RESOURCE_POOL: std::sync::LazyLock<rayon::ThreadPool> = std::sync::LazyLock::new(|| {
    rayon::ThreadPoolBuilder::new()
        .num_threads(resource_pool_threads(2, 4))
        .thread_name(|i| format!("webcore-css-{i}"))
        .build()
        .expect("webcore CSS resource pool")
});

static CSS_IMPORT_POOL: std::sync::LazyLock<rayon::ThreadPool> = std::sync::LazyLock::new(|| {
    rayon::ThreadPoolBuilder::new()
        .num_threads(resource_pool_threads(2, 4))
        .thread_name(|i| format!("webcore-css-import-{i}"))
        .build()
        .expect("webcore CSS import pool")
});

// `rayon::spawn` inherits an I/O caller's pool and can starve these drains.
static CSS_PARSE_POOL: std::sync::LazyLock<rayon::ThreadPool> = std::sync::LazyLock::new(|| {
    rayon::ThreadPoolBuilder::new()
        .num_threads(resource_pool_threads(2, 4))
        .thread_name(|i| format!("webcore-css-parse-{i}"))
        .build()
        .expect("webcore CSS parse pool")
});

static IMAGE_RESOURCE_POOL: std::sync::LazyLock<rayon::ThreadPool> =
    std::sync::LazyLock::new(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(resource_pool_threads(4, 8))
            .thread_name(|i| format!("webcore-image-{i}"))
            .build()
            .expect("webcore image resource pool")
    });

const MAX_CONCURRENT_ANIMATION_DECODES: usize = 2;

static ANIMATION_DECODE_POOL: std::sync::LazyLock<rayon::ThreadPool> =
    std::sync::LazyLock::new(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(resource_pool_threads(1, MAX_CONCURRENT_ANIMATION_DECODES))
            .thread_name(|i| format!("webcore-animation-decode-{i}"))
            .build()
            .expect("webcore animation decode pool")
    });

static FONT_RESOURCE_POOL: std::sync::LazyLock<rayon::ThreadPool> =
    std::sync::LazyLock::new(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(resource_pool_threads(2, 4))
            .thread_name(|i| format!("webcore-font-{i}"))
            .build()
            .expect("webcore font resource pool")
    });

const PARSED_CSS_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;

struct ParsedCssCache {
    entries: std::collections::HashMap<String, (std::sync::Arc<css::Stylesheet>, usize, u64)>,
    order: std::collections::VecDeque<(String, u64)>,
    bytes: usize,
    next_generation: u64,
}

impl ParsedCssCache {
    fn new() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
            order: std::collections::VecDeque::new(),
            bytes: 0,
            next_generation: 1,
        }
    }

    fn get(&mut self, key: &str) -> Option<std::sync::Arc<css::Stylesheet>> {
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let sheet = self
            .entries
            .get_mut(key)
            .map(|(sheet, _, entry_generation)| {
                *entry_generation = generation;
                sheet.clone()
            })?;
        self.order.push_back((key.to_string(), generation));
        self.compact_order_if_needed();
        Some(sheet)
    }

    fn insert(&mut self, key: String, sheet: std::sync::Arc<css::Stylesheet>, bytes: usize) {
        if bytes > PARSED_CSS_CACHE_MAX_BYTES {
            return;
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        if let Some((_, old_bytes, _)) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old_bytes);
        }
        while self.bytes.saturating_add(bytes) > PARSED_CSS_CACHE_MAX_BYTES {
            let Some((oldest, oldest_generation)) = self.order.pop_front() else {
                break;
            };
            let should_remove = self
                .entries
                .get(&oldest)
                .is_some_and(|(_, _, entry_generation)| *entry_generation == oldest_generation);
            if should_remove && let Some((_, old_bytes, _)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(old_bytes);
            }
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.order.push_back((key.clone(), generation));
        self.entries.insert(key, (sheet, bytes, generation));
        self.compact_order_if_needed();
    }

    fn compact_order_if_needed(&mut self) {
        let live = self.entries.len().max(1);
        if self.order.len() <= live.saturating_mul(4).saturating_add(32) {
            return;
        }
        self.order.retain(|(key, generation)| {
            self.entries
                .get(key)
                .is_some_and(|(_, _, entry_generation)| entry_generation == generation)
        });
    }
}

static PARSED_CSS_CACHE: std::sync::LazyLock<std::sync::Mutex<ParsedCssCache>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(ParsedCssCache::new()));

struct CssParseState {
    result: std::sync::Mutex<Option<std::sync::Arc<css::Stylesheet>>>,
    done: std::sync::Condvar,
    subscribers: std::sync::Mutex<CssParseSubscribers>,
    delivery: std::sync::Arc<std::sync::Mutex<CssDeliveryQueue>>,
}

#[derive(Default)]
struct CssDeliveryQueue {
    pending: std::collections::VecDeque<CssDelivery>,
    running: bool,
}

struct CssDelivery {
    sheet: std::sync::Arc<css::Stylesheet>,
    targets: Vec<(CssParseSubscriber, types::StylesheetUpdateKind)>,
}

impl CssDelivery {
    fn can_merge(&self, targets: &[(CssParseSubscriber, types::StylesheetUpdateKind)]) -> bool {
        self.targets.len() == targets.len() && self.targets.iter().zip(targets).all(|((old, old_kind), (new, new_kind))| {
            *old_kind == types::StylesheetUpdateKind::Fragment
                && *new_kind == types::StylesheetUpdateKind::Fragment
                && old.slot == new.slot && old.url == new.url && old.media == new.media
                && matches!((&old.sender, &new.sender), (StylesheetSender::Bounded(old), StylesheetSender::Bounded(new))
                    if std::sync::Arc::ptr_eq(old, new))
                && match (&old.wake, &new.wake) {
                    (None, None) => true,
                    (Some(old), Some(new)) => std::sync::Arc::ptr_eq(old, new),
                    _ => false,
                }
        })
    }

    fn send(self) {
        let mut targets = self.targets.into_iter();
        let mut sheet = Some(self.sheet);
        while let Some((target, kind)) = targets.next() {
            let owned = if targets.len() == 0 {
                std::sync::Arc::try_unwrap(sheet.take().unwrap())
                    .unwrap_or_else(|shared| (*shared).clone())
            } else {
                (**sheet.as_ref().unwrap()).clone()
            };
            let mut update = types::PendingStylesheetResult::fragment(
                target.slot, target.url, owned, target.media,
            );
            update.kind = kind;
            update.prepare_owned_copies();
            send_stylesheet_update(&target.sender, update, target.wake.as_ref());
        }
    }
}

const MAX_CSS_PARSE_SUBSCRIBERS: usize = 64;

#[derive(Default)]
struct CssParseSubscribers {
    entries: Vec<CssParseSubscriber>,
    emitted: bool,
}

#[derive(Clone)]
struct CssParseSubscriber {
    slot: usize,
    sender: StylesheetSender,
    url: String,
    media: String,
    late: bool,
    wake: Option<StylesheetWake>,
}

pub(crate) type StylesheetWake = std::sync::Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub(crate) enum StylesheetSender {
    Unbounded(std::sync::mpsc::Sender<types::PendingStylesheetResult>),
    Bounded(std::sync::Arc<std::sync::mpsc::SyncSender<types::PendingStylesheetResult>>),
    Published(std::sync::Arc<css::publication::StylesheetPublication>),
}

impl From<std::sync::Arc<css::publication::StylesheetPublication>> for StylesheetSender {
    fn from(publication: std::sync::Arc<css::publication::StylesheetPublication>) -> Self {
        Self::Published(publication)
    }
}

impl StylesheetSender {
    fn send(&self, update: types::PendingStylesheetResult) -> Result<(), std::sync::mpsc::SendError<types::PendingStylesheetResult>> {
        match self {
            Self::Unbounded(sender) => sender.send(update),
            Self::Bounded(sender) => sender.send(update),
            Self::Published(publication) => { publication.publish(update); Ok(()) }
        }
    }

    fn complete(&self, slot: usize, url: &str) {
        if let Self::Published(publication) = self { publication.complete(slot, url); }
    }
}

impl From<std::sync::mpsc::Sender<types::PendingStylesheetResult>> for StylesheetSender {
    fn from(sender: std::sync::mpsc::Sender<types::PendingStylesheetResult>) -> Self {
        Self::Unbounded(sender)
    }
}

impl From<std::sync::Arc<std::sync::mpsc::SyncSender<types::PendingStylesheetResult>>> for StylesheetSender {
    fn from(sender: std::sync::Arc<std::sync::mpsc::SyncSender<types::PendingStylesheetResult>>) -> Self {
        Self::Bounded(sender)
    }
}

fn send_stylesheet_update(
    sender: &StylesheetSender,
    update: types::PendingStylesheetResult,
    wake: Option<&StylesheetWake>,
) -> bool {
    let sent = sender.send(update);
    if sent.is_ok() {
        wake_stylesheet_subscriber(wake);
    }
    sent.is_ok()
}

fn wake_stylesheet_subscriber(wake: Option<&StylesheetWake>) {
    if let Some(wake) = wake {
        // Host notification must not unwind through owner cleanup or Rayon.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wake()));
    }
}

impl CssParseState {
    fn new() -> Self {
        Self {
            result: std::sync::Mutex::new(None),
            done: std::sync::Condvar::new(),
            subscribers: std::sync::Mutex::new(CssParseSubscribers::default()),
            delivery: std::sync::Arc::new(std::sync::Mutex::new(CssDeliveryQueue::default())),
        }
    }

    fn queue_delivery(
        &self,
        sheet: std::sync::Arc<css::Stylesheet>,
        mut targets: Vec<(CssParseSubscriber, types::StylesheetUpdateKind)>,
    ) {
        targets.retain(|(target, kind)| {
            if matches!(target.sender, StylesheetSender::Published(_)) {
                let mut update = types::PendingStylesheetResult::fragment(
                    target.slot, target.url.clone(), (*sheet).clone(), target.media.clone());
                update.kind = *kind;
                send_stylesheet_update(&target.sender, update, target.wake.as_ref());
                false
            } else { true }
        });
        if targets.is_empty() {
            return;
        }
        let mut queue = self.delivery.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(last) = queue.pending.back_mut().filter(|last| last.can_merge(&targets)) {
            // Merge only unpublished adjacent fragments with identical recipients.
            // A replacement or subscriber change remains an ordered boundary.
            std::sync::Arc::make_mut(&mut last.sheet).append_fragment(
                std::sync::Arc::try_unwrap(sheet).unwrap_or_else(|shared| (*shared).clone()));
        } else {
            queue.pending.push_back(CssDelivery { sheet, targets });
        }
        if queue.running {
            return;
        }
        queue.running = true;
        drop(queue);
        let delivery = self.delivery.clone();
        // One drain per parse owner keeps fragments and replacements ordered.
        CSS_PARSE_POOL.spawn(move || loop {
            let work = {
                let mut queue = delivery.lock().unwrap_or_else(|e| e.into_inner());
                match queue.pending.pop_front() {
                    Some(work) => work,
                    None => {
                        queue.running = false;
                        return;
                    }
                }
            };
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work.send()));
        });
    }

    fn emit_fragment(&self, sheet: &css::Stylesheet) {
        let targets = {
            let mut subscribers = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            subscribers.emitted = true;
            subscribers.entries.iter().filter(|entry| !entry.late)
                .map(|entry| (entry.clone(), types::StylesheetUpdateKind::Fragment))
                .collect::<Vec<_>>()
        };
        // No coordinator lock is held while cloning sheets or delivering updates.
        if !targets.is_empty() {
            self.queue_delivery(std::sync::Arc::new(sheet.clone()), targets);
        }
    }
}

struct CssParseOwner {
    key: String,
    state: std::sync::Arc<CssParseState>,
    completed: bool,
}

impl CssParseOwner {
    fn complete(&mut self, mut sheet: std::sync::Arc<css::Stylesheet>, replace: bool) {
        // Finished streamed sheets no longer need rule-assembly growth capacity.
        if sheet.rules.capacity() > sheet.rules.len()
            && let Some(sheet) = std::sync::Arc::get_mut(&mut sheet)
        {
            sheet.rules.shrink_to_fit();
        }
        let bytes = stylesheet_cache_bytes(&sheet).saturating_add(self.key.len());
        let mut in_flight = CSS_PARSE_IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        let owns_entry = in_flight.get(&self.key)
            .is_some_and(|owner| std::sync::Arc::ptr_eq(owner, &self.state));
        if owns_entry && stylesheet_has_content(&sheet) {
            if let Ok(mut cache) = PARSED_CSS_CACHE.lock() {
                cache.insert(self.key.clone(), sheet.clone(), bytes);
            }
        }
        *self.state.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(sheet.clone());
        let (subscribers, emitted) = {
            let mut guard = self.state.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            (std::mem::take(&mut guard.entries), guard.emitted)
        };
        if owns_entry {
            in_flight.remove(&self.key);
        }
        self.completed = true;
        drop(in_flight);
        self.state.done.notify_all();
        let mut targets = Vec::new();
        let mut publications = Vec::new();
        for subscriber in subscribers {
            if matches!(subscriber.sender, StylesheetSender::Published(_)) {
                publications.push((subscriber.sender.clone(), subscriber.slot, subscriber.url.clone(), subscriber.wake.clone()));
            }
            if subscriber.late || replace {
                targets.push((subscriber, types::StylesheetUpdateKind::Replace));
            } else if !emitted {
                targets.push((subscriber, types::StylesheetUpdateKind::Fragment));
            }
        }
        self.state.queue_delivery(sheet, targets);
        for (sender, slot, url, wake) in publications {
            sender.complete(slot, &url);
            wake_stylesheet_subscriber(wake.as_ref());
        }
    }
}

impl Drop for CssParseOwner {
    fn drop(&mut self) {
        if !self.completed {
            // Wake synchronous followers and replace any partial subscriber output.
            self.complete(std::sync::Arc::new(css::Stylesheet::default()), true);
        }
    }
}

static CSS_PARSE_IN_FLIGHT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<CssParseState>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn stylesheet_cache_bytes(sheet: &css::Stylesheet) -> usize {
    let string_bytes = |s: &String| std::mem::size_of::<String>().saturating_add(s.capacity());
    let mut bytes = css::grid_parse::prepared_grid_template_heap_bytes(sheet.rules.iter()
        .flat_map(|rule| rule.compiled_decls.iter().chain(rule.compiled_important.iter()))
        .map(|(_, value)| value))
        .saturating_add(std::mem::size_of::<css::Stylesheet>())
        .saturating_add(
            sheet
                .rules
                .capacity()
                .saturating_mul(std::mem::size_of::<css::CssRule>()),
        )
        .saturating_add(
            sheet
                .font_faces
                .capacity()
                .saturating_mul(std::mem::size_of::<css::FontFaceDecl>()),
        )
        .saturating_add(
            sheet
                .page_rules
                .capacity()
                .saturating_mul(std::mem::size_of::<css::PageRule>()),
        )
        .saturating_add(
            sheet
                .counter_styles
                .capacity()
                .saturating_mul(std::mem::size_of::<css::CounterStyleRule>()),
        );
    for (name, value) in &sheet.variables {
        bytes = bytes
            .saturating_add(string_bytes(name))
            .saturating_add(string_bytes(value));
    }
    bytes = bytes.saturating_add(sheet.keyframes_heap_bytes());
    for layer in &sheet.layer_order {
        bytes = bytes.saturating_add(string_bytes(layer));
    }
    for (layer, condition) in &sheet.layer_declarations {
        bytes = bytes
            .saturating_add(string_bytes(layer))
            .saturating_add(condition.heap_bytes());
    }
    for rule in &sheet.rules {
        bytes =
            bytes
                .saturating_add(string_bytes(&rule.layer))
                .saturating_add(rule.media_condition.heap_bytes())
                .saturating_add(string_bytes(&rule.container_condition))
                .saturating_add(string_bytes(&rule.container_name))
                .saturating_add(string_bytes(&rule.original_selector))
                .saturating_add(
                    rule.selectors
                        .capacity()
                        .saturating_mul(std::mem::size_of::<css::CssSelector>()),
                )
                .saturating_add(rule.compiled_decls.capacity().saturating_mul(
                    std::mem::size_of::<(css::properties::PropertyId, types::CssValue)>(),
                ))
                .saturating_add(rule.compiled_important.capacity().saturating_mul(
                    std::mem::size_of::<(css::properties::PropertyId, types::CssValue)>(),
                ))
                .saturating_add(
                    rule.scopes
                        .capacity()
                        .saturating_mul(std::mem::size_of::<css::ScopeFrame>()),
                );
        for (name, value) in rule
            .declarations
            .iter()
            .chain(rule.important_declarations.iter())
        {
            bytes = bytes
                .saturating_add(string_bytes(name))
                .saturating_add(string_bytes(value));
        }
    }
    bytes
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CacheMemoryStats {
    pub entries: usize,
    pub bytes: usize,
}

fn resource_pool_threads(min: usize, max: usize) -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(min)
        .clamp(min, max)
}

#[cfg(test)]
thread_local! {
    static CSS_RESOURCE_TASKS_ENQUEUED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn spawn_css_resource_task(task: impl FnOnce() + Send + 'static) {
    #[cfg(test)]
    CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.set(count.get() + 1));
    CSS_RESOURCE_POOL.spawn(task);
}

pub(crate) fn spawn_image_resource_task(task: impl FnOnce() + Send + 'static) {
    spawn_image_resource_task_with_priority(ResourceTaskPriority::Visible, task);
}

pub(crate) fn spawn_image_resource_task_with_priority(
    priority: ResourceTaskPriority,
    task: impl FnOnce() + Send + 'static,
) -> ResourceTaskHandle {
    IMAGE_RESOURCE_SCHEDULER.enqueue(priority, task)
}

pub(crate) fn spawn_animation_decode_task(task: impl FnOnce() + Send + 'static) {
    ANIMATION_DECODE_POOL.spawn(task);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResourceTaskPriority {
    Background,
    Visible,
}

pub(crate) type FontResourcePriority = ResourceTaskPriority;

struct QueuedResourceTask {
    id: u64,
    priority: ResourceTaskPriority,
    run: Box<dyn FnOnce() + Send>,
}

#[derive(Default)]
struct ResourceTaskQueue {
    pending: std::collections::VecDeque<QueuedResourceTask>,
    next_id: u64,
    active: usize,
    background_active: usize,
    visible_streak: usize,
}

impl ResourceTaskQueue {
    fn reprioritize(&mut self, updates: &std::collections::HashMap<u64, ResourceTaskPriority>) {
        for task in &mut self.pending {
            if let Some(priority) = updates.get(&task.id) {
                task.priority = *priority;
            }
        }
    }

    fn take_next(&mut self, capacity: usize) -> Option<QueuedResourceTask> {
        if self.active >= capacity { return None; }
        let visible = self.pending.iter()
            .position(|task| task.priority == ResourceTaskPriority::Visible);
        let background = self.pending.iter()
            .position(|task| task.priority == ResourceTaskPriority::Background);
        // Keep one worker free so slow background fetch/decode cannot occupy
        // every slot before an on-screen resource arrives.
        // At most `capacity` visible admissions between background opportunities.
        let index = match visible {
            Some(_) if self.visible_streak >= capacity
                && self.background_active < capacity.saturating_sub(1)
                && background.is_some() => background.unwrap(),
            Some(index) => index,
            None if self.background_active < capacity.saturating_sub(1) => 0,
            None => return None,
        };
        let task = self.pending.remove(index)?;
        self.active += 1;
        self.background_active += usize::from(task.priority == ResourceTaskPriority::Background);
        self.visible_streak = if task.priority == ResourceTaskPriority::Visible {
            self.visible_streak.saturating_add(1).min(capacity)
        } else { 0 };
        Some(task)
    }
}

struct ResourceTaskScheduler {
    queue: std::sync::Mutex<ResourceTaskQueue>,
    capacity: usize,
    pool: &'static rayon::ThreadPool,
    panic_reported: std::sync::atomic::AtomicBool,
}

/// Balance an already-incremented document counter on completion or unwind.
pub(crate) struct ResourceInFlightGuard(pub(crate) std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Drop for ResourceInFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

static FONT_RESOURCE_SCHEDULER: std::sync::LazyLock<std::sync::Arc<ResourceTaskScheduler>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(ResourceTaskScheduler {
        queue: std::sync::Mutex::new(ResourceTaskQueue::default()),
        capacity: resource_pool_threads(2, 4),
        pool: &FONT_RESOURCE_POOL,
        panic_reported: std::sync::atomic::AtomicBool::new(false),
    }));

static IMAGE_RESOURCE_SCHEDULER: std::sync::LazyLock<std::sync::Arc<ResourceTaskScheduler>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(ResourceTaskScheduler {
        queue: std::sync::Mutex::new(ResourceTaskQueue::default()),
        capacity: resource_pool_threads(4, 8),
        pool: &IMAGE_RESOURCE_POOL,
        panic_reported: std::sync::atomic::AtomicBool::new(false),
    }));

#[derive(Clone)]
pub(crate) struct ResourceTaskHandle {
    scheduler: std::sync::Weak<ResourceTaskScheduler>,
    id: u64,
}

pub(crate) type FontResourceTaskHandle = ResourceTaskHandle;

impl ResourceTaskHandle {
    #[cfg(test)]
    pub(crate) fn queued_priority_for_test(&self) -> Option<ResourceTaskPriority> {
        let scheduler = self.scheduler.upgrade()?;
        let queue = scheduler.queue.lock().ok()?;
        queue.pending.iter().find(|task| task.id == self.id).map(|task| task.priority)
    }

    #[cfg(test)]
    pub(crate) fn remove_queued_for_test(&self) {
        if let Some(scheduler) = self.scheduler.upgrade() {
            scheduler.queue.lock().unwrap().pending.retain(|task| task.id != self.id);
        }
    }

    pub(crate) fn promote(&self) {
        let Some(scheduler) = self.scheduler.upgrade() else { return; };
        if let Ok(mut queue) = scheduler.queue.lock() {
            if let Some(task) = queue.pending.iter_mut().find(|task| task.id == self.id) {
                task.priority = ResourceTaskPriority::Visible;
            }
        }
        scheduler.dispatch();
    }
}

impl ResourceTaskScheduler {
    fn enqueue(
        self: &std::sync::Arc<Self>,
        priority: ResourceTaskPriority,
        task: impl FnOnce() + Send + 'static,
    ) -> ResourceTaskHandle {
        let id = {
            let mut queue = self.queue.lock().unwrap_or_else(|error| error.into_inner());
            let id = queue.next_id;
            queue.next_id = queue.next_id.wrapping_add(1);
            queue.pending.push_back(QueuedResourceTask { id, priority, run: Box::new(task) });
            id
        };
        self.dispatch();
        ResourceTaskHandle { scheduler: std::sync::Arc::downgrade(self), id }
    }

    fn dispatch(self: &std::sync::Arc<Self>) {
        loop {
            let task = self.queue.lock().ok()
                .and_then(|mut queue| queue.take_next(self.capacity));
            let Some(task) = task else { break; };
            let scheduler = self.clone();
            self.pool.spawn(move || {
                struct Completion {
                    scheduler: std::sync::Arc<ResourceTaskScheduler>,
                    background: bool,
                }
                impl Drop for Completion {
                    fn drop(&mut self) {
                        if let Ok(mut queue) = self.scheduler.queue.lock() {
                            queue.active -= 1;
                            queue.background_active -= usize::from(self.background);
                        }
                        self.scheduler.dispatch();
                    }
                }
                let _completion = Completion {
                    scheduler, background: task.priority == ResourceTaskPriority::Background,
                };
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(task.run)).is_err()
                    && !_completion.scheduler.panic_reported.swap(true, std::sync::atomic::Ordering::Relaxed)
                {
                    use std::io::Write;
                    let _ = writeln!(std::io::stderr().lock(), "webcore: resource worker panic contained");
                }
            });
        }
    }
}

pub(crate) fn reprioritize_font_resource_tasks(
    updates: &[(&FontResourceTaskHandle, FontResourcePriority)],
) {
    reprioritize_resource_tasks(updates);
}

pub(crate) fn queued_resource_tasks(handles: &[&ResourceTaskHandle]) -> Vec<bool> {
    let Some(scheduler) = handles.first().and_then(|handle| handle.scheduler.upgrade()) else {
        return vec![false; handles.len()];
    };
    let weak = std::sync::Arc::downgrade(&scheduler);
    let Ok(queue) = scheduler.queue.lock() else { return vec![false; handles.len()]; };
    let pending: std::collections::HashSet<_> = queue.pending.iter().map(|task| task.id).collect();
    handles.iter().map(|handle| std::sync::Weak::ptr_eq(&handle.scheduler, &weak)
        && pending.contains(&handle.id)).collect()
}

pub(crate) fn reprioritize_resource_tasks(
    updates: &[(&ResourceTaskHandle, ResourceTaskPriority)],
) {
    let Some(scheduler) = updates.first().and_then(|(handle, _)| handle.scheduler.upgrade()) else {
        return;
    };
    let scheduler_weak = std::sync::Arc::downgrade(&scheduler);
    let priorities = updates.iter().filter(|(handle, _)| {
        std::sync::Weak::ptr_eq(&handle.scheduler, &scheduler_weak)
    }).map(|(handle, priority)| (handle.id, *priority)).collect();
    if let Ok(mut queue) = scheduler.queue.lock() {
        queue.reprioritize(&priorities);
    }
    scheduler.dispatch();
}

pub(crate) fn spawn_font_resource_task(
    priority: FontResourcePriority,
    task: impl FnOnce() + Send + 'static,
) -> FontResourceTaskHandle {
    FONT_RESOURCE_SCHEDULER.enqueue(priority, task)
}

#[cfg(test)]
pub(crate) fn with_queued_resource_tasks_for_test(
    priorities: &[ResourceTaskPriority],
    run: impl FnOnce(Vec<ResourceTaskHandle>),
) {
    let scheduler = std::sync::Arc::new(ResourceTaskScheduler {
        queue: std::sync::Mutex::new(ResourceTaskQueue::default()),
        capacity: 0, pool: &IMAGE_RESOURCE_POOL,
        panic_reported: std::sync::atomic::AtomicBool::new(false),
    });
    run(priorities.iter().map(|priority| scheduler.enqueue(*priority, || {})).collect());
}

#[cfg(test)]
mod font_priority_tests {
    use super::*;

    #[test]
    fn resource_queue_background_progress_is_bounded_and_reserves_visible_capacity() {
        for capacity in [2, 4, 8] {
            let mut queue = ResourceTaskQueue::default();
            for id in 0..3 {
                queue.pending.push_back(QueuedResourceTask {
                    id, priority: ResourceTaskPriority::Background, run: Box::new(|| {}),
                });
            }
            let mut next_visible = 10;
            let mut visible_since_background = 0;
            let mut backgrounds = Vec::new();
            while backgrounds.len() < 3 {
                queue.pending.push_back(QueuedResourceTask {
                    id: next_visible, priority: ResourceTaskPriority::Visible, run: Box::new(|| {}),
                });
                next_visible += 1;
                let task = queue.take_next(capacity).unwrap();
                assert!(queue.active <= capacity);
                assert!(queue.background_active < capacity);
                if task.priority == ResourceTaskPriority::Background {
                    assert!(visible_since_background <= capacity);
                    backgrounds.push(task.id);
                    visible_since_background = 0;
                    // Even after a fairness admission, the last slot is visible-only.
                    queue.background_active = capacity - 1;
                    queue.active = capacity - 1;
                    assert_eq!(queue.take_next(capacity).unwrap().priority, ResourceTaskPriority::Visible);
                    queue.active = 0;
                    queue.background_active = 0;
                } else {
                    visible_since_background += 1;
                    queue.active -= 1;
                }
            }
            assert_eq!(backgrounds, vec![0, 1, 2]);
        }
    }

    #[test]
    fn resource_queue_batch_reprioritization_ignores_started_tasks_and_keeps_fifo() {
        let mut queue = ResourceTaskQueue::default();
        for id in 0..5 {
            queue.pending.push_back(QueuedResourceTask {
                id, priority: ResourceTaskPriority::Visible, run: Box::new(|| {}),
            });
        }
        assert_eq!(queue.take_next(2).unwrap().id, 0);
        let updates = (0..5).map(|id| (id, if id == 4 {
            ResourceTaskPriority::Visible
        } else { ResourceTaskPriority::Background })).collect();
        queue.reprioritize(&updates);
        assert_eq!(queue.active, 1);
        assert_eq!(queue.background_active, 0, "started visible work is not demoted");
        assert_eq!(queue.take_next(2).unwrap().id, 4);
        queue.active = 0;
        assert_eq!(queue.take_next(2).unwrap().id, 1);
        queue.active -= 1;
        queue.background_active -= 1;
        assert_eq!(queue.take_next(2).unwrap().id, 2);
    }

    #[test]
    fn viewport_priority_batch_demotes_old_visible_jobs_before_dispatch() {
        let mut queue = ResourceTaskQueue::default();
        for id in 0..11 {
            queue.pending.push_back(QueuedResourceTask {
                id,
                priority: if id < 10 { FontResourcePriority::Visible } else { FontResourcePriority::Background },
                run: Box::new(|| {}),
            });
        }
        let updates = (0..11).map(|id| (id,
            if id == 10 { FontResourcePriority::Visible } else { FontResourcePriority::Background },
        )).collect();
        queue.reprioritize(&updates);
        assert_eq!(queue.take_next(2).unwrap().id, 10, "new visible font must not wait behind old viewport jobs");
        assert_eq!(queue.take_next(2).unwrap().id, 0, "offscreen requests remain available in FIFO order");
        assert!(queue.take_next(2).is_none());
    }

    #[test]
    fn font_queue_is_visible_first_fifo_and_bounded() {
        let mut queue = ResourceTaskQueue::default();
        for (id, priority) in [
            (0, FontResourcePriority::Background),
            (1, FontResourcePriority::Background),
            (2, FontResourcePriority::Visible),
            (3, FontResourcePriority::Visible),
        ] {
            queue.pending.push_back(QueuedResourceTask { id, priority, run: Box::new(|| {}) });
        }
        assert_eq!(queue.take_next(2).unwrap().id, 2);
        assert_eq!(queue.take_next(2).unwrap().id, 3);
        assert!(queue.take_next(2).is_none());
        queue.active = 0;
        assert_eq!(queue.take_next(2).unwrap().id, 0);
        assert!(queue.take_next(2).is_none(), "reserve one visible slot");
        queue.active -= 1;
        queue.background_active -= 1;
        assert_eq!(queue.take_next(2).unwrap().id, 1);
    }

    #[test]
    fn visible_font_task_bypasses_ten_background_jobs_and_promotes_queued_work() {
        visible_task_bypasses_background_jobs(&FONT_RESOURCE_POOL);
    }

    #[test]
    fn visible_image_task_bypasses_ten_background_jobs_and_preserves_fifo() {
        visible_task_bypasses_background_jobs(&IMAGE_RESOURCE_POOL);
    }

    fn visible_task_bypasses_background_jobs(pool: &'static rayon::ThreadPool) {
        let scheduler = std::sync::Arc::new(ResourceTaskScheduler {
            queue: std::sync::Mutex::new(ResourceTaskQueue::default()), capacity: 2,
            pool,
            panic_reported: std::sync::atomic::AtomicBool::new(false),
        });
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let first_tx = started_tx.clone();
        scheduler.enqueue(FontResourcePriority::Background, move || {
            first_tx.send(0).unwrap();
            release_rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        });
        assert_eq!(started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), 0);
        let mut handles = Vec::new();
        for id in 1..=10 {
            let tx = started_tx.clone();
            handles.push(scheduler.enqueue(FontResourcePriority::Background, move || {
                tx.send(id).unwrap();
            }));
        }
        let tx = started_tx.clone();
        scheduler.enqueue(FontResourcePriority::Visible, move || { tx.send(11).unwrap(); });
        assert_eq!(started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), 11);
        handles[5].promote();
        assert_eq!(started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), 6);
        release_tx.send(()).unwrap();
        for expected in [1, 2, 3, 4, 5, 7, 8, 9, 10] {
            assert_eq!(started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), expected);
        }
    }

    #[test]
    fn resource_queue_reserves_one_worker_and_never_exceeds_capacity() {
        for capacity in [0usize, 2, 4, 8] {
            let mut queue = ResourceTaskQueue::default();
            for id in 0..20 {
                queue.pending.push_back(QueuedResourceTask {
                    id, priority: ResourceTaskPriority::Background, run: Box::new(|| {}),
                });
            }
            for id in 0..capacity.saturating_sub(1) {
                assert_eq!(queue.take_next(capacity).unwrap().id, id as u64);
            }
            assert!(queue.take_next(capacity).is_none());
            queue.pending.push_back(QueuedResourceTask {
                id: 99, priority: ResourceTaskPriority::Visible, run: Box::new(|| {}),
            });
            if capacity > 0 {
                assert_eq!(queue.take_next(capacity).unwrap().id, 99);
            }
            assert!(queue.take_next(capacity).is_none());
            assert_eq!(queue.active, capacity);
        }
    }

    #[test]
    fn resource_scheduler_panic_releases_capacity_and_dispatches_next_task() {
        static POOL: std::sync::LazyLock<rayon::ThreadPool> = std::sync::LazyLock::new(|| {
            rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap()
        });
        let scheduler = std::sync::Arc::new(ResourceTaskScheduler {
            queue: std::sync::Mutex::new(ResourceTaskQueue::default()), capacity: 2, pool: &POOL,
            panic_reported: std::sync::atomic::AtomicBool::new(false),
        });
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let in_flight = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let counter = in_flight.clone();
        scheduler.enqueue(ResourceTaskPriority::Background, move || {
            let _in_flight = ResourceInFlightGuard(counter);
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            panic!("test worker panic");
        });
        started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        scheduler.enqueue(ResourceTaskPriority::Background, move || { done_tx.send(()).unwrap(); });
        release_tx.send(()).unwrap();
        done_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(scheduler.panic_reported.load(std::sync::atomic::Ordering::Relaxed));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let queue = scheduler.queue.lock().unwrap();
            if queue.active == 0 {
                assert_eq!(queue.background_active, 0);
                assert!(queue.pending.is_empty());
                break;
            }
            drop(queue);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
}

pub(crate) fn cached_parsed_stylesheet(cache_key: &str) -> Option<css::Stylesheet> {
    cached_parsed_stylesheet_shared(cache_key).map(|sheet| (*sheet).clone())
}

/// A contended cache is a miss on the document/UI path; workers will deliver it.
pub(crate) fn cached_parsed_stylesheet_shared(
    cache_key: &str,
) -> Option<std::sync::Arc<css::Stylesheet>> {
    PARSED_CSS_CACHE
        .try_lock()
        .ok()
        .and_then(|mut cache| cache.get(cache_key))
}

/// Resource freshness owners must invalidate every affected URL/media key
/// (including sheets importing a changed resource) before scheduling a reload.
#[allow(dead_code)] // Integration boundary for the resource freshness owner.
pub(crate) fn invalidate_parsed_stylesheet(cache_key: &str) {
    // Match worker registration/publication lock order. Detached workers may
    // finish their current request, but cannot republish an obsolete result.
    let mut in_flight = CSS_PARSE_IN_FLIGHT
        .lock()
        .expect("CSS parse in-flight cache poisoned");
    in_flight.remove(cache_key);
    if let Ok(mut cache) = PARSED_CSS_CACHE.lock() {
        if let Some((_, bytes, _)) = cache.entries.remove(cache_key) {
            cache.bytes = cache.bytes.saturating_sub(bytes);
        }
        cache.compact_order_if_needed();
    }
}

pub(crate) fn schedule_inline_stylesheet(
    slot: usize,
    source: std::sync::Arc<str>,
    base_url: String,
    media: String,
    sender: impl Into<StylesheetSender>,
    wake: Option<StylesheetWake>,
    cache_dir: Option<String>,
) {
    let sender = sender.into();
    CSS_PARSE_POOL.spawn(move || {
        let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            parsed_inline_stylesheet(&source, &base_url)
        })).unwrap_or_else(|_| std::sync::Arc::new(css::Stylesheet::default()));
        let mut update = {
            let _prepare = profile::span(profile::Phase::CssHandoffPrepare);
            types::PendingStylesheetResult::replace(slot, String::new(), (*parsed).clone(), media.clone())
        };
        update.inline_source = Some((source.clone(), base_url.clone(), parsed.clone()));
        if sender.send(update).is_err() { return; }
        if let Some(wake) = &wake { wake(); }
        let cleaned = css::parser::strip_css_comments(&source);
        if !complete_css_units(&cleaned).into_iter().any(|unit| css_import_target(unit.trim()).is_some()) {
            return;
        }
        // Downloads must not occupy parsing workers. Imported prefixes are
        // published ahead of the already available local rules in this slot.
        spawn_css_resource_task(move || {
            let loader: StylesheetLoader = std::sync::Arc::new({
                let cache_dir = cache_dir.clone();
                move |url| fetch_text_resource(url, cache_dir.as_deref())
            });
            let stream: StreamingStylesheetLoader = std::sync::Arc::new(move |url, emit| {
                fetch_text_resource_streaming(url, cache_dir.as_deref(), emit)
            });
            publish_inline_imports(slot, source, base_url, media, parsed,
                loader, stream, sender, wake);
        });
    });
}

fn publish_inline_imports(
    slot: usize, source: std::sync::Arc<str>, base_url: String, media: String,
    local: std::sync::Arc<css::Stylesheet>, loader: StylesheetLoader,
    stream: StreamingStylesheetLoader,
    sender: impl Into<StylesheetSender>,
    wake: Option<StylesheetWake>,
) {
    let sender = sender.into();
    let mut imported = css::Stylesheet::default();
    let mut worker = ImportWorker::spawn(base_url.clone(),
        css::MediaConditions::default().with_query(&media), loader.clone(), stream,
        std::collections::HashSet::from([base_url.clone()]));
    let cleaned = css::parser::strip_css_comments(&source);
    for unit in complete_css_units(&cleaned) {
        if unit.to_ascii_lowercase().starts_with("@charset") { continue; }
        if css_import_target(unit).is_none() { break; }
        worker.send(unit.to_string()).expect("inline import prefix remains open");
    }
    let failed = worker.finish(&mut |fragment| {
        let update = {
            let _prepare = profile::span(profile::Phase::CssHandoffPrepare);
            imported.append_fragment(fragment);
            let mut combined = imported.clone();
            combined.append_fragment((*local).clone());
            let parsed = std::sync::Arc::new(combined);
            let mut update = types::PendingStylesheetResult::replace(
                slot, String::new(), (*parsed).clone(), media.clone());
            update.inline_source = Some((source.clone(), base_url.clone(), parsed));
            update
        };
        if sender.send(update).is_ok() && let Some(wake) = &wake { wake(); }
    });
    if failed {
        // A failed partial stream must not become the permanent imported sheet.
        let parsed = std::sync::Arc::new(parse_complete_stylesheet(
            &source, &base_url, &css::MediaConditions::default().with_query(&media), &loader));
        let mut update = types::PendingStylesheetResult::replace(
            slot, String::new(), (*parsed).clone(), media);
        update.inline_source = Some((source, base_url, parsed));
        if sender.send(update).is_ok() && let Some(wake) = &wake { wake(); }
    }
}

pub(crate) fn parsed_inline_stylesheet(
    css_text: &str,
    base_url: &str,
) -> std::sync::Arc<css::Stylesheet> {
    let key = format!("\0inline\0{base_url}\0{css_text}");
    if key.len() <= PARSED_CSS_CACHE_MAX_BYTES / 2 {
        if let Ok(mut cache) = PARSED_CSS_CACHE.try_lock() {
            if let Some(sheet) = cache.get(&key) {
                return sheet;
            }
        }
    }
    let mut sheet = css::Stylesheet::default();
    sheet.parse_and_add_with_base(css_text, base_url);
    let sheet = std::sync::Arc::new(sheet);
    if key.len() <= PARSED_CSS_CACHE_MAX_BYTES / 2 {
        let bytes = stylesheet_cache_bytes(&sheet).saturating_add(key.len());
        if let Ok(mut cache) = PARSED_CSS_CACHE.try_lock() {
            cache.insert(key, sheet.clone(), bytes);
        }
    }
    sheet
}

pub(crate) fn parsed_css_cache_stats() -> CacheMemoryStats {
    PARSED_CSS_CACHE
        .lock()
        .map(|cache| CacheMemoryStats {
            entries: cache.entries.len(),
            bytes: cache.bytes,
        })
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) use images::cache::cached_decoded_image;
pub(crate) use images::cache::{
    cached_decoded_image_ready, cached_decoded_image_result,
    cached_decoded_image_result_from_option_loader, decoded_image_cache_stats,
};

fn stream_stylesheet_fragments(
    css_text: &str,
    css_url: &str,
    media: &css::MediaConditions,
    mut emit: impl FnMut(css::Stylesheet),
) -> usize {
    let mut emitted = 0;
    let mut batch = String::new();
    let mut batch_units = 0usize;
    const MAX_BATCH_BYTES: usize = 64 * 1024;
    const MAX_BATCH_UNITS: usize = 96;
    let mut flush = |batch: &mut String, batch_units: &mut usize, emitted: &mut usize| {
        if batch.trim().is_empty() {
            batch.clear();
            *batch_units = 0;
            return;
        }
        let mut sheet = css::Stylesheet::default();
        sheet.parse_and_add_with_base_media_conditions(batch, css_url, media);
        if stylesheet_has_content(&sheet) {
            *emitted += 1;
            emit(sheet);
        }
        batch.clear();
        *batch_units = 0;
    };
    for chunk in complete_css_units(css_text) {
        if !batch.is_empty() {
            batch.push('\n');
        }
        batch.push_str(chunk);
        batch_units += 1;
        if batch.len() >= MAX_BATCH_BYTES || batch_units >= MAX_BATCH_UNITS {
            flush(&mut batch, &mut batch_units, &mut emitted);
        }
    }
    flush(&mut batch, &mut batch_units, &mut emitted);
    emitted
}

fn stylesheet_has_content(sheet: &css::Stylesheet) -> bool {
    !sheet.rules.is_empty()
        || !sheet.variables.is_empty()
        || !sheet.font_faces.is_empty()
        || !sheet.font_feature_values.is_empty()
        || !sheet.font_palette_values.is_empty()
        || !sheet.position_try.is_empty()
        || !sheet.view_transition_rules.is_empty()
        || !sheet.keyframes.is_empty()
        || !sheet.keyframe_rules.is_empty()
        || !sheet.page_rules.is_empty()
        || !sheet.counter_styles.is_empty()
        || !sheet.layer_order.is_empty()
        || !sheet.property_registrations.is_empty()
}

fn record_stylesheet_fragment(
    combined: &mut css::Stylesheet,
    emitted: &mut usize,
    emit: &mut impl FnMut(css::Stylesheet),
    fragment: css::Stylesheet,
) {
    *emitted += 1;
    combined.append_fragment(fragment.clone());
    emit(fragment);
}

#[derive(Debug, PartialEq, Eq)]
struct CssImportTarget<'a> {
    url: String,
    media: &'a str,
    layer: Option<Option<&'a str>>,
    supports: Option<&'a str>,
}

fn css_import_function<'a>(input: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let prefix = input.get(..name.len())?;
    if !prefix.eq_ignore_ascii_case(name) || input.as_bytes().get(name.len()) != Some(&b'(') {
        return None;
    }
    let body = input.get(name.len() + 1..)?;
    let mut depth = 1usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in body.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&body[..index], body[index + 1..].trim_start()));
                }
            }
            _ => {}
        }
    }
    None
}

fn css_import_target(rule: &str) -> Option<CssImportTarget<'_>> {
    let rule = rule.trim();
    let rest = rule.get(7..)?;
    if !rule.get(..7)?.eq_ignore_ascii_case("@import") {
        return None;
    }
    if !rest
        .chars()
        .next()
        .is_some_and(|ch| ch.is_whitespace() || ch == '\'' || ch == '"')
    {
        return None;
    }
    let rest = rest.trim_start();
    let (url, rest) = if rest
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("url("))
    {
        let (url, consumed) = css::apply::parse_url_function(rest)?;
        (url, rest.get(consumed..)?.trim_start())
    } else {
        let (url, tail) = css::apply::consume_css_string(rest)?;
        (url, tail.trim_start())
    };
    let mut rest = rest.strip_suffix(';')?.trim();
    let mut layer = None;
    let mut supports = None;
    for _ in 0..2 {
        if layer.is_none() {
            if let Some((name, tail)) = css_import_function(rest, "layer") {
                let name = name.trim();
                if name.is_empty() {
                    return None;
                }
                layer = Some(Some(name));
                rest = tail;
                continue;
            }
            if rest
                .get(..5)
                .is_some_and(|head| head.eq_ignore_ascii_case("layer"))
                && rest
                    .get(5..)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
            {
                layer = Some(None);
                rest = rest.get(5..)?.trim_start();
                continue;
            }
        }
        if supports.is_none() {
            if let Some((condition, tail)) = css_import_function(rest, "supports") {
                supports = Some(condition.trim());
                rest = tail;
                continue;
            }
        }
        break;
    }
    Some(CssImportTarget {
        url,
        media: rest.trim(),
        layer,
        supports,
    })
}

fn imported_layer_name(parent: Option<&str>, layer: Option<Option<&str>>) -> Option<String> {
    let local = match layer {
        None => return parent.map(str::to_string),
        Some(Some(name)) => name.to_string(),
        Some(None) => {
            static NEXT_LAYER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            format!(
                "\0import-{}",
                NEXT_LAYER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            )
        }
    };
    Some(match parent {
        Some(parent) => format!("{parent}.{local}"),
        None => local,
    })
}

fn scope_imported_layer(sheet: &mut css::Stylesheet, layer: &str) {
    for name in &mut sheet.layer_order {
        *name = format!("{layer}.{name}");
    }
    for (name, _) in &mut sheet.layer_declarations {
        *name = format!("{layer}.{name}");
    }
    for rule in &mut sheet.rules {
        rule.layer = if rule.layer.is_empty() {
            layer.to_string()
        } else {
            format!("{layer}.{}", rule.layer)
        };
    }
    for rule in &mut sheet.counter_styles {
        rule.layer = if rule.layer.is_empty() {
            layer.to_string()
        } else {
            format!("{layer}.{}", rule.layer)
        };
    }
    for rule in &mut sheet.view_transition_rules {
        rule.layer = if rule.layer.is_empty() {
            layer.to_string()
        } else {
            format!("{layer}.{}", rule.layer)
        };
    }
}

fn emit_css_imports(
    css_text: &str,
    css_url: &str,
    media: &css::MediaConditions,
    loader: &StylesheetLoader,
    streaming_loader: Option<&StreamingStylesheetLoader>,
    stack: &mut std::collections::HashSet<String>,
    parent_layer: Option<&str>,
    stream_failed: &mut bool,
    emit: &mut impl FnMut(css::Stylesheet),
) -> usize {
    if stack.len() >= 32 {
        return 0;
    }
    let cleaned = css::parser::strip_css_comments(css_text);
    let mut count = 0;
    let mut conditions = css::parser::NamespaceBindings::default();
    for unit in complete_css_units(&cleaned) {
        let unit = unit.trim();
        if unit.to_ascii_lowercase().starts_with("@charset") {
            continue;
        }
        if let Some((name, supported)) = css::parser::supports_condition_unit(unit, &conditions) {
            conditions.define_supports_condition(name, supported);
            continue;
        }
        let Some(target) = css_import_target(unit) else {
            break;
        };
        if target.supports.is_some_and(|condition| {
            !css::parser::supports_condition_matches_with_namespaces(&format!("({condition})"), &conditions)
        }) {
            continue;
        }
        let layer = imported_layer_name(parent_layer, target.layer);
        let effective_media = media.with_query(target.media);
        if target.layer.is_some() {
            let mut declaration = css::Stylesheet::default();
            declaration.layer_order.push(layer.clone().unwrap());
            declaration
                .layer_declarations
                .push((layer.clone().unwrap(), effective_media.clone()));
            count += 1;
            emit(declaration);
        }
        let url = resolve_css_url(css_url, &target.url);
        if !stack.insert(url.clone()) {
            continue;
        }
        let mut import_prefix = true;
        let mut consume = |batch: CssStreamBatch| {
            let imports = batch.imports(&mut import_prefix);
            count += emit_css_imports(
                &imports,
                &url,
                &effective_media,
                loader,
                streaming_loader,
                stack,
                layer.as_deref(),
                stream_failed,
                emit,
            );
            let mut sheet = batch.parse(&url, &effective_media);
            if stylesheet_has_content(&sheet) {
                if let Some(layer) = layer.as_deref() {
                    scope_imported_layer(&mut sheet, layer);
                }
                emit(sheet);
                count += 1;
            }
        };
        if let Some(streaming_loader) = streaming_loader {
            let mut buffer = CssStreamBuffer::default();
            let mut received = false;
            let result = streaming_loader(&url, &mut |chunk| {
                received |= !chunk.is_empty();
                consume(buffer.push_batch(chunk, false));
            });
            if received {
                consume(buffer.push_batch("", true));
            } else if let Ok(imported) = loader(&url) {
                consume(buffer.push_batch(&imported, true));
            }
            drop(consume);
            *stream_failed |= result.is_err() && received;
        } else if let Ok(imported) = loader(&url) {
            consume(CssStreamBuffer::default().push_batch(&imported, true));
        }
        stack.remove(&url);
    }
    count
}

type ImportedFragment = (css::Stylesheet, std::sync::mpsc::Sender<()>);

struct ImportTask {
    fragments: std::sync::mpsc::Receiver<ImportedFragment>,
    stream_failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

struct ImportWorker {
    pending: std::collections::VecDeque<String>,
    active: std::collections::VecDeque<ImportTask>,
    closed: bool,
    stream_failed: bool,
    css_url: String,
    media: css::MediaConditions,
    loader: StylesheetLoader,
    streaming_loader: StreamingStylesheetLoader,
    stack: std::collections::HashSet<String>,
}

impl ImportWorker {
    fn spawn(
        css_url: String,
        media: css::MediaConditions,
        loader: StylesheetLoader,
        streaming_loader: StreamingStylesheetLoader,
        stack: std::collections::HashSet<String>,
    ) -> Self {
        Self {
            pending: std::collections::VecDeque::new(),
            active: std::collections::VecDeque::new(),
            closed: false,
            stream_failed: false,
            css_url,
            media,
            loader,
            streaming_loader,
            stack,
        }
    }

    fn send(&mut self, unit: String) -> Result<(), String> {
        if self.closed {
            return Err("import prefix already closed".into());
        }
        self.pending.push_back(unit);
        self.schedule();
        Ok(())
    }

    fn close_units(&mut self) {
        self.closed = true;
    }

    fn schedule(&mut self) {
        while self.active.len() < CSS_IMPORT_POOL.current_num_threads()
            && let Some(unit) = self.pending.pop_front()
        {
            let (fragment_tx, fragments) = std::sync::mpsc::channel::<ImportedFragment>();
            let stream_failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let failed_for_task = stream_failed.clone();
            let css_url = self.css_url.clone();
            let media = self.media.clone();
            let loader = self.loader.clone();
            let streaming_loader = self.streaming_loader.clone();
            let mut stack = self.stack.clone();
            CSS_IMPORT_POOL.spawn(move || {
                let mut failed = false;
                emit_css_imports(
                    &unit,
                    &css_url,
                    &media,
                    &loader,
                    Some(&streaming_loader),
                    &mut stack,
                    None,
                    &mut failed,
                    &mut |fragment| {
                        let (ack, received) = std::sync::mpsc::channel();
                        if fragment_tx.send((fragment, ack)).is_ok() {
                            let _ = received.recv();
                        }
                    },
                );
                failed_for_task.store(failed, std::sync::atomic::Ordering::Release);
            });
            self.active.push_back(ImportTask {
                fragments,
                stream_failed,
            });
        }
    }

    fn finish_front(&mut self) {
        if let Some(task) = self.active.pop_front() {
            self.stream_failed |= task
                .stream_failed
                .load(std::sync::atomic::Ordering::Acquire);
        }
        self.schedule();
    }

    fn drain(&mut self, emit: &mut impl FnMut(css::Stylesheet)) -> bool {
        loop {
            let Some(task) = self.active.front() else {
                return self.closed && self.pending.is_empty();
            };
            match task.fragments.try_recv() {
                Ok((fragment, ack)) => {
                    emit(fragment);
                    let _ = ack.send(());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.finish_front(),
            }
        }
    }

    fn finish(mut self, emit: &mut impl FnMut(css::Stylesheet)) -> bool {
        self.close_units();
        loop {
            let Some(task) = self.active.front() else {
                break;
            };
            match task.fragments.recv() {
                Ok((fragment, ack)) => {
                    emit(fragment);
                    let _ = ack.send(());
                }
                Err(_) => self.finish_front(),
            }
        }
        self.stream_failed
    }
}

#[derive(Default)]
struct CssStreamBuffer {
    input_filter: css::CssInputFilter,
    text: String,
    scanner: css::RuleBoundaryScanner,
    groups: Vec<css::parser::GroupRule>,
    context: std::sync::Arc<[css::parser::GroupRule]>,
    unit_start: usize,
    opaque_depth: Option<usize>,
    /// Top-level `@supports-condition` names seen so far in this sheet, for
    /// the `@supports` groups opened after them.
    conditions: css::parser::NamespaceBindings,
}

#[derive(Default)]
struct CssStreamBatch {
    units: Vec<CssStreamUnit>,
}

#[cfg(test)]
thread_local! {
    // Source parses, temporary stylesheet constructions, fragment appends.
    static CSS_STREAM_BATCH_WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
    static CSS_IMPORT_PREFIX_LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CSS_IMPORT_PREFIX_RECORDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Classified rules and bytes copied into temporary lowercase strings.
    static CSS_IMPORT_PREFIX_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
fn record_css_import_prefix_work(lowercase_bytes: usize) {
    if !CSS_IMPORT_PREFIX_RECORDING.get() { return; }
    let mut work = CSS_IMPORT_PREFIX_WORK.get();
    work[0] += 1;
    work[1] += lowercase_bytes;
    CSS_IMPORT_PREFIX_WORK.set(work);
}

enum CssStreamUnit {
    Source { text: String, groups: std::sync::Arc<[css::parser::GroupRule]> },
    /// A grouping rule opened: the open chain (it last) and its header text.
    Open(std::sync::Arc<[css::parser::GroupRule]>, std::sync::Arc<str>),
}

impl CssStreamBatch {
    fn source(&mut self, source: &str, groups: &std::sync::Arc<[css::parser::GroupRule]>) {
        if source.trim().is_empty() { return; }
        if let Some(CssStreamUnit::Source { text, groups: previous }) = self.units.last_mut()
            && std::sync::Arc::ptr_eq(previous, groups)
        {
            text.push_str(source);
        } else {
            self.units.push(CssStreamUnit::Source { text: source.to_owned(), groups: groups.clone() });
        }
    }

    fn imports(&self, prefix: &mut bool) -> String {
        #[cfg(test)]
        if CSS_IMPORT_PREFIX_LEGACY.get() { return self.imports_legacy(prefix); }
        let mut imports = String::new();
        for unit in &self.units {
            let CssStreamUnit::Source { text, groups } = unit else {
                *prefix = false;
                continue;
            };
            if !groups.is_empty() { *prefix = false; }
            if !*prefix { continue; }
            let cleaned = css::parser::strip_css_comments(text);
            for rule in complete_css_units(&cleaned) {
                #[cfg(test)]
                record_css_import_prefix_work(0);
                if rule.get(..8).is_some_and(|head| head.eq_ignore_ascii_case("@charset")) { continue; }
                // `@supports-condition` may precede `@import` (css-conditional-5
                // §8); it stays in the prefix so `supports(--name)` can see it.
                if *prefix && (css_import_target(rule).is_some()
                    || css::parser::supports_condition_unit(rule, &Default::default()).is_some())
                {
                    imports.push_str(rule);
                    imports.push('\n');
                } else {
                    *prefix = false;
                    break;
                }
            }
        }
        imports
    }

    #[cfg(test)]
    fn imports_legacy(&self, prefix: &mut bool) -> String {
        let mut imports = String::new();
        for unit in &self.units {
            let CssStreamUnit::Source { text, groups } = unit else {
                *prefix = false;
                continue;
            };
            if !groups.is_empty() { *prefix = false; }
            if !*prefix { continue; }
            let cleaned = css::parser::strip_css_comments(text);
            for rule in complete_css_units(&cleaned) {
                record_css_import_prefix_work(rule.len());
                if rule.to_ascii_lowercase().starts_with("@charset") { continue; }
                if *prefix && css_import_target(rule).is_some() {
                    imports.push_str(rule);
                    imports.push('\n');
                } else { *prefix = false; }
            }
        }
        imports
    }

    fn parse(self, url: &str, media: &css::MediaConditions) -> css::Stylesheet {
        self.parse_sources::<false>(url, media)
    }

    fn parse_sources<const TEMPORARY_FRAGMENTS: bool>(
        self, url: &str, media: &css::MediaConditions,
    ) -> css::Stylesheet {
        let mut sheet = css::Stylesheet::default();
        for unit in self.units {
            match unit {
                CssStreamUnit::Source { text, groups } => {
                    #[cfg(test)]
                    CSS_STREAM_BATCH_WORK.with(|work| {
                        let mut value = work.get(); value[0] += 1; work.set(value);
                    });
                    #[cfg(test)]
                    if TEMPORARY_FRAGMENTS {
                        CSS_STREAM_BATCH_WORK.with(|work| {
                            let mut value = work.get(); value[1] += 1; value[2] += 1; work.set(value);
                        });
                        let mut fragment = css::Stylesheet::default();
                        fragment.parse_and_add_streamed_group(&text, url, media, &groups);
                        sheet.append_fragment(fragment);
                        continue;
                    }
                    sheet.parse_and_add_streamed_group(&text, url, media, &groups);
                }
                CssStreamUnit::Open(groups, header) => {
                    sheet.open_streamed_cssom_group(&groups, &header);
                    if groups.iter().all(css::parser::GroupRule::enabled)
                        && let Some(css::parser::GroupRule::Layer(name)) = groups.last()
                    {
                        let condition = groups.iter().fold(css::MediaConditions::default(), |condition, group| group.media(&condition)).and(media);
                        if !sheet.layer_order.contains(name) { sheet.layer_order.push(name.clone()); }
                        sheet.layer_declarations.push((name.clone(), condition));
                    }
                }
            }
        }
        sheet
    }
}

impl CssStreamBuffer {
    // Retained only for lexical source-preservation tests; runtime uses typed groups.
    #[cfg(test)]
    fn push(&mut self, chunk: &str) -> Option<String> {
        self.input_filter.append(chunk, &mut self.text);
        let mut boundary = 0;
        self.scanner.scan(&self.text, false, |end| boundary = end);
        if boundary == 0 {
            return None;
        }
        let complete: String = self.text.drain(..boundary).collect();
        self.scanner.discard_prefix(boundary);
        if complete.trim().is_empty() {
            None
        } else {
            Some(complete)
        }
    }

    fn push_batch(&mut self, chunk: &str, eof: bool) -> CssStreamBatch {
        use css::RuleBoundaryEvent;
        self.input_filter.append(chunk, &mut self.text);
        let mut batch = CssStreamBatch::default();
        let mut consumed = 0;
        let text = &self.text;
        let groups = &mut self.groups;
        let context = &mut self.context;
        let start = &mut self.unit_start;
        let opaque = &mut self.opaque_depth;
        let conditions = &mut self.conditions;
        self.scanner.scan_events(text, eof, |event| {
            match event {
                RuleBoundaryEvent::BlockOpen { offset, depth } if opaque.is_none() => {
                    let parent_layer = groups.iter().fold("", |layer, group| group.layer(layer));
                    if let Some(group) = css::parser::GroupRule::parse_with_namespaces(
                        &text[*start..offset], parent_layer, conditions)
                    {
                        groups.push(group);
                        *context = groups.clone().into();
                        batch.units.push(CssStreamUnit::Open(context.clone(), text[*start..offset].into()));
                        *start = offset + 1;
                        consumed = *start;
                    } else { *opaque = Some(depth); }
                }
                RuleBoundaryEvent::BlockClose { end, depth } => {
                    if *opaque == Some(depth) {
                        if groups.is_empty() { define_streamed_supports_condition(&text[*start..end], conditions); }
                        batch.source(&text[*start..end], context);
                        *opaque = None;
                        *start = end;
                        consumed = end;
                    } else if opaque.is_none() {
                        batch.source(&text[*start..end - 1], context);
                        groups.pop();
                        *context = groups.clone().into();
                        *start = end;
                        consumed = end;
                    }
                }
                RuleBoundaryEvent::Statement { end, .. } if opaque.is_none() => {
                    batch.source(&text[*start..end], context);
                    *start = end;
                    consumed = end;
                }
                _ => {}
            }
        });
        if eof {
            batch.source(&self.text[self.unit_start..], &self.context);
            self.text.clear();
            self.scanner = css::RuleBoundaryScanner::default();
            self.groups.clear();
            self.context = std::sync::Arc::default();
            self.unit_start = 0;
            self.opaque_depth = None;
            return batch;
        }
        if consumed > 0 {
            self.text.drain(..consumed);
            self.scanner.discard_prefix(consumed);
            self.unit_start -= consumed;
        }
        batch
    }
}

/// Record `unit` if it is a whole `@supports-condition` rule.
fn define_streamed_supports_condition(unit: &str, conditions: &mut css::parser::NamespaceBindings) {
    if let Some((name, supported)) = css::parser::supports_condition_unit(unit, conditions) {
        conditions.define_supports_condition(name, supported);
    }
}

fn complete_css_units(css_text: &str) -> Vec<&str> {
    let mut units = Vec::new();
    let mut start = 0usize;
    let mut scanner = css::RuleBoundaryScanner::default();
    scanner.scan(css_text, true, |end| {
        let unit = css_text[start..end].trim();
        if unit.starts_with('@') || unit.contains('{') {
            units.push(unit);
        }
        start = end;
    });
    let tail = css_text[start..].trim();
    if !tail.is_empty() {
        units.push(tail);
    }
    units
}

/// Build a platform-appropriate User-Agent string at runtime.
/// Real browsers derive this from their binary version and the OS they're
/// running on.  We approximate by using compile-time platform detection
/// and a manually-bumped Chrome major version.
fn build_user_agent() -> String {
    let platform = if cfg!(target_os = "macos") {
        "Macintosh; Intel Mac OS X 10_15_7"
    } else if cfg!(target_os = "windows") {
        "Windows NT 10.0; Win64; x64"
    } else {
        "X11; Linux x86_64"
    };
    format!(
        "Mozilla/5.0 ({platform}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{CHROME_MAJOR}.0.0.0 Safari/537.36"
    )
}

/// Platform string for Sec-CH-UA-Platform header.
fn platform_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "\"macOS\""
    } else if cfg!(target_os = "windows") {
        "\"Windows\""
    } else {
        "\"Linux\""
    }
}

/// Sec-CH-UA header matching the Chrome version we claim.
fn sec_ch_ua() -> String {
    format!(
        "\"Chromium\";v=\"{CHROME_MAJOR}\", \"Google Chrome\";v=\"{CHROME_MAJOR}\", \"Not-A.Brand\";v=\"99\""
    )
}

/// User-Agent sent with all HTTP requests.
pub fn user_agent() -> String {
    build_user_agent()
}

/// Legacy constant — prefer `user_agent()`.
pub const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub type StylesheetLoader =
    std::sync::Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync + 'static>;
pub(crate) type ResourceStylesheetScheduler = std::sync::Arc<
    dyn Fn(
            String,
            String,
            Option<(usize, std::sync::mpsc::Sender<types::PendingStylesheetResult>)>,
        ) -> StylesheetSchedule
        + Send
        + Sync,
>;
pub type StreamingStylesheetLoader = std::sync::Arc<
    dyn Fn(&str, &mut dyn FnMut(&str)) -> Result<(), String> + Send + Sync + 'static,
>;
pub type ImageLoader =
    std::sync::Arc<dyn Fn(&str) -> Option<html::DecodedImage> + Send + Sync + 'static>;
pub(crate) struct CachedStylesheetLoad {
    pub sheet: css::Stylesheet,
    pub text_len: usize,
    pub emitted_fragments: usize,
    pub replace_emitted: bool,
}

fn parse_complete_stylesheet(
    text: &str,
    css_url: &str,
    media: &css::MediaConditions,
    loader: &StylesheetLoader,
) -> css::Stylesheet {
    let mut sheet = css::Stylesheet::default();
    let mut stack = std::collections::HashSet::from([css_url.to_string()]);
    let mut stream_failed = false;
    emit_css_imports(
        text,
        css_url,
        media,
        loader,
        None,
        &mut stack,
        None,
        &mut stream_failed,
        &mut |fragment| {
            sheet.append_fragment(fragment);
        },
    );
    stream_stylesheet_fragments(text, css_url, media, |fragment| {
        sheet.append_fragment(fragment);
    });
    if !stylesheet_has_content(&sheet) && !text.trim().is_empty() {
        sheet.parse_and_add_with_base_media_conditions(text, css_url, media);
    }
    sheet
}

/// A shadow tree's inline `<style>` text that starts with `@import` rules,
/// parsed with those imports in place (css-cascade-5 §2.1; WPT css-shadow
/// `shadow-at-import`). `None` when the text has no `@import` prefix, so
/// callers keep their plain parse.
///
/// Imports are read synchronously, and only `file:` URLs resolved against a
/// `file:` document are read. A shadow sheet is rebuilt on the main thread
/// (`attachShadow` + `innerHTML`, media refresh), where a network fetch would
/// block. A remote `@import` in a shadow sheet is dropped, as before this
/// helper existed, because no asynchronous shadow-sheet loader exists.
pub(crate) fn shadow_inline_sheet_with_imports(text: &str, base_url: &str) -> Option<css::Stylesheet> {
    if !base_url.starts_with("file:") { return None; }
    let cleaned = css::parser::strip_css_comments(text);
    if !complete_css_units(&cleaned).into_iter().any(|unit| css_import_target(unit.trim()).is_some()) {
        return None;
    }
    let loader: StylesheetLoader = std::sync::Arc::new(|url: &str| {
        // A `file:` base resolves to `file:` URLs or bare paths.
        if url.starts_with("http://") || url.starts_with("https://") {
            Err(format!("shadow @import not loaded: {url}"))
        } else { fetch_text(url) }
    });
    Some(parse_complete_stylesheet(text, base_url, &css::MediaConditions::default(), &loader))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StylesheetSchedule {
    Ready,
    Joined,
    Queued,
    Limit,
    Contended,
}

fn stylesheet_loader_media(media: &str) -> &str {
    let trimmed = media.trim_matches([' ', '\t', '\n', '\r', '\u{000c}']);
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") { "" } else { media }
}

pub(crate) fn stylesheet_loader_cache_key(url: &str, media: &str) -> String {
    format!("{url}\n{}", stylesheet_loader_media(media))
}

fn stylesheet_loader_identity(key: String, url: &str, media: &str) -> (String, String) {
    let canonical = stylesheet_loader_media(media);
    let generated = key.strip_prefix(url).and_then(|suffix| suffix.strip_prefix('\n'))
        .is_some_and(|suffix| suffix == media || suffix == canonical);
    if generated {
        (stylesheet_loader_cache_key(url, media), canonical.to_owned())
    } else {
        // Caller-supplied identities are opaque, not URL/media encodings.
        (key, media.to_owned())
    }
}

/// Limit/Contended do not accept the request: retain the original loaders and
/// sender, passing clones here, then retry/defer explicitly. Never fall back to
/// a CSS fetch-pool task that waits for an existing owner.
pub(crate) fn schedule_stylesheet_cached(
    cache_key: String,
    css_url: String,
    media: String,
    loader: StylesheetLoader,
    streaming_loader: Option<StreamingStylesheetLoader>,
    subscriber: Option<(usize, std::sync::mpsc::Sender<types::PendingStylesheetResult>)>,
) -> StylesheetSchedule {
    schedule_stylesheet_cached_internal(cache_key, css_url, media, loader, streaming_loader,
        subscriber.map(|(slot, sender)| (slot, sender.into())), None, None)
}

/// Opt-in only for the built-in resource loader, never arbitrary custom loaders.
#[allow(dead_code)] // Retained no-wake integration wrapper.
pub(crate) fn schedule_stylesheet_cached_with_ready_bytes(
    cache_key: String,
    css_url: String,
    media: String,
    loader: StylesheetLoader,
    streaming_loader: Option<StreamingStylesheetLoader>,
    subscriber: Option<(usize, std::sync::mpsc::Sender<types::PendingStylesheetResult>)>,
    ready: Option<loading::ReadyCssBytes>,
) -> StylesheetSchedule {
    schedule_stylesheet_cached_with_ready_bytes_and_wake(cache_key, css_url, media, loader, streaming_loader,
        subscriber.map(|(slot, sender)| (slot, sender.into())), ready, None)
}

pub(crate) fn schedule_stylesheet_cached_with_ready_bytes_and_wake(
    cache_key: String,
    css_url: String,
    media: String,
    loader: StylesheetLoader,
    streaming_loader: Option<StreamingStylesheetLoader>,
    subscriber: Option<(usize, StylesheetSender)>,
    ready: Option<loading::ReadyCssBytes>,
    wake: Option<StylesheetWake>,
) -> StylesheetSchedule {
    schedule_stylesheet_cached_internal(cache_key, css_url, media, loader, streaming_loader, subscriber, ready, wake)
}

fn schedule_stylesheet_cached_internal(
    cache_key: String,
    css_url: String,
    media: String,
    loader: StylesheetLoader,
    streaming_loader: Option<StreamingStylesheetLoader>,
    subscriber: Option<(usize, StylesheetSender)>,
    ready: Option<loading::ReadyCssBytes>,
    wake: Option<StylesheetWake>,
) -> StylesheetSchedule {
    let (cache_key, parse_media) = stylesheet_loader_identity(cache_key, &css_url, &media);
    let Ok(mut in_flight) = CSS_PARSE_IN_FLIGHT.try_lock() else {
        return StylesheetSchedule::Contended;
    };
    let cached = {
        let Ok(mut cache) = PARSED_CSS_CACHE.try_lock() else {
            return StylesheetSchedule::Contended;
        };
        cache.get(&cache_key)
    };
    if let Some(sheet) = cached {
        drop(in_flight);
        if let Some((slot, sender)) = subscriber {
            // Only the Arc lookup runs on the caller; owned-sheet delivery is CPU work.
            CSS_PARSE_POOL.spawn(move || {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    let mut update = types::PendingStylesheetResult::fragment(
                        slot, css_url, (*sheet).clone(), media,
                    );
                    update.prepare_owned_copies();
                    let completed_slot = update.slot;
                    let completed_url = update.url.clone();
                    let sent = send_stylesheet_update(&sender, update, None);
                    sender.complete(completed_slot, &completed_url);
                    if sent { wake_stylesheet_subscriber(wake.as_ref()); }
                }));
            });
            return StylesheetSchedule::Queued;
        }
        return StylesheetSchedule::Ready;
    }
    if let Some(state) = in_flight.get(&cache_key) {
        if let Some((slot, sender)) = subscriber {
            let Ok(mut subscribers) = state.subscribers.try_lock() else {
                return StylesheetSchedule::Contended;
            };
            if subscribers.entries.len() >= MAX_CSS_PARSE_SUBSCRIBERS {
                return StylesheetSchedule::Limit;
            }
            let late = subscribers.emitted;
            subscribers.entries.push(CssParseSubscriber {
                slot, sender, url: css_url, media, late, wake,
            });
        }
        return StylesheetSchedule::Joined;
    }
    let state = std::sync::Arc::new(CssParseState::new());
    if let Some((slot, sender)) = subscriber {
        state.subscribers.lock().expect("new CSS subscriber state poisoned").entries.push(CssParseSubscriber {
            slot, sender, url: css_url.clone(), media: media.clone(), late: false, wake,
        });
    }
    in_flight.insert(cache_key.clone(), state.clone());
    drop(in_flight);
    // Establish unwind cleanup before enqueue, rather than only once it runs.
    let owner = CssParseOwner { key: cache_key.clone(), state, completed: false };
    if let Some(ready) = ready {
        // Ready bytes need CPU time, not a slot behind blocking resource fetches.
        CSS_PARSE_POOL.spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let Ok(text) = ready.decode() else {
                    spawn_css_resource_task(move || run_scheduled_stylesheet_owner(owner, css_url, parse_media, loader, streaming_loader));
                    return;
                };
                drop(ready);
                let text = std::sync::Arc::new(text);
                let cleaned = css::parser::strip_css_comments(&text);
                let has_imports = complete_css_units(&cleaned).into_iter().any(|unit| css_import_target(unit).is_some());
                drop(cleaned);
                let pinned_loader: StylesheetLoader = {
                    let root = css_url.clone();
                    let text = text.clone();
                    std::sync::Arc::new(move |url| {
                        if url == root { Ok((*text).clone()) } else { loader(url) }
                    })
                };
                let pinned_stream: StreamingStylesheetLoader = {
                    let root = css_url.clone();
                    let pinned_loader_for_stream = pinned_loader.clone();
                    std::sync::Arc::new(move |url, emit| {
                        if url == root {
                            emit(&text);
                            Ok(())
                        } else if let Some(stream) = &streaming_loader {
                            stream(url, emit)
                        } else {
                            let text = pinned_loader_for_stream(url)?;
                            emit(&text);
                            Ok(())
                        }
                    })
                };
                if has_imports {
                    // The unchanged import pipeline can fetch and wait. Transfer
                    // ownership rather than blocking a shared CPU-pool worker.
                    spawn_css_resource_task(move || run_scheduled_stylesheet_owner(owner, css_url, parse_media, pinned_loader, Some(pinned_stream)));
                } else {
                    // Already on the CPU pool with no fetch/import waits.
                    load_stylesheet_registered(css_url, parse_media, pinned_loader, Some(pinned_stream), Some(owner), |_| {});
                }
            }));
            if result.is_err() {
                eprintln!("CSS ready-byte preparation panicked: {cache_key}");
            }
        });
    } else {
        spawn_css_resource_task(move || run_scheduled_stylesheet_owner(owner, css_url, parse_media, loader, streaming_loader));
    }
    StylesheetSchedule::Queued
}

fn run_scheduled_stylesheet_owner(
    owner: CssParseOwner,
    css_url: String,
    media: String,
    loader: StylesheetLoader,
    streaming_loader: Option<StreamingStylesheetLoader>,
) {
    let key = owner.key.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let load = AsyncCssLoad::new(owner, css_url.clone(), media, loader.clone(), streaming_loader.clone());
        let result = if let Some(stream) = streaming_loader {
            stream(&css_url, &mut |chunk| load.push(chunk))
        } else {
            loader(&css_url).map(|text| load.push(&text))
        };
        load.end(result);
    }));
    if result.is_err() {
        eprintln!("CSS scheduled loader panicked: {key}");
    }
}

const ASYNC_CSS_CHUNK_BYTES: usize = 16 * 1024;
const ASYNC_CSS_QUEUE_CHUNKS: usize = 16;

struct AsyncCssLoad {
    queue: std::sync::Mutex<AsyncCssQueue>,
    space: std::sync::Condvar,
}

struct AsyncCssQueue {
    chunks: std::collections::VecDeque<String>,
    eof: Option<Result<(), String>>,
    imported: Option<css::Stylesheet>,
    import_done: Option<bool>,
    parser: Option<AsyncCssParser>,
    running: bool,
    closed: bool,
}

struct AsyncCssParser {
    owner: CssParseOwner,
    url: String,
    media: css::MediaConditions,
    loader: StylesheetLoader,
    stream: Option<StreamingStylesheetLoader>,
    buffer: CssStreamBuffer,
    combined: css::Stylesheet,
    pending_parent: Option<css::Stylesheet>,
    import_prefix: bool,
    import_failed: bool,
    received: bool,
    retry: bool,
    replace: bool,
}

enum AsyncCssEvent {
    Chunk(String),
    Imported(css::Stylesheet),
    ImportDone(bool),
    Eof(Result<(), String>),
}

impl AsyncCssLoad {
    fn new(
        owner: CssParseOwner, url: String, media: String,
        loader: StylesheetLoader, stream: Option<StreamingStylesheetLoader>,
    ) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            queue: std::sync::Mutex::new(AsyncCssQueue {
                chunks: std::collections::VecDeque::new(), eof: None,
                imported: None, import_done: None, running: false, closed: false,
                parser: Some(AsyncCssParser {
                    owner, url, media: css::MediaConditions::default().with_query(&media),
                    loader, stream, buffer: CssStreamBuffer::default(),
                    combined: css::Stylesheet::default(), pending_parent: None,
                    import_prefix: true, import_failed: false, received: false,
                    retry: false, replace: false,
                }),
            }),
            space: std::sync::Condvar::new(),
        })
    }

    fn push(self: &std::sync::Arc<Self>, mut text: &str) {
        while !text.is_empty() {
            let mut end = text.len().min(ASYNC_CSS_CHUNK_BYTES);
            while !text.is_char_boundary(end) { end -= 1; }
            let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
            while queue.chunks.len() >= ASYNC_CSS_QUEUE_CHUNKS && !queue.closed {
                // Resource workers only. Imports have their own reserved pool.
                queue = self.space.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
            if queue.closed { return; }
            queue.chunks.push_back(text[..end].to_string());
            drop(queue);
            self.kick();
            text = &text[end..];
        }
    }

    fn end(self: &std::sync::Arc<Self>, result: Result<(), String>) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if queue.closed { return; }
        queue.eof = Some(result);
        drop(queue);
        self.kick();
    }

    fn import_fragment(self: &std::sync::Arc<Self>, sheet: css::Stylesheet) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        while queue.imported.is_some() && !queue.closed {
            queue = self.space.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
        if queue.closed { return; }
        queue.imported = Some(sheet);
        drop(queue);
        self.kick();
    }

    fn import_finished(self: &std::sync::Arc<Self>, failed: bool) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if queue.closed { return; }
        queue.import_done = Some(failed);
        drop(queue);
        self.kick();
    }

    fn kick(self: &std::sync::Arc<Self>) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if queue.running || queue.closed { return; }
        queue.running = true;
        drop(queue);
        let load = self.clone();
        CSS_PARSE_POOL.spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load.drain()));
            if result.is_err() {
                let mut queue = load.queue.lock().unwrap_or_else(|e| e.into_inner());
                queue.closed = true;
                queue.running = false;
                drop(queue);
                load.space.notify_all();
            }
        });
    }

    fn drain(self: &std::sync::Arc<Self>) {
        let mut parser = self.queue.lock().unwrap_or_else(|e| e.into_inner())
            .parser.take().expect("one asynchronous CSS drain");
        for _ in 0..ASYNC_CSS_QUEUE_CHUNKS {
            let event = {
                let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(sheet) = queue.imported.take() {
                    Some(AsyncCssEvent::Imported(sheet))
                } else if let Some(failed) = queue.import_done.take() {
                    Some(AsyncCssEvent::ImportDone(failed))
                } else if parser.pending_parent.is_none() {
                    queue.chunks.pop_front().map(AsyncCssEvent::Chunk)
                        .or_else(|| queue.eof.take().map(AsyncCssEvent::Eof))
                } else { None }
            };
            self.space.notify_all();
            let Some(event) = event else {
                let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
                queue.parser = Some(parser);
                queue.running = false;
                // A producer may have enqueued between selection and this lock.
                let ready = queue.imported.is_some() || queue.import_done.is_some()
                    || (queue.parser.as_ref().unwrap().pending_parent.is_none()
                        && (!queue.chunks.is_empty() || queue.eof.is_some()));
                drop(queue);
                if ready { self.kick(); }
                return;
            };
            match event {
                AsyncCssEvent::Chunk(chunk) => {
                    parser.received |= !chunk.is_empty();
                    let batch = parser.buffer.push_batch(&chunk, false);
                    parser.complete(self, batch);
                }
                AsyncCssEvent::Imported(sheet) => parser.record(sheet),
                AsyncCssEvent::ImportDone(failed) => {
                    parser.import_failed |= failed;
                    if let Some(parent) = parser.pending_parent.take() { parser.record(parent); }
                }
                AsyncCssEvent::Eof(result) => {
                    let tail = parser.buffer.push_batch("", true);
                    if !tail.units.is_empty() {
                        parser.complete(self, tail);
                        // EOF must remain behind any imports found in the tail.
                        self.end(result);
                        continue;
                    }
                    if !parser.retry && (result.is_err() || parser.import_failed || !parser.received) {
                        parser.retry = true;
                        parser.replace = stylesheet_has_content(&parser.combined);
                        parser.combined = css::Stylesheet::default();
                        parser.buffer = CssStreamBuffer::default();
                        parser.import_prefix = true;
                        parser.import_failed = false;
                        parser.received = false;
                        let load = self.clone();
                        let loader = parser.loader.clone();
                        let url = parser.url.clone();
                        spawn_css_resource_task(move || {
                            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| loader(&url)));
                            match result {
                                Ok(Ok(text)) => { load.push(&text); load.end(Ok(())); }
                                _ => load.end(Err("CSS complete retry failed".into())),
                            }
                        });
                    } else {
                        parser.owner.complete(std::sync::Arc::new(parser.combined), parser.replace);
                        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
                        queue.closed = true;
                        queue.running = false;
                        drop(queue);
                        self.space.notify_all();
                        return;
                    }
                }
            }
        }
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.parser = Some(parser);
        queue.running = false;
        drop(queue);
        self.kick();
    }
}

impl AsyncCssParser {
    fn record(&mut self, sheet: css::Stylesheet) {
        if !self.retry {
            self.owner.state.emit_fragment(&sheet);
        }
        self.combined.append_fragment(sheet);
    }

    fn complete(&mut self, load: &std::sync::Arc<AsyncCssLoad>, batch: CssStreamBatch) {
        let imports = batch.imports(&mut self.import_prefix);
        let sheet = batch.parse(&self.url, &self.media);
        if imports.is_empty() {
            if stylesheet_has_content(&sheet) { self.record(sheet); }
            return;
        }
        self.pending_parent = Some(sheet);
        let load = load.clone();
        let url = self.url.clone();
        let media = self.media.clone();
        let loader = self.loader.clone();
        let stream = if self.retry { None } else { self.stream.clone() };
        // This reserved lane cannot be starved by backpressured root downloads.
        // Nested imports recurse inline; none enqueue behind blocked ancestors.
        CSS_IMPORT_POOL.spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut failed = false;
                let mut stack = std::collections::HashSet::from([url.clone()]);
                emit_css_imports(&imports, &url, &media, &loader, stream.as_ref(),
                    &mut stack, None, &mut failed, &mut |sheet| load.import_fragment(sheet));
                failed
            }));
            load.import_finished(result.unwrap_or(true));
        });
    }
}

pub(crate) fn load_stylesheet_cached<F>(
    cache_key: String,
    css_url: String,
    media: String,
    loader: StylesheetLoader,
    streaming_loader: Option<StreamingStylesheetLoader>,
    cache_parsed: bool,
    emit_fragment: F,
) -> CachedStylesheetLoad
where
    F: FnMut(css::Stylesheet),
{
    let (cache_key, media) = stylesheet_loader_identity(cache_key, &css_url, &media);
    let parse_state = if cache_parsed {
        loop {
            // Register ownership and recheck ready results atomically. Only
            // resource workers wait here; UI callers use the try-lock lookup.
            let mut in_flight = CSS_PARSE_IN_FLIGHT
                .lock()
                .expect("CSS parse in-flight cache poisoned");
            let cached = PARSED_CSS_CACHE
                .lock()
                .ok()
                .and_then(|mut cache| cache.get(&cache_key));
            if let Some(sheet) = cached {
                drop(in_flight);
                return CachedStylesheetLoad {
                    sheet: (*sheet).clone(),
                    text_len: 0,
                    emitted_fragments: 0,
                    replace_emitted: false,
                };
            }
            let Some(state) = in_flight.get(&cache_key).cloned() else {
                let state = std::sync::Arc::new(CssParseState::new());
                in_flight.insert(cache_key.clone(), state.clone());
                break Some(state);
            };
            drop(in_flight);
            let mut guard = state.result.lock().expect("CSS parse result poisoned");
            while guard.is_none() {
                guard = state.done.wait(guard).expect("CSS parse result poisoned");
            }
            let sheet = guard.as_ref().cloned().expect("CSS parse result set");
            drop(guard);
            if stylesheet_has_content(&sheet) {
                return CachedStylesheetLoad {
                    sheet: (*sheet).clone(),
                    text_len: 0,
                    emitted_fragments: 0,
                    replace_emitted: false,
                };
            }
            // Failed/empty loads may retry, but never remove a newer owner.
            if let Ok(mut in_flight) = CSS_PARSE_IN_FLIGHT.lock() {
                if in_flight.get(&cache_key).is_some_and(|owner| std::sync::Arc::ptr_eq(owner, &state)) {
                    in_flight.remove(&cache_key);
                }
            }
        }
    } else {
        None
    };

    let owner = parse_state.map(|state| CssParseOwner {
        key: cache_key.clone(), state, completed: false,
    });
    load_stylesheet_registered(css_url, media, loader, streaming_loader, owner, emit_fragment)
}

fn load_stylesheet_registered<F>(
    css_url: String,
    media: String,
    loader: StylesheetLoader,
    streaming_loader: Option<StreamingStylesheetLoader>,
    mut owner: Option<CssParseOwner>,
    mut emit_fragment: F,
) -> CachedStylesheetLoad
where
    F: FnMut(css::Stylesheet),
{
    let media = css::MediaConditions::default().with_query(&media);
    let state = owner.as_ref().map(|owner| owner.state.clone());
    let mut emit_fragment = |fragment: css::Stylesheet| {
        if let Some(state) = &state {
            state.emit_fragment(&fragment);
        }
        emit_fragment(fragment);
    };
    let mut combined = crate::css::Stylesheet::default();
    let mut text_len = 0usize;
    let mut emitted = 0usize;
    let mut replace_emitted = false;
    let mut import_stream_failed = false;
    let mut import_stack = std::collections::HashSet::from([css_url.clone()]);
    if let Some(streaming_loader) = streaming_loader {
        let mut buffer = CssStreamBuffer::default();
        let mut import_worker: Option<ImportWorker> = None;
        let mut pending_parent = Vec::new();
        let mut import_prefix = true;
        let import_streaming_loader = streaming_loader.clone();
        let mut process_complete_css = |batch: CssStreamBatch| {
            let imports = batch.imports(&mut import_prefix);
            for unit in complete_css_units(&imports) {
                let unit = unit.trim();
                if css_import_target(unit).is_some() {
                    if import_worker.is_none() {
                        import_worker = Some(ImportWorker::spawn(
                            css_url.clone(),
                            media.clone(),
                            loader.clone(),
                            import_streaming_loader.clone(),
                            import_stack.clone(),
                        ));
                    }
                    let queued = import_worker
                        .as_mut()
                        .is_some_and(|worker| worker.send(unit.to_string()).is_ok());
                    if queued {
                        continue;
                    }
                    if let Some(worker) = import_worker.take() {
                        import_stream_failed |= worker.finish(&mut |fragment| {
                            record_stylesheet_fragment(
                                &mut combined,
                                &mut emitted,
                                &mut emit_fragment,
                                fragment,
                            );
                        });
                    }
                    emit_css_imports(
                        unit,
                        &css_url,
                        &media,
                        &loader,
                        Some(&import_streaming_loader),
                        &mut import_stack,
                        None,
                        &mut import_stream_failed,
                        &mut |fragment| {
                            record_stylesheet_fragment(
                                &mut combined,
                                &mut emitted,
                                &mut emit_fragment,
                                fragment,
                            );
                        },
                    );
                }
            }
            if !import_prefix && let Some(worker) = import_worker.as_mut() {
                worker.close_units();
            }
            let fragment = batch.parse(&css_url, &media);
            if stylesheet_has_content(&fragment) {
                if import_worker.is_some() {
                    pending_parent.push(fragment);
                } else {
                    record_stylesheet_fragment(
                        &mut combined,
                        &mut emitted,
                        &mut emit_fragment,
                        fragment,
                    );
                }
            }
            let finished = import_worker.as_mut().is_some_and(|worker| {
                worker.drain(&mut |fragment| {
                    record_stylesheet_fragment(
                        &mut combined,
                        &mut emitted,
                        &mut emit_fragment,
                        fragment,
                    );
                })
            });
            if finished {
                if let Some(worker) = import_worker.take() {
                    import_stream_failed |= worker.finish(&mut |fragment| {
                        record_stylesheet_fragment(
                            &mut combined,
                            &mut emitted,
                            &mut emit_fragment,
                            fragment,
                        );
                    });
                }
                for fragment in pending_parent.drain(..) {
                    record_stylesheet_fragment(
                        &mut combined,
                        &mut emitted,
                        &mut emit_fragment,
                        fragment,
                    );
                }
            }
        };
        let streaming_result = streaming_loader(&css_url, &mut |chunk| {
            text_len += chunk.len();
            process_complete_css(buffer.push_batch(chunk, false));
        });
        process_complete_css(buffer.push_batch("", true));
        drop(process_complete_css);
        if let Some(worker) = import_worker.take() {
            import_stream_failed |= worker.finish(&mut |fragment| {
                record_stylesheet_fragment(
                    &mut combined,
                    &mut emitted,
                    &mut emit_fragment,
                    fragment,
                );
            });
        }
        for fragment in pending_parent {
            record_stylesheet_fragment(&mut combined, &mut emitted, &mut emit_fragment, fragment);
        }
        if (streaming_result.is_err() || import_stream_failed) && emitted > 0 {
            replace_emitted = true;
            combined = match loader(&css_url) {
                Ok(text) => {
                    text_len = text.len();
                    parse_complete_stylesheet(&text, &css_url, &media, &loader)
                }
                Err(err) => {
                    eprintln!("  CSS failed: {css_url} ({err})");
                    css::Stylesheet::default()
                }
            };
        } else if streaming_result.is_err() || import_stream_failed || text_len == 0 {
            match loader(&css_url) {
                Ok(text) => {
                    text_len = text.len();
                    combined = parse_complete_stylesheet(&text, &css_url, &media, &loader);
                    if stylesheet_has_content(&combined) {
                        emitted += 1;
                        emit_fragment(combined.clone());
                    }
                }
                Err(err) => {
                    eprintln!("  CSS failed: {css_url} ({err})");
                }
            }
        }
    } else {
        let text = loader(&css_url).unwrap_or_default();
        text_len = text.len();
        let mut stream_failed = false;
        emitted += emit_css_imports(
            &text,
            &css_url,
            &media,
            &loader,
            None,
            &mut import_stack,
            None,
            &mut stream_failed,
            &mut |fragment| {
                combined.append_fragment(fragment.clone());
                emit_fragment(fragment);
            },
        );
        emitted += stream_stylesheet_fragments(&text, &css_url, &media, |fragment| {
            combined.append_fragment(fragment.clone());
            emit_fragment(fragment);
        });
        if emitted == 0 {
            combined.parse_and_add_with_base_media_conditions(&text, &css_url, &media);
        }
    }

    if let Some(owner) = owner.as_mut() {
        owner.complete(std::sync::Arc::new(combined.clone()), replace_emitted);
    }

    CachedStylesheetLoad {
        sheet: combined,
        text_len,
        emitted_fragments: emitted,
        replace_emitted,
    }
}

#[cfg(test)]
mod stylesheet_loader_tests {
struct ImportPrefixScope(bool, bool, [usize; 2]);
impl ImportPrefixScope {
    fn enter(legacy: bool) -> Self {
        Self(CSS_IMPORT_PREFIX_LEGACY.replace(legacy), CSS_IMPORT_PREFIX_RECORDING.replace(true),
            CSS_IMPORT_PREFIX_WORK.replace([0; 2]))
    }
}
impl Drop for ImportPrefixScope {
    fn drop(&mut self) {
        CSS_IMPORT_PREFIX_LEGACY.set(self.0);
        CSS_IMPORT_PREFIX_RECORDING.set(self.1);
        CSS_IMPORT_PREFIX_WORK.set(self.2);
    }
}

fn prefix_extract(source: &str, initial: bool, legacy: bool) -> (String, bool, [usize; 2]) {
    let _scope = ImportPrefixScope::enter(legacy);
    let batch = CssStreamBuffer::default().push_batch(source, true);
    let mut prefix = initial;
    let imports = batch.imports(&mut prefix);
    (imports, prefix, CSS_IMPORT_PREFIX_WORK.get())
}

#[test]
fn streamed_supports_groups_see_earlier_supports_condition_rules() {
    let batch = CssStreamBuffer::default().push_batch(concat!(
        "@supports (--flex) { a { color: red } }",
        "@supports-condition --flex { display: flex; p { color: red } }",
        "@supports (--flex) { p { color: green } }",
        "@supports (--nope) { p { color: blue } }",
        "@supports-condition --bad { display: bogus }",
        "@supports not (--bad) { q { color: green } }",
        "@media screen { @supports (--flex) { i { color: green } } }",
    ), true);
    let enabled: Vec<bool> = batch.units.iter().filter_map(|unit| match unit {
        CssStreamUnit::Open(groups, _) => groups.last().filter(|group| matches!(group, css::parser::GroupRule::Supports(_)))
            .map(css::parser::GroupRule::enabled),
        _ => None,
    }).collect();
    // A reference before the definition does not see it ("subsequent").
    assert_eq!(enabled, [false, true, false, true, true]);
    let (imports, prefix, _) = prefix_extract("@supports-condition --x { color: red } @import 'a.css' supports(--x);", true, false);
    assert!(prefix && imports.contains("@supports-condition") && imports.contains("@import"), "{imports}");
}

#[test]
fn css_import_prefix_4096_classifications_to_one_and_zero_lowercase_bytes() {
    let source = (0..4096).map(|index| format!(".r{index}{{color:red}}" )).collect::<String>();
    let batch = CssStreamBuffer::default().push_batch(&source, true);
    assert_eq!(batch.units.len(), 1, "same-context rules form one Source unit");
    let old = prefix_extract(&source, true, true);
    let actual = prefix_extract(&source, true, false);
    assert_eq!((&actual.0, actual.1), (&old.0, old.1));
    assert!(actual.0.is_empty() && !actual.1);
    assert_eq!(old.2, [4096, source.len()]);
    assert_eq!(actual.2, [1, 0]);
    for legacy in [true, false] {
        let closed = prefix_extract("@import 'must-not-reopen.css';.later{color:blue}", false, legacy);
        assert!(closed.0.is_empty() && !closed.1);
        assert_eq!(closed.2, [0, 0], "closed prefix skips classification in future batches");
    }
}

#[test]
fn css_import_prefix_charset_case_utf8_boundaries_and_late_imports_match_oracle() {
    let valid = "@cHaRsEt \"UTF-8\";@ImPoRt 'first.css';.body{color:red}@import 'late.css';";
    let actual = prefix_extract(valid, true, false);
    assert_eq!(actual.0, "@ImPoRt 'first.css';\n");
    assert!(!actual.1);
    let fixtures = [valid, "@CHARSET 'UTF-8';@import 'first.css';",
        "@charseté;@import 'first.css';", "@charseλ;@import 'late.css';",
        "@charλ;@import 'late.css';", "é{}@import 'late.css';", "λ",
        "/*é*/@charset/**/'UTF-8';@import/*gap*/ 'first.css';",
        "@im/**/port 'not-recognized.css';@import 'late.css';",
        "@\\69mport 'escaped.css';@import 'late.css';",
        "@import 'a.css' layer(theme) supports(display:grid) screen;.x{color:red}",
        "@media screen{}@import 'late.css';", "@layer theme{}@import 'late.css';",
        "@import 'a.css';.x{content:'@import \\\"inside.css\\\";'}@import 'late.css';",
        "@import 'a.css';.unfinished{content:'", "@charset", "", "/* unfinished"];
    for source in fixtures {
        for initial in [false, true] {
            let actual = prefix_extract(source, initial, false);
            let old = prefix_extract(source, initial, true);
            assert_eq!((&actual.0, actual.1), (&old.0, old.1), "source={source:?} initial={initial}");
            assert_eq!(actual.2[1], 0);
        }
    }
}

fn prefix_split_result(source: &str, split: usize, legacy: bool)
    -> (Vec<(String, bool)>, css::Stylesheet) {
    let _scope = ImportPrefixScope::enter(legacy);
    let mut buffer = CssStreamBuffer::default();
    let mut sheet = css::Stylesheet::default();
    let mut prefix = true;
    let mut events = Vec::new();
    for (chunk, eof) in [(&source[..split], false), (&source[split..], true)] {
        let batch = buffer.push_batch(chunk, eof);
        events.push((batch.imports(&mut prefix), prefix));
        sheet.append_fragment(batch.parse("https://prefix-splits.test/main.css", &css::MediaConditions::default()));
    }
    assert!(buffer.text.is_empty());
    // A future batch must not revive a prefix closed by a rule or group.
    let late = buffer.push_batch("@import 'future.css';", true);
    let closed = !prefix;
    let next = late.imports(&mut prefix);
    if closed { assert!(next.is_empty() && !prefix); }
    events.push((next, prefix));
    (events, sheet)
}

#[test]
fn css_import_prefix_whole_and_every_utf8_split_preserve_normalization_and_future_state() {
    for source in [
        "@ChArSeT 'UTF-8';/*λ*/@import 'first.css';@import url(second.css) layer(theme) screen;.ready{color:green}@import 'late.css';",
        "@charset 'UTF-8';@import 'first.css';@media screen{@layer theme{.ready{content:'é';color:blue}}}@import 'late.css';",
        "@import 'first.css';.ready{content:'/* not a comment */';color:red}/*tail*/",
        "@charset\r\n'UTF-8';@import 'first.css';.ready{--x:\0;content:'é'}\u{000c}@import 'late.css';",
        "@import 'first.css';.ready{color:green}.unfinished{content:'λ",
    ] {
        let whole = prefix_split_result(source, source.len(), true);
        let expected_imports = whole.0[..2].iter().map(|event| event.0.as_str()).collect::<String>();
        for split in source.char_indices().map(|(offset, _)| offset).chain([source.len()]) {
            let actual = prefix_split_result(source, split, false);
            let old = prefix_split_result(source, split, true);
            assert_eq!(actual.0, old.0, "split={split} source={source:?}");
            assert_stream_batch_source_parity(&actual.1, &old.1);
            let imports = actual.0[..2].iter().map(|event| event.0.as_str()).collect::<String>();
            assert_eq!(imports, expected_imports, "whole/split discovery split={split}");
            assert_eq!(rule_signature(&actual.1), rule_signature(&whole.1));
        }
    }
}

fn prefix_load_and_cache(legacy: bool, split: bool) -> (css::Stylesheet, Vec<String>, Vec<String>) {
    let _scope = ImportPrefixScope::enter(legacy);
    let key = format!("import-prefix-cache-proof-{legacy}-{split}");
    let root = "https://import-prefix-cache.test/root.css";
    let fetched = Arc::new(Mutex::new(Vec::new()));
    let seen = fetched.clone();
    let stream: StreamingStylesheetLoader = Arc::new(move |url, emit| {
        seen.lock().unwrap().push(url.to_string());
        let source = match url {
            "https://import-prefix-cache.test/root.css" => "@ChArSeT 'UTF-8';/*λ*/@import 'child.css';.parent{color:blue}@import 'late.css';",
            "https://import-prefix-cache.test/child.css" => "@import 'grand.css';.child{color:green}",
            "https://import-prefix-cache.test/grand.css" => ".grand{color:red}",
            _ => return Err(format!("unexpected discovery {url}")),
        };
        if split {
            for (start, ch) in source.char_indices() { emit(&source[start..start + ch.len_utf8()]); }
        } else { emit(source); }
        Ok(())
    });
    let mut published = Vec::new();
    let loaded = load_stylesheet_cached(key.clone(), root.into(), String::new(),
        Arc::new(|url| panic!("unexpected complete retry {url}")), Some(stream), true,
        |sheet| published.extend(sheet.rules.into_iter().map(|rule| rule.original_selector)));
    assert!(!loaded.replace_emitted);
    assert!(loaded.text_len > 0);
    assert_eq!(published, [".grand", ".child", ".parent"]);
    let fetched = fetched.lock().unwrap().clone();
    assert_eq!(fetched, [root, "https://import-prefix-cache.test/child.css", "https://import-prefix-cache.test/grand.css"]);
    let retained = cached_parsed_stylesheet_shared(&key).unwrap();
    assert_stream_batch_source_parity(&retained, &loaded.sheet);
    let cached = load_stylesheet_cached(key.clone(), root.into(), String::new(),
        Arc::new(|url| panic!("cache hit fetched {url}")), None, true,
        |_| panic!("cache hit republished parse fragments"));
    assert_eq!(cached.text_len, 0);
    assert_eq!(cached.emitted_fragments, 0);
    assert_stream_batch_source_parity(&cached.sheet, &loaded.sheet);
    assert!(Arc::ptr_eq(&retained, &cached_parsed_stylesheet_shared(&key).unwrap()));

    // Exercise real cache-hit publication, without a blocking channel consumer.
    let (sender, _receiver) = std::sync::mpsc::sync_channel(0);
    let publication = css::publication::StylesheetPublication::new(sender);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let status = schedule_stylesheet_cached_with_ready_bytes_and_wake(key.clone(), root.into(), String::new(),
            Arc::new(|url| panic!("publication cache hit fetched {url}")), None,
            Some((71, publication.clone().into())), None, None);
        if status != StylesheetSchedule::Contended { assert_eq!(status, StylesheetSchedule::Queued); break; }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    while !publication.is_complete(71, root) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    let updates = publication.take_ready();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].slot, 71);
    assert_eq!(updates[0].url, root);
    assert!(updates[0].kind == types::StylesheetUpdateKind::Fragment);
    assert_stream_batch_source_parity(&updates[0].sheet, &loaded.sheet);
    let (author, slot) = updates[0].prepared.as_ref().unwrap();
    assert_stream_batch_source_parity(author, &loaded.sheet);
    assert_stream_batch_source_parity(slot, &loaded.sheet);
    assert!(!publication.has_ready());
    (loaded.sheet, fetched, published)
}

#[test]
fn css_import_prefix_discovery_order_and_cached_publication_match_legacy() {
    fn geometry(a: &types::WebCore, b: &types::WebCore) {
        assert_eq!((&a.tag, &a.text, &a.attributes), (&b.tag, &b.text, &b.attributes));
        assert_eq!(a.style, b.style);
        for (a, b) in [(a.layout.content_rect, b.layout.content_rect),
            (a.layout.padding_rect, b.layout.padding_rect), (a.layout.border_rect, b.layout.border_rect),
            (a.layout.margin_rect, b.layout.margin_rect)] {
            assert_eq!([a.x, a.y, a.w, a.h].map(f32::to_bits), [b.x, b.y, b.w, b.h].map(f32::to_bits));
        }
        assert_eq!(a.layout.baseline.to_bits(), b.layout.baseline.to_bits());
        assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
        for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) {
            assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length));
            assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent].map(f32::to_bits),
                [b.x, b.y, b.width, b.height, b.ascent, b.descent].map(f32::to_bits));
            assert_eq!(a.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                b.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
        }
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { geometry(a, b); }
    }
    let mut whole_signature = None;
    for split in [false, true] {
        let (old, old_fetches, old_publications) = prefix_load_and_cache(true, split);
        let (actual, fetches, publications) = prefix_load_and_cache(false, split);
        assert_eq!(fetches, old_fetches);
        assert_eq!(publications, old_publications);
        assert_stream_batch_source_parity(&actual, &old);
        let signature = rule_signature(&actual);
        if let Some(whole) = &whole_signature { assert_eq!(&signature, whole); }
        else { whole_signature = Some(signature); }
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut renderer = Renderer::from_font_system(layout::inline_layout::cache_test_font_system(false));
                renderer.use_tiles = tiled;
                let mut render = |sheet: &css::Stylesheet| {
                    let mut doc = parse_html("<!doctype html><style>html{scrollbar-width:none}body{margin:0;background:white;font:18px/24px 'Rune Cache Fixture'}div{padding:3px}</style><div class='grand child parent'>Imported text λ</div>");
                    doc.stylesheet.append_fragment(sheet.clone());
                    doc.device_pixel_ratio = scale;
                    let mut engine = layout::LayoutEngine::new();
                    engine.viewport_h = 120.0;
                    engine.scale = scale;
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.layout(&mut doc, 240.0);
                    drop(engine);
                    renderer.invalidate_display_list();
                    let mut pixels = tiny_skia::Pixmap::new((240.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
                    renderer.render(&mut doc, &mut pixels, scale);
                    (doc, pixels.data().to_vec())
                };
                let expected = render(&old);
                let rendered = render(&actual);
                geometry(&rendered.0.root, &expected.0.root);
                assert!(rendered.1 == expected.1, "DPR={scale} tiled={tiled} split={split} first_diff={:?}",
                    rendered.1.chunks_exact(4).zip(expected.1.chunks_exact(4)).position(|(a, b)| a != b));
            }
        }
    }
}

#[test]
fn css_import_prefix_paused_tail_publishes_and_future_import_stays_ignored() {
    let loader: StylesheetLoader = Arc::new(|url| panic!("unexpected fetch {url}"));
    let (load, receiver) = async_css_load_for_test("import-prefix-paused-tail", loader, None);
    load.push("@ChArSeT 'UTF-8';.ready{color:red}.unfinished{content:'");
    let ready = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    assert_eq!(ready.sheet.rules[0].original_selector, ".ready");
    assert!(ready.prepared.is_some());
    assert!(receiver.try_recv().is_err(), "no EOF or tail bytes have been supplied");
    load.push("λ';color:blue}@import 'must-not-fetch.css';.later{color:green}");
    load.end(Ok(()));
    let updates = receive_css_updates(receiver);
    let selectors: Vec<_> = updates.iter().flat_map(|update| &update.sheet.rules)
        .map(|rule| rule.original_selector.as_str()).collect();
    assert_eq!(selectors, [".unfinished", ".later"]);
}
    #[test]
    fn stylesheet_loader_all_identity_only_normalizes_generated_keys() {
        let url = "https://all-media-identity.test/style.css";
        for media in ["", "all", "ALL", " \t\nAlL\r\u{000c}", " \t\r\n\u{000c}"] {
            assert_eq!(stylesheet_loader_cache_key(url, media), format!("{url}\n"));
            assert_eq!(stylesheet_loader_identity(format!("{url}\n{media}"), url, media),
                (format!("{url}\n"), String::new()));
            assert_eq!(stylesheet_loader_identity("opaque-user-key".into(), url, media),
                ("opaque-user-key".into(), media.into()));
        }
        for media in ["screen", "print", "all and (min-width:900px)", "all, print",
            "not all", "\u{000b}all", "\u{00a0}all", "/*comment*/all"] {
            let key = format!("{url}\n{media}");
            assert_eq!(stylesheet_loader_cache_key(url, media), key);
            assert_eq!(stylesheet_loader_identity(key.clone(), url, media), (key, media.into()));
        }
    }

    #[test]
    fn stylesheet_loader_all_preload_link_share_one_fetch_and_parse() {
        use std::sync::atomic::Ordering;
        let url = "https://all-media-parse-once.test/style.css";
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let loader: StylesheetLoader = {
            let calls = calls.clone();
            Arc::new(move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(".plain { color:red } @media (min-width:300px) { .internal { color:blue } }".into())
            })
        };
        let mut published = 0;
        let first = load_stylesheet_cached(format!("{url}\n"), url.into(), String::new(),
            loader.clone(), None, true, |_| published += 1);
        assert!(first.text_len > 0 && published > 0, "cold route must parse and publish");
        let key = stylesheet_loader_cache_key(url, "");
        let retained = cached_parsed_stylesheet_shared(&key).unwrap();
        for media in ["all", "ALL", " \tAlL\n\r\u{000c}", "\t \r\n"] {
            let loaded = load_stylesheet_cached(format!("{url}\n{media}"), url.into(), media.into(),
                loader.clone(), None, true, |_| panic!("equivalent all route parsed/published again"));
            assert_eq!(loaded.text_len, 0);
            assert_eq!(loaded.emitted_fragments, 0);
            assert_eq!(rule_signature(&loaded.sheet), rule_signature(&first.sheet));
            assert!(Arc::ptr_eq(&retained, &cached_parsed_stylesheet_shared(&key).unwrap()),
                "same completed parsed owner, not a second compilation");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for media in ["print", "screen and (min-width:900px)"] {
            let loaded = load_stylesheet_cached(stylesheet_loader_cache_key(url, media), url.into(), media.into(),
                loader.clone(), None, true, |_| {});
            assert!(loaded.text_len > 0, "genuine predicate must retain separate parsed identity");
            assert_eq!(loaded.sheet.rules.len(), first.sheet.rules.len(), "false predicates retain rules");
            assert!(loaded.sheet.rules.iter().all(|rule| !rule.media_condition.matches(500.0, 400.0)));
            if media.starts_with("screen") {
                assert!(loaded.sheet.rules.iter().all(|rule| rule.media_condition.matches(1000.0, 400.0)));
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let doc = crate::parse_html("<link rel=stylesheet href=style.css media=' AlL '>");
        assert!(doc.document_stylesheets.iter().any(|sheet| matches!(sheet,
            crate::types::DocumentStylesheet::Linked { media, .. } if media == " AlL ")),
            "document-link media is not normalized away");
    }

    #[test]
    fn registration_only_stream_fragments_are_published_before_eof() {
        let loader: StylesheetLoader = Arc::new(|_| panic!("no complete fallback"));
        let (load, receiver) = async_css_load_for_test("registration-only", loader.clone(), None);
        let source = "@property --registered {syntax:'<length>';inherits:false;initial-value:13px}";
        load.push(source);
        let first = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(first.sheet.rules.is_empty());
        assert_eq!(first.sheet.property_registrations.len(), 1);
        assert_eq!(first.sheet.registered_properties["--registered"].initial_value.as_deref(), Some("13px"));
        assert!(first.prepared.is_some());
        load.end(Ok(()));
        receive_css_updates(receiver);

        let mut published = Vec::new();
        let stream: StreamingStylesheetLoader = Arc::new(move |_, emit| { emit(source); Ok(()) });
        let result = load_stylesheet_cached("registration-only-callback".into(),
            "https://stream.test/registration.css".into(), String::new(), loader,
            Some(stream), false, |sheet| published.push(sheet));
        assert_eq!(published.len(), 1);
        assert_eq!(result.sheet.property_registrations.len(), 1);
    }

    #[test]
    fn streamed_disabled_supports_does_not_publish_global_metadata() {
        let source = "@supports (unknown-property:no) { @font-face{font-family:Absent;src:url(absent.woff2)} @page{margin:99in} @property --absent{syntax:'*';inherits:false;initial-value:red} :root{--absent-root:red} }";
        let mut expected = css::Stylesheet::default();
        expected.parse_and_add_with_base(source, "https://stream.test/main.css");
        assert!(expected.font_faces.is_empty());
        assert!(expected.page_rules.is_empty());
        assert!(expected.property_registrations.is_empty());
        for split in 0..=source.len() {
            let mut buffer = CssStreamBuffer::default();
            let mut actual = css::Stylesheet::default();
            for (chunk, eof) in [(&source[..split], false), (&source[split..], true)] {
                actual.append_fragment(buffer.push_batch(chunk, eof)
                    .parse("https://stream.test/main.css", &css::MediaConditions::default()));
            }
            assert!(!stylesheet_has_content(&actual), "split={split}");
        }
    }

    #[test]
    fn streamed_scope_and_container_keep_global_registrations() {
        let source = "@media (min-width:400px){@container missing (width > 99999px){@scope (.missing){@property --global{syntax:'<length>';inherits:false;initial-value:13px}}}}";
        let mut expected = css::Stylesheet::default();
        expected.parse_and_add_with_base(source, "https://stream.test/main.css");
        assert_eq!(expected.property_registrations.len(), 1);
        for split in 0..=source.len() {
            let mut buffer = CssStreamBuffer::default();
            let mut actual = css::Stylesheet::default();
            for (chunk, eof) in [(&source[..split], false), (&source[split..], true)] {
                actual.append_fragment(buffer.push_batch(chunk, eof)
                    .parse("https://stream.test/main.css", &css::MediaConditions::default()));
            }
            assert_eq!(actual.property_registrations, expected.property_registrations, "split={split}");
            actual.set_layer_viewport(300.0, 500.0);
            assert!(!actual.registered_properties.contains_key("--global"));
            actual.set_layer_viewport(600.0, 500.0);
            assert!(actual.registered_properties.contains_key("--global"));
        }
    }

    fn rule_signature(sheet: &css::Stylesheet) -> Vec<String> {
        sheet.rules.iter().map(|rule| format!("{:?}", (
            &rule.original_selector, &rule.declarations, &rule.important_declarations,
            &rule.media_condition, &rule.layer, &rule.scopes, &rule.scope_selector,
            &rule.scope_limit_selector, &rule.container_condition,
            &rule.nested_container_conditions, &rule.container_name,
        ))).collect()
    }

    fn assert_stream_batch_source_parity(actual: &css::Stylesheet, expected: &css::Stylesheet) {
        assert_eq!(rule_signature(actual), rule_signature(expected));
        assert_eq!(actual.source_count, expected.source_count);
        assert_eq!(actual.variables, expected.variables);
        assert_eq!(actual.layer_order, expected.layer_order);
        assert_eq!(actual.layer_declarations, expected.layer_declarations);
        assert_eq!(actual.property_registrations, expected.property_registrations);
        assert_eq!(actual.registered_properties, expected.registered_properties);
        assert_eq!(format!("{:?}", actual.font_faces), format!("{:?}", expected.font_faces));
        assert_eq!(format!("{:?}", actual.page_rules), format!("{:?}", expected.page_rules));
        assert_eq!(format!("{:?}", actual.counter_styles), format!("{:?}", expected.counter_styles));
        assert_eq!(format!("{:?}", actual.keyframe_rules), format!("{:?}", expected.keyframe_rules));
        assert_eq!(actual.keyframes.len(), expected.keyframes.len());
        for (name, stops) in &actual.keyframes {
            assert_eq!(format!("{stops:?}"), format!("{:?}", expected.keyframes[name]));
        }
    }

    const DIRECT_STREAM_BATCH_SOURCE: &str = "@layer base,theme;:root{--ink:green}@layer base{.item{color:red}}@media (min-width:300px){@layer theme{@scope (.owner){.item{color:var(--ink)}}@property --size{syntax:'<length>';inherits:false;initial-value:13px}@keyframes fade{from{opacity:0}to{opacity:1}}}@supports (display:grid){@container box (width > 10px){.query{width:17px}}}@supports (unknown-property:no){.absent{color:black}}@font-face{font-family:Unused;src:url(file:///nonexistent-direct-stream-font.woff2)}@page{margin:1cm}@counter-style badge{system:cyclic;symbols:'x'} .url-proof{background-image:url(icon.svg)}.item::before{content:'Badge ';color:blue}";

    #[test]
    fn css_stream_batch_direct_removes_temporary_sheets_and_appends() {
        let media = css::MediaConditions::default().with_query("(max-width:900px)");
        let parse = |legacy: bool| {
            let mut buffer = CssStreamBuffer::default();
            let batch = buffer.push_batch(DIRECT_STREAM_BATCH_SOURCE, true);
            CSS_STREAM_BATCH_WORK.with(|work| work.set([0; 3]));
            let sheet = if legacy {
                batch.parse_sources::<true>("https://stream.test/css/main.css", &media)
            } else { batch.parse("https://stream.test/css/main.css", &media) };
            (sheet, CSS_STREAM_BATCH_WORK.with(|work| work.get()))
        };
        let (old, old_work) = parse(true);
        let (actual, work) = parse(false);
        assert_stream_batch_source_parity(&actual, &old);
        assert!(old_work[0] >= 5, "fixture must exercise multiple group contexts");
        assert_eq!(old_work, [old_work[0]; 3]);
        assert_eq!(work, [old_work[0], 0, 0]);
        assert!(actual.rules.iter().any(|rule| rule.declarations.values()
            .any(|value| value.contains("https://stream.test/css/icon.svg"))));
    }

    #[test]
    fn css_stream_batch_direct_matches_legacy_at_every_split_and_paused_prefix() {
        let url = "https://stream.test/css/main.css";
        let media = css::MediaConditions::default().with_query("(max-width:900px)");
        for split in DIRECT_STREAM_BATCH_SOURCE.char_indices().map(|(i, _)| i)
            .chain([DIRECT_STREAM_BATCH_SOURCE.len()])
        {
            let mut actual_buffer = CssStreamBuffer::default();
            let mut old_buffer = CssStreamBuffer::default();
            let mut actual = css::Stylesheet::default();
            let mut old = css::Stylesheet::default();
            for (chunk, eof) in [(&DIRECT_STREAM_BATCH_SOURCE[..split], false),
                (&DIRECT_STREAM_BATCH_SOURCE[split..], true)]
            {
                actual.append_fragment(actual_buffer.push_batch(chunk, eof).parse(url, &media));
                old.append_fragment(old_buffer.push_batch(chunk, eof).parse_sources::<true>(url, &media));
                // Includes the paused first prefix, not only the complete result.
                assert_stream_batch_source_parity(&actual, &old);
                assert_eq!(actual_buffer.text, old_buffer.text);
            }
            for (width, height, dpr) in [(240.0, 180.0, 1.0), (480.0, 240.0, 2.0)] {
                actual.set_media_environment(width, height, dpr);
                old.set_media_environment(width, height, dpr);
                actual.resolve_variables_for_viewport(width, height);
                old.resolve_variables_for_viewport(width, height);
                assert_stream_batch_source_parity(&actual, &old);
            }
        }
    }

    #[test]
    fn css_stream_batch_direct_preserves_import_prefix_and_unfinished_group_release() {
        let mut actual_buffer = CssStreamBuffer::default();
        let mut old_buffer = CssStreamBuffer::default();
        let mut actual_prefix = true;
        let mut old_prefix = true;
        let media = css::MediaConditions::default().with_query("screen");
        let url = "https://stream.test/css/main.css";
        let mut actual = css::Stylesheet::default();
        let mut old = css::Stylesheet::default();
        for (source, eof) in [
            ("@charset 'utf-8';@import 'base.css';@media screen{@layer theme{", false),
            (".ready{color:green}.pending{background:url('", false),
            ("icon.svg');color:blue}}}", true),
        ] {
            let batch = actual_buffer.push_batch(source, eof);
            let legacy = old_buffer.push_batch(source, eof);
            assert_eq!(batch.imports(&mut actual_prefix), legacy.imports(&mut old_prefix));
            assert_eq!(actual_prefix, old_prefix);
            actual.append_fragment(batch.parse(url, &media));
            old.append_fragment(legacy.parse_sources::<true>(url, &media));
            assert_stream_batch_source_parity(&actual, &old);
            assert_eq!(actual_buffer.text, old_buffer.text);
            if source.starts_with(".ready") {
                assert_eq!(actual.rules.len(), 1, "complete rule publishes before group close or EOF");
                assert_eq!(actual.rules[0].original_selector, ".ready");
                assert_eq!(actual_buffer.text, ".pending{background:url('");
            }
        }
        assert_eq!(actual.rules.len(), 2);
        assert!(actual_buffer.text.is_empty());
    }

    #[test]
    fn css_stream_batch_direct_matches_legacy_and_whole_geometry_pixels_dpr_1_2() {
        fn compare(a: &types::WebCore, b: &types::WebCore) {
            assert_eq!((&a.tag, &a.text, &a.attributes), (&b.tag, &b.text, &b.attributes));
            assert_eq!(a.style, b.style, "{}", a.tag);
            assert_eq!(a.layout.content_rect, b.layout.content_rect, "{}", a.tag);
            assert_eq!(a.layout.border_rect, b.layout.border_rect, "{}", a.tag);
            assert_eq!(a.layout.baseline, b.layout.baseline, "{}", a.tag);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        let source = format!("body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}.owner{{display:flex;flex-direction:column}}.item{{padding:4px}}{DIRECT_STREAM_BATCH_SOURCE}");
        let url = "https://stream.test/css/main.css";
        let media = css::MediaConditions::default();
        let mut buffer = CssStreamBuffer::default();
        let actual_sheet = buffer.push_batch(&source, true).parse(url, &media);
        let mut buffer = CssStreamBuffer::default();
        let old_sheet = buffer.push_batch(&source, true).parse_sources::<true>(url, &media);
        let mut whole_sheet = css::Stylesheet::default();
        whole_sheet.parse_and_add_with_base_media_conditions(&source, url, &media);
        assert_stream_batch_source_parity(&actual_sheet, &old_sheet);
        assert_eq!(rule_signature(&actual_sheet), rule_signature(&whole_sheet));
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for width in [240.0, 480.0] {
                    let mut renderer = Renderer::from_font_system(
                        layout::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    let mut render = |sheet: &css::Stylesheet| {
                        let mut doc = parse_html("<!doctype html><body><main class=owner><p class=item>Ready text</p><a class=item href='/next'>Second line</a><svg width=20 height=20><rect width='10' height='10' fill='red'/></svg></main>");
                        doc.stylesheet.append_fragment(sheet.clone());
                        doc.device_pixel_ratio = scale;
                        let mut engine = layout::LayoutEngine::new();
                        engine.viewport_h = 180.0;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        engine.layout(&mut doc, width);
                        drop(engine);
                        renderer.invalidate_display_list();
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (180.0 * scale) as u32).unwrap();
                        renderer.render(&mut doc, &mut pixels, scale);
                        (doc, pixels.data().to_vec())
                    };
                    let actual = render(&actual_sheet);
                    for sheet in [&old_sheet, &whole_sheet] {
                        let expected = render(sheet);
                        compare(&actual.0.root, &expected.0.root);
                        assert_eq!(actual.1, expected.1, "width={width} DPR={scale} tiled={tiled}");
                    }
                }
            }
        }
    }

    #[test]
    fn nested_css_stream_matches_complete_group_context_at_every_split() {
        let source = r#"@layer base, theme;
            @media screen and (min-width:400px) {
                @layer theme {
                    @supports (display:grid) {
                        @container outer (width > 200px) {
                            @scope (.root) to (.limit) {
                                .early { color:red; background-image:url(icon.svg) }
                                @container inner (width > 100px) { .inner { color:blue } }
                            }
                        }
                        @keyframes move { from { opacity:0 } to { opacity:1 } }
                        @counter-style custom { system:cyclic; symbols:'x'; }
                    }
                    @supports (unknown-property:no) { .absent { color:black } }
                }
            }
            .last { color:green }"#;
        let media = css::MediaConditions::default().with_query("(max-width:1600px)");
        let mut expected = css::Stylesheet::default();
        expected.parse_and_add_with_base_media_conditions(source, "https://stream.test/style.css", &media);
        for split in source.char_indices().map(|(i, _)| i).chain([source.len()]) {
            let mut buffer = CssStreamBuffer::default();
            let mut actual = css::Stylesheet::default();
            for (chunk, eof) in [(&source[..split], false), (&source[split..], true)] {
                actual.append_fragment(buffer.push_batch(chunk, eof).parse("https://stream.test/style.css", &media));
            }
            assert!(buffer.text.is_empty());
            assert_eq!(rule_signature(&actual), rule_signature(&expected), "split {split}");
            assert_eq!(actual.layer_order, expected.layer_order, "split {split}");
            assert_eq!(actual.layer_declarations, expected.layer_declarations, "split {split}");
            assert_eq!(format!("{:?}", actual.counter_styles), format!("{:?}", expected.counter_styles));
            assert_eq!(format!("{:?}", actual.keyframe_rules), format!("{:?}", expected.keyframe_rules));
        }
    }

    #[test]
    fn streamed_units_inside_groups_list_as_the_whole_sheet_does() {
        // cssom-1 §6.4.7: a sheet that streams in chunks lists the same
        // CSSOM tree as one parsed whole (row 19464 (c)).
        let source = "a { color: red } @media screen { b { color: red } @supports (display: grid) { c { color: red } \
            @layer x { d { color: red } } e { color: red } } f { color: red } } \
            @media print { @font-face { font-family: P; src: url(p.woff2) } } g { color: red }";
        let media = css::MediaConditions::default();
        let mut expected = css::Stylesheet::default();
        expected.parse_and_add_with_base_media_conditions(source, "https://stream.test/s.css", &media);
        let whole = expected.grouped_css_rules(&[]).unwrap();
        assert_eq!(whole.len(), 4, "{whole:?}");
        for split in source.char_indices().map(|(i, _)| i).chain([source.len()]) {
            let mut buffer = CssStreamBuffer::default();
            let mut actual = css::Stylesheet::default();
            for (chunk, eof) in [(&source[..split], false), (&source[split..], true)] {
                actual.append_fragment(buffer.push_batch(chunk, eof).parse("https://stream.test/s.css", &media));
            }
            assert!(actual.cssom_groups_well_formed(), "split {split}");
            assert_eq!(actual.grouped_css_rules(&[]).unwrap(), whole, "split {split}");
            assert_eq!(actual.grouped_css_rules(&[1, 1]), expected.grouped_css_rules(&[1, 1]), "split {split}");
            assert!(actual.font_faces.is_empty(), "a streamed print face stays inert, split {split}");
        }
    }

    #[test]
    fn nested_css_stream_releases_children_and_retains_only_unfinished_source() {
        let mut buffer = CssStreamBuffer::default();
        let mut prefix = true;
        let opening = buffer.push_batch("@media screen { @layer theme {", false);
        assert!(opening.imports(&mut prefix).is_empty());
        assert!(!prefix, "even an empty grouping block ends the leading import prefix");
        let declared = opening.parse("https://stream.test/main.css", &css::MediaConditions::default());
        assert_eq!(declared.layer_order, ["theme"]);
        let source = ".a{content:'}';color:red}.b{color:blue}.unfinished{background:url('";
        let batch = buffer.push_batch(source, false);
        assert_eq!(batch.units.len(), 1, "same-context siblings share a single parse batch");
        let ready = batch.parse("https://stream.test/main.css", &css::MediaConditions::default());
        assert_eq!(ready.rules.len(), 2);
        assert!(ready.rules.iter().all(|rule| rule.layer == "theme"));
        assert_eq!(buffer.text, ".unfinished{background:url('");
        let tail = buffer.push_batch("icon.svg');color:green", true)
            .parse("https://stream.test/main.css", &css::MediaConditions::default());
        assert_eq!(tail.rules.len(), 1, "EOF recovery does not replay already published children");
        assert_eq!(tail.rules[0].original_selector, ".unfinished");
        assert_eq!(tail.rules[0].layer, "theme");
    }

    #[test]
    fn nested_css_stream_anonymous_layer_identity_survives_chunks() {
        let mut buffer = CssStreamBuffer::default();
        let mut combined = css::Stylesheet::default();
        for source in ["@layer {", ".a{color:red}", ".b{color:blue}", "}"] {
            combined.append_fragment(buffer.push_batch(source, false)
                .parse("https://stream.test/main.css", &css::MediaConditions::default()));
        }
        assert_eq!(combined.rules.len(), 2);
        assert_eq!(combined.layer_order.len(), 1);
        assert_eq!(combined.layer_declarations.len(), 1);
        assert_eq!(combined.rules[0].layer, combined.layer_order[0]);
        assert_eq!(combined.rules[1].layer, combined.layer_order[0]);
    }

    #[test]
    fn nested_css_stream_single_character_delivery_preserves_opaque_leaf_blocks() {
        let source = "@media screen{.a{--tokens:{x:y};content:'}';color:red} @keyframes spin{from{opacity:0}to{opacity:1}} .b{color:blue}}";
        let mut buffer = CssStreamBuffer::default();
        let mut actual = css::Stylesheet::default();
        let mut expected = css::Stylesheet::default();
        expected.parse_and_add_with_base(source, "https://stream.test/main.css");
        for c in source.chars() {
            actual.append_fragment(buffer.push_batch(&c.to_string(), false)
                .parse("https://stream.test/main.css", &css::MediaConditions::default()));
        }
        actual.append_fragment(buffer.push_batch("", true)
            .parse("https://stream.test/main.css", &css::MediaConditions::default()));
        assert_eq!(rule_signature(&actual), rule_signature(&expected));
        assert_eq!(format!("{:?}", actual.keyframe_rules), format!("{:?}", expected.keyframe_rules));
    }

    #[test]
    fn scheduled_async_css_publishes_nested_children_without_outer_close_or_eof() {
        let (load, receiver) = async_css_load_for_test("nested-before-close",
            Arc::new(|_| panic!("no fallback fetch")), None);
        load.push("@media (min-width:400px) { @supports (display:grid) { .early {color:red} .next {color:blue}");
        let first = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(first.sheet.rules.len(), 2);
        assert_eq!(first.sheet.rules[0].original_selector, ".early");
        assert!(first.prepared.is_some());
        assert!(receiver.try_recv().is_err());
        load.push("} .third {color:green} }");
        load.end(Ok(()));
        let second = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(second.sheet.rules.len(), 1);
        assert_eq!(second.sheet.rules[0].original_selector, ".third");
        receive_css_updates(receiver);
    }

    #[test]
    fn streamed_inactive_keyframes_survive_until_their_media_matches() {
        let mut combined = crate::css::Stylesheet::default();
        let emitted = super::stream_stylesheet_fragments(
            "@media (min-width: 600px) { @keyframes move { to { transform: translateX(20px) } } }",
            "https://example.org/style.css",
            &crate::css::MediaConditions::default(),
            |fragment| combined.append_fragment(fragment),
        );
        assert_eq!(emitted, 1);
        assert!(!combined.keyframes.contains_key("move"));
        combined.set_layer_viewport(700.0, 500.0);
        assert!(combined.keyframes.contains_key("move"));
    }
    use super::*;
    use std::sync::{Arc, Mutex};

    fn schedule_css_for_test(
        key: &str,
        loader: StylesheetLoader,
        streaming: Option<StreamingStylesheetLoader>,
        subscriber: Option<(usize, std::sync::mpsc::Sender<types::PendingStylesheetResult>)>,
    ) -> StylesheetSchedule {
        schedule_css_with_wake_for_test(key, loader, streaming, subscriber, None)
    }

    fn schedule_css_with_wake_for_test(
        key: &str,
        loader: StylesheetLoader,
        streaming: Option<StreamingStylesheetLoader>,
        subscriber: Option<(usize, std::sync::mpsc::Sender<types::PendingStylesheetResult>)>,
        wake: Option<StylesheetWake>,
    ) -> StylesheetSchedule {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let status = if wake.is_some() {
                schedule_stylesheet_cached_with_ready_bytes_and_wake(
                    key.into(), format!("https://subscriber.test/{key}.css"), String::new(),
                    loader.clone(), streaming.clone(),
                    subscriber.clone().map(|(slot, sender)| (slot, sender.into())), None, wake.clone(),
                )
            } else {
                schedule_stylesheet_cached(
                    key.into(), format!("https://subscriber.test/{key}.css"), String::new(),
                    loader.clone(), streaming.clone(), subscriber.clone(),
                )
            };
            if status != StylesheetSchedule::Contended {
                return status;
            }
            assert!(std::time::Instant::now() < deadline, "CSS coordinator remained contended");
            std::thread::yield_now();
        }
    }

    fn receive_css_updates(
        receiver: std::sync::mpsc::Receiver<types::PendingStylesheetResult>,
    ) -> Vec<types::PendingStylesheetResult> {
        let mut updates = Vec::new();
        loop {
            match receiver.recv_timeout(std::time::Duration::from_secs(10)) {
                Ok(update) => updates.push(update),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return updates,
                Err(error) => panic!("CSS subscriber did not complete: {error}"),
            }
        }
    }

    #[test]
    fn inline_import_updates_preserve_local_rules_and_document_order() {
        let base = "https://inline-import.test/pages/index.html";
        let source: Arc<str> = "@import url(../first.css); @import url(../second.css); .local{color:green}".into();
        let mut doc = parse_html("<!doctype html><body>");
        doc.base_url = base.into();
        doc.viewport_w = 800.0;
        doc.viewport_h = 600.0;
        doc.reserve_streamed_inline_stylesheet(source.to_string(), String::new());
        doc.take_inline_stylesheet_requests();
        let local = parsed_inline_stylesheet(&source, base);
        let (tx, rx) = std::sync::mpsc::sync_channel(16);
        let tx = Arc::new(tx);
        let mut first = types::PendingStylesheetResult::replace(0, String::new(), (*local).clone(), String::new());
        first.inline_source = Some((source.clone(), base.into(), local.clone()));
        tx.send(first).unwrap();
        doc.pending_stylesheets = Some(rx);
        assert!(doc.poll_pending_stylesheets());
        assert!(doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".local"));
        let stream: StreamingStylesheetLoader = Arc::new(|url, emit| {
            match url {
                "https://inline-import.test/first.css" => emit(".first{color:red}"),
                "https://inline-import.test/second.css" => emit(".second{color:blue}"),
                _ => panic!("unexpected import URL: {url}"),
            }
            Ok(())
        });
        publish_inline_imports(0, source, base.into(), String::new(), local,
            Arc::new(|_| panic!("streaming imports must not need a fallback")), stream,
            tx.clone(), None);
        drop(tx);
        assert!(doc.poll_pending_stylesheets());
        let selectors: Vec<_> = doc.stylesheet.rules.iter().filter_map(|rule| {
            matches!(rule.original_selector.as_str(), ".first" | ".second" | ".local")
                .then_some(rule.original_selector.as_str())
        }).collect();
        assert_eq!(selectors, [".first", ".second", ".local"]);
    }

    #[test]
    fn inline_import_partial_failure_replaces_incomplete_rules() {
        let source: Arc<str> = "@import 'framework.css'; .local{color:green}".into();
        let base = "https://inline-retry.test/index.html";
        let local = parsed_inline_stylesheet(&source, base);
        let (sender, receiver) = std::sync::mpsc::sync_channel(16);
        publish_inline_imports(0, source, base.into(), String::new(), local,
            Arc::new(|url| {
                assert_eq!(url, "https://inline-retry.test/framework.css");
                Ok(".complete{color:blue}".into())
            }), Arc::new(|_, emit| {
                emit(".incomplete{color:red}");
                Err("interrupted stream".into())
            }), Arc::new(sender), None);
        let updates: Vec<_> = receiver.into_iter().collect();
        assert!(updates.len() >= 2);
        let last = &updates.last().unwrap().sheet;
        let selectors: Vec<_> = last.rules.iter().map(|rule| rule.original_selector.as_str()).collect();
        assert_eq!(selectors, [".complete", ".local"]);
    }

    #[test]
    fn scheduled_css_joiners_do_not_enqueue_and_late_joiners_receive_full_sheet() {
        scheduled_css_subscriber_delivery(false, false);
    }

    #[test]
    fn prepared_css_delivery_coalesces_ready_fragments_but_not_replacements_or_recipients() {
        let state = CssParseState::new();
        // Hold the drain so this test exercises a ready burst deterministically.
        state.delivery.lock().unwrap().running = true;
        let (sender, receiver) = std::sync::mpsc::sync_channel(8);
        let sender = std::sync::Arc::new(sender);
        let (other, other_receiver) = std::sync::mpsc::sync_channel(8);
        let other = std::sync::Arc::new(other);
        let enqueue = |selector: &str, kind, sender: &std::sync::Arc<std::sync::mpsc::SyncSender<types::PendingStylesheetResult>>| {
            let mut sheet = css::Stylesheet::default();
            sheet.parse_and_add_author(&format!("{selector} {{ color: red }}"));
            state.queue_delivery(std::sync::Arc::new(sheet), vec![(CssParseSubscriber {
                slot: 3, sender: sender.clone().into(), url: "https://handoff.test/burst.css".into(),
                media: "screen".into(), late: false, wake: None,
            }, kind)]);
        };
        enqueue(".first", types::StylesheetUpdateKind::Fragment, &sender);
        enqueue(".second", types::StylesheetUpdateKind::Fragment, &sender);
        enqueue(".replacement", types::StylesheetUpdateKind::Replace, &sender);
        enqueue(".third", types::StylesheetUpdateKind::Fragment, &sender);
        enqueue(".other", types::StylesheetUpdateKind::Fragment, &other);
        let deliveries = std::mem::take(&mut state.delivery.lock().unwrap().pending);
        assert_eq!(deliveries.len(), 4);
        for delivery in deliveries { delivery.send(); }
        let first = receiver.try_recv().unwrap();
        assert_eq!(first.sheet.rules.iter().map(|rule| rule.original_selector.as_str())
            .collect::<Vec<_>>(), [".first", ".second"]);
        assert_eq!(first.prepared.unwrap().0.rules.len(), 2);
        assert!(receiver.try_recv().unwrap().kind == types::StylesheetUpdateKind::Replace);
        assert_eq!(receiver.try_recv().unwrap().sheet.rules[0].original_selector, ".third");
        assert_eq!(other_receiver.try_recv().unwrap().sheet.rules[0].original_selector, ".other");
        assert!(receiver.try_recv().is_err());
        assert!(other_receiver.try_recv().is_err());
    }

    #[test]
    fn prepared_css_delivery_fifo_keeps_fragments_before_replacement() {
        let state = CssParseState::new();
        let (sender, receiver) = std::sync::mpsc::channel();
        for (selector, kind) in [
            (".imported", types::StylesheetUpdateKind::Fragment),
            (".parent", types::StylesheetUpdateKind::Fragment),
            (".replacement", types::StylesheetUpdateKind::Replace),
        ] {
            let mut sheet = css::Stylesheet::default();
            sheet.parse_and_add_author(&format!("{selector} {{ color: red }}"));
            state.queue_delivery(std::sync::Arc::new(sheet), vec![(CssParseSubscriber {
                slot: 3, sender: sender.clone().into(), url: "https://handoff.test/main.css".into(),
                media: "screen".into(), late: false, wake: None,
            }, kind)]);
        }
        drop(sender);
        let updates = receive_css_updates(receiver);
        assert_eq!(updates.len(), 3);
        for (update, selector) in updates.iter().zip([".imported", ".parent", ".replacement"]) {
            assert_eq!(update.slot, 3);
            assert_eq!(update.media, "screen");
            assert_eq!(update.sheet.rules[0].original_selector, selector);
            let (author, slot) = update.prepared.as_ref().expect("CPU-prepared copies");
            assert_eq!(author.rules[0].original_selector, selector);
            assert_eq!(slot.rules[0].original_selector, selector);
            assert_eq!(author.source_count, update.sheet.source_count);
            assert_eq!(slot.source_count, update.sheet.source_count);
        }
        assert!(updates[0].kind == types::StylesheetUpdateKind::Fragment);
        assert!(updates[2].kind == types::StylesheetUpdateKind::Replace);
    }

    fn async_css_load_for_test(
        key: &str, loader: StylesheetLoader, stream: Option<StreamingStylesheetLoader>,
    ) -> (std::sync::Arc<AsyncCssLoad>, std::sync::mpsc::Receiver<types::PendingStylesheetResult>) {
        let state = std::sync::Arc::new(CssParseState::new());
        let (sender, receiver) = std::sync::mpsc::channel();
        state.subscribers.lock().unwrap().entries.push(CssParseSubscriber {
            slot: 0, sender: sender.into(), url: format!("https://async-css.test/{key}.css"),
            media: String::new(), late: false, wake: None,
        });
        let owner = CssParseOwner { key: key.into(), state, completed: false };
        (AsyncCssLoad::new(owner, format!("https://async-css.test/{key}.css"),
            String::new(), loader, stream), receiver)
    }

    #[test]
    fn scheduled_async_css_publishes_complete_rules_before_eof() {
        let loader: StylesheetLoader = Arc::new(|_| panic!("no fallback fetch"));
        let (load, receiver) = async_css_load_for_test("before-eof", loader, None);
        load.push(".early { color:red } .unfinished { content:'");
        let first = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(first.sheet.rules[0].original_selector, ".early");
        assert!(first.prepared.is_some());
        assert!(receiver.try_recv().is_err());
        load.push("\u{03bb}'; color:blue }");
        load.end(Ok(()));
        let second = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(second.sheet.rules[0].original_selector, ".unfinished");
        assert!(second.sheet.rules[0].declarations.get("content").unwrap().contains('\u{03bb}'));
    }

    #[test]
    fn scheduled_async_import_ready_wakes_without_parent_chunk_or_eof() {
        let loader: StylesheetLoader = Arc::new(|_| panic!("no fallback fetch"));
        let stream: StreamingStylesheetLoader = Arc::new(|url, emit| {
            assert_eq!(url, "https://async-css.test/imported.css");
            emit(".imported { color:red }");
            Ok(())
        });
        let (load, receiver) = async_css_load_for_test("import-wake", loader, Some(stream));
        load.push("@import 'imported.css'; .parent { color:blue }");
        let imported = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        let parent = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(imported.sheet.rules[0].original_selector, ".imported");
        assert_eq!(parent.sheet.rules[0].original_selector, ".parent");
        load.end(Ok(()));
    }

    #[test]
    fn scheduled_async_css_chunk_limit_preserves_utf8_and_import_scope() {
        let loader: StylesheetLoader = Arc::new(|_| panic!("no fallback fetch"));
        let stream: StreamingStylesheetLoader = Arc::new(|_, emit| {
            emit(".imported { background-image:url(icon.png) }");
            Ok(())
        });
        let (load, receiver) = async_css_load_for_test("scope", loader, Some(stream));
        load.push("@import 'assets/imported.css' layer(theme) screen;");
        let prefix = ".boundary { content:'";
        let text = format!("{prefix}{}\u{03bb}';color:red}}",
            "x".repeat(ASYNC_CSS_CHUNK_BYTES - prefix.len() - 1));
        load.push(&text);
        load.end(Ok(()));
        let updates = receive_css_updates(receiver);
        let rules = updates.iter().flat_map(|update| &update.sheet.rules).collect::<Vec<_>>();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].original_selector, ".imported");
        assert_eq!(rules[0].layer, "theme");
        assert!(rules[0].declarations.get("background-image").unwrap()
            .contains("https://async-css.test/assets/icon.png"));
        assert_eq!(rules[1].original_selector, ".boundary");
        assert!(rules[1].declarations.get("content").unwrap().contains('\u{03bb}'));
        assert!(updates.iter().any(|update| update.sheet.layer_order.iter().any(|layer| layer == "theme")));
    }

    #[test]
    fn scheduled_async_saturated_roots_and_import_lane_make_nested_progress() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        struct ReleaseOnDrop(Arc<AtomicBool>);
        impl Drop for ReleaseOnDrop {
            fn drop(&mut self) { self.0.store(true, Ordering::Release); }
        }
        let release = Arc::new(AtomicBool::new(false));
        let _release_on_failure = ReleaseOnDrop(release.clone());
        let nested_started = Arc::new(AtomicUsize::new(0));
        let gate = release.clone();
        let started = nested_started.clone();
        let stream: StreamingStylesheetLoader = Arc::new(move |url, emit| {
            if url.ends_with("imported.css") {
                emit("@import 'nested.css'; .imported { color:red }");
            } else if url.ends_with("nested.css") {
                started.fetch_add(1, Ordering::AcqRel);
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                while !gate.load(Ordering::Acquire) {
                    if std::time::Instant::now() > deadline { return Err("nested import gate timed out".into()); }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                emit(".nested { color:green }");
            } else { return Err(format!("unexpected import {url}")); }
            Ok(())
        });
        let roots = CSS_RESOURCE_POOL.current_num_threads();
        let import_limit = CSS_IMPORT_POOL.current_num_threads();
        let loader: StylesheetLoader = Arc::new(|_| Err("fallback forbidden".into()));
        let mut loads = Vec::new();
        let mut receivers = Vec::new();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        for index in 0..roots {
            let (load, receiver) = async_css_load_for_test(
                &format!("saturated-{index}/root"), loader.clone(), Some(stream.clone()),
            );
            loads.push(load.clone());
            receivers.push(receiver);
            let finished = finished_tx.clone();
            spawn_css_resource_task(move || {
                load.push("@import 'imported.css'; .parent { color:blue }");
                let chunk = format!(".later {{ color:black }}{}", " ".repeat(ASYNC_CSS_CHUNK_BYTES - 24));
                for _ in 0..ASYNC_CSS_QUEUE_CHUNKS + 2 { load.push(&chunk); }
                load.end(Ok(()));
                let _ = finished.send(());
            });
        }
        drop(finished_tx);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let depths = loads.iter().map(|load| load.queue.lock().unwrap().chunks.len()).collect::<Vec<_>>();
            let started = nested_started.load(Ordering::Acquire);
            if depths.iter().all(|&depth| depth == ASYNC_CSS_QUEUE_CHUNKS)
                && started >= roots.min(import_limit) { break; }
            assert!(std::time::Instant::now() < deadline,
                "root queues/import lane did not reach saturation: depths={depths:?}, nested_started={started}, roots={roots}, import_limit={import_limit}");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(finished_rx.try_recv().is_err(), "root producers must be backpressured");
        release.store(true, Ordering::Release);
        for _ in 0..roots {
            finished_rx.recv_timeout(std::time::Duration::from_secs(10)).expect("root producer must resume");
        }
        for receiver in receivers {
            for expected in [".nested", ".imported", ".parent"] {
                let update = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
                assert_eq!(update.sheet.rules[0].original_selector, expected);
            }
        }
    }

    #[test]
    fn scheduled_async_css_failed_stream_replaces_partial_delivery() {
        let loader: StylesheetLoader = Arc::new(|_| Ok(".replacement { color:blue }".into()));
        let (load, receiver) = async_css_load_for_test("failed", loader, None);
        load.push(".partial { color:red }");
        let first = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(first.sheet.rules[0].original_selector, ".partial");
        load.end(Err("stream failed".into()));
        let replaced = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(replaced.kind == types::StylesheetUpdateKind::Replace);
        assert_eq!(replaced.sheet.rules.len(), 1);
        assert_eq!(replaced.sheet.rules[0].original_selector, ".replacement");
    }

    #[test]
    fn scheduled_css_subscribers_preserve_failed_stream_replacement() {
        scheduled_css_subscriber_delivery(true, true);
    }

    #[test]
    fn scheduled_css_wakes_ready_early_and_late_subscribers() {
        scheduled_css_subscriber_delivery(false, true);
    }

    fn scheduled_css_subscriber_delivery(fail_stream: bool, with_wake: bool) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let key = if fail_stream { "subscriber-stream-replacement" } else if with_wake { "subscriber-stream-wakes" } else { "subscriber-stream-success" };
        let owner_wakes = Arc::new(AtomicUsize::new(0));
        let early_wakes = Arc::new(AtomicUsize::new(0));
        let late_wakes = Arc::new(AtomicUsize::new(0));
        let wake_for = |count: &Arc<AtomicUsize>| -> Option<StylesheetWake> {
            let count = count.clone();
            with_wake.then(|| Arc::new(move || { count.fetch_add(1, Ordering::SeqCst); }) as StylesheetWake)
        };
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (first_tx, first_rx) = std::sync::mpsc::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        let first_rx = Mutex::new(first_rx);
        let finish_rx = Mutex::new(finish_rx);
        let stream: StreamingStylesheetLoader = Arc::new(move |_, emit| {
            started_tx.send(()).unwrap();
            first_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            emit(".first { color: red }");
            finish_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            if fail_stream {
                Err("test interrupted stream".into())
            } else {
                emit(".second { color: blue }");
                Ok(())
            }
        });
        let loader: StylesheetLoader = Arc::new(move |_| {
            assert!(fail_stream, "successful stream must not fall back");
            Ok(".replacement { color: green }".into())
        });
        let (owner_tx, owner_rx) = std::sync::mpsc::channel();
        let (early_tx, early_rx) = std::sync::mpsc::channel();
        let (late_tx, late_rx) = std::sync::mpsc::channel();
        let queued = CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get());
        assert_eq!(schedule_css_with_wake_for_test(key, loader.clone(), Some(stream.clone()), Some((3, owner_tx)), wake_for(&owner_wakes)), StylesheetSchedule::Queued);
        started_rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(schedule_css_with_wake_for_test(key, loader.clone(), Some(stream.clone()), Some((7, early_tx)), wake_for(&early_wakes)), StylesheetSchedule::Joined);
        // Preload joins also retain no extra task or result channel.
        assert_eq!(schedule_css_for_test(key, loader.clone(), Some(stream.clone()), None), StylesheetSchedule::Joined);
        first_tx.send(()).unwrap();
        let first = early_rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(first.slot, 7);
        assert!(matches!(first.kind, types::StylesheetUpdateKind::Fragment));
        assert_eq!(first.sheet.rules[0].original_selector, ".first");
        assert!(first.prepared.is_some(), "fragment must be prepared before source completion");
        assert_eq!(schedule_css_with_wake_for_test(key, loader.clone(), Some(stream), Some((11, late_tx)), wake_for(&late_wakes)), StylesheetSchedule::Joined);
        assert_eq!(CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get()), queued + 1);
        finish_tx.send(()).unwrap();
        let owner_updates = receive_css_updates(owner_rx);
        let early_updates = receive_css_updates(early_rx);
        let late_updates = receive_css_updates(late_rx);
        assert_eq!(owner_updates.len(), 2);
        assert_eq!(early_updates.len(), 1);
        assert_eq!(late_updates.len(), 1);
        assert_eq!(late_updates[0].slot, 11);
        assert!(matches!(late_updates[0].kind, types::StylesheetUpdateKind::Replace));
        if fail_stream {
            assert!(matches!(early_updates[0].kind, types::StylesheetUpdateKind::Replace));
            assert_eq!(late_updates[0].sheet.rules[0].original_selector, ".replacement");
            assert_eq!(late_updates[0].sheet.rules.len(), 1);
        } else {
            assert!(matches!(early_updates[0].kind, types::StylesheetUpdateKind::Fragment));
            assert_eq!(late_updates[0].sheet.rules.len(), 2);
            assert_eq!(late_updates[0].sheet.rules[1].original_selector, ".second");
        }
        assert!(!CSS_PARSE_IN_FLIGHT.lock().unwrap().contains_key(key));
        if with_wake {
            assert_eq!(owner_wakes.load(Ordering::SeqCst), 2);
            assert_eq!(early_wakes.load(Ordering::SeqCst), 2);
            assert_eq!(late_wakes.load(Ordering::SeqCst), 1);
            let ready_wakes = Arc::new(AtomicUsize::new(0));
            let (sender, receiver) = std::sync::mpsc::channel();
            assert_eq!(schedule_css_with_wake_for_test(key, loader.clone(), None, Some((20, sender)), wake_for(&ready_wakes)), StylesheetSchedule::Queued);
            let ready_updates = receive_css_updates(receiver);
            assert_eq!(ready_updates.len(), 1);
            assert!(ready_updates[0].prepared.is_some(), "warm cache must prepare owned delivery");
            assert_eq!(ready_wakes.load(Ordering::SeqCst), 1);
            let (sender, receiver) = std::sync::mpsc::channel();
            drop(receiver);
            assert_eq!(schedule_css_with_wake_for_test(key, loader, None, Some((21, sender)), wake_for(&ready_wakes)), StylesheetSchedule::Queued);
            assert_eq!(schedule_css_for_test(key, Arc::new(|_| panic!("ready preload fetched")), None, None), StylesheetSchedule::Ready);
            assert_eq!(ready_wakes.load(Ordering::SeqCst), 1, "disconnected receiver must not wake");
        }
    }

    #[test]
    fn scheduled_css_wake_panic_during_owner_unwind_is_isolated() {
        let key = "subscriber-wake-during-unwind";
        let state = Arc::new(CssParseState::new());
        let (sender, receiver) = std::sync::mpsc::channel();
        state.subscribers.lock().unwrap().entries.push(CssParseSubscriber {
            slot: 1, sender: sender.into(), url: "https://wake-unwind.test/root.css".into(), media: String::new(),
            late: false, wake: Some(Arc::new(|| panic!("test wake callback panic"))),
        });
        CSS_PARSE_IN_FLIGHT.lock().unwrap().insert(key.into(), state.clone());
        let owner = CssParseOwner { key: key.into(), state, completed: false };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _owner = owner;
            panic!("test owner unwind");
        }));
        assert!(result.is_err());
        let updates = receive_css_updates(receiver);
        assert_eq!(updates.len(), 1);
        assert!(matches!(updates[0].kind, types::StylesheetUpdateKind::Replace));
        assert!(!CSS_PARSE_IN_FLIGHT.lock().unwrap().contains_key(key));
    }

    #[test]
    fn scheduled_css_subscriber_limit_and_contention_do_not_enqueue() {
        let key = "subscriber-cap-and-contention";
        let state = Arc::new(CssParseState::new());
        CSS_PARSE_IN_FLIGHT.lock().unwrap().insert(key.into(), state.clone());
        let mut owner = CssParseOwner { key: key.into(), state, completed: false };
        let loader: StylesheetLoader = Arc::new(|_| panic!("joined request fetched"));
        let queued = CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get());
        let (sender, receiver) = std::sync::mpsc::channel();
        for slot in 0..MAX_CSS_PARSE_SUBSCRIBERS {
            assert_eq!(schedule_css_for_test(key, loader.clone(), None, Some((slot, sender.clone()))), StylesheetSchedule::Joined);
        }
        assert_eq!(schedule_css_for_test(key, loader.clone(), None, Some((999, sender.clone()))), StylesheetSchedule::Limit);
        {
            let _coordinator = CSS_PARSE_IN_FLIGHT.lock().unwrap();
            assert_eq!(schedule_stylesheet_cached(key.into(), "unused".into(), String::new(), loader, None, Some((999, sender.clone()))), StylesheetSchedule::Contended);
        }
        assert_eq!(CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get()), queued);
        owner.complete(Arc::new(css::Stylesheet::default()), false);
        drop(sender);
        assert_eq!(receive_css_updates(receiver).len(), MAX_CSS_PARSE_SUBSCRIBERS);
    }

    #[test]
    fn scheduled_css_loader_unwind_closes_subscribers_and_removes_owner() {
        let key = "subscriber-loader-unwind";
        let (sender, receiver) = std::sync::mpsc::channel();
        let loader: StylesheetLoader = Arc::new(|_| panic!("test CSS loader unwind"));
        assert_eq!(schedule_css_for_test(key, loader, None, Some((5, sender))), StylesheetSchedule::Queued);
        let updates = receive_css_updates(receiver);
        assert_eq!(updates.len(), 1);
        assert!(matches!(updates[0].kind, types::StylesheetUpdateKind::Replace));
        assert!(updates[0].sheet.rules.is_empty());
        assert!(!CSS_PARSE_IN_FLIGHT.lock().unwrap().contains_key(key));
    }

    #[test]
    fn parsed_css_ui_lookup_does_not_wait_for_cache_mutex() {
        let cache = PARSED_CSS_CACHE.lock().unwrap();
        assert!(cached_parsed_stylesheet("contended-css-lookup").is_none());
        assert!(cached_parsed_stylesheet_shared("contended-css-lookup").is_none());
        drop(cache);
    }

    fn complete_css_capacity_fixture(sheet: Arc<css::Stylesheet>) -> Arc<css::Stylesheet> {
        let state = Arc::new(CssParseState::new());
        // Deliberately unregistered: exercise completion without global cache races.
        let mut owner = CssParseOwner {
            key: "owner-rule-capacity-fixture".into(), state: state.clone(), completed: false,
        };
        owner.complete(sheet, false);
        assert!(owner.completed);
        let result = state.result.lock().unwrap().clone().unwrap();
        result
    }

    fn css_capacity_fixture(capacity: usize) -> css::Stylesheet {
        let mut sheet = css::Stylesheet::default();
        sheet.parse_and_add_author("@layer first, second; @layer first { .a { color:red } } .b { color:blue !important }");
        let mut rules = Vec::with_capacity(capacity.max(sheet.rules.len()));
        rules.append(&mut sheet.rules);
        sheet.rules = rules;
        sheet
    }

    #[test]
    fn css_owner_completion_compacts_unique_rules_without_changing_contents() {
        let sheet = Arc::new(css_capacity_fixture(4096));
        let identity = Arc::as_ptr(&sheet);
        let before = format!("{sheet:?}");
        let before_bytes = stylesheet_cache_bytes(&sheet);
        let before_capacity = sheet.rules.capacity();
        // Inner allocations must move with the rules, not be cloned or reparsed.
        let selector_storage: Vec<_> = sheet.rules.iter().map(|rule| rule.original_selector.as_ptr()).collect();
        let key = "owner-rule-capacity-unique-publication";
        let state = Arc::new(CssParseState::new());
        assert!(CSS_PARSE_IN_FLIGHT.lock().unwrap().insert(key.into(), state.clone()).is_none());
        let mut owner = CssParseOwner { key: key.into(), state: state.clone(), completed: false };
        owner.complete(sheet, false);
        let completed = state.result.lock().unwrap().clone().unwrap();
        {
            let mut cache = PARSED_CSS_CACHE.lock().unwrap();
            let (cached, charged, _) = cache.entries.get(key).expect("owner admitted compacted sheet");
            assert!(Arc::ptr_eq(cached, &completed));
            assert_eq!(*charged, stylesheet_cache_bytes(&completed) + key.len());
            let (_, charged, _) = cache.entries.remove(key).unwrap();
            cache.bytes -= charged;
        }
        assert!(!CSS_PARSE_IN_FLIGHT.lock().unwrap().contains_key(key));
        assert_eq!(Arc::as_ptr(&completed), identity);
        assert_eq!(format!("{completed:?}"), before);
        assert!(completed.rules.capacity() < before_capacity);
        assert_eq!(completed.rules.iter().map(|rule| rule.original_selector.as_ptr()).collect::<Vec<_>>(), selector_storage);
        assert_eq!(before_bytes - stylesheet_cache_bytes(&completed),
            (before_capacity - completed.rules.capacity()) * std::mem::size_of::<css::CssRule>());
    }

    #[test]
    fn css_owner_completion_preserves_shared_and_weak_rule_storage() {
        for weak_only in [false, true] {
            let sheet = Arc::new(css_capacity_fixture(4096));
            let identity = Arc::as_ptr(&sheet);
            let rules = sheet.rules.as_ptr();
            let capacity = sheet.rules.capacity();
            let bytes = stylesheet_cache_bytes(&sheet);
            let before = format!("{sheet:?}");
            let weak = weak_only.then(|| Arc::downgrade(&sheet));
            let shared = (!weak_only).then(|| sheet.clone());
            let completed = complete_css_capacity_fixture(sheet);
            assert_eq!(Arc::as_ptr(&completed), identity);
            assert_eq!(completed.rules.as_ptr(), rules);
            assert_eq!(completed.rules.capacity(), capacity);
            assert_eq!(stylesheet_cache_bytes(&completed), bytes);
            assert_eq!(format!("{completed:?}"), before);
            if let Some(weak) = weak { assert!(Arc::ptr_eq(&weak.upgrade().unwrap(), &completed)); }
            if let Some(shared) = shared { assert!(Arc::ptr_eq(&shared, &completed)); }
        }
    }

    #[test]
    fn css_owner_completion_rule_slack_admission_stays_byte_bounded() {
        let key = "compacted-rules";
        let capacity = PARSED_CSS_CACHE_MAX_BYTES / std::mem::size_of::<css::CssRule>() + 1;
        let sheet = Arc::new(css_capacity_fixture(capacity));
        let old_bytes = stylesheet_cache_bytes(&sheet) + key.len();
        assert!(old_bytes > PARSED_CSS_CACHE_MAX_BYTES);
        let mut cache = ParsedCssCache::new();
        let filler = Arc::new(css::Stylesheet::default());
        cache.insert("resident".into(), filler.clone(), 1);
        // Shared oversized input remains untouched and cannot evict a resident.
        let shared = complete_css_capacity_fixture(sheet.clone());
        assert!(Arc::ptr_eq(&shared, &sheet));
        assert_eq!(stylesheet_cache_bytes(&shared) + key.len(), old_bytes);
        cache.insert(key.into(), shared.clone(), old_bytes);
        assert_eq!(cache.bytes, 1);
        assert!(cache.get(key).is_none());
        assert!(Arc::ptr_eq(&cache.get("resident").unwrap(), &filler));
        drop(shared);
        let compacted = complete_css_capacity_fixture(sheet);
        let bytes = stylesheet_cache_bytes(&compacted) + key.len();
        assert!(bytes < PARSED_CSS_CACHE_MAX_BYTES);
        cache.insert("resident".into(), filler.clone(), PARSED_CSS_CACHE_MAX_BYTES - bytes);
        cache.insert(key.into(), compacted.clone(), bytes);
        assert_eq!(cache.bytes, PARSED_CSS_CACHE_MAX_BYTES);
        assert_eq!(cache.entries.len(), 2);
        assert!(Arc::ptr_eq(&cache.get(key).unwrap(), &compacted));
        cache.insert("next".into(), filler, 1);
        assert!(cache.get("resident").is_none());
        assert!(Arc::ptr_eq(&cache.get(key).unwrap(), &compacted));
        assert_eq!(cache.bytes, bytes + 1);
        assert!(cache.bytes <= PARSED_CSS_CACHE_MAX_BYTES);
    }

    #[test]
    fn parsed_inline_css_keys_include_contents_and_base_url() {
        let text = ":root { --asset: url(icon.png); --tone: red } .x { color: var(--tone) }";
        let first = parsed_inline_stylesheet(text, "https://inline-cache.test/a/style.css");
        let changed = parsed_inline_stylesheet(&text.replace("red", "blue"), "https://inline-cache.test/a/style.css");
        let other_base = parsed_inline_stylesheet(text, "https://inline-cache.test/b/style.css");
        assert_eq!(first.variables["--tone"], "red");
        assert_eq!(changed.variables["--tone"], "blue");
        assert!(first.variables["--asset"].contains("/a/icon.png"));
        assert!(other_base.variables["--asset"].contains("/b/icon.png"));
        assert!(!Arc::ptr_eq(&first, &changed));
        assert!(!Arc::ptr_eq(&first, &other_base));
    }

    #[test]
    fn invalidated_in_flight_css_cannot_overwrite_changed_contents() {
        let key = "invalidated-in-flight-css".to_string();
        let url = "https://invalidation.test/style.css".to_string();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let loader: StylesheetLoader = Arc::new(move |_| {
            started_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            Ok(".old { color: red }".into())
        });
        std::thread::scope(|scope| {
            let old = scope.spawn(|| load_stylesheet_cached(key.clone(), url.clone(), String::new(), loader, None, true, |_| {}));
            started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            invalidate_parsed_stylesheet(&key);
            let changed = load_stylesheet_cached(key.clone(), url.clone(), String::new(), Arc::new(|_| Ok(".new { color: blue }".into())), None, true, |_| {});
            assert_eq!(changed.sheet.rules[0].original_selector, ".new");
            release_tx.send(()).unwrap();
            old.join().unwrap();
        });
        let cached = PARSED_CSS_CACHE.lock().unwrap().get(&key).unwrap();
        assert_eq!(cached.rules[0].original_selector, ".new");
    }

    #[test]
    #[ignore = "manual CSS parse/cache timing; run with --ignored --nocapture"]
    fn benchmark_css_parse_and_same_site_reuse() {
        let mut text = String::from("@layer base, theme; :root { --tone: red }");
        for index in 0..2000 {
            text.push_str(&format!("@layer theme {{ .item-{index}, .item-{index}:hover, .item-{index}::before {{ color: var(--tone); padding: 4px; background-image: url(icon.png) }} }}"));
        }
        let base = "https://css-benchmark.test/assets/shared.css";
        let started = std::time::Instant::now();
        for _ in 0..5 {
            let mut sheet = css::Stylesheet::default();
            sheet.parse_and_add_with_base(std::hint::black_box(&text), base);
            std::hint::black_box(sheet);
        }
        let parse = started.elapsed();
        let key = "benchmark-css-same-site-reuse".to_string();
        load_stylesheet_cached(key.clone(), base.into(), String::new(), Arc::new(move |_| Ok(text.clone())), None, true, |_| {});
        let started = std::time::Instant::now();
        for _ in 0..1000 {
            let cached = PARSED_CSS_CACHE.lock().unwrap().get(&key).expect("benchmark sheet cached");
            std::hint::black_box(cached);
        }
        let shared = started.elapsed();
        let started = std::time::Instant::now();
        for _ in 0..5 {
            let loaded = load_stylesheet_cached(key.clone(), base.into(), String::new(), Arc::new(|_| panic!("warm cache fetched again")), None, true, |_| {});
            std::hint::black_box(loaded.sheet);
        }
        eprintln!("CSS benchmark: 5 cold parses={parse:?}; 1000 shared lookups={shared:?}; 5 warm worker loads={:?}", started.elapsed());
    }

    #[test]
    #[ignore = "local-file CSS cache admission probe; set WEBCORE_CSS_CACHE_PROBE_PATH; run alone"]
    fn local_css_cache_admission_size_and_exact_shared_lookup() {
        let path = std::env::var("WEBCORE_CSS_CACHE_PROBE_PATH").expect("set local CSS path");
        let url = std::env::var("WEBCORE_CSS_CACHE_PROBE_URL")
            .unwrap_or_else(|_| "https://local-css-probe.invalid/style.css".into());
        let media = std::env::var("WEBCORE_CSS_CACHE_PROBE_MEDIA").unwrap_or_default();
        let source = Arc::new(std::fs::read_to_string(&path).expect("read local UTF-8 CSS"));
        let source_bytes = source.len();
        // This is a single local source measurement. Never fetch an import or
        // let a failed import publish a partial sheet as a successful probe.
        let clean = css::parser::strip_css_comments(&source);
        assert!(!complete_css_units(&clean).iter().any(|unit| css_import_target(unit).is_some()),
            "probe requires an import-free local stylesheet");
        let key = stylesheet_loader_cache_key(&url, &media);
        let (identity, parse_media) = stylesheet_loader_identity(key.clone(), &url, &media);
        assert_eq!(identity, key);
        assert_eq!(stylesheet_loader_cache_key(&url, ""), stylesheet_loader_cache_key(&url, " AlL "));
        invalidate_parsed_stylesheet(&key);
        let before = parsed_css_cache_stats();
        let state = Arc::new(CssParseState::new());
        assert!(CSS_PARSE_IN_FLIGHT.lock().unwrap().insert(key.clone(), state.clone()).is_none());
        let owner = CssParseOwner { key: key.clone(), state: state.clone(), completed: false };
        let stream_source = source.clone();
        let stream_url = url.clone();
        let stream: StreamingStylesheetLoader = Arc::new(move |requested, emit| {
            assert_eq!(requested, stream_url, "no imports or network allowed");
            let mut offset = 0;
            while offset < stream_source.len() {
                let mut end = (offset + ASYNC_CSS_CHUNK_BYTES).min(stream_source.len());
                while !stream_source.is_char_boundary(end) { end -= 1; }
                emit(&stream_source[offset..end]);
                offset = end;
            }
            Ok(())
        });
        let forbidden: StylesheetLoader = Arc::new(|requested|
            panic!("local probe must not fetch or use full-source fallback: {requested}"));
        let loaded = load_stylesheet_registered(url.clone(), parse_media, forbidden,
            Some(stream), Some(owner), |_| {});
        assert_eq!(loaded.text_len, source_bytes);
        let sheet = state.result.lock().unwrap().clone().expect("canonical owner completed");
        assert!(stylesheet_has_content(&sheet), "empty source does not exercise cache admission");
        let sheet_bytes = stylesheet_cache_bytes(&sheet);
        let charged_bytes = sheet_bytes.saturating_add(key.len());
        let after = parsed_css_cache_stats();
        let lookup = cached_parsed_stylesheet_shared(&key);
        let shared_hit = lookup.as_ref().is_some_and(|cached| Arc::ptr_eq(cached, &sheet));
        let mut isolated = ParsedCssCache::new();
        isolated.insert(key.clone(), sheet.clone(), charged_bytes);
        let isolated_hit = isolated.get(&key).is_some_and(|cached| Arc::ptr_eq(&cached, &sheet));
        let oversized = charged_bytes > PARSED_CSS_CACHE_MAX_BYTES;
        assert_eq!(isolated_hit, !oversized);
        assert_eq!(shared_hit, !oversized, "run this global cache probe alone");
        let selector_len: usize = sheet.rules.iter().map(|rule| rule.selectors.len()).sum();
        let selector_capacity: usize = sheet.rules.iter().map(|rule| rule.selectors.capacity()).sum();
        let compiled_len: usize = sheet.rules.iter().map(|rule|
            rule.compiled_decls.len() + rule.compiled_important.len()).sum();
        let compiled_capacity: usize = sheet.rules.iter().map(|rule|
            rule.compiled_decls.capacity() + rule.compiled_important.capacity()).sum();
        eprintln!("LOCAL_CSS_CACHE_PROBE {}", serde_json::json!({
            "path": path, "url": url, "media": media, "key": key,
            "mode": "registered-stream-16KiB", "source_bytes": source_bytes,
            "sizeof_css_rule": std::mem::size_of::<css::CssRule>(),
            "sizeof_css_value": std::mem::size_of::<types::CssValue>(),
            "sizeof_css_selector": std::mem::size_of::<css::CssSelector>(),
            "sizeof_compiled_entry": std::mem::size_of::<(css::properties::PropertyId, types::CssValue)>(),
            "rules_len": sheet.rules.len(), "rules_capacity": sheet.rules.capacity(),
            "selector_len": selector_len, "selector_capacity": selector_capacity,
            "compiled_len": compiled_len, "compiled_capacity": compiled_capacity,
            "font_faces_len": sheet.font_faces.len(), "font_faces_capacity": sheet.font_faces.capacity(),
            "charged_sheet_bytes": sheet_bytes, "charged_key_bytes": key.len(),
            "charged_total_bytes": charged_bytes, "cache_limit_bytes": PARSED_CSS_CACHE_MAX_BYTES,
            "oversized": oversized, "isolated_shared_hit": isolated_hit,
            "global_exact_shared_hit": shared_hit,
            "global_before_entries": before.entries, "global_before_bytes": before.bytes,
            "global_after_entries": after.entries, "global_after_bytes": after.bytes,
            "stream_fragments": loaded.emitted_fragments
        }));
        if shared_hit {
            let never_fetch: StylesheetLoader = Arc::new(|_| panic!("warm lookup fetched CSS"));
            let never_stream: StreamingStylesheetLoader = Arc::new(|_, _| panic!("warm lookup streamed CSS"));
            let warm = load_stylesheet_cached(key.clone(), url, media, never_fetch,
                Some(never_stream), true, |_| panic!("warm lookup emitted a fragment"));
            assert_eq!(warm.text_len, 0);
            assert_eq!(warm.emitted_fragments, 0);
            assert_eq!(warm.sheet.rules.len(), sheet.rules.len());
            assert!(Arc::ptr_eq(&cached_parsed_stylesheet_shared(&key).unwrap(), &sheet));
        }
        invalidate_parsed_stylesheet(&key);
    }

    #[test]
    fn decoded_image_is_shared_across_page_requests() {
        let url = "https://example.test/history-shared-image.png";
        let first_loader = |_url: &str| {
            Ok(html::DecodedImage::Raster(
                Arc::new(vec![255, 0, 0, 255]),
                1,
                1,
            ))
        };
        let first = cached_decoded_image_result(url, Some(&first_loader)).unwrap();
        let second_loader = |_url: &str| -> Result<html::DecodedImage, String> {
            panic!("decoded image was loaded again")
        };
        let second = cached_decoded_image_result(url, Some(&second_loader)).unwrap();
        let (
            html::DecodedImage::Raster(first_pixels, _, _),
            html::DecodedImage::Raster(second_pixels, _, _),
        ) = (first, second)
        else {
            panic!("expected cached raster images")
        };
        assert!(Arc::ptr_eq(&first_pixels, &second_pixels));
    }

    #[test]
    fn concurrent_streamed_stylesheet_is_parsed_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let key = "concurrent-streamed-stylesheet".to_string();
        let url = "https://example.test/shared.css".to_string();
        let fallback: StylesheetLoader = Arc::new(|_| panic!("unexpected fallback fetch"));
        let stream: StreamingStylesheetLoader = {
            let calls = calls.clone();
            let started = started.clone();
            let release = release.clone();
            Arc::new(move |_, emit| {
                calls.fetch_add(1, Ordering::SeqCst);
                started.wait();
                release.wait();
                emit(".shared { color: red }");
                Ok(())
            })
        };
        std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                load_stylesheet_cached(
                    key.clone(),
                    url.clone(),
                    String::new(),
                    fallback.clone(),
                    Some(stream.clone()),
                    true,
                    |_| {},
                )
            });
            started.wait();
            let second = scope.spawn(|| {
                load_stylesheet_cached(
                    key.clone(),
                    url.clone(),
                    String::new(),
                    fallback.clone(),
                    Some(stream.clone()),
                    true,
                    |_| {},
                )
            });
            release.wait();
            assert_eq!(first.join().unwrap().sheet.rules.len(), 1);
            assert_eq!(second.join().unwrap().sheet.rules.len(), 1);
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn parsed_external_stylesheet_is_reused_across_document_loads() {
        let key = "test-parsed-css-revisit\nhttps://example.test/shared.css".to_string();
        let url = "https://example.test/shared.css".to_string();
        let loader: StylesheetLoader = Arc::new(|_| Ok(".shared { color: red }".into()));
        let first = load_stylesheet_cached(
            key.clone(),
            url.clone(),
            String::new(),
            loader,
            None,
            true,
            |_| {},
        );
        assert_eq!(first.sheet.rules.len(), 1);

        let never_fetch: StylesheetLoader = Arc::new(|_| panic!("cached CSS was fetched again"));
        let never_stream: StreamingStylesheetLoader =
            Arc::new(|_, _| panic!("cached CSS was streamed again"));
        let second = load_stylesheet_cached(
            key,
            url,
            String::new(),
            never_fetch,
            Some(never_stream),
            true,
            |_| {},
        );
        assert_eq!(second.sheet.rules.len(), 1);
        assert_eq!(second.text_len, 0);
        assert_eq!(second.emitted_fragments, 0);
    }

    #[test]
    fn cached_stylesheet_wake_observes_completion_and_ready_payload_together() {
        use std::sync::atomic::Ordering;
        let key = "cached-css-completion-before-wake".to_string();
        let url = "https://cached-css-wake.test/shared.css".to_string();
        load_stylesheet_cached(key.clone(), url.clone(), String::new(),
            Arc::new(|_| Ok(".ready{color:red}".into())), None, true, |_| {});
        let (legacy_sender, _legacy_receiver) = std::sync::mpsc::sync_channel(0);
        let publication = css::publication::StylesheetPublication::new(legacy_sender);
        let (observed_sender, observed_receiver) = std::sync::mpsc::channel();
        let notifications = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wake: StylesheetWake = {
            let publication = publication.clone();
            let url = url.clone();
            let notifications = notifications.clone();
            Arc::new(move || {
                notifications.fetch_add(1, Ordering::SeqCst);
                let ready = publication.take_ready();
                let complete = publication.is_complete(37, &url);
                let rules = ready.iter().flat_map(|update| &update.sheet.rules)
                    .map(|rule| rule.original_selector.clone()).collect::<Vec<_>>();
                let _ = observed_sender.send((complete, rules));
            })
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let scheduled = schedule_stylesheet_cached_with_ready_bytes_and_wake(
                key.clone(), url.clone(), String::new(),
                Arc::new(|_| panic!("cached stylesheet must not fetch")), None,
                Some((37, publication.clone().into())), None, Some(wake.clone()));
            if scheduled != StylesheetSchedule::Contended {
                assert_eq!(scheduled, StylesheetSchedule::Queued);
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let (complete, rules) = observed_receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(complete, "the synchronous UI wake must see completion even after draining CSS");
        assert_eq!(rules, [".ready"]);
        assert!(publication.is_complete(37, &url));
        assert!(!publication.has_ready());
        assert_eq!(notifications.load(Ordering::SeqCst), 1);
        assert!(observed_receiver.try_recv().is_err());
    }

    #[test]
    fn cached_linked_css_bypasses_fetch_queue_on_navigation() {
        let url = "https://ready-css-navigation.test/shared.css";
        load_stylesheet_cached(format!("{url}\n"), url.into(), String::new(),
            Arc::new(|_| Ok(".ready { color: red }".into())), None, true, |_| {});
        let queued = CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get());
        for page in ["first", "second"] {
            let mut doc = load_html_reusing_with_resource_loaders_and_wait(
                "<link rel=stylesheet href=shared.css><div class=ready>Ready</div>",
                &format!("https://ready-css-navigation.test/{page}"), 400.0, 240.0,
                types::ComponentRegistry::default(), None,
                Some(Arc::new(|_| panic!("ready CSS must not fetch"))),
                Some(Arc::new(|_, _| panic!("ready CSS must not stream"))),
                None, false, std::time::Duration::ZERO,
            );
            doc.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO);
            assert!(doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".ready"));
            assert_eq!(CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get()), queued,
                "a parsed cache hit must never queue behind downloading sheets");
        }
    }

    #[test]
    fn streamed_data_url_background_rule_is_preserved() {
        let css = r#".bg-\[url\(\'data\:image\/svg\+xml\;base64\2c AAA\'\)\]{color:red}.loader{background-image:url("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=");background-size:12rem}.disabled{opacity:.4}"#.to_string();
        let escaped_semicolon = css.find("\\;").expect("escaped selector semicolon");
        let mut partial = CssStreamBuffer::default();
        assert!(partial.push(&css[..escaped_semicolon + 2]).is_none());
        let mut expected = css::Stylesheet::default();
        expected.parse_and_add_with_base(&css, "https://example.test/main.css");
        let streaming_loader: StreamingStylesheetLoader = Arc::new(move |_, emit| {
            let mut start = 0;
            while start < css.len() {
                let mut end = (start + 4096).min(css.len());
                while !css.is_char_boundary(end) {
                    end -= 1;
                }
                emit(&css[start..end]);
                start = end;
            }
            Ok(())
        });
        let loader: StylesheetLoader = Arc::new(|_| Err("not expected".into()));
        let result = load_stylesheet_cached(
            "test-streamed-data-url-background".into(),
            "https://example.test/main.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |_| {},
        );
        let expected_selectors: Vec<_> = expected
            .rules
            .iter()
            .map(|rule| rule.original_selector.as_str())
            .collect();
        let actual_selectors: Vec<_> = result
            .sheet
            .rules
            .iter()
            .map(|rule| rule.original_selector.as_str())
            .collect();
        assert_eq!(actual_selectors, expected_selectors);
        assert!(actual_selectors.contains(&".loader"));
    }

    #[test]
    fn css_stream_bad_strings_recover_without_waiting_for_eof() {
        for newline in ["\n", "\r", "\r\n", "\x0c"] {
            let source = format!(".bad{{content:'broken{newline};color:green}}.next{{color:blue}}");
            for split in 0..=source.len() {
                let mut stream = CssStreamBuffer::default();
                let mut completed = String::new();
                for chunk in [&source[..split], &source[split..]] {
                    if let Some(css) = stream.push(chunk) {
                        completed.push_str(&css);
                    }
                }
                assert!(stream.text.is_empty(), "{newline:?}, split={split}");
                let rules = css::parse_stylesheet(&completed).unwrap();
                assert_eq!(rules.len(), 2, "{newline:?}, split={split}");
                assert!(!rules[0].declarations.contains_key("content"));
                assert_eq!(
                    rules[0].declarations.get("color").map(String::as_str),
                    Some("green")
                );
                assert_eq!(
                    rules[1].declarations.get("color").map(String::as_str),
                    Some("blue")
                );
            }
        }
        let mut stream = CssStreamBuffer::default();
        assert!(stream.push(".a{content:'a\\\n").is_none());
        assert!(!stream.scanner.is_top_level());
        assert!(stream.push("b';color:red}").is_some());
        for escape in ["\\61\n", "\\000061\n", "\\61\r\n", "\\61\x0c", "\\61 "] {
            let source = format!(".a{{content:'{escape}b';color:red}}.next{{color:blue}}");
            for split in 0..=source.len() {
                let mut stream = CssStreamBuffer::default();
                let mut complete = String::new();
                for chunk in [&source[..split], &source[split..]] {
                    if let Some(css) = stream.push(chunk) {
                        complete.push_str(&css);
                    }
                }
                assert!(stream.text.is_empty(), "escape={escape:?}, split={split}");
                let rules = css::parse_stylesheet(&complete).unwrap();
                assert_eq!(rules.len(), 2);
                assert!(rules[0].declarations.contains_key("content"));
            }
        }
    }

    #[test]
    fn css_stream_filters_code_points_before_scanning_rule_boundaries() {
        let source = ".a\r\n{content:'é\0z';\x0c--x:'a\\\rb'}\r\n.next{color:red}";
        let expected = ".a\n{content:'é\u{fffd}z';\n--x:'a\\\nb'}\n.next{color:red}";
        for split in source.char_indices().map(|(i, _)| i).chain([source.len()]) {
            let mut stream = CssStreamBuffer::default();
            let mut drained = String::new();
            for chunk in [&source[..split], "", &source[split..]] {
                if let Some(complete) = stream.push(chunk) {
                    drained.push_str(&complete);
                }
            }
            drained.push_str(&stream.text);
            assert_eq!(drained, expected, "split={split}");
        }
        let mut stream = CssStreamBuffer::default();
        let complete = stream.push(".a\r{color:red}").unwrap();
        assert_eq!(complete, ".a\n{color:red}");
    }

    #[test]
    fn css_stream_boundary_survives_chunked_comments_strings_and_escapes() {
        let css = r#"/* a } */ .a\;b { content: "} ;"; background: url("data:image/svg+xml;utf8,<svg></svg>") } /* split */ .next { color: red }"#;
        let mut stream = CssStreamBuffer::default();
        let mut drained = String::new();
        for chunk in css.as_bytes().chunks(1) {
            if let Some(complete) = stream.push(std::str::from_utf8(chunk).unwrap()) {
                drained.push_str(&complete);
            }
        }
        drained.push_str(&stream.text);
        assert_eq!(drained, css);
        assert!(stream.text.is_empty());
        assert_eq!(stream.scanner.offset, 0);
    }

    #[test]
    fn css_stream_scans_only_new_bytes_of_an_unfinished_rule() {
        let mut stream = CssStreamBuffer::default();
        assert!(stream.push(".large { content: '").is_none());
        for _ in 0..4096 {
            assert!(stream.push("x").is_none());
            assert_eq!(stream.scanner.offset, stream.text.len());
        }
        let complete = stream.push("'; color: red }").unwrap();
        assert!(complete.starts_with(".large { content: '"));
        assert!(complete.ends_with("'; color: red }"));
        assert!(stream.text.is_empty());
    }

    #[test]
    fn css_stream_urls_and_component_blocks_preserve_complete_units() {
        for source in [
            r#"@import url(a{;b);.a{--x:url(a};{b);color:red}.b{color:blue}"#,
            r#".a{--x:url(a"};{b);color:red}.b{color:blue}"#,
            r#".a{--x:u\72l(a\);{b);color:red}.b{color:blue}"#,
            r#".a{--x:fn({a;b},[c;d]);color:red}.b{color:blue}"#,
        ] {
            let expected = complete_css_units(source);
            assert_eq!(expected.len(), if source.starts_with('@') { 3 } else { 2 });
            for split in 0..=source.len() {
                let mut stream = CssStreamBuffer::default();
                let mut units = Vec::new();
                for chunk in [&source[..split], &source[split..]] {
                    if let Some(complete) = stream.push(chunk) {
                        units.extend(complete_css_units(&complete).into_iter().map(str::to_owned));
                    }
                }
                assert!(stream.text.is_empty(), "source={source:?}, split={split}");
                assert_eq!(units, expected, "source={source:?}, split={split}");
            }
        }
    }

    #[test]
    fn css_stream_eof_recovers_the_tail_only_after_loading_finishes() {
        for source in [
            ".a{color:green;width:12px",
            "@media all{.a{color:green;width:12px",
            "@supports (display:block){.a{color:green;width:12px",
        ] {
            for split in 0..=source.len() {
                let mut stream = CssStreamBuffer::default();
                assert!(stream.push(&source[..split]).is_none());
                assert!(stream.push(&source[split..]).is_none());
                let mut published = Vec::new();
                stream_stylesheet_fragments(
                    &stream.text,
                    "https://example.test/style.css",
                    &css::MediaConditions::default(),
                    |sheet| published.push(sheet),
                );
                assert_eq!(published.len(), 1, "source={source}, split={split}");
                assert_eq!(published[0].rules.len(), 1);
                assert_eq!(
                    published[0].rules[0]
                        .declarations
                        .get("color")
                        .map(String::as_str),
                    Some("green")
                );
            }
        }
    }

    #[test]
    fn imported_css_precedes_parent_and_resolves_its_own_font_urls() {
        let loader: StylesheetLoader = Arc::new(|url| {
            match url {
            "https://site.test/base.css" => Ok(
                "@import url('fonts/fonts.css'); .title { color: blue }".into(),
            ),
            "https://site.test/fonts/fonts.css" => Ok(
                "@import '../base.css'; @font-face { font-family: Demo; src: url('demo.woff2') } .title { color: red }".into(),
            ),
            _ => Err(format!("unexpected URL: {url}")),
        }
        });
        let result = load_stylesheet_cached(
            "test-import-order".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            None,
            false,
            |_| {},
        );
        assert_eq!(result.sheet.rules.len(), 2);
        assert!(
            result.sheet.rules[0]
                .declarations
                .iter()
                .any(|decl| decl.1 == "red")
        );
        assert!(
            result.sheet.rules[1]
                .declarations
                .iter()
                .any(|decl| decl.1 == "blue")
        );
        assert!(
            result.sheet.font_faces[0]
                .src
                .contains("https://site.test/fonts/demo.woff2")
        );
    }

    #[test]
    fn quoted_import_without_whitespace_precedes_parent_rule() {
        assert_eq!(
            css_import_target("@import\"theme.css\";"),
            Some(CssImportTarget {
                url: "theme.css".to_string(),
                media: "",
                layer: None,
                supports: None,
            })
        );
        assert!(css_import_target("@importurl(theme.css);").is_none());
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/base.css" => {
                Ok("@import\"theme.css\"; .title { color: blue }".into())
            }
            "https://site.test/theme.css" => Ok(".title { color: red }".into()),
            _ => Err(format!("unexpected URL: {url}")),
        });
        let result = load_stylesheet_cached(
            "test-adjacent-import".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            None,
            false,
            |_| {},
        );
        assert_eq!(result.sheet.rules.len(), 2);
        assert_eq!(
            result.sheet.rules[0]
                .declarations
                .get("color")
                .map(String::as_str),
            Some("red")
        );
        assert_eq!(
            result.sheet.rules[1]
                .declarations
                .get("color")
                .map(String::as_str),
            Some("blue")
        );
    }

    #[test]
    fn css_import_urls_decode_escapes_and_reject_bad_url_tokens() {
        assert_eq!(
            css_import_target(r#"@import "th\65 me.css";"#).unwrap().url,
            "theme.css"
        );
        assert_eq!(
            css_import_target(r#"@import url(a\)b.css);"#).unwrap().url,
            "a)b.css"
        );
        assert_eq!(
            css_import_target(r#"@import url("a\"b.css");"#)
                .unwrap()
                .url,
            "a\"b.css"
        );
        for invalid in [
            "@import theme.css;",
            "@import url(foo bar);",
            "@import url(foo(bar));",
            "@import url(\"unterminated);",
            "@import \"unterminated;",
        ] {
            assert!(css_import_target(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn escaped_import_fetches_decoded_url_before_parent_rule() {
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/base.css" => {
                Ok(r#"@import "th\65 me.css"; .title { color: blue }"#.into())
            }
            "https://site.test/theme.css" => Ok(".title { color: red }".into()),
            _ => Err(format!("unexpected URL: {url}")),
        });
        let result = load_stylesheet_cached(
            "test-escaped-import".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            None,
            false,
            |_| {},
        );
        assert_eq!(result.sheet.rules.len(), 2);
        let colors: Vec<_> = result
            .sheet
            .rules
            .iter()
            .map(|rule| rule.declarations.get("color").map(String::as_str))
            .collect();
        assert_eq!(colors, [Some("red"), Some("blue")]);
    }

    #[test]
    fn conditional_import_skips_false_supports_without_fetching() {
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/base.css" => Ok(concat!(
                "@import 'skip.css' supports(display: invented-value);",
                "@import 'use.css' supports(display: grid);",
                ".title { color: blue }"
            )
            .into()),
            "https://site.test/use.css" => Ok(".title { color: red }".into()),
            _ => panic!("unexpected import fetch: {url}"),
        });
        let result = load_stylesheet_cached(
            "test-conditional-import".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            None,
            false,
            |_| {},
        );
        assert_eq!(result.sheet.rules.len(), 2);
        assert_eq!(
            result.sheet.rules[0]
                .declarations
                .get("color")
                .map(String::as_str),
            Some("red")
        );
        assert_eq!(
            result.sheet.rules[1]
                .declarations
                .get("color")
                .map(String::as_str),
            Some("blue")
        );
    }

    #[test]
    fn import_supports_sees_earlier_supports_condition_rules() {
        // css-conditional-5 §8: `@supports-condition` may precede `@import`,
        // and `supports(--name)` then tests the named condition.
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/base.css" => Ok(concat!(
                "@supports-condition --grid { display: grid; gap: 1px }",
                "@supports-condition --bogus { display: invented-value }",
                "@import 'skip.css' supports(--bogus);",
                "@import 'skip.css' supports(--undefined);",
                "@import 'use.css' supports(--grid);",
                "@supports (--grid) { .title { background-color: green } }",
                "@supports (--bogus) { .title { background-color: red } }",
                ".title { color: blue }"
            )
            .into()),
            "https://site.test/use.css" => Ok(".title { color: red }".into()),
            _ => panic!("unexpected import fetch: {url}"),
        });
        let result = load_stylesheet_cached(
            "test-supports-condition-import".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            None,
            false,
            |_| {},
        );
        let decls: Vec<_> = result.sheet.rules.iter()
            .map(|rule| (rule.declarations.get("color").cloned(), rule.declarations.get("background-color").cloned()))
            .collect();
        assert_eq!(decls, [
            (Some("red".to_owned()), None),
            (None, Some("green".to_owned())),
            (Some("blue".to_owned()), None),
        ]);
    }

    #[test]
    fn imported_media_list_stays_bounded_by_the_link_media() {
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/base.css" => Ok("@import 'theme.css' screen, print;".into()),
            "https://site.test/theme.css" => Ok(".title { color: red }".into()),
            _ => Err(format!("unexpected URL: {url}")),
        });
        let result = load_stylesheet_cached(
            "test-import-media-conjunction".into(),
            "https://site.test/base.css".into(),
            "print".into(),
            loader,
            None,
            false,
            |_| {},
        );
        assert_eq!(result.sheet.rules.len(), 1);
        assert!(!result.sheet.rules[0].media_condition.matches(900.0, 600.0));
    }

    #[test]
    fn imported_layer_scopes_rules_and_nested_layers_in_source_order() {
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/base.css" => Ok(concat!(
                "@import 'theme.css' supports(display: grid) layer(theme);",
                "@layer override { .title { color: blue } @view-transition { navigation: auto } }"
            )
            .into()),
            "https://site.test/theme.css" => Ok(concat!(
                ".title { color: red } @view-transition { navigation: none }",
                "@layer accent { .title { color: green } @view-transition { navigation: none } }"
            )
            .into()),
            _ => panic!("unexpected import fetch: {url}"),
        });
        let result = load_stylesheet_cached(
            "test-layered-import".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            None,
            false,
            |_| {},
        );
        assert_eq!(
            result.sheet.layer_order,
            ["theme", "theme.accent", "override"]
        );
        assert_eq!(
            result
                .sheet
                .rules
                .iter()
                .map(|rule| rule.layer.as_str())
                .collect::<Vec<_>>(),
            ["theme", "theme.accent", "override"]
        );
        assert_eq!(
            result.sheet.view_transition_rules.iter().map(|rule| rule.layer.as_str()).collect::<Vec<_>>(),
            ["theme", "theme.accent", "override"]
        );
        assert_eq!(
            css_import_target("@import 'x.css' layer(foo) supports(display: grid); ")
                .unwrap()
                .layer,
            Some(Some("foo"))
        );
    }

    #[test]
    fn imported_layer_media_condition_controls_layer_order() {
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/base.css" => Ok(concat!(
                "@import 'layout.css' layer(layout) (min-width: 700px);",
                "@layer theme, layout;",
                "@layer theme { .title { color: blue } }"
            )
            .into()),
            "https://site.test/layout.css" => Ok(".title { color: green }".into()),
            _ => panic!("unexpected import fetch: {url}"),
        });
        let mut sheet = load_stylesheet_cached(
            "test-conditional-layered-import".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            None,
            false,
            |_| {},
        )
        .sheet;
        for (width, first) in [(600.0, "theme"), (800.0, "layout"), (600.0, "theme")] {
            sheet.set_layer_viewport(width, 600.0);
            sheet.rebuild_index();
            assert_eq!(sheet.layer_rank(first), 0, "{width}");
        }
    }

    #[test]
    fn streamed_layer_declaration_is_not_dropped_as_empty_css() {
        let loader: StylesheetLoader = Arc::new(|_| panic!("streaming fetch should be used"));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(|_, emit| {
            emit("@layer first, second;");
            Ok(())
        });
        let mut emitted = Vec::new();
        let result = load_stylesheet_cached(
            "test-layer-only-stream".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |fragment| emitted.extend(fragment.layer_order),
        );
        assert_eq!(result.emitted_fragments, 1);
        assert_eq!(result.sheet.layer_order, ["first", "second"]);
        assert_eq!(emitted, ["first", "second"]);
    }

    #[test]
    fn streamed_css_import_is_emitted_before_parent_rule() {
        let parent = "@import 'https://site.test/theme.css'; .title { color: blue }";
        let loader: StylesheetLoader = Arc::new(move |url| match url {
            "https://site.test/theme.css" => Ok(".title { color: red }".into()),
            _ => Err(format!("unexpected URL: {url}")),
        });
        let streaming_loader: StreamingStylesheetLoader = Arc::new(move |url, emit| {
            match url {
                "https://site.test/base.css" => {
                    for chunk in parent.as_bytes().chunks(9) {
                        emit(std::str::from_utf8(chunk).unwrap());
                    }
                }
                "https://site.test/theme.css" => emit(".title { color: red }"),
                _ => return Err(format!("unexpected URL: {url}")),
            }
            Ok(())
        });
        let mut seen = Vec::new();
        let result = load_stylesheet_cached(
            "test-streamed-import-order".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |sheet| {
                seen.extend(
                    sheet
                        .rules
                        .into_iter()
                        .map(|rule| rule.declarations.get("color").unwrap().clone()),
                )
            },
        );
        assert_eq!(seen, ["red", "blue"]);
        assert_eq!(result.sheet.rules.len(), 2);
    }

    #[test]
    fn nested_css_imports_use_the_streaming_loader_in_source_order() {
        let loader: StylesheetLoader =
            Arc::new(|url| Err(format!("complete fetch forbidden: {url}")));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(|url, emit| {
            let css = match url {
                "https://site.test/base.css" => "@import 'theme.css'; .title { color: blue }",
                "https://site.test/theme.css" => "@import 'colors.css'; .title { color: red }",
                "https://site.test/colors.css" => ".title { color: green }",
                _ => return Err(format!("unexpected URL: {url}")),
            };
            for chunk in css.as_bytes().chunks(7) {
                emit(std::str::from_utf8(chunk).unwrap());
            }
            Ok(())
        });
        let mut emitted_colors = Vec::new();
        let result = load_stylesheet_cached(
            "test-nested-streamed-imports".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |sheet| {
                emitted_colors.extend(
                    sheet
                        .rules
                        .iter()
                        .filter_map(|rule| rule.declarations.get("color").cloned()),
                );
            },
        );
        assert_eq!(emitted_colors, ["green", "red", "blue"]);
        assert_eq!(result.sheet.rules.len(), 3);
    }

    #[test]
    fn imported_rule_is_emitted_before_its_stream_finishes() {
        let observed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let checked = observed.clone();
        let loader: StylesheetLoader =
            Arc::new(|url| Err(format!("complete fetch forbidden: {url}")));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(move |url, emit| {
            match url {
                "https://site.test/base.css" => emit("@import 'theme.css';"),
                "https://site.test/theme.css" => {
                    emit(".title { color: red }");
                    assert!(checked.load(std::sync::atomic::Ordering::SeqCst));
                    emit(".subtitle { color: blue }");
                }
                _ => return Err(format!("unexpected URL: {url}")),
            }
            Ok(())
        });
        let result = load_stylesheet_cached(
            "test-progressive-import".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |sheet| {
                if sheet
                    .rules
                    .iter()
                    .any(|rule| rule.original_selector == ".title")
                {
                    observed.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            },
        );
        assert_eq!(result.sheet.rules.len(), 2);
    }

    #[test]
    fn failed_import_stream_replaces_published_rules_in_parent_sheet() {
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/base.css" => {
                Ok("@import 'theme.css'; .parent { color: blue }".into())
            }
            "https://site.test/theme.css" => Ok(".theme { color: green }".into()),
            _ => Err(format!("unexpected URL: {url}")),
        });
        let streaming_loader: StreamingStylesheetLoader = Arc::new(|url, emit| match url {
            "https://site.test/base.css" => {
                emit("@import 'theme.css'; .parent { color: blue }");
                Ok(())
            }
            "https://site.test/theme.css" => {
                emit(".theme { color: red }");
                Err("import interrupted".into())
            }
            _ => Err(format!("unexpected URL: {url}")),
        });
        let mut published = Vec::new();
        let loaded = load_stylesheet_cached(
            "test-failed-import-stream".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |sheet| published.extend(sheet.rules.into_iter().map(|rule| rule.original_selector)),
        );
        assert!(published.iter().any(|selector| selector == ".theme"));
        assert!(loaded.replace_emitted);
        let colors: Vec<_> = loaded
            .sheet
            .rules
            .iter()
            .filter_map(|rule| rule.declarations.get("color"))
            .map(String::as_str)
            .collect();
        assert_eq!(colors, ["green", "blue"]);
    }

    #[test]
    fn empty_failed_import_stream_uses_complete_import_without_parent_retry() {
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/theme.css" => Ok(".theme { color: green }".into()),
            _ => Err(format!("parent must not be retried: {url}")),
        });
        let streaming_loader: StreamingStylesheetLoader = Arc::new(|url, emit| match url {
            "https://site.test/base.css" => {
                emit("@import 'theme.css'; .parent { color: blue }");
                Ok(())
            }
            "https://site.test/theme.css" => Err("no imported bytes".into()),
            _ => Err(format!("unexpected URL: {url}")),
        });
        let loaded = load_stylesheet_cached(
            "test-empty-failed-import-stream".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |_| {},
        );
        assert!(!loaded.replace_emitted);
        let colors: Vec<_> = loaded
            .sheet
            .rules
            .iter()
            .filter_map(|rule| rule.declarations.get("color"))
            .map(String::as_str)
            .collect();
        assert_eq!(colors, ["green", "blue"]);
    }

    #[test]
    fn nested_import_stream_failure_replaces_entire_parent_sheet() {
        let loader: StylesheetLoader = Arc::new(|url| match url {
            "https://site.test/base.css" => {
                Ok("@import 'middle.css'; .parent { color: blue }".into())
            }
            "https://site.test/middle.css" => {
                Ok("@import 'child.css'; .middle { color: red }".into())
            }
            "https://site.test/child.css" => Ok(".child { color: orange }".into()),
            _ => Err(format!("unexpected URL: {url}")),
        });
        let streaming_loader: StreamingStylesheetLoader = Arc::new(|url, emit| match url {
            "https://site.test/base.css" => {
                emit("@import 'middle.css'; .parent { color: blue }");
                Ok(())
            }
            "https://site.test/middle.css" => {
                emit("@import 'child.css'; .middle { color: red }");
                Ok(())
            }
            "https://site.test/child.css" => {
                emit(".child { color: green }");
                Err("nested import interrupted".into())
            }
            _ => Err(format!("unexpected URL: {url}")),
        });
        let loaded = load_stylesheet_cached(
            "test-failed-nested-import-stream".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |_| {},
        );
        assert!(loaded.replace_emitted);
        let colors: Vec<_> = loaded
            .sheet
            .rules
            .iter()
            .filter_map(|rule| rule.declarations.get("color"))
            .map(String::as_str)
            .collect();
        assert_eq!(colors, ["orange", "red", "blue"]);
    }

    #[test]
    fn parent_css_stream_advances_while_import_fetch_waits() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let parent_advanced = Arc::new(AtomicBool::new(false));
        let import_timed_out = Arc::new(AtomicBool::new(false));
        let advanced = parent_advanced.clone();
        let timed_out = import_timed_out.clone();
        let loader: StylesheetLoader =
            Arc::new(|url| Err(format!("complete fetch forbidden: {url}")));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(move |url, emit| {
            match url {
                "https://site.test/base.css" => {
                    emit("@import 'theme.css';");
                    advanced.store(true, Ordering::SeqCst);
                    emit(".title { color: blue }");
                }
                "https://site.test/theme.css" => {
                    for _ in 0..100 {
                        if advanced.load(Ordering::SeqCst) {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                    if !advanced.load(Ordering::SeqCst) {
                        timed_out.store(true, Ordering::SeqCst);
                    }
                    emit(".title { color: red }");
                }
                _ => return Err(format!("unexpected URL: {url}")),
            }
            Ok(())
        });
        let mut colors = Vec::new();
        let result = load_stylesheet_cached(
            "test-parent-import-concurrency".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |sheet| {
                colors.extend(
                    sheet
                        .rules
                        .iter()
                        .filter_map(|rule| rule.declarations.get("color").cloned()),
                );
            },
        );
        assert!(!import_timed_out.load(Ordering::SeqCst));
        assert_eq!(colors, ["red", "blue"]);
        assert_eq!(result.sheet.rules.len(), 2);
    }

    #[test]
    fn sibling_imports_fetch_concurrently_but_publish_in_source_order() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let second_started = Arc::new(AtomicBool::new(false));
        let first_timed_out = Arc::new(AtomicBool::new(false));
        let started = second_started.clone();
        let timed_out = first_timed_out.clone();
        let loader: StylesheetLoader =
            Arc::new(|url| Err(format!("complete fetch forbidden: {url}")));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(move |url, emit| {
            match url {
                "https://site.test/base.css" => {
                    emit("@import 'first.css'; @import 'second.css'; .parent { color: blue }");
                }
                "https://site.test/first.css" => {
                    for _ in 0..500 {
                        if started.load(Ordering::SeqCst) {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                    if !started.load(Ordering::SeqCst) {
                        timed_out.store(true, Ordering::SeqCst);
                    }
                    emit(".first { color: red }");
                }
                "https://site.test/second.css" => {
                    started.store(true, Ordering::SeqCst);
                    emit(".second { color: green }");
                }
                _ => return Err(format!("unexpected URL: {url}")),
            }
            Ok(())
        });
        let mut published = Vec::new();
        let loaded = load_stylesheet_cached(
            "test-concurrent-sibling-imports".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |sheet| published.extend(sheet.rules.into_iter().map(|rule| rule.original_selector)),
        );
        assert!(!first_timed_out.load(Ordering::SeqCst));
        assert_eq!(published, [".first", ".second", ".parent"]);
        assert_eq!(loaded.sheet.rules.len(), 3);
    }

    #[test]
    fn streamed_import_after_style_rule_does_not_fetch() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let late_import_fetched = Arc::new(AtomicBool::new(false));
        let fetched = late_import_fetched.clone();
        let loader: StylesheetLoader =
            Arc::new(|url| Err(format!("complete fetch forbidden: {url}")));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(move |url, emit| {
            match url {
                "https://site.test/base.css" => {
                    emit(".title { color: blue }");
                    emit("@import 'late.css';");
                }
                "https://site.test/late.css" => {
                    fetched.store(true, Ordering::SeqCst);
                    emit(".title { color: red }");
                }
                _ => return Err(format!("unexpected URL: {url}")),
            }
            Ok(())
        });
        let result = load_stylesheet_cached(
            "test-streamed-late-import".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |_| {},
        );
        assert!(!late_import_fetched.load(Ordering::SeqCst));
        assert_eq!(result.sheet.rules.len(), 1);
        assert_eq!(
            result.sheet.rules[0].declarations.get("color"),
            Some(&"blue".to_string())
        );
    }

    #[test]
    fn failed_partial_stream_returns_complete_replacement_without_duplicate_emit() {
        let loader: StylesheetLoader = Arc::new(|url| {
            assert_eq!(url, "https://site.test/base.css");
            Ok(".title { color: blue } .after { display: block }".into())
        });
        let streaming_loader: StreamingStylesheetLoader = Arc::new(|url, emit| {
            assert_eq!(url, "https://site.test/base.css");
            emit(".title { color: red }");
            Err("stream interrupted".into())
        });
        let mut emitted = Vec::new();
        let loaded = load_stylesheet_cached(
            "test-failed-partial-css-stream".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |sheet| emitted.extend(sheet.rules.into_iter().map(|rule| rule.original_selector)),
        );
        assert_eq!(emitted, [".title"]);
        assert!(loaded.replace_emitted);
        assert_eq!(loaded.sheet.rules.len(), 2);
        assert_eq!(
            loaded.sheet.rules[0].declarations.get("color"),
            Some(&"blue".to_string())
        );
    }

    #[test]
    fn failed_partial_stream_and_retry_discards_published_prefix() {
        let loader: StylesheetLoader = Arc::new(|_| Err("retry failed".into()));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(|_, emit| {
            emit(".title { color: red }");
            Err("stream interrupted".into())
        });
        let loaded = load_stylesheet_cached(
            "test-failed-css-retry".into(),
            "https://site.test/base.css".into(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            |_| {},
        );
        assert!(loaded.replace_emitted);
        assert!(loaded.sheet.rules.is_empty());
    }

    #[test]
    fn streaming_stylesheet_keeps_minified_bootstrap_rules() {
        let css = r#"@charset "UTF-8";:root{--bs-blue:#0d6efd}.d-flex{display:flex!important}.btn-primary{color:#fff;background-color:#0d6efd}@media (min-width:768px){.row-cols-md-2>*{flex:0 0 auto;width:50%}}"#;
        let css_owned = css.to_string();
        let loader: StylesheetLoader = Arc::new({
            let css_owned = css_owned.clone();
            move |_| Ok(css_owned.clone())
        });
        let streaming_loader: StreamingStylesheetLoader = Arc::new({
            let css_owned = css_owned.clone();
            move |_, emit| {
                for chunk in css_owned.as_bytes().chunks(17) {
                    emit(std::str::from_utf8(chunk).unwrap());
                }
                Ok(())
            }
        });
        let emitted = Arc::new(Mutex::new(Vec::new()));
        let emitted_for_cb = emitted.clone();
        let loaded = load_stylesheet_cached(
            "test-bootstrap-stream\n".to_string(),
            "https://example.test/bootstrap.min.css".to_string(),
            String::new(),
            loader,
            Some(streaming_loader),
            false,
            move |sheet| emitted_for_cb.lock().unwrap().push(sheet),
        );

        assert!(loaded.emitted_fragments > 0);
        assert!(
            loaded
                .sheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".d-flex")
        );
        assert!(
            loaded
                .sheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".btn-primary")
        );
        assert!(
            loaded
                .sheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".row-cols-md-2>*"
                    && rule.media_condition.contains("min-width"))
        );
        assert!(!emitted.lock().unwrap().is_empty());
    }

    #[test]
    fn css_wait_counts_completed_stylesheets_not_streamed_fragments() {
        let loader: StylesheetLoader = Arc::new(|_| panic!("streaming fetch should be used"));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(|_, emit| {
            emit(".first { color: red }");
            std::thread::sleep(std::time::Duration::from_millis(30));
            emit(".second { color: blue }");
            Ok(())
        });
        let doc = load_html_reusing_with_resource_loaders_and_wait(
            "<link rel=stylesheet href='https://css-wait-fragments.test/one.css'><div class=second>text</div>",
            "https://css-wait-fragments.test/",
            800.0,
            600.0,
            types::ComponentRegistry::default(),
            None,
            Some(loader),
            Some(streaming_loader),
            None,
            false,
            std::time::Duration::from_secs(1),
        );
        assert!(
            doc.stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".first")
        );
        assert!(
            doc.stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".second")
        );
        assert!(doc.pending_stylesheets.is_none());
    }

    #[test]
    fn css_wait_replaces_failed_stream_before_first_paint() {
        let loader: StylesheetLoader = Arc::new(|_| Ok(".target { color: blue }".to_string()));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(|_, emit| {
            emit(".target { color: red }");
            Err("interrupted stream".into())
        });
        let doc = load_html_reusing_with_resource_loaders_and_wait(
            "<link rel=stylesheet href='https://css-retry.test/one.css'><div class=target>text</div>",
            "https://css-retry.test/",
            800.0,
            600.0,
            types::ComponentRegistry::default(),
            None,
            Some(loader),
            Some(streaming_loader),
            None,
            false,
            std::time::Duration::from_secs(1),
        );
        let colors: Vec<_> = doc
            .stylesheet
            .rules
            .iter()
            .filter(|rule| rule.original_selector == ".target")
            .filter_map(|rule| rule.declarations.get("color"))
            .map(String::as_str)
            .collect();
        assert_eq!(colors, ["blue"]);
    }

    #[test]
    fn css_wait_timeout_keeps_later_streamed_fragments() {
        let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
        let resume_rx = Arc::new(Mutex::new(resume_rx));
        let loader: StylesheetLoader = Arc::new(|_| panic!("streaming fetch should be used"));
        let streaming_loader: StreamingStylesheetLoader = Arc::new(move |_, emit| {
            emit(".first { color: red }");
            resume_rx.lock().unwrap().recv().unwrap();
            emit(".second { color: blue }");
            Ok(())
        });
        let mut doc = load_html_reusing_with_resource_loaders_and_wait(
            "<link rel=stylesheet href='https://css-wait-timeout.test/one.css'><div class=second>text</div>",
            "https://css-wait-timeout.test/",
            800.0,
            600.0,
            types::ComponentRegistry::default(),
            None,
            Some(loader),
            Some(streaming_loader),
            None,
            false,
            std::time::Duration::from_millis(10),
        );
        assert!(
            !doc.stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".second")
        );
        assert!(doc.pending_stylesheets.is_some());
        resume_tx.send(()).unwrap();
        for _ in 0..100 {
            doc.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO);
            if doc
                .stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".second")
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(
            doc.stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".first")
        );
        assert!(
            doc.stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".second")
        );
    }
}

pub mod types;

#[cfg(feature = "accessibility")]
pub mod accessibility;
pub mod browser_view;
/// HTML §4.12.5 — the `<canvas>` element's 2D rendering context.
///
/// The engine owns its own rasteriser, the way a browser engine does. It is a
/// sibling of `renderer` rather than a part of it: `renderer` paints the boxes
/// the cascade produced, this paints whatever a script asks for inside one box.
pub mod canvas;
pub mod css;
pub mod dom;
pub mod embedded_window;
pub mod fonts;
pub mod frame;
pub mod gpu;
pub mod html;
pub mod images;
pub mod layout;
pub mod loading;
pub mod markdown;
pub mod platform;
pub mod profile;
mod network_log;
pub mod renderer;
pub mod scheduling;
pub(crate) mod stack_frames;
pub mod svg;
pub mod ui_events;
pub mod video;
pub mod widgets;
/// WHATWG HTML §7 — browsing contexts and the `Window` interface.
pub mod window;
pub use fonts as woff;

#[cfg(test)]
pub mod tests;
/// Browser host support for page scripts executed by baby-js.
#[cfg(any(test, feature = "replay"))]
#[path = "tests/script_replay.rs"]
pub mod script_replay;
#[cfg(any(test, feature = "replay"))]
pub mod replay_runner;

pub mod browser;
pub mod inspection;
pub use browser_view::{BrowserView, ContextMenuRequest};
pub use dom::HtmlEventType;
pub use frame::{EngineCallbacks, EngineFrame};
pub use html::streaming::{DomMutation, ResourceKind, StreamingParser};
pub use html::{
    parse_html, parse_html_bytes, parse_html_bytes_with_base, parse_html_with_base,
    parse_html_with_hooks, parse_html_with_scripts, resolve_url,
};
pub use layout::hit_test::{
    HitResult, get_caret_x, get_offset_from_x, hit_test_box_at, hit_test_link, offset_to_point,
    point_to_hit,
};
pub use layout::perf::PerfCounters;
pub use layout::{Constraints, FormattingContext, IntrinsicSizes, LayoutEngine};
pub use loading::{
    PageLoadEvent, PageLoadOptions, PageSession, PageSessionEvent, fetch_text_resource,
    fetch_text_resource_streaming, spawn_page_load,
};
pub use markdown::{parse_markdown, serializer::serialize_markdown};
pub use renderer::compositor::{Compositor, CompositorLayer, LayerId, LayerReason};
pub use renderer::{Renderer, draw_inspect_overlay};
pub use types::{
    AnimDirection, AnimState, Announcement, CSSCursor, CanvasContext, Color, Component,
    ComponentEvent, ComponentRegistry, ComputedStyle, Document, DocumentStylesheet, EasingFn,
    FillMode, FormEvent, FormEventCallback, FormEventKind, KeyframeStop, LivePoliteness,
    MatchedRule, ParsedAnimation, ParsedTransition, Rect, ShadowMode, ShadowRoot, TransitionState,
    WebCore, apply_autofocus, build_form_submit_url, collect_form_data, encode_form_urlencoded,
    find_parent_form_action, input_value, is_text_input, process_form_input_key, reset_form,
};

/// High-level convenience: parse HTML, layout, ready to render.
pub fn load_html(html: &str, viewport_width: f32) -> Document {
    load_html_vp(html, viewport_width, 700.0)
}

/// Like `load_html` but with explicit viewport height (needed for `100vh` layouts).
pub fn load_html_vp(html: &str, viewport_width: f32, viewport_height: f32) -> Document {
    load_html_with_base(html, "", viewport_width, viewport_height)
}

/// Parse HTML with a base URL, fetch external CSS, layout, ready to render.
pub fn load_html_with_base(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
) -> Document {
    load_html_with_registry(
        html,
        base_url,
        viewport_width,
        viewport_height,
        types::ComponentRegistry::default(),
    )
}

/// Parse HTML and layout with custom component registry.
/// External `<link rel="stylesheet">` tags trigger parallel CSS fetches during parsing
/// (like a browser), so network I/O overlaps with tokenisation.
pub fn load_html_with_registry(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
) -> Document {
    load_html_reusing(
        html,
        base_url,
        viewport_width,
        viewport_height,
        registry,
        None,
    )
}

/// The same load, but laying out with a renderer the caller ALREADY has.
///
/// ⛔ The initial layout needs a `FontSystem`, and this used to get one by
/// constructing a whole `Renderer` here — so `Renderer::load_html` built a
/// second font system, used it once and dropped it, while its own sat idle.
/// `FontSystem::new()` is **3.2 s cold and 173 ms warm**; `LayoutEngine::new()`
/// is 0 ms. That was the entire fixed cost of loading a page: a one-element
/// document measured 118 ms in the "Layout" phase and 0 ms in `layout()`.
pub fn load_html_reusing(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    reuse: Option<&mut Renderer>,
) -> Document {
    load_html_reusing_with_stylesheet_loader(
        html,
        base_url,
        viewport_width,
        viewport_height,
        registry,
        reuse,
        None,
    )
}

pub fn load_html_reusing_with_stylesheet_loader(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    reuse: Option<&mut Renderer>,
    stylesheet_loader: Option<StylesheetLoader>,
) -> Document {
    load_html_reusing_with_stylesheet_loader_and_wait(
        html,
        base_url,
        viewport_width,
        viewport_height,
        registry,
        reuse,
        stylesheet_loader,
        std::time::Duration::from_secs(2),
    )
}

pub fn load_html_reusing_with_stylesheet_loader_and_wait(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    reuse: Option<&mut Renderer>,
    stylesheet_loader: Option<StylesheetLoader>,
    css_wait: std::time::Duration,
) -> Document {
    load_html_reusing_with_resource_loaders_and_wait(
        html,
        base_url,
        viewport_width,
        viewport_height,
        registry,
        reuse,
        stylesheet_loader,
        None,
        None,
        true,
        css_wait,
    )
}

pub fn load_html_reusing_with_resource_loaders_and_wait(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    reuse: Option<&mut Renderer>,
    stylesheet_loader: Option<StylesheetLoader>,
    streaming_stylesheet_loader: Option<StreamingStylesheetLoader>,
    image_loader: Option<ImageLoader>,
    load_images: bool,
    css_wait: std::time::Duration,
) -> Document {
    load_html_reusing_with_resource_loaders_and_wait_mode(
        html,
        base_url,
        viewport_width,
        viewport_height,
        registry,
        reuse,
        stylesheet_loader,
        streaming_stylesheet_loader,
        image_loader,
        load_images,
        true,
        true,
        css_wait,
    )
}

pub(crate) fn load_html_reusing_with_resource_loaders_and_wait_mode(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    reuse: Option<&mut Renderer>,
    stylesheet_loader: Option<StylesheetLoader>,
    streaming_stylesheet_loader: Option<StreamingStylesheetLoader>,
    image_loader: Option<ImageLoader>,
    load_images: bool,
    load_external_stylesheets: bool,
    use_cached_external_stylesheets: bool,
    css_wait: std::time::Duration,
) -> Document {
    load_html_with_resource_loaders_and_initial_layout(
        html, base_url, viewport_width, viewport_height, registry, reuse,
        stylesheet_loader, streaming_stylesheet_loader, image_loader, load_images,
        load_external_stylesheets, use_cached_external_stylesheets, css_wait, true, None, MarkupKind::Html,
    )
}

/// The markup a loader parses: an HTML document, or a standalone SVG
/// document (`image/svg+xml`, parsed as XML with the `<svg>` as the
/// document element).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkupKind {
    Html,
    Svg,
}

/// `load_html_reusing`'s twin for a standalone SVG document: the same load
/// pipeline (stylesheets, cascade, layout, images, `load` events), over a
/// tree whose document element is the resource's outermost `<svg>`.
pub fn load_svg_reusing(
    markup: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    reuse: Option<&mut Renderer>,
) -> Document {
    load_svg_reusing_from_navigation(
        markup, base_url, viewport_width, viewport_height, registry, reuse, None,
    )
}

pub(crate) fn load_svg_reusing_from_navigation(
    markup: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    reuse: Option<&mut Renderer>,
    paint: Option<svg::paint_fetch::SvgPaintNavigation>,
) -> Document {
    load_markup_with_initial_layout_and_svg_paint(
        markup, base_url, viewport_width, viewport_height, registry, reuse,
        None, None, None, true, true, true, std::time::Duration::from_secs(2), true, None,
        MarkupKind::Svg, paint,
    )
}

#[cfg(test)]
pub(crate) fn prepare_html_for_frame(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
) -> Document {
    prepare_html_for_frame_with_resource_scheduler(
        html, base_url, viewport_width, viewport_height, registry, None, MarkupKind::Html, None,
    )
}

pub(crate) fn prepare_html_for_frame_with_resource_scheduler(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    resource_stylesheet_scheduler: Option<ResourceStylesheetScheduler>,
    markup: MarkupKind,
    svg_paint: Option<svg::paint_fetch::SvgPaintNavigation>,
) -> Document {
    load_markup_with_initial_layout_and_svg_paint(
        html, base_url, viewport_width, viewport_height, registry, None,
        None, None, None, true, true, true, std::time::Duration::ZERO, false,
        resource_stylesheet_scheduler, markup, svg_paint,
    )
}

fn load_html_with_resource_loaders_and_initial_layout(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    reuse: Option<&mut Renderer>,
    stylesheet_loader: Option<StylesheetLoader>,
    streaming_stylesheet_loader: Option<StreamingStylesheetLoader>,
    image_loader: Option<ImageLoader>,
    load_images: bool,
    load_external_stylesheets: bool,
    use_cached_external_stylesheets: bool,
    css_wait: std::time::Duration,
    initial_layout: bool,
    resource_stylesheet_scheduler: Option<ResourceStylesheetScheduler>,
    markup: MarkupKind,
) -> Document {
    load_markup_with_initial_layout_and_svg_paint(
        html, base_url, viewport_width, viewport_height, registry, reuse,
        stylesheet_loader, streaming_stylesheet_loader, image_loader, load_images,
        load_external_stylesheets, use_cached_external_stylesheets, css_wait, initial_layout,
        resource_stylesheet_scheduler, markup, None,
    )
}

fn load_markup_with_initial_layout_and_svg_paint(
    html: &str,
    base_url: &str,
    viewport_width: f32,
    viewport_height: f32,
    registry: types::ComponentRegistry,
    mut reuse: Option<&mut Renderer>,
    stylesheet_loader: Option<StylesheetLoader>,
    streaming_stylesheet_loader: Option<StreamingStylesheetLoader>,
    image_loader: Option<ImageLoader>,
    load_images: bool,
    load_external_stylesheets: bool,
    use_cached_external_stylesheets: bool,
    css_wait: std::time::Duration,
    initial_layout: bool,
    resource_stylesheet_scheduler: Option<ResourceStylesheetScheduler>,
    markup: MarkupKind,
    svg_paint: Option<svg::paint_fetch::SvgPaintNavigation>,
) -> Document {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };

    // Channel for CSS results — fetches start during parsing via the hook.
    let (css_tx, css_rx) = mpsc::channel::<types::PendingStylesheetResult>();
    let css_tx2 = css_tx.clone();
    let css_idx = Arc::new(AtomicUsize::new(0));
    let css_idx2 = css_idx.clone();
    let resource_base = std::rc::Rc::new(std::cell::RefCell::new(base_url.to_string()));
    let base_owned = resource_base.clone();
    let stylesheet_loader = stylesheet_loader.unwrap_or_else(|| Arc::new(|url| fetch_text(url)));
    let streaming_stylesheet_loader = streaming_stylesheet_loader;
    let use_legacy_cached_external_stylesheets =
        use_cached_external_stylesheets && resource_stylesheet_scheduler.is_none();
    let mut scheduled_stylesheets = std::collections::HashSet::<String>::new();

    // Inline `<style>` sheets fetch their `@import` prefix with the same
    // loader (css-cascade-5 §2.1; WPT `grid-lanes/intrinsic-sizing/*` import
    // a support sheet from an inline style).
    let import_loader = load_external_stylesheets.then(|| stylesheet_loader.clone());
    let log_load_timing = crate::profile::is_enabled();
    let parse_started = std::time::Instant::now();
    // One `<link rel=stylesheet>` hook for both kinds of document.
    let hook = move |tag: &str, attrs: &crate::dom::attrs::AttrMap| {
            if tag == "link"
                && attrs
                    .get("rel")
                    .map(|s| s.eq_ignore_ascii_case("stylesheet"))
                    .unwrap_or(false)
                && !attrs.contains_key("disabled")
                && load_external_stylesheets
            {
                if let Some(href) = attrs.get("href") {
                    let abs = resolve_css_url(&base_owned.borrow(), href);
                    let media = attrs.get("media").cloned().unwrap_or_default();
                    let cache_key = stylesheet_loader_cache_key(&abs, &media);
                    if !scheduled_stylesheets.insert(cache_key.clone()) {
                        return;
                    }
                    let sender = css_tx2.clone();
                    let idx = css_idx2.fetch_add(1, Ordering::SeqCst);
                    let loader = stylesheet_loader.clone();
                    let streaming_loader = streaming_stylesheet_loader.clone();
                    let scheduled = if let Some(scheduler) = &resource_stylesheet_scheduler {
                        scheduler(abs.clone(), media.clone(), Some((idx, sender.clone())))
                    } else {
                        schedule_stylesheet_cached(
                            cache_key.clone(), abs.clone(), media.clone(), loader.clone(),
                            streaming_loader.clone(), Some((idx, sender.clone())),
                        )
                    };
                    if matches!(scheduled, StylesheetSchedule::Ready | StylesheetSchedule::Joined | StylesheetSchedule::Queued) {
                        return;
                    }
                    // Budget/lock pressure keeps required loads independent;
                    // this fallback must not wait on another owner's result.
                    let cache_parsed = false;
                    spawn_css_resource_task(move || {
                        let css_started = log_load_timing.then(std::time::Instant::now);
                        let loaded = load_stylesheet_cached(
                            cache_key,
                            abs.clone(),
                            media.clone(),
                            loader,
                            streaming_loader,
                            cache_parsed,
                            |fragment| {
                                let _ = sender.send(types::PendingStylesheetResult::fragment(
                                    idx,
                                    abs.clone(),
                                    fragment,
                                    media.clone(),
                                ));
                            },
                        );
                        if loaded.replace_emitted || loaded.emitted_fragments == 0 {
                            let update = if loaded.replace_emitted {
                                types::PendingStylesheetResult::replace(
                                    idx,
                                    abs.clone(),
                                    loaded.sheet.clone(),
                                    media.clone(),
                                )
                            } else {
                                types::PendingStylesheetResult::fragment(
                                    idx,
                                    abs.clone(),
                                    loaded.sheet.clone(),
                                    media.clone(),
                                )
                            };
                            let _ = sender.send(update);
                        }
                        if let Some(started) = css_started {
                            eprintln!("  CSS done:  {} ({:.0}ms, {} bytes)",
                                abs, started.elapsed().as_millis(), loaded.text_len);
                        }
                    });
                }
            }
    };
    let mut doc = match markup {
        MarkupKind::Html => crate::html::public_api::parse_html_with_resource_hooks_defer_cascade(html, base_url, resource_base, hook),
        MarkupKind::Svg => crate::html::public_api::parse_svg_document_with_resource_hooks_defer_cascade(html, base_url, resource_base, hook),
    };
    let print_media_size = reuse.as_deref_mut()
        .and_then(|renderer| renderer.layout_engine().paged.map(|setup| setup.size));
    doc.stylesheet.set_print_media_size(print_media_size);
    doc.preserve_stylesheet_document_order = true;
    if !initial_layout {
        doc.viewport_w = viewport_width;
        doc.viewport_h = viewport_height;
    }
    let parse_elapsed = parse_started.elapsed();
    if log_load_timing {
        eprintln!("Parse: {:.0}ms", parse_elapsed.as_millis());
    }
    crate::profile::record(crate::profile::Phase::HtmlParse, parse_elapsed);
    drop(css_tx); // close sender so rx.iter() terminates after all threads finish

    // Collect fetched stylesheets. Browser hosts that want progressive first
    // paint can pass zero here; deterministic/headless paths keep the legacy
    // short wait so screenshots include fast stylesheets.
    let css_wait_started = log_load_timing.then(std::time::Instant::now);
    let expected_count = css_idx.load(std::sync::atomic::Ordering::SeqCst);
    let mut css_results: Vec<types::PendingStylesheetResult> = Vec::new();
    let mut css_finished = expected_count == 0;
    if !css_wait.is_zero() && !css_finished {
        let deadline = std::time::Instant::now() + css_wait;
        loop {
            if std::time::Instant::now() >= deadline {
                break;
            }
            match css_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                Ok(item) => css_results.push(item),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    css_finished = true;
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
            }
        }
    }
    if let Some(started) = css_wait_started {
        let state = if css_finished { "complete" } else { "pending" };
        eprintln!("CSS wait: {:.0}ms ({} fragments, {} sheets {state})",
            started.elapsed().as_millis(), css_results.len(), expected_count);
    }
    let has_pending_css = !css_finished;
    if !doc.document_stylesheets.is_empty() {
        let mut fetched_map: std::collections::HashMap<String, crate::css::Stylesheet> =
            std::collections::HashMap::new();
        let mut fetched_slots: std::collections::HashMap<usize, crate::css::Stylesheet> =
            std::collections::HashMap::new();
        for update in css_results {
            let types::PendingStylesheetResult {
                slot,
                url,
                sheet,
                kind,
                ..
            } = update;
            if kind == types::StylesheetUpdateKind::Replace {
                fetched_slots.insert(slot, sheet.clone());
                fetched_map.insert(url, sheet);
            } else {
                fetched_slots
                    .entry(slot)
                    .and_modify(|existing| existing.append_fragment(sheet.clone()))
                    .or_insert_with(|| sheet.clone());
                fetched_map
                    .entry(url)
                    .and_modify(|existing| existing.append_fragment(sheet.clone()))
                    .or_insert(sheet);
            }
        }
        if use_legacy_cached_external_stylesheets {
            for (idx, ds) in doc.document_stylesheets.iter().enumerate() {
                if let crate::types::DocumentStylesheet::Linked { href, media } = ds {
                    let abs = resolve_css_url(base_url, href);
                    if fetched_slots.contains_key(&idx) {
                        continue;
                    }
                    let cache_key = stylesheet_loader_cache_key(&abs, media);
                    if let Some(sheet) = cached_parsed_stylesheet(&cache_key) {
                        fetched_slots.insert(idx, sheet.clone());
                        fetched_map.insert(abs, sheet);
                    }
                }
            }
        }
        // The document's mode selects the UA sheet (quirks UA rules and the
        // unitless length quirk for author rules).
        doc.stylesheet = crate::css::ua_sheet::ua_stylesheet_for_mode(doc.quirks);
        doc.stylesheet.set_print_media_size(print_media_size);
        // cssom-1 §6.2: sheets cascade in tree order of their owners, which
        // differs from slot order once a DOM-created owner (an inline
        // `<svg>`'s `<style>`) sits before a parser one.
        for idx in doc.author_slot_cascade_order() {
            let ds = &doc.document_stylesheets[idx];
            match ds {
                crate::types::DocumentStylesheet::Inline { css, media } => {
                    if !doc.stylesheet_media_matches(media) {
                        continue;
                    }
                    let sheet = match &import_loader {
                        Some(loader) if complete_css_units(&css::parser::strip_css_comments(css)).into_iter()
                            .any(|unit| css_import_target(unit.trim()).is_some()) =>
                            std::sync::Arc::new(parse_complete_stylesheet(css, &doc.base_url,
                                &css::MediaConditions::default(), loader)),
                        _ => parsed_inline_stylesheet(css, &doc.base_url),
                    };
                    // A prelude-less `@scope` scopes to the owner's parent.
                    let sheet = doc.scope_inline_slot_sheet(idx, sheet);
                    doc.stylesheet.append_fragment((*sheet).clone());
                    doc.inline_stylesheet_cache.insert(
                        idx,
                        types::CachedInlineStylesheet {
                            source: css.clone(),
                            base_url: doc.base_url.clone(),
                            sheet,
                        },
                    );
                }
                crate::types::DocumentStylesheet::Linked { href, media } => {
                    if !doc.stylesheet_media_matches(media) {
                        continue;
                    }
                    let abs = resolve_css_url(base_url, href);
                    if let Some(sheet) = fetched_slots.get(&idx).or_else(|| fetched_map.get(&abs)) {
                        doc.stylesheet.append_fragment(sheet.clone());
                    }
                }
            }
        }
        doc.loaded_stylesheet_slots = fetched_slots;
        doc.loaded_linked_stylesheets = fetched_map;
        doc.refresh_shadow_linked_stylesheets();
    } else {
        css_results.sort_by_key(|update| update.slot);
        if !css_results.is_empty() {
            doc.pending_stylesheet_base = Some(doc.stylesheet.clone());
        }
        for update in css_results {
            let types::PendingStylesheetResult {
                slot,
                url,
                sheet,
                kind,
                ..
            } = update;
            if kind == types::StylesheetUpdateKind::Replace {
                doc.loaded_stylesheet_slots.insert(slot, sheet.clone());
                doc.loaded_linked_stylesheets.insert(url, sheet);
            } else {
                doc.loaded_stylesheet_slots
                    .entry(slot)
                    .and_modify(|existing| existing.append_fragment(sheet.clone()))
                    .or_insert_with(|| sheet.clone());
                doc.loaded_linked_stylesheets
                    .entry(url)
                    .and_modify(|existing| existing.append_fragment(sheet.clone()))
                    .or_insert(sheet);
            }
        }
        if let Some(base) = &doc.pending_stylesheet_base {
            doc.stylesheet = base.clone();
            let mut slots: Vec<_> = doc.loaded_stylesheet_slots.iter().collect();
            slots.sort_by_key(|(idx, _)| **idx);
            for (_, sheet) in slots {
                doc.stylesheet.append_fragment(sheet.clone());
            }
        }
        doc.refresh_shadow_linked_stylesheets();
    }
    if has_pending_css {
        doc.pending_stylesheets = Some(css_rx);
    }

    // Re-run cascade with the real viewport so @media queries (min-width, max-width, etc.)
    // are evaluated against the actual window size rather than the default vw=0, vh=0.
    let cascade_started = log_load_timing.then(std::time::Instant::now);
    doc.stylesheet
        .resolve_variables_for_viewport(viewport_width, viewport_height);
    doc.stylesheet.rebuild_index();
    // ⛔ No cascade here. `layout()` runs one itself — a better one, with the
    // hover chain and focus — whenever the engine has not cascaded at this
    // viewport or the DOM is style-dirty, which is always true on a first
    // load. Running one here too meant every page load cascaded TWICE.
    if let Some(started) = cascade_started {
        eprintln!("  Cascade start ({} rules)...", doc.stylesheet.rules.len());
        eprintln!("  Cascade: {:.0}ms (deferred to layout)", started.elapsed().as_millis());
    }

    // Resolve <picture> elements with real viewport dimensions before image fetching
    let base = doc.base_url.clone();
    html::resolve_picture_elements(&mut doc.root, &base, viewport_width, viewport_height);

    if initial_layout {
        let layout_started = log_load_timing.then(std::time::Instant::now);
        let mut owned = reuse.is_none().then(Renderer::new);
        let renderer: &mut Renderer = match reuse {
            Some(r) => r,
            None => owned.as_mut().expect("renderer allocated when not reused"),
        };
        renderer.component_registry = registry;
        {
            let engine = renderer.layout_engine();
            engine.viewport_w = viewport_width;
            engine.viewport_h = viewport_height;
            engine.layout(&mut doc, viewport_width);
        }
        if let Some(started) = layout_started {
            eprintln!("  Layout: {:.0}ms", started.elapsed().as_millis());
        }
    }

    if load_images {
        start_async_image_fetches_with_loader(&mut doc, image_loader, svg_paint);
    } else {
        apply_ready_cached_images(&mut doc);
    }
    // Fire DOMContentLoaded — listeners registered before load_html can react.
    let mut evt = dom::HtmlEvent::new(dom::HtmlEventType::DOMContentLoaded);
    evt.target = doc.root.node_id;
    doc.dispatch_input_event(evt);
    doc.svg_trigger_projected_tree_event("DOMContentLoaded");
    doc.svg_trigger_projected_tree_event("load");
    doc
}

/// Walk the DOM tree, find image resources, fire off parallel decode/fetch
/// threads, and store their channel on Document for async polling.
pub fn restart_async_image_fetches(doc: &mut types::Document) {
    doc.pending_images = None;
    doc.images_in_flight = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    start_async_image_fetches_with_loader(doc, None, None);
}

/// The non-streaming document's device pixel ratio changed (a window moved
/// to a denser display): media queries are re-evaluated and image requests
/// rescanned, so `image-set()` backgrounds, masks, generated images and
/// `srcset` pick the option for the new density (css-images-4 §4.2) and
/// decode it on the next `poll_pending_images`. `EngineFrame` has its own
/// `set_device_pixel_ratio`. Returns whether the ratio changed.
pub fn set_document_device_pixel_ratio(doc: &mut types::Document, ratio: f32) -> bool {
    let (width, height) = (doc.viewport_w, doc.viewport_h);
    if !doc.apply_device_pixel_ratio(ratio, width, height) {
        return false;
    }
    restart_async_image_fetches(doc);
    true
}

pub fn restart_async_image_fetches_with_loader(
    doc: &mut types::Document,
    loader: std::sync::Arc<dyn Fn(&str) -> Option<html::DecodedImage> + Send + Sync + 'static>,
) {
    doc.pending_images = None;
    doc.images_in_flight = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    start_async_image_fetches_with_loader(doc, Some(loader), None);
}

fn start_async_image_fetches_with_loader(
    doc: &mut types::Document,
    loader: Option<
        std::sync::Arc<dyn Fn(&str) -> Option<html::DecodedImage> + Send + Sync + 'static>,
    >,
    paint: Option<svg::paint_fetch::SvgPaintNavigation>,
) {
    types::reconcile_content_images(&mut doc.root, &doc.base_url);
    resolve_generated_image_sources(doc);
    let mut pending: Vec<(u32, Vec<usize>, types::PendingImageTarget, String)> = Vec::new();
    collect_remote_images(
        &doc.root,
        &doc.base_url,
        doc.viewport_w,
        doc.viewport_h,
        doc.device_pixel_ratio,
        &mut Vec::new(),
        &mut pending,
    );
    collect_detached_element_images(doc, &mut pending);
    let paint = paint.and_then(|context| {
        let owner = &doc.root;
        let sources = owner.svg_document.as_deref()?.pending_cors_gradient_urls(&doc.base_url, &context.origin);
        (!sources.is_empty()).then_some((owner.node_id, sources, context))
    });
    if pending.is_empty() && paint.is_none() {
        return;
    }

    let mut async_pending = Vec::with_capacity(pending.len());
    let base_url = doc.base_url.clone();
    for (node_id, path, target, url) in pending {
        let url_trimmed = url.trim();
        if url_trimmed.starts_with("data:")
            && matches!(
                target,
                types::PendingImageTarget::Background
                    | types::PendingImageTarget::BackgroundLayer(_)
                    | types::PendingImageTarget::Mask
                    | types::PendingImageTarget::MaskLayer(_)
            )
        {
            match cached_decoded_image_result_from_option_loader(url_trimmed, loader.as_deref()) {
                Ok(decoded) => {
                    let Some(node) = (if node_id != 0 {
                        doc.find_webcore_mut(node_id)
                    } else {
                        types::find_node_by_path_mut(&mut doc.root, &path)
                    }) else {
                        continue;
                    };
                    match target {
                        types::PendingImageTarget::Background => {
                            let _ = html::set_decoded_bg_image_for_url_on_node(
                                node, decoded, &url, &base_url,
                            );
                        }
                        types::PendingImageTarget::BackgroundLayer(layer_index) => {
                            let _ = html::set_decoded_bg_image_layer_for_url_on_node(
                                node,
                                layer_index,
                                decoded,
                                &url,
                                &base_url,
                            );
                        }
                        types::PendingImageTarget::Mask => {
                            let _ = html::set_decoded_mask_image_for_url_on_node(
                                node, decoded, &url, &base_url,
                            );
                        }
                        types::PendingImageTarget::MaskLayer(layer_index) => {
                            let _ = html::set_decoded_mask_image_layer_for_url_on_node(
                                node,
                                layer_index + 1,
                                decoded,
                                &url,
                                &base_url,
                            );
                        }
                        _ => {}
                    }
                }
                Err(error) => doc.image_load_errors.push((path, target, url, error)),
            }
        } else {
            async_pending.push((node_id, path, target, url));
        }
    }
    if async_pending.is_empty() && paint.is_none() {
        return;
    }

    let (tx, rx) = std::sync::mpsc::channel::<types::PendingImageResult>();
    let in_flight = doc.images_in_flight.clone();
    let gradient_count = paint.as_ref().map_or(0, |(_, sources, _)| sources.len());
    in_flight.store(async_pending.len() + gradient_count, std::sync::atomic::Ordering::SeqCst);
    if let Some((owner, sources, context)) = paint {
        for source in sources {
            let sender = tx.clone();
            let counter = in_flight.clone();
            let client = context.client.clone();
            let origin = context.origin.clone();
            let wake = context.wake.clone();
            spawn_image_resource_task(move || {
                let in_flight = ResourceInFlightGuard(counter);
                if let Some(gradient) = client.load(source, origin) {
                    let _ = sender.send(types::PendingImageResult::SvgPaint {
                        owner, gradient: Box::new(gradient),
                    });
                }
                drop(in_flight);
                if let Some(wake) = wake { wake(); }
            });
        }
    }

    for (node_id, path, target, url) in async_pending {
        let sender = tx.clone();
        let counter = in_flight.clone();
        let loader = loader.clone();
        spawn_image_resource_task(move || {
            let _in_flight = ResourceInFlightGuard(counter);
            let result = cached_decoded_image_result_from_option_loader(&url, loader.as_deref());
            let result = if target == types::PendingImageTarget::SvgReference {
                result.map(|decoded| attach_nested_svg_references(decoded, &url, loader.as_deref()))
            } else { result };
            let event = match result {
                Ok(decoded) => types::PendingImageResult::Loaded {
                    node_id,
                    path,
                    target,
                    url,
                    decoded,
                },
                Err(error) => types::PendingImageResult::Failed {
                    node_id,
                    path,
                    target,
                    url,
                    error,
                },
            };
            let _ = sender.send(event);
        });
    }
    doc.pending_images = Some(rx);
}

/// A referenced SVG document (`<use href="file.svg#id">`, an external
/// paint server or marker) with its own external references attached,
/// fetched with it on the resource worker: the document loop polls one
/// level of results and does not rescan, so a symbol that `<use>`s or
/// images another file would otherwise stay empty (WPT svg/struct
/// `use-external-resource-nested-symbol`, `-nested-image`). Four levels at
/// most; a reference that fails to load stays unattached.
fn attach_nested_svg_references(
    decoded: html::DecodedImage,
    url: &str,
    loader: Option<&(dyn Fn(&str) -> Option<html::DecodedImage> + Send + Sync + 'static)>,
) -> html::DecodedImage {
    attach_nested_svg_references_with(decoded, url,
        |source| cached_decoded_image_result_from_option_loader(source, loader).ok())
}

fn attach_nested_svg_references_with(
    decoded: html::DecodedImage, url: &str, load: impl Fn(&str) -> Option<html::DecodedImage>,
) -> html::DecodedImage {
    let html::DecodedImage::SvgDocument(mut document, width, height) = decoded else { return decoded };
    let base = url.split('#').next().unwrap_or(url).to_owned();
    for _ in 0..4 {
        let pending = document.pending_external_resources(&base);
        let mut attached = false;
        for nested in pending {
            if let Some(resource) = load(&nested) {
                attached |= std::sync::Arc::make_mut(&mut document).attach_external_resource(&nested, &base, resource);
            }
        }
        if !attached { break; }
    }
    html::DecodedImage::SvgDocument(document, width, height)
}

/// Images the cascade generated after parsing (list markers from
/// `list-style-image`, counter symbols) have only a `src`; without a
/// `resolved_src` the collector requests them as fallbacks only, which
/// `element_image_result_is_current` rejects for counter symbols, so no
/// marker image ever painted through this path (`EngineFrame` resolves them
/// in `schedule_document_images`).
fn resolve_generated_image_sources(doc: &mut types::Document) {
    html::reselect_image_sources_for_device_pixel_ratio(
        &mut doc.root, &doc.base_url, doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio);
}

fn apply_ready_cached_images(doc: &mut types::Document) {
    types::reconcile_content_images(&mut doc.root, &doc.base_url);
    resolve_generated_image_sources(doc);
    let mut pending: Vec<(u32, Vec<usize>, types::PendingImageTarget, String)> = Vec::new();
    collect_remote_images(
        &doc.root,
        &doc.base_url,
        doc.viewport_w,
        doc.viewport_h,
        doc.device_pixel_ratio,
        &mut Vec::new(),
        &mut pending,
    );
    let base_url = doc.base_url.clone();
    for (node_id, path, target, url) in pending {
        let Some(decoded) = cached_decoded_image_ready(&url) else {
            continue;
        };
        if let Some(node) = if node_id != 0 {
            doc.find_webcore_mut(node_id)
        } else {
            types::find_node_by_path_mut(&mut doc.root, &path)
        } {
            match target {
                types::PendingImageTarget::ContentImage => {
                    if types::content_image_result_is_current(node, &url, &base_url) {
                        let decoded = crate::images::unoriented_for_style(node, &decoded, &url, &base_url)
                            .unwrap_or(decoded);
                        node.content_image.as_mut().unwrap().set_decoded(decoded);
                    }
                }
                types::PendingImageTarget::SvgReference => {
                    if let Some(image) = node.content_image.as_mut()
                        && let Some(owner) = image.svg_document.as_mut()
                    {
                        std::sync::Arc::make_mut(owner).attach_external_resource(&url, &base_url, decoded.clone());
                    }
                    if node.content_image.is_none() && let Some(owner) = node.svg_document.as_deref_mut()
                    {
                        owner.attach_external_resource(&url, &base_url, decoded);
                    }
                }
                types::PendingImageTarget::Element | types::PendingImageTarget::ElementFallback => {
                    if matches!(target, types::PendingImageTarget::ElementFallback)
                        && node.image_data.is_some()
                    {
                        continue;
                    }
                    let decoded = crate::images::unoriented_for_style(node, &decoded, &url, &base_url)
                        .unwrap_or(decoded);
                    html::set_decoded_image_on_node(node, decoded);
                }
                types::PendingImageTarget::Background => {
                    let _ =
                        html::set_decoded_bg_image_for_url_on_node(node, decoded, &url, &base_url);
                }
                types::PendingImageTarget::BackgroundLayer(layer_index) => {
                    let _ = html::set_decoded_bg_image_layer_for_url_on_node(
                        node,
                        layer_index,
                        decoded,
                        &url,
                        &base_url,
                    );
                }
                types::PendingImageTarget::Mask => {
                    let _ = html::set_decoded_mask_image_for_url_on_node(
                        node, decoded, &url, &base_url,
                    );
                }
                types::PendingImageTarget::MaskLayer(layer_index) => {
                    let _ = html::set_decoded_mask_image_layer_for_url_on_node(
                        node,
                        layer_index + 1,
                        decoded,
                        &url,
                        &base_url,
                    );
                }
                // The decoded-image cache already holds the pixels.
                types::PendingImageTarget::ShapeOutside | types::PendingImageTarget::FirstLine
                | types::PendingImageTarget::PaintInput | types::PendingImageTarget::Cursor => {}
            }
        }
    }
}

/// HTML §4.8.7: the document an `<object>` (or `<embed>`) whose data is an
/// SVG resource shows, loaded as a standalone SVG document (its outermost
/// `<svg>` the document element; `load_svg_reusing`), sized to the host's
/// content box. The resource comes through the same URL resolution and
/// fetch the host's image fetch uses (data:, local file, or http(s)).
/// `None` when the host shows no SVG resource or it cannot be read.
/// `present_embedded_svg_document` puts a changed document back.
pub fn load_embedded_svg_document(doc: &types::Document, host: u32, renderer: &mut Renderer) -> Option<types::Document> {
    let node = doc.get_node(host)?;
    let src = node.typed_svg_object_source().or_else(|| node.embedded_image_source())?;
    let (w, h) = (node.layout.content_rect.w.round().max(1.0), node.layout.content_rect.h.round().max(1.0));
    let url = crate::images::resolve_url(src, &doc.base_url);
    let (bytes, navigation_url) = if url.starts_with("data:") {
        (crate::images::image_data_url_bytes(&url)?, None)
    } else if url.starts_with("http://") || url.starts_with("https://") {
        // The fetch result does not yet carry the last response URL.
        (crate::loading::fetch_bytes(&url).ok()?, None)
    } else {
        let resource = url.split(['#', '?']).next().unwrap_or(&url);
        let canonical = crate::loading::local_resource_path(resource).ok()?.canonicalize().ok()?;
        let actual_url = reqwest::Url::from_file_path(&canonical).ok().map(|url| url.to_string());
        (std::fs::read(canonical).ok()?, actual_url)
    };
    let markup = String::from_utf8(bytes).ok()?;
    let markup = markup.trim_start_matches('\u{feff}');
    if !markup.contains("<svg") { return None; }
    let base = if url.contains("://") || url.starts_with("data:") {
        url.clone()
    } else {
        let path = std::path::Path::new(url.split(['#', '?']).next().unwrap_or(&url));
        format!("file://{}/", path.parent().map(|dir| dir.display().to_string()).unwrap_or_default())
    };
    let mut nested = renderer.load_svg_document_with_base(markup, &base, w, h);
    // Preserve the actual local file used for same-origin DOM checks, independently of the base URL.
    nested.navigation_url = navigation_url;
    nested.document_element().is_some_and(|root| nested.tag_name(root) == Some("svg")).then_some(nested)
}

/// HTML §4.8.7: an `<object>` whose data is an SVG document shows that
/// document (its `contentDocument`, an XML document whose element is the
/// outermost `<svg>`) as its image, sized by the document's natural size
/// (css-images-3 §5.1 then applies `object-fit`). After `content` changed,
/// its current tree becomes the host's image: serialized from the DOM and
/// decoded as a fetched SVG resource is, keeping the host's resource URL
/// for relative references; the host is marked for relayout, as its
/// natural size may have changed. False when the host is gone or `content`
/// has no `<svg>` document element.
pub fn present_embedded_svg_document(doc: &mut types::Document, host: u32, content: &types::Document) -> bool {
    let Some(root) = content.document_element().and_then(|root| content.get_node(root)) else { return false };
    if root.tag != "svg" { return false; }
    let markup = crate::svg::build_inline_svg_source_from_node(root).markup;
    let Some(decoded) = crate::images::decode_image_bytes_ex(markup.as_bytes()) else { return false };
    let Some(node) = doc.get_box_by_id_mut(host) else { return false };
    html::set_decoded_image_on_node(node, decoded);
    dom::mark_layout_dirty(node);
    dom::propagate_dirty_to_root(&mut doc.root, host);
    true
}

/// HTML §4.8.4.3: an `<img>` updates its image data whether or not it is
/// connected, so a `new Image()` or an `<img>` inside a detached subtree (a
/// node built by `innerHTML` and not inserted yet) fetches its source too.
/// Only element images: CSS images of a detached subtree are not rendered.
/// The requests carry no path; a result applies by node id (the pending
/// nodes are searched too), and one whose node is gone applies nowhere.
/// Shared by `start_async_image_fetches_with_loader` and the frame's
/// `schedule_document_images`.
pub(crate) fn collect_detached_element_images(
    doc: &types::Document,
    pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>,
) {
    fn walk(node: &types::WebCore, doc: &types::Document,
        pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>) {
        if node.tag == "img" && node.image_data.is_none() && node.svg_document.is_none() && !node.image_load_failed {
            let preferred = if !node.resolved_src.is_empty() {
                Some(node.resolved_src.clone())
            } else {
                html::image_srcset_source(node).and_then(|srcset| {
                    html::parse_srcset_url_for(srcset, node.attributes.get("sizes").map(String::as_str),
                        doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio)
                        .map(|candidate| html::resolve_url(&candidate, &doc.base_url))
                })
            };
            let request = match preferred {
                Some(url) => Some((types::PendingImageTarget::Element, url)),
                None => html::image_fallback_source(node)
                    .map(|raw| (types::PendingImageTarget::ElementFallback, html::resolve_url(raw, &doc.base_url))),
            };
            if let Some((target, url)) = request
                && is_async_image_url(&url)
                && !pending.iter().any(|(id, _, _, candidate)| *id == node.node_id && *candidate == url)
            {
                pending.push((node.node_id, Vec::new(), target, url));
            }
        }
        for child in &node.children {
            walk(child, doc, pending);
        }
    }
    // Template contents fragments live in their own store, never here.
    for node in doc.pending_nodes.values() {
        walk(node, doc, pending);
    }
}

fn collect_remote_images(
    node: &types::WebCore,
    base_url: &str,
    viewport_w: f32,
    viewport_h: f32,
    device_pixel_ratio: f32,
    path: &mut Vec<usize>,
    pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>,
) {
    let preexisting = pending.len();
    let mut shadow_seen = false;
    // css-backgrounds-3 §2.11.1/§2.11.2: the canvas background's source
    // (the root, or the body it propagates from; the same element paint
    // picks) paints the whole canvas whatever its box size, so a
    // zero-height root (an empty body) still needs its images (WPT
    // compositing `root-element-background-image-transparency-*`).
    let canvas_source = path.is_empty().then(|| renderer::Renderer::canvas_background_source(node)
        .map(|source| source.node_id)).flatten();
    collect_remote_images_inner(node, base_url, viewport_w, viewport_h, device_pixel_ratio,
        path, pending, preexisting, &mut shadow_seen, canvas_source);
}

fn collect_remote_images_inner(
    node: &types::WebCore,
    base_url: &str,
    viewport_w: f32,
    viewport_h: f32,
    device_pixel_ratio: f32,
    path: &mut Vec<usize>,
    pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>,
    preexisting: usize,
    shadow_seen: &mut bool,
    canvas_source: Option<u32>,
) {
    // Light-tree paths are unique. Only caller-supplied requests and this
    // node's requests can collide until a shadow walk reuses a host path.
    let node_start = pending.len();
    let prefix_end = if *shadow_seen { node_start } else { preexisting };
    collect_node_remote_images(node, base_url, viewport_w, viewport_h, device_pixel_ratio,
        path, pending, prefix_end, node_start, canvas_source);
    if let Some(shadow) = node.shadow_root.as_ref() {
        for child in &shadow.children {
            *shadow_seen = true;
            collect_remote_images_inner(child, base_url, viewport_w, viewport_h,
                device_pixel_ratio, path, pending, preexisting, shadow_seen, canvas_source);
        }
    }
    for (i, child) in node.children.iter().enumerate() {
        path.push(i);
        collect_remote_images_inner(child, base_url, viewport_w, viewport_h,
            device_pixel_ratio, path, pending, preexisting, shadow_seen, canvas_source);
        path.pop();
    }
}

/// css-shapes-1 §6: a float's `shape-outside: url(…)` image, unless it is
/// the float's own `src` or first background (already decoded) or a `data:`
/// URL (decoded by float layout). Its pixels stay in the decoded-image cache.
#[inline(never)]
pub(crate) fn push_shape_outside_image(node: &types::WebCore, base_url: &str, path: &[usize],
    pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>) {
    if node.style.box_.float == types::Float::None { return }
    let Some(raw) = layout::shape_outside_url(&node.style.shape_outside) else { return };
    if raw.starts_with("data:") { return }
    let resolved = html::resolve_url(raw, base_url);
    images::cache::register_shape_image_url(raw, &resolved);
    // css-shapes-1 §6: a cross-origin image is fetched in CORS mode, even
    // when the float's own `src` or background already decoded it in
    // no-cors mode (`frame::schedule_streamed_image`); until that fetch
    // allows it, `shape-outside` acts as `none` (`layout::image_float_shape`).
    if loading::is_cross_origin(&resolved, base_url) {
        images::cache::register_cross_origin_shape_image(&resolved);
        if images::cache::shape_image_cors_state(&resolved).flatten().is_none() {
            pending.push((node.node_id, path.to_vec(), types::PendingImageTarget::ShapeOutside, resolved));
        }
        return;
    }
    let own = node.attributes.get("src").map(|src| html::resolve_url(src, base_url));
    let background = (!node.style.background.background_image_url.is_empty())
        .then(|| html::resolve_url(&node.style.background.background_image_url, base_url));
    if own.as_deref() == Some(resolved.as_str()) || background.as_deref() == Some(resolved.as_str())
        || cached_decoded_image_ready(&resolved).is_some() {
        return;
    }
    pending.push((node.node_id, path.to_vec(), types::PendingImageTarget::ShapeOutside, resolved));
}

/// css-pseudo-4 §3.1: the `url()` background layers of a block's
/// `::first-line` style, remote, `data:` or local alike. Paint only reads
/// them from the decoded-image cache
/// (`display_list_builder::push_first_line_background`).
#[inline(never)]
pub(crate) fn push_first_line_images(node: &types::WebCore, base_url: &str, path: &[usize],
    device_pixel_ratio: f32,
    pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>) {
    let Some(first) = node.style.first_line_style.as_deref()
        .or(node.layout.propagated_first_line().map(|style| style.as_ref())) else { return };
    if first.background.background_image_url.is_empty()
        && first.rare().additional_background_layers.is_empty() { return }
    let top = css::property_defs::background_layer_from_style(first);
    for layer in std::iter::once(&top).chain(first.rare().additional_background_layers.iter()) {
        if layer.gradient_type != types::GradientType::None { continue }
        let raw = layer.image_url_for_dpr(device_pixel_ratio);
        if raw.is_empty() { continue }
        push_paint_input(node, html::resolve_url(&raw, base_url), path, types::PendingImageTarget::FirstLine, pending);
    }
}

/// The images paint reads by URL with no node holding their pixels
/// (`PendingImageTarget::PaintInput`), remote, `data:` or local alike. They
/// decode on the resource workers into the decoded-image cache, where paint
/// and layout only look them up (`images::paint_image_ready`,
/// `images::cross_fade_natural_size`):
/// - css-images-4 §2.6: the inputs of `cross-fade()` background layers and
///   of a `cross-fade()` replacing the box (`content`);
/// - css-backgrounds-3 §6.1: the `border-image-source` (its `image-set()`
///   option for the device pixel ratio);
/// - css-lists-3 §3: the list marker's image (`::marker { content }` or
///   `list-style-image`) that `build_list_marker` paints.
/// Nodes without any pay a few empty-field tests.
#[inline(never)]
pub(crate) fn push_paint_inputs(node: &types::WebCore, base_url: &str, path: &[usize],
    device_pixel_ratio: f32, pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>) {
    let border = node.style.border.border_image_source.trim();
    if !border.is_empty() && border != "none" {
        let url = if css::value_parse::is_image_set_source(border) {
            css::property_defs::image_set_choice_for_device_pixel_ratio(border, device_pixel_ratio).map(|(url, _)| url)
        } else {
            css::extract_url(border)
        };
        if let Some(url) = url.filter(|url| !url.is_empty()) {
            push_paint_input(node, html::resolve_url(&url, base_url), path, types::PendingImageTarget::PaintInput, pending);
        }
    }
    let marker_content = node.style.marker_style.as_deref().and_then(|style| match style.rare().content_template.as_slice() {
        [types::GeneratedContentPart::Image(url)] => Some(url.as_str()),
        _ => None,
    });
    if marker_content.is_some() || !node.style.text.list_style_image.is_empty() {
        let (source, _) = css::value_parse::list_style_image_source(&node.style.text.list_style_image);
        let url = marker_content.unwrap_or(source.as_ref());
        if !url.is_empty() && !css::value_parse::is_gradient_image_source(url) {
            push_paint_input(node, html::resolve_url(url, base_url), path, types::PendingImageTarget::PaintInput, pending);
        }
    }
    push_external_svg_references(node, base_url, path, pending);
    let rare = node.style.rare();
    let content = images::content_cross_fade(node);
    let fades = rare.background_cross_fade.iter()
        .chain(rare.additional_background_layers.iter().filter_map(|layer| layer.cross_fade.as_ref()))
        .chain(content.iter());
    for fade in fades {
        for (_, item) in &fade.items {
            let css::property_defs::CrossFadeItem::Url(raw) = item else { continue };
            if raw.is_empty() { continue }
            push_paint_input(node, html::resolve_url(raw, base_url), path, types::PendingImageTarget::PaintInput, pending);
        }
    }
}

/// The other SVG documents an element's `filter: url(doc.svg#id)`,
/// `clip-path: url(doc.svg#id)` or (on an SVG element) `filter` attribute
/// names: queued as paint inputs, so paint and hit testing find them in the
/// decoded-image cache (`display_list_builder::external_filter_document`)
/// and never read or decode during a build. Same-document references
/// resolve against the page's own SVG and are skipped.
#[inline(never)]
fn push_external_svg_references(node: &types::WebCore, base_url: &str, path: &[usize],
    pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>) {
    let mut push = |url: &str| {
        let url = url.trim().trim_matches(|c| c == '"' || c == '\'');
        let Some((resource, fragment)) = url.rsplit_once('#') else { return };
        if resource.is_empty() || fragment.is_empty()
            || images::same_document_mask_fragment(url, base_url).is_some() { return }
        push_paint_input(node, html::resolve_url(resource, base_url), path, types::PendingImageTarget::PaintInput, pending);
    };
    for op in &node.style.effects.css_filter.ops {
        if let types::FilterOp::Url(url) = op { push(url); }
    }
    let url_inner = |value: &str| -> Option<String> {
        let value = value.trim();
        let inner = value.get(..4).filter(|name| name.eq_ignore_ascii_case("url("))
            .and(value.strip_suffix(')')).map(|inner| inner[4..].to_string());
        inner
    };
    if let Some(inner) = node.style.effects.clip_path.source.as_deref().and_then(url_inner) {
        push(&inner);
    }
    if node.svg_tree_path.is_some()
        && let Some(inner) = node.attributes.get("filter").and_then(|value| url_inner(value)) {
        push(&inner);
    }
}

/// Queues one image that paint reads from the decoded-image cache by URL,
/// unless it is already queued for this node. A `PaintInput` is queued even
/// when another document already decoded it: its completion (immediate from
/// the cache) is what relayouts a box whose natural size depends on it
/// (a `cross-fade()` replacement laid out before the input was ready); the
/// scheduler's request key keeps that to one completion per input. Other
/// targets are skipped once decoded.
fn push_paint_input(node: &types::WebCore, resolved: String, path: &[usize], target: types::PendingImageTarget,
    pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>) {
    if !is_async_image_url(&resolved)
        || (target != types::PendingImageTarget::PaintInput && cached_decoded_image_ready(&resolved).is_some())
        || pending.iter().any(|(id, _, queued, url)| *id == node.node_id && *queued == target && *url == resolved) { return }
    pending.push((node.node_id, path.to_vec(), target, resolved));
}

/// css-ui-4 §6.1: the `cursor` images of a node for the device pixel
/// ratio (remote, `data:` or local), decoded into the decoded-image cache for
/// `BrowserView::cursor_image_at`. Nodes with a keyword cursor pay one
/// rare-field test.
#[inline(never)]
pub(crate) fn push_cursor_images(node: &types::WebCore, base_url: &str, path: &[usize],
    device_pixel_ratio: f32,
    pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>) {
    let Some(images) = node.style.rare().cursor_images.as_deref() else { return };
    for candidate in css::property_defs::cursor_image_candidates(images, device_pixel_ratio) {
        if candidate.url.is_empty() { continue }
        push_paint_input(node, html::resolve_url(&candidate.url, base_url), path,
            types::PendingImageTarget::Cursor, pending);
    }
}

// Keep resource-processing temporaries off each recursive traversal frame.
#[inline(never)]
fn collect_node_remote_images(
    node: &types::WebCore,
    base_url: &str,
    viewport_w: f32,
    viewport_h: f32,
    device_pixel_ratio: f32,
    path: &mut Vec<usize>,
    pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>,
    prefix_end: usize,
    node_start: usize,
    canvas_source: Option<u32>,
) {
    let can_paint_resource = node_can_paint_resource(node)
        || (canvas_source == Some(node.node_id) && node.style.text.visibility);
    if let Some(state) = node.content_image.as_ref() {
        if can_paint_resource && state.status == types::ContentImageStatus::Pending && !state.source.is_empty() {
            pending.push((node.node_id, path.clone(), types::PendingImageTarget::ContentImage, state.source.to_string()));
        }
        if can_paint_resource && let Some(document) = &state.svg_document {
            for url in document.pending_external_resources(state.source.as_ref()) {
                pending.push((node.node_id, path.clone(), types::PendingImageTarget::SvgReference, url));
            }
        }
    }
    // A zero-sized inline `<svg>` is still a resource container: its
    // `feImage` sources feed CSS `filter: url()` references.
    if (can_paint_resource || !matches!(node.used_display(), types::Display::None))
        && node.content_image.is_none()
        && let Some(document) = &node.svg_document
    {
        for url in document.pending_external_resources(base_url) {
            pending.push((node.node_id, path.clone(), types::PendingImageTarget::SvgReference, url));
        }
    }
    if can_paint_resource
        && (node.is_image_element() || node.tag == "video")
        && node.image_data.is_none()
    {
        let raw = if node.tag == "video" {
            node.attributes.get("poster").map(|s| s.as_str())
        } else if node.counter_symbol_image {
            // A counter symbol image takes only its primary request
            // (`element_image_result_is_current`); a fallback request for
            // the same URL would also keep the primary from being queued.
            None
        } else {
            html::image_fallback_source(node)
        };
        if let Some(raw) = raw {
            let url = html::resolve_url(raw, base_url);
            if is_async_image_url(&url) {
                pending.push((
                    node.node_id,
                    path.clone(),
                    types::PendingImageTarget::ElementFallback,
                    url,
                ));
            }
        }
        let preferred = if !node.resolved_src.is_empty() {
            Some(node.resolved_src.clone())
        } else if node.tag == "img" {
            html::image_srcset_source(node).and_then(|srcset| {
                html::parse_srcset_url_for(
                    srcset,
                    node.attributes.get("sizes").map(String::as_str),
                    viewport_w,
                    viewport_h,
                    device_pixel_ratio,
                )
                .map(|candidate| html::resolve_url(&candidate, base_url))
            })
        } else {
            None
        };
        if let Some(url) = preferred
            && is_async_image_url(&url)
            && !pending[..prefix_end].iter().chain(&pending[node_start..]).any(|(_, candidate_path, _, candidate)| {
                #[cfg(test)]
                remote_image_walk_tests::record_candidate();
                candidate_path == path && candidate == &url
            })
        {
            pending.push((
                node.node_id,
                path.clone(),
                types::PendingImageTarget::Element,
                url,
            ));
        }
    }
    push_shape_outside_image(node, base_url, path, pending);
    if can_paint_resource {
        push_first_line_images(node, base_url, path, device_pixel_ratio, pending);
        push_paint_inputs(node, base_url, path, device_pixel_ratio, pending);
    }
    push_cursor_images(node, base_url, path, device_pixel_ratio, pending);
    for (layer_index, layer) in node.style.rare().additional_mask_images.iter().enumerate() {
        if !can_paint_resource || layer.url.is_empty() {
            continue;
        }
        let loaded = node
            .mask_images
            .as_ref()
            .and_then(|images| {
                images.has_for_source(
                    layer_index + 1,
                    node.style.mask_source_key(layer_index + 1)?,
                ).then_some(())
            })
            .is_some();
        if loaded && layer.image_set_source.is_none() {
            continue;
        }
        let selected = layer.url_for_dpr(device_pixel_ratio);
        if layer.image_set_source.is_none()
            && images::same_document_mask_fragment(&selected, base_url).is_some() { continue; }
        let resolved = html::resolve_url(&selected, base_url);
        if is_async_image_url(&resolved) {
            pending.push((
                node.node_id,
                path.clone(),
                types::PendingImageTarget::MaskLayer(layer_index),
                resolved,
            ));
        }
    }
    if can_paint_resource
        && (!node.has_background_image(None) || node.style.rare().background_image_set_source.is_some())
        && !node.style.background.background_image_url.is_empty()
    {
        let selected = node.style.background_image_url_for_dpr(device_pixel_ratio);
        let resolved = html::resolve_url(&selected, base_url);
        let url = resolved.as_str();
        if is_async_image_url(url) {
            pending.push((
                node.node_id,
                path.clone(),
                types::PendingImageTarget::Background,
                url.to_string(),
            ));
        }
    }
    for (layer_index, layer) in node
        .style
        .rare()
        .additional_background_layers
        .iter()
        .enumerate()
    {
        if layer.image_url.is_empty() {
            continue;
        }
        let loaded = node.has_background_image(Some(layer_index));
        if loaded && layer.image_set_source.is_none() {
            continue;
        }
        let selected = layer.image_url_for_dpr(device_pixel_ratio);
        let resolved = html::resolve_url(&selected, base_url);
        let url = resolved.as_str();
        if can_paint_resource && is_async_image_url(url) {
            pending.push((
                node.node_id,
                path.clone(),
                types::PendingImageTarget::BackgroundLayer(layer_index),
                url.to_string(),
            ));
        }
    }
    if can_paint_resource
        && (node
            .mask_images
            .as_ref()
            .and_then(|images| images.has_for_source(0, node.style.mask_source_key(0)?).then_some(()))
            .is_none()
            || node.style.rare().mask_image_set_source.is_some())
        && !node.style.rare().mask_image_url.is_empty()
    {
        let selected = node.style.mask_image_url_for_dpr(device_pixel_ratio);
        let resolved = html::resolve_url(&selected, base_url);
        let url = resolved.as_str();
        if is_async_image_url(url) && (node.style.rare().mask_image_set_source.is_some()
            || images::same_document_mask_fragment(&selected, base_url).is_none()) {
            pending.push((
                node.node_id,
                path.clone(),
                types::PendingImageTarget::Mask,
                url.to_string(),
            ));
        }
    }
}

#[cfg(test)]
mod remote_image_walk_tests {
    use super::*;

    thread_local! {
        static CANDIDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn record_candidate() {
        CANDIDATES.with(|count| count.set(count.get() + 1));
    }

    fn measured<T>(run: impl FnOnce() -> T) -> (T, usize) {
        struct Restore(usize);
        impl Drop for Restore {
            fn drop(&mut self) { CANDIDATES.with(|count| count.set(self.0)); }
        }
        let _restore = Restore(CANDIDATES.with(|count| count.replace(0)));
        let result = run();
        (result, CANDIDATES.with(std::cell::Cell::get))
    }

    fn original_walk(node: &types::WebCore, path: &mut Vec<usize>,
        pending: &mut Vec<(u32, Vec<usize>, types::PendingImageTarget, String)>, dpr: f32,
    ) {
        collect_node_remote_images(node, "https://example.test/page.html", 320.0, 240.0,
            dpr, path, pending, 0, 0, None);
        if let Some(shadow) = &node.shadow_root {
            for child in &shadow.children { original_walk(child, path, pending, dpr); }
        }
        for (index, child) in node.children.iter().enumerate() {
            path.push(index);
            original_walk(child, path, pending, dpr);
            path.pop();
        }
    }

    fn pending_image(id: u32, fallback: &str, preferred: &str) -> types::WebCore {
        let mut node = types::WebCore::new("img");
        node.node_id = id;
        node.attributes.insert("src", fallback);
        node.resolved_src = format!("https://example.test/{preferred}");
        node
    }

    #[test]
    fn remote_image_unique_paths_avoid_quadratic_duplicate_search() {
        let mut root = types::WebCore::new("div");
        // Numeric IDs and URLs may repeat: the request path, not the ID, is
        // the existing deduplication boundary.
        root.children = (0..1024).map(|_| pending_image(7, "/fallback.png", "preferred.png")).collect();
        let mut expected = Vec::new();
        let (_, old_candidates) = measured(|| original_walk(&root, &mut vec![3], &mut expected, 1.0));
        let mut actual = Vec::new();
        let mut path = vec![3];
        let (_, new_candidates) = measured(|| collect_remote_images(&root,
            "https://example.test/page.html", 320.0, 240.0, 1.0, &mut path, &mut actual));
        assert_eq!(actual, expected);
        assert_eq!(actual.len(), 2048);
        assert_eq!(path, [3]);
        assert_eq!(old_candidates, 1024 * 1024);
        assert_eq!(new_candidates, 1024);
        for (index, pair) in actual.chunks_exact(2).enumerate() {
            assert_eq!(pair[0].1, [3, index]);
            assert_eq!(pair[1].1, [3, index]);
            assert!(matches!(pair[0].2, types::PendingImageTarget::ElementFallback));
            assert!(matches!(pair[1].2, types::PendingImageTarget::Element));
        }
    }

    #[test]
    fn remote_image_duplicate_search_preserves_seeded_requests_and_shadow_collisions() {
        for (shadow, seeded) in [false, true].into_iter()
            .flat_map(|shadow| [false, true].map(|seeded| (shadow, seeded))) {
            let mut doc = parse_html("<div id=host></div>");
            let id = doc.get_element_by_id("host").unwrap();
            if shadow { doc.attach_shadow(id, types::ShadowMode::Open).unwrap(); }
            let host = doc.find_webcore_mut(id).unwrap();
            host.children = vec![pending_image(20, "/fallback.png", "preferred.png"),
                pending_image(20, "/same.png", "same.png")];
            if let Some(shadow) = &mut host.shadow_root {
                let mut branch = types::WebCore::new("div");
                branch.children.push(pending_image(21, "/shadow.png", "preferred.png"));
                shadow.children = vec![branch, pending_image(22, "/same.png", "same.png")];
            }
            let seed = if seeded { vec![(99, vec![7, 0], types::PendingImageTarget::Background,
                "https://example.test/preferred.png".to_owned()),
                (98, vec![7], types::PendingImageTarget::Mask,
                "https://example.test/same.png".to_owned())] } else { Vec::new() };
            let mut expected = seed.clone();
            original_walk(host, &mut vec![7], &mut expected, 2.0);
            let mut actual = seed.clone();
            let mut path = vec![7];
            collect_remote_images(host, "https://example.test/page.html", 320.0, 240.0,
                2.0, &mut path, &mut actual);
            assert_eq!(actual, expected, "shadow={shadow}, seeded={seeded}");
            assert_eq!(&actual[..seed.len()], seed.as_slice());
            assert_eq!(path, [7]);
            assert_eq!(actual.iter().filter(|(owner, _, target, _)| *owner == 20
                && matches!(target, types::PendingImageTarget::Element)).count(),
                usize::from(!shadow && !seeded),
                "a shadow descendant can share the later light child's path");
            if shadow && seeded {
                assert!(!actual.iter().any(|(owner, _, target, _)| [21, 22].contains(owner)
                    && matches!(target, types::PendingImageTarget::Element)));
            }
        }
    }

    #[test]
    fn remote_image_fission_preserves_shadow_light_paths_selection_and_request_order() {
        for dpr in [1.0, 2.0] {
            for visible in [true, false] {
                let mut doc = parse_html("<div id=host></div>");
                let id = doc.get_element_by_id("host").unwrap();
                doc.attach_shadow(id, types::ShadowMode::Open).unwrap();
                let image = |id, source: &str| {
                    let mut node = types::WebCore::new("img");
                    node.node_id = id;
                    node.attributes.insert("src", source);
                    node.resolved_src = "https://example.test/preferred.png".into();
                    node
                };
                let host = doc.find_webcore_mut(id).unwrap();
                let style = std::sync::Arc::make_mut(&mut host.style);
                style.text.visibility = visible;
                css::apply_property(style, "background-image", "url('/back.png'),url('/second.png')");
                css::apply_property(style, "mask-image", "url('/mask.svg'),url('/second-mask.svg')");
                let mut selected = image(100, "/fallback.png");
                selected.resolved_src.clear();
                selected.attributes.insert("srcset", "/small.png 1x,/large.png 2x");
                host.shadow_root.as_mut().unwrap().children = vec![selected, image(101, "/shadow.png")];
                host.children = vec![image(102, "/light.png")];
                let mut path = vec![7, 9];
                let mut actual = Vec::new();
                collect_remote_images(host, "https://example.test/page.html", 320.0, 240.0,
                    dpr, &mut path, &mut actual);
                assert_eq!(path, [7, 9]);
                let mut expected = Vec::new();
                original_walk(host, &mut vec![7, 9], &mut expected, dpr);
                assert_eq!(actual, expected);
                let elements: Vec<_> = actual.iter().filter(|(_, _, target, _)| matches!(target,
                    types::PendingImageTarget::Element | types::PendingImageTarget::ElementFallback))
                    .map(|(id, path, _, url)| (*id, path.clone(), url.as_str())).collect();
                assert_eq!(elements, vec![
                    (100, vec![7, 9], "https://example.test/fallback.png"),
                    (100, vec![7, 9], if dpr == 1.0 { "https://example.test/small.png" } else { "https://example.test/large.png" }),
                    (101, vec![7, 9], "https://example.test/shadow.png"),
                    (101, vec![7, 9], "https://example.test/preferred.png"),
                    (102, vec![7, 9, 0], "https://example.test/light.png"),
                    (102, vec![7, 9, 0], "https://example.test/preferred.png"),
                ]);
                if visible {
                    assert!(actual.iter().any(|(_, _, target, _)| matches!(target, types::PendingImageTarget::Mask)));
                    assert!(actual.iter().any(|(_, _, target, _)| matches!(target, types::PendingImageTarget::BackgroundLayer(_))));
                } else {
                    assert!(actual.iter().all(|(owner, _, _, _)| *owner != id),
                        "hidden owner must not prune independently visible descendants");
                }
            }
        }
    }
}

fn node_can_paint_resource(node: &types::WebCore) -> bool {
    if matches!(node.used_display(), types::Display::None) || !node.style.text.visibility {
        return false;
    }
    let rect = node.layout.border_rect;
    let has_layout = node.layout.last_containing_width > 0.0
        || node.layout.content_rect.w > 0.0
        || node.layout.content_rect.h > 0.0
        || node.layout.margin_rect.w > 0.0
        || node.layout.margin_rect.h > 0.0;
    if !has_layout || (rect.w > 0.0 && rect.h > 0.0) {
        return true;
    }
    // Intrinsic dimensions are unknown until decoding starts. An auto-sized
    // image can have zero width and height after its first layout.
    node.content_image.as_ref().is_some_and(|image|
        image.status == types::ContentImageStatus::Pending && !image.source.is_empty())
        || node.is_image_element()
        && image_source_is_known(node)
        && (rect.w > 0.0 || (node.image_width == 0 && node.image_height == 0))
}

fn image_source_is_known(node: &types::WebCore) -> bool {
    !node.resolved_src.is_empty() || html::image_fallback_source(node).is_some()
}

fn is_async_image_url(url: &str) -> bool {
    url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("data:")
        || url.starts_with('/')
        || url.starts_with("./")
        || !url.is_empty()
}

fn resolve_css_url(base: &str, href: &str) -> String {
    html::resolve_url(href, base)
}

/// Return a shared `reqwest::blocking::Client` with browser-like defaults.
/// Handles gzip/brotli/deflate decompression and redirects automatically.
/// Only sets shared headers (UA, Accept-Language, Sec-CH-UA); callers should
/// add request-specific headers (Accept, Sec-Fetch-Dest, etc.) per request.
/// Clones retain the connection pool across resources and navigations.
pub fn http_client() -> reqwest::blocking::Client {
    static CLIENT: std::sync::LazyLock<reqwest::blocking::Client> =
        std::sync::LazyLock::new(|| build_http_client(false));
    CLIENT.clone()
}

/// Build the shared HTTP clients on a background thread. Construction starts
/// the transport runtime and reads system proxy and TLS settings; a view
/// starts it at creation so its first navigation does not wait for it.
pub fn prewarm_http_clients() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("webcore-http-init".into()).spawn(|| {
            let _ = http_client();
            let _ = http_client_lenient();
            let _ = native_root_store();
        });
    });
}

/// Lenient client that accepts certs where the base domain (without www.)
/// is in the SAN but the exact subdomain isn't — matches Chrome behaviour
/// for shared-hosting certs.
pub fn http_client_lenient() -> reqwest::blocking::Client {
    static CLIENT: std::sync::LazyLock<reqwest::blocking::Client> =
        std::sync::LazyLock::new(|| build_http_client(true));
    CLIENT.clone()
}

pub(crate) fn http_error_message(error: &reqwest::Error) -> String {
    use std::fmt::Write;
    let category = if error.is_timeout() { "timeout" }
        else if error.is_connect() { "connection" }
        else if error.is_builder() { "request setup" }
        else if error.is_body() { "response body" }
        else { "request" };
    let mut message = format!("{category}: {error}");
    let mut source = std::error::Error::source(error);
    // Preserve transport details without allowing an unbounded error chain.
    for _ in 0..8 {
        let Some(cause) = source else { break };
        let _ = write!(message, ": {cause}");
        source = cause.source();
    }
    message
}

#[cfg(test)]
mod http_error_tests {
    #[test]
    fn http_error_message_preserves_request_setup_source() {
        let error = reqwest::blocking::Client::new().get("http://[").build().unwrap_err();
        let message = super::http_error_message(&error);
        assert!(message.starts_with("request setup:"), "{message}");
        let cause = std::error::Error::source(&error).unwrap().to_string();
        assert!(message.contains(&cause), "{message}");
        assert_ne!(message, error.to_string());
    }

    #[test]
    fn http_error_message_preserves_refused_connection_source() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let client = reqwest::blocking::Client::builder().no_proxy()
            .timeout(std::time::Duration::from_secs(2)).build().unwrap();
        let error = client.get(format!("http://{address}/")).send().unwrap_err();
        let message = super::http_error_message(&error);
        assert!(message.starts_with("connection:"), "{message}");
        let mut source = std::error::Error::source(&error);
        let mut causes = 0;
        while let Some(cause) = source {
            assert!(message.contains(&cause.to_string()), "{message}");
            causes += 1;
            source = cause.source();
        }
        assert!(causes > 0);
    }
}

/// Native trust roots, loaded once. Reading the platform store can take
/// hundreds of milliseconds (the macOS keychain trust settings scan), so it
/// runs on the prewarm thread and only a TLS handshake ever waits for it.
fn native_root_store() -> &'static Result<std::sync::Arc<rustls::RootCertStore>, String> {
    static ROOTS: std::sync::OnceLock<Result<std::sync::Arc<rustls::RootCertStore>, String>> =
        std::sync::OnceLock::new();
    ROOTS.get_or_init(|| {
        let loaded = rustls_native_certs::load_native_certs();
        let mut store = rustls::RootCertStore::empty();
        let (valid, invalid) = store.add_parsable_certificates(loaded.certs);
        if valid == 0 && invalid > 0 {
            return Err(if loaded.errors.is_empty() {
                "zero valid certificates found in native root store".to_string()
            } else {
                loaded.errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
            });
        }
        Ok(std::sync::Arc::new(store))
    })
}

fn tls_crypto_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    rustls::crypto::CryptoProvider::get_default().cloned()
        .unwrap_or_else(|| std::sync::Arc::new(rustls::crypto::ring::default_provider()))
}

/// WebPKI verification against the native roots, resolved at the first
/// certificate check instead of at client construction.
#[derive(Debug)]
struct NativeRootsVerifier {
    provider: std::sync::Arc<rustls::crypto::CryptoProvider>,
    verifier: std::sync::OnceLock<Result<std::sync::Arc<rustls::client::WebPkiServerVerifier>, String>>,
}

impl NativeRootsVerifier {
    fn verifier(&self) -> Result<&std::sync::Arc<rustls::client::WebPkiServerVerifier>, rustls::Error> {
        self.verifier.get_or_init(|| {
            let roots = native_root_store().clone()?;
            rustls::client::WebPkiServerVerifier::builder_with_provider(roots, self.provider.clone())
                .build().map_err(|error| error.to_string())
        }).as_ref().map_err(|error| rustls::Error::General(error.clone()))
    }
}

impl rustls::client::danger::ServerCertVerifier for NativeRootsVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        self.verifier()?.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss,
            &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss,
            &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// reqwest's rustls configuration (provider, all versions, SNI, h2 then
/// http/1.1 ALPN) with root loading deferred to the first handshake.
fn verified_tls_config() -> rustls::ClientConfig {
    let provider = tls_crypto_provider();
    let mut config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(rustls::ALL_VERSIONS)
        .expect("rustls protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(std::sync::Arc::new(NativeRootsVerifier {
            provider, verifier: std::sync::OnceLock::new(),
        }))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    config
}

fn build_http_client(accept_invalid_certs: bool) -> reqwest::blocking::Client {
    let ua = build_user_agent();
    let ch_ua = sec_ch_ua();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("Accept-Language", "en-US,en;q=0.9".parse().unwrap());
    headers.insert("Sec-CH-UA", ch_ua.parse().unwrap());
    headers.insert("Sec-CH-UA-Mobile", "?0".parse().unwrap());
    headers.insert("Sec-CH-UA-Platform", platform_hint().parse().unwrap());
    let builder = reqwest::blocking::Client::builder();
    #[cfg(any(test, feature = "replay"))]
    let builder = replay_runner::configure_wpt_http_client(builder);
    // The lenient client verifies nothing, so it needs no roots at all.
    let builder = if accept_invalid_certs {
        builder.danger_accept_invalid_certs(true).tls_built_in_root_certs(false)
    } else {
        builder.use_preconfigured_tls(verified_tls_config())
    };
    builder
        .user_agent(ua)
        .default_headers(headers)
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .expect("failed to build HTTP client")
}

/// Fetch a document, returning its text and the URL it actually came FROM.
///
/// ⛔ The second value is the point. A redirect is the normal case on the web
/// — bare domain to `www`, `http` to `https`, one domain to another — and the
/// document's base URL is the FINAL url, not the requested one (HTML §2.4.1,
/// "document base URL"). Resolving relative `<link>` and `<img>` against the
/// requested URL sends every subresource to the old host, where they redirect
/// to that site's homepage: the "stylesheet" that comes back is HTML, and the
/// page renders with no author CSS at all.
pub fn fetch_document(url: &str) -> Result<(String, String), String> {
    if let Some(path) = url.strip_prefix("file://") {
        let path = path.split('?').next().unwrap_or(path);
        let path = path.split('#').next().unwrap_or(path);
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        return Ok((text, url.to_string()));
    }
    let resp = http_client().get(url).send().map_err(|e| http_error_message(&e))?;
    let final_url = resp.url().to_string();
    let text = resp.text().map_err(|e| http_error_message(&e))?;
    Ok((text, final_url))
}

fn fetch_text(url: &str) -> Result<String, String> {
    if url.starts_with("data:") {
        return loading::fetch_text_resource(url, None);
    }
    // ⛔ `file://` is read from disk, not sent to the HTTP client. A document
    // opened from the filesystem loads its stylesheets the same way a browser
    // does; handing the URL to reqwest failed silently and the page rendered
    // with no author CSS at all.
    if let Some(path) = url.strip_prefix("file://") {
        let path = path.split('?').next().unwrap_or(path);
        let path = path.split('#').next().unwrap_or(path);
        return std::fs::read_to_string(path).map_err(|e| e.to_string());
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        let path = url.split('?').next().unwrap_or(url);
        let path = path.split('#').next().unwrap_or(path);
        return std::fs::read_to_string(path).map_err(|e| e.to_string());
    }
    let do_fetch = |client: &reqwest::blocking::Client| -> Result<Vec<u8>, String> {
        let resp = client
            .get(url)
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header("Sec-Fetch-Dest", "document")
            .header("Sec-Fetch-Mode", "navigate")
            .header("Sec-Fetch-Site", "none")
            .header("Sec-Fetch-User", "?1")
            .header("Upgrade-Insecure-Requests", "1")
            .send()
            .map_err(|e| http_error_message(&e))?;
        let bytes = resp.bytes().map_err(|e| http_error_message(&e))?;
        Ok(bytes.to_vec())
    };
    // Try strict TLS first; on failure or empty response, retry with lenient
    // cert validation (matches Chrome behaviour for shared-hosting certs where
    // the base domain is in the SAN but www. subdomain isn't).
    let bytes = match do_fetch(&http_client()) {
        Ok(b) if !b.is_empty() => b,
        _ => do_fetch(&http_client_lenient())?,
    };
    decode_text(&bytes)
}

/// Decode bytes to a String, trying UTF-8 first, then falling back to
/// encoding_rs for Latin-1 / Windows-1252 / etc.
fn decode_text(bytes: &[u8]) -> Result<String, String> {
    match String::from_utf8(bytes.to_vec()) {
        Ok(s) => Ok(s),
        Err(_) => {
            // Try common fallback encodings
            let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
            Ok(cow.into_owned())
        }
    }
}
