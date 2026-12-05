//! Follow the compositor's GPU choice before GPUI creates its wgpu instance.
//!
//! The compositor reports the device it renders with through the Wayland
//! linux-dmabuf feedback protocol. Restricting the Vulkan ICD and EGL vendor to
//! that device keeps the other GPU's compiler and GL/Vulkan drivers unmapped,
//! which matters on hybrid laptops and on aarch64 boards with several DRM
//! devices. No vendor or architecture is assumed: the DRM driver name from
//! sysfs picks the matching ICD.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use std::os::unix::process::CommandExt;

use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};

#[derive(Default)]
struct Probe {
    main_device: Option<u64>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
    fn event(
        _state: &mut Self,
        _registry: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpLinuxDmabufV1, ()> for Probe {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpLinuxDmabufV1,
        _event: <ZwpLinuxDmabufV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for Probe {
    fn event(
        state: &mut Self,
        _proxy: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _data: &(),
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwp_linux_dmabuf_feedback_v1::Event::MainDevice { device } = event
            && let Ok(bytes) = device.as_slice().try_into()
        {
            state.main_device = Some(u64::from_ne_bytes(bytes));
        }
    }
}

fn compositor_device() -> Option<u64> {
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Probe>(&connection).ok()?;
    let qh = queue.handle();
    let dmabuf: ZwpLinuxDmabufV1 = globals.bind(&qh, 4..=4, ()).ok()?;
    let feedback = dmabuf.get_default_feedback(&qh, ());
    let mut probe = Probe::default();
    queue.roundtrip(&mut probe).ok()?;
    feedback.destroy();
    dmabuf.destroy();
    probe.main_device
}

fn dev_parts(dev: u64) -> (u32, u32) {
    let major = ((dev >> 8) & 0xfff) as u32 | (((dev >> 32) & !0xfff) as u32);
    let minor = (dev & 0xff) as u32 | (((dev >> 12) & !0xff) as u32);
    (major, minor)
}

struct Gpu {
    vendor: u32,
    device_id: u32,
    driver: String,
}

fn read_hex(path: &Path) -> Option<u32> {
    let text = fs::read_to_string(path).ok()?;
    let text = text.trim().trim_start_matches("0x");
    u32::from_str_radix(text, 16).ok()
}

fn device_info(dev: u64) -> Option<Gpu> {
    let (major, minor) = dev_parts(dev);
    let base = PathBuf::from(format!("/sys/dev/char/{major}:{minor}/device"));
    let vendor = read_hex(&base.join("vendor"))?;
    let device = read_hex(&base.join("device"))?;
    let driver = fs::read_link(base.join("driver"))
        .ok()?
        .file_name()?
        .to_string_lossy()
        .into_owned();
    Some(Gpu {
        vendor,
        device_id: device,
        driver,
    })
}

fn icd_files() -> Vec<PathBuf> {
    fs::read_dir("/usr/share/vulkan/icd.d").map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                .collect()
        },
    )
}

fn icd_for(device: &Gpu) -> Option<PathBuf> {
    let driver = device.driver.as_str();
    let keys: &[&str] = match driver {
        "i915" | "xe" => &["intel_icd"],
        "amdgpu" | "radeon" => &["radeon_icd", "amd_icd"],
        "nvidia" | "nvidia-drm" => &["nvidia_icd"],
        "panfrost" | "panthor" => &["panvk", "panfrost"],
        "msm" | "kgsl" => &["freedreno", "msm"],
        "v3d" | "vc4" => &["broadcom", "v3d"],
        "etnaviv" => &["etnaviv"],
        "lima" => &["lima"],
        "powervr" => &["powervr"],
        _ => match device.vendor {
            0x8086 => &["intel_icd"],
            0x1002 => &["radeon_icd", "amd_icd"],
            0x10de => &["nvidia_icd"],
            0x13b5 => &["panvk", "panfrost"],
            0x5143 => &["freedreno", "msm"],
            0x14e4 => &["broadcom", "v3d"],
            _ => &[],
        },
    };
    let files = icd_files();
    keys.iter()
        .find_map(|key| {
            files.iter().find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(key))
            })
        })
        .cloned()
}

