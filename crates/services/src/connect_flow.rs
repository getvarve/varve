//! Connecting with prompts, shared by every interface: what to do after a
//! failed connect (ask for a secret, trust an SSH host key, give up), the
//! secrets typed without "Save in keychain" that live only in memory for
//! this app run, and the attempt that ties them together.
//!
//! Port of `packages/ui/src/lib/connectFlow.ts` and the state of
//! `packages/ui/src/composables/useConnect.ts`. The interface only shows the
//! prompts; every decision about where a typed secret may go is made here.

use std::collections::HashMap;
use std::sync::Mutex;

use varve_driver::ErrorKind;
use varve_records::{ConnectionProfile, SecretKindName, SshAuthMethod, SshSettings};

use crate::commands::{CmdError, SecretInput, TypedFor, reusable_secrets};
use crate::sessions::SessionError;

/// Driver error code: the passphrase does not decrypt the TLS client key
/// (`varve_driver::tls_key`).
pub const TLS_PASSPHRASE_WRONG: &str = varve_driver::tls_key::PASSPHRASE_WRONG;

/// How many prompts and retries one connect may take.
const MAX_ROUNDS: usize = 6;

/// What to do after a connect attempt failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectStep {
    /// Ask for `secret`; `reason` is the server's refusal when it refused one.
    AskSecret {
        /// Which secret.
        secret: SecretKindName,
        /// Why it is asked again, when a server refused the last one.
        reason: Option<String>,
    },
    /// Ask whether to trust the SSH host key that `host:port` presented.
    TrustHostKey {
        /// `host_key_unknown` or `host_key_changed`.
        code: String,
        /// Fingerprints to show.
        fingerprints: Vec<String>,
        /// The presented key, to trust after the user confirms.
        presented_key: String,
        /// The SSH host that presented it (from the error, not the profile).
        host: String,
        /// Its port.
        port: u16,
    },
    /// Nothing to ask: the error stands.
    Fail,
}

/// The SSH secret the tunnel signs in with, or `None` for the agent or no
/// tunnel.
#[must_use]
pub fn ssh_secret_kind(ssh: &SshSettings) -> Option<SecretKindName> {
    if !ssh.enabled {
        return None;
    }
    match ssh.auth {
        SshAuthMethod::Password => Some(SecretKindName::SshPassword),
        SshAuthMethod::KeyFile => Some(SecretKindName::SshKeyPassphrase),
        SshAuthMethod::Agent => None,
    }
}

/// Decides how to recover from a failed `open_session` or
/// `test_connection`: prompt for the secret the services asked for, ask to
/// trust a host key, or prompt again after an authentication failure.
/// Everything else fails.
///
/// The services never report `secretRequired` for the database password; a
/// missing or wrong one is a driver `auth` error, answered with the password
/// prompt as well. An encrypted TLS client key without a passphrase is
/// `secretRequired`; a wrong passphrase is a driver error with code
/// [`TLS_PASSPHRASE_WRONG`], answered with the passphrase prompt again.
#[must_use]
pub fn next_connect_step(error: &CmdError, ssh: &SshSettings) -> ConnectStep {
    match error {
        CmdError::SecretRequired { secret } => ConnectStep::AskSecret {
            secret: *secret,
            reason: None,
        },
        CmdError::Tunnel {
            message,
            code,
            fingerprints,
            presented_key,
            host,
            port,
        } => {
            if code == "host_key_unknown" || code == "host_key_changed" {
                // Trust exactly the server that presented the key; without
                // it there is nothing safe to trust.
                return match (presented_key, host, port) {
                    (Some(key), Some(host), Some(port)) if !key.is_empty() => {
                        ConnectStep::TrustHostKey {
                            code: code.clone(),
                            fingerprints: fingerprints.clone(),
                            presented_key: key.clone(),
                            host: host.clone(),
                            port: *port,
                        }
                    }
                    _ => ConnectStep::Fail,
                };
            }
            match ssh_secret_kind(ssh) {
                Some(secret) if code == "auth" => ConnectStep::AskSecret {
                    secret,
                    reason: Some(message.clone()),
                },
                _ => ConnectStep::Fail,
            }
        }
        CmdError::Session {
            error: SessionError::Driver { error },
        } => {
            if error.kind == ErrorKind::Auth {
                ConnectStep::AskSecret {
                    secret: SecretKindName::DbPassword,
                    reason: Some(error.message.clone()),
                }
            } else if error.code.as_deref() == Some(TLS_PASSPHRASE_WRONG) {
                ConnectStep::AskSecret {
                    secret: SecretKindName::TlsKeyPassphrase,
                    reason: Some(error.message.clone()),
                }
            } else {
                ConnectStep::Fail
            }
        }
        _ => ConnectStep::Fail,
    }
}

/// True when the session behind a tab is gone: the server dropped the
/// connection, or the services no longer know the session id. The tab then
/// offers to connect again instead of showing a query error.
#[must_use]
pub fn is_lost_session(error: &CmdError) -> bool {
    match error {
        CmdError::Session {
            error: SessionError::NotFound { .. },
        } => true,
        CmdError::Session {
            error: SessionError::Driver { error },
        } => error.kind == ErrorKind::ConnectionLost,
        _ => false,
    }
}

