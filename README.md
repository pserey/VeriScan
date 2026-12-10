<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/veriscan-logo-dark.svg">
    <img src="docs/images/veriscan-logo-light.svg" alt="VeriScan" width="360">
  </picture>
</h1>

VeriScan is a free, open-source desktop app for scanning documents, photos, and film.

Preview what's on the scanner, crop the area you want, and scan. Reorder pages and save them as a single PDF, or export images as TIFF, PNG, or JPEG.

Set preview and capture resolutions separately, and adjust colour without changing the original capture. TIFF and PNG can preserve 16 bits per channel when your scanner supports it. For film, mark multiple frames in the preview and capture them in one pass.

After a scan, rotate (`[` and `]`), flip, or re-crop each item without scanning again. The crop has a rotation handle, so you can straighten a crooked photo or frame. Shift-click or Ctrl-click items in the session to rotate or flip several at once. A frame cut from a film strip can be re-cropped anywhere inside its main crop, and a full-area scan anywhere on the bed.

![VeriScan's Preview view with two numbered crops on a strip of film negatives](docs/images/film-preview.png)

*Select the film frames you want to keep and capture them in a single scan.*

![VeriScan's Captured view with two film frames in the session and TIFF export set to All items](docs/images/film-session.png)

*Review both frames and export them as separate TIFF files.*

## Run on Linux

[Install SANE](#set-up-your-scanner), then run this command to install VeriScan on any x86_64 Linux distribution:

```sh
curl -fsSL https://pserey.dev/veriscan | sh
```

The script downloads the AppImage from the [latest release](https://github.com/pserey/VeriScan/releases/latest), checks its SHA-256 checksum, and installs it to `~/.local/opt/veriscan`. It links the AppImage as `~/.local/bin/veriscan` and adds VeriScan to your app launcher. It needs no root access, and you don't need Rust to run VeriScan. The AppImage uses your system's SANE runtime, scanner backends, and configuration.

Run the same command again to update. To install a specific release, set `VERISCAN_VERSION`, for example `curl -fsSL ... | VERISCAN_VERSION=0.1.3 sh`.

To uninstall VeriScan:

```sh
curl -fsSL https://pserey.dev/veriscan | sh -s -- --uninstall
```

If FUSE is unavailable, launch VeriScan with `veriscan --appimage-extract-and-run`.

## Build from source

VeriScan runs on Linux. Support for macOS and Windows is a future goal.

Install Rust 1.95 or later, libclang, pkg-config, and your distribution's SANE development files. Run these commands from the source directory:

```sh
cargo build --release --locked
./target/release/veriscan
```

To try VeriScan without a scanner, run `./target/release/veriscan --simulated`.

## Set up your scanner

Install your distribution's SANE package and run `scanimage -L` as your normal user to check that it detects your scanner. See the [SANE supported devices list](https://sane-project.gitlab.io/website/sane-mfgs.html) for compatibility.

Available scan settings depend on your scanner and its SANE backend. If the backend can calibrate without scanning, the Input pane shows **Calibrate**, so you can calibrate before a session instead of running a throwaway scan. Film scanning requires a transparency source. Negatives are captured as negatives for conversion in a separate editor.

## Logs

VeriScan writes a log to `~/.local/state/veriscan/logs/veriscan.log` (or `$XDG_STATE_HOME/veriscan/logs/`). It records the app version, your system, the scanner model and SANE backend, the scanner's options, scan settings, and errors. The log stays on your computer: VeriScan sends nothing anywhere. It is rotated at 1 MiB, and at most three files are kept. When you report a bug, attach `veriscan.log`.

Set `VERISCAN_LOG=debug` for more detail, or `VERISCAN_LOG=off` to turn logging off.

VeriScan uses the [MIT License](LICENSE).
