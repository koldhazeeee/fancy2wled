//! Updating from the project's releases on the internet. A request only asks for work; the platform's background loop
//! does it with [`Online::work`], so neither the web server nor the relay waits for the internet, and the settings are
//! not held meanwhile. Nothing is looked for unless someone presses the button or switches the regular check on.

use std::io::Read;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};

use crate::relay::Relay;
use crate::release::{self, Key, MAX_DESCRIPTION, Release};
use crate::update::{Arriving, Firmware, Image};

/// The regular check.
const CHECK_EVERY_MS: u64 = 12 * 60 * 60 * 1000;
/// After one that failed.
const TRY_AGAIN_MS: u64 = 60 * 60 * 1000;
/// Not in the first minute: the network and a new image are still settling.
const SETTLE_MS: u64 = 60_000;

/// The internet, as far as updates need it.
pub trait Internet: Send + Sync {
    /// The body behind an `https` address, redirects followed.
    ///
    /// # Errors
    ///
    /// Says why it could not be fetched.
    fn open(&self, url: &str) -> Result<Box<dyn Read + '_>, String>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Task {
    #[default]
    Idle,
    Check,
    Install,
}

#[derive(Debug, Default)]
struct State {
    task: Task,
    /// A release newer than what is running.
    found: Option<Release>,
    checked_ms: Option<u64>,
    failed: bool,
    error: String,
    /// Bytes of the image that have arrived.
    done: usize,
    /// A new image is in place.
    installed: bool,
}

/// What a round of work needs from around it.
pub struct Around<'a> {
    /// The internet.
    pub internet: &'a dyn Internet,
    /// The firmware slots.
    pub firmware: &'a dyn Firmware,
    /// The running relay.
    pub relay: &'a Mutex<Relay>,
    /// The version running.
    pub version: &'a str,
    /// The regular check is switched on.
    pub auto: bool,
    /// Milliseconds since start.
    pub now_ms: u64,
}

/// The state of updating from the internet.
#[derive(Debug)]
pub struct Online {
    key: Option<Key>,
    base: String,
    state: Mutex<State>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Counts what arrives, for the page's progress.
struct Counting<'a> {
    body: Box<dyn Read + 'a>,
    state: &'a Mutex<State>,
}

impl Read for Counting<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let length = self.body.read(buffer)?;
        lock(self.state).done += length;
        Ok(length)
    }
}

impl Online {
    /// Updates signed with `key` from the releases at `base`; without a key there are none.
    #[must_use]
    pub fn new(key: Option<Key>, base: impl Into<String>) -> Self {
        Self {
            key,
            base: base.into(),
            state: Mutex::default(),
        }
    }

    /// Updates from the project's releases, with the key this firmware was built with.
    #[must_use]
    pub fn built_in() -> Self {
        Self::new(release::built_in_key(), release::RELEASES)
    }

    /// Forgets what was found and done, as a restart of the board does.
    pub fn restarted(&self) {
        *lock(&self.state) = State::default();
    }

    pub(crate) const fn supported(&self) -> bool {
        self.key.is_some()
    }

    pub(crate) fn found(&self) -> Option<Release> {
        lock(&self.state).found.clone()
    }

    /// An install has been asked for, is running, or has put its image in place.
    pub(crate) fn installing(&self) -> bool {
        let state = lock(&self.state);
        state.task == Task::Install || state.installed
    }

    pub(crate) fn busy(&self) -> bool {
        lock(&self.state).task != Task::Idle
    }

    pub(crate) fn ask_check(&self) {
        let mut state = lock(&self.state);
        if state.task == Task::Idle {
            state.task = Task::Check;
            state.error.clear();
        }
    }

    pub(crate) fn ask_install(&self) {
        let mut state = lock(&self.state);
        if state.task == Task::Idle {
            state.task = Task::Install;
            state.error.clear();
            state.done = 0;
        }
    }