fn stable_vulkan_driver(device: &Gpu) -> bool {
    matches!(
        device.driver.as_str(),
        "i915" | "xe" | "amdgpu" | "radeon" | "nvidia" | "nvidia-drm"
    )
}

fn egl_vendor(device: &Gpu) -> Option<PathBuf> {
    let dir = Path::new("/usr/share/glvnd/egl_vendor.d");
    let name = if device.driver.starts_with("nvidia") || device.vendor == 0x10de {
        "10_nvidia.json"
    } else {
        "50_mesa.json"
    };
    let path = dir.join(name);
    path.is_file().then_some(path)
}

const EGL_DISABLED: &str = "/nonexistent/zcap-egl-disabled.json";

fn software_icd() -> Option<PathBuf> {
    icd_files().into_iter().find(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("lvp_icd"))
    })
}

/// Every EGL vendor JSON, so a failed hardware GL driver can still reach
/// llvmpipe through Mesa on systems that ship more than one vendor.
fn egl_vendors() -> Option<String> {
    let mut files = fs::read_dir("/usr/share/glvnd/egl_vendor.d")
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect::<Vec<_>>();
    files.sort();
    if files.is_empty() {
        return None;
    }
    Some(
        files
            .iter()
            .map(|path| path.to_string_lossy())
            .collect::<Vec<_>>()
            .join(":"),
    )
}

fn append_icd(current: Option<&str>, icd: &str) -> String {
    match current {
        Some(value) if value.split(':').any(|part| part == icd) => value.to_owned(),
        Some(value) if !value.is_empty() => format!("{value}:{icd}"),
        _ => icd.to_owned(),
    }
}

/// Create a Vulkan instance and a device without a surface. Used by the
/// `--gpu-check` child process, which has the compositor GPU's ICD selected.
#[must_use]
pub fn vulkan_available() -> bool {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions::default(),
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        display: None,
    });
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    })) {
        Ok(adapter) if adapter.get_info().device_type != wgpu::DeviceType::Cpu => adapter,
        _ => return false,
    };
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("zcap-gpu-check"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::downlevel_defaults(),
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
    }))
    .is_ok()
}

