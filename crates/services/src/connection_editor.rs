//! Saving the connection editor and connecting with prompts, for every
//! interface: the steps the Vue editor and `useConnect.ts` run in
//! TypeScript, here once. An interface shows the form, the prompts and the
//! outcome; this module decides what is stored, what goes to the keychain
//! and which typed secret may be sent where.

// The services return their large `CmdError` as it is (its shape is the
// contract with every interface).
#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use varve_core::Engine;
use varve_driver::TlsMode;
use varve_records::{ConnectionInput, ConnectionProfile, SecretKindName};

use crate::commands::{
    CmdError, SecretInput, Services, TestResult, TestTarget, TypedFor, reusable_secrets,
    run_blocking,
};
use crate::connect_flow::{
    ConnectAttempt, Prompt, SaveFailure, TypedSecretVault, TypedSecrets, ssh_secret_kind,
};
use crate::connection_form::{
    ConnectionForm, FormIssue, field_for_server_message, form_from_profile, to_submit,
    validate_form,
};
use crate::display::{host_port, tls_mode_info};
use crate::present::secret_label;
use crate::sessions::SessionInfo;

/// How saving the editor ended.
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum SaveOutcome {
    /// Stored, with every secret the user asked to save. `warning`: the
    /// edit is stored but old keychain entries could not be removed yet.
    Saved {
        /// The profile as stored.
        profile: Box<ConnectionProfile>,
        /// Shown once; the dialog may stay open so it is read.
        warning: Option<String>,
    },
    /// Nothing was stored: fields to fix, or a message about the form.
    Invalid {
        /// The broken fields.
        issues: Vec<FormIssue>,
        /// A message that belongs to no field.
        message: Option<String>,
    },
    /// The save failed. `profile` is set when the connection itself was
    /// stored and only a later step (a secret) failed: the editor goes on
    /// with that profile.
    Failed {
        /// The profile as stored, if it was.
        profile: Option<Box<ConnectionProfile>>,
        /// What failed.
        message: String,
    },
}

const KEYCHAIN_LEFTOVERS: &str = "The connection was saved, but keychain entries of the previous server could not be removed (Varve retries later)";

