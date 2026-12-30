//! A screen that nobody sees, for `linux-wallpaperengine` to draw on while it
//! takes a picture.
//!
//! This is a Wayland compositor with just enough in it for that one program. It
//! never looks at what was drawn, and only keeps asking for the next frame. On
//! the real screen this would show, and not work at all below other windows.

use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wayland_protocols::wp::linux_dmabuf::zv1::{client as dmabuf_client, server as dmabuf};
use wayland_protocols_wlr::layer_shell::v1::server as layer_shell;
use wayland_server::protocol::{
    wl_buffer::WlBuffer,
    wl_callback::WlCallback,
    wl_compositor::{self, WlCompositor},
    wl_output::{self, WlOutput},
    wl_region::WlRegion,
    wl_shm::{self, WlShm},
    wl_shm_pool::{self, WlShmPool},
    wl_surface::{self, WlSurface},
};
use wayland_server::{
    backend::ClientData, Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch,
    ListeningSocket, New, Resource,
};

use dmabuf::zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1};
use dmabuf::zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1};
use dmabuf::zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1};
use layer_shell::zwlr_layer_shell_v1::{self, ZwlrLayerShellV1};
use layer_shell::zwlr_layer_surface_v1::ZwlrLayerSurfaceV1;

/// The name of the only output.
pub const OUTPUT: &str = "walltone";

/// Exists until it is dropped.
pub struct Stage {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stage {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let size = (i32::try_from(width), i32::try_from(height));
        let (Ok(width), Ok(height)) = size else { return Err("The screen is too large.".into()) };
        let graphics = Graphics::of_the_desktop()?;
        let folder = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set.")?;
        let socket = Path::new(&folder).join(format!("walltone-stage-{}", std::process::id()));
        // From a program with the same number that has crashed.
        let _ = std::fs::remove_file(&socket);
        let listener = ListeningSocket::bind_absolute(socket.clone()).map_err(|e| e.to_string())?;
        let display = Display::<State>::new().map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let state = State { size: (width, height), graphics, waiting: Vec::new() };
        let thread = std::thread::spawn({
            let stop = Arc::clone(&stop);
            move || run(display, &listener, state, &stop)
        });
        Ok(Self { socket, stop, thread: Some(thread) })
    }

    /// What `WAYLAND_DISPLAY` has to be to get here.
    pub fn socket(&self) -> &Path {
        &self.socket
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

struct State {
    size: (i32, i32),
    graphics: Graphics,
    /// Told when to draw the next frame.
    waiting: Vec<WlCallback>,
}

fn run(
    mut display: Display<State>,
    listener: &ListeningSocket,
    mut state: State,
    stop: &AtomicBool,
) {
    struct Nothing;
    impl ClientData for Nothing {}

    let handle = display.handle();
    handle.create_global::<State, WlCompositor, ()>(4, ());
    handle.create_global::<State, WlShm, ()>(1, ());
    handle.create_global::<State, WlOutput, ()>(4, ());
    handle.create_global::<State, ZwlrLayerShellV1, ()>(1, ());
    handle.create_global::<State, ZwpLinuxDmabufV1, ()>(4, ());
    let started = Instant::now();
    let mut next_frame = started;
    while !stop.load(Ordering::Relaxed) {
        while let Ok(Some(stream)) = listener.accept() {
            let _ = display.handle().insert_client(stream, Arc::new(Nothing));
        }
        let _ = display.dispatch_clients(&mut state);
        if Instant::now() >= next_frame {
            next_frame = Instant::now() + Duration::from_millis(16);
            let time = u32::try_from(started.elapsed().as_millis()).unwrap_or(0);
            state.waiting.drain(..).for_each(|callback| callback.done(time));
        }
        let _ = display.flush_clients();
        // This only runs for a few seconds, which makes waiting for all of the
        // sockets at once not worth it.
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Interfaces that only have to exist.
macro_rules! ignore {
    ($($interface:ty: $data:ty),+ $(,)?) => {$(
        impl Dispatch<$interface, $data> for State {
            fn request(
                _: &mut Self,
                _: &Client,
                _: &$interface,
                _: <$interface as Resource>::Request,
                _: &$data,
                _: &DisplayHandle,
                _: &mut DataInit<'_, Self>,
            ) {
            }
        }
    )+};
}

ignore!(
    WlRegion: (),
    WlCallback: (),
    WlBuffer: (),
    WlOutput: (),
    ZwlrLayerSurfaceV1: (),
    ZwpLinuxDmabufFeedbackV1: (),
);

/// Interfaces that have nothing to say when they are found.
macro_rules! silent_global {
    ($($interface:ty),+ $(,)?) => {$(
        impl GlobalDispatch<$interface, ()> for State {
            fn bind(
                _: &mut Self,
                _: &DisplayHandle,
                _: &Client,
                resource: New<$interface>,
                (): &(),
                init: &mut DataInit<'_, Self>,
            ) {
                init.init(resource, ());
            }
        }
    )+};
}

silent_global!(WlCompositor, ZwlrLayerShellV1, ZwpLinuxDmabufV1);

impl GlobalDispatch<WlShm, ()> for State {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlShm>,
        (): &(),
        init: &mut DataInit<'_, Self>,
    ) {
        let shm = init.init(resource, ());
        shm.format(wl_shm::Format::Argb8888);
        shm.format(wl_shm::Format::Xrgb8888);
    }
}

impl GlobalDispatch<WlOutput, ()> for State {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlOutput>,
        (): &(),
        init: &mut DataInit<'_, Self>,
    ) {
        let output = init.init(resource, ());
        let (width, height) = state.size;
        output.geometry(
            0,
            0,
            0,
            0,
            wl_output::Subpixel::Unknown,
            "Walltone".into(),
            "Stage".into(),
            wl_output::Transform::Normal,
        );
        output.mode(wl_output::Mode::Current, width, height, 60_000);
        if output.version() >= 2 {
            output.scale(1);
        }
        if output.version() >= 4 {
            output.name(OUTPUT.into());
        }
        if output.version() >= 2 {
            output.done();
        }
    }
}

impl Dispatch<WlCompositor, ()> for State {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlCompositor,
        request: wl_compositor::Request,
        (): &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_compositor::Request::CreateSurface { id } => drop(init.init(id, Mutex::new(None))),
            wl_compositor::Request::CreateRegion { id } => drop(init.init(id, ())),
            _ => {}
        }
    }
}