/// A place for a typed secret: one per kind of secret a connect sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// The database password.
    Password,
    /// The SSH password or key passphrase.
    SshSecret,
    /// The TLS client key passphrase.
    TlsPassphrase,
}

impl Slot {
    const ALL: [Slot; 3] = [Slot::Password, Slot::SshSecret, Slot::TlsPassphrase];

    /// The slot a secret kind goes in.
    #[must_use]
    pub fn of(kind: SecretKindName) -> Self {
        match kind {
            SecretKindName::DbPassword => Slot::Password,
            SecretKindName::SshPassword | SecretKindName::SshKeyPassphrase => Slot::SshSecret,
            SecretKindName::TlsKeyPassphrase => Slot::TlsPassphrase,
        }
    }
}

/// Secrets typed for a connect, one per slot. Never printed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TypedSecrets {
    /// The database password.
    pub password: Option<String>,
    /// The SSH password or key passphrase.
    pub ssh_secret: Option<String>,
    /// The TLS client key passphrase.
    pub tls_passphrase: Option<String>,
}

impl TypedSecrets {
    /// Whether a secret of `kind` was typed.
    #[must_use]
    pub fn has(&self, kind: SecretKindName) -> bool {
        match Slot::of(kind) {
            Slot::Password => self.password.is_some(),
            Slot::SshSecret => self.ssh_secret.is_some(),
            Slot::TlsPassphrase => self.tls_passphrase.is_some(),
        }
    }
}

impl std::fmt::Debug for TypedSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shown = |value: &Option<String>| value.as_ref().map(|_| "[redacted]");
        f.debug_struct("TypedSecrets")
            .field("password", &shown(&self.password))
            .field("ssh_secret", &shown(&self.ssh_secret))
            .field("tls_passphrase", &shown(&self.tls_passphrase))
            .finish()
    }
}

impl TypedSecrets {
    /// The secret in `slot`.
    #[must_use]
    pub fn get(&self, slot: Slot) -> Option<&String> {
        match slot {
            Slot::Password => self.password.as_ref(),
            Slot::SshSecret => self.ssh_secret.as_ref(),
            Slot::TlsPassphrase => self.tls_passphrase.as_ref(),
        }
    }

    fn slot_mut(&mut self, slot: Slot) -> &mut Option<String> {
        match slot {
            Slot::Password => &mut self.password,
            Slot::SshSecret => &mut self.ssh_secret,
            Slot::TlsPassphrase => &mut self.tls_passphrase,
        }
    }

    /// No secret at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        Slot::ALL.iter().all(|slot| self.get(*slot).is_none())
    }
}

/// The typed (not saved) secrets that may still be used after a profile was
/// edited from `saved` to `edited`, by the same rule as
/// [`reusable_secrets`]: the database password only while it reaches the
/// same server and account the same way, the SSH secret only for the same
/// tunnel, the TLS key passphrase only for the same key file. A secret must
/// never reach a server, route or weaker channel the user just typed in.
#[must_use]
pub fn reusable_typed_secrets(
    saved: &ConnectionProfile,
    edited: &ConnectionProfile,
    secrets: &TypedSecrets,
) -> TypedSecrets {
    let mut every = saved.clone();
    every.saved_secrets = vec![
        SecretKindName::DbPassword,
        SecretKindName::SshPassword,
        SecretKindName::SshKeyPassphrase,
        SecretKindName::TlsKeyPassphrase,
    ];
    let allowed = reusable_secrets(&every, edited);
    let may = |slot: Slot| allowed.iter().any(|kind| Slot::of(*kind) == slot);
    let mut out = TypedSecrets::default();
    for slot in Slot::ALL {
        if may(slot) {
            out.slot_mut(slot).clone_from(&secrets.get(slot).cloned());
        }
    }
    out
}

/// A fingerprint of everything that decides where typed secrets may go; it
/// changes whenever reuse could.
#[must_use]
pub fn identity_fingerprint(profile: &ConnectionProfile) -> String {
    serde_json::json!([
        profile.engine,
        profile.host.to_ascii_lowercase(),
        profile.port,
        profile.username,
        profile.ssh.enabled,
        profile.ssh.host.to_ascii_lowercase(),
        profile.ssh.port,
        profile.ssh.username,
        profile.ssh.auth,
        profile.ssh.key_path,
        profile.tls.mode,
        profile.tls.ca_path,
        profile.tls.client_key_path,
    ])
    .to_string()
}

/// A typed secret and the profile `version` it was typed for.
#[derive(Clone, PartialEq, Eq)]
struct Kept {
    value: String,
    typed_for: i64,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct KeptSecrets(HashMap<Slot, Kept>);

#[derive(Default)]
struct VaultState {
    kept: HashMap<String, KeptSecrets>,
    /// Bumped whenever a connection's identity changes (an edit to another
    /// server or route) or it is deleted: a connect that started before
    /// writes nothing back.
    generations: HashMap<String, u64>,
    /// The version the editor last saved a connection as in this app run:
    /// what secrets typed in its form belong to when the editor keeps them.
    edited_to: HashMap<String, i64>,
}

impl VaultState {
    fn generation(&self, id: &str) -> u64 {
        self.generations.get(id).copied().unwrap_or(0)
    }

