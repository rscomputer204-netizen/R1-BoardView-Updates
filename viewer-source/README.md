# R1 BoardViewer for Windows

This directory contains the sources for the Windows desktop viewer. To build on 64-bit Windows, install the stable Rust MSVC toolchain and Visual Studio C++ build tools, clone this repository with `git clone --recurse-submodules`, change into `viewer-source`, and run `cargo build --release --locked --bin boardviewer`. Run `cargo test --release --locked --lib --bin boardviewer` for the viewer tests. If you already cloned without dependencies, run `git submodule update --init --recursive` from the repository root first.

PdfCraft is a public, revision-pinned Git submodule. Other dependencies are resolved by Cargo using the included lockfile. Application artwork is included for the viewer build; third-party components retain their respective licenses. The update verification key is public and cannot sign releases.
