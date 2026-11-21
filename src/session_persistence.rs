//! Credential persistence whose ownership survives cancelled authentication screens.
//!
//! SDK callbacks capture a bound writer, never a Client. All writers and logout deletion share
//! one gate, and failed writes retain the unlocked account and its process lock until retried.
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use matrix_sdk::{AuthSession, Client, SessionTokens};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::base::OdeError;
use crate::config::{ApplicationSettings, Session};

const SAVE_FAILED: &str = "Could not securely save updated credentials. Retrying; keep ode open until storage is available.";
const DELETE_FAILED: &str = "Logged out, but local credentials could not be removed. Retrying; keep ode open until storage is available.";
const STALE: &str = "This account connection is no longer allowed to change saved credentials.";
const INVALID: &str = "The session does not belong to this unlocked account and device.";
const AUTH_LIMIT: usize = 4;
const AUTH_BUSY: &str = "Other account operations are still finishing. Try again in a moment.";

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Clone)]
pub struct SessionSupervisor(Arc<Supervised>);

struct Supervised {
    jobs: Mutex<Vec<JoinHandle<()>>>,
    drain: tokio::sync::Mutex<()>,
    auth_slots: Arc<tokio::sync::Semaphore>,
    failures: Mutex<BTreeMap<usize, &'static str>>,
    status: watch::Sender<Option<String>>,
}

/// A cancelled drain must return unfinished handles to the application owner, rather than
/// detaching tasks and making a later drain report success while credentials are still in use.
struct DrainBatch {
    owner: Arc<Supervised>,
    jobs: Vec<JoinHandle<()>>,
}

impl Drop for DrainBatch {
    fn drop(&mut self) {
        let mut owned = lock(&self.owner.jobs);
        owned.extend(self.jobs.drain(..).filter(|job| !job.is_finished()));
    }
}

impl Default for SessionSupervisor {
    fn default() -> Self {
        Self(Arc::new(Supervised {
            jobs: Mutex::new(Vec::new()),
            drain: tokio::sync::Mutex::new(()),
            auth_slots: Arc::new(tokio::sync::Semaphore::new(AUTH_LIMIT)),
            failures: Mutex::new(BTreeMap::new()),
            status: watch::channel(None).0,
        }))
    }
}

impl SessionSupervisor {
    /// Bound user-started authentication work independently of critical credential repair jobs.
    /// Dropping the UI's cancellation handle does not release an issued request's admission slot.
    pub fn try_spawn_auth(
        &self,
        future: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), String> {
        let slot = self
            .0
            .auth_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| AUTH_BUSY.to_owned())?;
        self.spawn(async move {
            let _slot = slot;
            future.await;
        });
        Ok(())
    }

    /// The caller may drop its UI handle; the application retains this job until drain finishes.
    pub fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        self.spawn_on(&tokio::runtime::Handle::current(), future);
    }

    fn spawn_on(
        &self,
        runtime: &tokio::runtime::Handle,
        future: impl Future<Output = ()> + Send + 'static,
    ) {
        let mut jobs = lock(&self.0.jobs);
        jobs.retain(|job| !job.is_finished());
        jobs.push(runtime.spawn(future));
    }

    /// Call after closing authentication screens and releasing active connections, before Tokio.
    /// Pending credential repairs deliberately keep their profile locked until durable cleanup.
    pub async fn drain(&self) {
        let _drain = self.0.drain.lock().await;
        loop {
            let mut batch = DrainBatch {
                owner: self.0.clone(),
                jobs: std::mem::take(&mut *lock(&self.0.jobs)),
            };
            if batch.jobs.is_empty() {
                return;
            }
            for job in &mut batch.jobs {
                let _ = job.await;
            }
        }
    }

    pub fn status(&self) -> Option<String> {
        self.0.status.borrow().clone()
    }

    pub fn subscribe_status(&self) -> watch::Receiver<Option<String>> {
        self.0.status.subscribe()
    }

    fn report(&self, id: usize, failure: Option<&'static str>) {
        let mut failures = lock(&self.0.failures);
        if let Some(failure) = failure {
            failures.insert(id, failure);
        } else {
            failures.remove(&id);
        }
        let next = failures.values().next().map(|message| (*message).to_owned());
        self.0.status.send_if_modified(|previous| {
            if *previous == next {
                return false;
            }
            *previous = next;
            true
        });
    }

    /// Register before restore/whoami, and again on the newly built persistent Client.
    /// Rebinding invalidates callbacks belonging to the replaced Client generation.
    pub fn install(
        &self,
        settings: &mut ApplicationSettings,
        client: &Client,
    ) -> Result<(), String> {
        settings.unlocked_account().map_err(|error| error.to_string())?;
        let expected = settings.secret_context()?;
        if expected.homeserver.trim_end_matches('/') !=
            client.homeserver().as_str().trim_end_matches('/')
        {
            return Err(INVALID.into());
        }
        let writer = if let Some(previous) = &settings.persistence {
            if !Arc::ptr_eq(&self.0, &previous.inner.supervisor.0) {
                return Err("This account is managed by another active connection.".into());
            }
            previous.validate_settings(settings).map_err(|error| error.to_string())?;
            let mut gate = lock(&previous.inner.gate);
            previous.validate(&gate).map_err(|error| error.to_string())?;
            let generation = gate.generation.checked_add(1).ok_or(STALE)?;
            let writer = Arc::new(Persistence { inner: previous.inner.clone(), generation });
            attach_callbacks(&writer, client)?;
            // SDK registration is fallible. Failed registration must not invalidate the old writer.
            gate.generation = generation;
            writer
        } else {
            static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
            let mut raw = settings.clone();
            raw.persistence = None;
            let device = client
                .session()
                .map(local_session)
                .transpose()
                .map_err(|error| error.to_string())?
                .map(|session| session.device_id().to_owned());
            let writer = Arc::new(Persistence {
                inner: Arc::new(Controller {
                    raw,
                    supervisor: self.clone(),
                    runtime: tokio::runtime::Handle::try_current()
                        .map_err(|_| "Secure session persistence needs an active runtime.")?,
                    id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                    gate: Mutex::new(Gate {
                        generation: 0,
                        device,
                        terminal: false,
                        pending: None,
                        retrying: false,
                    }),
                }),
                generation: 0,
            });
            attach_callbacks(&writer, client)?;
            writer
        };
        settings.persistence = Some(writer);
        Ok(())
    }
}

