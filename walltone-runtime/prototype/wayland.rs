#[cfg(feature = "wayland-layer-shell")]
mod imp {
    #[cfg(feature = "wgpu-compositor")]
    use crate::compositor::{
        base_pass_uniforms, compute_layout, create_compositor_bind_group_layout,
        create_solid_texture, create_texture, create_uniform_buffer, effect_pass_uniforms,
        WGSL_COMPOSITOR_SHADER,
    };
    use crate::compositor::{compose_frame, ComposedFrame};
    use crate::renderer::RenderedFrame;
    #[cfg(feature = "wgpu-compositor")]
    use pollster::block_on;
    #[cfg(feature = "wgpu-compositor")]
    use raw_window_handle::{
        HasDisplayHandle, RawDisplayHandle, RawWindowHandle, WaylandWindowHandle,
    };
    use smithay_client_toolkit::reexports::client::protocol::wl_buffer;
    use smithay_client_toolkit::reexports::protocols::wp::linux_dmabuf::zv1::client::{
        zwp_linux_buffer_params_v1, zwp_linux_dmabuf_feedback_v1,
    };
    use smithay_client_toolkit::{
        compositor::{CompositorHandler, CompositorState},
        delegate_compositor, delegate_dmabuf, delegate_layer, delegate_output, delegate_registry,
        delegate_shm,
        dmabuf::{DmabufFeedback, DmabufHandler, DmabufState},
        output::{OutputHandler, OutputState},
        registry::{ProvidesRegistryState, RegistryState},
        registry_handlers,
        shell::{
            wlr_layer::{
                Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
                LayerSurfaceConfigure,
            },
            WaylandSurface,
        },
        shm::{slot::SlotPool, Shm, ShmHandler},
    };
    #[cfg(feature = "wgpu-compositor")]
    use std::borrow::Cow;
    #[cfg(feature = "wgpu-compositor")]
    use std::collections::HashMap;
    use std::env;
    use std::num::NonZeroU32;
    #[cfg(feature = "wgpu-compositor")]
    use std::ptr::NonNull;
    #[cfg(feature = "wgpu-compositor")]
    use wayland_client::Proxy;
    use wayland_client::{
        globals::registry_queue_init,
        protocol::{wl_output, wl_shm, wl_surface},
        Connection, QueueHandle,
    };
    #[cfg(feature = "wgpu-compositor")]
    use wgpu::{
        BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindingResource, BlendState, Color,
        ColorTargetState, ColorWrites, CommandEncoderDescriptor, CompositeAlphaMode, Device,
        DeviceDescriptor, Features, FilterMode, FragmentState, ImageCopyTexture, ImageDataLayout,
        Instance, Limits, LoadOp, MultisampleState, Operations, Origin3d,
        PipelineCompilationOptions, PipelineLayoutDescriptor, PowerPreference, PresentMode,
        PrimitiveState, Queue, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline,
        RenderPipelineDescriptor, RequestAdapterOptions, Sampler, SamplerDescriptor,
        ShaderModuleDescriptor, ShaderSource, StoreOp, SurfaceConfiguration, SurfaceError,
        TextureAspect, TextureFormat, TextureUsages, TextureViewDescriptor, VertexState,
    };

    pub struct WaylandPresenter {
        session: Option<WaylandSession>,
    }

    impl WaylandPresenter {
        pub fn new() -> Self {
            Self { session: None }
        }

        pub fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
            if frames.is_empty() {
                return Err("Wayland presenter received no frames.".to_string());
            }

            if env::var_os("WAYLAND_DISPLAY").is_none() {
                self.session = None;
                return Ok(());
            }

            let session = if let Some(session) = self.session.as_mut() {
                session
            } else {
                self.session = Some(WaylandSession::new()?);
                self.session.as_mut().expect("session just initialized")
            };

            session.present(frames)
        }

        pub fn clear(&mut self) {
            self.session = None;
        }

