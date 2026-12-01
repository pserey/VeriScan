//! Lists SANE devices and, with `--open NAME`, their typed capabilities and
//! current settings. Never starts a scan.

use std::process::ExitCode;
use std::time::Duration;

use veriscan::scanner::{Capabilities, Event, Resolutions, Scanner, Settings};

const TIMEOUT: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let open = match args.as_slice() {
        [] => None,
        [flag, name] if flag == "--open" => Some(name.clone()),
        _ => {
            eprintln!("usage: veriscan-probe [--open DEVICE]");
            return ExitCode::from(2);
        }
    };
    let scanner = Scanner::spawn_sane(None);
    scanner.refresh_devices();
    if let Some(name) = &open {
        scanner.open(name);
    }
    loop {
        let Some(event) = scanner.recv_timeout(TIMEOUT) else {
            eprintln!("timed out");
            return ExitCode::FAILURE;
        };
        match event {
            Event::Devices(Ok(devices)) => {
                if devices.is_empty() {
                    println!("No scanners found.");
                }
                for device in devices {
                    println!("{}\t{}\t{}", device.name, device.label(), device.kind);
                }
                if open.is_none() {
                    return ExitCode::SUCCESS;
                }
            }
            Event::Opened {
                device,
                capabilities,
                settings,
            } => {
                println!();
                print_capabilities(&device, &capabilities, &settings);
                return ExitCode::SUCCESS;
            }
            Event::Devices(Err(error)) | Event::Error { error, .. } => {
                eprintln!("error: {error}");
                return ExitCode::FAILURE;
            }
            _ => {}
        }
    }
}

fn print_capabilities(device: &str, caps: &Capabilities, settings: &Settings) {
    println!("{device}");
    println!("  sources:     {}", caps.sources.join(", "));
    println!("  modes:       {}", caps.modes.join(", "));
    let resolutions = match &caps.resolutions {
        Some(Resolutions::List(values)) => values
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(", "),
        Some(Resolutions::Range { min, max, step }) => format!("{min}..{max} step {step}"),
        None => "-".into(),
    };
    println!("  resolutions: {resolutions}");
    println!("  depths:      {:?}", caps.depths);
    match caps.geometry {
        Some(g) => println!(
            "  area:        {:.1} x {:.1} mm",
            g.x.max - g.x.min,
            g.y.max - g.y.min
        ),
        None => println!("  area:        -"),
    }
    println!("  preview flag: {}", caps.preview_flag);
    println!("  settings:    {settings:?}");
}
