//! Wayland compositors with wlr-layer-shell: Sway, Hyprland, niri, KDE, COSMIC…

use super::unix::WakePipe;
use super::{Event, Platform, SurfaceInfo, Waker};
use crate::gpu::RawTarget;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use smithay_client_toolkit::compositor::{
    CompositorHandler, CompositorState, FrameCallbackData, Region,
};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::dmabuf::{DmabufFeedback, DmabufHandler, DmabufState};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
    zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::time::Duration;
use walltone_protocol::Output;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_buffer, wl_output, wl_surface};
use wayland_client::{Connection, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};

pub struct Wayland {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
    pipe: WakePipe,
}

struct State {
    registry: RegistryState,
    outputs: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    viewporter: Option<WpViewporter>,
    fractional: Option<WpFractionalScaleManagerV1>,
    dmabuf: DmabufState,
    main_device: Option<u64>,
    windows: HashMap<String, Window>,
    events: Vec<Event>,
}

struct Window {
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    /// Logical size from the compositor, once it has sent one.
    size: Option<(u32, u32)>,
    /// In 120ths, as the protocol counts.
    scale: u32,
    /// Fallback for compositors without fractional scaling.
    integer_scale: i32,
}

impl Drop for Window {
    fn drop(&mut self) {
        // These have to go before the surface they refer to.
        if let Some(fractional) = self.fractional.take() {
            fractional.destroy();
        }
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
    }
}

impl Window {
    fn pixel_size(&self) -> Option<(u32, u32)> {
        let (width, height) = self.size?;
        let scaled = |v: u32| {
            if self.fractional.is_some() {
                // Round half up, as the protocol requires.
                ((u64::from(v) * u64::from(self.scale) + 60) / 120).max(1) as u32
            } else {
                v * self.integer_scale.max(1) as u32
            }
        };
        Some((scaled(width), scaled(height)))
    }

    fn apply_scale(&self) {
        let Some((width, height)) = self.size else { return };
        match &self.viewport {
            Some(viewport) if self.fractional.is_some() => {
                viewport.set_destination(width as i32, height as i32);
            }
            _ => self.layer.wl_surface().set_buffer_scale(self.integer_scale.max(1)),
        }
    }
}

impl Wayland {
    pub fn connect() -> Result<Self, String> {
        let connection = Connection::connect_to_env().map_err(|error| error.to_string())?;
        let (globals, mut queue) =
            registry_queue_init::<State>(&connection).map_err(|error| error.to_string())?;
        let qh = queue.handle();
        let viewporter = globals.bind(&qh, 1..=1, Unused).ok();
        let mut state = State {
            registry: RegistryState::new(&globals),
            outputs: OutputState::new(&globals, &qh),
            compositor: CompositorState::bind(&globals, &qh).map_err(|e| e.to_string())?,
            layer_shell: LayerShell::bind(&globals, &qh)
                .map_err(|_| "this compositor does not support layer-shell")?,
            // Fractional scaling only works together with a viewport.
            fractional: viewporter.as_ref().and_then(|_| globals.bind(&qh, 1..=1, Unused).ok()),
            viewporter,
            dmabuf: DmabufState::new(&globals, &qh),
            main_device: None,
            windows: HashMap::new(),
            events: Vec::new(),
        };
        let feedback = state.dmabuf.get_default_feedback(&qh).ok();
        // Twice: once for the globals, once for what they in turn describe.
        for _ in 0..2 {
            queue.roundtrip(&mut state).map_err(|error| error.to_string())?;
        }
        if let Some(feedback) = feedback {
            feedback.destroy();
        }
        state.events.clear();
        Ok(Self { connection, queue, state, pipe: WakePipe::new()? })
    }
}

