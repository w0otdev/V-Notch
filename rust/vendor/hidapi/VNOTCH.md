# Windows native backend

Vendored from hidapi 2.6.7 (MIT); src/ and LICENSE.txt are unchanged.
Only Cargo.toml and build.rs differ: remove the unconditional cc/pkg-config build dependencies and reject platforms/backends other than Windows native. No C source or toolchain is required.

Upgrade by copying the upstream source and license, then reapplying these build-only changes.
