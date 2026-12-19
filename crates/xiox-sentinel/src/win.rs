//! The Win32 side of the sentinel: the token, one running copy, the hidden window with its tray icon and menu, opening
//! `xiox-ui.exe` and the `Run` key.

use std::cell::OnceCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM};
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentProcess, GetCurrentThread, OpenMutexW, OpenProcess, OpenProcessToken, PROCESS_MODE_BACKGROUND_BEGIN,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SYNCHRONIZATION_SYNCHRONIZE, SetEvent, SetPriorityClass, SetThreadPriority,
    THREAD_MODE_BACKGROUND_BEGIN, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    ExtractIconExW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState, Shell_NotifyIconW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW,
    GetCursorPos, GetMessageW, HICON, IDI_APPLICATION, LoadIconW, MF_CHECKED, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SW_SHOWNORMAL, SetForegroundWindow, SetTimer, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION, WM_LBUTTONUP, WM_NULL, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE};
use xiox_app::prefs::Store;
use xiox_app::tray::{Names, SENTINEL_EXE, SentinelSettings, WINDOW_EXE, load};
use xiox_model::path_key;
use xiox_model::Alert;
use xiox_sentinel::{RunKey, run_key_change, summary};

/// The tray icon's message to the hidden window.
const WM_TRAY: u32 = WM_APP + 1;
const OPEN: usize = 1;
const QUIT: usize = 2;
const PAUSE: usize = 3;
/// The watcher's message: new notices are waiting.
const WM_ALERTS: u32 = WM_APP + 2;
/// How often the settings are read again.
const TICK_MS: u32 = 5_000;
/// How long an open window has to take the request to come to the front.
const RAISE_WAIT_MS: u32 = 5_000;
/// The `Run` value's name.
const RUN_NAME: &str = "Xiox";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// One open at a time: a double click must not ask for the administrator twice.
static OPENING: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
struct Tray {
    dir: PathBuf,
    icon: HICON,
    raise: HANDLE,
    taskbar_created: u32,
    /// `Pause watching`, until the next start.
    paused: Arc<AtomicBool>,
    waiting: Arc<Mutex<Vec<Alert>>>,
}

thread_local! {
    static TRAY: OnceCell<Tray> = const { OnceCell::new() };
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

/// The calling thread reads the disk below everything the person is doing (the recorder's snapshots).
pub fn thread_background() {
    // SAFETY: the pseudo handle of this thread. A refusal leaves the thread at its priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

/// A watcher's job reads the disk and takes memory below everything the person is doing.
pub fn go_background() {
    // SAFETY: the pseudo handle of this process. A refusal leaves the priority the parent gave.
    unsafe { SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_BEGIN) };
}

/// A full-screen program, a game or a presentation has the screen. Windows holds its own notifications back then,
/// and an automatic cleaning waits: `false` when Windows does not say.
pub fn screen_taken() -> bool {
    let mut state = 0;
    // SAFETY: a valid out pointer.
    let answered = unsafe { SHQueryUserNotificationState(&mut state) } >= 0;
    answered && matches!(state, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
}

/// This process runs raised; `true` also when the token cannot be read, so that it then ends.
pub fn raised() -> bool {
    // SAFETY: the pseudo handle of this process; `elevation` and `size` are valid for writes of the sizes given.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return true;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut size = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, (&mut elevation as *mut TOKEN_ELEVATION).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut size);
        CloseHandle(token);
        ok == 0 || elevation.TokenIsElevated != 0
    }
}

/// UAC is on; `true` also when the value cannot be read.
pub fn uac_on() -> bool {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System", KEY_READ)
        .and_then(|key| key.get_value::<u32, _>("EnableLUA"))
        .map_or(true, |value| value != 0)
}

/// Held while the sentinel runs.
pub struct Instance(HANDLE);

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: the handle this value owns.
        unsafe { CloseHandle(self.0) };
    }
}

/// `None` when a sentinel of this folder already runs (or the mutex cannot be made).
pub fn single_instance(name: &str) -> Option<Instance> {
    let name = wide(name);
    // SAFETY: `name` is a valid nul-terminated string.
    unsafe {
        let handle = CreateMutexW(null(), 0, name.as_ptr());
        if handle.is_null() {
            return None;
        }
        let instance = Instance(handle);
        (GetLastError() != ERROR_ALREADY_EXISTS).then_some(instance)
    }
}