fn attach_callbacks(writer: &Arc<Persistence>, client: &Client) -> Result<(), String> {
    // Clean connections can release their profile even if an unused SDK clone remains alive.
    // Active auth/connection settings and dirty retry jobs own the actual credential lifetime.
    let load = Arc::downgrade(writer);
    let save = Arc::downgrade(writer);
    client
        .set_session_callbacks(
            Box::new(move |_| {
                load.upgrade()
                    .ok_or_else(|| OdeError::Custom(STALE.into()))
                    .and_then(|writer| writer.reload_tokens())
                    .map_err(|_| INVALID.into())
            }),
            Box::new(move |client| {
                save.upgrade()
                    .ok_or_else(|| OdeError::Custom(STALE.into()))
                    .and_then(|writer| writer.checkpoint(&client))
                    .map_err(|_| SAVE_FAILED.into())
            }),
        )
        .map_err(|_| "Could not register secure session persistence.".to_owned())
}

fn local_session(session: AuthSession) -> Result<Session, OdeError> {
    Ok(match session {
        AuthSession::Matrix(session) => session.into(),
        AuthSession::OAuth(session) => (*session).into(),
        _ => return Err(OdeError::Custom(INVALID.into())),
    })
}

enum Pending {
    Save(Zeroizing<Vec<u8>>),
    Delete,
}

struct Gate {
    generation: u64,
    device: Option<matrix_sdk::ruma::OwnedDeviceId>,
    terminal: bool,
    pending: Option<Pending>,
    retrying: bool,
}

struct Controller {
    raw: ApplicationSettings,
    supervisor: SessionSupervisor,
    runtime: tokio::runtime::Handle,
    id: usize,
    gate: Mutex<Gate>,
}

pub struct Persistence {
    inner: Arc<Controller>,
    generation: u64,
}

impl Persistence {
    /// Retain this credential generation/profile lease while issued worker requests settle.
    /// The application's existing final drain owns the task even after its UI guard is dropped.
    pub(crate) fn supervise(self: &Arc<Self>, future: impl Future<Output = ()> + Send + 'static) {
        let lease = self.clone();
        self.inner.supervisor.spawn_on(&self.inner.runtime, async move {
            let _lease = lease;
            future.await;
        });
    }

    pub fn validate_settings(&self, settings: &ApplicationSettings) -> Result<(), OdeError> {
        let expected = self.inner.raw.secret_context().map_err(OdeError::Custom)?;
        let actual = settings.secret_context().map_err(OdeError::Custom)?;
        if expected != actual ||
            settings.session_json != self.inner.raw.session_json ||
            !Arc::ptr_eq(settings.unlocked_account()?, self.inner.raw.unlocked_account()?)
        {
            return Err(OdeError::Custom(INVALID.into()));
        }
        Ok(())
    }

