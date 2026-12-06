# Native Modules and Engines

This directory consolidates all Linux native implementations replacing proprietary macOS/Windows components of Zalo:

```text
native/
├── builder.js                # Unified CLI builder helper (Rust Cargo/NAPI)
├── addons/                   # N-API cdylib addons loaded dynamically via require()
│   ├── db-cross-v4/          # Backup decryption & E2EE message synchronization (Rust)
│   ├── file-utilities/       # Asynchronous filesystem scanning & pattern matching (Rust)
│   ├── file-utils/           # Filesystem access and file management utilities (Rust)
│   ├── mp4thumb/             # MP4 video thumbnail extractor (Rust)
│   ├── os-sys-info/          # Operating system metadata & PID inspector (Rust)
│   ├── zfile/                # Disk space, mount point & file copying utilities (Rust)
│   ├── zimage/               # Image compression & conversion addon (Rust)
│   ├── zjxl/                 # JPEG XL decoder & encoder (Rust)
│   ├── zlang/                # Language detection engine (Rust)
│   └── zwalker/              # Media directory garbage collector (Rust)
└── engines/                  # Standalone native subsystems
    ├── zcall/                # VoIP calling engine (signaling, ZRTP/SRTP & Rust audio)
    ├── zcap/                 # Screenshot helper (capture, overlay, annotation & clipboard)
    └── zocr/                 # OCR engine host daemon & ONNX runtime integration (Rust)
```

## Building Native Addons and Engines

All native addons in `addons/` and standalone engines in `engines/` can be built using the unified builder:

```bash
# Build any C++ or Rust addon/engine:
node native/builder.js native/addons/<addon-name>
node native/builder.js native/engines/<engine-name>

# Examples:
node native/builder.js native/addons/db-cross-v4
node native/builder.js native/engines/zocr
```

The unified builder automatically detects the toolchain (`binding.gyp` for C++ node-gyp, `Cargo.toml` for Rust) and outputs the compiled `.node` artifact.

## Rust Workspace

All Rust crates across `native/addons/` and `native/engines/` belong to the root Cargo workspace:

```bash
cargo test --workspace --locked
```
