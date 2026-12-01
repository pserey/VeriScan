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

VeriScan uses your system's SANE installation. Install your distribution's SANE package (`sane` on Arch), then connect and power on your scanner. Run `scanimage -L` as your normal user to check that SANE detects it. See the [SANE supported devices list](https://sane-project.gitlab.io/website/sane-mfgs.html) for compatibility information.

Available sources, resolutions, and colour modes depend on the scanner and its installed backend. Run `./target/release/veriscan-probe` to list the options SANE reports. Film scanning requires a transparency source. VeriScan preserves the original polarity of film negatives.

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
