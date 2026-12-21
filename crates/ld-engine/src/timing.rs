//! Real-time timing for the engine and DMX output threads.
//!
//! - `promote_realtime_thread` raises the calling thread to the OS's
//!   real-time class (macOS: QoS USER_INTERACTIVE + Mach time-constraint
//!   policy; Windows: THREAD_PRIORITY_TIME_CRITICAL plus MMCSS "Pro
//!   Audio"). Failures are logged and ignored.
//!   On macOS it first takes the process out of Darwin background (e.g.
//!   when started by a background launchd job, as CI runners may be):
//!   there the OS silently clamps every promotion and coalesces timers;
//!   `taskpolicy -b` reproduces the CI collapse to ~20 Hz exactly.
//! - Windows: TIME_CRITICAL is always set as the base; MMCSS "Pro Audio"
//!   is added on top unless `SystemResponsiveness` is 100 (MMCSS off).
//! - `sleep_until` waits for a deadline on a high-resolution OS timer
//!   (macOS: `mach_wait_until`; Windows: a high-resolution waitable timer).
//!   No busy-wait: the OS timers alone measured accurate enough (see the
//!   `sleep_until_accuracy` test), so there is no final spin.
//! - `TimerResolution` keeps the Windows system timer at 1 ms for the
//!   engine's lifetime (`timeBeginPeriod`/`timeEndPeriod`); no-op elsewhere.

use std::marker::PhantomData;
use std::time::{Duration, Instant};

/// Holds a thread's real-time promotion. Dropping it reverts what needs
/// reverting (MMCSS on Windows); keep it alive for the thread's lifetime.
/// Not `Send`: it belongs to the thread that created it.
#[must_use = "the promotion is reverted when this guard drops"]
pub struct RealtimeThread {
    #[cfg(windows)]
    mmcss: windows_sys::Win32::Foundation::HANDLE,
    promoted: bool,
    _not_send: PhantomData<*const ()>,
}

impl RealtimeThread {
    /// Whether the thread actually got a raised priority class (fully on
    /// macOS: QoS and time-constraint policy; on Windows: MMCSS or
    /// TIME_CRITICAL). Always false where promotion is not implemented.
    pub fn promoted(&self) -> bool {
        self.promoted
    }
}

/// Promote the calling thread to real-time scheduling for a periodic task
/// running every `period`. Never panics; failures are logged.
pub fn promote_realtime_thread(period: Duration) -> RealtimeThread {
    imp::promote(period)
}

/// Sleep until `deadline` using the platform's high-resolution timer.
/// Returns immediately if the deadline has passed.
pub fn sleep_until(deadline: Instant) {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        // Early returns (signals, timer rounding) just go round again.
        imp::sleep(deadline - now);
    }
}

/// Requests 1 ms system timer resolution while alive (Windows only).
#[must_use = "the resolution request ends when this guard drops"]
pub struct TimerResolution {
    #[cfg(windows)]
    active: bool,
}

impl TimerResolution {
    pub fn request() -> Self {
        #[cfg(windows)]
        {
            // SAFETY: plain Win32 call; balanced by timeEndPeriod in Drop.
            let r = unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) };
            if r != 0 {
                log::warn!("timeBeginPeriod(1) failed ({r}); timer resolution stays coarse");
            }
            Self { active: r == 0 }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }
}

impl Drop for TimerResolution {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.active {
            // SAFETY: balances the successful timeBeginPeriod above.
            unsafe { windows_sys::Win32::Media::timeEndPeriod(1) };
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::ffi::{c_int, c_void};
    use std::sync::OnceLock;

    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
    const THREAD_TIME_CONSTRAINT_POLICY: u32 = 2;
    const THREAD_TIME_CONSTRAINT_POLICY_COUNT: u32 = 4;

    #[repr(C)]
    struct TimeConstraintPolicy {
        period: u32,
        computation: u32,
        constraint: u32,
        preemptible: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct MachTimebaseInfo {
        numer: u32,
        denom: u32,
    }

    extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: c_int) -> c_int;
        fn pthread_self() -> *mut c_void;
        fn pthread_mach_thread_np(thread: *mut c_void) -> u32;
        fn thread_policy_set(thread: u32, flavor: u32, info: *mut i32, count: u32) -> c_int;
        fn mach_timebase_info(info: *mut MachTimebaseInfo) -> c_int;
        fn mach_absolute_time() -> u64;
        fn mach_wait_until(deadline: u64) -> c_int;
        fn getpriority(which: c_int, who: u32) -> c_int;
        fn setpriority(which: c_int, who: u32, prio: c_int) -> c_int;
    }

    const PRIO_DARWIN_PROCESS: c_int = 4;

    /// A Darwin-background process (e.g. spawned by a background launchd
    /// job or `taskpolicy -b`) has its QoS and real-time requests silently
    /// clamped and its timers coalesced: `taskpolicy -b` reproduces the
    /// CI collapse to ~20 Hz exactly, while every promotion call still
    /// "succeeds". Leave that state for the whole process (the engine's
    /// process must never be background); report whether we're still in
    /// it. getpriority returns non-zero (1) while background.
    fn leave_darwin_background() -> bool {
        // SAFETY: plain syscalls on our own process.
        unsafe {
            if getpriority(PRIO_DARWIN_PROCESS, 0) <= 0 {
                return false;
            }
            if setpriority(PRIO_DARWIN_PROCESS, 0, 0) != 0 {
                log::warn!(
                    "could not leave Darwin background: {}",
                    std::io::Error::last_os_error()
                );
            }
            getpriority(PRIO_DARWIN_PROCESS, 0) > 0
        }
    }

    fn timebase() -> (u64, u64) {
        static TB: OnceLock<(u64, u64)> = OnceLock::new();
        *TB.get_or_init(|| {
            let mut tb = MachTimebaseInfo::default();
            // SAFETY: writes into the struct we pass.
            let r = unsafe { mach_timebase_info(&mut tb) };
            if r != 0 || tb.numer == 0 || tb.denom == 0 {
                (1, 1)
            } else {
                (tb.numer as u64, tb.denom as u64)
            }
        })
    }

    /// Nanoseconds to mach absolute time units.
    fn to_abs(d: Duration) -> u64 {
        let (numer, denom) = timebase();
        (d.as_nanos() * denom as u128 / numer as u128).min(u64::MAX as u128) as u64
    }

