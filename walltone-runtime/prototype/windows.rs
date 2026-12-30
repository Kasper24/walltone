use crate::renderer::{RasterAsset, RenderedFrame};
use std::collections::HashSet;
use std::ffi::{c_void, OsStr};
use std::iter;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::sync::OnceLock;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, EnumDisplayMonitors, GetClientRect, GetMonitorInfoW,
    StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HMONITOR,
    MONITORINFOEXW, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW,
    FindWindowW, GetWindowLongPtrW, InvalidateRect, PeekMessageW, RegisterClassW, SendMessageTimeoutW,
    SetParent, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, UpdateWindow,
    CREATESTRUCTW, GWLP_USERDATA, HMENU, MSG, PM_REMOVE, SMTO_NORMAL, SW_HIDE, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, WINDOW_EX_STYLE, WINDOW_STYLE, WM_DESTROY,
    WM_ERASEBKGND, WM_NCCREATE, WM_PAINT, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_VISIBLE,
};

const WINDOW_CLASS_NAME: &str = "WalltoneRuntimeWallpaperWindow";
const PROGMAN_SPAWN_WORKERW: u32 = 0x052C;

#[derive(Clone)]
struct WindowsMonitor {
    device_name: String,
    normalized_name: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

struct WindowState {
    frame: Option<RenderedFrame>,
}

struct WindowSurface {
    hwnd: HWND,
    device_name: String,
}

struct WindowsSession {
    host_window: HWND,
    surfaces: Vec<WindowSurface>,
}

pub struct WindowsPresenter {
    session: Option<WindowsSession>,
}

impl WindowsPresenter {
    pub fn new() -> Self {
        Self { session: None }
    }

    pub fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
        let session = self.ensure_session()?;
        session.present(frames)
    }

    pub fn clear(&mut self) {
        if let Some(mut session) = self.session.take() {
            session.clear();
        }
    }

    pub fn pump(&mut self) -> Result<(), String> {
        if let Some(session) = self.session.as_mut() {
            session.pump()?;
        }
        Ok(())
    }

    fn ensure_session(&mut self) -> Result<&mut WindowsSession, String> {
        if self.session.is_none() {
            self.session = Some(WindowsSession::new()?);
        }

        self.session
            .as_mut()
            .ok_or_else(|| "Windows presenter failed to initialize session.".to_string())
    }
}

impl Drop for WindowsPresenter {
    fn drop(&mut self) {
        self.clear();
    }
}

impl WindowsSession {
    fn new() -> Result<Self, String> {
        register_window_class()?;
        let host_window = desktop_host_window()?;
        Ok(Self {
            host_window,
            surfaces: Vec::new(),
        })
    }

    fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
        let monitors = enumerate_monitors()?;
        if monitors.is_empty() {
            return Err("Windows presenter could not discover any display monitors.".to_string());
        }

        let assignments = assign_frames_to_monitors(frames, &monitors);
        let mut active_devices = HashSet::new();

        for (monitor, frame) in assignments {
            active_devices.insert(monitor.device_name.clone());
            let surface = self.ensure_surface(&monitor)?;
            update_surface(surface, &monitor, frame)?;
        }

        self.surfaces.retain_mut(|surface| {
            if active_devices.contains(&surface.device_name) {
                true
            } else {
                unsafe {
                    ShowWindow(surface.hwnd, SW_HIDE);
                    DestroyWindow(surface.hwnd);
                }
                false
            }
        });

        self.pump()
    }

    fn clear(&mut self) {
        for surface in self.surfaces.drain(..) {
            unsafe {
                ShowWindow(surface.hwnd, SW_HIDE);
                DestroyWindow(surface.hwnd);
            }
        }
    }

    fn pump(&mut self) -> Result<(), String> {
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, HWND(0), 0, 0, PM_REMOVE).as_bool() {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        Ok(())
    }

    fn ensure_surface(&mut self, monitor: &WindowsMonitor) -> Result<&mut WindowSurface, String> {
        if let Some(index) = self
            .surfaces
            .iter()
            .position(|surface| surface.device_name == monitor.device_name)
        {
            return Ok(&mut self.surfaces[index]);
        }

        let hwnd = create_surface_window(self.host_window, monitor)?;
        self.surfaces.push(WindowSurface {
            hwnd,
            device_name: monitor.device_name.clone(),
        });
        self.surfaces
            .last_mut()
            .ok_or_else(|| "Windows presenter failed to store created surface.".to_string())
    }
}

