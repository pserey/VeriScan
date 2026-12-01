# VeriScan

VeriScan is a Linux desktop app for scanning photos, documents, and film with SANE. Preview a scan, set the crop, and capture the image. Keep captures in one session to adjust colour, reorder pages, and export TIFF, PNG, JPEG, or an ordered PDF.

The Preview and Captured views show image rows as the scanner sends them. Once the scan finishes, VeriScan displays the completed image and keeps the original resolution and bit depth for export.

## Build from source

Install Rust 1.95 or later, libclang, pkg-config, and your distribution's SANE development files. Build and launch VeriScan from the source directory.

```sh
cargo build --release --locked
./target/release/veriscan
```

Pass `--simulated` to try its workflow with a virtual scanner.

## Set up your scanner

VeriScan uses the system SANE backend. Install `sane` on Arch. Connect and power on the scanner, then run `scanimage -L` as your normal user to check that SANE can see it. Run `./target/release/veriscan-probe` to list scanner options.

The HP ScanJet G4050 offers Flatbed with stock Arch SANE 1.4.0-4. G4050 film scanning requires a patched `genesys` backend that exposes Transparency. The reviewed patch is available in [SANE merge request 1096](https://gitlab.com/sane-project/backends/-/merge_requests/1096) at revision `66cb88bc0484659edc18682874782bd4a9d657e2`.

Follow the [SANE build instructions](https://gitlab.com/pserey/sane-backends/-/blob/66cb88bc0484659edc18682874782bd4a9d657e2/README) for that revision and install under a separate prefix. Point `LD_LIBRARY_PATH` at the directory containing that build's `libsane-genesys.so.1` for the VeriScan launch.

```sh
LD_LIBRARY_PATH=/path/to/patched/lib/sane ./target/release/veriscan
```

Keep the film calibration line clear across the full width, about 26 mm from the carriage's rest position. Keep the edge of any glass and tape out of this area. Preparing the scanner can take more than a minute, and the scanner may finish feeding and park before cancellation completes. Film negatives retain their original polarity.

### Repeat film scans on the G4050

Keep the scanner open in VeriScan between scans. The patched Genesys backend keeps the film lamp on for up to 15 minutes by default and skips warm-up if it has been lit for at least 60 seconds and is still on. Closing the scanner switches the lamp off.

Genesys reuses film calibration at the same resolution and colour mode across different crops. A preview at the capture resolution can also supply that calibration. By default, calibration expires after 60 minutes. The backend saves the cache when the scanner closes and reads it on the first scan after reopening.

## Use the keyboard

Tab moves between controls. In the Crop pane, type a size or position into the numeric fields and press Enter. With the preview canvas focused, use the arrow keys to nudge a crop by 0.1 mm, or hold Shift for 1 mm. Use Alt+Left and Alt+Right to select the main crop or a sub-crop. Delete removes the selected sub-crop.

## Build a local Arch package

Install `base-devel` and check out the Git tag you want to package. Run these commands from the repository root to build from that revision and install the package.

```sh
build_dir=$(mktemp -d)
cp packaging/arch/PKGBUILD "$build_dir/"
git archive --format=tar.gz --prefix=veriscan-0.1.0/ \
  -o "$build_dir/veriscan-0.1.0.tar.gz" HEAD
cd "$build_dir"
makepkg -s
sudo pacman -U ./veriscan-0.1.0-1-x86_64.pkg.tar.zst
```

Open VeriScan from your application launcher.

VeriScan uses the [MIT License](LICENSE).