/// Remembers the picture that was handed over last.
impl Dispatch<WlSurface, Mutex<Option<WlBuffer>>> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlSurface,
        request: wl_surface::Request,
        attached: &Mutex<Option<WlBuffer>>,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let Ok(mut attached) = attached.lock() else { return };
        match request {
            wl_surface::Request::Attach { buffer, .. } => *attached = buffer,
            // Nobody looks at it, so it can be used again right away.
            wl_surface::Request::Commit => {
                if let Some(buffer) = attached.take() {
                    buffer.release();
                }
            }
            wl_surface::Request::Frame { callback } => {
                state.waiting.push(init.init(callback, ()));
            }
            _ => {}
        }
    }
}

impl Dispatch<WlShm, ()> for State {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlShm,
        request: wl_shm::Request,
        (): &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let wl_shm::Request::CreatePool { id, .. } = request {
            init.init(id, ());
        }
    }
}

impl Dispatch<WlShmPool, ()> for State {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlShmPool,
        request: wl_shm_pool::Request,
        (): &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let wl_shm_pool::Request::CreateBuffer { id, .. } = request {
            init.init(id, ());
        }
    }
}

impl Dispatch<ZwlrLayerShellV1, ()> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrLayerShellV1,
        request: zwlr_layer_shell_v1::Request,
        (): &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let zwlr_layer_shell_v1::Request::GetLayerSurface { id, .. } = request {
            let side = |side: i32| u32::try_from(side).unwrap_or(1);
            init.init(id, ()).configure(1, side(state.size.0), side(state.size.1));
        }
    }
}