/// Asks the running sentinel of this folder to close, and waits for it at most ten seconds.
pub fn quit_running(names: &Names) {
    let (class, mutex) = (wide(&names.class), wide(&names.mutex));
    // SAFETY: valid nul-terminated strings; a window handle that is gone only makes the post fail.
    unsafe {
        let window = FindWindowW(class.as_ptr(), null());
        if !window.is_null() {
            PostMessageW(window, WM_CLOSE, 0, 0);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let handle = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, mutex.as_ptr());
            if handle.is_null() {
                return;
            }
            CloseHandle(handle);
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Makes the `Run` entry what the settings ask for. A failure is not an error: it is tried again at the next tick.
pub fn apply_run_key(settings: SentinelSettings, dir: &Path) {
    let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_READ | KEY_SET_VALUE) else {
        return;
    };
    let current: Option<String> = key.get_value(RUN_NAME).ok();
    match run_key_change(current.as_deref(), settings, &dir.join(SENTINEL_EXE)) {
        RunKey::Keep => {}
        RunKey::Set(value) => {
            let _ = key.set_value(RUN_NAME, &value);
        }
        RunKey::Delete => {
            let _ = key.delete_value(RUN_NAME);
        }
    }
}

/// The hidden window, its icon and the message loop, until `Quit`, the end of the session or the tray is switched off.
pub fn run(dir: &Path, names: &Names) {
    let class = wide(&names.class);
    let raise = wide(&names.raise);
    let title = wide("Xiox");
    let ui = wide(dir.join(WINDOW_EXE));
    // SAFETY: every pointer passed is to a nul-terminated string or a struct that outlives the call.
    unsafe {
        // Made here, by the process without rights: the raised window can then open it.
        let raise = CreateEventW(null(), 0, 0, raise.as_ptr());
        let mut icon: HICON = null_mut();
        // The window's own icon, so the sentinel carries none.
        if ExtractIconExW(ui.as_ptr(), 0, null_mut(), &mut icon, 1) == 0 || icon.is_null() {
            icon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        let taskbar = wide("TaskbarCreated");
        let tray = Tray {
            dir: dir.to_path_buf(),
            icon,
            raise,
            taskbar_created: RegisterWindowMessageW(taskbar.as_ptr()),
            paused: Arc::default(),
            waiting: Arc::default(),
        };
        TRAY.with(|t| {
            let _ = t.set(tray.clone());
        });

        let instance = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        if RegisterClassW(&wc) == 0 {
            return;
        }
        // A top-level window that is never shown: a message-only one would not hear the end of the session, which is also
        // how an installer asks the program to close.
        let window = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0, null_mut(), null_mut(), instance, null());
        if window.is_null() {
            return;
        }
        tray.add(window);
        apply_run_key(load(&Store::beside_exe()), dir);
        SetTimer(window, 1, TICK_MS, None);
        let (waiting, handle) = (tray.waiting.clone(), window as usize);
        let told = move |new: Vec<_>| {
            waiting.lock().unwrap_or_else(|e| e.into_inner()).extend(new);
            // The window lives as long as the message loop; once it is gone the post only fails.
            PostMessageW(handle as HWND, WM_ALERTS, 0, 0);
        };
        crate::watch::start(dir, tray.paused.clone(), told.clone());
        crate::record::start(tray.paused.clone(), told);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

impl Tray {
    fn data(&self, window: HWND) -> NOTIFYICONDATAW {
        // SAFETY: a plain C struct, valid when zeroed.
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = window;
        data.uID = 1;
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = self.icon;
        for (slot, c) in data.szTip.iter_mut().zip(wide("Xiox")) {
            *slot = c;
        }
        data
    }

    fn add(&self, window: HWND) {
        // SAFETY: `data` is complete and lives for the call.
        unsafe { Shell_NotifyIconW(NIM_ADD, &self.data(window)) };
    }

    /// Shows the waiting notices as one Windows notification.
    fn notify(&self, window: HWND) {
        let new = std::mem::take(&mut *self.waiting.lock().unwrap_or_else(|e| e.into_inner()));
        if new.is_empty() {
            return;
        }
        let (title, text) = summary(&new);
        let mut data = self.data(window);
        data.uFlags |= NIF_INFO;
        data.dwInfoFlags = NIIF_INFO;
        let fill = |slot: &mut [u16], value: &str| {
            let room = slot.len() - 1;
            for (place, c) in slot.iter_mut().zip(value.encode_utf16().take(room).chain(Some(0))) {
                *place = c;
            }
        };
        fill(&mut data.szInfoTitle, &title);
        fill(&mut data.szInfo, &text);
        // SAFETY: `data` is complete and lives for the call.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    fn remove(&self, window: HWND) {
        // SAFETY: as above.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data(window)) };
    }

    /// Brings the open window to the front; starts `xiox-ui.exe` (Windows asks for the administrator) when there is
    /// none, or when the one found does not answer.
    fn open(&self) {
        if OPENING.swap(true, Ordering::SeqCst) {
            return;
        }
        let (dir, raise) = (self.dir.clone(), self.raise as usize);
        std::thread::spawn(move || {
            open_window(&dir, raise as HANDLE);
            OPENING.store(false, Ordering::SeqCst);
        });
    }

    fn menu(&self, window: HWND) {
        let (open, pause, quit) = (wide("Open Xiox"), wide("Pause watching"), wide("Quit"));
        let settings = load(&Store::beside_exe());
        let watching = settings.watches() || settings.records_installs();
        let checked = if self.paused.load(Ordering::SeqCst) { MF_CHECKED } else { 0 };
        // SAFETY: the menu is made, shown and destroyed here; the strings outlive it.
        let choice = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, OPEN, open.as_ptr());
            if watching {
                AppendMenuW(menu, MF_STRING | checked, PAUSE, pause.as_ptr());
            }
            AppendMenuW(menu, MF_STRING, QUIT, quit.as_ptr());
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            // Without the foreground the menu would not close at a click elsewhere.
            SetForegroundWindow(window);
            let choice = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, 0, window, null());
            PostMessageW(window, WM_NULL, 0, 0);
            DestroyMenu(menu);
            choice as usize
        };
        match choice {
            OPEN => self.open(),
            PAUSE => {
                self.paused.fetch_xor(true, Ordering::SeqCst);
            }
            // SAFETY: our own window.
            QUIT => unsafe {
                DestroyWindow(window);
            },
            _ => {}
        }
    }

    fn tick(&self, window: HWND) {
        let settings = load(&Store::beside_exe());
        apply_run_key(settings, &self.dir);
        if !settings.in_tray {
            // SAFETY: our own window.
            unsafe { DestroyWindow(window) };
        }
    }
}

