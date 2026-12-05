---
name: rust-release-build
description: "Build optimized Rust release binaries, cross-compile for other targets (Windows, ARM, musl), reduce binary size, and package artifacts."
metadata:
  tags: rust, cargo, build, cross-compile, release
---

# Rust release build

## Release
`cargo build --release`; set `lto = "thin"`, `strip = true` in the profile.
## Cross targets
`rustup target add x86_64-pc-windows-gnu aarch64-unknown-linux-musl`; use `cross build --target ...` when a C toolchain is needed.
## Static Linux binary
Target `x86_64-unknown-linux-musl`.
