//! Worker tests against the simulated scanner.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::sim::{SimBackend, SimControl, SimDevice, pattern};
use super::*;

const TIMEOUT: Duration = Duration::from_secs(10);

struct Harness {
    scanner: Scanner,
    control: Arc<SimControl>,
}

impl Harness {
    fn open() -> (Self, Capabilities, Settings) {
        let (backend, control) = SimBackend::new(vec![SimDevice::flatbed_with_transparency("sim")]);
        let scanner = Scanner::spawn(move || Ok(backend), None);
        let harness = Self { scanner, control };
        harness.scanner.refresh_devices();
        let devices = harness.wait(|e| matches!(e, Event::Devices(_)));
        let Event::Devices(Ok(devices)) = devices else {
            panic!("discovery failed: {devices:?}");
        };
        assert_eq!(devices[0].name, "sim");
        harness.scanner.open("sim");
        let Event::Opened {
            capabilities,
            settings,
            ..
        } = harness.wait(|e| matches!(e, Event::Opened { .. }))
        else {
            unreachable!()
        };
        (harness, capabilities, settings)
    }

    fn wait(&self, mut matches: impl FnMut(&Event) -> bool) -> Event {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = self
                .scanner
                .recv_timeout(left)
                .expect("timed out waiting for event");
            if matches(&event) {
                return event;
            }
        }
    }

    fn settings(&self) -> Settings {
        let Event::Settings { settings, .. } = self.wait(|e| matches!(e, Event::Settings { .. }))
        else {
            unreachable!()
        };
        settings
    }

    /// Collects every event of `job` up to and including its Finished event.
    fn job_events(&self, job: JobId) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            let event = self.wait(|_| true);
            let done = matches!(&event, Event::JobFinished { job: j, .. } if *j == job);
            events.push(event);
            if done {
                return events;
            }
        }
    }
}

fn outcome(events: &[Event]) -> &JobOutcome {
    events
        .iter()
        .find_map(|e| match e {
            Event::JobFinished { outcome, .. } => Some(outcome),
            _ => None,
        })
        .expect("finished")
}

fn image(events: &[Event]) -> Option<&ScanImage> {
    events.iter().find_map(|e| match e {
        Event::JobImage { image, .. } => Some(image),
        _ => None,
    })
}

fn phases(events: &[Event]) -> Vec<Phase> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::JobPhase { phase, .. } => Some(*phase),
            _ => None,
        })
        .collect()
}

fn progress(events: &[Event]) -> Vec<Progress> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::JobProgress { progress, .. } => Some(*progress),
            _ => None,
        })
        .collect()
}

/// Puts the device in a 16-bit, 300 dpi, partial-area capture state.
fn capture_state(h: &Harness) -> Settings {
    h.scanner.set_option("depth", 16);
    h.settings();
    h.scanner.set_option("resolution", 300);
    h.settings();
    h.scanner.set_option("br-x", 100.0);
    h.settings()
}

#[test]
fn scanner_discovers_and_reports_typed_capabilities() {
    let (_h, caps, settings) = Harness::open();
    assert_eq!(caps.sources, ["Flatbed", "Transparency Adapter"]);
    assert_eq!(caps.depths, [8, 16]);
    assert!(caps.preview_flag);
    assert_eq!(caps.geometry.unwrap().full_area().width, 216.0);
    assert_eq!(settings.source.as_deref(), Some("Flatbed"));
    assert_eq!(settings.resolution, Some(75.0));
}

#[test]
fn scanner_preview_is_8_bit_full_area_auto_dpi_and_restores_settings() {
    let (mut h, _, _) = Harness::open();
    let before = capture_state(&h);
    let job = h.scanner.preview(PreviewDpi::Auto);
    let events = h.job_events(job);
    assert_eq!(outcome(&events), &JobOutcome::Completed);

    let acquisition = &h.control.acquisitions()[0];
    assert_eq!(acquisition.depth, 8);
    assert!(acquisition.preview);
    assert_eq!(acquisition.area.width, 216.0);
    // 216 × 297 mm: 100 dpi is just under 1 MP, so Auto picks 150.
    assert_eq!(acquisition.dpi, 150.0);

    let image = image(&events).unwrap();
    assert_eq!(image.bits_per_channel(), 8);
    assert_eq!((image.width, image.height, image.channels), (1276, 1754, 3));
    assert_eq!(image.dpi, 150.0);
    let Samples::Eight(samples) = &image.samples else {
        unreachable!()
    };
    assert_eq!(samples[3 * 5 + 1], (pattern(5, 0, 1) >> 8) as u8);

    // Restored after completion; the Settings event precedes Finished.
    let restored = events.iter().rev().find_map(|e| match e {
        Event::Settings { settings, .. } => Some(settings.clone()),
        _ => None,
    });
    assert_eq!(restored.as_ref(), Some(&before));
}