/// Saves the editor's `form`, as a new connection or over `id`: validates
/// it, stores the profile, keeps the typed secrets that still belong to
/// the same server after an edit, then saves the typed secrets the user
/// asked to save in the keychain and keeps the others in memory.
pub async fn save_connection_form(
    services: &Arc<Services>,
    vault: &TypedSecretVault,
    id: Option<&str>,
    form: &ConnectionForm,
) -> SaveOutcome {
    let issues = validate_form(form);
    if !issues.is_empty() {
        return SaveOutcome::Invalid {
            issues,
            message: None,
        };
    }
    let submit = to_submit(form);
    let refused = |error: CmdError| match error {
        CmdError::Invalid { message } => match field_for_server_message(&message) {
            Some(field) => SaveOutcome::Invalid {
                issues: vec![FormIssue { field, message }],
                message: None,
            },
            None => SaveOutcome::Invalid {
                issues: Vec::new(),
                message: Some(message),
            },
        },
        other => SaveOutcome::Failed {
            profile: None,
            message: other.to_string(),
        },
    };

    let mut warning = None;
    let mut saved = match id {
        Some(id) => {
            let before = match blocking(services, {
                let id = id.to_owned();
                move |s| s.records.connection(&id).map_err(CmdError::from)
            })
            .await
            {
                Ok(profile) => profile,
                Err(error) => return refused(error),
            };
            let stored = match services.update_connection(id, &submit.input).await {
                Ok(profile) => profile,
                // `keychain` from update_connection: the edit is stored and
                // only removing the old server's keychain entries failed.
                Err(CmdError::Keychain {
                    message,
                    profile: Some(profile),
                }) if profile.id == before.id => {
                    warning = Some(format!("{KEYCHAIN_LEFTOVERS}: {message}"));
                    *profile
                }
                // Stored, but without the profile the typed secrets cannot
                // be checked, so none of the old server's are kept.
                Err(CmdError::Keychain { message, .. }) => {
                    vault.forget(&before.id);
                    let profile = blocking(services, {
                        let id = before.id.clone();
                        move |s| s.records.connection(&id).map_err(CmdError::from)
                    })
                    .await
                    .ok()
                    .map(Box::new);
                    return SaveOutcome::Failed {
                        profile,
                        message: format!("{KEYCHAIN_LEFTOVERS}: {message}"),
                    };
                }
                Err(error) => return refused(error),
            };
            // Secrets typed earlier must not follow the connection to a new
            // server or tunnel.
            vault.retain_after_edit(&before, &stored);
            stored
        }
        None => {
            let input = submit.input.clone();
            match blocking(services, move |s| s.create_connection(&input)).await {
                Ok(profile) => profile,
                Err(error) => return refused(error),
            }
        }
    };

    let mut remember = TypedSecrets::default();
    let save_typed = |saved: &ConnectionProfile,
                      kind: SecretKindName,
                      value: &str|
     -> Result<ConnectionProfile, CmdError> {
        services.save_secret_for(
            &saved.id,
            kind,
            SecretInput::new(value.to_owned()),
            Some(saved.version),
        )
    };
    let mut step = |saved: &mut ConnectionProfile| -> Result<(), CmdError> {
        if let Some(password) = &submit.password {
            if submit.save_password {
                *saved = save_typed(saved, SecretKindName::DbPassword, password)?;
            } else {
                remember.password = Some(password.clone());
            }
        }
        if let (Some(secret), Some(kind)) = (&submit.ssh_secret, ssh_secret_kind(&saved.ssh)) {
            if submit.save_ssh_secret {
                *saved = save_typed(saved, kind, secret)?;
            } else {
                remember.ssh_secret = Some(secret.clone());
            }
        }
        if let Some(passphrase) = &submit.tls_passphrase
            && saved.tls.client_key_path.is_some()
        {
            if submit.save_tls_passphrase {
                *saved = save_typed(saved, SecretKindName::TlsKeyPassphrase, passphrase)?;
            } else {
                remember.tls_passphrase = Some(passphrase.clone());
            }
        }
        Ok(())
    };
    let secrets = step(&mut saved);
    if !remember.is_empty() {
        vault.remember(&saved.id, &remember, Some(saved.version));
    }
    match secrets {
        Ok(()) => SaveOutcome::Saved {
            profile: Box::new(saved),
            warning,
        },
        Err(CmdError::Invalid { message }) => SaveOutcome::Failed {
            profile: Some(Box::new(saved)),
            message: format!("The connection was saved, but the secret was not: {message}"),
        },
        Err(error) => SaveOutcome::Failed {
            profile: Some(Box::new(saved)),
            message: format!(
                "The connection was saved. The secret could not be stored in the keychain: {error}"
            ),
        },
    }
}

async fn blocking<T: Send + 'static>(
    services: &Arc<Services>,
    work: impl FnOnce(&Services) -> Result<T, CmdError> + Send + 'static,
) -> Result<T, CmdError> {
    let services = Arc::clone(services);
    run_blocking(move || work(&services)).await
}

/// What a connect is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    /// Open a session.
    Open,
    /// Open a session on another database of a PostgreSQL profile (the
    /// object browser reads each database through a session of its own).
    OpenDatabase(String),
    /// Test the saved profile.
    Test,
}

