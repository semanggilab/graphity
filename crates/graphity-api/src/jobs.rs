//! In-process async job registry for `POST /workspaces/{id}/build` (T3.07).
//!
//! Jobs run the same engine indexing core the CLI uses
//! (`graphity_engine::index::index_repository`) on a background thread and
//! are tracked in memory. The registry is per-process by design: job status
//! is operational state, not part of the durable knowledge graph, so a
//! restart loses only running job handles (documented in the API reference).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use graphity_engine::index::{index_repository, IndexOptions};
use serde_json::json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: String,
    pub source: String,
    pub state: JobState,
    pub started_at_unix: u64,
    pub finished_at_unix: Option<u64>,
    pub error: Option<String>,
}

impl Job {
    pub fn status_json(&self) -> serde_json::Value {
        json!({
            "job_id": self.id,
            "source": self.source,
            "state": match self.state {
                JobState::Running => "running",
                JobState::Succeeded => "succeeded",
                JobState::Failed => "failed",
            },
            "started_at_unix": self.started_at_unix,
            "finished_at_unix": self.finished_at_unix,
            "error": self.error,
        })
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Default)]
pub struct JobRegistry {
    jobs: Mutex<HashMap<String, Job>>,
    idempotency: Mutex<HashMap<String, String>>,
    counter: AtomicU64,
}

impl JobRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn new_job_id(&self) -> String {
        let seq = self.counter.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!("job-{nanos:x}-{seq:04}")
    }

    /// The job currently registered for this idempotency key, if any.
    pub fn job_for_key(&self, key: &str) -> Option<String> {
        self.idempotency.lock().ok()?.get(key).cloned()
    }

    /// Record the idempotency key for a freshly created job.
    pub fn remember_key(&self, key: &str, job_id: &str) {
        if let Ok(mut map) = self.idempotency.lock() {
            map.insert(key.to_string(), job_id.to_string());
        }
    }

    pub fn status(&self, job_id: &str) -> Option<serde_json::Value> {
        self.jobs.lock().ok()?.get(job_id).map(Job::status_json)
    }

    /// Register a job and run `graphity_engine::index::index_repository` on a
    /// background thread. `self` must be the shared `Arc` the server owns:
    /// the thread updates job state through it.
    pub fn spawn_index(
        self: &Arc<Self>,
        source_slug: &str,
        repo_root: PathBuf,
        docs_only: bool,
    ) -> String {
        let job_id = self.new_job_id();
        let job = Job {
            id: job_id.clone(),
            source: source_slug.to_string(),
            state: JobState::Running,
            started_at_unix: now_unix(),
            finished_at_unix: None,
            error: None,
        };
        if let Ok(mut m) = self.jobs.lock() {
            m.insert(job_id.clone(), job);
        }
        let registry = Arc::clone(self);
        let slug = source_slug.to_string();
        let job_id_for_thread = job_id.clone();
        std::thread::spawn(move || {
            let options = if docs_only {
                IndexOptions::docs_only(repo_root)
            } else {
                IndexOptions::all(repo_root)
            };
            let result = index_repository(options);
            if let Ok(mut jobs) = registry.jobs.lock() {
                if let Some(job) = jobs.get_mut(&job_id_for_thread) {
                    match result {
                        Ok(_) => job.state = JobState::Succeeded,
                        Err(e) => {
                            job.state = JobState::Failed;
                            job.error = Some(e.to_string());
                        }
                    }
                    job.finished_at_unix = Some(now_unix());
                }
            }
            let _ = slug;
        });
        job_id.clone()
    }
}