        pub fn pump(&mut self) -> Result<(), String> {
            let Some(session) = self.session.as_mut() else {
                return Ok(());
            };

            session.pump()
        }
    }

    struct WaylandSession {
        connection: Connection,
        event_queue: wayland_client::EventQueue<WaylandState>,
        state: WaylandState,
    }

    impl WaylandSession {
        fn new() -> Result<Self, String> {
            let connection = Connection::connect_to_env()
                .map_err(|error| format!("Failed to connect to Wayland compositor: {error}"))?;
            let (globals, event_queue) = registry_queue_init(&connection)
                .map_err(|error| format!("Failed to initialize Wayland registry: {error}"))?;
            let qh = event_queue.handle();

            let compositor =
                CompositorState::bind(&globals, &qh).map_err(|error| format!("{error}"))?;
            let layer_shell =
                LayerShell::bind(&globals, &qh).map_err(|error| format!("{error}"))?;
            let shm = Shm::bind(&globals, &qh).map_err(|error| format!("{error}"))?;

            let state = WaylandState {
                registry_state: RegistryState::new(&globals),
                output_state: OutputState::new(&globals, &qh),
                compositor_state: compositor,
                dmabuf_state: DmabufState::new(&globals, &qh),
                layer_shell,
                shm,
                outputs: Vec::new(),
                #[cfg(feature = "wgpu-compositor")]
                wgpu: WaylandWgpuContext::new().transpose()?,
                closed: false,
            };

            Ok(Self {
                connection,
                event_queue,
                state,
            })
        }

        fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
            while self.state.outputs.is_empty() && !self.state.closed {
                self.event_queue
                    .blocking_dispatch(&mut self.state)
                    .map_err(|error| format!("Wayland dispatch failed: {error}"))?;
            }

            if self.state.closed {
                return Err("Wayland layer surface was closed by compositor.".to_string());
            }

            self.state.assign_frames(frames);
            while self.state.outputs.iter().any(|output| {
                output.pending_frame.is_some() && !output.configured && !output.closed
            }) && !self.state.closed
            {
                self.event_queue
                    .blocking_dispatch(&mut self.state)
                    .map_err(|error| {
                        format!("Wayland dispatch failed while waiting for configure: {error}")
                    })?;
            }
            let qh = self.event_queue.handle();
            self.state.draw_ready_outputs(Some(&self.connection), &qh)?;
            self.connection
                .flush()
                .map_err(|error| format!("Failed to flush Wayland connection: {error}"))?;
            Ok(())
        }

        fn pump(&mut self) -> Result<(), String> {
            self.event_queue
                .dispatch_pending(&mut self.state)
                .map_err(|error| format!("Wayland dispatch pending failed: {error}"))?;

            if self.state.closed {
                return Err("Wayland layer surface was closed by compositor.".to_string());
            }

            self.connection
                .flush()
                .map_err(|error| format!("Failed to flush Wayland connection: {error}"))?;
            Ok(())
        }
    }

    struct OutputLayer {
        output: wl_output::WlOutput,
        name: Option<String>,
        logical_x: Option<i32>,
        logical_y: Option<i32>,
        preferred_width: u32,
        preferred_height: u32,
        layer: LayerSurface,
        dmabuf_feedback_proxy: Option<zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1>,
        dmabuf_feedback: Option<DmabufFeedback>,
        pool: Option<SlotPool>,
        configured: bool,
        width: u32,
        height: u32,
        pending_frame: Option<RenderedFrame>,
        pending_composed_frame: Option<ComposedFrame>,
        closed: bool,
    }

    struct WaylandState {
        registry_state: RegistryState,
        output_state: OutputState,
        compositor_state: CompositorState,
        dmabuf_state: DmabufState,
        layer_shell: LayerShell,
        shm: Shm,
        outputs: Vec<OutputLayer>,
        #[cfg(feature = "wgpu-compositor")]
        wgpu: Option<WaylandWgpuContext>,
        closed: bool,
    }

    impl WaylandState {
        fn assign_frames(&mut self, frames: &[RenderedFrame]) {
            if self.outputs.len() == 1 && frames.len() == 1 {
                eprintln!(
                    "walltone-runtime: assigning single frame {} to sole Wayland output",
                    frames[0].output_id
                );
                self.outputs[0].pending_frame = Some(frames[0].clone());
                return;
            }

            let mut assigned = vec![false; frames.len()];
            let has_explicit_targets = frames.iter().any(frame_has_explicit_target);

            for output in &mut self.outputs {
                output.pending_frame = None;
                output.pending_composed_frame = None;
                if let Some(frame_index) = find_best_output_frame_match(output, frames, &assigned) {
                    eprintln!(
                        "walltone-runtime: matched frame {} to Wayland output {:?}",
                        frames[frame_index].output_id, output.name
                    );
                    output.pending_frame = Some(frames[frame_index].clone());
                    assigned[frame_index] = true;
                }
            }

            for (output_index, output) in self.outputs.iter_mut().enumerate() {
                if output.pending_frame.is_some() {
                    continue;
                }

                if has_explicit_targets {
                    eprintln!(
                        "walltone-runtime: leaving Wayland output {:?} unchanged because no explicit frame matched it",
                        output.name
                    );
                    continue;
                }

                if let Some((frame_index, frame)) = frames
                    .iter()
                    .enumerate()
                    .find(|(frame_index, _)| !assigned[*frame_index])
                {
                    eprintln!(
                        "walltone-runtime: falling back to first unassigned frame {} for Wayland output {:?}",
                        frame.output_id,
                        output.name
                    );
                    output.pending_frame = Some(frame.clone());
                    output.pending_composed_frame = None;
                    assigned[frame_index] = true;
                } else if let Some(frame) = frames.get(output_index % frames.len()) {
                    eprintln!(
                        "walltone-runtime: cycling frame {} onto Wayland output {:?}",
                        frame.output_id, output.name
                    );
                    output.pending_frame = Some(frame.clone());
                    output.pending_composed_frame = None;
                }
            }
        }

        fn ensure_pool(output: &mut OutputLayer, shm: &Shm) -> Result<(), String> {
            let required = (output.width.max(1) * output.height.max(1) * 4) as usize;
            let needs_new_pool = output
                .pool
                .as_ref()
                .map(|pool| pool.len() < required)
                .unwrap_or(true);

            if needs_new_pool {
                let pool = SlotPool::new(required, shm).map_err(|error| format!("{error}"))?;
                output.pool = Some(pool);
            }

            Ok(())
        }

        fn draw_ready_outputs(
            &mut self,
            connection: Option<&Connection>,
            qh: &QueueHandle<Self>,
        ) -> Result<(), String> {
            for index in 0..self.outputs.len() {
                if !self.outputs[index].configured
                    || self.outputs[index].closed
                    || self.outputs[index].pending_frame.is_none()
                {
                    continue;
                }

                #[cfg(feature = "wgpu-compositor")]
                let mut wgpu = self.wgpu.take();
                let result = Self::draw_output(
                    &mut self.outputs[index],
                    connection,
                    &self.shm,
                    qh,
                    #[cfg(feature = "wgpu-compositor")]
                    wgpu.as_mut(),
                );
                #[cfg(feature = "wgpu-compositor")]
                {
                    self.wgpu = wgpu;
                }
                result?;
            }

            Ok(())
        }

        fn draw_output(
            output: &mut OutputLayer,
            _connection: Option<&Connection>,
            shm: &Shm,
            qh: &QueueHandle<Self>,
            #[cfg(feature = "wgpu-compositor")] wgpu: Option<&mut WaylandWgpuContext>,
        ) -> Result<(), String> {
            let Some(frame) = output.pending_frame.clone() else {
                return Ok(());
            };

            let width = output.width.max(1);
            let height = output.height.max(1);
            output
                .layer
                .wl_surface()
                .frame(qh, output.layer.wl_surface().clone());

            #[cfg(feature = "wgpu-compositor")]
            if let (Some(connection), Some(wgpu)) = (_connection, wgpu) {
                if wgpu.is_enabled() {
                    output.pending_composed_frame = None;
                    return wgpu.present(connection, output, &frame, width, height);
                }
            }

            Self::ensure_pool(output, shm)?;
            let composed = if let Some(composed) =
                output.pending_composed_frame.clone().filter(|composed| {
                    composed.raster.width == width && composed.raster.height == height
                }) {
                composed
            } else {
                let composed = compose_frame(&frame, width, height)?;
                output.pending_composed_frame = Some(composed.clone());
                composed
            };
            let stride = width as i32 * 4;
            let pool = output
                .pool
                .as_mut()
                .ok_or_else(|| "Missing SHM pool.".to_string())?;
            let (buffer, canvas) = pool
                .create_buffer(
                    width as i32,
                    height as i32,
                    stride,
                    wl_shm::Format::Argb8888,
                )
                .map_err(|error| format!("Failed to create Wayland buffer: {error}"))?;

            write_rgba_to_argb_canvas(&composed, canvas)?;

            output
                .layer
                .wl_surface()
                .damage_buffer(0, 0, width as i32, height as i32);
            buffer
                .attach_to(output.layer.wl_surface())
                .map_err(|error| format!("Failed to attach Wayland buffer: {error}"))?;
            output.layer.commit();
            eprintln!(
                "walltone-runtime: committed Wayland buffer for output {:?} at {}x{}",
                output.name, width, height
            );

            Ok(())
        }

        fn create_output_layer(
            &mut self,
            qh: &QueueHandle<Self>,
            output: wl_output::WlOutput,
        ) -> OutputLayer {
            let surface = self.compositor_state.create_surface(qh);
            let layer = self.layer_shell.create_layer_surface(
                qh,
                surface,
                Layer::Background,
                Some("walltone-runtime"),
                Some(&output),
            );
            layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.set_size(0, 0);
            layer.commit();

            let name = self
                .output_state
                .info(&output)
                .and_then(|info| info.name.clone());
            let (logical_x, logical_y) = self
                .output_state
                .info(&output)
                .and_then(|info| info.logical_position)
                .map(|(x, y)| (Some(x), Some(y)))
                .unwrap_or((None, None));
            let (preferred_width, preferred_height) = self
                .output_state
                .info(&output)
                .and_then(|info| info.logical_size)
                .and_then(|(width, height)| {
                    if width > 0 && height > 0 {
                        Some((width as u32, height as u32))
                    } else {
                        None
                    }
                })
                .unwrap_or((256, 256));
            let dmabuf_feedback_proxy = self
                .dmabuf_state
                .get_surface_feedback(layer.wl_surface(), qh)
                .ok();
            eprintln!(
                "walltone-runtime: discovered Wayland output {:?} pos=({:?},{:?}) preferred={}x{}",
                name, logical_x, logical_y, preferred_width, preferred_height
            );

            OutputLayer {
                output,
                name,
                logical_x,
                logical_y,
                preferred_width,
                preferred_height,
                layer,
                dmabuf_feedback_proxy,
                dmabuf_feedback: None,
                pool: None,
                configured: false,
                width: 1,
                height: 1,
                pending_frame: None,
                pending_composed_frame: None,
                closed: false,
            }
        }
    }

    fn find_best_output_frame_match(
        output: &OutputLayer,
        frames: &[RenderedFrame],
        assigned: &[bool],
    ) -> Option<usize> {
        if let Some(name) = &output.name {
            if let Some((index, _)) = frames.iter().enumerate().find(|(index, frame)| {
                !assigned[*index]
                    && (frame.output_id == *name || frame.output_name.as_ref() == Some(name))
            }) {
                return Some(index);
            }
        }

        let position_matches = frames
            .iter()
            .enumerate()
            .filter(|(index, frame)| {
                !assigned[*index]
                    && frame.output_x == output.logical_x
                    && frame.output_y == output.logical_y
                    && frame.output_x.is_some()
                    && frame.output_y.is_some()
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();

        if position_matches.len() == 1 {
            return position_matches.into_iter().next();
        }

        let size_matches = frames
            .iter()
            .enumerate()
            .filter(|(index, frame)| {
                !assigned[*index]
                    && frame.output_width == Some(output.width)
                    && frame.output_height == Some(output.height)
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();

        if size_matches.len() == 1 {
            return size_matches.into_iter().next();
        }

        None
    }

    fn frame_has_explicit_target(frame: &RenderedFrame) -> bool {
        frame.output_id != "default"
            || frame.output_name.is_some()
            || frame.output_x.is_some()
            || frame.output_y.is_some()
            || frame.output_width.is_some()
            || frame.output_height.is_some()
    }

    #[cfg(feature = "wgpu-compositor")]
    struct WaylandWgpuContext {
        enabled: bool,
        instance: Instance,
        device_state: Option<WaylandWgpuDeviceState>,
        surfaces: HashMap<u32, WaylandWgpuSurfaceState>,
    }

    #[cfg(feature = "wgpu-compositor")]
    struct WaylandWgpuDeviceState {
        adapter: wgpu::Adapter,
        device: Device,
        queue: Queue,
        sampler: Sampler,
        bind_group_layout: BindGroupLayout,
        pipelines: HashMap<TextureFormat, RenderPipeline>,
    }

    #[cfg(feature = "wgpu-compositor")]
    struct WaylandWgpuSurfaceState {
        surface: wgpu::Surface<'static>,
        config: SurfaceConfiguration,
    }

    #[cfg(feature = "wgpu-compositor")]
    impl WaylandWgpuContext {
        fn new() -> Option<Result<Self, String>> {
            if env::var("WALLTONE_COMPOSITOR").unwrap_or_else(|_| "software".to_string()) != "wgpu"
            {
                return None;
            }

            Some(Ok(Self {
                enabled: true,
                instance: Instance::default(),
                device_state: None,
                surfaces: HashMap::new(),
            }))
        }

        fn is_enabled(&self) -> bool {
            self.enabled
        }

        fn remove_surface(&mut self, surface_key: u32) {
            self.surfaces.remove(&surface_key);
        }

        fn present(
            &mut self,
            connection: &Connection,
            output: &mut OutputLayer,
            frame: &RenderedFrame,
            width: u32,
            height: u32,
        ) -> Result<(), String> {
            let surface_key = output.layer.wl_surface().id().protocol_id();
            self.ensure_surface(connection, output, surface_key, width, height)?;
            self.ensure_device(surface_key)?;

            let surface_state = self
                .surfaces
                .get_mut(&surface_key)
                .ok_or_else(|| "Wayland wgpu surface state was not initialized.".to_string())?;
            let device_state = self
                .device_state
                .as_mut()
                .ok_or_else(|| "Wayland wgpu device state was not initialized.".to_string())?;

            if surface_state.config.width != width || surface_state.config.height != height {
                surface_state.config.width = width;
                surface_state.config.height = height;
                surface_state
                    .surface
                    .configure(&device_state.device, &surface_state.config);
            }

            render_frame_to_surface(
                device_state,
                &surface_state.surface,
                &surface_state.config,
                frame,
            )
        }

        fn ensure_surface(
            &mut self,
            connection: &Connection,
            output: &OutputLayer,
            surface_key: u32,
            width: u32,
            height: u32,
        ) -> Result<(), String> {
            if self.surfaces.contains_key(&surface_key) {
                return Ok(());
            }

            let raw_display_handle = raw_display_handle(connection)?;
            let raw_window_handle = RawWindowHandle::Wayland(WaylandWindowHandle::new(
                non_null_surface(output.layer.wl_surface())?,
            ));

            let surface = unsafe {
                self.instance
                    .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                        raw_display_handle,
                        raw_window_handle,
                    })
                    .map_err(|error| {
                        format!(
                            "Failed to create Wayland wgpu surface for output {}: {error}",
                            output.name.as_deref().unwrap_or("unknown")
                        )
                    })?
            };

            let config = if let Some(device_state) = self.device_state.as_ref() {
                default_surface_config(&surface, &device_state.adapter, width, height)?
            } else {
                SurfaceConfiguration {
                    usage: TextureUsages::RENDER_ATTACHMENT,
                    format: TextureFormat::Bgra8UnormSrgb,
                    width,
                    height,
                    desired_maximum_frame_latency: 2,
                    present_mode: PresentMode::Fifo,
                    alpha_mode: wgpu::CompositeAlphaMode::Auto,
                    view_formats: vec![],
                }
            };

            self.surfaces
                .insert(surface_key, WaylandWgpuSurfaceState { surface, config });
            Ok(())
        }

        fn ensure_device(&mut self, compatible_surface_key: u32) -> Result<(), String> {
            if self.device_state.is_some() {
                return Ok(());
            }

            let compatible_surface = self
                .surfaces
                .get(&compatible_surface_key)
                .ok_or_else(|| "Missing Wayland surface for wgpu adapter selection.".to_string())?;
            let (adapter, device, queue) = block_on(async {
                let adapter = self
                    .instance
                    .request_adapter(&RequestAdapterOptions {
                        power_preference: PowerPreference::HighPerformance,
                        compatible_surface: Some(&compatible_surface.surface),
                        force_fallback_adapter: false,
                    })
                    .await
                    .ok_or_else(|| {
                        "Failed to acquire a GPU adapter for the Wayland presenter.".to_string()
                    })?;
                let (device, queue) = adapter
                    .request_device(
                        &DeviceDescriptor {
                            label: Some("walltone-runtime-wayland-wgpu-device"),
                            required_features: Features::empty(),
                            required_limits: Limits::downlevel_defaults(),
                        },
                        None,
                    )
                    .await
                    .map_err(|error| format!("Failed to create Wayland wgpu device: {error}"))?;
                Ok::<_, String>((adapter, device, queue))
            })?;

            let sampler = device.create_sampler(&SamplerDescriptor {
                label: Some("walltone-runtime-wayland-wgpu-sampler"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            });

            let bind_group_layout = create_compositor_bind_group_layout(
                &device,
                "walltone-runtime-wayland-wgpu-bind-group-layout",
            );

            self.device_state = Some(WaylandWgpuDeviceState {
                adapter,
                device,
                queue,
                sampler,
                bind_group_layout,
                pipelines: HashMap::new(),
            });

            if let Some(device_state) = self.device_state.as_ref() {
                for surface in self.surfaces.values_mut() {
                    surface.config = default_surface_config(
                        &surface.surface,
                        &device_state.adapter,
                        surface.config.width,
                        surface.config.height,
                    )?;
                    surface
                        .surface
                        .configure(&device_state.device, &surface.config);
                }
            }

            Ok(())
        }
    }

    #[cfg(feature = "wgpu-compositor")]
    fn raw_display_handle(connection: &Connection) -> Result<RawDisplayHandle, String> {
        connection
            .backend()
            .display_handle()
            .map(|handle| handle.as_raw())
            .map_err(|error| {
                format!("Wayland connection did not expose a raw display handle: {error}")
            })
    }

    #[cfg(feature = "wgpu-compositor")]
    fn non_null_surface(
        surface: &wl_surface::WlSurface,
    ) -> Result<NonNull<std::ffi::c_void>, String> {
        NonNull::new(surface.id().as_ptr().cast())
            .ok_or_else(|| "Wayland layer surface returned a null wl_surface pointer.".to_string())
    }

    #[cfg(feature = "wgpu-compositor")]
    fn default_surface_config(
        surface: &wgpu::Surface<'static>,
        adapter: &wgpu::Adapter,
        width: u32,
        height: u32,
    ) -> Result<SurfaceConfiguration, String> {
        let capabilities = surface.get_capabilities(adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(TextureFormat::is_srgb)
            .or_else(|| capabilities.formats.first().copied())
            .ok_or_else(|| "Wayland wgpu surface reported no supported formats.".to_string())?;
        let alpha_mode = capabilities
            .alpha_modes
            .iter()
            .copied()
            .find(|mode| *mode == CompositeAlphaMode::Opaque || *mode == CompositeAlphaMode::Auto)
            .or_else(|| capabilities.alpha_modes.first().copied())
            .ok_or_else(|| "Wayland wgpu surface reported no supported alpha modes.".to_string())?;

        Ok(SurfaceConfiguration {
            usage: TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            desired_maximum_frame_latency: 2,
            present_mode: capabilities
                .present_modes
                .iter()
                .copied()
                .find(|mode| *mode == PresentMode::Fifo)
                .or_else(|| capabilities.present_modes.first().copied())
                .ok_or_else(|| "Wayland wgpu surface reported no present modes.".to_string())?,
            alpha_mode,
            view_formats: vec![],
        })
    }

    #[cfg(feature = "wgpu-compositor")]
    fn render_frame_to_surface(
        device_state: &mut WaylandWgpuDeviceState,
        surface: &wgpu::Surface<'static>,
        config: &SurfaceConfiguration,
        frame: &RenderedFrame,
    ) -> Result<(), String> {
        let surface_texture = match surface.get_current_texture() {
            Ok(texture) => texture,
            Err(SurfaceError::Lost | SurfaceError::Outdated) => {
                surface.configure(&device_state.device, config);
                surface
                    .get_current_texture()
                    .map_err(surface_error_to_string)?
            }
            Err(error) => return Err(surface_error_to_string(error)),
        };

        let layout = compute_layout(
            frame.scaling_mode.as_str(),
            frame.raster.width,
            frame.raster.height,
            config.width,
            config.height,
        );
        let previous_layout = frame.previous_raster.as_ref().map(|previous| {
            compute_layout(
                frame.scaling_mode.as_str(),
                previous.width,
                previous.height,
                config.width,
                config.height,
            )
        });
        let uniforms = base_pass_uniforms(
            layout,
            previous_layout,
            frame.transition_kind,
            frame.transition_progress,
        );
        let src_texture = create_texture(
            &device_state.device,
            frame.raster.width,
            frame.raster.height,
            TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
            "walltone-runtime-wayland-wgpu-source",
        );
        device_state.queue.write_texture(
            ImageCopyTexture {
                texture: &src_texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            &frame.raster.data,
            ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(frame.raster.stride as u32),
                rows_per_image: Some(frame.raster.height),
            },
            wgpu::Extent3d {
                width: frame.raster.width,
                height: frame.raster.height,
                depth_or_array_layers: 1,
            },
        );
        let previous_texture = frame.previous_raster.as_ref().map(|previous| {
            let texture = create_texture(
                &device_state.device,
                previous.width,
                previous.height,
                TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
                "walltone-runtime-wayland-wgpu-previous",
            );
            device_state.queue.write_texture(
                ImageCopyTexture {
                    texture: &texture,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                    aspect: TextureAspect::All,
                },
                &previous.data,
                ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(previous.stride as u32),
                    rows_per_image: Some(previous.height),
                },
                wgpu::Extent3d {
                    width: previous.width,
                    height: previous.height,
                    depth_or_array_layers: 1,
                },
            );
            texture
        });
        let fallback_previous = if previous_texture.is_none() {
            Some(create_solid_texture(
                &device_state.device,
                &device_state.queue,
                [0, 0, 0, 0],
                "walltone-runtime-wayland-wgpu-empty-previous",
            ))
        } else {
            None
        };

        let src_view = src_texture.create_view(&TextureViewDescriptor::default());
        let previous_view = previous_texture
            .as_ref()
            .or(fallback_previous.as_ref())
            .expect("previous texture fallback always exists")
            .create_view(&TextureViewDescriptor::default());
        let pipeline = device_state
            .pipelines
            .entry(config.format)
            .or_insert_with(|| {
                create_surface_pipeline(
                    &device_state.device,
                    &device_state.bind_group_layout,
                    config.format,
                )
            });
        let target_view = surface_texture
            .texture
            .create_view(&TextureViewDescriptor::default());
        let empty_previous = create_solid_texture(
            &device_state.device,
            &device_state.queue,
            [0, 0, 0, 0],
            "walltone-runtime-wayland-wgpu-empty-effect-previous",
        );
        let empty_previous_view = empty_previous.create_view(&TextureViewDescriptor::default());
        let mut encoder = device_state
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("walltone-runtime-wayland-wgpu-encoder"),
            });

        if frame.effects.is_empty() {
            render_surface_pass(
                &device_state.device,
                &device_state.bind_group_layout,
                &device_state.sampler,
                pipeline,
                &mut encoder,
                &target_view,
                &src_view,
                &previous_view,
                &uniforms,
                "walltone-runtime-wayland-wgpu-base-pass",
            );
        } else {
            let base_texture = create_texture(
                &device_state.device,
                config.width,
                config.height,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                "walltone-runtime-wayland-wgpu-base-output",
            );
            let base_view = base_texture.create_view(&TextureViewDescriptor::default());
            render_surface_pass(
                &device_state.device,
                &device_state.bind_group_layout,
                &device_state.sampler,
                pipeline,
                &mut encoder,
                &base_view,
                &src_view,
                &previous_view,
                &uniforms,
                "walltone-runtime-wayland-wgpu-base-pass",
            );

            let mut effect_a: Option<wgpu::Texture> = None;
            let mut effect_b: Option<wgpu::Texture> = None;
            let mut latest_slot = 0u8;
            for (index, effect) in frame.effects.iter().enumerate() {
                let effect_uniforms = effect_pass_uniforms(effect, config.width, config.height);
                let latest_view = match latest_slot {
                    0 => base_texture.create_view(&TextureViewDescriptor::default()),
                    1 => effect_a
                        .as_ref()
                        .expect("effect_a must exist when selected as latest slot")
                        .create_view(&TextureViewDescriptor::default()),
                    2 => effect_b
                        .as_ref()
                        .expect("effect_b must exist when selected as latest slot")
                        .create_view(&TextureViewDescriptor::default()),
                    _ => unreachable!(),
                };
                let is_last = index + 1 == frame.effects.len();

                if is_last {
                    render_surface_pass(
                        &device_state.device,
                        &device_state.bind_group_layout,
                        &device_state.sampler,
                        pipeline,
                        &mut encoder,
                        &target_view,
                        &latest_view,
                        &empty_previous_view,
                        &effect_uniforms,
                        "walltone-runtime-wayland-wgpu-effect-pass",
                    );
                    break;
                }

                let target_texture = if index % 2 == 0 {
                    effect_a.get_or_insert_with(|| {
                        create_texture(
                            &device_state.device,
                            config.width,
                            config.height,
                            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                            "walltone-runtime-wayland-wgpu-effect-a",
                        )
                    })
                } else {
                    effect_b.get_or_insert_with(|| {
                        create_texture(
                            &device_state.device,
                            config.width,
                            config.height,
                            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                            "walltone-runtime-wayland-wgpu-effect-b",
                        )
                    })
                };
                let target_effect_view =
                    target_texture.create_view(&TextureViewDescriptor::default());
                render_surface_pass(
                    &device_state.device,
                    &device_state.bind_group_layout,
                    &device_state.sampler,
                    pipeline,
                    &mut encoder,
                    &target_effect_view,
                    &latest_view,
                    &empty_previous_view,
                    &effect_uniforms,
                    "walltone-runtime-wayland-wgpu-effect-pass",
                );
                latest_slot = if index % 2 == 0 { 1 } else { 2 };
            }
        }

        device_state.queue.submit(Some(encoder.finish()));
        surface_texture.present();
        Ok(())
    }

    #[cfg(feature = "wgpu-compositor")]
    fn render_surface_pass(
        device: &Device,
        bind_group_layout: &BindGroupLayout,
        sampler: &Sampler,
        pipeline: &RenderPipeline,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        src_view: &wgpu::TextureView,
        previous_view: &wgpu::TextureView,
        uniforms: &[f32; 32],
        label: &str,
    ) {
        let uniform_buffer = create_uniform_buffer(device, uniforms);
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some(label),
            layout: bind_group_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(src_view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(previous_view),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(sampler),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: uniform_buffer.as_entire_binding(),
                },
            ],
        });

        let mut render_pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target_view,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &bind_group, &[]);
        render_pass.draw(0..6, 0..1);
    }

    #[cfg(feature = "wgpu-compositor")]
    fn create_surface_pipeline(
        device: &Device,
        bind_group_layout: &BindGroupLayout,
        target_format: TextureFormat,
    ) -> RenderPipeline {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("walltone-runtime-wayland-wgpu-shader"),
            source: ShaderSource::Wgsl(Cow::Borrowed(WGSL_COMPOSITOR_SHADER)),
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("walltone-runtime-wayland-wgpu-pipeline-layout"),
            bind_group_layouts: &[bind_group_layout],
            push_constant_ranges: &[],
        });

        device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("walltone-runtime-wayland-wgpu-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[],
                compilation_options: PipelineCompilationOptions::default(),
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(ColorTargetState {
                    format: target_format,
                    blend: Some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
                compilation_options: PipelineCompilationOptions::default(),
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            multiview: None,
        })
    }

    #[cfg(feature = "wgpu-compositor")]
    fn surface_error_to_string(error: SurfaceError) -> String {
        match error {
            SurfaceError::Timeout => {
                "Timed out while acquiring the Wayland wgpu surface texture.".to_string()
            }
            SurfaceError::Outdated => {
                "Wayland wgpu surface became outdated before rendering completed.".to_string()
            }
            SurfaceError::Lost => "Wayland wgpu surface was lost.".to_string(),
            SurfaceError::OutOfMemory => "Wayland wgpu surface ran out of memory.".to_string(),
        }
    }

    fn write_rgba_to_argb_canvas(
        composed: &ComposedFrame,
        canvas: &mut [u8],
    ) -> Result<(), String> {
        let raster = &composed.raster;
        if raster.width == 0 || raster.height == 0 {
            return Err(format!(
                "Wayland compositor produced an invalid raster from {} output.",
                composed_backend_label(composed)
            ));
        }

        for y in 0..raster.height as usize {
            for x in 0..raster.width as usize {
                let src_offset = y * raster.stride + x * 4;
                let dst_offset = (y * raster.width as usize + x) * 4;

                let r = raster.data[src_offset];
                let g = raster.data[src_offset + 1];
                let b = raster.data[src_offset + 2];
                let a = raster.data[src_offset + 3];
                let argb =
                    u32::from(a) << 24 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
                canvas[dst_offset..dst_offset + 4].copy_from_slice(&argb.to_le_bytes());
            }
        }

        Ok(())
    }

    fn composed_backend_label(composed: &ComposedFrame) -> &'static str {
        match composed.backend {
            crate::compositor::CompositorOutputBackend::SoftwareRaster => "software",
            #[cfg(feature = "wgpu-compositor")]
            crate::compositor::CompositorOutputBackend::WgpuReadback => "wgpu-readback",
        }
    }

    impl CompositorHandler for WaylandState {
        fn scale_factor_changed(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _surface: &wl_surface::WlSurface,
            _new_factor: i32,
        ) {
        }

        fn transform_changed(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _surface: &wl_surface::WlSurface,
            _new_transform: wl_output::Transform,
        ) {
        }

        fn frame(
            &mut self,
            conn: &Connection,
            qh: &QueueHandle<Self>,
            surface: &wl_surface::WlSurface,
            _time: u32,
        ) {
            if let Some(index) = self
                .outputs
                .iter()
                .position(|entry| entry.layer.wl_surface() == surface)
            {
                #[cfg(feature = "wgpu-compositor")]
                let mut wgpu = self.wgpu.take();
                let result = Self::draw_output(
                    &mut self.outputs[index],
                    Some(conn),
                    &self.shm,
                    qh,
                    #[cfg(feature = "wgpu-compositor")]
                    wgpu.as_mut(),
                );
                #[cfg(feature = "wgpu-compositor")]
                {
                    self.wgpu = wgpu;
                }
                let _ = result;
            }
        }

        fn surface_enter(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _surface: &wl_surface::WlSurface,
            _output: &wl_output::WlOutput,
        ) {
        }

        fn surface_leave(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _surface: &wl_surface::WlSurface,
            _output: &wl_output::WlOutput,
        ) {
        }
    }

    impl OutputHandler for WaylandState {
        fn output_state(&mut self) -> &mut OutputState {
            &mut self.output_state
        }

        fn new_output(
            &mut self,
            _conn: &Connection,
            qh: &QueueHandle<Self>,
            output: wl_output::WlOutput,
        ) {
            let entry = self.create_output_layer(qh, output);
            self.outputs.push(entry);
        }

        fn update_output(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            output: wl_output::WlOutput,
        ) {
            let updated_name = self
                .output_state
                .info(&output)
                .and_then(|info| info.name.clone());
            let (logical_x, logical_y) = self
                .output_state
                .info(&output)
                .and_then(|info| info.logical_position)
                .map(|(x, y)| (Some(x), Some(y)))
                .unwrap_or((None, None));
            let (preferred_width, preferred_height) = self
                .output_state
                .info(&output)
                .and_then(|info| info.logical_size)
                .and_then(|(width, height)| {
                    if width > 0 && height > 0 {
                        Some((width as u32, height as u32))
                    } else {
                        None
                    }
                })
                .unwrap_or((256, 256));

            if let Some(entry) = self.outputs.iter_mut().find(|entry| entry.output == output) {
                entry.name = updated_name;
                entry.logical_x = logical_x;
                entry.logical_y = logical_y;
                entry.preferred_width = preferred_width;
                entry.preferred_height = preferred_height;
            }
        }

        fn output_destroyed(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            output: wl_output::WlOutput,
        ) {
            #[cfg(feature = "wgpu-compositor")]
            if let Some(wgpu) = self.wgpu.as_mut() {
                if let Some(entry) = self.outputs.iter().find(|entry| entry.output == output) {
                    wgpu.remove_surface(entry.layer.wl_surface().id().protocol_id());
                }
            }
            self.outputs.retain(|entry| entry.output != output);
        }
    }

    impl LayerShellHandler for WaylandState {
        fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
            if let Some(entry) = self.outputs.iter_mut().find(|entry| entry.layer == *layer) {
                entry.closed = true;
            } else {
                self.closed = true;
            }
        }

        fn configure(
            &mut self,
            conn: &Connection,
            qh: &QueueHandle<Self>,
            layer: &LayerSurface,
            configure: LayerSurfaceConfigure,
            _serial: u32,
        ) {
            if let Some(entry) = self.outputs.iter_mut().find(|entry| entry.layer == *layer) {
                entry.width = NonZeroU32::new(configure.new_size.0)
                    .map(NonZeroU32::get)
                    .unwrap_or(entry.preferred_width);
                entry.height = NonZeroU32::new(configure.new_size.1)
                    .map(NonZeroU32::get)
                    .unwrap_or(entry.preferred_height);
                entry.configured = true;
                eprintln!(
                    "walltone-runtime: Wayland configure for {:?} -> {}x{} (raw {}x{})",
                    entry.name,
                    entry.width,
                    entry.height,
                    configure.new_size.0,
                    configure.new_size.1
                );
            }

            if let Some(index) = self.outputs.iter().position(|entry| entry.layer == *layer) {
                #[cfg(feature = "wgpu-compositor")]
                let mut wgpu = self.wgpu.take();
                let result = Self::draw_output(
                    &mut self.outputs[index],
                    Some(conn),
                    &self.shm,
                    qh,
                    #[cfg(feature = "wgpu-compositor")]
                    wgpu.as_mut(),
                );
                #[cfg(feature = "wgpu-compositor")]
                {
                    self.wgpu = wgpu;
                }
                if let Err(error) = result {
                    eprintln!("walltone-runtime: Wayland draw after configure failed: {error}");
                }
            }
        }
    }

    impl ShmHandler for WaylandState {
        fn shm_state(&mut self) -> &mut Shm {
            &mut self.shm
        }
    }

    impl DmabufHandler for WaylandState {
        fn dmabuf_state(&mut self) -> &mut DmabufState {
            &mut self.dmabuf_state
        }

        fn dmabuf_feedback(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            proxy: &zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
            feedback: DmabufFeedback,
        ) {
            if let Some(output) = self.outputs.iter_mut().find(|output| {
                output
                    .dmabuf_feedback_proxy
                    .as_ref()
                    .is_some_and(|candidate| candidate == proxy)
            }) {
                output.dmabuf_feedback = Some(feedback);
            }
        }

        fn created(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _params: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
            _buffer: wl_buffer::WlBuffer,
        ) {
        }

        fn failed(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _params: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
        ) {
        }

        fn released(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _buffer: &wl_buffer::WlBuffer,
        ) {
        }
    }

    impl ProvidesRegistryState for WaylandState {
        fn registry(&mut self) -> &mut RegistryState {
            &mut self.registry_state
        }
        registry_handlers![OutputState,];
    }

    delegate_compositor!(WaylandState);
    delegate_output!(WaylandState);
    delegate_registry!(WaylandState);
    delegate_shm!(WaylandState);
    delegate_layer!(WaylandState);
    delegate_dmabuf!(WaylandState);
}

#[cfg(not(feature = "wayland-layer-shell"))]
#[allow(dead_code)]
mod imp {
    use crate::renderer::RenderedFrame;

    #[allow(dead_code)]
    pub struct WaylandPresenter;

    impl WaylandPresenter {
        #[allow(dead_code)]
        pub fn new() -> Self {
            Self
        }

        #[allow(dead_code)]
        pub fn present(&mut self, _frames: &[RenderedFrame]) -> Result<(), String> {
            Ok(())
        }

        #[allow(dead_code)]
        pub fn clear(&mut self) {}

        #[allow(dead_code)]
        pub fn pump(&mut self) -> Result<(), String> {
            Ok(())
        }
    }
}

#[cfg_attr(not(feature = "wayland-layer-shell"), allow(unused_imports))]
pub use imp::WaylandPresenter;