#[test]
fn scanner_preview_restores_settings_after_injected_failures() {
    let (mut h, _, _) = Harness::open();
    let before = capture_state(&h);

    h.control.behaviour().fail_read_after = Some(10_000);
    let job = h.scanner.preview(PreviewDpi::Dpi(100.0));
    let events = h.job_events(job);
    assert!(matches!(
        outcome(&events),
        JobOutcome::Failed(ScanError::Device(_))
    ));
    assert!(image(&events).is_none());
    h.scanner.set_option("mode", "Color");
    assert_eq!(h.settings(), before);

    // A preview whose setup fails also restores what it changed.
    h.control.behaviour().fail_read_after = None;
    h.control.behaviour().reject_option = Some("preview".into());
    let job = h.scanner.preview(PreviewDpi::Auto);
    let events = h.job_events(job);
    assert!(matches!(
        outcome(&events),
        JobOutcome::Failed(ScanError::Invalid(_))
    ));
    h.control.behaviour().reject_option = None;
    h.scanner.set_option("mode", "Color");
    assert_eq!(h.settings(), before);
}

#[test]
fn scanner_capture_is_16_bit_with_metadata() {
    let (mut h, _, _) = Harness::open();
    capture_state(&h);
    let area = Area {
        x: 10.0,
        y: 20.0,
        width: 25.4,
        height: 50.8,
    };
    let job = h.scanner.capture(Some(area));
    let events = h.job_events(job);
    assert_eq!(outcome(&events), &JobOutcome::Completed);
    let image = image(&events).unwrap();
    assert_eq!(image.bits_per_channel(), 16);
    assert_eq!((image.width, image.height), (300, 600));
    assert_eq!(image.dpi, 300.0);
    let got = image.area.unwrap();
    assert!((got.x - 10.0).abs() < 1e-9 && (got.width - 25.4).abs() < 1e-9);
    let Samples::Sixteen(samples) = &image.samples else {
        unreachable!()
    };
    assert_eq!(samples[(300 * 2 + 4) * 3 + 2], pattern(4, 2, 2));
    assert_eq!(
        phases(&events),
        [Phase::Preparing, Phase::Scanning],
        "no warm-up or calibration without a backend signal"
    );
}

#[test]
fn scanner_source_change_keeps_a_valid_resolution() {
    let (h, _, _) = Harness::open();
    h.scanner.set_option("resolution", 1200);
    assert_eq!(h.settings().resolution, Some(1200.0));

    // Accepted current dpi is kept when the new source supports it.
    h.scanner.set_source("Transparency Adapter", None);
    let settings = h.settings();
    assert_eq!(settings.source.as_deref(), Some("Transparency Adapter"));
    assert_eq!(settings.resolution, Some(1200.0));

    // A supported saved preference wins.
    h.scanner.set_source("Flatbed", Some(300.0));
    assert_eq!(h.settings().resolution, Some(300.0));

    // 300 is unsupported on film and the preference is unsupported too:
    // nearest to the 2000 preference is 2400 (1200 is further away).
    h.scanner.set_source("Transparency Adapter", Some(2000.0));
    assert_eq!(h.settings().resolution, Some(2400.0));

    // Unsupported current and no preference: nearest to the previous dpi,
    // with ties going lower.
    h.scanner.set_option("resolution", 4800);
    h.settings();
    h.scanner.set_source("Flatbed", None);
    let settings = h.settings();
    assert_eq!(settings.resolution, Some(1200.0));
    assert_eq!(settings.area.unwrap().width, 216.0);
}