    fn bump(&mut self, id: &str) {
        *self.generations.entry(id.to_owned()).or_insert(0) += 1;
    }

    fn keep(&mut self, id: &str, kept: KeptSecrets) {
        if kept.0.is_empty() {
            self.kept.remove(id);
        } else {
            self.kept.insert(id.to_owned(), kept);
        }
    }

    fn follow_edit(&mut self, before: &ConnectionProfile, after: &ConnectionProfile) {
        if identity_fingerprint(before) != identity_fingerprint(after) {
            self.bump(&before.id);
        }
        let Some(current) = self.kept.get(&before.id).cloned() else {
            return;
        };
        let mut older = TypedSecrets::default();
        for (slot, secret) in &current.0 {
            if secret.typed_for <= before.version {
                *older.slot_mut(*slot) = Some(secret.value.clone());
            }
        }
        let reusable = reusable_typed_secrets(before, after, &older);
        let kept = current
            .0
            .into_iter()
            .filter(|(slot, secret)| {
                secret.typed_for > before.version || reusable.get(*slot).is_some()
            })
            .collect();
        self.keep(&before.id, KeptSecrets(kept));
    }
}

/// Secrets typed without "Save in keychain": they live only in this
/// process, are sent to connects with the profile version they were typed
/// for (the services refuse one typed before an edit moved the connection
/// to another server), and are gone when the app quits.
#[derive(Default)]
pub struct TypedSecretVault {
    state: Mutex<VaultState>,
}

impl std::fmt::Debug for TypedSecretVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TypedSecretVault([redacted])")
    }
}

impl TypedSecretVault {
    fn with<T>(&self, f: impl FnOnce(&mut VaultState) -> T) -> T {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut state)
    }

    /// Keeps secrets typed in the connection editor. `typed_for` is the
    /// profile version they were typed for; `None` is the version the
    /// editor saved the connection as in this app run (see
    /// [`Self::retain_after_edit`]), and for a connection the editor only
    /// created the lowest one.
    pub fn remember(&self, id: &str, secrets: &TypedSecrets, typed_for: Option<i64>) {
        self.with(|state| {
            let version = typed_for
                .or_else(|| state.edited_to.get(id).copied())
                .unwrap_or(0);
            let mut kept = state.kept.get(id).cloned().unwrap_or_default();
            for slot in Slot::ALL {
                if let Some(value) = secrets.get(slot) {
                    kept.0.insert(
                        slot,
                        Kept {
                            value: value.clone(),
                            typed_for: version,
                        },
                    );
                }
            }
            state.keep(id, kept);
        });
    }

    /// The secrets kept for a connection.
    #[must_use]
    pub fn typed_of(&self, id: &str) -> TypedSecrets {
        self.with(|state| {
            let mut out = TypedSecrets::default();
            if let Some(kept) = state.kept.get(id) {
                for (slot, secret) in &kept.0 {
                    *out.slot_mut(*slot) = Some(secret.value.clone());
                }
            }
            out
        })
    }

    /// The connections something is held for: typed secrets or the version
    /// the editor saved.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.with(|state| {
            let mut ids: Vec<String> = state
                .kept
                .keys()
                .chain(state.edited_to.keys())
                .cloned()
                .collect();
            ids.sort();
            ids.dedup();
            ids
        })
    }

    /// After the editor saved `after` over `before`: keeps only the typed
    /// secrets that still belong to the same server and tunnel.
    pub fn retain_after_edit(&self, before: &ConnectionProfile, after: &ConnectionProfile) {
        self.with(|state| {
            state.edited_to.insert(after.id.clone(), after.version);
            state.follow_edit(before, after);
        });
    }

    /// The same for a change made elsewhere (an MCP client), learnt by
    /// reloading the records.
    pub fn follow_external_edit(&self, before: &ConnectionProfile, after: &ConnectionProfile) {
        self.with(|state| state.follow_edit(before, after));
    }

    /// Forgets everything held for a connection (it was deleted).
    pub fn forget(&self, id: &str) {
        self.with(|state| {
            state.bump(id);
            state.kept.remove(id);
            state.edited_to.remove(id);
        });
    }

    /// Forgets every typed secret: when the stored settings could not be
    /// read after an outside change, none can be checked against them.
    pub fn forget_all(&self) {
        self.with(|state| {
            let ids: Vec<String> = state.kept.keys().cloned().collect();
            for id in ids {
                state.bump(&id);
                state.kept.remove(&id);
                state.edited_to.remove(&id);
            }
        });
    }

    fn generation(&self, id: &str) -> u64 {
        self.with(|state| state.generation(id))
    }
}

/// What one connect call sends: the secrets and the version each was typed
/// for.
pub struct ConnectRequest {
    /// For each secret, the profile version it was typed for.
    pub typed_for: TypedFor,
    /// The database password.
    pub password: Option<SecretInput>,
    /// The SSH secret.
    pub ssh_secret: Option<SecretInput>,
    /// The TLS key passphrase.
    pub tls_passphrase: Option<SecretInput>,
}

