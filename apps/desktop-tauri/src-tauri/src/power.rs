//! The machine's power state as the Electron shell reports it to the server on Windows: idle time,
//! a locked workstation, sleep and resume, battery or AC, battery saver, and the CPU speed limit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use tokio::sync::Notify;

/// Electron's `getSystemIdleState` threshold, which the Electron shell uses.
pub const IDLE_THRESHOLD_SECONDS: f64 = 60.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PowerSample {
    pub idle_seconds: Option<f64>,
    pub locked: Option<bool>,
    pub on_battery: Option<bool>,
    pub battery_saver: Option<bool>,
    /// The CPU speed the system allows now, in percent of its maximum.
    pub speed_limit_percent: Option<f64>,
}

/// Sleep and resume, which arrive as system callbacks rather than as samples.
pub struct PowerEvents {
    suspended: AtomicBool,
    changed: Notify,
}

impl PowerEvents {
    pub fn suspended(&self) -> bool {
        self.suspended.load(Ordering::SeqCst)
    }

    pub async fn changed(&self) {
        self.changed.notified().await;
    }

    fn set_suspended(&self, suspended: bool) {
        self.suspended.store(suspended, Ordering::SeqCst);
        self.changed.notify_waiters();
    }
}

static EVENTS: OnceLock<Arc<PowerEvents>> = OnceLock::new();

/// The process-wide sleep and resume notifications, registered on first use.
pub fn events() -> Arc<PowerEvents> {
    EVENTS
        .get_or_init(|| {
            let events = Arc::new(PowerEvents {
                suspended: AtomicBool::new(false),
                changed: Notify::new(),
            });
            platform::watch_suspend();
            events
        })
        .clone()
}

pub fn sample() -> PowerSample {
    platform::sample()
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Power::{
        CallNtPowerInformation, GetSystemPowerStatus, PowerRegisterSuspendResumeNotification,
        ProcessorInformation, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, PROCESSOR_POWER_INFORMATION,
        SYSTEM_POWER_STATUS,
    };
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
    };
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemInfo, GetTickCount64, SYSTEM_INFO,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    };

    use super::PowerSample;

    const GENERIC_READ: u32 = 0x8000_0000;

    unsafe extern "system" fn on_power(
        _context: *const c_void,
        kind: u32,
        _setting: *const c_void,
    ) -> u32 {
        if let Some(events) = super::EVENTS.get() {
            match kind {
                PBT_APMSUSPEND => events.set_suspended(true),
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => events.set_suspended(false),
                _ => {}
            }
        }
        0
    }

    pub fn watch_suspend() {
        // The registration lives as long as the app; Windows reads the parameters on each call.
        let parameters = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(on_power),
            Context: std::ptr::null_mut(),
        }));
        let mut registration: *mut c_void = std::ptr::null_mut();
        // SAFETY: the parameters are leaked, so they outlive the registration; the callback
        // touches only atomics and a Notify.
        let status = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                (parameters as *mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS).cast::<c_void>() as HANDLE,
                &mut registration,
            )
        };
        if status != 0 {
            eprintln!("[desktop] Sleep and resume are not reported to the server ({status}).");
        }
    }

    fn idle_seconds() -> Option<f64> {
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `info` is a correctly sized local.
        if unsafe { GetLastInputInfo(&mut info) } == 0 {
            return None;
        }
        // The input time is a 32-bit tick count, which wraps every 49.7 days.
        let now = unsafe { GetTickCount64() } as u32;
        Some(f64::from(now.wrapping_sub(info.dwTime)) / 1000.0)
    }

    /// Chromium's test: the input desktop is "Default" unless the workstation is locked (or a
    /// secure desktop such as a UAC prompt is up); one it may not open counts as locked.
    fn locked() -> bool {
        // SAFETY: the desktop handle is closed below; the name buffer is local and sized.
        unsafe {
            let desktop = OpenInputDesktop(0, 0, GENERIC_READ);
            if desktop.is_null() {
                return true;
            }
            let mut name = [0u16; 256];
            let mut needed = 0u32;
            let ok = GetUserObjectInformationW(
                desktop as HANDLE,
                UOI_NAME,
                name.as_mut_ptr().cast(),
                std::mem::size_of_val(&name) as u32,
                &mut needed,
            );
            CloseDesktop(desktop);
            if ok == 0 {
                return true;
            }
            let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            !String::from_utf16_lossy(&name[..length]).eq_ignore_ascii_case("default")
        }
    }

    fn speed_limit_percent() -> Option<f64> {
        // SAFETY: GetSystemInfo fills a local struct.
        let processors = unsafe {
            let mut info: SYSTEM_INFO = std::mem::zeroed();
            GetSystemInfo(&mut info);
            info.dwNumberOfProcessors as usize
        };
        if processors == 0 {
            return None;
        }
        let mut info = vec![
            PROCESSOR_POWER_INFORMATION {
                Number: 0,
                MaxMhz: 0,
                CurrentMhz: 0,
                MhzLimit: 0,
                MaxIdleState: 0,
                CurrentIdleState: 0,
            };
            processors
        ];
        let size = std::mem::size_of_val(info.as_slice()) as u32;
        // SAFETY: the buffer holds one entry per logical processor, as the call expects.
        let status = unsafe {
            CallNtPowerInformation(
                ProcessorInformation,
                std::ptr::null(),
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if status != 0 {
            return None;
        }
        let (limit, max) = info.iter().fold((0u64, 0u64), |(limit, max), cpu| {
            (limit + u64::from(cpu.MhzLimit), max + u64::from(cpu.MaxMhz))
        });
        (max > 0).then(|| ((limit as f64 / max as f64) * 100.0).round().min(100.0))
    }

    pub fn sample() -> PowerSample {
        // SAFETY: GetSystemPowerStatus fills a local struct.
        let power = unsafe {
            let mut status: SYSTEM_POWER_STATUS = std::mem::zeroed();
            (GetSystemPowerStatus(&mut status) != 0).then_some(status)
        };
        PowerSample {
            idle_seconds: idle_seconds(),
            locked: Some(locked()),
            on_battery: power.and_then(|status| match status.ACLineStatus {
                0 => Some(true),
                1 => Some(false),
                _ => None,
            }),
            battery_saver: power.map(|status| status.SystemStatusFlag == 1),
            speed_limit_percent: speed_limit_percent(),
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::PowerSample;

    pub fn watch_suspend() {}

    pub fn sample() -> PowerSample {
        PowerSample::default()
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn samples_this_machine() {
        let sample = super::sample();
        assert!(sample.idle_seconds.is_some());
        assert!(sample.locked.is_some());
        if let Some(limit) = sample.speed_limit_percent {
            assert!((0.0..=100.0).contains(&limit));
        }
    }
}
