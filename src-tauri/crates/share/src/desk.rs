//! The mouse, the keyboard and the clipboard of this PC.
//!
//! Two hooks see what the user does before any other program does, and keep it from them while the pointer
//! is on another PC. Windows waits for the hooks, so they only decide and leave the work to others.

use std::cell::RefCell;
use std::io;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, E_ACCESSDENIED, HANDLE, HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
    WPARAM,
};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW,
    OpenInputDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, ProcessPowerThrottling, SetProcessInformation,
    SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Accessibility::MOUSEKEYS;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClipCursor, GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics,
    GetWindowThreadProcessId, HC_ACTION, HWND_TOPMOST, IsWindowVisible, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, LLKHF_UP, LWA_ALPHA, MSG, MSLLHOOKSTRUCT, PostThreadMessageW, RegisterClassW,
    SM_CXSCREEN, SM_CYSCREEN, SM_MOUSEPRESENT, SM_SWAPBUTTON, SPI_GETMOUSEKEYS, SPI_SETMOUSEKEYS,
    SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetCursor, SetLayeredWindowAttributes, SetTimer,
    SetWindowPos, SetWindowsHookExW, ShowWindow, SystemParametersInfoW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_DISPLAYCHANGE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, Owned, PCWSTR, w};

use crate::node::{Clipboard, Desk, Handle, Node, Setup};
use crate::screens::{Point, Screen, Screens};
use crate::steer::Steer;
use crate::wire::{Edge, Key};

/// On all input that comes from here, so that the hooks let it pass.
const MARK: usize = 0x4341_5354;
/// How often it is checked whether the user is at a desktop that programs may touch.
const CHECK_EVERY: u32 = 1000;
/// The keypad may move the pointer, and does.
const MOUSE_KEYS_ON: u32 = 0x3;
/// The hidden pointer rests on a window of this size.
const SHIELD: i32 = 64;
/// How long the pointer may stay where it is although it was moved, before that means something.
const FOLLOWS_WITHIN: Duration = Duration::from_millis(150);

type Shared = Arc<RwLock<Screens>>;

/// One mouse and keyboard for this PC and all that have the same key, until it is dropped.
pub struct Share {
    // Dropped first: showing the pointer again needs the window of the hooks.
    node: Node,
    _hooks: Hooks,
}

impl Share {
    /// `on_change` is called on another thread when `node().view()` gives something new.
    pub fn start(setup: Setup, on_change: impl Fn() + Send + 'static) -> io::Result<Share> {
        stay_fast_when_hidden();
        let hooks = Hooks::start()?;
        let desk = WinDesk {
            shield: hooks.shield,
            screens: hooks.screens.clone(),
            mouse_keys: None,
            track: Track::default(),
        };
        let clipboard = WinClipboard(hooks.shield);
        let node = Node::start(setup, desk, clipboard, on_change)?;
        _ = hooks.handle.set(node.handle().clone());
        Ok(Share {
            node,
            _hooks: hooks,
        })
    }

    pub fn node(&self) -> &Node {
        &self.node
    }
}

/// Windows slows down a program whose windows are all hidden, and with it the pointer of the whole PC.
fn stay_fast_when_hidden() {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        // Neither of them, whatever Windows would choose.
        StateMask: 0,
    };
    let size = size_of_val(&state) as u32;
    let state = (&raw const state).cast();
    // Without it the pointer may stutter while the window is closed, and nothing else.
    _ = unsafe { SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, state, size) };
}

fn read(screens: &Shared) -> Screens {
    screens
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

fn all_screens() -> Screens {
    unsafe extern "system" fn add(_: HMONITOR, _: HDC, rect: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: Windows calls this only during the call below, with what is given there.
        let (rect, list) = unsafe { (*rect, &mut *(list.0 as *mut Vec<Screen>)) };
        list.push(Screen {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        });
        true.into()
    }
    let mut list: Vec<Screen> = Vec::new();
    let to = LPARAM(&raw mut list as isize);
    _ = unsafe { EnumDisplayMonitors(None, None, Some(add), to) };
    Screens(list)
}

fn pointer() -> Option<Point> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some((point.x, point.y))
}

