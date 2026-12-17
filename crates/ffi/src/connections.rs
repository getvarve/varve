//! Methods of the connection editor, the connect flow and the tree's
//! folder and connection actions.
//!
//! The editor sends its whole form (`connection_form_*`); the services
//! validate it, store it, save or keep the typed secrets
//! (`varve_services::connection_editor`). A connect that needs the user
//! answers with a prompt and a flow id (`askSecret`, `trustHostKey`); the
//! app shows it and answers with `connect_answer`.

// See `api.rs`: the services' `CmdError` is returned as it is.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use varve_core::Engine;
use varve_records::{FolderDeleteMode, SecretKindName};
use varve_services::connect_flow::TypedSecrets;
use varve_services::connection_editor::{Answer, Purpose, SecretInputText, save_connection_form};
use varve_services::connection_form::{
    ConnectionForm, empty_form, form_from_profile, required_fields, switch_engine, test_key,
    to_submit, validate_form,
};

use crate::api::{CallError, Core, Failure, blocking, decode_required, encode};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewForm {
    #[serde(default)]
    engine: Option<Engine>,
    #[serde(default)]
    folder_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ById {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FormRequest {
    #[serde(default)]
    id: Option<String>,
    form: ConnectionForm,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum PurposeName {
    Open,
    Test,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConnectStart {
    connection_id: String,
    purpose: PurposeName,
    /// With `open`: the database to open the session on (the object
    /// browser's sessions on other PostgreSQL databases).
    #[serde(default)]
    database: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecretAnswer {
    value: String,
    save: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConnectAnswer {
    flow_id: u64,
    #[serde(default)]
    secret: Option<SecretAnswer>,
    #[serde(default)]
    trust: Option<bool>,
    #[serde(default)]
    cancel: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FlowId {
    flow_id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateFolder {
    id: String,
    name: String,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MoveFolder {
    id: String,
    #[serde(default)]
    parent_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteFolder {
    id: String,
    mode: FolderDeleteMode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MoveConnection {
    id: String,
    #[serde(default)]
    folder_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ForgetSecret {
    id: String,
    kind: SecretKindName,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionId {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConnectionId {
    connection_id: String,
}

/// Runs `method` when it is one of this module's; `None` otherwise.
pub async fn dispatch(
    core: &Arc<Core>,
    method: &str,
    request: &str,
) -> Option<Result<Value, CallError>> {
    Some(match method {
        "connection_form_new" => form_new(request),
        "connection_form_load" => form_load(core, request).await,
        "connection_form_check" => form_check(request),
        "connection_form_switch_engine" => form_switch_engine(request),
        "connection_form_save" => form_save(core, request).await,
        "connection_form_test" => form_test(core, request).await,
        "connect_start" => connect_start(core, request).await,
        "connect_answer" => connect_answer(core, request).await,
        "connect_cancel" => connect_cancel(core, request),
        "update_folder" => update_folder(core, request).await,
        "move_folder" => move_folder(core, request).await,
        "folder_contents" => folder_contents(core, request).await,
        "delete_folder" => delete_folder(core, request).await,
        "move_connection" => move_connection(core, request).await,
        "duplicate_connection" => duplicate_connection(core, request).await,
        "delete_connection" => delete_connection(core, request).await,
        "forget_secret" => forget_secret(core, request).await,
        "close_session" => close_session(core, request).await,
        "busy_sessions" => busy_sessions(core, request),
        _ => return None,
    })
}

fn form_answer(form: &ConnectionForm) -> Value {
    json!({ "form": form, "required": required_fields(form) })
}

fn form_new(request: &str) -> Result<Value, CallError> {
    let NewForm { engine, folder_id } = decode_required(request)?;
    let form = empty_form(engine.unwrap_or(Engine::Postgres), folder_id.as_deref());
    Ok(form_answer(&form))
}

async fn form_load(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let ById { id } = decode_required(request)?;
    let profile = core
        .services
        .records
        .connection(&id)
        .map_err(varve_services::commands::CmdError::from)?;
    let form = form_from_profile(&profile);
    let mut answer = form_answer(&form);
    answer["profile"] = encode(&profile)?;
    Ok(answer)
}

fn form_check(request: &str) -> Result<Value, CallError> {
    let FormRequest { form, .. } = decode_required(request)?;
    let issues = validate_form(&form);
    let key = issues.is_empty().then(|| test_key(&to_submit(&form)));
    Ok(json!({
        "issues": issues,
        "required": required_fields(&form),
        "testKey": key,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SwitchEngine {
    form: ConnectionForm,
    engine: Engine,
}

fn form_switch_engine(request: &str) -> Result<Value, CallError> {
    let SwitchEngine { form, engine } = decode_required(request)?;
    Ok(form_answer(&switch_engine(&form, engine)))
}

async fn form_save(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let FormRequest { id, form } = decode_required(request)?;
    let outcome = save_connection_form(&core.services, &core.vault, id.as_deref(), &form).await;
    encode(outcome)
}

async fn form_test(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let FormRequest { id, form } = decode_required(request)?;
    let step = core
        .flows
        .test_form(&core.services, &core.vault, id.as_deref(), &form)
        .await;
    encode(step)
}

async fn connect_start(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let ConnectStart {
        connection_id,
        purpose,
        database,
    } = decode_required(request)?;
    let purpose = match (purpose, database) {
        (PurposeName::Open, None) => Purpose::Open,
        (PurposeName::Open, Some(database)) => Purpose::OpenDatabase(database),
        (PurposeName::Test, None) => Purpose::Test,
        (PurposeName::Test, Some(_)) => {
            return Err(Failure::new("badRequest", "a test takes no `database`").into());
        }
    };
    let step = core
        .flows
        .start_saved(
            &core.services,
            &core.vault,
            &connection_id,
            purpose,
            &TypedSecrets::default(),
            true,
        )
        .await?;
    encode(step)
}

async fn connect_answer(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let ConnectAnswer {
        flow_id,
        secret,
        trust,
        cancel,
    } = decode_required(request)?;
    let answer = match (cancel, secret, trust) {
        (true, None, None) => Answer::Cancel,
        (false, Some(SecretAnswer { value, save }), None) => Answer::Secret {
            value: SecretInputText(value),
            save,
        },
        (false, None, Some(trust)) => Answer::Trust(trust),
        _ => {
            return Err(Failure::new(
                "badRequest",
                "answer with exactly one of `secret`, `trust` or `cancel`",
            )
            .into());
        }
    };
    let step = core
        .flows
        .answer(&core.services, &core.vault, flow_id, answer)
        .await?;
    encode(step)
}

fn connect_cancel(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let FlowId { flow_id } = decode_required(request)?;
    core.flows.cancel(flow_id);
    Ok(Value::Null)
}

async fn update_folder(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let UpdateFolder { id, name, color } = decode_required(request)?;
    blocking(core, move |s| s.update_folder(&id, &name, color.as_deref())).await
}

async fn move_folder(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let MoveFolder { id, parent_id } = decode_required(request)?;
    blocking(core, move |s| s.move_folder(&id, parent_id.as_deref())).await
}

async fn folder_contents(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let ById { id } = decode_required(request)?;
    blocking(core, move |s| s.folder_contents(&id)).await
}

async fn delete_folder(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let DeleteFolder { id, mode } = decode_required(request)?;
    // Connections deleted with the folder take their typed secrets along.
    let before: Vec<String> = core
        .services
        .tree()?
        .connections
        .into_iter()
        .map(|c| c.id)
        .collect();
    core.services.delete_folder(&id, mode).await?;
    let after = core.services.tree()?;
    for gone in before
        .iter()
        .filter(|id| !after.connections.iter().any(|c| &c.id == *id))
    {
        core.vault.forget(gone);
    }
    Ok(Value::Null)
}

async fn move_connection(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let MoveConnection { id, folder_id } = decode_required(request)?;
    blocking(core, move |s| s.move_connection(&id, folder_id.as_deref())).await
}

async fn duplicate_connection(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let ById { id } = decode_required(request)?;
    blocking(core, move |s| s.duplicate_connection(&id)).await
}

async fn delete_connection(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let ById { id } = decode_required(request)?;
    core.services.delete_connection(&id).await?;
    core.vault.forget(&id);
    Ok(Value::Null)
}

async fn forget_secret(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let ForgetSecret { id, kind } = decode_required(request)?;
    blocking(core, move |s| s.forget_secret(&id, kind)).await
}

async fn close_session(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let SessionId { session_id } = decode_required(request)?;
    core.services.close_session(&session_id).await?;
    Ok(Value::Null)
}

fn busy_sessions(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let ConnectionId { connection_id } = decode_required(request)?;
    encode(core.services.busy_sessions(&connection_id))
}
