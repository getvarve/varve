//! C interface of Varve's services, for the native apps.
//!
//! The pattern of Wii Disc Drawer's `drawer-ffi`: methods by name, JSON in
//! and out, so the services' serde types are the one contract and the app
//! reads them with `Codable`. Varve's methods talk to database servers, so
//! calls are asynchronous, can be cancelled, and the core sends events
//! (see `include/varve.h`):
//!
//! - [`varve_init`] starts the core once per process.
//! - [`varve_call`] starts a method and returns a call id at once; the
//!   callback gets the answer, `{"ok": ...}` or `{"error": ...}`, from a
//!   thread of the core.
//! - [`varve_cancel`] cancels a call; it then answers `cancelled`.
//! - [`varve_set_event_handler`] sets where events go.
//! - [`varve_free`] frees what [`varve_init`] returned.
//! - [`varve_shutdown`] forgets cached secrets before the app quits.
//!
//! Every method is in [`api`], where it is plain Rust and tested without
//! going through C.

#![allow(unsafe_code)]

pub mod api;
pub mod connections;
pub mod demo;
pub mod objects;
pub mod ported;
pub mod queries;
pub mod sql_syntax;

use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};

use crate::api::{Core, Events, StartConfig, failure_answer};

/// Gets the answer of a call: `context` as given to [`varve_call`], and the
/// answer text, valid only during the callback (copy it).
pub type VarveDone = extern "C" fn(context: *mut c_void, answer: *const c_char);

/// Gets an event: `context` as given to [`varve_set_event_handler`], and
/// `{"event": name, "payload": ...}`, valid only during the callback.
pub type VarveEvent = extern "C" fn(context: *mut c_void, event: *const c_char);

static EVENTS: OnceLock<Arc<Events>> = OnceLock::new();
static CORE: OnceLock<Arc<Core>> = OnceLock::new();

fn events() -> &'static Arc<Events> {
    EVENTS.get_or_init(|| Arc::new(Events::default()))
}

/// A pointer the core may hand to another thread. The app promises (in the
/// header) that `context` stays valid until its callback ran.
struct SendPtr(*mut c_void);
// SAFETY: the pointer is only passed back to the app's callback, which the
// app wrote to run on any thread.
unsafe impl Send for SendPtr {}
// SAFETY: as above; the core never reads through it.
unsafe impl Sync for SendPtr {}

impl SendPtr {
    /// The pointer. A method, so closures capture the whole `SendPtr` (which
    /// is `Send`) rather than its raw pointer field.
    fn get(&self) -> *mut c_void {
        self.0
    }
}

/// Starts the core with the JSON `config` (`{"appVersion": "0.5.0",
/// "dataDir": "/path", "memorySecrets": false}`; `dataDir` and
/// `memorySecrets` are optional). Returns `{"ok": null}` or `{"error":
/// ...}`; free it with [`varve_free`]. A second call answers
/// `alreadyStarted` and changes nothing.
///
/// # Safety
///
/// `config` must be a valid NUL-terminated string, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn varve_init(config: *const c_char) -> *mut c_char {
    // SAFETY: the caller promises a valid string or null.
    let text = unsafe { read_str(config) };
    let answer = catch_unwind(AssertUnwindSafe(|| {
        let Some(text) = text else {
            return failure_answer("badRequest", "the config must be a UTF-8 string");
        };
        let config: StartConfig = match serde_json::from_str(&text) {
            Ok(config) => config,
            Err(error) => return failure_answer("badRequest", &error.to_string()),
        };
        start(config)
    }))
    .unwrap_or_else(|_| failure_answer("internal", "the core stopped unexpectedly"));
    into_c_string(answer)
}

fn start(config: StartConfig) -> String {
    if CORE.get().is_some() {
        return failure_answer("alreadyStarted", "the core is already running");
    }
    varve_services::init_tracing();
    varve_services::ensure_crypto_provider();
    match Core::start(config, Arc::clone(events())) {
        Ok(core) => {
            if CORE.set(Arc::new(core)).is_err() {
                return failure_answer("alreadyStarted", "the core is already running");
            }
            api::answer(Ok(serde_json::Value::Null))
        }
        Err(failure) => api::answer(Err(failure.into())),
    }
}