/// Where a connect stands after a call: done, or waiting for the user.
#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum FlowStep {
    /// A session is open. `warnings`: secrets that connected but could not
    /// be saved in the keychain (kept in memory instead).
    #[serde(rename_all = "camelCase")]
    Connected {
        /// The session.
        session: Box<SessionInfo>,
        /// Keychain failures to show.
        warnings: Vec<String>,
    },
    /// The test connected.
    #[serde(rename_all = "camelCase")]
    Tested {
        /// Server and latency.
        result: TestResult,
        /// Keychain failures to show.
        warnings: Vec<String>,
    },
    /// Ask for a secret, then answer with the flow id.
    #[serde(rename_all = "camelCase")]
    AskSecret {
        /// The flow to answer.
        flow_id: u64,
        /// Which secret.
        secret: SecretKindName,
        /// The server's refusal of the last one, when it refused one.
        reason: Option<String>,
        /// The connection's name, for the prompt.
        connection_name: String,
        /// The connection's engine, for the prompt's badge.
        engine: Engine,
        /// What the secret is for, as label and value rows (`Server`,
        /// `Through`, `TLS`, `Key file`, `User`).
        details: Vec<PromptDetail>,
    },
    /// Ask whether to trust an SSH host key, then answer with the flow id.
    #[serde(rename_all = "camelCase")]
    TrustHostKey {
        /// The flow to answer.
        flow_id: u64,
        /// `host_key_unknown` or `host_key_changed`.
        code: String,
        /// Fingerprints to show.
        fingerprints: Vec<String>,
        /// `host:port` of the SSH server that presented the key.
        server: String,
    },
    /// The editor's form has issues; nothing was tried.
    Invalid {
        /// The broken fields.
        issues: Vec<FormIssue>,
    },
    /// The editor's test failed: what to show next to the test button.
    TestFailed {
        /// A few words.
        title: String,
        /// What happened, with the server's code, detail and hint.
        message: String,
    },
    /// The user declined a prompt.
    Cancelled,
}

/// One row of a secret prompt: what the secret is for.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PromptDetail {
    /// `Server`, `Through`, `TLS`, `Key file` or `User`.
    pub label: &'static str,
    /// The value, as the prompt shows it.
    pub value: String,
}

/// The rows a secret prompt shows for `secret` of `profile`, as the Vue
/// UI's `SecretPrompt.vue` does: the server and database, the SSH server it
/// goes through, the TLS mode (left out for Redis on `prefer`, where it
/// says nothing), the key file a TLS passphrase unlocks, and the account
/// the secret belongs to.
#[must_use]
pub fn prompt_details(profile: &ConnectionProfile, secret: SecretKindName) -> Vec<PromptDetail> {
    let mut rows = Vec::new();
    let database = if profile.engine == Engine::Redis {
        Some(format!("db{}", profile.options.redis_db))
    } else {
        profile.database.clone().filter(|d| !d.is_empty())
    };
    let address = host_port(&profile.host, profile.port);
    rows.push(PromptDetail {
        label: "Server",
        value: match database {
            Some(database) => format!("{address} / {database}"),
            None => address,
        },
    });
    if profile.ssh.enabled {
        rows.push(PromptDetail {
            label: "Through",
            value: format!(
                "{}@{}",
                profile.ssh.username,
                host_port(&profile.ssh.host, profile.ssh.port)
            ),
        });
    }
    if profile.engine != Engine::Redis || profile.tls.mode != TlsMode::Prefer {
        rows.push(PromptDetail {
            label: "TLS",
            value: tls_mode_info(profile.tls.mode).label.to_owned(),
        });
    }
    if secret == SecretKindName::TlsKeyPassphrase
        && let Some(key) = profile
            .tls
            .client_key_path
            .clone()
            .filter(|k| !k.is_empty())
    {
        rows.push(PromptDetail {
            label: "Key file",
            value: key,
        });
    }
    let user = match secret {
        SecretKindName::DbPassword => profile.username.clone().unwrap_or_default(),
        SecretKindName::TlsKeyPassphrase => String::new(),
        SecretKindName::SshPassword | SecretKindName::SshKeyPassphrase => {
            profile.ssh.username.clone()
        }
    };
    if !user.is_empty() {
        rows.push(PromptDetail {
            label: "User",
            value: user,
        });
    }
    rows
}

/// The user's answer to a prompt.
#[derive(Debug)]
pub enum Answer {
    /// The typed secret, and whether to save it once the connect works.
    Secret {
        /// The value.
        value: SecretInputText,
        /// Save in the keychain.
        save: bool,
    },
    /// Trust the host key (`true`) or not.
    Trust(bool),
    /// The secret prompt was cancelled.
    Cancel,
}

