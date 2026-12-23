//! Run Again and Stop Here: a failed run or test is debugged once more, until the exception
//! that ended it is raised. While it is looked for, the user's breakpoints are out of the
//! debugger (nothing saved changes); from the stop on it is a session like any other.

use super::*;
use dap::exceptions::is_failure;
use i18n::tr;

impl DebugModel {
    /// An exception nothing in the program handles stopped it: the failure looked for, or one
    /// raised and handled by a library on the way there.
    pub(super) fn check_failure(&mut self, thread: i64, text: Option<String>, repeat: Repeat, cx: &mut Context<Self>) {
        let Some(s) = &self.session else { return };
        let info = s.client.request("exceptionInfo", json!({"threadId": thread}));
        cx.spawn(async move |this, cx| {
            let info = info.await;
            let _ = this.update(cx, |this, cx| {
                if this.state().is_none_or(|s| s == State::Ended) {
                    return;
                }
                let found = match &info {
                    Ok(Ok(v)) => {
                        let ty = v.pointer("/details/typeName").or_else(|| v.get("exceptionId")).and_then(Value::as_str).unwrap_or("");
                        let (name, uncaught) = exception_name(ty);
                        is_failure(repeat.exception.as_deref(), name, uncaught)
                    }
                    // Without a word about it, better to stop once too often.
                    _ => true,
                };
                if !found {
                    return this.request("continue", json!({"threadId": thread}), cx);
                }
                this.hunted = None;
                cx.emit(DebugEvent::RestoreBreakpoints);
                this.send_exception_breakpoints(cx);
                this.stopped(thread, text, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The program ended without a stop at the failure: say so.
    pub(super) fn not_repeated(&mut self, code: Option<i64>, cx: &mut Context<Self>) {
        if self.hunted.take().is_none() {
            return;
        }
        let text = match code {
            Some(0) => tr("The failure did not happen again"),
            _ => tr("It failed again, but the debugger did not see the exception: it may be raised in another process or in native code"),
        };
        self.info(text);
        cx.emit(DebugEvent::Toast(text.into(), false));
    }
}
