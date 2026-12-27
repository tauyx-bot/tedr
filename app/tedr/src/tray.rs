use super::*;
use futures::{StreamExt,channel::mpsc};
use raw_window_handle::{HasWindowHandle,RawWindowHandle};
use std::{cell::RefCell,ptr::null_mut};
use windows_sys::Win32::{Foundation::*,System::LibraryLoader::GetModuleHandleW,UI::{Shell::*,WindowsAndMessaging::*}};
use tedr_protocol::SessionStatus;
const CALLBACK:u32=WM_APP+74;
const ACTIVATE:u32=WM_APP+75;
const MARK:windows_sys::core::PCWSTR=windows_sys::w!("Tedr.Native.Desktop");
thread_local!{static TRAY:RefCell<Option<Tray>>=const{RefCell::new(None)};}
struct Tray{hwnd:HWND,taskbar:u32,tx:mpsc::UnboundedSender<usize>,registered:bool,counts:[usize;3],notice:Option<DraftKey>}
fn wide(dst:&mut [u16],s:&str){for (p,u) in dst.iter_mut().take(s.encode_utf16().count()).zip(s.encode_utf16()){*p=u;}}
unsafe fn icon(n:usize)->HICON{unsafe{LoadIconW(GetModuleHandleW(null_mut()),n as _)}}
impl Tray{
    fn data(&self)->NOTIFYICONDATAW{
        let mut n=NOTIFYICONDATAW::default();
        n.cbSize=std::mem::size_of_val(&n) as _;n.hWnd=self.hwnd;n.uID=1;
        n.uFlags=NIF_ICON|NIF_MESSAGE|NIF_TIP;n.uCallbackMessage=CALLBACK;
        let [pending,failed,running]=self.counts;
        n.hIcon=unsafe{icon(if pending>0{3}else if failed>0{4}else if running>0{2}else{1})};
        wide(&mut n.szTip,&format!("tedr  ·  待处理 {pending}    运行中 {running}    失败 {failed}"));n
    }
    fn register(&mut self){self.registered=unsafe{Shell_NotifyIconW(NIM_ADD,&self.data())!=0};}
}
pub fn refresh(sessions:&[Session]){
    TRAY.with_borrow_mut(|state|if let Some(t)=state{
        let count=|status|sessions.iter().filter(|s|s.status==status).count();
        let counts=[count(SessionStatus::Blocked),count(SessionStatus::Error),count(SessionStatus::Working)];
        if counts!=t.counts{t.counts=counts;unsafe{Shell_NotifyIconW(NIM_MODIFY,&t.data());}}
    });
}
unsafe extern "system" fn find(hwnd:HWND,_:LPARAM)->i32{unsafe{
    if GetPropW(hwnd,MARK).is_null(){return 1;}
    let mut pid=0;GetWindowThreadProcessId(hwnd,&mut pid);AllowSetForegroundWindow(pid);
    PostMessageW(hwnd,ACTIVATE,0,0);0
}}
pub fn activate_existing(){unsafe{EnumWindows(Some(find),0);}}
fn restore(h:HWND){unsafe{ShowWindow(h,if IsIconic(h)!=0{SW_RESTORE}else{SW_SHOW});SetForegroundWindow(h);}}
unsafe extern "system" fn proc(h:HWND,msg:u32,w:WPARAM,l:LPARAM,_:usize,_:usize)->LRESULT{unsafe{
    if msg==WM_NCDESTROY{
        if let Some(t)=TRAY.take(){Shell_NotifyIconW(NIM_DELETE,&t.data());}
        RemovePropW(h,MARK);RemoveWindowSubclass(h,Some(proc),1);
    }
    if msg==ACTIVATE{restore(h);return 0;}
    if TRAY.with_borrow(|t|t.as_ref().is_some_and(|t|t.taskbar!=0&&msg==t.taskbar)){
        TRAY.with_borrow_mut(|t|if let Some(t)=t{t.register()});
        if !available() && IsWindowVisible(h)==0{restore(h);}return 0;
    }
    if msg!=CALLBACK{return DefSubclassProc(h,msg,w,l);}
    let action=match l as u32{
        WM_LBUTTONUP=>1,NIN_BALLOONUSERCLICK=>7,
        WM_RBUTTONUP=>{
            let [waiting,_,running]=TRAY.with_borrow(|t|t.as_ref().map(|t|t.counts).unwrap_or_default());
            let menu=CreatePopupMenu();let mut point=POINT::default();GetCursorPos(&mut point);
            for (id,label) in [(1,"打开 tedr".into()),(2,"新建会话".into()),(0,String::new()),(3,format!("等待处理    {waiting}")),(4,format!("正在运行    {running}")),(0,String::new()),(5,"设置".into()),(6,"退出桌面".into())]{
                let label:Vec<u16>=label.encode_utf16().chain([0]).collect();
                let flags=if id==0{MF_SEPARATOR}else if id==3&&waiting==0||id==4&&running==0{MF_GRAYED}else{MF_STRING};
                AppendMenuW(menu,flags,id,label.as_ptr());
            }
            SetForegroundWindow(h);let action=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_RIGHTBUTTON,point.x,point.y,0,h,null_mut());DestroyMenu(menu);PostMessageW(h,WM_NULL,0,0);action as usize
        },_=>0,
    };
    if action!=0{if action!=6{restore(h);}TRAY.with_borrow(|t|if let Some(t)=t{let _=t.tx.unbounded_send(action);});}0
}}
fn available()->bool{TRAY.with_borrow(|t|t.as_ref().is_some_and(|t|t.registered))}
pub fn install(window:&mut Window,cx:&mut App,desk:&Entity<Desk>){
    let Ok(handle)=window.window_handle() else{return};
    let RawWindowHandle::Win32(raw)=handle.as_raw() else{return};let h=raw.hwnd.get() as HWND;
    let (tx,mut rx)=mpsc::unbounded();
    unsafe{
        for size in [ICON_BIG,ICON_SMALL]{SendMessageW(h,WM_SETICON,size as _,icon(1) as _);}
        if SetWindowSubclass(h,Some(proc),1,0)==0{return;}
        SetPropW(h,MARK,1usize as _);
        let mut tray=Tray{hwnd:h,taskbar:RegisterWindowMessageW(windows_sys::w!("TaskbarCreated")),tx,registered:false,counts:[0;3],notice:None};
        tray.register();TRAY.set(Some(tray));
    }
    let weak=desk.downgrade();
    window.on_window_should_close(cx,move |_,_|{
        if !available(){return true;}
        unsafe{ShowWindow(h,SW_HIDE);}false
    });
    window.spawn(cx,async move |cx|{
        while let Some(action)=rx.next().await{
            let _=cx.update(|w,cx|weak.update(cx,|d,cx|{
                match action{
                    2=>d.new_page(d.state.project.clone(),w,cx),
                    3|4|7=>{
                        let key=if action==7 {TRAY.with_borrow(|t|t.as_ref()?.notice.clone())}else{
                            d.state.data.sessions.iter().find(|s|s.status==if action==3{SessionStatus::Blocked}else{SessionStatus::Working}).map(|s|(s.machine_id.clone(),s.id.clone()))};
                        if let Some((machine,id))=key{d.nav.home=false;d.state.choose(&machine,Some(&id),None);d.sync(cx);}
                    },
                    5=>{d.nav.menu=sidebar::Menu::Settings;},
                    6=>{if let Some(t)=TRAY.take(){unsafe{Shell_NotifyIconW(NIM_DELETE,&t.data());}}cx.quit();},
                    _=>{},
                }
                cx.notify();
            }));
        }
    }).detach();
}
