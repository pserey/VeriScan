<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/veriscan-logo-dark.svg">
    <img src="docs/images/veriscan-logo-light.svg" alt="VeriScan" width="360">
  </picture>
</h1>

VeriScan is a free, open-source desktop app for scanning documents, photos, and film.

Preview what's on the scanner, crop the area you want, and scan. Reorder pages and save them as a single PDF, or export images as TIFF, PNG, or JPEG.

Set preview and capture resolutions separately, and adjust colour without changing the original capture. TIFF and PNG can preserve 16 bits per channel when your scanner supports it. For film, mark multiple frames in the preview and capture them in one pass.

![VeriScan's Preview view with two numbered crops on a strip of film negatives](docs/images/film-preview.png)

*Select the film frames you want to keep and capture them in a single scan.*

![VeriScan's Captured view with two film frames in the session and TIFF export set to All items](docs/images/film-session.png)

*Review both frames and export them as separate TIFF files.*

## Run on Linux

When an AppImage is available on the [Releases page](https://github.com/pserey/VeriScan/releases/latest), download the file ending in `x86_64.AppImage`, mark it executable, and run it. It uses your system's SANE runtime, scanner backends, and configuration. Install SANE as described below before scanning. If FUSE is unavailable, pass `--appimage-extract-and-run`.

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

Available scan settings depend on your scanner and its SANE backend. Film scanning requires a transparency source. Negatives are captured as negatives for conversion in a separate editor.

VeriScan uses the [MIT License](LICENSE).