/// A typed secret on its way in. Never printed.
pub struct SecretInputText(pub String);

impl std::fmt::Debug for SecretInputText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretInputText([redacted])")
    }
}

/// A connect waiting for the user.
enum Flow {
    Saved {
        attempt: Box<ConnectAttempt>,
        purpose: Purpose,
        pending: Option<SecretKindName>,
        /// The editor's test: errors end it as `TestFailed`.
        editor: bool,
    },
    Unsaved {
        input: Box<ConnectionInput>,
        based_on: Option<String>,
        typed: TypedSecrets,
        /// The secrets the services may reuse from the keychain of the
        /// profile it is based on.
        on_file: Vec<SecretKindName>,
        rounds: usize,
        pending_key: Option<(String, u16, String)>,
    },
}

impl Flow {
    /// Started by the editor's test button.
    fn is_editor_test(&self) -> bool {
        match self {
            Flow::Saved { editor, .. } => *editor,
            Flow::Unsaved { .. } => true,
        }
    }
}

/// How an editor test ends: its step, or its failure as the editor shows it.
fn editor_outcome(result: Result<FlowStep, CmdError>) -> FlowStep {
    match result {
        Ok(step) => step,
        Err(error) => {
            let shown = crate::present::present_test_failure(&error);
            FlowStep::TestFailed {
                title: shown.title,
                message: shown.message,
            }
        }
    }
}

/// How many host keys an unsaved test may ask about.
const UNSAVED_ROUNDS: usize = 3;

/// The connects waiting for an answer, by flow id.
#[derive(Default)]
pub struct ConnectFlows {
    flows: Mutex<HashMap<u64, Flow>>,
    next: AtomicU64,
}

impl std::fmt::Debug for ConnectFlows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConnectFlows")
    }
}

fn no_flow() -> CmdError {
    CmdError::NotFound {
        message: "That prompt is no longer open. Connect again.".into(),
    }
}