impl Dispatch<ZwpLinuxDmabufV1, ()> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpLinuxDmabufV1,
        request: zwp_linux_dmabuf_v1::Request,
        (): &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        use zwp_linux_dmabuf_v1::Request;
        match request {
            Request::CreateParams { params_id } => drop(init.init(params_id, ())),
            Request::GetDefaultFeedback { id } | Request::GetSurfaceFeedback { id, .. } => {
                state.graphics.describe(&init.init(id, ()));
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpLinuxBufferParamsV1, ()> for State {
    fn request(
        _: &mut Self,
        client: &Client,
        params: &ZwpLinuxBufferParamsV1,
        request: zwp_linux_buffer_params_v1::Request,
        (): &(),
        handle: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_linux_buffer_params_v1::Request::CreateImmed { buffer_id, .. } => {
                init.init(buffer_id, ());
            }
            zwp_linux_buffer_params_v1::Request::Create { .. } => {
                match client.create_resource::<WlBuffer, (), Self>(handle, 1, ()) {
                    Ok(buffer) => params.created(&buffer),
                    Err(_) => params.failed(),
                }
            }
            _ => {}
        }
    }
}

/// Which graphics card to use, and how to lay out pictures in its memory. The
/// real desktop knows, so it is asked, and what it says is repeated.
#[derive(Default)]
struct Graphics {
    device: Vec<u8>,
    table: Option<(OwnedFd, u32)>,
    tranches: Vec<Tranche>,
    unfinished: Tranche,
    done: bool,
}

#[derive(Default)]
struct Tranche {
    device: Vec<u8>,
    formats: Vec<u8>,
    flags: u32,
}

impl Graphics {
    fn of_the_desktop() -> Result<Self, String> {
        use wayland_client::{protocol::wl_registry::WlRegistry, Connection};

        let connection = Connection::connect_to_env().map_err(|e| e.to_string())?;
        let mut queue = connection.new_event_queue();
        let handle = queue.handle();
        let _: WlRegistry = connection.display().get_registry(&handle, ());
        let mut graphics = Self::default();
        // What there is, and then what it says.
        for _ in 0..2 {
            queue.roundtrip(&mut graphics).map_err(|e| e.to_string())?;
        }
        if graphics.done && graphics.table.is_some() {
            Ok(graphics)
        } else {
            Err("The desktop does not say how to use the graphics card.".into())
        }
    }

    fn describe(&self, feedback: &ZwpLinuxDmabufFeedbackV1) {
        let Some((table, size)) = &self.table else { return };
        feedback.format_table(table.as_fd(), *size);
        feedback.main_device(self.device.clone());
        for tranche in &self.tranches {
            feedback.tranche_target_device(tranche.device.clone());
            feedback.tranche_flags(zwp_linux_dmabuf_feedback_v1::TrancheFlags::from_bits_truncate(
                tranche.flags,
            ));
            feedback.tranche_formats(tranche.formats.clone());
            feedback.tranche_done();
        }
        feedback.done();
    }
}

mod desktop {
    //! The other side, where this program is the one that asks.

    use super::dmabuf_client::zwp_linux_dmabuf_feedback_v1::{Event, ZwpLinuxDmabufFeedbackV1};
    use super::dmabuf_client::zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1};
    use super::Graphics;
    use wayland_client::protocol::wl_registry::{self, WlRegistry};
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};

    impl Dispatch<WlRegistry, ()> for Graphics {
        fn event(
            _: &mut Self,
            registry: &WlRegistry,
            event: wl_registry::Event,
            (): &(),
            _: &Connection,
            handle: &QueueHandle<Self>,
        ) {
            let wl_registry::Event::Global { name, interface, version } = event else { return };
            if interface == "zwp_linux_dmabuf_v1" && version >= 4 {
                let dmabuf: ZwpLinuxDmabufV1 = registry.bind(name, 4, handle, ());
                dmabuf.get_default_feedback(handle, ());
            }
        }
    }

    impl Dispatch<ZwpLinuxDmabufV1, ()> for Graphics {
        fn event(
            _: &mut Self,
            _: &ZwpLinuxDmabufV1,
            _: zwp_linux_dmabuf_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for Graphics {
        fn event(
            graphics: &mut Self,
            _: &ZwpLinuxDmabufFeedbackV1,
            event: Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                Event::FormatTable { fd, size } => graphics.table = Some((fd, size)),
                Event::MainDevice { device } => graphics.device = device,
                Event::TrancheTargetDevice { device } => graphics.unfinished.device = device,
                Event::TrancheFormats { indices } => graphics.unfinished.formats = indices,
                Event::TrancheFlags { flags } => {
                    graphics.unfinished.flags = match flags {
                        WEnum::Value(flags) => flags.bits(),
                        WEnum::Unknown(flags) => flags,
                    };
                }
                Event::TrancheDone => {
                    let tranche = std::mem::take(&mut graphics.unfinished);
                    graphics.tranches.push(tranche);
                }
                Event::Done => graphics.done = true,
                _ => {}
            }
        }
    }
}
