use super::*;
use futures::{StreamExt, channel::mpsc};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, ptr::null_mut};
use tedr_protocol::SessionStatus;
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Shell::*, WindowsAndMessaging::*},
};
pub fn startup(enabled: bool, hidden: bool) -> std::io::Result<()> {
    use windows_sys::Win32::System::Registry::*;
    let command = format!(
        "\"{}\"{}",
        std::env::current_exe()?.display(),
        if hidden { " --hidden" } else { "" }
    );
    let data: Vec<u16> = command.encode_utf16().chain([0]).collect();
    unsafe {
        let mut key = null_mut();
        let code = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            windows_sys::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            0,
            KEY_SET_VALUE,
            &mut key,
        );
        if code != 0 {
            return Err(std::io::Error::from_raw_os_error(code as _));
        }
        let code = if enabled {
            RegSetValueExW(
                key,
                windows_sys::w!("tedr"),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as _,
            )
        } else {
            RegDeleteValueW(key, windows_sys::w!("tedr"))
        };
        RegCloseKey(key);
        if code != 0 && (enabled || code != ERROR_FILE_NOT_FOUND) {
            return Err(std::io::Error::from_raw_os_error(code as _));
        }
    }
    Ok(())
}
fn hwnd() -> HWND {
    TRAY.with_borrow(|t| t.as_ref().map_or(null_mut(), |t| t.hwnd))
}
pub fn hidden() -> bool {
    let h = hwnd();
    !h.is_null() && unsafe { IsWindowVisible(h) == 0 || IsIconic(h) != 0 }
}
pub fn apply_placement(saved: Option<[i32; 5]>) {
    let h = hwnd();
    if !h.is_null()
        && let Some(bounds) = saved
    {
        crate::placement::schedule(h, bounds);
    }
}
fn placement() -> Option<[i32; 5]> {
    let h = hwnd();
    if h.is_null() || hidden() {
        return None;
    }
    let mut p = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as _,
        ..Default::default()
    };
    if unsafe { GetWindowPlacement(h, &mut p) } == 0 {
        return None;
    }
    let r = p.rcNormalPosition;
    Some([
        r.left,
        r.top,
        r.right,
        r.bottom,
        (p.showCmd == SW_SHOWMAXIMIZED as u32) as i32,
    ])
}
const CALLBACK: u32 = WM_APP + 74;
const ACTIVATE: u32 = WM_APP + 75;
const MARK: windows_sys::core::PCWSTR = windows_sys::w!("Tedr.Native.Desktop");
thread_local! {static TRAY:RefCell<Option<Tray>>=const{RefCell::new(None)};}
struct Tray {
    hwnd: HWND,
    taskbar: u32,
    tx: mpsc::UnboundedSender<usize>,
    registered: bool,
    counts: [usize; 3],
    notice: Option<DraftKey>,
    seen: std::collections::HashSet<(DraftKey, String)>,
}
fn wide(dst: &mut [u16], s: &str) {
    for (p, u) in dst
        .iter_mut()
        .take(s.encode_utf16().count())
        .zip(s.encode_utf16())
    {
        *p = u;
    }
}
unsafe fn icon(n: usize) -> HICON {
    unsafe { LoadIconW(GetModuleHandleW(null_mut()), n as _) }
}
impl Tray {
    fn data(&self) -> NOTIFYICONDATAW {
        let mut n = NOTIFYICONDATAW::default();
        n.cbSize = std::mem::size_of_val(&n) as _;
        n.hWnd = self.hwnd;
        n.uID = 1;
        n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        n.uCallbackMessage = CALLBACK;
        let [pending, failed, running] = self.counts;
        n.hIcon = unsafe {
            icon(if pending > 0 {
                3
            } else if failed > 0 {
                4
            } else if running > 0 {
                2
            } else {
                1
            })
        };
        wide(
            &mut n.szTip,
            &format!("tedr  ·  待处理 {pending}    运行中 {running}    失败 {failed}"),
        );
        n
    }
    fn register(&mut self) {
        self.registered = unsafe { Shell_NotifyIconW(NIM_ADD, &self.data()) != 0 };
    }
}
pub fn refresh(snapshot: &Snapshot, options: &tedr_protocol::drafts::DesktopOptions) {
    let sessions = &snapshot.sessions;
    TRAY.with_borrow_mut(|state| {
        if let Some(t) = state {
            let count = |status| {
                sessions
                    .iter()
                    .filter(|s| s.relation.is_none() && s.status == status)
                    .count()
            };
            let counts = [
                count(SessionStatus::Blocked),
                count(SessionStatus::Error),
                count(SessionStatus::Working),
            ];
            if counts != t.counts {
                t.counts = counts;
                unsafe {
                    Shell_NotifyIconW(NIM_MODIFY, &t.data());
                }
            }
            let background = unsafe { GetForegroundWindow() != t.hwnd };
            for s in sessions.iter().filter(|s| s.relation.is_none()) {
                let (token, enabled, title) = if let Some(a) = &s.approval {
                    (a.id.clone(), options.notify_approval, "有一项操作等待审批")
                } else if let Some(q) = &s.questionnaire {
                    (q.id.clone(), options.notify_question, "有一个问题等待回答")
                } else if s.status == SessionStatus::Error
                    && s.write_state == tedr_protocol::WriteState::Writable
                {
                    (
                        format!("error:{}", s.updated_at),
                        options.notify_error,
                        "任务执行失败",
                    )
                } else {
                    continue;
                };
                let key = (s.machine_id.clone(), s.id.clone());
                if !t.seen.insert((key.clone(), token)) || !enabled || !background {
                    continue;
                }
                let mut n = t.data();
                n.uFlags = NIF_INFO;
                wide(&mut n.szInfoTitle, "tedr");
                wide(&mut n.szInfo, title);
                if unsafe { Shell_NotifyIconW(NIM_MODIFY, &n) } != 0 {
                    t.notice = Some(key);
                }
            }
        }
    });
}
unsafe extern "system" fn find(hwnd: HWND, _: LPARAM) -> i32 {
    unsafe {
        if GetPropW(hwnd, MARK).is_null() {
            return 1;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        AllowSetForegroundWindow(pid);
        PostMessageW(hwnd, ACTIVATE, 0, 0);
        0
    }
}
pub fn activate_existing() {
    unsafe {
        EnumWindows(Some(find), 0);
    }
}
fn restore(h: HWND) {
    unsafe {
        ShowWindow(
            h,
            if IsIconic(h) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        SetForegroundWindow(h);
    }
}
unsafe extern "system" fn proc(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if matches!(msg, WM_EXITSIZEMOVE | WM_DPICHANGED | WM_SIZE) {
            TRAY.with_borrow(|t| {
                if let Some(t) = t {
                    let _ = t.tx.unbounded_send(8);
                }
            });
        }
        if msg == WM_NCDESTROY {
            if let Some(t) = TRAY.take() {
                Shell_NotifyIconW(NIM_DELETE, &t.data());
            }
            RemovePropW(h, MARK);
            RemoveWindowSubclass(h, Some(proc), 1);
        }
        if msg == ACTIVATE {
            restore(h);
            return 0;
        }
        if TRAY.with_borrow(|t| {
            t.as_ref()
                .is_some_and(|t| t.taskbar != 0 && msg == t.taskbar)
        }) {
            TRAY.with_borrow_mut(|t| {
                if let Some(t) = t {
                    t.register()
                }
            });
            if !available() && IsWindowVisible(h) == 0 {
                restore(h);
            }
            return 0;
        }
        if msg != CALLBACK {
            return DefSubclassProc(h, msg, w, l);
        }
        let action = match l as u32 {
            WM_LBUTTONUP => 1,
            NIN_BALLOONUSERCLICK => 7,
            WM_RBUTTONUP => {
                let [waiting, _, running] =
                    TRAY.with_borrow(|t| t.as_ref().map(|t| t.counts).unwrap_or_default());
                let menu = CreatePopupMenu();
                let mut point = POINT::default();
                GetCursorPos(&mut point);
                for (id, label) in [
                    (1, "打开 tedr".into()),
                    (2, "新建会话".into()),
                    (0, String::new()),
                    (3, format!("等待处理    {waiting}")),
                    (4, format!("正在运行    {running}")),
                    (0, String::new()),
                    (5, "设置".into()),
                    (9, "重启应用".into()),
                    (6, "退出桌面".into()),
                    (0, String::new()),
                    (
                        10,
                        format!(
                            "构建时间    {}",
                            option_env!("TEDR_BUILD_TIME").unwrap_or("开发构建")
                        ),
                    ),
                    (
                        11,
                        format!(
                            "Commit    {}",
                            option_env!("TEDR_BUILD_COMMIT").unwrap_or("未知")
                        ),
                    ),
                ] {
                    let label: Vec<u16> = label.encode_utf16().chain([0]).collect();
                    let flags = if id == 0 {
                        MF_SEPARATOR
                    } else if matches!(id, 10 | 11)
                        || id == 3 && waiting == 0
                        || id == 4 && running == 0
                    {
                        MF_GRAYED
                    } else {
                        MF_STRING
                    };
                    AppendMenuW(menu, flags, id, label.as_ptr());
                }
                SetForegroundWindow(h);
                let action = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    point.x,
                    point.y,
                    0,
                    h,
                    null_mut(),
                );
                DestroyMenu(menu);
                PostMessageW(h, WM_NULL, 0, 0);
                action as usize
            }
            _ => 0,
        };
        if action != 0 {
            if matches!(action, 1..=5 | 7) {
                restore(h);
            }
            TRAY.with_borrow(|t| {
                if let Some(t) = t {
                    let _ = t.tx.unbounded_send(action);
                }
            });
        }
        0
    }
}
fn available() -> bool {
    TRAY.with_borrow(|t| t.as_ref().is_some_and(|t| t.registered))
}
pub fn install(window: &mut Window, cx: &mut App, desk: &Entity<Desk>) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(raw) = handle.as_raw() else {
        return;
    };
    let h = raw.hwnd.get() as HWND;
    let (tx, mut rx) = mpsc::unbounded();
    unsafe {
        for size in [ICON_BIG, ICON_SMALL] {
            SendMessageW(h, WM_SETICON, size as _, icon(1) as _);
        }
        if SetWindowSubclass(h, Some(proc), 1, 0) == 0 {
            return;
        }
        SetPropW(h, MARK, 1usize as _);
        let mut tray = Tray {
            hwnd: h,
            taskbar: RegisterWindowMessageW(windows_sys::w!("TaskbarCreated")),
            tx,
            registered: false,
            counts: [0; 3],
            notice: None,
            seen: Default::default(),
        };
        tray.register();
        TRAY.set(Some(tray));
        if !available() && std::env::args().any(|a| a == "--hidden") {
            restore(h);
        }
    }
    let weak = desk.downgrade();
    let settings = desk.downgrade();
    window.on_window_should_close(cx, move |_, cx| {
        if !available()
            || !settings
                .upgrade()
                .is_some_and(|d| d.read(cx).settings.options.tray)
        {
            return true;
        }
        unsafe {
            ShowWindow(h, SW_HIDE);
        }
        false
    });
    window
        .spawn(cx, async move |cx| {
            while let Some(action) = rx.next().await {
                let _ = cx.update(|w, cx| {
                    weak.update(cx, |d, cx| {
                        if action == 8 {
                            if !hidden() {
                                crate::placement::sync_viewport(w, cx);
                            }
                            if d.settings.loaded
                                && let Some(p) = placement()
                                && d.settings.options.placement != Some(p)
                            {
                                d.settings.options.placement = Some(p);
                                d.save_preferences();
                            }
                            return;
                        }
                        if matches!(action, 2 | 3 | 4 | 7) {
                            d.settings.open = false;
                        }
                        match action {
                            2 => d.new_page(d.state.project.clone(), w, cx),
                            3 | 4 | 7 => {
                                let key = if action == 7 {
                                    TRAY.with_borrow(|t| t.as_ref()?.notice.clone())
                                } else {
                                    d.state
                                        .data
                                        .sessions
                                        .iter()
                                        .find(|s| {
                                            s.status
                                                == if action == 3 {
                                                    SessionStatus::Blocked
                                                } else {
                                                    SessionStatus::Working
                                                }
                                        })
                                        .map(|s| (s.machine_id.clone(), s.id.clone()))
                                };
                                if let Some((machine, id)) = key {
                                    d.nav.home = false;
                                    d.state.choose(&machine, Some(&id), None);
                                    d.sync(cx);
                                }
                            }
                            5 => d.open_settings(0, cx),
                            9 => d.restart_app(cx),
                            6 => {
                                if let Some(t) = TRAY.take() {
                                    unsafe {
                                        Shell_NotifyIconW(NIM_DELETE, &t.data());
                                    }
                                }
                                cx.quit();
                            }
                            _ => {}
                        }
                        cx.notify();
                    })
                });
            }
        })
        .detach();
}