/// Whether the program in front has more rights than this one, because it was opened as administrator. Windows
/// then drops what comes from here, the movements of the mouse as well, and says that all went well.
pub fn is_front_out_of_reach() -> bool {
    static MINE: OnceLock<u32> = OnceLock::new();
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process)) };
    if process == 0 {
        return false;
    }
    let look = |process| unsafe {
        // SAFETY: the handle is new, and nobody else closes it.
        let process = Owned::new(OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            process,
        )?);
        level(*process)
    };
    match look(process) {
        Ok(theirs) => {
            let mine = MINE.get_or_init(|| level(unsafe { GetCurrentProcess() }).unwrap_or(0));
            *mine != 0 && theirs > *mine
        }
        // Only those above are kept from being looked at. Others may just have ended.
        Err(e) => e.code() == E_ACCESSDENIED,
    }
}

/// How far Windows trusts a program. Those further down cannot send it anything.
fn level(process: HANDLE) -> windows::core::Result<u32> {
    // The label is followed by the name that it points to.
    let mut room = [0_u64; 16];
    let mut size = size_of_val(&room) as u32;
    let to = Some(room.as_mut_ptr().cast());
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        // SAFETY: as above.
        let token = Owned::new(token);
        GetTokenInformation(*token, TokenIntegrityLevel, to, size, &mut size)?;
        // SAFETY: Windows has filled it with one of these.
        let name = (*room.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = u32::from(*GetSidSubAuthorityCount(name)).saturating_sub(1);
        Ok(*GetSidSubAuthority(name, last))
    }
}

// ---- What the user does ----

/// A window that Windows can be told of by any thread.
#[derive(Clone, Copy)]
struct Window(HWND);

// SAFETY: it is only a number, and the functions it is used with may be called by any thread.
unsafe impl Send for Window {}

struct Hooks {
    shield: Window,
    screens: Shared,
    handle: Arc<OnceLock<Handle>>,
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

/// Of the thread with the hooks.
struct Context {
    screens: Shared,
    handle: Arc<OnceLock<Handle>>,
    /// Where the pointer was after the last movement that Windows saw.
    last: Point,
}

thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
}

impl Hooks {
    fn start() -> io::Result<Hooks> {
        let screens = Shared::default();
        let handle = Arc::new(OnceLock::new());
        let context = Context {
            screens: screens.clone(),
            handle: handle.clone(),
            last: (0, 0),
        };
        let (ready, started) = mpsc::channel();
        let thread = thread::spawn(move || watch(context, &ready));
        let started = started.recv().map_err(io::Error::other)?;
        let (shield, thread_id) = started.map_err(io::Error::other)?;
        Ok(Hooks {
            shield,
            screens,
            handle,
            thread: Some(thread),
            thread_id,
        })
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            _ = thread.join();
        }
    }
}