    pub fn promote(period: Duration) -> RealtimeThread {
        // First, so the QoS and policy below are not clamped.
        let bg = leave_darwin_background();
        if bg {
            log::warn!("process stays Darwin-background: the OS clamps real-time promotion");
        }
        // SAFETY: affects only the calling thread.
        let r = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };
        let qos_ok = r == 0;
        if !qos_ok {
            log::warn!("could not set QoS USER_INTERACTIVE (error {r})");
        }
        // The deadline is the tick period (capped at 50 ms, the kernel's
        // real-time quantum limit); we may use up to half of it.
        let constraint = period.clamp(Duration::from_micros(500), Duration::from_millis(50));
        let mut policy = TimeConstraintPolicy {
            period: to_abs(period).min(u32::MAX as u64) as u32,
            computation: to_abs(constraint / 2) as u32,
            constraint: to_abs(constraint) as u32,
            preemptible: 1,
        };
        // SAFETY: pthread_mach_thread_np borrows the thread's port (no
        // refcount to release); the policy struct matches the C layout.
        let r = unsafe {
            thread_policy_set(
                pthread_mach_thread_np(pthread_self()),
                THREAD_TIME_CONSTRAINT_POLICY,
                (&mut policy as *mut TimeConstraintPolicy).cast(),
                THREAD_TIME_CONSTRAINT_POLICY_COUNT,
            )
        };
        if r != 0 {
            log::warn!("could not set Mach time-constraint policy (kern_return {r})");
        }
        RealtimeThread {
            promoted: qos_ok && r == 0 && !bg,
            _not_send: PhantomData,
        }
    }

    pub fn sleep(d: Duration) {
        // SAFETY: plain Mach calls; mach_wait_until may return early
        // (KERN_ABORTED) and the caller loops.
        unsafe {
            mach_wait_until(mach_absolute_time().saturating_add(to_abs(d)));
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateWaitableTimerExW,
        GetCurrentThread, SetThreadPriority, SetWaitableTimer, WaitForSingleObject,
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, THREAD_PRIORITY_TIME_CRITICAL,
        TIMER_ALL_ACCESS,
    };

    /// MMCSS reads `SystemResponsiveness`; 100 (some Windows Server
    /// setups) reserves all CPU for normal tasks, i.e. MMCSS is effectively
    /// off and registered threads may sit at throttled (low) priority.
    fn mmcss_disabled() -> bool {
        use windows_sys::Win32::System::Registry::{
            RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
        };
        let key: Vec<u16> =
            "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile\0"
                .encode_utf16()
                .collect();
        let name: Vec<u16> = "SystemResponsiveness\0".encode_utf16().collect();
        let mut value = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: NUL-terminated names; DWORD-sized out buffer.
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut value as *mut u32).cast(),
                &mut size,
            )
        };
        // Values are rounded down to tens; out-of-range values mean 20.
        r == 0 && value / 10 == 10
    }

    pub fn promote(_period: Duration) -> RealtimeThread {
        // Baseline: the highest non-real-time priority. MMCSS, when
        // available, raises the thread further; reverting MMCSS returns it
        // to this base.
        // SAFETY: pseudo-handle for the calling thread.
        let tc_ok =
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) } != 0;
        if !tc_ok {
            log::warn!(
                "could not raise thread priority: {}",
                std::io::Error::last_os_error()
            );
        }
        let h = if mmcss_disabled() {
            log::info!("MMCSS disabled (SystemResponsiveness 100); using TIME_CRITICAL only");
            std::ptr::null_mut()
        } else {
            let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
            let mut index = 0u32;
            // SAFETY: NUL-terminated UTF-16 name, valid out pointer.
            let h = unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index) };
            if h.is_null() {
                log::debug!("MMCSS unavailable; using THREAD_PRIORITY_TIME_CRITICAL");
            }
            h
        };
        RealtimeThread {
            mmcss: h,
            promoted: tc_ok || !h.is_null(),
            _not_send: PhantomData,
        }
    }

    impl Drop for RealtimeThread {
        fn drop(&mut self) {
            if !self.mmcss.is_null() {
                // SAFETY: handle from AvSetMmThreadCharacteristicsW on this thread.
                unsafe { AvRevertMmThreadCharacteristics(self.mmcss) };
            }
        }
    }

    struct Timer(HANDLE);

    impl Drop for Timer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: we own the handle.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    thread_local! {
        static TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
    }

    pub fn sleep(d: Duration) {
        TIMER.with(|t| {
            let mut t = t.borrow_mut();
            let timer = t.get_or_insert_with(|| {
                // SAFETY: unnamed timer, default security.
                let h = unsafe {
                    CreateWaitableTimerExW(
                        std::ptr::null(),
                        std::ptr::null(),
                        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                        TIMER_ALL_ACCESS,
                    )
                };
                if h.is_null() {
                    log::warn!("high-resolution waitable timer unavailable; using Sleep");
                }
                Timer(h)
            });
            if timer.0.is_null() {
                std::thread::sleep(d);
                return;
            }
            // Negative = relative, in 100 ns units.
            let due = -((d.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64);
            // SAFETY: valid timer handle owned by this thread.
            unsafe {
                if SetWaitableTimer(timer.0, &due, 0, None, std::ptr::null(), 0) == 0 {
                    std::thread::sleep(d);
                    return;
                }
                WaitForSingleObject(timer.0, INFINITE);
            }
        })
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use super::*;

    pub fn promote(_period: Duration) -> RealtimeThread {
        // Real-time classes need privileges here (SCHED_FIFO / rtkit);
        // stay best-effort and rely on the kernel's high-resolution timers.
        log::debug!("no real-time thread promotion on this platform");
        RealtimeThread {
            promoted: false,
            _not_send: PhantomData,
        }
    }

    pub fn sleep(d: Duration) {
        std::thread::sleep(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promote_and_sleep_do_not_panic() {
        let rt = promote_realtime_thread(Duration::from_micros(22_727));
        if cfg!(any(target_os = "macos", windows)) {
            assert!(rt.promoted(), "real-time promotion refused");
        }
        let _res = TimerResolution::request();
        let t = Instant::now();
        sleep_until(t + Duration::from_millis(2));
        assert!(t.elapsed() >= Duration::from_millis(2));
        // Past deadlines return at once.
        sleep_until(t);
    }
}