impl State {
    fn describe(&self, output: &wl_output::WlOutput) -> Option<Output> {
        let info = self.outputs.info(output)?;
        let mode = info.modes.iter().find(|mode| mode.current)?;
        let (mut pixel_width, mut pixel_height) = mode.dimensions;
        if matches!(
            info.transform,
            wl_output::Transform::_90
                | wl_output::Transform::_270
                | wl_output::Transform::Flipped90
                | wl_output::Transform::Flipped270
        ) {
            std::mem::swap(&mut pixel_width, &mut pixel_height);
        }
        let scale = info.scale_factor.max(1);
        let (width, height) =
            info.logical_size.unwrap_or((pixel_width / scale, pixel_height / scale));
        let (x, y) = info.logical_position.unwrap_or(info.location);
        Some(Output {
            id: info.name.clone().unwrap_or_else(|| format!("output-{}", info.id)),
            description: format!("{} {}", info.make, info.model).trim().to_string(),
            x,
            y,
            width: width.max(1) as u32,
            height: height.max(1) as u32,
            scale: f64::from(pixel_width) / f64::from(width.max(1)),
            pixel_width: pixel_width.max(1) as u32,
            pixel_height: pixel_height.max(1) as u32,
        })
    }

    fn find(&self, id: &str) -> Option<wl_output::WlOutput> {
        self.outputs.outputs().find(|o| self.describe(o).is_some_and(|output| output.id == id))
    }

    fn id_of(&self, surface: &wl_surface::WlSurface) -> Option<String> {
        self.windows
            .iter()
            .find(|(_, window)| window.layer.wl_surface() == surface)
            .map(|(id, _)| id.clone())
    }

    fn rescaled(&mut self, id: &str) {
        if let Some(window) = self.windows.get(id) {
            if window.size.is_some() {
                window.apply_scale();
                self.events.push(Event::Ready(id.to_string()));
            }
        }
    }
}

impl Platform for Wayland {
    fn name(&self) -> &'static str {
        "wayland"
    }

    fn outputs(&self) -> Vec<Output> {
        let mut outputs: Vec<_> =
            self.state.outputs.outputs().filter_map(|o| self.state.describe(&o)).collect();
        outputs.sort_by_key(|o| (o.x, o.y));
        outputs
    }

    fn open(&mut self, id: &str) -> Result<(), String> {
        if self.state.windows.contains_key(id) {
            return Ok(());
        }
        let output = self.state.find(id).ok_or_else(|| format!("There is no output {id}."))?;
        let qh = self.queue.handle();
        let surface = self.state.compositor.create_surface(&qh);

        // An empty input region lets clicks through to the compositor, which
        // often binds something to clicking the background.
        if let Ok(region) = Region::new(&self.state.compositor) {
            surface.set_input_region(Some(region.wl_region()));
        }
        let viewport =
            self.state.viewporter.as_ref().map(|v| v.get_viewport(&surface, &qh, Unused));
        let fractional = self
            .state
            .fractional
            .as_ref()
            .map(|f| f.get_fractional_scale(&surface, &qh, FractionalScale(surface.clone())));
        let layer = self.state.layer_shell.create_layer_surface(
            &qh,
            surface,
            Layer::Background,
            Some("walltone"),
            Some(&output),
        );
        layer.set_anchor(Anchor::all());
        // Reach under panels instead of stopping at their edge.
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.commit();

        let scale = self.state.describe(&output).map_or(1.0, |o| o.scale);
        let integer_scale = self.state.outputs.info(&output).map_or(1, |info| info.scale_factor);
        let window = Window {
            layer,
            viewport,
            fractional,
            size: None,
            scale: (scale * 120.0).round() as u32,
            integer_scale,
        };
        self.state.windows.insert(id.to_string(), window);
        self.connection.flush().map_err(|error| error.to_string())
    }

    fn close(&mut self, id: &str) {
        self.state.windows.remove(id);
        let _ = self.connection.flush();
    }

    fn surface(&self, id: &str) -> Option<SurfaceInfo> {
        let window = self.state.windows.get(id)?;
        let (width, height) = window.pixel_size()?;
        let display = NonNull::new(self.connection.backend().display_ptr().cast())?;
        let surface = NonNull::new(window.layer.wl_surface().id().as_ptr().cast())?;
        Some(SurfaceInfo {
            target: RawTarget {
                display: RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display)),
                window: RawWindowHandle::Wayland(WaylandWindowHandle::new(surface)),
            },
            width,
            height,
        })
    }

    fn before_present(&mut self, id: &str) -> bool {
        let Some(window) = self.state.windows.get(id) else { return false };
        let surface = window.layer.wl_surface();
        // Compositors stop sending these for outputs that are off or covered,
        // which pauses animation there without any effort on our side.
        surface.frame(&self.queue.handle(), FrameCallbackData(surface.clone()));
        true
    }

    fn preferred_gpu(&self) -> Option<String> {
        let device = self.state.main_device?;
        let (major, minor) = (rustix::fs::major(device), rustix::fs::minor(device));
        let link = std::fs::canonicalize(format!("/sys/dev/char/{major}:{minor}/device")).ok()?;
        Some(link.file_name()?.to_str()?.to_string())
    }

    fn waker(&self) -> Waker {
        self.pipe.waker()
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Result<Vec<Event>, String> {
        let lost = |error: &dyn std::fmt::Display| format!("lost the Wayland session: {error}");
        self.queue.dispatch_pending(&mut self.state).map_err(|e| lost(&e))?;
        if self.state.events.is_empty() {
            self.connection.flush().map_err(|e| lost(&e))?;
            // `None` means more events arrived in the meantime.
            if let Some(guard) = self.queue.prepare_read() {
                if self.pipe.wait(guard.connection_fd(), timeout)? {
                    match guard.read() {
                        Ok(_) => {}
                        Err(wayland_client::backend::WaylandError::Io(error))
                            if error.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(error) => return Err(lost(&error)),
                    }
                }
            }
            self.queue.dispatch_pending(&mut self.state).map_err(|e| lost(&e))?;
        }
        Ok(std::mem::take(&mut self.state.events))
    }
}