/// Starts `method` with the JSON `request` and returns its call id (never
/// 0). `done` gets the answer from a thread of the core, exactly once, also
/// for bad input (then the id is 0 and `done` runs before this returns).
///
/// # Safety
///
/// `method` and `request` must be valid NUL-terminated UTF-8 strings, or
/// null. `context` is passed to `done` as it is and must stay valid until
/// `done` ran; `done` must be safe to call on any thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn varve_call(
    method: *const c_char,
    request: *const c_char,
    done: VarveDone,
    context: *mut c_void,
) -> u64 {
    // SAFETY: the caller promises valid strings or null.
    let method = unsafe { read_str(method) };
    // SAFETY: as above.
    let request = unsafe { read_str(request) };
    let context = SendPtr(context);
    let reply = move |text: String| {
        let text = to_c_string(text);
        done(context.get(), text.as_ptr());
    };
    let (Some(method), Some(request)) = (method, request) else {
        reply(failure_answer(
            "badRequest",
            "the method and the request must be UTF-8 strings",
        ));
        return 0;
    };
    let Some(core) = CORE.get() else {
        reply(failure_answer("notStarted", "call varve_init first"));
        return 0;
    };
    // A panic while spawning loses `reply` with it; the id 0 tells the app
    // that no answer will come.
    catch_unwind(AssertUnwindSafe(|| {
        let core = Arc::clone(core);
        core.spawn_call(method, request, reply)
    }))
    .unwrap_or_default()
}

/// Cancels call `id`; its callback then gets the error kind `cancelled`,
/// unless it already finished. Unknown ids are ignored.
#[unsafe(no_mangle)]
pub extern "C" fn varve_cancel(id: u64) {
    if let Some(core) = CORE.get() {
        core.cancel(id);
    }
}

/// Sets where events go, replacing the earlier handler; a null `handler`
/// removes it. Events come from threads of the core.
///
/// # Safety
///
/// `context` is passed to `handler` as it is and must stay valid until the
/// handler is replaced or removed; `handler` must be safe to call on any
/// thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn varve_set_event_handler(
    handler: Option<VarveEvent>,
    context: *mut c_void,
) {
    let context = SendPtr(context);
    events().set(handler.map(|handler| {
        Box::new(move |text: &str| {
            let text = to_c_string(text.to_string());
            handler(context.get(), text.as_ptr());
        }) as api::EventHandler
    }));
}

/// Forgets cached secrets and TLS keys; call it when the app quits.
#[unsafe(no_mangle)]
pub extern "C" fn varve_shutdown() {
    if let Some(core) = CORE.get() {
        core.shutdown();
    }
}

/// Frees text returned by [`varve_init`]. Null is ignored.
///
/// # Safety
///
/// `text` must come from [`varve_init`] and must not be used or freed again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn varve_free(text: *mut c_char) {
    if !text.is_null() {
        // SAFETY: the pointer came from CString::into_raw and is freed once.
        drop(unsafe { CString::from_raw(text) });
    }
}

/// Reads a C string, or `None` for null or invalid UTF-8.
///
/// # Safety
///
/// `s` must be null or a valid NUL-terminated string.
unsafe fn read_str(s: *const c_char) -> Option<String> {
    if s.is_null() {
        return None;
    }
    // SAFETY: checked for null; the caller promises a NUL-terminated string.
    unsafe { CStr::from_ptr(s) }
        .to_str()
        .ok()
        .map(str::to_string)
}

fn to_c_string(text: String) -> CString {
    // JSON escapes NUL as \u0000, so there is none; replace any to be safe.
    let text = if text.contains('\0') {
        text.replace('\0', "\\u0000")
    } else {
        text
    };
    CString::new(text).unwrap_or_default()
}

fn into_c_string(text: String) -> *mut c_char {
    to_c_string(text).into_raw()
}

#[cfg(test)]
mod tests;
