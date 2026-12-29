//! X11 sessions, and Xwayland on compositors without layer-shell (GNOME).

use super::unix::WakePipe;
use super::{Event, Platform, SurfaceInfo, Waker};
use crate::gpu::RawTarget;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle, XcbDisplayHandle, XcbWindowHandle};
use rustix::fd::AsFd;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::ptr::NonNull;
use std::time::Duration;
use walltone_protocol::Output;
use x11rb::connection::Connection;
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
    EventMask, PropMode, StackMode, Window as WindowId, WindowClass,
};
use x11rb::protocol::Event as XEvent;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::xcb_ffi::XCBConnection;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_ACTIVE_WINDOW,
        _NET_SUPPORTING_WM_CHECK,
        _NET_WM_NAME,
        _NET_WM_STATE,
        _NET_WM_STATE_BELOW,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_SKIP_PAGER,
        _NET_WM_STATE_SKIP_TASKBAR,
        _NET_WM_STATE_STICKY,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        UTF8_STRING,
    }
}

pub struct X11 {
    connection: XCBConnection,
    screen: usize,
    root: WindowId,
    visual: u32,
    atoms: Atoms,
    outputs: Vec<Output>,
    windows: HashMap<String, WindowId>,
    /// Outputs hidden behind a fullscreen window.
    covered: HashSet<String>,
    active: WindowId,
    events: Vec<Event>,
    pipe: WakePipe,
}

impl X11 {
    pub fn connect() -> Result<Self, String> {
        x11rb::xcb_ffi::load_libxcb().map_err(|error| error.to_string())?;
        let (connection, screen) = XCBConnection::connect(None).map_err(|e| e.to_string())?;
        let setup = &connection.setup().roots[screen];
        let (root, visual) = (setup.root, setup.root_visual);
        let describe = |error: x11rb::errors::ReplyError| error.to_string();
        let atoms =
            Atoms::new(&connection).map_err(|e| e.to_string())?.reply().map_err(describe)?;
        let mut platform = Self {
            connection,
            screen,
            root,
            visual,
            atoms,
            outputs: Vec::new(),
            windows: HashMap::new(),
            covered: HashSet::new(),
            active: x11rb::NONE,
            events: Vec::new(),
            pipe: WakePipe::new()?,
        };
        platform.start().map_err(describe)?;
        Ok(platform)
    }