// ---- protocol events ----------------------------------------------------

/// For objects that never send events.
struct Unused;

impl Dispatch2<WpViewporter, State> for Unused {
    fn event(
        &self,
        _: &mut State,
        _: &WpViewporter,
        _: <WpViewporter as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<WpViewport, State> for Unused {
    fn event(
        &self,
        _: &mut State,
        _: &WpViewport,
        _: <WpViewport as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<WpFractionalScaleManagerV1, State> for Unused {
    fn event(
        &self,
        _: &mut State,
        _: &WpFractionalScaleManagerV1,
        _: <WpFractionalScaleManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

struct FractionalScale(wl_surface::WlSurface);

impl Dispatch2<WpFractionalScaleV1, State> for FractionalScale {
    fn event(
        &self,
        state: &mut State,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let wp_fractional_scale_v1::Event::PreferredScale { scale } = event else { return };
        let Some(id) = state.id_of(&self.0) else { return };
        if let Some(window) = state.windows.get_mut(&id) {
            if window.scale != scale {
                window.scale = scale;
                state.rescaled(&id);
            }
        }
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        let Some(id) = self.id_of(surface) else { return };
        if let Some(window) = self.windows.get_mut(&id) {
            if window.integer_scale != factor {
                window.integer_scale = factor;
                if window.fractional.is_none() {
                    self.rescaled(&id);
                }
            }
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(id) = self.id_of(surface) {
            self.events.push(Event::Frame(id));
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(id) = self.id_of(layer.wl_surface()) {
            self.events.push(Event::Lost(id));
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(id) = self.id_of(layer.wl_surface()) else { return };
        if let Some(window) = self.windows.get_mut(&id) {
            let (width, height) = configure.new_size;
            window.size = Some((width.max(1), height.max(1)));
            window.apply_scale();
            self.events.push(Event::Ready(id));
        }
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.events.push(Event::OutputsChanged);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.events.push(Event::OutputsChanged);
    }

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.events.push(Event::OutputsChanged);
    }
}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf
    }

    fn dmabuf_feedback(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpLinuxDmabufFeedbackV1,
        feedback: DmabufFeedback,
    ) {
        self.main_device = Some(feedback.main_device());
    }

    fn created(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpLinuxBufferParamsV1,
        _: wl_buffer::WlBuffer,
    ) {
    }

    fn failed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &ZwpLinuxBufferParamsV1) {}

    fn released(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_buffer::WlBuffer) {}
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

delegate_registry!(State);
delegate_dispatch2!(State);
