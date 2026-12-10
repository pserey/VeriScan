//! Scanner discovery, capabilities, and acquisition.
//!
//! A worker thread owns the scanner session. The UI sends requests through
//! [`Scanner`] and polls [`Event`]s; job events carry a [`JobId`] so a stale
//! result never replaces the current state.

mod backend;
mod decode;
mod live;
mod policy;
mod sane;
pub mod sim;
mod types;
mod worker;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub use backend::{AcquireObserver, Backend, FrameFormat, FrameParams, RawFrame, Session};
pub use live::LiveScan;
pub use policy::{AUTO_PREVIEW_PIXELS, auto_preview_dpi, choose_resolution};
pub use sane::{SaneBackend, SaneSession};
pub use types::*;
pub use worker::Event;

use worker::{Command, Shared};

/// Handle to the scanner worker thread.
pub struct Scanner {
    commands: Sender<Command>,
    events: Receiver<Event>,
    shared: Arc<Shared>,
    next_job: u64,
    thread: Option<JoinHandle<()>>,
}

impl Scanner {
    /// Starts a worker that initialises system SANE on its own thread.
    pub fn spawn_sane(waker: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        Self::spawn(
            || {
                let backend = SaneBackend::init()?;
                log::info!("libsane {}", backend.version());
                Ok(backend)
            },
            waker,
        )
    }

    /// Starts a worker for any backend. `create` runs on the worker thread;
    /// if it fails, the error is reported as an [`Event::Error`].
    /// `waker` runs after each event, for example to request a UI repaint.
    pub fn spawn<B, F>(create: F, waker: Option<Arc<dyn Fn() + Send + Sync>>) -> Self
    where
        B: Backend + 'static,
        F: FnOnce() -> Result<B, ScanError> + Send + 'static,
    {
        let (commands, command_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let shared = Arc::new(Shared::new(event_tx, waker));
        let worker_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("veriscan-scanner".into())
            .spawn(move || match create() {
                Ok(backend) => worker::run(backend, command_rx, worker_shared),
                Err(error) => {
                    log::error!("could not start the scanner service: {error}");
                    worker_shared.emit(Event::Error {
                        context: "Could not start the scanner service".into(),
                        error,
                    })
                }
            })
            .expect("spawn scanner worker thread");
        Self {
            commands,
            events,
            shared,
            next_job: 0,
            thread: Some(thread),
        }
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            self.shared.emit(Event::Error {
                context: "Scanner request".into(),
                error: ScanError::WorkerGone,
            });
        }
    }

    /// Discovers devices. Never starts a scan.
    pub fn refresh_devices(&self) {
        self.send(Command::RefreshDevices);
    }

    pub fn open(&self, device: &str) {
        self.send(Command::Open(device.to_owned()));
    }

    pub fn close(&self) {
        self.send(Command::Close);
    }

    /// Changes the source, then picks a valid resolution: `preferred_dpi` if
    /// supported, else the accepted current dpi, else the nearest supported.
    pub fn set_source(&self, source: &str, preferred_dpi: Option<f64>) {
        self.send(Command::SetSource {
            source: source.to_owned(),
            preferred_dpi,
        });
    }

    /// Sets any backend option; an [`Event::Settings`] follows.
    pub fn set_option(&self, name: &str, value: impl Into<OptionValue>) {
        self.send(Command::SetOption {
            name: name.to_owned(),
            value: value.into(),
        });
    }

    fn job(&mut self) -> JobId {
        self.next_job += 1;
        JobId(self.next_job)
    }

    /// Previews the full source area at 8 bits per channel, then restores the
    /// capture settings.
    pub fn preview(&mut self, dpi: PreviewDpi) -> JobId {
        let job = self.job();
        self.send(Command::Preview { job, dpi });
        job
    }

    /// Captures `area` (or the current area) with the current settings.
    pub fn capture(&mut self, area: Option<Area>) -> JobId {
        let job = self.job();
        self.send(Command::Capture { job, area });
        job
    }

    /// Calibrates with the current settings, when the backend offers it
    /// ([`Capabilities::calibrate`]). The job cannot be cancelled.
    pub fn calibrate(&mut self) -> JobId {
        let job = self.job();
        self.send(Command::Calibrate { job });
        job
    }

    /// Requests cancellation. **Cancelling** is reported at once; the job
    /// finishes as cancelled when the backend returns control.
    pub fn cancel(&self, job: JobId) -> bool {
        self.shared.cancel(job)
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// Returns the latest display image, if one arrived since the last poll.
    pub fn take_live_scan(&self) -> Option<(JobId, LiveScan)> {
        self.shared.take_live_scan()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<Event> {
        self.events.recv_timeout(timeout).ok()
    }
}

impl Drop for Scanner {
    fn drop(&mut self) {
        self.shared.cancel_active();
        let _ = self.commands.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