unsafe extern "system" fn wndproc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(tray) = TRAY.with(|t| t.get().cloned()) else {
        // SAFETY: the arguments Windows gave.
        return unsafe { DefWindowProcW(window, msg, wparam, lparam) };
    };
    match msg {
        WM_ALERTS => tray.notify(window),
        WM_TRAY => match (lparam as u32) & 0xffff {
            WM_LBUTTONUP | NIN_BALLOONUSERCLICK => tray.open(),
            WM_RBUTTONUP | WM_CONTEXTMENU => tray.menu(window),
            _ => {}
        },
        WM_TIMER => tray.tick(window),
        WM_QUERYENDSESSION => return 1,
        // SAFETY (the three): our own window.
        WM_ENDSESSION if wparam != 0 => unsafe {
            DestroyWindow(window);
        },
        WM_CLOSE => unsafe {
            DestroyWindow(window);
        },
        WM_DESTROY => {
            tray.remove(window);
            unsafe { PostQuitMessage(0) };
        }
        // Explorer started again: the icon is gone with the old one.
        m if m == tray.taskbar_created => tray.add(window),
        // SAFETY: the arguments Windows gave.
        _ => return unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
    0
}

fn open_window(dir: &Path, raise: HANDLE) {
    let exe = dir.join(WINDOW_EXE);
    if let Some(pid) = running_pid(&exe) {
        // SAFETY: an event handle made at start; a process id is only a number here.
        unsafe {
            AllowSetForegroundWindow(pid);
            SetEvent(raise);
        }
        // Asked once more: still set means nobody took it. The wait itself takes it back.
        std::thread::sleep(Duration::from_millis(u64::from(RAISE_WAIT_MS)));
        // SAFETY: the same handle.
        if unsafe { WaitForSingleObject(raise, 0) } != WAIT_OBJECT_0 {
            return;
        }
    }
    start(&exe, dir);
}

fn start(exe: &Path, dir: &Path) {
    let (verb, file, folder) = (wide("open"), wide(exe), wide(dir));
    // SAFETY: nul-terminated strings that outlive the call. Returns once the administrator prompt is answered.
    unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), file.as_ptr(), null(), folder.as_ptr(), SW_SHOWNORMAL) };
    // Long enough for the new process to be there when the next click looks for it.
    std::thread::sleep(Duration::from_secs(2));
}

/// The process that runs `exe`, if one of this user's does (a raised one can be asked for its path too).
pub fn running_pid(exe: &Path) -> Option<u32> {
    let wanted = path_key(exe);
    let name = exe.file_name()?.to_string_lossy().to_lowercase();
    // SAFETY: the snapshot and every process handle are closed; `entry.dwSize` is set as the API asks.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more && found.is_none() {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase() == name {
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                if !process.is_null() {
                    let mut path = [0u16; 1024];
                    let mut size = path.len() as u32;
                    if QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0
                        && path_key(Path::new(&String::from_utf16_lossy(&path[..size as usize]))) == wanted
                    {
                        found = Some(entry.th32ProcessID);
                    }
                    CloseHandle(process);
                }
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}
