//! Tests of the C functions and of the methods behind them.

use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use varve_records::{ConnectionInput, PERSONAL_WORKSPACE};

use crate::demo;
use varve_services::mcp::McpHost;

use super::*;
use crate::api::{Core, EventHost, Events, StartConfig};

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

/// A core of its own in a fresh data directory, with secrets in memory.
fn core() -> (Arc<Core>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let core = Core::start(
        StartConfig {
            app_version: "9.9.9".into(),
            data_dir: Some(dir.path().to_path_buf()),
            memory_secrets: true,
        },
        Arc::new(Events::default()),
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    (Arc::new(core), dir)
}

#[test]
fn app_info_reports_version_and_data_dir() {
    let (core, dir) = core();
    let answer = parse(&core.call_blocking("app_info", "{}"));
    assert_eq!(answer["ok"]["version"], "9.9.9");
    assert_eq!(answer["ok"]["dataDir"], dir.path().display().to_string());
    assert_eq!(answer["ok"]["extensions"], json!([]));
}

#[test]
fn a_new_data_dir_has_an_empty_tree() {
    let (core, _dir) = core();
    let answer = parse(&core.call_blocking("tree", "null"));
    assert_eq!(
        answer["ok"],
        json!({ "folders": [], "connections": [], "queries": [] })
    );
    let answer = parse(&core.call_blocking("workspace_tree", ""));
    assert_eq!(answer["ok"], json!([]));
}

#[test]
fn workspace_tree_nests_and_filters_what_the_services_stored() {
    let (core, _dir) = core();
    let services = &core.services;
    let folder = services
        .create_folder(None, "Webshop", None)
        .unwrap_or_else(|e| panic!("{e}"));
    let input: ConnectionInput = serde_json::from_value(json!({
        "folderId": folder.id,
        "name": "Orders",
        "engine": "postgres",
        "host": "localhost",
        "port": 54318,
    }))
    .unwrap_or_else(|e| panic!("{e}"));
    services
        .create_connection(&input)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        services.tree().map(|t| t.folders.len()).ok(),
        Some(1),
        "stored in {PERSONAL_WORKSPACE}"
    );

    let answer = parse(&core.call_blocking("workspace_tree", "{}"));
    let tree = &answer["ok"];
    assert_eq!(tree[0]["kind"], "folder");
    assert_eq!(tree[0]["folder"]["name"], "Webshop");
    assert_eq!(tree[0]["children"][0]["kind"], "connection");
    assert_eq!(tree[0]["children"][0]["connection"]["port"], 54318);

    let answer = parse(&core.call_blocking("workspace_tree", r#"{"filter": "nothing"}"#));
    assert_eq!(answer["ok"], json!([]));
}

#[test]
fn bad_requests_and_unknown_methods_are_errors_not_crashes() {
    let (core, _dir) = core();
    let answer = parse(&core.call_blocking("tree", r#"{"surprise": 1}"#));
    assert_eq!(answer["error"]["kind"], "badRequest");
    let answer = parse(&core.call_blocking("workspace_tree", "not json"));
    assert_eq!(answer["error"]["kind"], "badRequest");
    let answer = parse(&core.call_blocking("drop_everything", "{}"));
    assert_eq!(answer["error"]["kind"], "unknownMethod");
}

#[test]
fn services_errors_keep_their_own_kind() {
    let (core, _dir) = core();
    // A folder without a name is refused by the services' validation.
    let error = core.services.create_folder(None, "  ", None);
    let Err(error) = error else {
        panic!("an empty name was accepted");
    };
    let answer = parse(&api::answer(Err(error.into())));
    assert_eq!(answer["error"]["kind"], "invalid");
    assert!(answer["error"]["message"].is_string());
}

#[test]
fn spawned_calls_answer_from_the_core_and_cancel_answers_cancelled() {
    let (core, _dir) = core();
    let (tx, rx) = mpsc::channel();
    let sender = tx.clone();
    let id = core.spawn_call("tree".into(), "{}".into(), move |text| {
        let _ = sender.send(text);
    });
    assert!(id > 0);
    let text = rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(parse(&text)["ok"].is_object());

    // A call that never finishes on its own: only cancelling ends it.
    let id = core.spawn_call("__test_wait_forever".into(), "{}".into(), move |text| {
        let _ = tx.send(text);
    });
    core.cancel(id);
    let text = rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(parse(&text)["error"]["kind"], "cancelled");
    // Cancelling again, or an unknown id, changes nothing.
    core.cancel(id);
    core.cancel(u64::MAX);
}

#[test]
fn mcp_changes_become_events() {
    let events = Arc::new(Events::default());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    events.set(Some(Box::new(move |text: &str| {
        if let Ok(mut list) = sink.lock() {
            list.push(text.to_string());
        }
    })));
    let host = EventHost(Arc::clone(&events));
    host.records_changed();
    host.settings_changed();
    events.set(None);
    host.records_changed();
    let seen = seen.lock().map(|l| l.clone()).unwrap_or_default();
    assert_eq!(seen.len(), 2, "nothing after the handler was removed");
    assert_eq!(parse(&seen[0])["event"], "varve://records-changed");
    assert_eq!(parse(&seen[1])["event"], "varve://settings-changed");
}

// Through C. The core is global, so these tests share one, started once.

fn c_core() -> &'static tempfile::TempDir {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let config = json!({
            "appVersion": "1.2.3",
            "dataDir": dir.path(),
            "memorySecrets": true,
        })
        .to_string();
        let config = CString::new(config).unwrap_or_default();
        // SAFETY: a valid string; the answer is freed once.
        let answer = unsafe { varve_init(config.as_ptr()) };
        // SAFETY: varve_init returns a valid string.
        let text = unsafe { CStr::from_ptr(answer) }
            .to_string_lossy()
            .to_string();
        // SAFETY: freed once.
        unsafe { varve_free(answer) };
        assert_eq!(parse(&text), json!({ "ok": null }));
        dir
    })
}