/// Check the compositor GPU's Vulkan driver in a child process. The child gets
/// the restricted ICD through its environment, so this process never has to
/// mutate its own environment.
fn probe_vulkan(exe: &Path, icd: &Path, device_id: u32) -> bool {
    let Ok(mut child) = Command::new(exe)
        .arg("--gpu-check")
        .env("VK_ICD_FILENAMES", icd)
        .env("VK_DRIVER_FILES", icd)
        .env("ZED_DEVICE_ID", format!("{device_id:04x}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Re-exec the helper with only the compositor GPU's drivers visible.
pub fn prefer_compositor_gpu(args: &[String]) {
    let helper = args.first().is_some_and(|arg| arg == "zalo2017");
    let overlay = args.iter().any(|arg| arg == "--overlay");
    if (!helper && !overlay) || env::var_os("ZCAP_GPU_PREPARED").is_some() {
        return;
    }
    if env::var("ZCAP_GPU_PREF").is_ok_and(|value| value.eq_ignore_ascii_case("default")) {
        return;
    }
    let Some(dev) = compositor_device() else {
        return;
    };
    let Some(device) = device_info(dev) else {
        return;
    };
    let Some(icd) = icd_for(&device) else {
        return;
    };
    let Ok(exe) = env::current_exe() else {
        return;
    };

    let forced_gl = env::var("ZCAP_GPU_GL").is_ok_and(|value| value == "1");
    // On maintained Vulkan drivers the GL backend is normally disabled to keep
    // Mesa's compiler out of memory. Probe the compositor GPU first: if its
    // Vulkan driver cannot create a device, keep GL and add lavapipe so the
    // renderer can still fall back to software.
    let hardware_vulkan =
        forced_gl || !stable_vulkan_driver(&device) || probe_vulkan(&exe, &icd, device.device_id);
    let icds = if hardware_vulkan {
        icd.clone()
    } else {
        let current = icd.to_string_lossy();
        software_icd().map_or_else(
            || icd.clone(),
            |lvp| PathBuf::from(append_icd(Some(&current), &lvp.to_string_lossy())),
        )
    };

    let mut command = Command::new(exe);
    command.args(env::args_os().skip(1));
    command.env("ZCAP_GPU_PREPARED", "1");
    command.env("ZED_DEVICE_ID", format!("{:04x}", device.device_id));
    command.env("VK_ICD_FILENAMES", &icds);
    command.env("VK_DRIVER_FILES", &icds);
    if env::var_os("MALLOC_TRIM_THRESHOLD_").is_none() {
        // Return freed upload buffers to the kernel promptly.
        command.env("MALLOC_TRIM_THRESHOLD_", "65536");
    }
    if forced_gl || !hardware_vulkan {
        if let Some(egl) = egl_vendors()
            .or_else(|| egl_vendor(&device).map(|path| path.to_string_lossy().into_owned()))
        {
            command.env("__EGL_VENDOR_LIBRARY_FILENAMES", egl);
        }
    } else if stable_vulkan_driver(&device) {
        // The compositor GPU has a working Vulkan driver here, so the GL
        // backend is redundant. An empty vendor list stops EGL from loading
        // Mesa's LLVM compiler; Vulkan still renders the overlay.
        command.env("__EGL_VENDOR_LIBRARY_FILENAMES", EGL_DISABLED);
    } else if let Some(egl) = egl_vendor(&device) {
        command.env("__EGL_VENDOR_LIBRARY_FILENAMES", egl);
    }
    let error = command.exec();
    eprintln!("zcap: compositor GPU re-exec failed: {error}");
}

#[cfg(test)]
mod tests {
    use super::{dev_parts, stable_vulkan_driver};

    #[test]
    fn dev_t_round_trips_render_node() {
        assert_eq!(dev_parts(0xe280), (226, 128));
        assert_eq!(dev_parts(0xca00), (202, 0));
    }

    #[test]
    fn only_maintained_vulkan_drivers_drop_gl() {
        for driver in ["i915", "xe", "amdgpu", "radeon", "nvidia"] {
            assert!(stable_vulkan_driver(&super::Gpu {
                vendor: 0,
                device_id: 0,
                driver: driver.to_owned(),
            }));
        }
        for driver in ["panfrost", "panthor", "msm", "v3d", "etnaviv"] {
            assert!(!stable_vulkan_driver(&super::Gpu {
                vendor: 0,
                device_id: 0,
                driver: driver.to_owned(),
            }));
        }
    }

    #[test]
    fn icd_append_deduplicates() {
        let icd = "/icd/lvp_icd.x86_64.json";
        assert_eq!(super::append_icd(None, icd), icd);
        assert_eq!(super::append_icd(Some(""), icd), icd);
        assert_eq!(
            super::append_icd(Some("/icd/intel_icd.json"), icd),
            "/icd/intel_icd.json:/icd/lvp_icd.x86_64.json"
        );
        assert_eq!(
            super::append_icd(Some("/icd/intel_icd.json:/icd/lvp_icd.x86_64.json"), icd),
            "/icd/intel_icd.json:/icd/lvp_icd.x86_64.json"
        );
    }

    #[test]
    fn gpu_check_uses_the_child_exit_status() {
        let icd = std::path::Path::new("/nonexistent/icd.json");
        assert!(super::probe_vulkan(
            std::path::Path::new("/bin/true"),
            icd,
            0
        ));
        assert!(!super::probe_vulkan(
            std::path::Path::new("/bin/false"),
            icd,
            0
        ));
    }
}