impl ConnectFlows {
    fn park(&self, flow: Flow) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut flows) = self.flows.lock() {
            flows.insert(id, flow);
        }
        id
    }

    fn take(&self, id: u64) -> Option<Flow> {
        self.flows.lock().ok()?.remove(&id)
    }

    /// Forgets a waiting connect (its prompt was closed).
    pub fn cancel(&self, id: u64) {
        let _ = self.take(id);
    }

    /// Connects saved profile `id`, answering what the services ask for
    /// along the way through prompts. `initial`: secrets typed in the
    /// editor for this version. `remember`: keep typed secrets in memory.
    ///
    /// # Errors
    /// The connect failed and nothing can be asked.
    pub async fn start_saved(
        &self,
        services: &Arc<Services>,
        vault: &Arc<TypedSecretVault>,
        id: &str,
        purpose: Purpose,
        initial: &TypedSecrets,
        remember: bool,
    ) -> Result<FlowStep, CmdError> {
        let profile = blocking(services, {
            let id = id.to_owned();
            move |s| s.records.connection(&id).map_err(CmdError::from)
        })
        .await?;
        let attempt = Box::new(ConnectAttempt::start(vault, profile, initial, remember));
        self.drive(
            services,
            vault,
            Flow::Saved {
                attempt,
                purpose,
                pending: None,
                editor: false,
            },
        )
        .await
    }

    /// Tests editor input that is not saved. `based_on`: the saved profile
    /// being edited, whose keychain secrets the services reuse while the
    /// server and account are the same. An unknown or changed SSH host key
    /// is offered for trust and the test runs again. A refused secret that
    /// was neither typed nor on file fails as the missing secret it is.
    ///
    /// # Errors
    /// The test failed and nothing can be asked.
    pub async fn start_unsaved(
        &self,
        services: &Arc<Services>,
        vault: &Arc<TypedSecretVault>,
        input: ConnectionInput,
        based_on: Option<ConnectionProfile>,
        typed: TypedSecrets,
    ) -> Result<FlowStep, CmdError> {
        let on_file = match &based_on {
            Some(saved) => {
                let preview =
                    varve_records::Records::preview_connection(&saved.workspace_id, &input)?;
                reusable_secrets(saved, &preview)
            }
            None => Vec::new(),
        };
        self.drive(
            services,
            vault,
            Flow::Unsaved {
                input: Box::new(input),
                based_on: based_on.map(|saved| saved.id),
                typed,
                on_file,
                rounds: 0,
                pending_key: None,
            },
        )
        .await
    }

    /// Tests the editor's form: the saved profile with the typed secrets
    /// when the form changes nothing that decides the connection (prompts
    /// answer what is missing; nothing typed is remembered), else the form
    /// as unsaved input. A failure ends the test as
    /// [`FlowStep::TestFailed`], here and in the prompts' answers.
    pub async fn test_form(
        &self,
        services: &Arc<Services>,
        vault: &Arc<TypedSecretVault>,
        id: Option<&str>,
        form: &ConnectionForm,
    ) -> FlowStep {
        let result = self.run_test_form(services, vault, id, form).await;
        editor_outcome(result)
    }

    async fn run_test_form(
        &self,
        services: &Arc<Services>,
        vault: &Arc<TypedSecretVault>,
        id: Option<&str>,
        form: &ConnectionForm,
    ) -> Result<FlowStep, CmdError> {
        let issues = validate_form(form);
        if !issues.is_empty() {
            return Ok(FlowStep::Invalid { issues });
        }
        let submit = to_submit(form);
        let typed = TypedSecrets {
            password: submit.password.clone(),
            ssh_secret: submit.ssh_secret.clone(),
            tls_passphrase: submit.tls_passphrase.clone(),
        };
        let saved = match id {
            Some(id) => Some(
                blocking(services, {
                    let id = id.to_owned();
                    move |s| s.records.connection(&id).map_err(CmdError::from)
                })
                .await?,
            ),
            None => None,
        };
        match saved {
            Some(saved) if to_submit(&form_from_profile(&saved)).input == submit.input => {
                let attempt = Box::new(ConnectAttempt::start(vault, saved, &typed, false));
                self.drive(
                    services,
                    vault,
                    Flow::Saved {
                        attempt,
                        purpose: Purpose::Test,
                        pending: None,
                        editor: true,
                    },
                )
                .await
            }
            saved => {
                self.start_unsaved(services, vault, submit.input, saved, typed)
                    .await
            }
        }
    }

    /// Answers the prompt of flow `id` and goes on.
    ///
    /// # Errors
    /// The flow is gone, or the connect failed and nothing can be asked.
    pub async fn answer(
        &self,
        services: &Arc<Services>,
        vault: &Arc<TypedSecretVault>,
        id: u64,
        answer: Answer,
    ) -> Result<FlowStep, CmdError> {
        let flow = self.take(id).ok_or_else(no_flow)?;
        let editor = flow.is_editor_test();
        let result = self.answer_flow(services, vault, answer, flow).await;
        if editor {
            Ok(editor_outcome(result))
        } else {
            result
        }
    }

    async fn answer_flow(
        &self,
        services: &Arc<Services>,
        vault: &Arc<TypedSecretVault>,
        answer: Answer,
        mut flow: Flow,
    ) -> Result<FlowStep, CmdError> {
        match (&mut flow, answer) {
            (_, Answer::Cancel | Answer::Trust(false)) => return Ok(FlowStep::Cancelled),
            (
                Flow::Saved {
                    attempt, pending, ..
                },
                Answer::Secret { value, save },
            ) => {
                let secret = pending.take().ok_or_else(no_flow)?;
                attempt.answer_secret(vault, secret, value.0, save)?;
            }
            (Flow::Saved { attempt, .. }, Answer::Trust(true)) => {
                let (host, port, key) = attempt.trust(vault)?;
                services.trust_ssh_host_key(&host, port, &key).await?;
            }
            (Flow::Unsaved { pending_key, .. }, Answer::Trust(true)) => {
                let (host, port, key) = pending_key.take().ok_or_else(no_flow)?;
                services.trust_ssh_host_key(&host, port, &key).await?;
            }
            (Flow::Unsaved { .. }, Answer::Secret { .. }) => return Err(no_flow()),
        }
        self.drive(services, vault, flow).await
    }

    async fn drive(
        &self,
        services: &Arc<Services>,
        vault: &Arc<TypedSecretVault>,
        flow: Flow,
    ) -> Result<FlowStep, CmdError> {
        match flow {
            Flow::Saved {
                mut attempt,
                purpose,
                editor,
                ..
            } => {
                let request = attempt.request(vault)?;
                let id = attempt.profile().id.clone();
                let result = match &purpose {
                    Purpose::Open => services
                        .open_session_for(
                            &id,
                            request.typed_for,
                            request.password,
                            request.ssh_secret,
                            request.tls_passphrase,
                        )
                        .await
                        .map(|session| Done::Session(Box::new(session))),
                    Purpose::OpenDatabase(database) => services
                        .open_database_session_for(
                            &id,
                            database,
                            request.typed_for,
                            request.password,
                            request.ssh_secret,
                            request.tls_passphrase,
                        )
                        .await
                        .map(|session| Done::Session(Box::new(session))),
                    Purpose::Test => services
                        .test_connection_for(
                            TestTarget::Saved { id },
                            request.typed_for,
                            request.password,
                            request.ssh_secret,
                            request.tls_passphrase,
                        )
                        .await
                        .map(Done::Test),
                };
                match result {
                    Ok(done) => {
                        let failures = attempt.succeeded(vault, |id, kind, value, version| {
                            services
                                .save_secret_for(id, kind, value, Some(version))
                                .map(|_| ())
                        });
                        Ok(done.step(warnings(&failures)))
                    }
                    Err(error) => match attempt.failed(vault, error)? {
                        Prompt::Secret { secret, reason } => {
                            let profile = attempt.profile();
                            let connection_name = profile.name.clone();
                            let engine = profile.engine;
                            let details = prompt_details(profile, secret);
                            let flow_id = self.park(Flow::Saved {
                                attempt,
                                purpose,
                                pending: Some(secret),
                                editor,
                            });
                            Ok(FlowStep::AskSecret {
                                flow_id,
                                secret,
                                reason,
                                connection_name,
                                engine,
                                details,
                            })
                        }
                        Prompt::HostKey {
                            code,
                            fingerprints,
                            host,
                            port,
                        } => {
                            let flow_id = self.park(Flow::Saved {
                                attempt,
                                purpose,
                                pending: None,
                                editor,
                            });
                            Ok(FlowStep::TrustHostKey {
                                flow_id,
                                code,
                                fingerprints,
                                server: host_port(&host, port),
                            })
                        }
                    },
                }
            }
            Flow::Unsaved {
                input,
                based_on,
                typed,
                on_file,
                rounds,
                ..
            } => {
                if rounds >= UNSAVED_ROUNDS {
                    return Ok(FlowStep::Cancelled);
                }
                let target = TestTarget::Unsaved {
                    input: input.clone(),
                    based_on: based_on.clone(),
                };
                let secret = |value: &Option<String>| value.clone().map(SecretInput::new);
                let result = services
                    .test_connection_for(
                        target,
                        TypedFor::default(),
                        secret(&typed.password),
                        secret(&typed.ssh_secret),
                        secret(&typed.tls_passphrase),
                    )
                    .await;
                match result {
                    Ok(result) => Ok(FlowStep::Tested {
                        result,
                        warnings: Vec::new(),
                    }),
                    Err(error) => {
                        match crate::connect_flow::next_connect_step(&error, &input.ssh) {
                            crate::connect_flow::ConnectStep::TrustHostKey {
                                code,
                                fingerprints,
                                presented_key,
                                host,
                                port,
                            } => {
                                let server = host_port(&host, port);
                                let flow_id = self.park(Flow::Unsaved {
                                    input,
                                    based_on,
                                    typed,
                                    on_file,
                                    rounds: rounds + 1,
                                    pending_key: Some((host, port, presented_key)),
                                });
                                Ok(FlowStep::TrustHostKey {
                                    flow_id,
                                    code,
                                    fingerprints,
                                    server,
                                })
                            }
                            crate::connect_flow::ConnectStep::AskSecret { secret, .. }
                                if !typed.has(secret) && !on_file.contains(&secret) =>
                            {
                                Err(CmdError::SecretRequired { secret })
                            }
                            _ => Err(error),
                        }
                    }
                }
            }
        }
    }
}

