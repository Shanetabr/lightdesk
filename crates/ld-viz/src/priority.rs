//! The visualizer must never compete with DMX output (design doc 1.9:
//! "lower priority class, BELOW_NORMAL / QOS_CLASS_UTILITY"). Called first
//! thing in `main`, before any thread exists, so every thread inherits it.
//! Failures are logged and ignored.

#[cfg(target_os = "macos")]
pub fn lower_process_priority() {
    const QOS_CLASS_UTILITY: u32 = 0x11;
    extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }
    // SAFETY: affects only the calling thread; threads it creates inherit it.
    let r = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
    if r != 0 {
        log::warn!("could not lower QoS to UTILITY (error {r})");
    }
}

#[cfg(windows)]
pub fn lower_process_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
    };
    // SAFETY: pseudo-handle for our own process.
    if unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) } == 0 {
        log::warn!(
            "could not lower priority class: {}",
            std::io::Error::last_os_error()
        );
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn lower_process_priority() {
    const PRIO_PROCESS: i32 = 0;
    extern "C" {
        fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    }
    // SAFETY: raising our own nice value needs no privileges.
    if unsafe { setpriority(PRIO_PROCESS, 0, 10) } != 0 {
        log::warn!(
            "could not lower priority: {}",
            std::io::Error::last_os_error()
        );
    }
}

#[cfg(not(any(unix, windows)))]
pub fn lower_process_priority() {}
