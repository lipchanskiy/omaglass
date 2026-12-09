pub mod capture;
pub mod math;
pub mod shaders;

use crate::config::LayoutConfig;
use crate::imu::mock::MockImu;
use crate::imu::rokid::RokidImu;
use crate::imu::{ImuSource, Orientation};
use crate::state::{RuntimeState, SessionMode};
use anyhow::{Context, Result, bail};
use capture::ShmFrameBuffer;
use glow::HasContext;
use khronos_egl as egl;
use math::{Mat4, build_monitor_mesh, build_preview_grid};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_egl::WlEglSurface;
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};

#[derive(Debug, Clone)]
pub enum RenderTarget {
    PreviewWindow { width: u32, height: u32 },
    GlassesOverlay { output_name: String },
}

struct OutputCaptureSlot {
    output_name: String,
    wl_output: wl_output::WlOutput,
    shm_buf: Option<ShmFrameBuffer>,
    in_flight: bool,
    pending_upload: bool,
    y_invert: bool,
    gl_tex: Option<glow::Texture>,
    tex_w: u32,
    tex_h: u32,
}

struct WaylandAppState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    seat: Option<wl_seat::WlSeat>,
    xdg_wm_base: Option<xdg_wm_base::XdgWmBase>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    screencopy: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,

    outputs_by_id: HashMap<u32, (wl_output::WlOutput, Option<String>)>,
    captures: HashMap<String, OutputCaptureSlot>,

    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    dragging: bool,
    last_pointer: Option<(f64, f64)>,

    width: u32,
    height: u32,
    configured: bool,
    resized: bool,
    closed: bool,

    mock_imu: MockImu,
    recenter_requested: bool,
    fov_delta: f32,
}

impl WaylandAppState {
    fn new(width: u32, height: u32) -> Self {
        Self {
            compositor: None,
            shm: None,
            seat: None,
            xdg_wm_base: None,
            layer_shell: None,
            screencopy: None,
            outputs_by_id: HashMap::new(),
            captures: HashMap::new(),
            pointer: None,
            keyboard: None,
            dragging: false,
            last_pointer: None,
            width,
            height,
            configured: false,
            resized: false,
            closed: false,
            mock_imu: MockImu::new(),
            recenter_requested: false,
            fov_delta: 0.0,
        }
    }

    fn find_output(&self, name: &str) -> Option<wl_output::WlOutput> {
        self.outputs_by_id
            .values()
            .find_map(|(out, n)| (n.as_deref() == Some(name)).then(|| out.clone()))
    }

    fn sync_capture_slots(&mut self, cfg: &LayoutConfig) {
        let wanted: Vec<String> = cfg
            .monitors
            .iter()
            .filter(|m| m.enabled)
            .map(|m| m.output_name.clone())
            .collect();

        // Remove outputs no longer needed.
        self.captures.retain(|k, _| wanted.contains(k));

        // Add any newly discovered outputs matching wanted virtual monitors.
        for name in wanted {
            if self.captures.contains_key(&name) {
                continue;
            }
            if let Some(wl_out) = self.find_output(&name) {
                self.captures.insert(
                    name.clone(),
                    OutputCaptureSlot {
                        output_name: name,
                        wl_output: wl_out,
                        shm_buf: None,
                        in_flight: false,
                        pending_upload: false,
                        y_invert: false,
                        gl_tex: None,
                        tex_w: 0,
                        tex_h: 0,
                    },
                );
            }
        }
    }

