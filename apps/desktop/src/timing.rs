//! Measurements for the plan's targets, switched on with `DEVBENCH_TIMING=1`: how long the app
//! takes from its process start to the first frame, and, every second while the terminal draws,
//! how many frames it drew and how long the slowest and the average one took to lay out and
//! paint. The numbers go to the log (stderr).

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

static ENABLED: OnceLock<bool> = OnceLock::new();
static MAIN_STARTED: OnceLock<Instant> = OnceLock::new();

pub fn enabled() -> bool {
    *ENABLED.get_or_init(|| std::env::var("DEVBENCH_TIMING").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// Call first thing in `main`.
pub fn start() {
    MAIN_STARTED.get_or_init(Instant::now);
}

/// Time since the process was created; on systems where that is not at hand, since `start`.
pub fn since_launch() -> Duration {
    #[cfg(windows)]
    if let Some(d) = windows_process_age() {
        return d;
    }
    MAIN_STARTED.get().map_or(Duration::ZERO, Instant::elapsed)
}

#[cfg(windows)]
fn windows_process_age() -> Option<Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user, mut now) = (zero, zero, zero, zero, zero);
    // SAFETY: the pseudo handle of the current process needs no closing; the out pointers are
    // to locals.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) != 0 };
    if !ok {
        return None;
    }
    // SAFETY: writes one FILETIME to a local.
    unsafe { GetSystemTimeAsFileTime(&mut now) };
    // FILETIME counts 100 ns steps.
    Some(Duration::from_nanos(ticks(now).saturating_sub(ticks(created)) * 100))
}

/// Frames drawn within one second.
#[derive(Debug, Default, PartialEq)]
pub struct Window {
    pub frames: u32,
    pub total: Duration,
    pub slowest: Duration,
}

impl Window {
    pub fn add(&mut self, took: Duration) {
        self.frames += 1;
        self.total += took;
        self.slowest = self.slowest.max(took);
    }

    pub fn line(&self) -> String {
        let avg = if self.frames == 0 { Duration::ZERO } else { self.total / self.frames };
        format!(
            "terminal: {} frames/s, slowest {:.1} ms, average {:.1} ms",
            self.frames,
            self.slowest.as_secs_f64() * 1000.,
            avg.as_secs_f64() * 1000.
        )
    }
}

thread_local! {
    static FRAMES: RefCell<(Option<Instant>, Window)> = RefCell::default();
}

/// One terminal frame took `took` to lay out and paint.
pub fn frame(took: Duration) {
    if !enabled() {
        return;
    }
    FRAMES.with_borrow_mut(|(since, window)| {
        let now = Instant::now();
        let began = *since.get_or_insert(now);
        window.add(took);
        if now.duration_since(began) >= Duration::from_secs(1) {
            log::info!("{}", window.line());
            *since = Some(now);
            *window = Window::default();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::Window;
    use std::time::Duration;

    #[test]
    fn a_second_of_frames_reads_as_one_line() {
        let mut w = Window::default();
        w.add(Duration::from_millis(2));
        w.add(Duration::from_millis(6));
        assert_eq!(w.frames, 2);
        assert_eq!(w.slowest, Duration::from_millis(6));
        assert_eq!(w.line(), "terminal: 2 frames/s, slowest 6.0 ms, average 4.0 ms");
    }

    #[test]
    fn the_process_age_is_plausible() {
        super::start();
        let age = super::since_launch();
        assert!(age < Duration::from_secs(3600), "{age:?}");
    }
}