/// What an attempt asks of the user after a failed call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    /// Ask for a secret.
    Secret {
        /// Which secret.
        secret: SecretKindName,
        /// Why it is asked again, when a server refused the last one.
        reason: Option<String>,
    },
    /// Ask whether to trust an SSH host key.
    HostKey {
        /// `host_key_unknown` or `host_key_changed`.
        code: String,
        /// Fingerprints to show.
        fingerprints: Vec<String>,
        /// The SSH host that presented it.
        host: String,
        /// Its port.
        port: u16,
    },
}

/// A secret that connected but could not be saved in the keychain: it is
/// kept in memory for this app run instead, and the error is reported.
#[derive(Debug)]
pub struct SaveFailure {
    /// Which secret.
    pub secret: SecretKindName,
    /// Why the keychain refused it.
    pub error: CmdError,
}

fn settings_changed() -> CmdError {
    CmdError::Internal {
        message: "The connection settings changed while connecting. Connect again.".into(),
    }
}

/// One connect of a saved profile (`open_session`, or `test_connection` on
/// it) with its prompts. The caller runs the call with [`Self::request`],
/// then reports the outcome with [`Self::succeeded`] or [`Self::failed`],
/// shows the prompt `failed` returns and answers it with
/// [`Self::answer_secret`] or [`Self::trust`], and calls again.
pub struct ConnectAttempt {
    profile: ConnectionProfile,
    secrets: HashMap<Slot, Kept>,
    generation: u64,
    to_save: Vec<(SecretKindName, String)>,
    pending_key: Option<(String, u16, String)>,
    rounds: usize,
    remember: bool,
}

impl std::fmt::Debug for ConnectAttempt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectAttempt")
            .field("connection", &self.profile.id)
            .field("rounds", &self.rounds)
            .finish_non_exhaustive()
    }
}

impl ConnectAttempt {
    /// Starts with the secrets kept for the connection, then `initial`
    /// (typed in the editor for this very version) on top. `remember`:
    /// keep typed secrets in memory afterwards (the editor's Test does not,
    /// so a password typed for an edit that is then discarded is not used
    /// again).
    #[must_use]
    pub fn start(
        vault: &TypedSecretVault,
        profile: ConnectionProfile,
        initial: &TypedSecrets,
        remember: bool,
    ) -> Self {
        let mut secrets: HashMap<Slot, Kept> = vault.with(|state| {
            state
                .kept
                .get(&profile.id)
                .map(|kept| kept.0.clone())
                .unwrap_or_default()
        });
        for slot in Slot::ALL {
            if let Some(value) = initial.get(slot) {
                secrets.insert(
                    slot,
                    Kept {
                        value: value.clone(),
                        typed_for: profile.version,
                    },
                );
            }
        }
        let generation = vault.generation(&profile.id);
        Self {
            profile,
            secrets,
            generation,
            to_save: Vec::new(),
            pending_key: None,
            rounds: 0,
            remember,
        }
    }

    /// The profile this attempt connects.
    #[must_use]
    pub fn profile(&self) -> &ConnectionProfile {
        &self.profile
    }

    fn stale(&self, vault: &TypedSecretVault) -> bool {
        vault.generation(&self.profile.id) != self.generation
    }

    /// What the next call sends.
    ///
    /// # Errors
    /// The settings changed to another server or route since the attempt
    /// started, or it took too many rounds.
    pub fn request(&mut self, vault: &TypedSecretVault) -> Result<ConnectRequest, CmdError> {
        if self.stale(vault) {
            return Err(settings_changed());
        }
        if self.rounds >= MAX_ROUNDS {
            return Err(CmdError::Internal {
                message: "Too many attempts to connect. Check the connection settings.".into(),
            });
        }
        self.rounds += 1;
        let take = |slot: Slot| {
            self.secrets
                .get(&slot)
                .map(|kept| (SecretInput::new(kept.value.clone()), kept.typed_for))
        };
        let password = take(Slot::Password);
        let ssh_secret = take(Slot::SshSecret);
        let tls_passphrase = take(Slot::TlsPassphrase);
        Ok(ConnectRequest {
            typed_for: TypedFor {
                password: password.as_ref().map(|(_, v)| *v),
                ssh_secret: ssh_secret.as_ref().map(|(_, v)| *v),
                tls_passphrase: tls_passphrase.as_ref().map(|(_, v)| *v),
            },
            password: password.map(|(s, _)| s),
            ssh_secret: ssh_secret.map(|(s, _)| s),
            tls_passphrase: tls_passphrase.map(|(s, _)| s),
        })
    }