fn assign_frames_to_monitors(
    frames: &[RenderedFrame],
    monitors: &[WindowsMonitor],
) -> Vec<(WindowsMonitor, RenderedFrame)> {
    if frames.is_empty() || monitors.is_empty() {
        return Vec::new();
    }

    let has_explicit_targets = frames.iter().any(frame_has_explicit_target);
    let mut assignments = Vec::new();
    let mut used_frame_indexes = HashSet::new();

    for monitor in monitors {
        if let Some(index) = find_best_monitor_frame_match(frames, used_frame_indexes.clone(), monitor)
        {
            used_frame_indexes.insert(index);
            assignments.push((monitor.clone(), frames[index].clone()));
        }
    }

    if has_explicit_targets {
        return assignments;
    }

    let mut next_fallback = 0usize;
    for monitor in monitors {
        if assignments
            .iter()
            .any(|(assigned_monitor, _)| assigned_monitor.device_name == monitor.device_name)
        {
            continue;
        }

        let frame = frames
            .get(next_fallback)
            .cloned()
            .unwrap_or_else(|| frames[0].clone());
        assignments.push((monitor.clone(), frame));
        next_fallback = (next_fallback + 1) % frames.len().max(1);
    }

    assignments
}

fn find_best_monitor_frame_match(
    frames: &[RenderedFrame],
    used_frame_indexes: HashSet<usize>,
    monitor: &WindowsMonitor,
) -> Option<usize> {
    for (index, frame) in frames.iter().enumerate() {
        if used_frame_indexes.contains(&index) {
            continue;
        }

        if frame_targets_monitor(frame, monitor)
        {
            return Some(index);
        }
    }

    for (index, frame) in frames.iter().enumerate() {
        if used_frame_indexes.contains(&index) {
            continue;
        }

        if frame.output_x == Some(monitor.x) && frame.output_y == Some(monitor.y) {
            return Some(index);
        }
    }

    let unique_size = frames
        .iter()
        .filter(|frame| {
            frame.output_width == Some(monitor.width as u32)
                && frame.output_height == Some(monitor.height as u32)
        })
        .count()
        == 1;

    if unique_size {
        for (index, frame) in frames.iter().enumerate() {
            if used_frame_indexes.contains(&index) {
                continue;
            }

            if frame.output_width == Some(monitor.width as u32)
                && frame.output_height == Some(monitor.height as u32)
            {
                return Some(index);
            }
        }
    }

    None
}

fn frame_targets_monitor(frame: &RenderedFrame, monitor: &WindowsMonitor) -> bool {
    output_name_matches_monitor(&frame.output_id, monitor)
        || frame
            .output_name
            .as_deref()
            .is_some_and(|name| output_name_matches_monitor(name, monitor))
}

fn output_name_matches_monitor(value: &str, monitor: &WindowsMonitor) -> bool {
    let normalized = normalize_output_name(value);
    normalized == monitor.normalized_name
        || normalized == monitor.device_name.to_ascii_uppercase()
}

fn frame_has_explicit_target(frame: &RenderedFrame) -> bool {
    frame.output_id != "default"
        || frame.output_name.is_some()
        || frame.output_x.is_some()
        || frame.output_y.is_some()
        || frame.output_width.is_some()
        || frame.output_height.is_some()
}

fn update_surface(
    surface: &WindowSurface,
    monitor: &WindowsMonitor,
    frame: RenderedFrame,
) -> Result<(), String> {
    unsafe {
        SetWindowPos(
            surface.hwnd,
            HWND(0),
            monitor.x,
            monitor.y,
            monitor.width,
            monitor.height,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOZORDER,
        );
        ShowWindow(surface.hwnd, SW_SHOW);
        set_window_state_frame(surface.hwnd, frame);
        InvalidateRect(surface.hwnd, None, BOOL(0));
        UpdateWindow(surface.hwnd);
    }

    Ok(())
}

unsafe fn set_window_state_frame(hwnd: HWND, frame: RenderedFrame) {
    if let Some(state) = window_state_mut(hwnd) {
        state.frame = Some(frame);
    }
}

fn create_surface_window(host_window: HWND, monitor: &WindowsMonitor) -> Result<HWND, String> {
    let class_name = wide_null(WINDOW_CLASS_NAME);
    let hinstance = unsafe { GetModuleHandleW(None) }
        .map_err(|error| format!("GetModuleHandleW failed: {error}"))?;
    let state = Box::new(WindowState { frame: None });
    let state_ptr = Box::into_raw(state);

    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0),
            PCWSTR(class_name.as_ptr()),
            w!(""),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_CLIPSIBLINGS.0 | WS_CLIPCHILDREN.0),
            monitor.x,
            monitor.y,
            monitor.width,
            monitor.height,
            host_window,
            HMENU(0),
            HINSTANCE(hinstance.0),
            Some(state_ptr as *const c_void),
        )
    };

    if hwnd.0 == 0 {
        unsafe {
            drop(Box::from_raw(state_ptr));
        }
        return Err(format!(
            "CreateWindowExW failed for Windows monitor {}.",
            monitor.device_name
        ));
    }

    unsafe {
        SetParent(hwnd, host_window);
    }

    Ok(hwnd)
}