    fn start(&mut self) -> Result<(), x11rb::errors::ReplyError> {
        self.connection.randr_select_input(self.root, randr::NotifyMask::SCREEN_CHANGE)?;
        self.connection.change_window_attributes(
            self.root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        self.outputs = self.query_outputs()?;
        self.update_covered();
        self.connection.flush()?;
        Ok(())
    }

    fn query_outputs(&self) -> Result<Vec<Output>, x11rb::errors::ReplyError> {
        let monitors = self.connection.randr_get_monitors(self.root, true)?.reply()?.monitors;
        let mut outputs = Vec::with_capacity(monitors.len());
        for monitor in monitors {
            let name = self.connection.get_atom_name(monitor.name)?.reply()?.name;
            let name = String::from_utf8_lossy(&name).into_owned();
            let (width, height) = (u32::from(monitor.width), u32::from(monitor.height));
            outputs.push(Output {
                description: name.clone(),
                id: name,
                x: monitor.x.into(),
                y: monitor.y.into(),
                width,
                height,
                scale: 1.0,
                pixel_width: width,
                pixel_height: height,
            });
        }
        outputs.sort_by_key(|o| (o.x, o.y));
        Ok(outputs)
    }

    /// Mutter only keeps a window at the bottom if it manages it, while most
    /// other window managers would treat a managed one as something to tile.
    fn wants_managed_window(&self) -> bool {
        let name = || -> Option<String> {
            let get = |window, property| {
                self.connection
                    .get_property(false, window, property, AtomEnum::ANY, 0, 256)
                    .ok()?
                    .reply()
                    .ok()
            };
            let check = get(self.root, self.atoms._NET_SUPPORTING_WM_CHECK)?.value32()?.next()?;
            let name = get(check, self.atoms._NET_WM_NAME)?.value;
            Some(String::from_utf8_lossy(&name).to_lowercase())
        };
        name().is_some_and(|name| name.contains("gnome") || name.contains("mutter"))
    }

    fn create(&mut self, output: &Output) -> Result<WindowId, x11rb::errors::ReplyOrIdError> {
        let window = self.connection.generate_id()?;
        let managed = self.wants_managed_window();
        self.connection.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            self.root,
            output.x as i16,
            output.y as i16,
            output.pixel_width as u16,
            output.pixel_height as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            self.visual,
            &CreateWindowAux::new()
                .override_redirect(u32::from(!managed))
                .event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::EXPOSURE),
        )?;
        let atoms = &self.atoms;
        self.connection.change_property32(
            PropMode::REPLACE,
            window,
            atoms._NET_WM_WINDOW_TYPE,
            AtomEnum::ATOM,
            &[atoms._NET_WM_WINDOW_TYPE_DESKTOP],
        )?;
        self.connection.change_property32(
            PropMode::REPLACE,
            window,
            atoms._NET_WM_STATE,
            AtomEnum::ATOM,
            &[
                atoms._NET_WM_STATE_BELOW,
                atoms._NET_WM_STATE_STICKY,
                atoms._NET_WM_STATE_SKIP_TASKBAR,
                atoms._NET_WM_STATE_SKIP_PAGER,
            ],
        )?;
        self.connection.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"walltone",
        )?;
        self.connection.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"walltone\0walltone\0",
        )?;
        // Let clicks through to the desktop.
        self.connection.shape_rectangles(
            shape::SO::SET,
            shape::SK::INPUT,
            x11rb::protocol::xproto::ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
        )?;
        self.connection.map_window(window)?;
        self.connection.configure_window(
            window,
            &ConfigureWindowAux::new().x(output.x).y(output.y).stack_mode(StackMode::BELOW),
        )?;
        self.connection.sync()?;
        Ok(window)
    }

    fn refresh_outputs(&mut self) {
        let Ok(outputs) = self.query_outputs() else { return };
        if outputs == self.outputs {
            return;
        }
        for output in &outputs {
            if let Some(&window) = self.windows.get(&output.id) {
                let _ = self.connection.configure_window(
                    window,
                    &ConfigureWindowAux::new()
                        .x(output.x)
                        .y(output.y)
                        .width(output.pixel_width)
                        .height(output.pixel_height)
                        .stack_mode(StackMode::BELOW),
                );
                self.events.push(Event::Ready(output.id.clone()));
            }
        }
        self.outputs = outputs;
        self.events.push(Event::OutputsChanged);
    }

    /// Works out which outputs the focused window covers, if it is fullscreen.
    fn update_covered(&mut self) {
        let covered = self.find_covered().unwrap_or_default();
        if covered != self.covered {
            // Uncovered outputs have to start animating again.
            let uncovered: Vec<_> = self.covered.difference(&covered).cloned().collect();
            self.covered = covered;
            self.events.extend(uncovered.into_iter().map(Event::Frame));
        }
    }

    fn find_covered(&mut self) -> Option<HashSet<String>> {
        let get = |window, property| {
            self.connection
                .get_property(false, window, property, AtomEnum::ANY, 0, 64)
                .ok()?
                .reply()
                .ok()
        };
        let active = get(self.root, self.atoms._NET_ACTIVE_WINDOW)?.value32()?.next()?;
        if active == x11rb::NONE {
            return None;
        }
        if active != self.active {
            self.active = active;
            // It can also become fullscreen while it keeps the focus.
            self.connection
                .change_window_attributes(
                    active,
                    &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
                )
                .ok()?
                .ignore_error();
        }
        let fullscreen = get(active, self.atoms._NET_WM_STATE)?
            .value32()?
            .any(|state| state == self.atoms._NET_WM_STATE_FULLSCREEN);
        if !fullscreen {
            return None;
        }
        let size = self.connection.get_geometry(active).ok()?.reply().ok()?;
        let at =
            self.connection.translate_coordinates(active, self.root, 0, 0).ok()?.reply().ok()?;
        let (left, top) = (i32::from(at.dst_x), i32::from(at.dst_y));
        let (right, bottom) = (left + i32::from(size.width), top + i32::from(size.height));
        Some(
            self.outputs
                .iter()
                .filter(|o| {
                    left <= o.x
                        && top <= o.y
                        && right >= o.x + o.width as i32
                        && bottom >= o.y + o.height as i32
                })
                .map(|o| o.id.clone())
                .collect(),
        )
    }

    fn output_of(&self, window: WindowId) -> Option<String> {
        self.windows.iter().find(|(_, w)| **w == window).map(|(id, _)| id.clone())
    }

    fn handle(&mut self, event: XEvent) {
        match event {
            XEvent::RandrScreenChangeNotify(_) => self.refresh_outputs(),
            XEvent::PropertyNotify(event)
                if event.atom == self.atoms._NET_ACTIVE_WINDOW
                    || event.atom == self.atoms._NET_WM_STATE =>
            {
                self.update_covered();
            }
            // Without a compositor, what was behind a window is gone once that
            // window moves away. Several of these can come at once.
            XEvent::Expose(event) if event.count == 0 => {
                self.events.extend(self.output_of(event.window).map(Event::Exposed));
            }
            XEvent::DestroyNotify(event) => {
                if let Some(id) = self.output_of(event.window) {
                    self.windows.remove(&id);
                    self.events.push(Event::Lost(id));
                }
            }
            _ => {}
        }
    }
}