    fn validate(&self, gate: &Gate) -> Result<(), OdeError> {
        if gate.terminal || gate.generation != self.generation {
            return Err(OdeError::Custom(STALE.into()));
        }
        Ok(())
    }

    /// Read the current SDK session only after taking the write gate. A worker's stale snapshot
    /// must not overwrite a newer synchronous callback's tokens.
    pub fn checkpoint(self: &Arc<Self>, client: &Client) -> Result<(), OdeError> {
        let mut gate = lock(&self.inner.gate);
        self.validate(&gate)?;
        if client.homeserver().as_str().trim_end_matches('/') !=
            self.inner
                .raw
                .secret_context()
                .map_err(OdeError::Custom)?
                .homeserver
                .trim_end_matches('/')
        {
            return Err(OdeError::Custom(INVALID.into()));
        }
        let session = client.session().ok_or_else(|| OdeError::Custom(INVALID.into()))?;
        self.save_locked(&mut gate, local_session(session)?)
    }

    pub fn save(self: &Arc<Self>, session: Session) -> Result<(), OdeError> {
        let mut gate = lock(&self.inner.gate);
        self.validate(&gate)?;
        self.save_locked(&mut gate, session)
    }

    fn save_locked(self: &Arc<Self>, gate: &mut Gate, session: Session) -> Result<(), OdeError> {
        if session.user_id() != self.inner.raw.user_id ||
            gate.device.as_deref().is_some_and(|device| device != session.device_id())
        {
            return Err(OdeError::Custom(INVALID.into()));
        }
        gate.device.get_or_insert_with(|| session.device_id().to_owned());
        let snapshot = serde_json::to_vec(&session)
            .map(Zeroizing::new)
            .map_err(|_| OdeError::Custom(INVALID.into()))?;
        gate.pending = Some(Pending::Save(snapshot));
        self.finish_attempt(gate)
    }

    pub fn revoke(self: &Arc<Self>) -> Result<(), OdeError> {
        let mut gate = lock(&self.inner.gate);
        if gate.generation != self.generation {
            return Err(OdeError::Custom(STALE.into()));
        }
        gate.terminal = true;
        gate.pending = Some(Pending::Delete);
        self.finish_attempt(&mut gate)
    }

    #[cfg(test)]
    pub fn is_dirty(&self) -> bool {
        lock(&self.inner.gate).pending.is_some()
    }

    fn finish_attempt(self: &Arc<Self>, gate: &mut Gate) -> Result<(), OdeError> {
        let result = self.inner.flush(gate);
        if result.is_err() && !gate.retrying {
            gate.retrying = true;
            let controller = self.inner.clone();
            self.inner.supervisor.spawn_on(&self.inner.runtime, async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    let mut gate = lock(&controller.gate);
                    if controller.flush(&mut gate).is_ok() {
                        gate.retrying = false;
                        break;
                    }
                }
            });
        }
        result
    }

    fn reload_tokens(&self) -> Result<SessionTokens, OdeError> {
        let gate = lock(&self.inner.gate);
        self.validate(&gate)?;
        let session: Session = match &gate.pending {
            Some(Pending::Save(bytes)) => {
                serde_json::from_slice(bytes).map_err(|_| OdeError::Custom(INVALID.into()))?
            },
            Some(Pending::Delete) => return Err(OdeError::Custom(STALE.into())),
            None => self.inner.raw.read_session(&self.inner.raw.session_json)?,
        };
        if session.user_id() != self.inner.raw.user_id ||
            gate.device.as_deref().is_some_and(|device| device != session.device_id())
        {
            return Err(OdeError::Custom(INVALID.into()));
        }
        Ok(matrix_sdk::authentication::matrix::MatrixSession::from(session).tokens)
    }
}

impl Controller {
    fn flush(&self, gate: &mut Gate) -> Result<(), OdeError> {
        let result = match &gate.pending {
            Some(Pending::Save(bytes)) => {
                let session: Session =
                    serde_json::from_slice(bytes).map_err(|_| OdeError::Custom(INVALID.into()))?;
                self.raw.write_session(session)
            },
            Some(Pending::Delete) => self.raw.clear_session(),
            None => Ok(()),
        };
        if result.is_ok() {
            gate.pending = None;
            self.supervisor.report(self.id, None);
        } else {
            self.supervisor.report(
                self.id,
                Some(if gate.terminal {
                    DELETE_FAILED
                } else {
                    SAVE_FAILED
                }),
            );
        }
        result
    }
}

#[cfg(test)]
#[path = "session_persistence_tests.rs"]
mod tests;