    pub(crate) fn report(&self, current: &str, auto: bool, now_ms: u64) -> Value {
        let state = lock(&self.state);
        json!({
            "supported": self.supported(),
            "auto": auto,
            "current": current,
            "available": state.found.as_ref().map(|r| r.version.clone()),
            "state": match state.task {
                Task::Idle if state.installed => "restarting",
                Task::Idle => "idle",
                Task::Check => "checking",
                Task::Install => "installing",
            },
            "done": state.done,
            "size": state.found.as_ref().map_or(0, |r| r.size),
            "checkedAgoS": state.checked_ms.map(|at| now_ms.saturating_sub(at) / 1000),
            "error": state.error,
        })
    }

    /// Does what was asked for, or the regular check when it is due. Takes as long as the internet does. True when a
    /// new image is in place and the board has to restart.
    pub fn work(&self, around: &Around<'_>) -> bool {
        if !self.supported() {
            return false;
        }
        let task = self.next(around);
        let outcome = match task {
            Task::Idle => return false,
            Task::Check => self.check(around),
            Task::Install => self.install(around),
        };
        let mut state = lock(&self.state);
        state.task = Task::Idle;
        match outcome {
            Ok(restart) => {
                state.installed = restart;
                restart
            }
            Err(message) => {
                state.error = message;
                state.failed = true;
                false
            }
        }
    }

    fn next(&self, around: &Around<'_>) -> Task {
        let mut state = lock(&self.state);
        if state.task != Task::Idle || !around.auto || around.now_ms < SETTLE_MS {
            return state.task;
        }
        let wait = if state.failed { TRY_AGAIN_MS } else { CHECK_EVERY_MS };
        let due = state
            .checked_ms
            .is_none_or(|at| around.now_ms.saturating_sub(at) >= wait);
        // the secure connection takes a moment of the processor: not while the lights are following the picture
        let now = crate::num::wrapping_ms(around.now_ms);
        if due && lock(around.relay).state(now) != "relaying" {
            state.task = Task::Check;
            state.error.clear();
        }
        state.task
    }

    fn fetch(around: &Around<'_>, url: &str) -> Result<Vec<u8>, String> {
        let mut body = Vec::new();
        let limit = u64::try_from(MAX_DESCRIPTION).unwrap_or(u64::MAX);
        around
            .internet
            .open(url)?
            .take(limit + 1)
            .read_to_end(&mut body)
            .map_err(|e| format!("The download was interrupted: {e}"))?;
        if body.len() > MAX_DESCRIPTION {
            return Err("The release's description is too long.".to_owned());
        }
        Ok(body)
    }

    fn check(&self, around: &Around<'_>) -> Result<bool, String> {
        {
            // counted from the start, so a check that fails is not tried again at once
            let mut state = lock(&self.state);
            state.checked_ms = Some(around.now_ms);
            state.failed = false;
        }
        let Some(key) = self.key else {
            return Ok(false);
        };
        let description = Self::fetch(around, &release::description_url(&self.base))?;
        let signature = Self::fetch(around, &release::signature_url(&self.base))?;
        let release = release::verify(key, &description, &signature)?;
        let newer = release::version(&release.version) > release::version(around.version);
        lock(&self.state).found = newer.then_some(release);
        Ok(false)
    }

    fn install(&self, around: &Around<'_>) -> Result<bool, String> {
        let release = self.found().ok_or("Check for updates first.")?;
        if lock(around.relay).updating() {
            return Err("An update is already running.".to_owned());
        }
        let body = around
            .internet
            .open(&release::image_url(&self.base, &release.version))?;
        let mut body = Counting {
            body,
            state: &self.state,
        };
        let image = Image {
            firmware: around.firmware,
            total: release.size,
            sha256: Some(release.sha256),
            how: Arriving::Download,
        };
        let written = image.write(around.now_ms / 1000, &mut body, || {
            lock(around.relay).set_updating(true);
        });
        written.map_err(|(_, message)| {
            lock(around.relay).set_updating(false);
            message
        })?;
        Ok(true)
    }
}