enum Done {
    Session(Box<SessionInfo>),
    Test(TestResult),
}

impl Done {
    fn step(self, warnings: Vec<String>) -> FlowStep {
        match self {
            Done::Session(session) => FlowStep::Connected { session, warnings },
            Done::Test(result) => FlowStep::Tested { result, warnings },
        }
    }
}

fn warnings(failures: &[SaveFailure]) -> Vec<String> {
    failures
        .iter()
        .map(|failure| {
            format!(
                "Connected, but the {} could not be saved in the keychain: {}",
                secret_label(failure.secret),
                failure.error
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use varve_records::{ConnectionOptions, Environment, SshSettings, TlsSettings};

    fn profile(engine: Engine) -> ConnectionProfile {
        ConnectionProfile {
            id: "c1".into(),
            workspace_id: "personal".into(),
            folder_id: None,
            name: "Orders".into(),
            color: None,
            sort_order: 0,
            engine,
            host: "::1".into(),
            port: 5432,
            database: Some("shop".into()),
            username: Some("app".into()),
            environment: Environment::Production,
            tls: TlsSettings::default(),
            ssh: SshSettings::default(),
            options: ConnectionOptions::default(),
            saved_secrets: Vec::new(),
            created_at: 0,
            updated_at: 0,
            version: 1,
        }
    }

    fn rows(details: &[PromptDetail]) -> Vec<(&str, &str)> {
        details
            .iter()
            .map(|d| (d.label, d.value.as_str()))
            .collect()
    }

    #[test]
    fn a_database_password_prompt_names_server_tls_and_user() {
        let details = prompt_details(&profile(Engine::Postgres), SecretKindName::DbPassword);
        assert_eq!(
            rows(&details),
            [
                ("Server", "[::1]:5432 / shop"),
                ("TLS", "prefer"),
                ("User", "app")
            ]
        );
    }

    #[test]
    fn an_ssh_prompt_names_the_tunnel_and_its_user() {
        let mut p = profile(Engine::Redis);
        p.host = "cache".into();
        p.port = 6379;
        p.options.redis_db = 2;
        p.ssh = SshSettings {
            enabled: true,
            host: "bastion".into(),
            port: 22,
            username: "ops".into(),
            ..SshSettings::default()
        };
        let details = prompt_details(&p, SecretKindName::SshPassword);
        assert_eq!(
            rows(&details),
            [
                ("Server", "cache:6379 / db2"),
                ("Through", "ops@bastion:22"),
                ("User", "ops")
            ],
            "Redis on prefer leaves the TLS row out"
        );
    }

    #[test]
    fn a_tls_passphrase_prompt_names_the_key_file_and_no_user() {
        let mut p = profile(Engine::Mysql);
        p.database = None;
        p.host = "db".into();
        p.port = 3306;
        p.tls.mode = TlsMode::VerifyFull;
        p.tls.client_key_path = Some("/keys/client.key".into());
        let details = prompt_details(&p, SecretKindName::TlsKeyPassphrase);
        assert_eq!(
            rows(&details),
            [
                ("Server", "db:3306"),
                ("TLS", "verify-full"),
                ("Key file", "/keys/client.key")
            ]
        );
    }
}
