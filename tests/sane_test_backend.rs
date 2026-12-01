//! Exercises the scanner module through system libsane with only SANE's
//! virtual `test` backend enabled (see sane-test(5)). No scanner needed.
//!
//! SANE can be initialised once per process, so this file holds one test.

use std::fs;
use std::time::{Duration, Instant};

use veriscan::scanner::{
    Area, Event, JobId, JobOutcome, Phase, PreviewDpi, Resolutions, Samples, ScanError, ScanImage,
    Scanner, Settings,
};

const TIMEOUT: Duration = Duration::from_secs(60);

fn isolated_sane_config() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("sane.d");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("dll.conf"), "test\n").unwrap();
    fs::write(dir.join("test.conf"), "number_of_devices 1\n").unwrap();
    // SAFETY: set before any thread that reads the environment starts; this
    // test binary has a single test.
    unsafe { std::env::set_var("SANE_CONFIG_DIR", &dir) };
}

fn wait(scanner: &Scanner, mut matches: impl FnMut(&Event) -> bool) -> Event {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let event = scanner
            .recv_timeout(left)
            .expect("timed out waiting for event");
        if let Event::Error { context, error } = &event {
            eprintln!("worker error: {context}: {error}");
        }
        if matches(&event) {
            return event;
        }
    }
}

fn settings(scanner: &Scanner) -> Settings {
    match wait(scanner, |e| matches!(e, Event::Settings { .. })) {
        Event::Settings { settings, .. } => settings,
        _ => unreachable!(),
    }
}

fn set(
    scanner: &Scanner,
    name: &str,
    value: impl Into<veriscan::scanner::OptionValue>,
) -> Settings {
    scanner.set_option(name, value);
    settings(scanner)
}

/// Returns the job's image (if any), outcome, and the settings reported just
/// before it finished.
fn run_job(
    scanner: &Scanner,
    job: JobId,
) -> (Option<ScanImage>, JobOutcome, Option<Settings>, Vec<Phase>) {
    let (mut image, mut after, mut phases) = (None, None, Vec::new());
    loop {
        match wait(scanner, |_| true) {
            Event::JobImage {
                job: j, image: i, ..
            } if j == job => image = Some(i),
            Event::Settings { settings, .. } => after = Some(settings),
            Event::JobPhase { job: j, phase } if j == job => phases.push(phase),
            Event::JobFinished { job: j, outcome } if j == job => {
                return (image, outcome, after, phases);
            }
            _ => {}
        }
    }
}