#[test]
fn scanner_cancel_during_blocking_start() {
    let (mut h, _, _) = Harness::open();
    h.control.behaviour().start_delay = Duration::from_millis(400);
    let job = h.scanner.capture(None);
    let deadline = Instant::now() + TIMEOUT;
    while h.control.starts() == 0 {
        assert!(Instant::now() < deadline, "start never entered");
        std::thread::sleep(Duration::from_millis(1));
    }
    let requested = Instant::now();
    assert!(h.scanner.cancel(job));
    let cancelling = h.wait(|e| {
        matches!(
            e,
            Event::JobPhase {
                phase: Phase::Cancelling,
                ..
            }
        )
    });
    assert!(matches!(cancelling, Event::JobPhase { job: j, .. } if j == job));
    assert!(
        requested.elapsed() < Duration::from_millis(200),
        "Cancelling is immediate"
    );

    let events = h.job_events(job);
    assert_eq!(outcome(&events), &JobOutcome::Cancelled);
    assert!(image(&events).is_none());
    assert!(!phases(&events).contains(&Phase::Scanning));

    // The scanner recovers for the next job.
    h.control.behaviour().start_delay = Duration::ZERO;
    let next = h.scanner.capture(None);
    assert_eq!(outcome(&h.job_events(next)), &JobOutcome::Completed);
    assert!(!h.scanner.cancel(next), "a finished job is not cancellable");
}

#[test]
fn scanner_cancel_between_reads() {
    let (mut h, _, _) = Harness::open();
    h.control.behaviour().read_delay = Duration::from_millis(5);
    let job = h.scanner.capture(None);
    h.wait(|e| {
        matches!(
            e,
            Event::JobPhase {
                phase: Phase::Scanning,
                ..
            }
        )
    });
    h.scanner.cancel(job);
    let events = h.job_events(job);
    assert_eq!(outcome(&events), &JobOutcome::Cancelled);
    assert!(image(&events).is_none());
}

#[test]
fn scanner_progress_is_determinate_for_known_totals() {
    let (mut h, _, _) = Harness::open();
    let job = h.scanner.capture(None);
    let values: Vec<f32> = progress(&h.job_events(job))
        .into_iter()
        .map(|p| match p {
            Progress::Fraction(f) => f,
            Progress::Indeterminate => panic!("total is known"),
        })
        .collect();
    assert!(
        values.windows(2).all(|w| w[0] < w[1]),
        "monotonic: {values:?}"
    );
    assert_eq!(values.last(), Some(&1.0));
    assert!(values.len() <= 101, "bounded");
}

#[test]
fn scanner_progress_is_indeterminate_for_unknown_totals() {
    let (mut h, _, _) = Harness::open();
    h.control.behaviour().unknown_lines = true;
    let job = h.scanner.capture(None);
    let events = h.job_events(job);
    assert_eq!(progress(&events), [Progress::Indeterminate]);
    assert_eq!(image(&events).unwrap().height, 877);
}

#[test]
fn scanner_three_pass_progress_and_merge() {
    let (mut h, _, _) = Harness::open();
    h.control.behaviour().three_pass = true;
    let job = h.scanner.capture(None);
    let events = h.job_events(job);
    let image = image(&events).unwrap();
    assert_eq!(image.channels, 3);
    let Samples::Eight(samples) = &image.samples else {
        unreachable!()
    };
    assert_eq!(samples[3 * 7 + 2], (pattern(7, 0, 2) >> 8) as u8);
    let last = progress(&events).last().copied();
    assert_eq!(last, Some(Progress::Fraction(1.0)));
}

#[test]
fn scanner_reports_warming_up_from_the_backend() {
    let (mut h, _, _) = Harness::open();
    h.control.behaviour().warm_up_starts = 2;
    let job = h.scanner.capture(None);
    let events = h.job_events(job);
    assert_eq!(outcome(&events), &JobOutcome::Completed);
    assert_eq!(
        phases(&events),
        [Phase::Preparing, Phase::WarmingUp, Phase::Scanning]
    );
    assert_eq!(h.control.starts(), 3);
}

#[test]
fn scanner_jobs_without_a_device_fail_cleanly() {
    let (backend, _) = SimBackend::new(Vec::new());
    let mut scanner = Scanner::spawn(move || Ok(backend), None);
    let job = scanner.capture(None);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let event = scanner
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("event");
        if let Event::JobFinished { job: j, outcome } = event {
            assert_eq!(j, job);
            assert_eq!(outcome, JobOutcome::Failed(ScanError::NotOpen));
            break;
        }
    }
}