fn watch(context: Context, ready: &Sender<windows::core::Result<(Window, u32)>>) {
    let start = || unsafe {
        // Otherwise Windows gives places as they would be without scaling.
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // The pointer of the whole PC waits for this thread.
        _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let module: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_window),
            hInstance: module,
            lpszClassName: w!("MultiDeskShield"),
            ..Default::default()
        };
        // It is there already if the user has switched this on before.
        RegisterClassW(&class);
        let shield = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.lpszClassName,
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            SHIELD,
            SHIELD,
            None,
            None,
            Some(module),
            None,
        )?;
        // Nobody sees it, but it still gets the pointer.
        SetLayeredWindowAttributes(shield, COLORREF(0), 1, LWA_ALPHA)?;
        SetTimer(Some(shield), 1, CHECK_EVERY, None);
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), Some(module), 0)?;
        let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), Some(module), 0);
        let keyboard = keyboard.inspect_err(|_| _ = UnhookWindowsHookEx(mouse))?;
        windows::core::Result::Ok((shield, mouse, keyboard))
    };
    CONTEXT.set(Some(context));
    look_at_screens();
    let (shield, mouse, keyboard) = match start() {
        Ok(started) => started,
        Err(e) => {
            _ = ready.send(Err(e));
            return;
        }
    };
    _ = ready.send(Ok((Window(shield), unsafe { GetCurrentThreadId() })));
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        unsafe { DispatchMessageW(&message) };
    }
    unsafe {
        _ = UnhookWindowsHookEx(mouse);
        _ = UnhookWindowsHookEx(keyboard);
        _ = DestroyWindow(shield);
    }
    CONTEXT.set(None);
}

fn with_context<T>(work: impl FnOnce(&mut Context) -> T) -> Option<T> {
    CONTEXT.with(|context| context.try_borrow_mut().ok()?.as_mut().map(work))
}

fn look_at_screens() {
    let screens = all_screens();
    with_context(|context| {
        if read(&context.screens) != screens {
            *context
                .screens
                .write()
                .unwrap_or_else(PoisonError::into_inner) = screens;
        }
    });
}

extern "system" fn on_window(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_SETCURSOR => {
            unsafe { SetCursor(None) };
            return LRESULT(1);
        }
        WM_DISPLAYCHANGE => look_at_screens(),
        WM_TIMER => {
            look_at_screens();
            if !is_at_desktop() {
                with_context(|context| context.handle.get().map(|handle| handle.with(Steer::lost)));
            } else if is_taken(window) {
                with_context(|context| {
                    (context.handle.get()).map(|handle| handle.with(Steer::taken_here))
                });
            }
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// Whether the pointer has left the window that hides it, without the hooks having seen that: a program in
/// front that was opened as administrator has it.
fn is_taken(shield: HWND) -> bool {
    let is_away = with_context(|context| {
        let handle = context.handle.get()?;
        Some(handle.with(|steer| steer.there().is_some()))
    });
    if is_away.flatten() != Some(true) || !unsafe { IsWindowVisible(shield) }.as_bool() {
        return false;
    }
    let (at, (x, y)) = (pointer(), centre());
    let is_out = |(left, top): Point| left.abs_diff(x).max(top.abs_diff(y)) > SHIELD as u32 / 2;
    at.is_some_and(is_out) && is_front_out_of_reach()
}

/// Not at the lock screen, nor asked by Windows whether a program may change the PC.
fn is_at_desktop() -> bool {
    let access = DESKTOP_READOBJECTS;
    let Ok(desktop) = (unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, access) }) else {
        return false;
    };
    let mut name = [0u16; 64];
    let size = size_of_val(&name) as u32;
    let (to, handle) = (Some(name.as_mut_ptr().cast()), HANDLE(desktop.0));
    let got = unsafe { GetUserObjectInformationW(handle, UOI_NAME, to, size, None) };
    _ = unsafe { CloseDesktop(desktop) };
    let name = name.split(|unit| *unit == 0).next().unwrap_or_default();
    got.is_ok() && String::from_utf16_lossy(name).eq_ignore_ascii_case("default")
}

fn high_word(data: u32) -> i16 {
    (data >> 16) as i16
}

