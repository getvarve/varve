//! Tests of the C functions and of the methods behind them.

use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use varve_records::{ConnectionInput, PERSONAL_WORKSPACE, SecretKindName};
use varve_services::connection_editor::FlowStep;
use varve_services::query_runs::RunView;
use varve_services::query_view::result_view;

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

/// Gets the answer of [`call_c`]. The context is a boxed `Sender` that this
/// callback owns: the core calls it exactly once, and the test thread may
/// drop its receiver as soon as the text arrived, so the sender must not
/// live on that thread's stack.
extern "C" fn send_answer(context: *mut c_void, answer: *const c_char) {
    // SAFETY: `call_c` passes a Box it gave up, and the core calls this once.
    let sender = unsafe { Box::from_raw(context.cast::<mpsc::Sender<String>>()) };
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
    let context = Box::into_raw(Box::new(tx)).cast::<c_void>();
    // SAFETY: valid strings or null; `send_answer` takes the context back.
    let id = unsafe { varve_call(method_ptr, request.as_ptr(), send_answer, context) };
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
    let first_connection = core
        .services
        .tree()
        .unwrap_or_else(|e| panic!("{e}"))
        .connections
        .into_iter()
        .next()
        .map(|c| c.id)
        .unwrap_or_default();
    let mut new_form =
        parse(&core.call_blocking("connection_form_new", "{}"))["ok"]["form"].clone();
    new_form["name"] = json!("Fixture");
    let filled = json!({ "form": new_form }).to_string();
    let load = json!({ "id": first_connection }).to_string();
    let mut answers: Vec<(&str, Value)> = Vec::new();
    for (name, method, request) in [
        ("app_info", "app_info", "{}"),
        ("display_info", "display_info", "{}"),
        ("workspace_tree", "workspace_tree", "{}"),
        ("tree", "tree", "{}"),
        ("connection_form_new", "connection_form_new", "{}"),
        (
            "connection_form_load",
            "connection_form_load",
            load.as_str(),
        ),
        (
            "connection_form_check",
            "connection_form_check",
            filled.as_str(),
        ),
        (
            "connection_form_save",
            "connection_form_save",
            filled.as_str(),
        ),
    ] {
        let answer = parse(&core.call_blocking(method, request));
        assert!(answer.get("ok").is_some(), "{method}: {answer}");
        answers.push((name, answer));
    }
    // Answers that need a server or a user: the steps as the flow writes them.
    let step = |step: FlowStep| json!({ "ok": serde_json::to_value(step).unwrap_or_default() });
    answers.push((
        "connect_ask_secret",
        step(FlowStep::AskSecret {
            flow_id: 3,
            secret: SecretKindName::DbPassword,
            reason: Some("password authentication failed for user \"varve\"".into()),
            connection_name: "Orders".into(),
            engine: varve_core::Engine::Postgres,
            details: vec![varve_services::connection_editor::PromptDetail {
                label: "Server",
                value: "localhost:54318 / varve".into(),
            }],
        }),
    ));
    answers.push((
        "connect_trust_host_key",
        step(FlowStep::TrustHostKey {
            flow_id: 4,
            code: "host_key_unknown".into(),
            fingerprints: vec!["SHA256:Zm9vYmFy".into()],
            server: "bastion.example.com:22".into(),
        }),
    ));
    let mut refused = parse(&core.call_blocking(
        "connect_start",
        r#"{"connectionId": "gone", "purpose": "open"}"#,
    ));
    assert!(refused.get("error").is_some(), "{refused}");
    answers.push(("error_not_found", std::mem::take(&mut refused)));
    // Runs need a server: the views as the run store writes them.
    let view = |view: RunView| json!({ "ok": serde_json::to_value(view).unwrap_or_default() });
    let rows = varve_driver::StatementResult::Rows {
        columns: vec![varve_driver::Column {
            name: "id".into(),
            type_name: "int8".into(),
        }],
        rows: vec![
            vec![varve_driver::Value::Int(1)],
            vec![varve_driver::Value::Null],
        ],
        truncated: false,
    };
    let command = varve_driver::StatementResult::Command {
        tag: "UPDATE 2".into(),
        rows_affected: Some(2),
    };
    answers.push((
        "query_run_done",
        view(RunView::Done {
            run_id: 7,
            results: vec![result_view(&command), result_view(&rows)],
            notices: vec![varve_driver::Notice {
                severity: "NOTICE".into(),
                message: "table created".into(),
            }],
            elapsed_ms: 1500,
            elapsed: "1.50 s".into(),
            open_result: Some(1),
        }),
    ));
    answers.push((
        "query_run_failed",
        view(RunView::Failed {
            run_id: Some(8),
            error: varve_services::present::present_error(
                &varve_services::commands::CmdError::Session {
                    error: varve_services::sessions::SessionError::Driver {
                        error: {
                            let mut error = varve_driver::DriverError::new(
                                varve_driver::ErrorKind::Query,
                                "relation \"nope\" does not exist",
                            )
                            .with_code("42P01");
                            error.detail = Some("The table was dropped.".into());
                            error.hint = Some("Check the schema.".into());
                            error
                        },
                    },
                },
            ),
            mark: varve_services::query_view::error_mark(
                Some(15),
                "SELECT * FROM nope",
                "SELECT * FROM nope",
                0,
            ),
            results: vec![result_view(&command)],
            notices: Vec::new(),
            partial: vec!["Statement 1 completed before the failure.".into()],
            lost: false,
            cancelled: false,
        }),
    ));
    answers.push((
        "query_run_confirm",
        view(RunView::Confirm {
            connection_name: "Orders".into(),
            environment: varve_records::Environment::Production,
            statements: varve_services::query_view::describe_statements(&["DeleteAll".into()]),
            typed_name: true,
        }),
    ));
    answers.push((
        "query_history",
        json!({ "ok": [crate::queries::HistoryEntry {
            id: "0190f0aa-0000-7000-8000-000000000001".into(),
            occurred_at: 1_797_500_000_000,
            outcome: varve_activity::Outcome::Success,
            duration: Some("38 ms".into()),
            statement: Some("SELECT 1".into()),
            action: "query.executed".into(),
        }] }),
    ));
    let save = json!({ "form": { "name": "Fixture query", "sql": "SELECT 1", "tags": "a", "folderId": "" } })
        .to_string();
    let saved = parse(&core.call_blocking("saved_query_save", &save));
    assert_eq!(
        saved.pointer("/ok/outcome"),
        Some(&json!("saved")),
        "{saved}"
    );
    answers.push(("saved_query_save", saved));
    let invalid = parse(&core.call_blocking("saved_query_check", r#"{"form": {}}"#));
    answers.push(("saved_query_check", invalid));
    let request =
        json!({ "engine": "postgres", "text": "SELECT 'a' -- b\nFROM t WHERE n = 1" }).to_string();
    answers.push((
        "sql_highlight",
        parse(&core.call_blocking("sql_highlight", &request)),
    ));
    let request = json!({ "engine": "mysql", "text": "SELECT * FR", "cursor": 11 }).to_string();
    answers.push((
        "sql_complete",
        parse(&core.call_blocking("sql_complete", &request)),
    ));
    for (name, mut answer) in answers {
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
fn the_sql_syntax_methods_colour_and_complete() {
    let (core, _dir) = core();
    let request = json!({ "engine": "postgres", "text": "SELECT 'a' -- b" }).to_string();
    let answer = parse(&core.call_blocking("sql_highlight", &request));
    assert_eq!(
        answer.pointer("/ok/spans"),
        Some(&json!([0, 6, 0, 7, 3, 1, 11, 4, 3])),
        "{answer}"
    );

    let request = json!({ "engine": "mariadb", "text": "SELECT * FR", "cursor": 11 }).to_string();
    let answer = parse(&core.call_blocking("sql_complete", &request));
    assert_eq!(
        answer.pointer("/ok/completion/from"),
        Some(&json!(9)),
        "{answer}"
    );
    assert_eq!(
        answer.pointer("/ok/completion/words/0"),
        Some(&json!("FREE")),
        "{answer}"
    );
    assert_eq!(
        answer.pointer("/ok/completion/words/1"),
        Some(&json!("FROM")),
        "{answer}"
    );

    let request = json!({ "engine": "postgres", "text": "SELECT ", "cursor": 7 }).to_string();
    let answer = parse(&core.call_blocking("sql_complete", &request));
    assert_eq!(
        answer.pointer("/ok/completion"),
        Some(&Value::Null),
        "{answer}"
    );

    let request = json!({ "engine": "redis", "text": "GET a" }).to_string();
    let answer = parse(&core.call_blocking("sql_highlight", &request));
    assert_eq!(
        answer.pointer("/error/kind"),
        Some(&json!("badRequest")),
        "{answer}"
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

#[test]
fn every_method_is_dispatched() {
    let (core, _dir) = core();
    for method in crate::api::METHODS {
        let answer = parse(&core.call_blocking(method, "{}"));
        assert_ne!(
            answer["error"]["kind"], "unknownMethod",
            "{method} is listed but not dispatched"
        );
    }
}

#[test]
fn the_connection_editor_creates_checks_saves_and_deletes() {
    let (core, _dir) = core();
    let new = parse(&core.call_blocking("connection_form_new", r#"{"engine": "mysql"}"#));
    let mut form = new["ok"]["form"].clone();
    assert_eq!(form["engine"], "mysql");
    assert_eq!(form["host"], "localhost");
    assert_eq!(new["ok"]["required"], json!(["name", "host"]));

    let request = json!({ "form": form }).to_string();
    let check = parse(&core.call_blocking("connection_form_check", &request));
    assert_eq!(check["ok"]["issues"][0]["field"], "name");
    assert_eq!(check["ok"]["testKey"], Value::Null);

    form["name"] = json!("Shop");
    form["password"] = json!("typed");
    form["savePassword"] = json!(false);
    let request = json!({ "form": form }).to_string();
    let check = parse(&core.call_blocking("connection_form_check", &request));
    assert_eq!(check["ok"]["issues"], json!([]));
    assert_eq!(check["ok"]["testKey"].as_str().map(str::len), Some(64));

    let saved = parse(&core.call_blocking("connection_form_save", &request));
    assert_eq!(saved["ok"]["outcome"], "saved", "{saved}");
    let id = saved["ok"]["profile"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert_eq!(saved["ok"]["profile"]["savedSecrets"], json!([]));
    assert_eq!(core.vault.typed_of(&id).password.as_deref(), Some("typed"));

    let loaded =
        parse(&core.call_blocking("connection_form_load", &json!({ "id": id }).to_string()));
    assert_eq!(loaded["ok"]["form"]["name"], "Shop");
    assert_eq!(
        loaded["ok"]["form"]["password"], "",
        "secrets are never loaded"
    );
    assert_eq!(loaded["ok"]["profile"]["id"], id.as_str());

    let deleted = parse(&core.call_blocking("delete_connection", &json!({ "id": id }).to_string()));
    assert_eq!(deleted["ok"], Value::Null);
    assert!(
        core.vault.typed_of(&id).is_empty(),
        "its typed password went with it"
    );
}

#[test]
fn a_connect_answer_takes_exactly_one_answer() {
    let (core, _dir) = core();
    let both = parse(&core.call_blocking(
        "connect_answer",
        r#"{"flowId": 1, "trust": true, "cancel": true}"#,
    ));
    assert_eq!(both["error"]["kind"], "badRequest");
    let gone = parse(&core.call_blocking("connect_answer", r#"{"flowId": 1, "trust": true}"#));
    assert_eq!(gone["error"]["kind"], "notFound");
    let cancel = parse(&core.call_blocking("connect_cancel", r#"{"flowId": 1}"#));
    assert_eq!(cancel["ok"], Value::Null);
}

#[test]
fn deleting_a_folder_with_its_contents_forgets_their_typed_secrets() {
    let (core, _dir) = core();
    let folder = parse(&core.call_blocking("create_folder", r#"{"name": "Old"}"#));
    let folder_id = folder["ok"]["id"].as_str().unwrap_or_default().to_owned();
    let new = parse(&core.call_blocking(
        "connection_form_new",
        &json!({ "folderId": folder_id }).to_string(),
    ));
    let mut form = new["ok"]["form"].clone();
    form["name"] = json!("Inside");
    form["password"] = json!("typed");
    form["savePassword"] = json!(false);
    let saved =
        parse(&core.call_blocking("connection_form_save", &json!({ "form": form }).to_string()));
    let id = saved["ok"]["profile"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(!core.vault.typed_of(&id).is_empty());
    let deleted = parse(&core.call_blocking(
        "delete_folder",
        &json!({ "id": folder_id, "mode": "delete_contents" }).to_string(),
    ));
    assert_eq!(deleted["ok"], Value::Null, "{deleted}");
    assert!(core.vault.typed_of(&id).is_empty());
}

#[test]
fn a_services_error_carries_what_to_show_for_it() {
    let (core, _dir) = core();
    let answer = parse(&core.call_blocking("connection_form_load", r#"{"id": "gone"}"#));
    assert_eq!(answer["error"]["kind"], "notFound");
    assert_eq!(answer["error"]["presented"]["title"], "Not found");
    assert_eq!(
        answer["error"]["presented"]["message"],
        answer["error"]["message"]
    );
    let ours = parse(&core.call_blocking("no_such_method", "{}"));
    assert_eq!(ours["error"]["kind"], "unknownMethod");
    assert_eq!(ours["error"].get("presented"), None);
}

#[test]
fn the_query_methods_answer_without_a_server() {
    let (core, _dir) = core();
    let lost = parse(&core.call_blocking(
        "query_run",
        r#"{"sessionId": "gone", "text": "SELECT 1", "doc": "SELECT 1", "offset": 0}"#,
    ));
    assert_eq!(
        lost.pointer("/ok/outcome"),
        Some(&json!("failed")),
        "{lost}"
    );
    assert_eq!(lost.pointer("/ok/lost"), Some(&json!(true)), "{lost}");
    let copy = parse(&core.call_blocking("query_copy", r#"{"runId": 99, "result": 0}"#));
    assert_eq!(
        copy.pointer("/error/kind"),
        Some(&json!("notFound")),
        "{copy}"
    );
    let forget = parse(&core.call_blocking("query_forget", r#"{"runId": 99}"#));
    assert!(forget.get("ok").is_some(), "{forget}");
    let check = parse(&core.call_blocking("saved_query_check", r#"{"form": {"name": "x"}}"#));
    assert_eq!(
        check.pointer("/ok/issues/0/field"),
        Some(&json!("sql")),
        "{check}"
    );
    let invalid =
        parse(&core.call_blocking("saved_query_save", r#"{"form": {"sql": "SELECT 1"}}"#));
    assert_eq!(
        invalid.pointer("/ok/outcome"),
        Some(&json!("invalid")),
        "{invalid}"
    );

    let saved = parse(&core.call_blocking(
        "saved_query_save",
        r#"{"form": {"name": "Daily", "sql": "SELECT 1", "tags": "b, a"}}"#,
    ));
    let id = saved
        .pointer("/ok/query/id")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{saved}"))
        .to_owned();
    assert_eq!(saved.pointer("/ok/query/tags"), Some(&json!(["a", "b"])));
    let renamed = parse(&core.call_blocking(
        "saved_query_save",
        &json!({ "id": id, "form": { "name": "Weekly", "sql": "SELECT 2" } }).to_string(),
    ));
    assert_eq!(
        renamed.pointer("/ok/query/name"),
        Some(&json!("Weekly")),
        "{renamed}"
    );
    let deleted = parse(&core.call_blocking("delete_query", &json!({ "id": id }).to_string()));
    assert!(deleted.get("ok").is_some(), "{deleted}");
    let tree = parse(&core.call_blocking("tree", "{}"));
    let queries = tree
        .pointer("/ok/queries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(queries.iter().all(|q| q["id"] != json!(id)));

    let history = parse(&core.call_blocking("query_history", r#"{"connectionId": "none"}"#));
    assert_eq!(history.pointer("/ok"), Some(&json!([])), "{history}");
}
