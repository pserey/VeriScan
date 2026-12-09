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

Download the x86_64 AppImage from the [latest release](https://github.com/pserey/VeriScan/releases/latest) and [install SANE](#set-up-your-scanner). The AppImage uses your system's SANE runtime, scanner backends, and configuration. You don't need Rust to run it.

To verify the download, save the matching `.sha256` file in the same directory as the AppImage. Open a terminal in that directory and run the following command, replacing `0.1.2` with the version you downloaded:

```sh
sha256sum -c VeriScan-0.1.2-x86_64.AppImage.sha256
```

Make the AppImage executable and launch it:

```sh
chmod +x VeriScan-0.1.2-x86_64.AppImage
./VeriScan-0.1.2-x86_64.AppImage
```

If FUSE is unavailable, add `--appimage-extract-and-run` to the launch command.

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

VeriScan uses the [MIT License](LICENSE).