/// Whether the pointer is on another PC, and Windows is not to see this.
fn mouse_goes_elsewhere(message: u32, info: &MSLLHOOKSTRUCT) -> bool {
    let to = (info.pt.x, info.pt.y);
    let goes = with_context(|context| {
        if info.dwExtraInfo == MARK {
            if message == WM_MOUSEMOVE {
                context.last = read(&context.screens).go(context.last, to).0;
            }
            return false;
        }
        let Some(handle) = context.handle.get() else {
            return false;
        };
        let side_button = || if high_word(info.mouseData) == 1 { 3 } else { 4 };
        let button = |button, down| handle.with(|steer| steer.button(button, down));
        match message {
            WM_MOUSEMOVE => {
                let from = pointer().unwrap_or(context.last);
                let (at, pushed) = read(&context.screens).go(from, to);
                let pushed = pushed.filter(|_| !is_confined(&context.screens));
                let (dx, dy) = nearer(to, from, context.last);
                let goes = handle.with(|steer| steer.moved(dx, dy, pushed));
                if !goes {
                    context.last = at;
                }
                goes
            }
            WM_LBUTTONDOWN => button(0, true),
            WM_LBUTTONUP => button(0, false),
            WM_RBUTTONDOWN => button(1, true),
            WM_RBUTTONUP => button(1, false),
            WM_MBUTTONDOWN => button(2, true),
            WM_MBUTTONUP => button(2, false),
            WM_XBUTTONDOWN => button(side_button(), true),
            WM_XBUTTONUP => button(side_button(), false),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let delta = high_word(info.mouseData);
                handle.with(|steer| steer.wheel(message == WM_MOUSEHWHEEL, delta))
            }
            _ => false,
        }
    });
    goes.unwrap_or(false)
}

/// The movement to `to`. Another thread may have just put the pointer elsewhere, and Windows worked `to`
/// out before that: then only one of both places it may have come from makes sense, the nearer one.
fn nearer(to: Point, a: Point, b: Point) -> Point {
    let from = |from: Point| (to.0 - from.0, to.1 - from.1);
    let length = |(x, y): Point| i64::from(x).pow(2) + i64::from(y).pow(2);
    if length(from(b)) < length(from(a)) {
        from(b)
    } else {
        from(a)
    }
}

/// Games keep the pointer in their window.
fn is_confined(screens: &Shared) -> bool {
    let mut area = RECT::default();
    if unsafe { GetClipCursor(&mut area) }.is_err() {
        return false;
    }
    read(screens).bounds().is_some_and(|all| {
        area.left > all.left
            || area.top > all.top
            || area.right < all.right
            || area.bottom < all.bottom
    })
}

fn key_goes_elsewhere(info: &KBDLLHOOKSTRUCT) -> bool {
    // A letter that a program types, which is on no key.
    const PACKET: u32 = 0xe7;
    if info.dwExtraInfo == MARK || info.vkCode == PACKET {
        return false;
    }
    let goes = with_context(|context| {
        let handle = context.handle.get()?;
        // Windows makes up some presses, such as Control for AltGr. The other PC does that as well.
        if info.scanCode > 0xff {
            return Some(handle.with(|steer| steer.there().is_some()));
        }
        let key = Key {
            vk: info.vkCode as u16,
            scan: info.scanCode as u16,
            extended: info.flags.contains(LLKHF_EXTENDED),
        };
        let down = !info.flags.contains(LLKHF_UP);
        Some(handle.with(|steer| steer.key(key, down)))
    });
    goes.flatten().unwrap_or(false)
}

unsafe extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: with this code, Windows gives one of these.
    if code == HC_ACTION as i32
        && mouse_goes_elsewhere(w.0 as u32, unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) })
    {
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

unsafe extern "system" fn on_key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: with this code, Windows gives one of these.
    if code == HC_ACTION as i32 && key_goes_elsewhere(unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) })
    {
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

// ---- What another PC does ----

struct WinDesk {
    shield: Window,
    screens: Shared,
    /// How they were before a guest came to this PC, which has no mouse.
    mouse_keys: Option<MOUSEKEYS>,
    track: Track,
}

/// Whether the pointer goes where it is put.
#[derive(Default)]
struct Track {
    /// Where it was before the last movement, and where that led.
    last: Option<(Point, Point)>,
    /// Since when it does not follow.
    stays: Option<Instant>,
}

impl Track {
    /// It is at `from` and goes to `to`.
    fn goes(&mut self, from: Point, to: Point, now: Instant) {
        if let Some((before, there)) = self.last.filter(|(before, there)| before != there) {
            self.stays = if from == before && from != there {
                self.stays.or(Some(now))
            } else {
                None
            };
        }
        self.last = Some((from, to));
    }

    fn is_stuck(&self, now: Instant) -> bool {
        self.stays
            .is_some_and(|since| now.duration_since(since) >= FOLLOWS_WITHIN)
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS, (dx, dy): Point, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: MARK,
            },
        },
    }
}