fn register_window_class() -> Result<(), String> {
    static REGISTER_RESULT: OnceLock<Result<(), String>> = OnceLock::new();

    REGISTER_RESULT
        .get_or_init(|| {
            let class_name = wide_null(WINDOW_CLASS_NAME);
            let hinstance = unsafe { GetModuleHandleW(None) }
                .map_err(|error| format!("GetModuleHandleW failed: {error}"))?;

            let window_class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: HINSTANCE(hinstance.0),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };

            let atom = unsafe { RegisterClassW(&window_class) };
            if atom == 0 {
                return Err("RegisterClassW failed for the Windows wallpaper window.".to_string());
            }

            Ok(())
        })
        .clone()
}

extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_NCCREATE => {
                let create_struct = lparam.0 as *const CREATESTRUCTW;
                if create_struct.is_null() {
                    return LRESULT(0);
                }

                let state_ptr = (*create_struct).lpCreateParams as *mut WindowState;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
                LRESULT(1)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint_window(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
                if !state_ptr.is_null() {
                    drop(Box::from_raw(state_ptr));
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

unsafe fn paint_window(hwnd: HWND) {
    let mut paint = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut paint);

    if let Some(state) = window_state_mut(hwnd) {
        if let Some(frame) = state.frame.as_ref() {
            blit_raster(hdc, hwnd, &frame.raster);
        }
    }

    EndPaint(hwnd, &paint);
}

unsafe fn blit_raster(hdc: HDC, hwnd: HWND, raster: &RasterAsset) {
    let mut client_rect = RECT::default();
    GetClientRect(hwnd, &mut client_rect);
    let client_width = (client_rect.right - client_rect.left).max(1);
    let client_height = (client_rect.bottom - client_rect.top).max(1);

    let bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: raster.width as i32,
            biHeight: -(raster.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    StretchDIBits(
        hdc,
        0,
        0,
        client_width,
        client_height,
        0,
        0,
        raster.width as i32,
        raster.height as i32,
        Some(raster.data.as_ptr() as *const c_void),
        &bitmap_info,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
}

unsafe fn window_state_mut<'a>(hwnd: HWND) -> Option<&'a mut WindowState> {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
    state_ptr.as_mut()
}

fn enumerate_monitors() -> Result<Vec<WindowsMonitor>, String> {
    let mut monitors = Vec::new();

    unsafe extern "system" fn enum_monitors(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _clip_rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let monitors = &mut *(lparam.0 as *mut Vec<WindowsMonitor>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;

        if GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
            let rect = info.monitorInfo.rcMonitor;
            let device_name = utf16_trimmed(&info.szDevice);
            monitors.push(WindowsMonitor {
                normalized_name: normalize_output_name(&device_name),
                device_name,
                x: rect.left,
                y: rect.top,
                width: rect.right - rect.left,
                height: rect.bottom - rect.top,
            });
        }

        BOOL(1)
    }

    unsafe {
        EnumDisplayMonitors(
            HDC(0),
            None,
            Some(enum_monitors),
            LPARAM(&mut monitors as *mut _ as isize),
        );
    }

    Ok(monitors)
}

fn desktop_host_window() -> Result<HWND, String> {
    unsafe {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null());
        if progman.0 == 0 {
            return Err("Could not find the Windows Progman desktop window.".to_string());
        }

        let _ = SendMessageTimeoutW(
            progman,
            PROGMAN_SPAWN_WORKERW,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL,
            1000,
            None,
        );

        let mut workerw = HWND(0);
        EnumWindows(
            Some(enum_windows_find_workerw),
            LPARAM(&mut workerw as *mut _ as isize),
        );

        if workerw.0 != 0 {
            Ok(workerw)
        } else {
            Ok(progman)
        }
    }
}

unsafe extern "system" fn enum_windows_find_workerw(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let shell_view = FindWindowExW(hwnd, HWND(0), w!("SHELLDLL_DefView"), PCWSTR::null());
    if shell_view.0 != 0 {
        let workerw = FindWindowExW(HWND(0), hwnd, w!("WorkerW"), PCWSTR::null());
        if workerw.0 != 0 {
            let target = &mut *(lparam.0 as *mut HWND);
            *target = workerw;
            return BOOL(0);
        }
    }

    BOOL(1)
}

fn wide_null(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(iter::once(0))
        .collect()
}

fn utf16_trimmed(units: &[u16]) -> String {
    let end = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn normalize_output_name(value: &str) -> String {
    value
        .trim()
        .trim_start_matches(r"\\.\")
        .trim_start_matches('.')
        .trim_start_matches('\\')
        .replace('\\', "")
        .replace('/', "")
        .replace(':', "")
        .replace('-', "")
        .replace('_', "")
        .replace(' ', "")
        .to_ascii_uppercase()
}
