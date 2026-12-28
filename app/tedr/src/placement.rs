//! Restore placement outside GPUI's preferences update. SetWindowPlacement sends
//! WM_SIZE synchronously and GPUI needs to re-enter the app to update its viewport.
use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, mem::size_of};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect},
    UI::{Shell::*, WindowsAndMessaging::*},
};

const RESTORE: u32 = WM_APP + 76;
const SUBCLASS: usize = 76;
thread_local! {static PENDING:Cell<Option<(HWND,[i32;5])>>=const{Cell::new(None)};}

pub fn schedule(h: HWND, bounds: [i32; 5]) -> bool {
    let [left, top, right, bottom, _] = bounds;
    let title = RECT {
        left,
        top,
        right,
        bottom: top.saturating_add(32),
    };
    if right.saturating_sub(left) < 700
        || bottom.saturating_sub(top) < 460
        || unsafe { MonitorFromRect(&title, MONITOR_DEFAULTTONULL) }.is_null()
    {
        return false;
    }
    unsafe {
        if SetWindowSubclass(h, Some(dispatch), SUBCLASS, 0) == 0 {
            return false;
        }
        PENDING.set(Some((h, bounds)));
        if PostMessageW(h, RESTORE, 0, 0) == 0 {
            PENDING.set(None);
            RemoveWindowSubclass(h, Some(dispatch), SUBCLASS);
            return false;
        }
    }
    true
}

unsafe extern "system" fn dispatch(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if msg == RESTORE || msg == WM_NCDESTROY {
            RemoveWindowSubclass(h, Some(dispatch), SUBCLASS);
            let pending = PENDING.take();
            if msg == RESTORE {
                if let Some((owner, [left, top, right, bottom, max])) = pending
                    && owner == h
                    && IsIconic(h) == 0
                {
                    let rect = RECT {
                        left,
                        top,
                        right,
                        bottom,
                    };
                    if IsWindowVisible(h) == 0 {
                        // A hidden login window must not steal focus or become visible.
                        SetWindowPos(
                            h,
                            std::ptr::null_mut(),
                            left,
                            top,
                            right - left,
                            bottom - top,
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    } else {
                        let p = WINDOWPLACEMENT {
                            length: size_of::<WINDOWPLACEMENT>() as _,
                            rcNormalPosition: rect,
                            showCmd: if max != 0 {
                                SW_SHOWMAXIMIZED as _
                            } else {
                                SW_SHOWNORMAL as _
                            },
                            ..Default::default()
                        };
                        SetWindowPlacement(h, &p);
                    }
                }
                return 0;
            }
        }
        DefSubclassProc(h, msg, w, l)
    }
}

pub fn handle(window: &Window) -> Option<HWND> {
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    Some(raw.hwnd.get() as HWND)
}

#[cfg(not(feature = "automation"))]
pub fn sync_viewport(window: &mut Window, cx: &mut gpui::App) {
    let Some(h) = handle(window) else { return };
    let mut rect = RECT::default();
    if unsafe { GetClientRect(h, &mut rect) } == 0 || rect.right <= 0 || rect.bottom <= 0 {
        return;
    }
    let viewport = window.viewport_size();
    let scale = window.scale_factor();
    if (f32::from(viewport.width) * scale - rect.right as f32).abs() > 1.0
        || (f32::from(viewport.height) * scale - rect.bottom as f32).abs() > 1.0
    {
        window.bounds_changed(cx);
    }
}
