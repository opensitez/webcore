use baby_js::{Context, DebugAction, DebugReason};
use std::cell::RefCell;
use std::rc::Rc;

use super::replay_position;

/// An exception observed at a statement boundary before propagation.
pub struct ReplayException {
    pub reason: String,
    pub task: &'static str,
    /// Innermost frame first.
    pub frames: Vec<ReplayDebugFrame>,
}

pub struct ReplayDebugFrame {
    pub location: Option<replay_position::Where>,
    /// Visible bindings, with an absent value for a binding in its TDZ.
    pub variables: Vec<(Rc<str>, Option<String>)>,
}

type Observer = Rc<dyn Fn(&ReplayException)>;

thread_local! {
    static OBSERVER: RefCell<Option<Observer>> = RefCell::new(None);
}

/// Observe exceptions in page replays started by `run` on this thread.
pub fn with_exception_debugger<T>(
    observer: impl Fn(&ReplayException) + 'static,
    run: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<Observer>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OBSERVER.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(OBSERVER.with(|slot| slot.borrow_mut().replace(Rc::new(observer))));
    run()
}

/// Observe exceptions through the debugger owned by the shared runtime.
pub(crate) fn attach_exception_debugger(
    context: &mut Context,
    task: Rc<std::cell::Cell<&'static str>>,
) {
    let Some(observer) = OBSERVER.with(|slot| slot.borrow().clone()) else {
        return;
    };
    context.set_debugger(move |frame| {
        if let DebugReason::Exception(reason) = frame.reason {
            let (_, round) = replay_position::raw();
            let frames = frame
                .stack
                .iter()
                .map(|entry| ReplayDebugFrame {
                    location: entry.location.map(|location| replay_position::Where {
                        script: location.script as usize,
                        line: location.line,
                        column: location.column,
                        round,
                        snippet: location.snippet.to_string(),
                    }),
                    variables: entry
                        .bindings
                        .iter()
                        .map(|(name, value)| {
                            (name.clone(), value.as_ref().map(ToString::to_string))
                        })
                        .collect(),
                })
                .collect::<Vec<_>>();
            observer(&ReplayException {
                reason: reason.to_string(),
                task: task.get(),
                frames,
            });
        }
        DebugAction::Run
    });
    context
        .debugger_options()
        .expect("installed debugger")
        .set_pause_on_exceptions(true);
}