    /// The call succeeded: saves the answers the user asked to save with
    /// `save` (a keychain failure keeps that one in memory instead and is
    /// returned), and keeps the other typed secrets in memory unless the
    /// attempt does not remember. Nothing is kept when the connection was
    /// edited to another server or route, or deleted, meanwhile.
    pub fn succeeded(
        self,
        vault: &TypedSecretVault,
        mut save: impl FnMut(&str, SecretKindName, SecretInput, i64) -> Result<(), CmdError>,
    ) -> Vec<SaveFailure> {
        if self.stale(vault) {
            return Vec::new();
        }
        let mut failures = Vec::new();
        let mut remembered: HashMap<Slot, Kept> = HashMap::new();
        for (kind, value) in &self.to_save {
            if let Err(error) = save(
                &self.profile.id,
                *kind,
                SecretInput::new(value.clone()),
                self.profile.version,
            ) {
                remembered.insert(
                    Slot::of(*kind),
                    Kept {
                        value: value.clone(),
                        typed_for: self.profile.version,
                    },
                );
                failures.push(SaveFailure {
                    secret: *kind,
                    error,
                });
            }
        }
        for slot in Slot::ALL {
            let saved = self.to_save.iter().any(|(kind, _)| Slot::of(*kind) == slot);
            if !saved && let Some(kept) = self.secrets.get(&slot) {
                remembered.insert(slot, kept.clone());
            }
        }
        if self.remember {
            vault.with(|state| state.keep(&self.profile.id, KeptSecrets(remembered)));
        }
        failures
    }

    /// The call failed with `error`: returns the prompt to show, or the
    /// error when nothing can be asked.
    ///
    /// # Errors
    /// The error stands (or the settings changed under the attempt).
    pub fn failed(
        &mut self,
        vault: &TypedSecretVault,
        error: CmdError,
    ) -> Result<Prompt, CmdError> {
        if let CmdError::SecretRequired { secret } = &error {
            let slot = Slot::of(*secret);
            if let Some(sent) = self.secrets.get(&slot) {
                // The services refused a secret that was sent: it was typed
                // before an edit that made secrets of its kind unusable.
                if sent.typed_for >= self.profile.version {
                    // Typed for this very profile: what was shown is outdated.
                    return Err(settings_changed());
                }
                // Typed earlier in this app run for older settings: not used
                // again, and the prompt asks for this one. The other kept
                // secrets stay; the services check each in its turn.
                self.secrets.remove(&slot);
                let version = self.profile.version;
                let id = self.profile.id.clone();
                vault.with(|state| {
                    if let Some(mut kept) = state.kept.get(&id).cloned()
                        && kept.0.get(&slot).is_some_and(|k| k.typed_for < version)
                    {
                        kept.0.remove(&slot);
                        state.keep(&id, kept);
                    }
                });
            }
        }
        match next_connect_step(&error, &self.profile.ssh) {
            ConnectStep::Fail => Err(error),
            ConnectStep::TrustHostKey {
                code,
                fingerprints,
                presented_key,
                host,
                port,
            } => {
                self.pending_key = Some((host.clone(), port, presented_key));
                Ok(Prompt::HostKey {
                    code,
                    fingerprints,
                    host,
                    port,
                })
            }
            ConnectStep::AskSecret { secret, reason } => {
                // A refusal of a secret this attempt never sent only says it
                // is missing: the prompt asks for it without an error.
                let sent = self.secrets.contains_key(&Slot::of(secret))
                    || self.profile.saved_secrets.contains(&secret);
                Ok(Prompt::Secret {
                    secret,
                    reason: reason.filter(|_| sent),
                })
            }
        }
    }

    /// The user typed `value` for `secret`; `save` keeps it in the keychain
    /// once the connect works.
    ///
    /// # Errors
    /// The settings changed while the prompt was open.
    pub fn answer_secret(
        &mut self,
        vault: &TypedSecretVault,
        secret: SecretKindName,
        value: String,
        save: bool,
    ) -> Result<(), CmdError> {
        if self.stale(vault) {
            return Err(settings_changed());
        }
        self.secrets.insert(
            Slot::of(secret),
            Kept {
                value: value.clone(),
                typed_for: self.profile.version,
            },
        );
        self.to_save.retain(|(kind, _)| *kind != secret);
        if save {
            self.to_save.push((secret, value));
        }
        Ok(())
    }

