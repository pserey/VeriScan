# VeriScan

VeriScan is a Linux desktop app for scanning photos, documents, and film with SANE. Preview a scan, set the crop, and capture the image. Keep captures in one session to adjust colour, reorder pages, and export TIFF, PNG, JPEG, or an ordered PDF.

## Install on Arch Linux

Download `veriscan-0.1.0-1-x86_64.pkg.tar.zst` from the release and install it with `pacman`.

```sh
sudo pacman -U ./veriscan-0.1.0-1-x86_64.pkg.tar.zst
```

Open VeriScan from your application launcher. Run `veriscan --simulated` to try its workflow with a virtual scanner.

## Set up your scanner

VeriScan uses the system SANE backend. On Arch, the package installs `sane`. Connect and power on the scanner, then run `scanimage -L` as your normal user to check that SANE can see it. Run `veriscan-probe` to list scanner options.

The HP ScanJet G4050 offers Flatbed with stock Arch SANE 1.4.0-4. G4050 film scanning requires a patched `genesys` backend that exposes Transparency. If you have built that backend against your system SANE version, point `LD_LIBRARY_PATH` at the directory containing `libsane-genesys.so.1` for that launch.

```sh
LD_LIBRARY_PATH=/path/to/patched/lib/sane veriscan
```

Keep the film calibration line clear across the full width, about 26 mm from the carriage's rest position. Keep the edge of any glass and tape out of this area. Preparing the scanner can take more than a minute, and the scanner may finish feeding and park before cancellation completes. Film negatives retain their original polarity.

## Use the keyboard

Tab moves between controls. In the Crop pane, type a size or position into the numeric fields and press Enter. With the preview canvas focused, use the arrow keys to nudge a crop by 0.1 mm, or hold Shift for 1 mm. Use Alt+Left and Alt+Right to select the main crop or a sub-crop. Delete removes the selected sub-crop.

## Build from source

Install Rust 1.95 or later and your distribution's SANE development files. Then run `cargo build --release --locked`.

To build the Arch package from a checkout, install `base-devel` and use the committed revision as the local source archive. Run these commands from the repository root.

```sh
build_dir=$(mktemp -d)
cp packaging/arch/PKGBUILD "$build_dir/"
git archive --format=tar.gz --prefix=veriscan-0.1.0/ \
  -o "$build_dir/veriscan-0.1.0.tar.gz" HEAD
cd "$build_dir"
makepkg -s
```

VeriScan uses the [MIT License](LICENSE).
