#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod i18n;
mod icons;
mod playback;
mod state;
mod view;

use iced::window;
use iced::{Font, Size};
use state::App;

#[cfg(target_os = "linux")]
fn select_hybrid_igpu_icd_from(
    drm_root: &std::path::Path,
    icd_dirs: &[&std::path::Path],
) -> Option<std::path::PathBuf> {
    let mut has_nvidia = false;
    let mut nvidia_has_display = false;
    let mut igpu_connected: Option<String> = None;
    let mut igpu_primary: Option<String> = None;

    let entries = std::fs::read_dir(drm_root).ok()?;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(card_name) = file_name.to_str() else {
            continue;
        };
        let Some(suffix) = card_name.strip_prefix("card") else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let card_path = entry.path();
        let vendor = std::fs::read_to_string(card_path.join("device/vendor"))
            .ok()
            .map(|raw| raw.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let class = std::fs::read_to_string(card_path.join("device/class"))
            .ok()
            .map(|raw| raw.trim().to_ascii_lowercase())
            .unwrap_or_default();

        let prefix = format!("{card_name}-");
        let has_connected_display = std::fs::read_dir(&card_path)
            .into_iter()
            .flatten()
            .flatten()
            .any(|child| {
                child
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with(&prefix))
                    && std::fs::read_to_string(child.path().join("status"))
                        .is_ok_and(|raw| raw.trim().eq_ignore_ascii_case("connected"))
            });

        if vendor == "0x10de" {
            has_nvidia = true;
            if has_connected_display {
                nvidia_has_display = true;
            }
        } else if vendor == "0x8086" || vendor == "0x1002" {
            if has_connected_display && igpu_connected.is_none() {
                igpu_connected = Some(vendor);
            } else if class == "0x030000" && igpu_primary.is_none() {
                igpu_primary = Some(vendor);
            }
        }
    }

    if !has_nvidia || nvidia_has_display {
        return None;
    }
    let igpu_vendor = igpu_connected.or(igpu_primary)?;
    let candidates: &[&str] = match igpu_vendor.as_str() {
        "0x8086" => &[
            "intel_icd.x86_64.json",
            "intel_icd.json",
            "intel_hasvk_icd.x86_64.json",
            "intel_hasvk_icd.json",
        ],
        "0x1002" => &["radeon_icd.x86_64.json", "radeon_icd.json"],
        _ => return None,
    };
    for dir in icd_dirs {
        for name in candidates {
            let path = dir.join(name);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn env_is_set(key: &str) -> bool {
    std::env::var_os(key).is_some_and(|value| !value.is_empty())
}

#[cfg(target_os = "linux")]
fn configure_linux_graphics_env() {
    let gpu_overridden = [
        "ICED_BACKEND",
        "WGPU_BACKEND",
        "VK_ICD_FILENAMES",
        "VK_DRIVER_FILES",
        "__NV_PRIME_RENDER_OFFLOAD",
        "DRI_PRIME",
    ]
    .into_iter()
    .any(env_is_set);
    if !gpu_overridden {
        if let Some(icd_path) = select_hybrid_igpu_icd_from(
            std::path::Path::new("/sys/class/drm"),
            &[
                std::path::Path::new("/usr/share/vulkan/icd.d"),
                std::path::Path::new("/etc/vulkan/icd.d"),
            ],
        ) {
            std::env::set_var("VK_DRIVER_FILES", &icd_path);
            std::env::set_var("VK_ICD_FILENAMES", &icd_path);
            std::env::set_var("WGPU_BACKEND", "vulkan");
        }
    }

    if !env_is_set("ICED_PRESENT_MODE") {
        let on_wayland = env_is_set("WAYLAND_DISPLAY")
            || std::env::var("XDG_SESSION_TYPE")
                .is_ok_and(|value| value.eq_ignore_ascii_case("wayland"));
        if on_wayland {
            std::env::set_var("ICED_PRESENT_MODE", "no_vsync");
        }
    }
}

fn main() -> iced::Result {
    if std::env::args_os().len() > 1 {
        std::process::exit(localizer_core::cli::run_env());
    }

    #[cfg(target_os = "linux")]
    configure_linux_graphics_env();

    iced::application(
        |app: &App| format!("Speeto — {}", app.tr("Video Localizer")),
        App::update,
        view::render,
    )
    .theme(|_| view::theme())
    .font(include_bytes!("../../../assets/PlusJakartaSans.ttf").as_slice())
    .default_font(Font::with_name("Plus Jakarta Sans"))
    .window(window::Settings {
        size: Size::new(1440.0, 960.0),
        min_size: Some(Size::new(760.0, 540.0)),
        icon: window::icon::from_file_data(include_bytes!("../../../assets/icon.png"), None).ok(),
        ..window::Settings::default()
    })
    .subscription(App::subscription)
    .run_with(App::boot)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::select_hybrid_igpu_icd_from;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "speeto-gpu-test-{name}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_card(drm: &Path, card: &str, vendor: &str, class: &str, connected: bool) {
        let dir = drm.join(card);
        fs::create_dir_all(dir.join("device")).unwrap();
        fs::write(dir.join("device/vendor"), vendor).unwrap();
        fs::write(dir.join("device/class"), class).unwrap();
        if connected {
            let conn = dir.join(format!("{card}-eDP-1"));
            fs::create_dir_all(&conn).unwrap();
            fs::write(conn.join("status"), "connected\n").unwrap();
        }
    }

    #[test]
    fn selects_intel_icd_on_hybrid_laptop() {
        let tmp = TempDir::new("intel");
        let drm = tmp.path().join("drm");
        let icd = tmp.path().join("icd");
        fs::create_dir_all(&icd).unwrap();
        write_card(&drm, "card1", "0x8086\n", "0x030000\n", true);
        write_card(&drm, "card2", "0x10de\n", "0x030200\n", false);
        let expected = icd.join("intel_icd.json");
        fs::write(&expected, "{}").unwrap();
        assert_eq!(select_hybrid_igpu_icd_from(&drm, &[&icd]), Some(expected));
    }

    #[test]
    fn selects_amd_icd_on_hybrid_laptop() {
        let tmp = TempDir::new("amd");
        let drm = tmp.path().join("drm");
        let icd = tmp.path().join("icd");
        fs::create_dir_all(&icd).unwrap();
        write_card(&drm, "card1", "0x1002\n", "0x030000\n", true);
        write_card(&drm, "card2", "0x10de\n", "0x030200\n", false);
        let expected = icd.join("radeon_icd.json");
        fs::write(&expected, "{}").unwrap();
        assert_eq!(select_hybrid_igpu_icd_from(&drm, &[&icd]), Some(expected));
    }

    #[test]
    fn returns_none_on_nvidia_only_desktop() {
        let tmp = TempDir::new("nvidia-only");
        let drm = tmp.path().join("drm");
        let icd = tmp.path().join("icd");
        fs::create_dir_all(&icd).unwrap();
        write_card(&drm, "card0", "0x10de\n", "0x030000\n", true);
        fs::write(icd.join("intel_icd.json"), "{}").unwrap();
        assert_eq!(select_hybrid_igpu_icd_from(&drm, &[&icd]), None);
    }

    #[test]
    fn returns_none_when_nvidia_drives_a_display() {
        let tmp = TempDir::new("nvidia-display");
        let drm = tmp.path().join("drm");
        let icd = tmp.path().join("icd");
        fs::create_dir_all(&icd).unwrap();
        write_card(&drm, "card1", "0x8086\n", "0x030000\n", true);
        write_card(&drm, "card2", "0x10de\n", "0x030000\n", true);
        fs::write(icd.join("intel_icd.json"), "{}").unwrap();
        assert_eq!(select_hybrid_igpu_icd_from(&drm, &[&icd]), None);
    }
}