fn send(input: INPUT) {
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

/// Windows counts from 0 to 65536 over all screens, and rounds down.
fn on_scale(at: i32, start: i32, end: i32) -> i32 {
    let length = i64::from(end - start).max(1);
    ((i64::from(at - start) * 65_536 + length - 1) / length) as i32
}

impl WinDesk {
    fn put(&self, (x, y): Point) {
        let Some(all) = read(&self.screens).bounds() else {
            return;
        };
        let place = (
            on_scale(x, all.left, all.right),
            on_scale(y, all.top, all.bottom),
        );
        let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        send(mouse(flags, place, 0));
    }

    fn enter(&self, edge: Edge) {
        if let Some(point) = read(&self.screens).enter(edge) {
            self.put(point);
        }
    }
}

fn centre() -> Point {
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    (width / 2, height / 2)
}

impl Desk for WinDesk {
    fn hide(&mut self) {
        let (x, y) = centre();
        let (left, top) = (x - SHIELD / 2, y - SHIELD / 2);
        let (window, flags) = (self.shield.0, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let on_top = Some(HWND_TOPMOST);
        _ = unsafe { SetWindowPos(window, on_top, left, top, SHIELD, SHIELD, flags) };
        self.put((x, y));
    }

    fn show(&mut self, edge: Option<Edge>) {
        _ = unsafe { ShowWindow(self.shield.0, SW_HIDE) };
        match edge {
            Some(edge) => self.enter(edge),
            // A movement, so that what is below the pointer shows it again.
            None => self.put(centre()),
        }
    }

    fn welcome(&mut self, edge: Edge) {
        // Without a mouse Windows draws no pointer, unless the keypad may move it.
        if self.mouse_keys.is_none() && unsafe { GetSystemMetrics(SM_MOUSEPRESENT) } == 0 {
            let mut old = MOUSEKEYS {
                cbSize: size_of::<MOUSEKEYS>() as u32,
                ..Default::default()
            };
            let to = Some((&raw mut old).cast());
            let flags = Default::default();
            if unsafe { SystemParametersInfoW(SPI_GETMOUSEKEYS, old.cbSize, to, flags) }.is_ok() {
                let mut on = old;
                on.dwFlags |= MOUSE_KEYS_ON;
                set_mouse_keys(on);
                self.mouse_keys = Some(old);
            }
        }
        self.track = Track::default();
        let before = pointer();
        if let (Some(before), Some(to)) = (before, read(&self.screens).enter(edge)) {
            self.track.goes(before, to, Instant::now());
        }
        self.enter(edge);
    }

    fn farewell(&mut self) {
        if let Some(old) = self.mouse_keys.take() {
            set_mouse_keys(old);
        }
    }

    fn step(&mut self, dx: i32, dy: i32) -> Option<Edge> {
        let from = pointer()?;
        let to = (from.0.saturating_add(dx), from.1.saturating_add(dy));
        let (at, edge) = read(&self.screens).go(from, to);
        self.track.goes(from, at, Instant::now());
        self.put(at);
        edge.filter(|_| !is_confined(&self.screens))
    }

    /// Games put the pointer back as well, but have no more rights than this program.
    fn keeps_pointer(&mut self) -> bool {
        self.track.is_stuck(Instant::now()) && is_front_out_of_reach()
    }

    fn keeps_keys(&mut self) -> bool {
        is_front_out_of_reach()
    }

    fn button(&mut self, button: u8, down: bool) {
        // What arrives is what the button means, and Windows swaps them once more here.
        let is_swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
        let button = match button {
            0 if is_swapped => 1,
            1 if is_swapped => 0,
            button => button,
        };
        let (on, off, data) = match button {
            0 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            1 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            button => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, i32::from(button) - 2),
        };
        send(mouse(if down { on } else { off }, (0, 0), data));
    }

    fn wheel(&mut self, sideways: bool, delta: i16) {
        let flags = if sideways {
            MOUSEEVENTF_HWHEEL
        } else {
            MOUSEEVENTF_WHEEL
        };
        send(mouse(flags, (0, 0), delta.into()));
    }

    fn press(&mut self, key: Key, down: bool) {
        send(press(key, down));
    }
}

impl Drop for WinDesk {
    fn drop(&mut self) {
        self.farewell();
    }
}

fn set_mouse_keys(mut keys: MOUSEKEYS) {
    let from = Some((&raw mut keys).cast());
    let flags = Default::default();
    _ = unsafe { SystemParametersInfoW(SPI_SETMOUSEKEYS, keys.cbSize, from, flags) };
}

fn press(key: Key, down: bool) -> INPUT {
    // Break, Pause, Print and Num Lock: their place alone does not say which one it is.
    const BY_NAME: [u16; 4] = [0x03, 0x13, 0x2c, 0x90];
    let mut flags = Default::default();
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    if key.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let by_place = key.scan != 0 && !BY_NAME.contains(&key.vk);
    if by_place {
        flags |= KEYEVENTF_SCANCODE;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(if by_place { 0 } else { key.vk }),
                wScan: key.scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: MARK,
            },
        },
    }
}