    /// The user trusts the host key last asked about: the host, port and
    /// key to record, exactly as the server presented them.
    ///
    /// # Errors
    /// No host key was asked about, or the settings changed meanwhile.
    pub fn trust(&mut self, vault: &TypedSecretVault) -> Result<(String, u16, String), CmdError> {
        if self.stale(vault) {
            return Err(settings_changed());
        }
        self.pending_key.take().ok_or_else(|| CmdError::Internal {
            message: "No host key is waiting to be trusted.".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use varve_driver::DriverError;
    use varve_records::ConnectionInput;

    fn profile(host: &str, version: i64) -> ConnectionProfile {
        let input: ConnectionInput = serde_json::from_value(serde_json::json!({
            "name": "db", "engine": "postgres", "host": host, "port": 5432,
            "username": "app",
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        ConnectionProfile {
            id: "c1".into(),
            workspace_id: "personal".into(),
            folder_id: None,
            name: input.name,
            color: None,
            sort_order: 0,
            engine: input.engine,
            host: input.host,
            port: 5432,
            database: None,
            username: input.username,
            environment: input.environment,
            tls: input.tls,
            ssh: input.ssh,
            options: input.options,
            saved_secrets: Vec::new(),
            created_at: 0,
            updated_at: 0,
            version,
        }
    }

    fn with_ssh(mut p: ConnectionProfile, auth: SshAuthMethod) -> ConnectionProfile {
        p.ssh = SshSettings {
            enabled: true,
            host: "bastion".into(),
            port: 22,
            username: "kim".into(),
            auth,
            key_path: Some("/k".into()),
        };
        p
    }

    fn auth_error() -> CmdError {
        CmdError::Session {
            error: SessionError::Driver {
                error: DriverError::new(ErrorKind::Auth, "password authentication failed"),
            },
        }
    }

    fn tunnel(code: &str, key: Option<&str>) -> CmdError {
        CmdError::Tunnel {
            message: "ssh says no".into(),
            code: code.into(),
            fingerprints: vec!["SHA256:abc".into()],
            presented_key: key.map(Into::into),
            host: Some("bastion".into()),
            port: Some(2222),
        }
    }

    fn secrets(password: &str) -> TypedSecrets {
        TypedSecrets {
            password: Some(password.into()),
            ..TypedSecrets::default()
        }
    }

    #[test]
    fn asks_for_the_secret_the_services_name() {
        let step = next_connect_step(
            &CmdError::SecretRequired {
                secret: SecretKindName::TlsKeyPassphrase,
            },
            &SshSettings::default(),
        );
        assert_eq!(
            step,
            ConnectStep::AskSecret {
                secret: SecretKindName::TlsKeyPassphrase,
                reason: None
            }
        );
    }

    #[test]
    fn asks_for_the_password_again_after_an_auth_error_with_the_reason() {
        let step = next_connect_step(&auth_error(), &SshSettings::default());
        assert_eq!(
            step,
            ConnectStep::AskSecret {
                secret: SecretKindName::DbPassword,
                reason: Some("password authentication failed".into())
            }
        );
    }

    #[test]
    fn asks_for_the_tls_passphrase_again_when_it_was_wrong() {
        let mut error = DriverError::new(ErrorKind::Tls, "bad passphrase");
        error.code = Some(TLS_PASSPHRASE_WRONG.into());
        let step = next_connect_step(
            &CmdError::Session {
                error: SessionError::Driver { error },
            },
            &SshSettings::default(),
        );
        assert!(matches!(
            step,
            ConnectStep::AskSecret {
                secret: SecretKindName::TlsKeyPassphrase,
                ..
            }
        ));
    }

    #[test]
    fn trusts_only_the_host_that_presented_the_key() {
        let step = next_connect_step(
            &tunnel("host_key_unknown", Some("ssh-ed25519 AAAA")),
            &SshSettings::default(),
        );
        assert_eq!(
            step,
            ConnectStep::TrustHostKey {
                code: "host_key_unknown".into(),
                fingerprints: vec!["SHA256:abc".into()],
                presented_key: "ssh-ed25519 AAAA".into(),
                host: "bastion".into(),
                port: 2222,
            }
        );
        assert_eq!(
            next_connect_step(&tunnel("host_key_changed", None), &SshSettings::default()),
            ConnectStep::Fail
        );
    }

    #[test]
    fn asks_for_the_ssh_secret_after_a_tunnel_auth_error_unless_the_agent_signs_in() {
        let password = with_ssh(profile("db", 1), SshAuthMethod::Password);
        assert!(matches!(
            next_connect_step(&tunnel("auth", None), &password.ssh),
            ConnectStep::AskSecret {
                secret: SecretKindName::SshPassword,
                ..
            }
        ));
        let key = with_ssh(profile("db", 1), SshAuthMethod::KeyFile);
        assert!(matches!(
            next_connect_step(&tunnel("auth", None), &key.ssh),
            ConnectStep::AskSecret {
                secret: SecretKindName::SshKeyPassphrase,
                ..
            }
        ));
        let agent = with_ssh(profile("db", 1), SshAuthMethod::Agent);
        assert_eq!(
            next_connect_step(&tunnel("auth", None), &agent.ssh),
            ConnectStep::Fail
        );
    }

    #[test]
    fn other_errors_fail() {
        let refused = CmdError::Session {
            error: SessionError::Driver {
                error: DriverError::new(ErrorKind::Connect, "refused"),
            },
        };
        assert_eq!(
            next_connect_step(&refused, &SshSettings::default()),
            ConnectStep::Fail
        );
        assert!(!is_lost_session(&refused));
        let lost = CmdError::Session {
            error: SessionError::Driver {
                error: DriverError::new(ErrorKind::ConnectionLost, "gone"),
            },
        };
        assert!(is_lost_session(&lost));
        assert!(is_lost_session(&CmdError::Session {
            error: SessionError::NotFound {
                session_id: "s".into()
            }
        }));
    }

    #[test]
    fn typed_secrets_follow_an_edit_only_to_the_same_server() {
        let before = profile("db.internal", 1);
        let typed = TypedSecrets {
            password: Some("pw".into()),
            ssh_secret: Some("ssh".into()),
            tls_passphrase: Some("tls".into()),
        };
        let same = reusable_typed_secrets(&before, &profile("DB.internal", 2), &typed);
        assert_eq!(same.password.as_deref(), Some("pw"));
        let moved = reusable_typed_secrets(&before, &profile("evil.example", 2), &typed);
        assert_eq!(moved.password, None);
        let mut other_user = profile("db.internal", 2);
        other_user.username = Some("root".into());
        assert_eq!(
            reusable_typed_secrets(&before, &other_user, &typed).password,
            None
        );
        let mut weaker = profile("db.internal", 2);
        weaker.tls.mode = varve_driver::TlsMode::Disable;
        assert_eq!(
            reusable_typed_secrets(&before, &weaker, &typed).password,
            None
        );
        assert_eq!(same.ssh_secret, None, "no tunnel on either side");
        assert_eq!(same.tls_passphrase, None, "no client key");
    }

    #[test]
    fn the_vault_keeps_secrets_per_version_and_drops_them_after_a_move() {
        let vault = TypedSecretVault::default();
        let before = profile("db.internal", 1);
        vault.remember("c1", &secrets("pw"), Some(1));
        vault.retain_after_edit(&before, &profile("db.internal", 2));
        assert_eq!(vault.typed_of("c1").password.as_deref(), Some("pw"));
        vault.retain_after_edit(&profile("db.internal", 2), &profile("evil.example", 3));
        assert!(vault.typed_of("c1").is_empty());
        assert_eq!(vault.ids(), ["c1"]);
        vault.forget("c1");
        assert!(vault.ids().is_empty());
    }

    #[test]
    fn a_secret_typed_after_the_edit_survives_it() {
        let vault = TypedSecretVault::default();
        vault.remember("c1", &secrets("new"), Some(3));
        vault.follow_external_edit(&profile("db.internal", 2), &profile("other", 3));
        assert_eq!(vault.typed_of("c1").password.as_deref(), Some("new"));
    }

    #[test]
    fn forget_all_clears_every_connection() {
        let vault = TypedSecretVault::default();
        vault.remember("c1", &secrets("a"), Some(1));
        vault.remember("c2", &secrets("b"), Some(1));
        vault.forget_all();
        assert!(vault.typed_of("c1").is_empty() && vault.typed_of("c2").is_empty());
    }

    #[test]
    fn an_attempt_prompts_answers_and_keeps_the_typed_password_in_memory() {
        let vault = TypedSecretVault::default();
        let mut attempt =
            ConnectAttempt::start(&vault, profile("db", 4), &TypedSecrets::default(), true);
        let first = attempt.request(&vault).unwrap_or_else(|e| panic!("{e}"));
        assert!(first.password.is_none());
        let prompt = attempt
            .failed(&vault, auth_error())
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(
            prompt,
            Prompt::Secret {
                secret: SecretKindName::DbPassword,
                ..
            }
        ));
        attempt
            .answer_secret(&vault, SecretKindName::DbPassword, "pw".into(), false)
            .unwrap_or_else(|e| panic!("{e}"));
        let second = attempt.request(&vault).unwrap_or_else(|e| panic!("{e}"));
        assert!(second.password.is_some());
        assert_eq!(second.typed_for.password, Some(4));
        let failures = attempt.succeeded(&vault, |_, _, _, _| panic!("nothing to save"));
        assert!(failures.is_empty());
        assert_eq!(vault.typed_of("c1").password.as_deref(), Some("pw"));
    }

    #[test]
    fn a_refusal_shows_its_reason_only_for_a_password_that_was_sent() {
        let vault = TypedSecretVault::default();
        let mut attempt =
            ConnectAttempt::start(&vault, profile("db", 4), &TypedSecrets::default(), true);
        attempt.request(&vault).unwrap_or_else(|e| panic!("{e}"));
        let missing = attempt
            .failed(&vault, auth_error())
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            missing,
            Prompt::Secret {
                secret: SecretKindName::DbPassword,
                reason: None
            }
        );
        attempt
            .answer_secret(&vault, SecretKindName::DbPassword, "wrong".into(), false)
            .unwrap_or_else(|e| panic!("{e}"));
        attempt.request(&vault).unwrap_or_else(|e| panic!("{e}"));
        let refused = attempt
            .failed(&vault, auth_error())
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(
            refused,
            Prompt::Secret {
                secret: SecretKindName::DbPassword,
                reason: Some(_)
            }
        ));
    }

    #[test]
    fn typed_secrets_say_which_kinds_were_typed() {
        let typed = TypedSecrets {
            ssh_secret: Some("s".into()),
            ..TypedSecrets::default()
        };
        assert!(typed.has(SecretKindName::SshPassword));
        assert!(typed.has(SecretKindName::SshKeyPassphrase));
        assert!(!typed.has(SecretKindName::DbPassword));
        assert!(!typed.has(SecretKindName::TlsKeyPassphrase));
    }

    #[test]
    fn an_answer_to_save_goes_to_the_keychain_and_a_failed_save_stays_in_memory() {
        let vault = TypedSecretVault::default();
        let mut attempt =
            ConnectAttempt::start(&vault, profile("db", 2), &TypedSecrets::default(), true);
        attempt
            .answer_secret(&vault, SecretKindName::DbPassword, "pw".into(), true)
            .unwrap_or_else(|e| panic!("{e}"));
        let mut saved = Vec::new();
        let failures = attempt.succeeded(&vault, |id, kind, _, version| {
            saved.push((id.to_owned(), kind, version));
            Ok(())
        });
        assert!(failures.is_empty());
        assert_eq!(saved, [("c1".to_owned(), SecretKindName::DbPassword, 2)]);
        assert!(
            vault.typed_of("c1").is_empty(),
            "saved, so not kept in memory"
        );

        let mut again =
            ConnectAttempt::start(&vault, profile("db", 2), &TypedSecrets::default(), true);
        again
            .answer_secret(&vault, SecretKindName::DbPassword, "pw2".into(), true)
            .unwrap_or_else(|e| panic!("{e}"));
        let failures = again.succeeded(&vault, |_, _, _, _| {
            Err(CmdError::Keychain {
                message: "locked".into(),
                profile: None,
            })
        });
        assert_eq!(failures.len(), 1);
        assert_eq!(vault.typed_of("c1").password.as_deref(), Some("pw2"));
    }

    #[test]
    fn the_editor_test_does_not_remember() {
        let vault = TypedSecretVault::default();
        let attempt = ConnectAttempt::start(&vault, profile("db", 1), &secrets("typed"), false);
        let failures = attempt.succeeded(&vault, |_, _, _, _| Ok(()));
        assert!(failures.is_empty());
        assert!(vault.typed_of("c1").is_empty());
    }

    #[test]
    fn a_refused_old_secret_is_dropped_and_asked_again() {
        let vault = TypedSecretVault::default();
        vault.remember("c1", &secrets("old"), Some(1));
        let mut attempt =
            ConnectAttempt::start(&vault, profile("db", 3), &TypedSecrets::default(), true);
        let sent = attempt.request(&vault).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(sent.typed_for.password, Some(1));
        let prompt = attempt
            .failed(
                &vault,
                CmdError::SecretRequired {
                    secret: SecretKindName::DbPassword,
                },
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(
            prompt,
            Prompt::Secret {
                secret: SecretKindName::DbPassword,
                ..
            }
        ));
        assert!(vault.typed_of("c1").is_empty());
        assert!(
            attempt
                .request(&vault)
                .unwrap_or_else(|e| panic!("{e}"))
                .password
                .is_none()
        );
    }

    #[test]
    fn a_refused_secret_typed_for_this_version_means_the_settings_changed() {
        let vault = TypedSecretVault::default();
        let mut attempt = ConnectAttempt::start(&vault, profile("db", 3), &secrets("now"), true);
        let _ = attempt.request(&vault);
        let error = attempt
            .failed(
                &vault,
                CmdError::SecretRequired {
                    secret: SecretKindName::DbPassword,
                },
            )
            .err();
        assert!(matches!(error, Some(CmdError::Internal { .. })));
    }

    #[test]
    fn an_edit_or_delete_during_the_attempt_stops_it_and_keeps_nothing() {
        let vault = TypedSecretVault::default();
        let mut attempt =
            ConnectAttempt::start(&vault, profile("db", 1), &TypedSecrets::default(), true);
        attempt
            .answer_secret(&vault, SecretKindName::DbPassword, "pw".into(), true)
            .unwrap_or_else(|e| panic!("{e}"));
        vault.forget("c1");
        assert!(matches!(
            attempt.request(&vault),
            Err(CmdError::Internal { .. })
        ));
        let failures =
            attempt.succeeded(&vault, |_, _, _, _| panic!("must not save after a delete"));
        assert!(failures.is_empty());
        assert!(vault.typed_of("c1").is_empty());
    }

    #[test]
    fn a_host_key_prompt_trusts_the_presenting_server() {
        let vault = TypedSecretVault::default();
        let mut attempt =
            ConnectAttempt::start(&vault, profile("db", 1), &TypedSecrets::default(), true);
        assert!(attempt.trust(&vault).is_err(), "nothing asked yet");
        let prompt = attempt
            .failed(&vault, tunnel("host_key_unknown", Some("ssh-ed25519 AAAA")))
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(prompt, Prompt::HostKey { port: 2222, .. }));
        let (host, port, key) = attempt.trust(&vault).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            (host.as_str(), port, key.as_str()),
            ("bastion", 2222, "ssh-ed25519 AAAA")
        );
    }

    #[test]
    fn an_attempt_gives_up_after_too_many_rounds() {
        let vault = TypedSecretVault::default();
        let mut attempt =
            ConnectAttempt::start(&vault, profile("db", 1), &TypedSecrets::default(), true);
        for _ in 0..MAX_ROUNDS {
            assert!(attempt.request(&vault).is_ok());
        }
        assert!(matches!(
            attempt.request(&vault),
            Err(CmdError::Internal { .. })
        ));
    }

    #[test]
    fn nothing_prints_a_secret() {
        let typed = TypedSecrets {
            password: Some("hunter2".into()),
            ..TypedSecrets::default()
        };
        let vault = TypedSecretVault::default();
        vault.remember("c1", &typed, Some(1));
        let attempt = ConnectAttempt::start(&vault, profile("db", 1), &typed, true);
        let printed = format!("{typed:?} {vault:?} {attempt:?}");
        assert!(!printed.contains("hunter2"), "{printed}");
    }
}