    fn request_next_captures(&mut self, qh: &QueueHandle<Self>) {
        let Some(mgr) = self.screencopy.clone() else {
            return;
        };
        for slot in self.captures.values_mut() {
            if !slot.in_flight {
                slot.in_flight = true;
                let _frame = mgr.capture_output(1, &slot.wl_output, qh, slot.output_name.clone());
            }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandAppState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_compositor" => {
                    state.compositor =
                        Some(registry.bind::<wl_compositor::WlCompositor, _, _>(name, version.min(6), qh, ()));
                }
                "wl_shm" => {
                    state.shm =
                        Some(registry.bind::<wl_shm::WlShm, _, _>(name, version.min(1), qh, ()));
                }
                "wl_seat" => {
                    state.seat =
                        Some(registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(7), qh, ()));
                }
                "wl_output" => {
                    let out = registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, name);
                    state.outputs_by_id.insert(name, (out, None));
                }
                "xdg_wm_base" => {
                    state.xdg_wm_base =
                        Some(registry.bind::<xdg_wm_base::XdgWmBase, _, _>(name, version.min(5), qh, ()));
                }
                "zwlr_layer_shell_v1" => {
                    state.layer_shell = Some(
                        registry.bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, _, _>(
                            name,
                            version.min(4),
                            qh,
                            (),
                        ),
                    );
                }
                "zwlr_screencopy_manager_v1" => {
                    state.screencopy = Some(
                        registry.bind::<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, _, _>(
                            name,
                            version.min(3),
                            qh,
                            (),
                        ),
                    );
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                if let Some((_, Some(out_name))) = state.outputs_by_id.remove(&name) {
                    state.captures.remove(&out_name);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for WaylandAppState {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        global_id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(entry) = state.outputs_by_id.get_mut(global_id)
        {
            entry.1 = Some(name);
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for WaylandAppState {
    fn event(_: &mut Self, _: &wl_compositor::WlCompositor, _: wl_compositor::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_surface::WlSurface, ()> for WaylandAppState {
    fn event(_: &mut Self, _: &wl_surface::WlSurface, _: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_shm::WlShm, ()> for WaylandAppState {
    fn event(_: &mut Self, _: &wl_shm::WlShm, _: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_shm_pool::WlShmPool, ()> for WaylandAppState {
    fn event(_: &mut Self, _: &wl_shm_pool::WlShmPool, _: wl_shm_pool::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_buffer::WlBuffer, ()> for WaylandAppState {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, _: wl_buffer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwlr_layer_shell_v1::ZwlrLayerShellV1, ()> for WaylandAppState {
    fn event(_: &mut Self, _: &zwlr_layer_shell_v1::ZwlrLayerShellV1, _: zwlr_layer_shell_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, ()> for WaylandAppState {
    fn event(_: &mut Self, _: &zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, _: zwlr_screencopy_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_seat::WlSeat, ()> for WaylandAppState {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for WaylandAppState {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(btn_state),
                ..
            } => {
                // BTN_LEFT = 272, BTN_RIGHT = 273
                if button == 272 {
                    state.dragging = btn_state == wl_pointer::ButtonState::Pressed;
                    if !state.dragging {
                        state.last_pointer = None;
                    }
                } else if button == 273 && btn_state == wl_pointer::ButtonState::Pressed {
                    state.recenter_requested = true;
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if state.dragging {
                    if let Some((lx, ly)) = state.last_pointer {
                        let dx = (surface_x - lx) as f32;
                        let dy = (surface_y - ly) as f32;
                        state.mock_imu.add_delta(dx * 0.22, -dy * 0.18, 0.0);
                    }
                    state.last_pointer = Some((surface_x, surface_y));
                }
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => {
                state.fov_delta = (state.fov_delta + (value as f32) * 0.15).clamp(-20.0, 35.0);
            }
            wl_pointer::Event::Leave { .. } => {
                state.dragging = false;
                state.last_pointer = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for WaylandAppState {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key {
            key,
            state: WEnum::Value(wl_keyboard::KeyState::Pressed),
            ..
        } = event
        {
            // Linux evdev keycodes: ESC=1, Q=16, R=19, UP=103, LEFT=105, RIGHT=106, DOWN=108
            match key {
                1 | 16 => state.closed = true,
                19 => state.recenter_requested = true,
                105 => state.mock_imu.add_delta(-10.0, 0.0, 0.0),
                106 => state.mock_imu.add_delta(10.0, 0.0, 0.0),
                103 => state.mock_imu.add_delta(0.0, 6.0, 0.0),
                108 => state.mock_imu.add_delta(0.0, -6.0, 0.0),
                _ => {}
            }
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for WaylandAppState {
    fn event(
        _: &mut Self,
        wm: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for WaylandAppState {
    fn event(
        state: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            state.configured = true;
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for WaylandAppState {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                if width > 0 && height > 0 {
                    let (w, h) = (width as u32, height as u32);
                    if w != state.width || h != state.height {
                        state.width = w;
                        state.height = h;
                        state.resized = true;
                    }
                }
            }
            xdg_toplevel::Event::Close => {
                state.closed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for WaylandAppState {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                if width > 0 && height > 0 {
                    state.width = width;
                    state.height = height;
                    state.resized = true;
                }
                state.configured = true;
            }
            zwlr_layer_surface_v1::Event::Closed => {
                state.closed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, String> for WaylandAppState {
    fn event(
        state: &mut Self,
        frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        output_name: &String,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format: WEnum::Value(fmt),
                width,
                height,
                stride,
            } => {
                let Some(shm) = state.shm.clone() else {
                    return;
                };
                let Some(slot) = state.captures.get_mut(output_name) else {
                    return;
                };
                let needs_realloc = match &slot.shm_buf {
                    Some(b) => !b.matches(width, height, stride, fmt),
                    None => true,
                };
                if needs_realloc {
                    match ShmFrameBuffer::new(&shm, qh, width, height, stride, fmt) {
                        Ok(buf) => slot.shm_buf = Some(buf),
                        Err(e) => {
                            eprintln!("omaglassd: shm buffer alloc failed for {output_name}: {e}");
                            slot.in_flight = false;
                            frame.destroy();
                            return;
                        }
                    }
                }
                if let Some(buf) = &slot.shm_buf {
                    frame.copy(&buf.buffer);
                }
            }
            zwlr_screencopy_frame_v1::Event::Flags {
                flags: WEnum::Value(flags),
            } => {
                if let Some(slot) = state.captures.get_mut(output_name) {
                    slot.y_invert =
                        flags.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
                }
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                if let Some(slot) = state.captures.get_mut(output_name) {
                    slot.in_flight = false;
                    slot.pending_upload = true;
                }
                frame.destroy();
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                if let Some(slot) = state.captures.get_mut(output_name) {
                    slot.in_flight = false;
                }
                frame.destroy();
            }
            _ => {}
        }
    }
}

struct GlPipeline {
    gl: glow::Context,
    screen_prog: glow::Program,
    grid_prog: glow::Program,
    screen_vao: glow::VertexArray,
    screen_vbo: glow::Buffer,
    grid_vao: glow::VertexArray,
    _grid_vbo: glow::Buffer,
    grid_vert_count: i32,
}

impl GlPipeline {
    unsafe fn new(egl_inst: &egl::DynamicInstance<egl::EGL1_4>) -> Result<Self> {
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                egl_inst
                    .get_proc_address(name)
                    .map(|p| p as *const c_void)
                    .unwrap_or(std::ptr::null())
            })
        };

        let screen_prog =
            unsafe { compile_program(&gl, shaders::SCREEN_VERT_SRC, shaders::SCREEN_FRAG_SRC)? };
        let grid_prog =
            unsafe { compile_program(&gl, shaders::GRID_VERT_SRC, shaders::GRID_FRAG_SRC)? };

        let screen_vao = unsafe { gl.create_vertex_array().map_err(anyhow::Error::msg)? };
        let screen_vbo = unsafe { gl.create_buffer().map_err(anyhow::Error::msg)? };
        unsafe {
            gl.bind_vertex_array(Some(screen_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(screen_vbo));
            let stride = 5 * std::mem::size_of::<f32>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(
                1,
                2,
                glow::FLOAT,
                false,
                stride,
                3 * std::mem::size_of::<f32>() as i32,
            );
        }

        let grid_pts = build_preview_grid();
        let grid_vert_count = (grid_pts.len() / 3) as i32;
        let grid_vao = unsafe { gl.create_vertex_array().map_err(anyhow::Error::msg)? };
        let grid_vbo = unsafe { gl.create_buffer().map_err(anyhow::Error::msg)? };
        unsafe {
            gl.bind_vertex_array(Some(grid_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(grid_vbo));
            let bytes = std::slice::from_raw_parts(
                grid_pts.as_ptr() as *const u8,
                grid_pts.len() * std::mem::size_of::<f32>(),
            );
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 12, 0);
            gl.bind_vertex_array(None);
            gl.enable(glow::DEPTH_TEST);
        }

        Ok(Self {
            gl,
            screen_prog,
            grid_prog,
            screen_vao,
            screen_vbo,
            grid_vao,
            _grid_vbo: grid_vbo,
            grid_vert_count,
        })
    }

    unsafe fn upload_capture(&self, slot: &mut OutputCaptureSlot) {
        if !slot.pending_upload {
            return;
        }
        let Some(buf) = &slot.shm_buf else {
            return;
        };
        unsafe {
            let tex = match slot.gl_tex {
                Some(t) => t,
                None => {
                    let Ok(t) = self.gl.create_texture() else {
                        return;
                    };
                    self.gl.bind_texture(glow::TEXTURE_2D, Some(t));
                    self.gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_MIN_FILTER,
                        glow::LINEAR_MIPMAP_LINEAR as i32,
                    );
                    self.gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_MAG_FILTER,
                        glow::LINEAR as i32,
                    );
                    self.gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_WRAP_S,
                        glow::CLAMP_TO_EDGE as i32,
                    );
                    self.gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_WRAP_T,
                        glow::CLAMP_TO_EDGE as i32,
                    );
                    slot.gl_tex = Some(t);
                    t
                }
            };

            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            let row_pixels = (buf.stride / 4) as i32;
            self.gl
                .pixel_store_i32(glow::UNPACK_ROW_LENGTH, row_pixels);

            if slot.tex_w != buf.width || slot.tex_h != buf.height {
                self.gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA as i32,
                    buf.width as i32,
                    buf.height as i32,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&buf.mmap)),
                );
                slot.tex_w = buf.width;
                slot.tex_h = buf.height;
            } else {
                self.gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    buf.width as i32,
                    buf.height as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&buf.mmap)),
                );
            }
            self.gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            self.gl.generate_mipmap(glow::TEXTURE_2D);
        }
        slot.pending_upload = false;
    }
}

unsafe fn compile_program(
    gl: &glow::Context,
    vert_src: &str,
    frag_src: &str,
) -> Result<glow::Program> {
    unsafe {
        let vs = compile_shader(gl, glow::VERTEX_SHADER, vert_src)?;
        let fs = compile_shader(gl, glow::FRAGMENT_SHADER, frag_src)?;
        let prog = gl.create_program().map_err(anyhow::Error::msg)?;
        gl.attach_shader(prog, vs);
        gl.attach_shader(prog, fs);
        gl.link_program(prog);
        let ok = gl.get_program_link_status(prog);
        let log = gl.get_program_info_log(prog);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !ok {
            bail!("shader link error: {log}");
        }
        Ok(prog)
    }
}

unsafe fn compile_shader(gl: &glow::Context, kind: u32, src: &str) -> Result<glow::Shader> {
    unsafe {
        let shader = gl.create_shader(kind).map_err(anyhow::Error::msg)?;
        gl.shader_source(shader, src);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            bail!("shader compile error: {log}");
        }
        Ok(shader)
    }
}

pub fn run_session(
    target: RenderTarget,
    initial_cfg: LayoutConfig,
    stop_flag: Arc<AtomicBool>,
    recenter_flag: Arc<AtomicBool>,
) -> Result<()> {
    let conn = Connection::connect_to_env().context("failed connecting to Wayland display")?;
    let mut event_queue: EventQueue<WaylandAppState> = conn.new_event_queue();
    let qh = event_queue.handle();

    let (init_w, init_h, is_preview) = match &target {
        RenderTarget::PreviewWindow { width, height } => (*width, *height, true),
        RenderTarget::GlassesOverlay { .. } => (1920, 1080, false),
    };

    let mut state = WaylandAppState::new(init_w, init_h);
    let _registry = conn.display().get_registry(&qh, ());
    event_queue.roundtrip(&mut state)?;
    event_queue.roundtrip(&mut state)?;

    let compositor = state
        .compositor
        .clone()
        .context("Wayland compositor missing wl_compositor")?;
    let surface = compositor.create_surface(&qh, ());

    // Keep shell handles alive for the duration of the session.
    let _shell_guard: Box<dyn std::any::Any> = match &target {
        RenderTarget::PreviewWindow { .. } => {
            let wm = state
                .xdg_wm_base
                .clone()
                .context("Wayland compositor missing xdg_wm_base")?;
            let xdg_surf = wm.get_xdg_surface(&surface, &qh, ());
            let toplevel = xdg_surf.get_toplevel(&qh, ());
            toplevel.set_title("OmaGlass 3DoF Preview (drag = look, R = recenter, Esc = quit)".into());
            toplevel.set_app_id("omaglass-preview".into());
            surface.commit();
            Box::new((xdg_surf, toplevel))
        }
        RenderTarget::GlassesOverlay { output_name } => {
            let layer_shell = state
                .layer_shell
                .clone()
                .context("Wayland compositor missing zwlr_layer_shell_v1")?;
            let wl_out = state
                .find_output(output_name)
                .with_context(|| format!("glasses Wayland output '{output_name}' not found"))?;
            let layer = layer_shell.get_layer_surface(
                &surface,
                Some(&wl_out),
                zwlr_layer_shell_v1::Layer::Overlay,
                "omaglass-xr".into(),
                &qh,
                (),
            );
            layer.set_anchor(
                zwlr_layer_surface_v1::Anchor::Top
                    | zwlr_layer_surface_v1::Anchor::Bottom
                    | zwlr_layer_surface_v1::Anchor::Left
                    | zwlr_layer_surface_v1::Anchor::Right,
            );
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(
                zwlr_layer_surface_v1::KeyboardInteractivity::None,
            );
            surface.commit();
            Box::new(layer)
        }
    };

    while !state.configured && !state.closed {
        event_queue.blocking_dispatch(&mut state)?;
    }
    if state.closed {
        return Ok(());
    }

    // Initialize EGL + OpenGL ES 3.0 on the Wayland surface.
    let egl_lib = unsafe { libloading::Library::new("libEGL.so.1") }
        .context("failed loading libEGL.so.1")?;
    let egl_inst = unsafe { egl::DynamicInstance::<egl::EGL1_4>::load_required_from(egl_lib) }
        .context("failed resolving EGL 1.4 symbols")?;

    let display_ptr = conn.backend().display_ptr() as *mut c_void;
    let egl_display = unsafe { egl_inst.get_display(display_ptr) }
        .context("eglGetDisplay failed for Wayland display")?;
    egl_inst.initialize(egl_display)?;
    egl_inst.bind_api(egl::OPENGL_ES_API)?;

    let cfg_attribs = [
        egl::SURFACE_TYPE,
        egl::WINDOW_BIT,
        egl::RED_SIZE,
        8,
        egl::GREEN_SIZE,
        8,
        egl::BLUE_SIZE,
        8,
        egl::ALPHA_SIZE,
        8,
        egl::DEPTH_SIZE,
        16,
        egl::RENDERABLE_TYPE,
        egl::OPENGL_ES3_BIT,
        egl::NONE,
    ];
    let egl_config = egl_inst
        .choose_first_config(egl_display, &cfg_attribs)?
        .context("no matching EGL ES3 config found")?;

    let ctx_attribs = [egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE];
    let egl_ctx = egl_inst.create_context(egl_display, egl_config, None, &ctx_attribs)?;

    let wl_egl_surface = WlEglSurface::new(
        surface.id(),
        state.width.max(1) as i32,
        state.height.max(1) as i32,
    )
    .context("WlEglSurface::new failed")?;
    let egl_surface = unsafe {
        egl_inst.create_window_surface(
            egl_display,
            egl_config,
            wl_egl_surface.ptr() as egl::NativeWindowType,
            None,
        )?
    };
    egl_inst.make_current(egl_display, Some(egl_surface), Some(egl_surface), Some(egl_ctx))?;
    let _ = egl_inst.swap_interval(egl_display, 1);

    let pipeline = unsafe { GlPipeline::new(&egl_inst)? };

    // Choose IMU backend: real Rokid HID in Glasses mode (with fallback), Mock in Preview mode.
    let mut rokid_imu: Option<RokidImu> = if !is_preview {
        match RokidImu::open_first() {
            Ok(imu) => Some(imu),
            Err(e) => {
                eprintln!("omaglassd: Rokid IMU unavailable ({e}), running fixed screen mode");
                None
            }
        }
    } else {
        None
    };

    let mut cfg = initial_cfg;
    let cfg_path = LayoutConfig::config_path();
    let mut last_cfg_mtime: Option<SystemTime> =
        std::fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let mut last_cfg_check = Instant::now();
    let mut last_state_write = Instant::now();
    let mut fps_counter = 0u32;
    let mut fps_timer = Instant::now();
    let mut measured_fps = 0.0f32;
    let mut orientation = Orientation::default();

    state.sync_capture_slots(&cfg);

    while !state.closed && !stop_flag.load(Ordering::Relaxed) {
        // Non-blocking Wayland event dispatch.
        let _ = conn.flush();
        if let Some(guard) = conn.prepare_read() {
            let _ = guard.read();
        }
        event_queue.dispatch_pending(&mut state)?;

        // Hot-reload layout.json if edited via Omarchy bar widget or CLI.
        if last_cfg_check.elapsed() >= Duration::from_millis(250) {
            last_cfg_check = Instant::now();
            if let Ok(mtime) = std::fs::metadata(&cfg_path).and_then(|m| m.modified())
                && Some(mtime) != last_cfg_mtime
            {
                last_cfg_mtime = Some(mtime);
                if let Ok(new_cfg) = LayoutConfig::load_or_create() {
                    cfg = new_cfg;
                    let _ = crate::hyprland::sync_virtual_monitors(&cfg);
                    let _ = event_queue.roundtrip(&mut state);
                    state.sync_capture_slots(&cfg);
                }
            } else {
                // Also bind newly appeared headless outputs once Hyprland publishes them.
                state.sync_capture_slots(&cfg);
            }
        }

        if state.resized {
            wl_egl_surface.resize(state.width.max(1) as i32, state.height.max(1) as i32, 0, 0);
            state.resized = false;
        }

        if state.recenter_requested || recenter_flag.swap(false, Ordering::Relaxed) {
            state.recenter_requested = false;
            state.mock_imu.recenter();
            if let Some(imu) = &mut rokid_imu {
                imu.recenter();
            }
        }

        // Poll 3DoF orientation.
        if cfg.dof_enabled {
            if let Some(imu) = &mut rokid_imu {
                if let Some(o) = imu.poll() {
                    orientation = o;
                }
            } else if let Some(o) = state.mock_imu.poll() {
                orientation = o;
            }
        } else {
            orientation = Orientation::default();
        }

        // Trigger async captures and upload any ready frames.
        state.request_next_captures(&qh);
        for slot in state.captures.values_mut() {
            unsafe { pipeline.upload_capture(slot) };
        }

        // Render 3D scene.
        let aspect = (state.width.max(1) as f32) / (state.height.max(1) as f32);
        let fov_deg = (cfg.fov_deg + state.fov_delta).clamp(25.0, 95.0);
        let proj = Mat4::perspective(fov_deg.to_radians(), aspect, 0.1, 30.0);
        let view = Mat4::head_view(orientation.yaw_deg, orientation.pitch_deg, orientation.roll_deg);
        let mvp = proj.mul(view);

        unsafe {
            let gl = &pipeline.gl;
            gl.viewport(0, 0, state.width as i32, state.height as i32);
            if is_preview {
                gl.clear_color(0.05, 0.06, 0.09, 1.0);
            } else {
                // Pure black = transparent on Micro-OLED AR glasses.
                gl.clear_color(0.0, 0.0, 0.0, 1.0);
            }
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);

            if is_preview {
                gl.use_program(Some(pipeline.grid_prog));
                let loc_mvp = gl.get_uniform_location(pipeline.grid_prog, "u_mvp");
                let loc_col = gl.get_uniform_location(pipeline.grid_prog, "u_color");
                gl.uniform_matrix_4_f32_slice(loc_mvp.as_ref(), false, &mvp.0);
                gl.uniform_4_f32(loc_col.as_ref(), 0.25, 0.35, 0.45, 0.35);
                gl.bind_vertex_array(Some(pipeline.grid_vao));
                gl.draw_arrays(glow::LINES, 0, pipeline.grid_vert_count);
            }

            gl.use_program(Some(pipeline.screen_prog));
            let loc_mvp = gl.get_uniform_location(pipeline.screen_prog, "u_mvp");
            let loc_tex = gl.get_uniform_location(pipeline.screen_prog, "u_tex");
            let loc_has = gl.get_uniform_location(pipeline.screen_prog, "u_has_tex");
            let loc_swiz = gl.get_uniform_location(pipeline.screen_prog, "u_swizzle_rb");
            let loc_yinv = gl.get_uniform_location(pipeline.screen_prog, "u_y_invert");
            let loc_acc = gl.get_uniform_location(pipeline.screen_prog, "u_accent");
            let loc_asp = gl.get_uniform_location(pipeline.screen_prog, "u_aspect");

            gl.uniform_matrix_4_f32_slice(loc_mvp.as_ref(), false, &mvp.0);
            gl.uniform_1_i32(loc_tex.as_ref(), 0);
            gl.bind_vertex_array(Some(pipeline.screen_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(pipeline.screen_vbo));

            for (idx, mon) in cfg.monitors.iter().filter(|m| m.enabled).enumerate() {
                let segs = if mon.curvature > 0.01 { 24 } else { 1 };
                let verts = build_monitor_mesh(mon, cfg.global_elevation_deg, segs);
                let vert_count = (verts.len() / 5) as i32;
                let bytes = std::slice::from_raw_parts(
                    verts.as_ptr() as *const u8,
                    verts.len() * std::mem::size_of::<f32>(),
                );
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::DYNAMIC_DRAW);

                let (has_tex, swizzle, y_invert) = match state.captures.get(&mon.output_name) {
                    Some(slot) if slot.gl_tex.is_some() => {
                        gl.active_texture(glow::TEXTURE0);
                        gl.bind_texture(glow::TEXTURE_2D, slot.gl_tex);
                        let swiz = slot
                            .shm_buf
                            .as_ref()
                            .map(|b| b.needs_rb_swizzle())
                            .unwrap_or(true);
                        (1, i32::from(swiz), i32::from(slot.y_invert))
                    }
                    _ => (0, 0, 0),
                };

                // Subtle distinct tint per screen bezel in preview; neutral white in glasses.
                let accent = if is_preview {
                    match idx % 4 {
                        0 => [0.42, 0.72, 0.96],
                        1 => [0.55, 0.88, 0.72],
                        2 => [0.95, 0.74, 0.45],
                        _ => [0.80, 0.58, 0.95],
                    }
                } else {
                    [0.35, 0.35, 0.35]
                };

                gl.uniform_1_i32(loc_has.as_ref(), has_tex);
                gl.uniform_1_i32(loc_swiz.as_ref(), swizzle);
                gl.uniform_1_i32(loc_yinv.as_ref(), y_invert);
                gl.uniform_3_f32(loc_acc.as_ref(), accent[0], accent[1], accent[2]);
                gl.uniform_1_f32(loc_asp.as_ref(), mon.aspect());

                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, vert_count);
            }
        }

        let _ = egl_inst.swap_buffers(egl_display, egl_surface);

        fps_counter += 1;
        if fps_timer.elapsed() >= Duration::from_secs(1) {
            measured_fps = (fps_counter as f32) / fps_timer.elapsed().as_secs_f32();
            fps_counter = 0;
            fps_timer = Instant::now();
        }

        if last_state_write.elapsed() >= Duration::from_millis(500) {
            last_state_write = Instant::now();
            let st = RuntimeState {
                mode: if is_preview {
                    SessionMode::Preview
                } else {
                    SessionMode::Glasses
                },
                daemon_pid: Some(std::process::id()),
                glasses_connected: rokid_imu.is_some() || !is_preview,
                glasses_model: rokid_imu.as_ref().map(|i| i.name().to_string()),
                glasses_output: match &target {
                    RenderTarget::GlassesOverlay { output_name } => Some(output_name.clone()),
                    _ => None,
                },
                imu_active: cfg.dof_enabled,
                active_outputs: cfg
                    .monitors
                    .iter()
                    .filter(|m| m.enabled)
                    .map(|m| m.output_name.clone())
                    .collect(),
                yaw_deg: (orientation.yaw_deg * 10.0).round() / 10.0,
                pitch_deg: (orientation.pitch_deg * 10.0).round() / 10.0,
                roll_deg: (orientation.roll_deg * 10.0).round() / 10.0,
                fps: (measured_fps * 10.0).round() / 10.0,
                last_error: None,
            };
            let _ = st.save();
        }

        std::thread::sleep(Duration::from_millis(2));
    }

    // Cleanup GL textures & EGL context gracefully.
    for slot in state.captures.values_mut() {
        if let Some(tex) = slot.gl_tex.take() {
            unsafe { pipeline.gl.delete_texture(tex) };
        }
    }
    let _ = egl_inst.make_current(egl_display, None, None, None);
    let _ = egl_inst.destroy_surface(egl_display, egl_surface);
    let _ = egl_inst.destroy_context(egl_display, egl_ctx);
    let _ = egl_inst.terminate(egl_display);
    Ok(())
}
