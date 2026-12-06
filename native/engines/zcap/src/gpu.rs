//! Force the OpenGL backend before GPUI creates its wgpu instance.
//!
//! GPUI asks wgpu for Vulkan and GL, and ranks Vulkan first when both are
//! present. The Vulkan loader is pointed at a missing ICD so no Vulkan adapter
//! exists, and every EGL vendor is enabled: hardware GL is tried first and
//! Mesa's llvmpipe devices stay available as the software fallback when the
//! hardware device cannot create a surface or device.

use std::{env, fs, path::Path, process::Command};

use std::os::unix::process::CommandExt;

/// A path that exists nowhere: the Vulkan loader finds no driver through it.
const VULKAN_DISABLED: &str = "/nonexistent/zcap-vulkan-disabled.json";

/// EGL vendor JSONs with Mesa first so Intel/AMD integrated GPUs are
/// enumerated before a discrete NVIDIA device; Mesa also provides llvmpipe as
/// the software fallback. An existing list is kept, which is how Flatpak
/// exposes the host GL extensions, and only reordered. When neither exists the
/// loader default is left untouched.
fn egl_vendors() -> Option<String> {
    let mut files: Vec<String> = match env::var("__EGL_VENDOR_LIBRARY_FILENAMES") {
        Ok(value) if !value.is_empty() => value
            .split(':')
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => {
            let mut found = fs::read_dir("/usr/share/glvnd/egl_vendor.d")
                .ok()?
                .flatten()
                .map(|entry| entry.path().to_string_lossy().into_owned())
                .filter(|path| Path::new(path).extension().is_some_and(|ext| ext == "json"))
                .collect::<Vec<_>>();
            found.sort();
            found
        }
    };
    files.sort_by_key(|path| {
        let name = path.rsplit('/').next().unwrap_or(path);
        u8::from(!name.contains("mesa"))
    });
    files.dedup();
    if files.is_empty() {
        return None;
    }
    Some(files.join(":"))
}

/// Re-exec the helper with no Vulkan driver and every EGL vendor visible.
pub fn prefer_opengl(args: &[String]) {
    let helper = args.first().is_some_and(|arg| arg == "zalo2017");
    let overlay = args.iter().any(|arg| arg == "--overlay");
    if (!helper && !overlay) || env::var_os("ZCAP_GPU_PREPARED").is_some() {
        return;
    }
    if env::var("ZCAP_GPU_PREF").is_ok_and(|value| value.eq_ignore_ascii_case("default")) {
        return;
    }
    let Ok(exe) = env::current_exe() else {
        return;
    };

    let mut command = Command::new(exe);
    command.args(env::args_os().skip(1));
    command.env("ZCAP_GPU_PREPARED", "1");
    command.env("VK_ICD_FILENAMES", VULKAN_DISABLED);
    command.env("VK_DRIVER_FILES", VULKAN_DISABLED);
    if env::var_os("MALLOC_TRIM_THRESHOLD_").is_none() {
        // Return freed upload buffers to the kernel promptly.
        command.env("MALLOC_TRIM_THRESHOLD_", "65536");
    }
    if let Some(egl) = egl_vendors() {
        command.env("__EGL_VENDOR_LIBRARY_FILENAMES", egl);
    }
    let error = command.exec();
    eprintln!("zcap: OpenGL re-exec failed: {error}");
}