// ---- What was copied ----

struct WinClipboard(Window);

struct Opened;

impl Drop for Opened {
    fn drop(&mut self) {
        _ = unsafe { CloseClipboard() };
    }
}

const TEXT: u32 = 13;

/// Another program may have it for a moment.
fn open_clipboard(window: Window) -> Option<Opened> {
    for _ in 0..10 {
        if unsafe { OpenClipboard(Some(window.0)) }.is_ok() {
            return Some(Opened);
        }
        thread::sleep(Duration::from_millis(20));
    }
    None
}

/// Programs that keep passwords mark what they copy. That stays on this PC.
fn is_private() -> bool {
    let has = |name| {
        let format = unsafe { RegisterClipboardFormatW(name) };
        format != 0 && unsafe { IsClipboardFormatAvailable(format) }.is_ok()
    };
    if has(w!("ExcludeClipboardContentFromMonitorProcessing")) || has(w!("Clipboard Viewer Ignore"))
    {
        return true;
    }
    let format = unsafe { RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")) };
    let may = from_clipboard(format, |bytes| bytes.iter().any(|byte| *byte != 0));
    may == Some(false)
}

/// The clipboard has to be open.
fn from_clipboard<T>(format: u32, work: impl FnOnce(&[u8]) -> T) -> Option<T> {
    unsafe { IsClipboardFormatAvailable(format) }.ok()?;
    let memory = HGLOBAL(unsafe { GetClipboardData(format) }.ok()?.0);
    let start = unsafe { GlobalLock(memory) };
    if start.is_null() {
        return None;
    }
    // SAFETY: it is that long, and stays where it is until it is unlocked.
    let bytes = unsafe { std::slice::from_raw_parts(start.cast::<u8>(), GlobalSize(memory)) };
    let result = work(bytes);
    _ = unsafe { GlobalUnlock(memory) };
    Some(result)
}

impl Clipboard for WinClipboard {
    fn copied(&mut self) -> Option<(u32, String)> {
        let _opened = open_clipboard(self.0)?;
        if is_private() {
            return None;
        }
        let number = unsafe { GetClipboardSequenceNumber() };
        let text = from_clipboard(TEXT, |bytes| {
            let units = bytes
                .as_chunks()
                .0
                .iter()
                .map(|unit| u16::from_ne_bytes(*unit));
            let units: Vec<_> = units.take_while(|unit| *unit != 0).collect();
            String::from_utf16_lossy(&units)
        })?;
        Some((number, text))
    }

    fn take(&mut self, text: &str) -> Option<u32> {
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let opened = open_clipboard(self.0)?;
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2).ok()?;
            let start = GlobalLock(memory);
            if start.is_null() {
                return None;
            }
            // SAFETY: it was allocated with this length.
            start
                .cast::<u16>()
                .copy_from_nonoverlapping(units.as_ptr(), units.len());
            _ = GlobalUnlock(memory);
            EmptyClipboard().ok()?;
            // Now it belongs to Windows.
            SetClipboardData(TEXT, Some(HANDLE(memory.0))).ok()?;
        }
        drop(opened);
        Some(unsafe { GetClipboardSequenceNumber() })
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    use super::*;
    use crate::node::tests::{Did, fake, setup, wait_until};
    use crate::wire::Side;

    #[test]
    fn a_place_survives_the_scale_of_windows() {
        for (start, end) in [(0, 1920), (-2560, 1920), (0, 7680), (-1, 1366)] {
            for at in start..end {
                let scaled = i64::from(on_scale(at, start, end));
                let back = start + (scaled * i64::from(end - start) / 65_536) as i32;
                assert_eq!(back, at);
            }
        }
    }

    #[test]
    fn keys_are_pressed_by_their_place() {
        let of = |vk, scan, extended, down| {
            let key = Key { vk, scan, extended };
            let input = press(key, down);
            // SAFETY: it is one of a keyboard.
            unsafe { input.Anonymous.ki }
        };
        let x = of(0x58, 0x2d, false, true);
        assert_eq!((x.wVk.0, x.wScan, x.dwFlags), (0, 0x2d, KEYEVENTF_SCANCODE));
        let right = of(0x27, 0x4d, true, false);
        let flags = KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP;
        assert_eq!(right.dwFlags, flags);
        assert_eq!(of(0x13, 0x45, false, true).wVk.0, 0x13);
        assert_eq!(of(0xb3, 0, true, true).wVk.0, 0xb3);
        assert_eq!(x.dwExtraInfo, MARK);
    }

    #[test]
    fn a_jump_of_the_pointer_is_no_movement() {
        assert_eq!(nearer((1922, 500), (960, 540), (1919, 500)), (3, 0));
        assert_eq!(nearer((963, 540), (960, 540), (1919, 500)), (3, 0));
    }

    #[test]
    fn a_pointer_that_does_not_follow_is_noticed() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut track = Track::default();
        // It comes in, and stays where it was.
        track.goes((900, 500), (2, 500), at(0));
        track.goes((900, 500), (905, 500), at(8));
        assert!(!track.is_stuck(at(100)));
        track.goes((900, 500), (904, 500), at(200));
        assert!(track.is_stuck(at(200)));
        // The program in front was closed.
        track.goes((904, 500), (910, 500), at(210));
        assert!(!track.is_stuck(at(900)));
        // Against the edge it stays because there is nothing behind it.
        for ms in [1000, 1100, 1200, 1300] {
            track.goes((1919, 500), (1919, 500), at(ms));
        }
        assert!(!track.is_stuck(at(1300)));
    }

    #[test]
    fn windows_says_how_far_it_trusts_a_program() {
        const MEDIUM: u32 = 0x2000;
        let mine = level(unsafe { GetCurrentProcess() }).unwrap();
        assert!(mine >= MEDIUM, "{mine:#x}");
    }

    #[test]
    fn the_screens_of_this_pc_are_found() {
        let screens = all_screens();
        for screen in &screens.0 {
            assert!(screen.left < screen.right && screen.top < screen.bottom);
        }
    }

    /// Moves the pointer of this PC for about a second, so it runs only if asked for, and only if nobody
    /// has touched the PC for a minute.
    #[test]
    #[ignore = "moves the pointer"]
    fn the_real_pointer_goes_over_and_comes_back() {
        let mut last = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        assert!(unsafe { GetLastInputInfo(&mut last) }.as_bool());
        let idle = unsafe { GetTickCount() }.wrapping_sub(last.dwTime);
        assert!(idle > 60_000, "somebody uses this PC, idle for {idle} ms");
        assert!(is_at_desktop(), "the PC is locked");
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let before = pointer().unwrap();

        let key = crate::key::Key::random().unwrap();
        let mut ours = setup(1, &key, None);
        // Nothing of the user's leaves the clipboard, and nothing comes into it.
        ours.shares_text = false;
        let share = Share::start(ours, || {}).unwrap();
        let (other, seen) = fake(setup(2, &key, Some(share.node().port())), None);
        let view = || share.node().view();
        wait_until("they agree", || {
            let ours = view();
            ours.layout.cells.len() == 2 && ours.layout == other.view().layout
        });
        let (me, it) = (view().me, other.view().me);
        share.node().handle().with(|steer| steer.put(it, (120, 0)));
        assert_eq!(view().layout.next(me, Side::Right, |_| true), Some(it));

        // As a mouse does it, without the mark.
        let push = |dx| {
            let mut input = mouse(MOUSEEVENTF_MOVE, (dx, 0), 0);
            input.Anonymous.mi.dwExtraInfo = 0;
            send(input);
        };
        let all = all_screens().bounds().unwrap();
        for _ in 0..(all.right - all.left) / 20 + 50 {
            if view().there.is_some() {
                break;
            }
            push(60);
            thread::sleep(Duration::from_millis(2));
        }
        let crossed = view().there == Some(it);
        wait_until("the other one sees it", || other.view().guest == Some(me));
        thread::sleep(Duration::from_millis(100));
        let parked = pointer();
        // F24, which no program uses.
        for down in [true, false] {
            let mut input = press(
                Key {
                    vk: 0x87,
                    scan: 0,
                    extended: false,
                },
                down,
            );
            input.Anonymous.ki.dwExtraInfo = 0;
            send(input);
        }
        push(40);
        push(40);
        thread::sleep(Duration::from_millis(100));
        let still = pointer();
        for _ in 0..50 {
            push(-60);
            thread::sleep(Duration::from_millis(2));
            if view().there.is_none() {
                break;
            }
        }
        thread::sleep(Duration::from_millis(100));
        let (is_back, at) = (view().there.is_none(), pointer().unwrap());
        drop(share);
        send_back(before);

        assert!(crossed && is_back);
        assert_eq!(parked, Some(centre()));
        assert_eq!(
            still, parked,
            "Windows does not see what goes to the other PC"
        );
        assert!(
            at.0 > all.right - 200,
            "it comes back where it left: {at:?}"
        );
        let seen: Vec<_> = seen.try_iter().collect();
        assert!(matches!(seen[0], Did::Welcome((2, _))), "{seen:?}");
        assert!(seen.contains(&Did::Press(0x87, true)) && seen.contains(&Did::Press(0x87, false)));
        let farthest = seen.iter().filter_map(|did| match did {
            Did::At((x, _)) => Some(*x),
            _ => None,
        });
        assert!(farthest.max() > Some(50), "{seen:?}");
    }

    fn send_back(to: Point) {
        let desk = WinDesk {
            shield: Window(HWND::default()),
            screens: Arc::new(RwLock::new(all_screens())),
            mouse_keys: None,
            track: Track::default(),
        };
        desk.put(to);
    }
}
