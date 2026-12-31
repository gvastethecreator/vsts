//! VST3 requires restartComponent on the host UI thread. A message-only
//! window on the handler's thread keeps working without an editor view.

use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SetTimer, HWND_MESSAGE, WM_NCDESTROY, WM_TIMER,
};

use super::{request_latency, Main};

pub(super) struct Timer(HWND);

struct Target {
    main: Weak<Mutex<Main>>,
    pending: Arc<AtomicU64>,
}

impl Timer {
    pub(super) unsafe fn new(main: &Arc<Mutex<Main>>, pending: Arc<AtomicU64>) -> Option<Self> {
        let hwnd = CreateWindowExW(
            0, windows_sys::w!("STATIC"), ptr::null(), 0, 0, 0, 0, 0,
            HWND_MESSAGE, ptr::null_mut(), ptr::null_mut(), ptr::null(),
        );
        if hwnd.is_null() {
            return None;
        }
        let timer = Self(hwnd);
        let target = Box::into_raw(Box::new(Target { main: Arc::downgrade(main), pending }));
        if SetWindowSubclass(hwnd, Some(message), 1, target as usize) == 0 {
            drop(Box::from_raw(target));
            return None;
        }
        // No TIMERPROC pointer in queued messages after the DLL is unloaded.
        if SetTimer(hwnd, 1, 30, None) == 0 {
            return None;
        }
        Some(timer)
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        // Handler removal and termination run on the owning UI thread.
        // DestroyWindow also cancels its timer and sends WM_NCDESTROY.
        unsafe { DestroyWindow(self.0) };
    }
}

unsafe extern "system" fn message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, id: usize, data: usize) -> LRESULT {
    if msg == WM_TIMER && w == 1 {
        let target = &*(data as *const Target);
        let value = target.pending.swap(0, Ordering::AcqRel);
        if value != 0 {
            // Take an owned reference before calling a possibly reentrant host.
            if let Some(main) = target.main.upgrade() {
                request_latency(&main, (value - 1) as u32);
            }
        }
        return 0;
    }
    if msg == WM_NCDESTROY {
        RemoveWindowSubclass(hwnd, Some(message), id);
        drop(Box::from_raw(data as *mut Target));
    }
    DefSubclassProc(hwnd, msg, w, l)
}