extern "C" fn send_answer(context: *mut c_void, answer: *const c_char) {
    // SAFETY: the tests pass a pointer to a Sender that outlives the call.
    let sender = unsafe { &*context.cast::<mpsc::Sender<String>>() };
    // SAFETY: the core passes a valid string, valid during the callback.
    let text = unsafe { CStr::from_ptr(answer) }
        .to_string_lossy()
        .to_string();
    let _ = sender.send(text);
}

fn call_c(method: Option<&str>, request: &str) -> (u64, Value) {
    let (tx, rx) = mpsc::channel::<String>();
    let method = method.map(|m| CString::new(m).unwrap_or_default());
    let request = CString::new(request).unwrap_or_default();
    let method_ptr = method.as_ref().map_or(std::ptr::null(), |m| m.as_ptr());
    // SAFETY: valid strings or null; `tx` lives until the answer arrived.
    let id = unsafe {
        varve_call(
            method_ptr,
            request.as_ptr(),
            send_answer,
            (&raw const tx).cast_mut().cast::<c_void>(),
        )
    };
    let text = rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("{e}"));
    (id, parse(&text))
}

#[test]
fn init_then_call_through_c() {
    let dir = c_core();
    let (id, answer) = call_c(Some("app_info"), "{}");
    assert!(id > 0);
    assert_eq!(answer["ok"]["version"], "1.2.3");
    assert_eq!(answer["ok"]["dataDir"], dir.path().display().to_string());
}

#[test]
fn a_second_init_is_refused() {
    c_core();
    let config = CString::new(r#"{"appVersion": "0"}"#).unwrap_or_default();
    // SAFETY: a valid string; the answer is freed once.
    let answer = unsafe { varve_init(config.as_ptr()) };
    // SAFETY: a valid string.
    let text = unsafe { CStr::from_ptr(answer) }
        .to_string_lossy()
        .to_string();
    // SAFETY: freed once.
    unsafe { varve_free(answer) };
    assert_eq!(parse(&text)["error"]["kind"], "alreadyStarted");
}

#[test]
fn null_arguments_answer_bad_request_through_c() {
    c_core();
    let (id, answer) = call_c(None, "{}");
    assert_eq!(id, 0);
    assert_eq!(answer["error"]["kind"], "badRequest");
    // SAFETY: null is allowed.
    let answer = unsafe { varve_init(std::ptr::null()) };
    // SAFETY: a valid string.
    let text = unsafe { CStr::from_ptr(answer) }
        .to_string_lossy()
        .to_string();
    // SAFETY: freed once; null is ignored.
    unsafe {
        varve_free(answer);
        varve_free(std::ptr::null_mut());
    }
    assert_eq!(parse(&text)["error"]["kind"], "badRequest");
    varve_cancel(0);
    varve_shutdown();
}

extern "C" fn send_event(context: *mut c_void, event: *const c_char) {
    // SAFETY: as in send_answer.
    let sender = unsafe { &*context.cast::<Mutex<mpsc::Sender<String>>>() };
    // SAFETY: a valid string during the callback.
    let text = unsafe { CStr::from_ptr(event) }
        .to_string_lossy()
        .to_string();
    if let Ok(sender) = sender.lock() {
        let _ = sender.send(text);
    }
}

#[test]
fn events_reach_the_c_handler() {
    let (tx, rx) = mpsc::channel::<String>();
    // Leaked: the handler may be called until it is removed below.
    let context: &'static Mutex<mpsc::Sender<String>> = Box::leak(Box::new(Mutex::new(tx)));
    // SAFETY: the context lives for the rest of the process.
    unsafe {
        varve_set_event_handler(
            Some(send_event),
            std::ptr::from_ref(context).cast_mut().cast::<c_void>(),
        );
    }
    EventHost(Arc::clone(events())).records_changed();
    let text = rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(parse(&text)["event"], "varve://records-changed");
    // SAFETY: removing the handler.
    unsafe { varve_set_event_handler(None, std::ptr::null_mut()) };
}

#[test]
fn display_info_lists_every_engine_and_environment() {
    let (core, _dir) = core();
    let answer = parse(&core.call_blocking("display_info", "{}"));
    assert_eq!(answer["ok"]["engines"].as_array().map(Vec::len), Some(4));
    assert_eq!(answer["ok"]["environments"][3]["tag"], "Prod");
}

/// The keys of `value`, recursively: what the Swift models depend on.
/// Array items are merged, so a fixture and a fresh answer compare even
/// when ids, times and counts differ.
fn shape(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), shape(value)))
                .collect(),
        ),
        Value::Array(items) => {
            let mut merged = serde_json::Map::new();
            for item in items {
                if let Value::Object(map) = shape(item) {
                    for (key, value) in map {
                        merged.entry(key).or_insert(value);
                    }
                }
            }
            json!([Value::Object(merged)])
        }
        Value::Null => json!("null"),
        Value::Bool(_) => json!("bool"),
        Value::Number(_) => json!("number"),
        Value::String(_) => json!("string"),
    }
}

