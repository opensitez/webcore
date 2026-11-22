use std::cell::RefCell;

use baby_js::{Context, Control, EvalError, ScopedHost, Value, Vm, VmResult};

/// Runs popup setup and tasks inside a child realm of the existing opener VM.
/// The Rust dispatch callback and document borrows last only for one entry.
pub(super) struct HostedPopupContext {
    entry: Value,
    enter_host: ScopedHost,
    dispatch: Value,
}

impl HostedPopupContext {
    pub(super) fn create(driver: &mut Context) -> Result<Self, EvalError> {
        let host = vm_result(driver.create_host_realm())?;
        let source = Value::String("(function (enter) { return enter(); })".into());
        let entry = vm_result(Vm::call_method(driver, &host, "evalScript", vec![source]))?;
        let enter_host = ScopedHost::default();
        let dispatch = enter_host.function(driver, "enterPopup", 0, "enterPopup");
        let context = Self { entry, enter_host, dispatch };
        context.run(driver, |popup| {
            popup.eval_ecmascript("delete globalThis.$262;")
        })??;
        Ok(context)
    }

    pub(super) fn run<T>(
        &self, driver: &mut Context, action: impl FnOnce(&mut Context) -> T,
    ) -> Result<T, EvalError> {
        let action = RefCell::new(Some(action));
        let outcome = RefCell::new(None);
        self.enter_host.with_dispatch(
            |popup, _, _, _| {
                let action = action.borrow_mut().take()
                    .ok_or_else(|| Control::Bail("popup task entered more than once".into()))?;
                outcome.replace(Some(action(popup)));
                Ok(Value::Undefined)
            },
            || driver.call(&self.entry, vec![self.dispatch.clone()]),
        )?;
        outcome.into_inner().ok_or_else(|| EvalError::Unsupported("popup task did not enter its realm".into()))
    }
}

fn vm_result(result: VmResult<Value, Value>) -> Result<Value, EvalError> {
    match result {
        Ok(value) => Ok(value),
        Err(Control::Throw(value)) => Err(EvalError::Exception(value)),
        Err(Control::Bail(reason)) => Err(EvalError::Unsupported(reason)),
        Err(Control::Halt) => Err(EvalError::Stopped),
        Err(_) => Err(EvalError::Unsupported("unexpected popup realm control flow".into())),
    }
}
