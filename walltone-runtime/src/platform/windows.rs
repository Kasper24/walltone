//! Windows. The wallpaper lives inside Explorer's desktop window, between the
//! desktop picture and the icons.

use super::{Event, Platform, SurfaceInfo, Waker};
use crate::gpu::RawTarget;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};
use std::collections::HashMap;
use std::num::NonZeroIsize;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use walltone_protocol::Output;
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, ScreenToClient, DISPLAY_DEVICEW,
    HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Undocumented, but what every live wallpaper program relies on: tells
/// Explorer to split the desktop so something can go behind the icons.
const SPLIT_DESKTOP: u32 = 0x052C;

static OUTPUTS_CHANGED: AtomicBool = AtomicBool::new(false);
static EXPLORER_RESTARTED: AtomicBool = AtomicBool::new(false);

pub struct Windows {
    /// Receives broadcasts, which only reach top-level windows.
    listener: HWND,
    host: Host,
    outputs: Vec<Output>,
    windows: HashMap<String, HWND>,
    events: Vec<Event>,
}

/// Where wallpaper windows have to be put.
#[derive(Clone, Copy)]
struct Host {
    parent: HWND,
    /// The icons. Set from Windows 11 24H2 on, where they share a parent with
    /// the wallpaper, which then has to be placed directly below them.
    icons: HWND,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn from_wide(text: &[u16]) -> String {
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

impl Windows {
    pub fn connect() -> Result<Self, String> {
        unsafe {
            // Otherwise Windows scales our output, blurring it.
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let instance = GetModuleHandleW(null());
            for (name, procedure) in [
                ("WalltoneWallpaper", wallpaper_procedure as WNDPROC_FN),
                ("WalltoneListener", listener_procedure as WNDPROC_FN),
            ] {
                let name = wide(name);
                let class = WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: instance,
                    lpszClassName: name.as_ptr(),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    ..std::mem::zeroed()
                };
                if RegisterClassW(&class) == 0 {
                    return Err("could not register a window class".into());
                }
            }
            let listener = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                wide("WalltoneListener").as_ptr(),
                wide("Walltone").as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if listener.is_null() {
                return Err("could not create a window".into());
            }
            Ok(Self {
                listener,
                host: find_host()?,
                outputs: query_outputs(),
                windows: HashMap::new(),
                events: Vec::new(),
            })
        }
    }

    fn place(&self, window: HWND, output: &Output) {
        // Desktop coordinates can be negative; the parent's always start at 0.
        let mut corner = POINT { x: output.x, y: output.y };
        unsafe {
            ScreenToClient(self.host.parent, &mut corner);
            SetWindowPos(
                window,
                if self.host.icons.is_null() { HWND_BOTTOM } else { self.host.icons },
                corner.x,
                corner.y,
                output.pixel_width as i32,
                output.pixel_height as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    fn refresh_outputs(&mut self) {
        let outputs = query_outputs();
        if outputs == self.outputs {
            return;
        }
        self.outputs = outputs;
        for output in &self.outputs {
            if let Some(&window) = self.windows.get(&output.id) {
                self.place(window, output);
                self.events.push(Event::Ready(output.id.clone()));
            }
        }
        self.events.push(Event::OutputsChanged);
    }

    /// Explorer took our windows down with it.
    fn explorer_restarted(&mut self) {
        match unsafe { find_host() } {
            Ok(host) => self.host = host,
            Err(error) => crate::log!("could not find the desktop again: {error}"),
        }
        self.events.extend(self.windows.drain().map(|(id, _)| Event::Lost(id)));
    }
}

unsafe fn find_host() -> Result<Host, String> {
    let program_manager = FindWindowW(wide("Progman").as_ptr(), null());
    if program_manager.is_null() {
        return Err("Explorer is not running".into());
    }
    SendMessageTimeoutW(program_manager, SPLIT_DESKTOP, 0xD, 0x1, SMTO_NORMAL, 1000, null_mut());

    let icons_class = wide("SHELLDLL_DefView");
    let worker_class = wide("WorkerW");
    let icons = FindWindowExW(program_manager, null_mut(), icons_class.as_ptr(), null());
    let raised =
        GetWindowLongPtrW(program_manager, GWL_EXSTYLE) as u32 & WS_EX_NOREDIRECTIONBITMAP != 0;
    if raised && !icons.is_null() {
        // Windows 11 24H2 and later: everything is a child of Progman.
        return Ok(Host { parent: program_manager, icons });
    }

    // Earlier: a WorkerW holds the icons, and the one after it is ours to use.
    unsafe extern "system" fn visit(window: HWND, result: LPARAM) -> BOOL {
        let icons = FindWindowExW(window, null_mut(), wide("SHELLDLL_DefView").as_ptr(), null());
        if !icons.is_null() {
            let next = FindWindowExW(null_mut(), window, wide("WorkerW").as_ptr(), null());
            if !next.is_null() {
                *(result as *mut HWND) = next;
            }
        }
        1
    }
    let mut worker: HWND = null_mut();
    EnumWindows(Some(visit), &mut worker as *mut HWND as LPARAM);
    if worker.is_null() {
        worker = FindWindowExW(program_manager, null_mut(), worker_class.as_ptr(), null());
    }
    Ok(Host { parent: if worker.is_null() { program_manager } else { worker }, icons: null_mut() })
}

fn query_outputs() -> Vec<Output> {
    unsafe extern "system" fn visit(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        result: LPARAM,
    ) -> BOOL {
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO) == 0 {
            return 1;
        }
        let (mut dpi, mut unused) = (96, 96);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
        let mut device: DISPLAY_DEVICEW = std::mem::zeroed();
        device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        let named = EnumDisplayDevicesW(info.szDevice.as_ptr(), 0, &mut device, 0) != 0;

        let area = info.monitorInfo.rcMonitor;
        let (width, height) =
            ((area.right - area.left).max(1) as u32, (area.bottom - area.top).max(1) as u32);
        let id = from_wide(&info.szDevice).trim_start_matches(r"\\.\").to_string();
        let outputs = &mut *(result as *mut Vec<Output>);
        outputs.push(Output {
            description: if named { from_wide(&device.DeviceString) } else { id.clone() },
            id,
            x: area.left,
            y: area.top,
            width,
            height,
            scale: f64::from(dpi) / 96.0,
            pixel_width: width,
            pixel_height: height,
        });
        1
    }
    let mut outputs: Vec<Output> = Vec::new();
    unsafe {
        let result = &mut outputs as *mut Vec<Output> as LPARAM;
        EnumDisplayMonitors(null_mut(), null(), Some(visit), result);
    }
    outputs.sort_by_key(|o| (o.x, o.y));
    outputs
}

impl Platform for Windows {
    fn name(&self) -> &'static str {
        "windows"
    }

    fn outputs(&self) -> Vec<Output> {
        self.outputs.clone()
    }

    fn open(&mut self, id: &str) -> Result<(), String> {
        if self.windows.contains_key(id) {
            return Ok(());
        }
        let output = self
            .outputs
            .iter()
            .find(|output| output.id == id)
            .cloned()
            .ok_or_else(|| format!("There is no output {id}."))?;
        // Next to the icons, Explorer only shows windows of this kind.
        let layered = !self.host.icons.is_null();
        let style = if layered { WS_EX_LAYERED | WS_EX_TRANSPARENT } else { 0 };
        let window = unsafe {
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | style,
                wide("WalltoneWallpaper").as_ptr(),
                wide("Walltone").as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if window.is_null() {
                return Err("Could not create a desktop window.".into());
            }
            if layered {
                SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA);
            }
            // It has to be a child window before it can be given a parent.
            let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
            SetWindowLongPtrW(window, GWL_STYLE, ((style & !WS_POPUP) | WS_CHILD) as isize);
            if SetParent(window, self.host.parent).is_null() {
                DestroyWindow(window);
                return Err("Explorer refused the wallpaper window.".into());
            }
            window
        };
        self.place(window, &output);
        self.windows.insert(id.to_string(), window);
        self.events.push(Event::Ready(id.to_string()));
        Ok(())
    }

    fn close(&mut self, id: &str) {
        if let Some(window) = self.windows.remove(id) {
            unsafe { DestroyWindow(window) };
            if self.windows.is_empty() {
                restore_desktop_picture();
            }
        }
    }

    fn surface(&self, id: &str) -> Option<SurfaceInfo> {
        let window = NonZeroIsize::new(*self.windows.get(id)? as isize)?;
        let output = self.outputs.iter().find(|output| output.id == id)?;
        let mut handle = Win32WindowHandle::new(window);
        handle.hinstance = NonZeroIsize::new(unsafe { GetModuleHandleW(null()) } as isize);
        Some(SurfaceInfo {
            target: RawTarget {
                display: RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
                window: RawWindowHandle::Win32(handle),
            },
            width: output.pixel_width,
            height: output.pixel_height,
        })
    }

    fn is_covered(&self, _: &str) -> bool {
        let mut state = 0;
        let known = unsafe { SHQueryUserNotificationState(&mut state) } >= 0;
        known && matches!(state, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
    }

    fn waker(&self) -> Waker {
        let listener = self.listener as isize;
        Arc::new(move || unsafe {
            PostMessageW(listener as HWND, WM_NULL, 0, 0);
        })
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Result<Vec<Event>, String> {
        unsafe {
            if self.events.is_empty() {
                // Rounded up, so a deadline has really passed once we return.
                let timeout = timeout.map_or(u32::MAX, |t| {
                    t.as_micros().div_ceil(1000).min(u128::from(u32::MAX - 1)) as u32
                });
                MsgWaitForMultipleObjectsEx(0, null(), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
            let mut message: MSG = std::mem::zeroed();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if message.message == WM_QUIT {
                    return Err("Windows is shutting down".into());
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if EXPLORER_RESTARTED.swap(false, Ordering::Relaxed) {
            self.explorer_restarted();
        }
        if OUTPUTS_CHANGED.swap(false, Ordering::Relaxed) {
            self.refresh_outputs();
        }
        Ok(std::mem::take(&mut self.events))
    }

    fn shut_down(&mut self) {
        for (_, window) in self.windows.drain() {
            unsafe { DestroyWindow(window) };
        }
        restore_desktop_picture();
    }
}

/// Explorer does not repaint where our windows were until told to.
fn restore_desktop_picture() {
    unsafe {
        SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, null_mut(), SPIF_UPDATEINIFILE);
    }
}

#[allow(non_camel_case_types)]
type WNDPROC_FN = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

unsafe extern "system" fn wallpaper_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // The GPU paints everything; erasing first would flicker.
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

unsafe extern "system" fn listener_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use std::sync::OnceLock;
    static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
    let taskbar_created =
        *TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
    if message == taskbar_created {
        EXPLORER_RESTARTED.store(true, Ordering::Relaxed);
    } else if message == WM_DISPLAYCHANGE || message == WM_DPICHANGED {
        OUTPUTS_CHANGED.store(true, Ordering::Relaxed);
    }
    DefWindowProcW(window, message, wparam, lparam)
}