/// The answers the Swift tests decode (`macos/Tests/VarveKitTests/Fixtures`),
/// made from the demo records. Rewrite them with `VARVE_UPDATE_FIXTURES=1`;
/// otherwise their keys must match what the core answers now, so a changed
/// contract fails here until the fixtures (and the Swift models) follow.
#[test]
fn swift_fixtures_match_the_answers() {
    let (core, _dir) = core();
    demo::seed(&core.services).unwrap_or_else(|e| panic!("{e}"));
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../macos/Tests/VarveKitTests/Fixtures");
    let update = std::env::var_os("VARVE_UPDATE_FIXTURES").is_some();
    let mut stale = Vec::new();
    for (name, method, request) in [
        ("app_info", "app_info", "{}"),
        ("display_info", "display_info", "{}"),
        ("workspace_tree", "workspace_tree", "{}"),
        ("tree", "tree", "{}"),
    ] {
        let mut answer = parse(&core.call_blocking(method, request));
        assert!(answer.get("ok").is_some(), "{method}: {answer}");
        // The temp folder of this run would put a machine's own path in the
        // committed fixture; a fixed one keeps it the same everywhere.
        if let Some(data_dir) = answer.pointer_mut("/ok/dataDir") {
            *data_dir = serde_json::Value::String("/tmp/varve-fixture".to_owned());
        }
        let path = fixtures.join(format!("{name}.json"));
        if update {
            std::fs::create_dir_all(&fixtures).unwrap_or_else(|e| panic!("{e}"));
            let text = serde_json::to_string_pretty(&answer).unwrap_or_default() + "\n";
            std::fs::write(&path, text).unwrap_or_else(|e| panic!("{e}"));
            continue;
        }
        let fixture = std::fs::read_to_string(&path)
            .map(|text| parse(&text))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        if shape(&fixture) != shape(&answer) {
            stale.push(name);
        }
    }
    assert!(
        stale.is_empty(),
        "fixtures out of date: {stale:?}; run VARVE_UPDATE_FIXTURES=1 cargo test -p varve-ffi \
         swift_fixtures and update the Swift models"
    );
}

#[test]
fn create_folder_takes_the_tauri_arguments_and_validates_the_name() {
    let (core, _dir) = core();
    let answer =
        parse(&core.call_blocking("create_folder", r#"{"parentId": null, "name": "Webshop"}"#));
    assert_eq!(answer["ok"]["name"], "Webshop");
    let parent = answer["ok"]["id"].as_str().unwrap_or_default().to_string();
    let request = json!({ "parentId": parent, "name": "Archive", "color": "red" }).to_string();
    let answer = parse(&core.call_blocking("create_folder", &request));
    assert_eq!(answer["ok"]["parentId"], parent.as_str());
    let answer = parse(&core.call_blocking("create_folder", r#"{"name": "   "}"#));
    assert_eq!(answer["error"]["kind"], "invalid");
}
