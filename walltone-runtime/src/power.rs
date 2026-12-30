//! Whether the machine is running on battery.

#[cfg(target_os = "linux")]
pub fn on_battery() -> bool {
    let read = |path: std::path::PathBuf| {
        std::fs::read_to_string(path).map(|text| text.trim().to_string()).unwrap_or_default()
    };
    let Ok(supplies) = std::fs::read_dir("/sys/class/power_supply") else { return false };
    let mut discharging = false;
    for supply in supplies.flatten().map(|entry| entry.path()) {
        // Wireless mice and the like report their batteries here too.
        if read(supply.join("scope")) == "Device" {
            continue;
        }
        match read(supply.join("type")).as_str() {
            "Mains" | "USB" if read(supply.join("online")) == "1" => return false,
            "Battery" => discharging |= read(supply.join("status")) == "Discharging",
            _ => {}
        }
    }
    discharging
}

#[cfg(target_os = "windows")]
pub fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    // SAFETY: plain data, filled in by the call.
    unsafe {
        let mut status: SYSTEM_POWER_STATUS = std::mem::zeroed();
        GetSystemPowerStatus(&mut status) != 0 && status.ACLineStatus == 0
    }
}

#[cfg(target_os = "macos")]
pub fn on_battery() -> bool {
    std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "ps"])
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("'Battery Power'"))
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub fn on_battery() -> bool {
    false
}