#[test]
fn sane_test_backend_end_to_end() {
    isolated_sane_config();
    let mut scanner = Scanner::spawn_sane(None);

    // Discovery.
    scanner.refresh_devices();
    let Event::Devices(Ok(devices)) = wait(&scanner, |e| matches!(e, Event::Devices(_))) else {
        panic!("discovery failed");
    };
    assert!(devices.iter().any(|d| d.name == "test:0"), "{devices:?}");

    scanner.open("test:0");
    let Event::Opened {
        capabilities: caps, ..
    } = wait(&scanner, |e| matches!(e, Event::Opened { .. }))
    else {
        unreachable!()
    };
    assert!(
        caps.sources.iter().any(|s| s == "Flatbed"),
        "{:?}",
        caps.sources
    );
    assert!(caps.depths.contains(&8) && caps.depths.contains(&16));
    assert!(matches!(caps.resolutions, Some(Resolutions::Range { .. })));
    let geometry = caps.geometry.expect("test backend reports mm geometry");

    // Capture settings the preview must leave untouched.
    set(&scanner, "mode", "Color");
    set(&scanner, "depth", 16);
    set(&scanner, "resolution", 300.0);
    let before = set(&scanner, "br-x", 50.0);
    assert_eq!(before.depth, Some(16));
    assert_eq!(before.resolution, Some(300.0));

    // 8-bit Auto preview of the full area, then restoration.
    let job = scanner.preview(PreviewDpi::Auto);
    let (image, outcome, after, phases) = run_job(&scanner, job);
    assert_eq!(outcome, JobOutcome::Completed);
    let image = image.unwrap();
    assert_eq!(image.bits_per_channel(), 8);
    assert_eq!(image.channels, 3);
    assert!(f64::from(image.width) * f64::from(image.height) >= 1_000_000.0);
    assert!(image.dpi < 300.0, "Auto preview dpi {}", image.dpi);
    assert_eq!(image.area.unwrap().width, geometry.full_area().width);
    assert_eq!(after.as_ref(), Some(&before));
    assert_eq!(phases.first(), Some(&Phase::Preparing));
    assert!(phases.contains(&Phase::Scanning));

    // 16-bit capture of a small area; solid white must decode at full scale.
    // (Byte order itself is covered by the decode unit tests.)
    set(&scanner, "test-picture", "Solid white");
    let area = Area {
        x: 10.0,
        y: 10.0,
        width: 10.0,
        height: 20.0,
    };
    let job = scanner.capture(Some(area));
    let (image, outcome, _, _) = run_job(&scanner, job);
    assert_eq!(outcome, JobOutcome::Completed);
    let image = image.unwrap();
    assert_eq!(image.bits_per_channel(), 16);
    assert_eq!(image.dpi, 300.0);
    assert!((116..=120).contains(&image.width), "width {}", image.width);
    assert!(
        (234..=238).contains(&image.height),
        "height {}",
        image.height
    );
    let Samples::Sixteen(samples) = &image.samples else {
        unreachable!()
    };
    assert!(samples.iter().all(|s| *s == u16::MAX));

    // A source change leaves a valid, read-back resolution.
    if let Some(other) = caps.sources.iter().find(|s| *s != "Flatbed") {
        scanner.set_source(other, None);
        let (caps, changed) = match wait(&scanner, |e| matches!(e, Event::Settings { .. })) {
            Event::Settings {
                capabilities,
                settings,
            } => (capabilities, settings),
            _ => unreachable!(),
        };
        assert_eq!(changed.source.as_deref(), Some(other.as_str()));
        assert!(
            caps.resolutions
                .unwrap()
                .supports(changed.resolution.unwrap())
        );
        scanner.set_source("Flatbed", Some(300.0));
        assert_eq!(settings(&scanner).resolution, Some(300.0));
    }

    // An injected read failure still restores the capture settings.
    let before = set(&scanner, "read-return-value", "SANE_STATUS_IO_ERROR");
    let job = scanner.preview(PreviewDpi::Dpi(50.0));
    let (image, outcome, after, _) = run_job(&scanner, job);
    assert!(image.is_none());
    assert!(
        matches!(outcome, JobOutcome::Failed(ScanError::Device(_))),
        "{outcome:?}"
    );
    assert_eq!(after.as_ref(), Some(&before));
    set(&scanner, "read-return-value", "Default");

    // Cancel during slow reads, then recover with another acquisition.
    set(&scanner, "read-limit", true);
    set(&scanner, "read-limit-size", 1024);
    set(&scanner, "read-delay", true);
    set(&scanner, "read-delay-duration", 100_000);
    let job = scanner.capture(None);
    wait(&scanner, |e| {
        matches!(
            e,
            Event::JobPhase {
                phase: Phase::Scanning,
                ..
            }
        )
    });
    let deadline = Instant::now() + TIMEOUT;
    let live = loop {
        if let Some((id, live)) = scanner.take_live_scan() {
            assert_eq!(id, job);
            break live;
        }
        assert!(Instant::now() < deadline, "no live image from SANE");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!((1..live.expected_height).contains(&live.height));
    assert!(live.rgb.iter().all(|&sample| sample == u8::MAX));
    let requested = Instant::now();
    assert!(scanner.cancel(job));
    let (image, outcome, _, _) = run_job(&scanner, job);
    assert_eq!(outcome, JobOutcome::Cancelled);
    assert!(image.is_none());
    assert!(
        requested.elapsed() < Duration::from_secs(2),
        "cancel took {:?}",
        requested.elapsed()
    );

    set(&scanner, "read-delay", false);
    set(&scanner, "read-limit", false);
    let job = scanner.capture(Some(area));
    let (image, outcome, _, _) = run_job(&scanner, job);
    assert_eq!(outcome, JobOutcome::Completed);
    assert!(image.is_some());

    scanner.close();
    wait(&scanner, |e| matches!(e, Event::Closed));
}