impl Platform for X11 {
    fn name(&self) -> &'static str {
        "x11"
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
        let window = self
            .create(&output)
            .map_err(|error| format!("Could not create a desktop window: {error}"))?;
        self.windows.insert(id.to_string(), window);
        self.events.push(Event::Ready(id.to_string()));
        Ok(())
    }

    fn close(&mut self, id: &str) {
        if let Some(window) = self.windows.remove(id) {
            let _ = self.connection.destroy_window(window);
            let _ = self.connection.flush();
        }
    }

    fn surface(&self, id: &str) -> Option<SurfaceInfo> {
        let window = NonZeroU32::new(*self.windows.get(id)?)?;
        let output = self.outputs.iter().find(|output| output.id == id)?;
        let connection = NonNull::new(self.connection.get_raw_xcb_connection())?;
        let mut handle = XcbWindowHandle::new(window);
        handle.visual_id = NonZeroU32::new(self.visual);
        Some(SurfaceInfo {
            target: RawTarget {
                display: RawDisplayHandle::Xcb(XcbDisplayHandle::new(
                    Some(connection),
                    self.screen as i32,
                )),
                window: RawWindowHandle::Xcb(handle),
            },
            width: output.pixel_width,
            height: output.pixel_height,
        })
    }

    fn is_covered(&self, id: &str) -> bool {
        self.covered.contains(id)
    }

    fn waker(&self) -> Waker {
        self.pipe.waker()
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Result<Vec<Event>, String> {
        let lost = |error: &dyn std::fmt::Display| format!("lost the X11 session: {error}");
        let mut waited = false;
        loop {
            while let Some(event) = self.connection.poll_for_event().map_err(|e| lost(&e))? {
                self.handle(event);
            }
            if waited || !self.events.is_empty() {
                return Ok(std::mem::take(&mut self.events));
            }
            self.connection.flush().map_err(|e| lost(&e))?;
            self.pipe.wait(self.connection.as_fd(), timeout)?;
            waited = true;
        }
    }
}
