use std::cell::RefCell;
use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use gdk_pixbuf::Pixbuf;
use gtk4::glib;
use serde_json::json;
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_output, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{self, Layer},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity},
};

use crate::common::{
    center_offsets, crosshair_extent, default_config_path, default_socket_path, edit_config,
    expand_tilde, firing_progress, load_config, load_pixbuf, move_delta, parse_config_bytes,
    render_crosshair, Config, POSITION_LIMIT,
};

const OVERLAY_CANVAS_SIZE: i32 = 384;
use crate::control_server::{ControlDispatcher, ControlServer};
use crate::input::{PointerMonitor, ShortcutMonitor};

static TERMINATE_REQUESTED: AtomicBool = AtomicBool::new(false);
static mut SIGNAL_WAKE_FD: i32 = -1;

extern "C" fn on_unix_signal(_sig: libc::c_int) {
    TERMINATE_REQUESTED.store(true, Ordering::SeqCst);
    unsafe {
        if SIGNAL_WAKE_FD >= 0 {
            let b = [1u8];
            let _ = libc::write(SIGNAL_WAKE_FD, b.as_ptr() as *const libc::c_void, 1);
        }
    }
}

pub fn report_startup_error(message: &str) {
    eprintln!("Fatal: {message}");
    if let Ok(report_path) = env::var("_CROSSHAIRD_STARTUP_ERROR_FILE") {
        if !report_path.is_empty() {
            if let Ok(mut f) = OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(libc::O_NOFOLLOW)
                .mode(0o600)
                .open(&report_path)
            {
                let _ = f.write_all(message.as_bytes());
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
struct OutputInfo {
    global_name: u32,
    wl_output: Option<wl_output::WlOutput>,
    connector: String,
    logical_size: Option<(i32, i32)>,
    mode_size: Option<(i32, i32)>,
}

impl OutputInfo {
    fn geometry(&self) -> Option<(i32, i32)> {
        self.logical_size.or(self.mode_size)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct SurfaceLayout {
    size: i32,
    output_global: Option<u32>,
    margins: Option<(i32, i32)>,
}

struct ShmSlot {
    buffer: wl_buffer::WlBuffer,
    busy: bool,
}

struct ActiveOverlaySurface {
    id: u64,
    layout: SurfaceLayout,
    wl_surface: wl_surface::WlSurface,
    layer_surface: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    configured: bool,
    configured_size: (i32, i32),
    shm_file: Option<File>,
    shm_pool: Option<wl_shm_pool::WlShmPool>,
    slots: Vec<ShmSlot>,
    pool_stride: i32,
    pool_slot_bytes: usize,
}

impl ActiveOverlaySurface {
    fn destroy(mut self) {
        for slot in self.slots.drain(..) {
            slot.buffer.destroy();
        }
        if let Some(pool) = self.shm_pool.take() {
            pool.destroy();
        }
        self.layer_surface.destroy();
        self.wl_surface.destroy();
    }
}

struct WaylandState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    xdg_output_mgr: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    outputs: BTreeMap<u32, OutputInfo>,
    xdg_outputs: Vec<(u32, zxdg_output_v1::ZxdgOutputV1)>,
    next_surface_id: u64,
    active: Option<ActiveOverlaySurface>,
    needs_repaint: bool,
    closed_by_compositor: bool,
}

impl WaylandState {
    fn new() -> Self {
        Self {
            compositor: None,
            shm: None,
            layer_shell: None,
            xdg_output_mgr: None,
            outputs: BTreeMap::new(),
            xdg_outputs: Vec::new(),
            next_surface_id: 1,
            active: None,
            needs_repaint: false,
            closed_by_compositor: false,
        }
    }

    fn bind_xdg_outputs(&mut self, qh: &QueueHandle<Self>) {
        let Some(mgr) = self.xdg_output_mgr.as_ref() else {
            return;
        };
        for (&global_name, info) in &self.outputs {
            if self.xdg_outputs.iter().any(|(g, _)| *g == global_name) {
                continue;
            }
            if let Some(out) = info.wl_output.as_ref() {
                let xdg = mgr.get_xdg_output(out, qh, global_name);
                self.xdg_outputs.push((global_name, xdg));
            }
        }
    }

    fn find_output(&self, connector: &str) -> Option<&OutputInfo> {
        if !connector.is_empty() {
            for (idx, info) in self.outputs.values().enumerate() {
                let name = if info.connector.is_empty() {
                    format!("output-{idx}")
                } else {
                    info.connector.clone()
                };
                if name == connector {
                    return Some(info);
                }
            }
        }
        self.outputs.values().next()
    }

    fn compute_layout(&self, cfg: &Config) -> (SurfaceLayout, (i64, i64)) {
        let c = &cfg.crosshair;
        let actual_extent = crosshair_extent(c, &cfg.designer);
        let canvas_size = OVERLAY_CANVAS_SIZE.max(actual_extent);
        let has_center = c.center_x.is_some() || c.center_y.is_some();
        let target_info = self.find_output(&c.output);
        let geometry = target_info.and_then(|o| o.geometry());
        let position = center_offsets(c, geometry, actual_extent);

        let margins = if has_center && geometry.is_some() {
            let (gw, gh) = geometry.unwrap();
            if position != (0, 0) {
                Some((
                    (gw - canvas_size) / 2 + position.0 as i32,
                    (gh - canvas_size) / 2 + position.1 as i32,
                ))
            } else {
                None
            }
        } else if c.offset_x != 0 || c.offset_y != 0 {
            let delta = (canvas_size - actual_extent) / 2;
            Some((c.offset_x as i32 - delta, c.offset_y as i32 - delta))
        } else {
            None
        };

        let output_global = if !c.output.is_empty() {
            target_info.map(|o| o.global_name)
        } else {
            None
        };

        (
            SurfaceLayout {
                size: canvas_size,
                output_global,
                margins,
            },
            position,
        )
    }

    fn hide_surface(&mut self) {
        if let Some(active) = self.active.take() {
            active.destroy();
        }
    }

    fn ensure_surface(
        &mut self,
        qh: &QueueHandle<Self>,
        layout: SurfaceLayout,
    ) -> bool {
        if let Some(existing) = self.active.as_mut() {
            if existing.layout.output_global == layout.output_global
                && existing.layout.size == layout.size
            {
                if existing.layout.margins != layout.margins {
                    if let Some((left, top)) = layout.margins {
                        existing.layer_surface.set_anchor(Anchor::Top | Anchor::Left);
                        existing.layer_surface.set_margin(top, 0, 0, left);
                    } else {
                        existing.layer_surface.set_anchor(Anchor::empty());
                        existing.layer_surface.set_margin(0, 0, 0, 0);
                    }
                    existing.layout.margins = layout.margins;
                    if !existing.configured {
                        existing.wl_surface.commit();
                    }
                }
                return existing.configured;
            }
        }
        self.hide_surface();

        let (Some(compositor), Some(layer_shell)) = (&self.compositor, &self.layer_shell) else {
            return false;
        };

        let surface_id = self.next_surface_id;
        self.next_surface_id += 1;

        let wl_surface = compositor.create_surface(qh, ());
        let empty_region = compositor.create_region(qh, ());
        wl_surface.set_input_region(Some(&empty_region));
        empty_region.destroy();

        let wl_out = layout
            .output_global
            .and_then(|g| self.outputs.get(&g))
            .and_then(|o| o.wl_output.as_ref());

        let layer_surface = layer_shell.get_layer_surface(
            &wl_surface,
            wl_out,
            Layer::Overlay,
            "crosshair-w".to_string(),
            qh,
            surface_id,
        );

        layer_surface.set_size(layout.size as u32, layout.size as u32);
        if let Some((left, top)) = layout.margins {
            layer_surface.set_anchor(Anchor::Top | Anchor::Left);
            layer_surface.set_margin(top, 0, 0, left);
        } else {
            layer_surface.set_anchor(Anchor::empty());
        }
        layer_surface.set_exclusive_zone(-1);
        layer_surface.set_keyboard_interactivity(KeyboardInteractivity::None);
        wl_surface.commit();

        self.active = Some(ActiveOverlaySurface {
            id: surface_id,
            configured_size: (layout.size, layout.size),
            layout,
            wl_surface,
            layer_surface,
            configured: false,
            shm_file: None,
            shm_pool: None,
            slots: Vec::new(),
            pool_stride: 0,
            pool_slot_bytes: 0,
        });
        false
    }

    fn render_and_commit(
        &mut self,
        qh: &QueueHandle<Self>,
        cfg: &Config,
        pixbuf: Option<&Pixbuf>,
        firing: f64,
        visible: bool,
    ) {
        let Some(shm) = self.shm.clone() else { return };
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if !active.configured {
            return;
        }

        let (w, h) = (
            active.configured_size.0.max(4),
            active.configured_size.1.max(4),
        );
        let stride = w * 4;
        let slot_bytes = (stride as usize) * (h as usize);

        if active.shm_pool.is_none() || active.pool_slot_bytes != slot_bytes {
            for slot in active.slots.drain(..) {
                slot.buffer.destroy();
            }
            if let Some(pool) = active.shm_pool.take() {
                pool.destroy();
            }
            let total_bytes = slot_bytes * 3;
            let Some(file) = create_shm_file(total_bytes) else {
                return;
            };
            let pool = shm.create_pool(file.as_fd(), total_bytes as i32, qh, ());
            let mut new_slots = Vec::with_capacity(3);
            for idx in 0..3 {
                let buf = pool.create_buffer(
                    (idx * slot_bytes) as i32,
                    w,
                    h,
                    stride,
                    wl_shm::Format::Argb8888,
                    qh,
                    (active.id, idx),
                );
                new_slots.push(ShmSlot {
                    buffer: buf,
                    busy: false,
                });
            }
            active.shm_file = Some(file);
            active.shm_pool = Some(pool);
            active.slots = new_slots;
            active.pool_stride = stride;
            active.pool_slot_bytes = slot_bytes;
        }

        let slot_idx = active
            .slots
            .iter()
            .position(|s| !s.busy)
            .unwrap_or(0);

        if visible {
            let Ok(mut cairo_surface) = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h)
            else {
                return;
            };
            if let Ok(ctx) = cairo::Context::new(&cairo_surface) {
                render_crosshair(
                    &ctx,
                    w as f64,
                    h as f64,
                    &cfg.crosshair,
                    pixbuf,
                    true,
                    &cfg.designer,
                    firing,
                );
            }
            cairo_surface.flush();
            let Ok(pixels) = cairo_surface.data() else {
                return;
            };
            if let Some(file) = active.shm_file.as_mut() {
                use std::os::unix::fs::FileExt;
                let offset = (slot_idx * slot_bytes) as u64;
                if file.write_all_at(&pixels[..slot_bytes], offset).is_err() {
                    return;
                }
            }
        } else if let Some(file) = active.shm_file.as_mut() {
            use std::os::unix::fs::FileExt;
            let zeros = vec![0u8; slot_bytes];
            let offset = (slot_idx * slot_bytes) as u64;
            if file.write_all_at(&zeros, offset).is_err() {
                return;
            }
        }

        let slot = &mut active.slots[slot_idx];
        slot.busy = true;
        active.wl_surface.attach(Some(&slot.buffer), 0, 0);
        if active.wl_surface.version() >= 4 {
            active.wl_surface.damage_buffer(0, 0, w, h);
        } else {
            active.wl_surface.damage(0, 0, w, h);
        }
        active.wl_surface.commit();
        self.needs_repaint = false;
    }
}

fn create_shm_file(size: usize) -> Option<File> {
    let name = b"crosshair-w-shm\0";
    let fd = unsafe {
        libc::memfd_create(
            name.as_ptr() as *const libc::c_char,
            libc::MFD_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    let file = unsafe { File::from_raw_fd(fd) };
    if file.set_len(size as u64).is_err() {
        return None;
    }
    Some(file)
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandState {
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
                    state.compositor = Some(registry.bind(name, version.min(5), qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "zwlr_layer_shell_v1" => {
                    state.layer_shell = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "zxdg_output_manager_v1" => {
                    state.xdg_output_mgr = Some(registry.bind(name, version.min(3), qh, ()));
                    state.bind_xdg_outputs(qh);
                }
                "wl_output" => {
                    let out: wl_output::WlOutput =
                        registry.bind(name, version.min(4), qh, name);
                    state.outputs.insert(
                        name,
                        OutputInfo {
                            global_name: name,
                            wl_output: Some(out),
                            connector: String::new(),
                            logical_size: None,
                            mode_size: None,
                        },
                    );
                    state.bind_xdg_outputs(qh);
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(removed) = state.outputs.remove(&name) {
                    if let Some(o) = removed.wl_output {
                        if o.version() >= 3 {
                            o.release();
                        }
                    }
                }
                state.xdg_outputs.retain(|(g, xdg)| {
                    if *g == name {
                        xdg.destroy();
                        false
                    } else {
                        true
                    }
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: wl_compositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_region::WlRegion, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_region::WlRegion,
        _: wl_region::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, (u64, usize)> for WaylandState {
    fn event(
        state: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        &(surf_id, slot_idx): &(u64, usize),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            if let Some(active) = state.active.as_mut() {
                if active.id == surf_id {
                    if let Some(slot) = active.slots.get_mut(slot_idx) {
                        slot.busy = false;
                    }
                }
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for WaylandState {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        &global_name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(info) = state.outputs.get_mut(&global_name) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => {
                if info.connector.is_empty() {
                    info.connector = name;
                }
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                if let wayland_client::WEnum::Value(f) = flags {
                    if f.contains(wl_output::Mode::Current) && width > 0 && height > 0 {
                        info.mode_size = Some((width, height));
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_manager_v1::ZxdgOutputManagerV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &zxdg_output_manager_v1::ZxdgOutputManagerV1,
        _: zxdg_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for WaylandState {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        &global_name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(info) = state.outputs.get_mut(&global_name) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::Name { name } => {
                info.connector = name;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                if width > 0 && height > 0 {
                    info.logical_size = Some((width, height));
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_layer_shell_v1::ZwlrLayerShellV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &zwlr_layer_shell_v1::ZwlrLayerShellV1,
        _: zwlr_layer_shell_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, u64> for WaylandState {
    fn event(
        state: &mut Self,
        surface: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        &surf_id: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                surface.ack_configure(serial);
                if let Some(active) = state.active.as_mut() {
                    if active.id == surf_id {
                        let w = if width > 0 {
                            width as i32
                        } else {
                            active.layout.size
                        };
                        let h = if height > 0 {
                            height as i32
                        } else {
                            active.layout.size
                        };
                        active.configured_size = (w, h);
                        active.configured = true;
                        state.needs_repaint = true;
                    }
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                if state.active.as_ref().is_some_and(|a| a.id == surf_id) {
                    state.hide_surface();
                    state.closed_by_compositor = true;
                }
            }
            _ => {}
        }
    }
}

struct DaemonCore {
    config_path: PathBuf,
    cfg: Config,
    pixbuf: Option<Pixbuf>,
    pixbuf_key: Option<(String, i64)>,
    position: (i64, i64),
    visible: bool,
    right_held: bool,
    firing: f64,
    fired_at: Option<Instant>,
    firing_source: Option<glib::SourceId>,
    has_loaded_once: bool,
    conn: Connection,
    qh: QueueHandle<WaylandState>,
    wl_state: WaylandState,
    shortcuts: Option<ShortcutMonitor>,
    pointer: PointerMonitor,
    main_loop: glib::MainLoop,
}

impl DaemonCore {
    fn has_firing(cfg: &Config) -> bool {
        let (d, c) = (&cfg.designer, &cfg.crosshair);
        c.shape == "designer"
            && c.image.is_empty()
            && d.firing_duration > 0.0
            && (d.firing_bloom > 0 || (d.line_shape == "plus" && d.firing_shape == "t"))
    }

    fn effective_visible(&self) -> bool {
        let hidden_on_press = self.cfg.daemon.hide_on_right_click && self.right_held;
        self.visible && !hidden_on_press
    }

    fn sync_surface(&mut self) {
        let (layout, position) = self.wl_state.compute_layout(&self.cfg);
        self.position = position;
        let vis = self.effective_visible();

        if vis || self.wl_state.active.is_some() {
            let ready = self.wl_state.ensure_surface(&self.qh, layout);
            if ready {
                self.wl_state.render_and_commit(
                    &self.qh,
                    &self.cfg,
                    self.pixbuf.as_ref(),
                    self.firing,
                    vis,
                );
            }
        }
        let _ = self.conn.flush();
    }

    fn apply_config(&mut self, cfg: Config) -> Result<(), String> {
        let key = (cfg.crosshair.image.clone(), cfg.crosshair.size);
        let pb = if !key.0.is_empty() {
            if self.pixbuf_key.as_ref() == Some(&key) && self.pixbuf.is_some() {
                self.pixbuf.clone()
            } else {
                load_pixbuf(&key.0, key.1 as i32, !self.has_loaded_once)
            }
        } else {
            None
        };
        if self.has_loaded_once && !key.0.is_empty() && pb.is_none() {
            return Err(format!("could not load crosshair image {:?}", key.0));
        }

        self.cfg = cfg;
        self.pixbuf = pb;
        self.pixbuf_key = Some(key);
        self.has_loaded_once = true;

        if let Some(shortcuts) = &self.shortcuts {
            let accel = if self.cfg.daemon.global_shortcuts {
                self.cfg.daemon.toggle_shortcut.as_str()
            } else {
                ""
            };
            shortcuts.update(accel, "");
        }
        let need_pointer = self.cfg.daemon.hide_on_right_click || Self::has_firing(&self.cfg);
        self.pointer.update(need_pointer);
        self.sync_surface();
        Ok(())
    }

    fn nudge(&mut self, action: &str) {
        let Some((dx, dy)) = move_delta(action) else {
            return;
        };
        let wl_outputs = self.wl_state.outputs.clone();
        let res = edit_config(
            &self.config_path,
            |cfg| {
                let size = crosshair_extent(&cfg.crosshair, &cfg.designer);
                let geom = if !cfg.crosshair.output.is_empty() {
                    wl_outputs
                        .values()
                        .enumerate()
                        .find(|(idx, o)| {
                            let n = if o.connector.is_empty() {
                                format!("output-{idx}")
                            } else {
                                o.connector.clone()
                            };
                            n == cfg.crosshair.output
                        })
                        .and_then(|(_, o)| o.geometry())
                        .or_else(|| wl_outputs.values().next().and_then(|o| o.geometry()))
                } else {
                    wl_outputs.values().next().and_then(|o| o.geometry())
                };
                let (x, y) = center_offsets(&cfg.crosshair, geom, size);
                cfg.crosshair.center_x = Some((x + dx).clamp(-POSITION_LIMIT, POSITION_LIMIT));
                cfg.crosshair.center_y = Some((y + dy).clamp(-POSITION_LIMIT, POSITION_LIMIT));
            },
            None,
        );

        match res {
            Ok(updated) => {
                if let Err(e) = self.apply_config(updated) {
                    eprintln!("Could not move crosshair: {e}");
                }
            }
            Err(e) => {
                eprintln!("Could not move crosshair: {e}");
            }
        }
    }

    fn handle_command(rc: &Rc<RefCell<Self>>, command: &str) {
        let cmd = command.trim().to_ascii_lowercase();
        match cmd.as_str() {
            "show" | "hide" | "toggle" => {
                let mut core = rc.borrow_mut();
                core.visible = if cmd == "toggle" {
                    !core.visible
                } else {
                    cmd == "show"
                };
                core.sync_surface();
            }
            c if c.starts_with("move-") => {
                let dir = &c[5..];
                if move_delta(dir).is_some() {
                    rc.borrow_mut().nudge(dir);
                } else {
                    eprintln!("Unknown command: {cmd}");
                }
            }
            "reload" => {
                let path = rc.borrow().config_path.clone();
                match load_config(&path, true, false) {
                    Ok(cfg) => {
                        if let Err(e) = rc.borrow_mut().apply_config(cfg) {
                            eprintln!("Could not reload {}: {e}", path.display());
                        }
                    }
                    Err(e) => {
                        eprintln!("Could not reload {}: {e}", path.display());
                    }
                }
            }
            "quit" => {
                let mut core = rc.borrow_mut();
                core.visible = false;
                if let Some(s) = core.shortcuts.take() {
                    s.close();
                }
                core.pointer.close();
                if let Some(src) = core.firing_source.take() {
                    src.remove();
                }
                core.wl_state.hide_surface();
                let _ = core.conn.flush();
                core.main_loop.quit();
            }
            _ => {
                eprintln!("Unknown command: {cmd}");
            }
        }
    }

    fn on_mouse_button(rc: &Rc<RefCell<Self>>, button: u8, pressed: bool) {
        let mut start_timer = false;
        {
            let mut core = rc.borrow_mut();
            if button == 3 {
                core.right_held = pressed;
                if core.cfg.daemon.hide_on_right_click {
                    core.sync_surface();
                }
            } else if button == 1 && pressed && core.visible && Self::has_firing(&core.cfg) {
                core.fired_at = Some(Instant::now());
                if core.firing_source.is_none() {
                    start_timer = true;
                }
            }
        }
        if start_timer {
            let weak = Rc::downgrade(rc);
            let src = glib::timeout_add_local(Duration::from_millis(16), move || {
                let Some(rc_strong) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let mut core = rc_strong.borrow_mut();
                let elapsed = core
                    .fired_at
                    .map(|t| t.elapsed().as_secs_f64())
                    .unwrap_or(999.0);
                let progress = firing_progress(&core.cfg.designer, elapsed);
                core.firing = progress.unwrap_or(0.0);
                let vis = core.effective_visible();
                if vis {
                    let qh = core.qh.clone();
                    let cfg = core.cfg.clone();
                    let pb = core.pixbuf.clone();
                    let f = core.firing;
                    core.wl_state
                        .render_and_commit(&qh, &cfg, pb.as_ref(), f, true);
                    let _ = core.conn.flush();
                }
                if progress.is_none() {
                    core.firing_source = None;
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
            rc.borrow_mut().firing_source = Some(src);
        }
    }

    fn collect_status(&self) -> Vec<u8> {
        let shortcuts_status = self
            .shortcuts
            .as_ref()
            .map(|s| s.status())
            .unwrap_or_else(|| "Global shortcuts are off.".to_string());
        let active_actions: Vec<String> = self
            .shortcuts
            .as_ref()
            .map(|s| s.active_actions().into_iter().collect())
            .unwrap_or_default();
        let val = json!({
            "visible": self.visible,
            "position": [self.position.0, self.position.1],
            "shortcuts": shortcuts_status,
            "global_actions": active_actions,
            "pointer": self.pointer.status(),
        });
        format!("{val}\n").into_bytes()
    }
}

struct GlibDaemonDispatcher {
    context: glib::MainContext,
}

thread_local! {
    static DAEMON_INSTANCE: RefCell<Option<Rc<RefCell<DaemonCore>>>> = const { RefCell::new(None) };
}

impl ControlDispatcher for GlibDaemonDispatcher {
    fn dispatch(&self, task: Box<dyn FnOnce() + Send>) {
        self.context.invoke(task);
    }

    fn collect_status(&self) -> Vec<u8> {
        DAEMON_INSTANCE.with(|cell| {
            if let Some(rc) = cell.borrow().as_ref() {
                rc.borrow().collect_status()
            } else {
                Vec::new()
            }
        })
    }

    fn handle_command(&self, command: &str) {
        let cmd = command.to_string();
        DAEMON_INSTANCE.with(|cell| {
            let rc_opt = cell.borrow().clone();
            if let Some(rc) = rc_opt {
                DaemonCore::handle_command(&rc, &cmd);
            }
        });
    }

    fn handle_live_config(&self, toml_bytes: &[u8]) -> bool {
        let Ok(cfg) = parse_config_bytes(toml_bytes) else {
            return false;
        };
        DAEMON_INSTANCE.with(|cell| {
            let rc_opt = cell.borrow().clone();
            if let Some(rc) = rc_opt {
                rc.borrow_mut().apply_config(cfg).is_ok()
            } else {
                false
            }
        })
    }
}

pub fn run_daemon(config_path: PathBuf, socket_path: PathBuf) -> i32 {
    if let Ok(backend) = env::var("GDK_BACKEND") {
        if !backend.is_empty() && !backend.to_ascii_lowercase().contains("wayland") {
            report_startup_error(&format!(
                "Connected to display backend '{backend}', not Wayland. Start the overlay from a native Wayland session."
            ));
            return 1;
        }
    }

    // Initialize GTK/GDK keymap tables if possible (ignore failure in headless wayland without GTK display).
    let _ = gtk4::init();

    let conn = match Connection::connect_to_env() {
        Ok(c) => c,
        Err(e) => {
            report_startup_error(&format!(
                "Could not connect to a native Wayland display ({e}). Start the overlay from a native Wayland session."
            ));
            return 1;
        }
    };

    let mut event_queue: EventQueue<WaylandState> = conn.new_event_queue();
    let qh = event_queue.handle();
    let mut wl_state = WaylandState::new();
    let _registry = conn.display().get_registry(&qh, ());

    if let Err(e) = event_queue.roundtrip(&mut wl_state) {
        report_startup_error(&format!("Wayland roundtrip failed: {e}"));
        return 1;
    }
    let _ = event_queue.roundtrip(&mut wl_state);

    if wl_state.layer_shell.is_none() {
        report_startup_error(
            "The compositor does not advertise wlr-layer-shell (zwlr_layer_shell_v1). Use a compositor that supports layer-shell.",
        );
        return 1;
    }

    let main_context = glib::MainContext::default();
    let main_loop = glib::MainLoop::new(Some(&main_context), false);

    let dispatcher = Arc::new(GlibDaemonDispatcher {
        context: main_context.clone(),
    });
    let mut control_server = ControlServer::new(socket_path, dispatcher);
    if let Err(e) = control_server.start() {
        report_startup_error(&format!("Could not start the control socket: {e}"));
        return 1;
    }

    let cfg = load_config(&config_path, false, true).unwrap_or_default();
    let start_visible = cfg.daemon.start_visible;

    let ctx_mouse = main_context.clone();
    let pointer = PointerMonitor::new(move |btn, pressed| {
        ctx_mouse.invoke(move || {
            DAEMON_INSTANCE.with(|cell| {
                let rc_opt = cell.borrow().clone();
                if let Some(rc) = rc_opt {
                    DaemonCore::on_mouse_button(&rc, btn, pressed);
                }
            });
        });
    });

    let core_rc = Rc::new(RefCell::new(DaemonCore {
        config_path,
        cfg: Config::default(),
        pixbuf: None,
        pixbuf_key: None,
        position: (0, 0),
        visible: start_visible,
        right_held: false,
        firing: 0.0,
        fired_at: None,
        firing_source: None,
        has_loaded_once: false,
        conn: conn.clone(),
        qh: qh.clone(),
        wl_state,
        shortcuts: None,
        pointer,
        main_loop: main_loop.clone(),
    }));

    let weak_sc = Rc::downgrade(&core_rc);
    let shortcuts = ShortcutMonitor::new(
        move |action| {
            if let Some(rc) = weak_sc.upgrade() {
                let cmd = if action == "toggle" {
                    "toggle".to_string()
                } else {
                    format!("move-{action}")
                };
                DaemonCore::handle_command(&rc, &cmd);
            }
        },
        "crosshair-w",
    );
    core_rc.borrow_mut().shortcuts = Some(shortcuts);

    let _ = core_rc.borrow_mut().apply_config(cfg);

    DAEMON_INSTANCE.with(|cell| {
        *cell.borrow_mut() = Some(Rc::clone(&core_rc));
    });

    // Set up Wayland event queue + signal watcher thread that wakes glib::MainLoop cleanly.
    let event_queue_rc = Rc::new(RefCell::new(event_queue));
    let mut stop_pipe = [0i32; 2];
    let has_pipe =
        unsafe { libc::pipe2(stop_pipe.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } == 0;

    let mut sig_pipe = [0i32; 2];
    let has_sig_pipe =
        unsafe { libc::pipe2(sig_pipe.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } == 0;
    if has_sig_pipe {
        TERMINATE_REQUESTED.store(false, Ordering::SeqCst);
        unsafe {
            SIGNAL_WAKE_FD = sig_pipe[1];
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_unix_signal as *const () as usize;
            libc::sigemptyset(&mut sa.sa_mask);
            sa.sa_flags = libc::SA_RESTART;
            libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
            libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        }
    }

    let wl_fd = conn.as_fd().as_raw_fd();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop_flag);
    let ctx_wl = main_context.clone();

    let _eq_local = Rc::clone(&event_queue_rc);
    let _ = fs::metadata("."); // keep unused import warnings away

    let watcher = if has_pipe {
        let stop_r = stop_pipe[0];
        let sig_r = if has_sig_pipe { sig_pipe[0] } else { -1 };
        Some(thread::spawn(move || {
            while !stop_worker.load(Ordering::SeqCst) {
                let mut fds = vec![
                    libc::pollfd {
                        fd: stop_r,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: wl_fd,
                        events: libc::POLLIN | libc::POLLERR | libc::POLLHUP,
                        revents: 0,
                    },
                ];
                if sig_r >= 0 {
                    fds.push(libc::pollfd {
                        fd: sig_r,
                        events: libc::POLLIN,
                        revents: 0,
                    });
                }

                let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
                if rc <= 0 || stop_worker.load(Ordering::SeqCst) {
                    continue;
                }
                if fds[0].revents != 0 {
                    break;
                }
                if sig_r >= 0 && fds[2].revents != 0 {
                    let mut drain = [0u8; 16];
                    unsafe {
                        let _ = libc::read(sig_r, drain.as_mut_ptr() as *mut libc::c_void, 16);
                    }
                    ctx_wl.invoke(|| {
                        DAEMON_INSTANCE.with(|cell| {
                            let rc_opt = cell.borrow().clone();
                            if let Some(rc) = rc_opt {
                                DaemonCore::handle_command(&rc, "quit");
                            }
                        });
                    });
                    break;
                }
                if fds[1].revents != 0 {
                    let (ack_tx, ack_rx) = mpsc::channel::<bool>();
                    ctx_wl.invoke(move || {
                        let alive = DAEMON_INSTANCE.with(|cell| cell.borrow().is_some());
                        let _ = ack_tx.send(alive);
                    });
                    // Also trigger main-thread Wayland pump via idle callback:
                    let _ = ack_rx.recv_timeout(Duration::from_secs(2));
                }
            }
        }))
    } else {
        None
    };

    // Main-thread periodic/event-driven Wayland dispatch source:
    // Note: since the watcher thread wakes MainContext whenever wl_fd has POLLIN,
    // attaching a lightweight prepare/check or idle pump processes events immediately!
    // Even better: let's pump Wayland inside a MainContext source or whenever woken!
    let eq_pump = Rc::clone(&event_queue_rc);
    let core_pump = Rc::clone(&core_rc);
    let pump_wayland = move || {
        let mut core = core_pump.borrow_mut();
        let _ = core.conn.flush();
        if let Some(guard) = eq_pump.borrow().prepare_read() {
            let _ = guard.read();
        }
        let vis = core.effective_visible();
        let DaemonCore {
            ref mut wl_state,
            ref qh,
            ref cfg,
            ref pixbuf,
            firing,
            ref conn,
            ref main_loop,
            ..
        } = *core;
        if eq_pump.borrow_mut().dispatch_pending(wl_state).is_err() {
            main_loop.quit();
            return;
        }
        if wl_state.needs_repaint {
            wl_state.render_and_commit(qh, cfg, pixbuf.as_ref(), firing, vis);
            let _ = conn.flush();
        }
        if wl_state.closed_by_compositor {
            wl_state.closed_by_compositor = false;
        }
    };

    // Initial pump for initial surface Configure:
    {
        let mut eq = event_queue_rc.borrow_mut();
        let mut core = core_rc.borrow_mut();
        let vis = core.effective_visible();
        if vis {
            let DaemonCore {
                ref mut wl_state,
                ref qh,
                ref cfg,
                ref pixbuf,
                firing,
                ref conn,
                ..
            } = *core;
            let _ = eq.roundtrip(wl_state);
            if wl_state.needs_repaint {
                wl_state.render_and_commit(qh, cfg, pixbuf.as_ref(), firing, vis);
                let _ = conn.flush();
            }
        }
    }

    // Replace watcher invoke with direct main-thread pump on wl_fd readiness!
    // Let's wire a channel from watcher -> main thread via invoke_local:
    if let Some(old_watcher) = watcher {
        stop_flag.store(true, Ordering::SeqCst);
        let b = [1u8];
        unsafe {
            let _ = libc::write(stop_pipe[1], b.as_ptr() as *const libc::c_void, 1);
        }
        let _ = old_watcher.join();
    }
    let mut stop_pipe2 = [0i32; 2];
    let has_pipe2 =
        unsafe { libc::pipe2(stop_pipe2.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } == 0;
    if has_pipe {
        unsafe {
            libc::close(stop_pipe[0]);
            libc::close(stop_pipe[1]);
        }
    }

    let stop_flag2 = Arc::new(AtomicBool::new(false));
    let stop_w2 = Arc::clone(&stop_flag2);
    let ctx_wl2 = main_context.clone();

    thread_local! {
        static WL_PUMP: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    }
    WL_PUMP.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(pump_wayland));
    });

    let watcher2 = if has_pipe2 {
        let stop_r = stop_pipe2[0];
        let sig_r = if has_sig_pipe { sig_pipe[0] } else { -1 };
        Some(thread::spawn(move || {
            while !stop_w2.load(Ordering::SeqCst) {
                let mut fds = vec![
                    libc::pollfd {
                        fd: stop_r,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: wl_fd,
                        events: libc::POLLIN | libc::POLLERR | libc::POLLHUP,
                        revents: 0,
                    },
                ];
                if sig_r >= 0 {
                    fds.push(libc::pollfd {
                        fd: sig_r,
                        events: libc::POLLIN,
                        revents: 0,
                    });
                }
                let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
                if rc <= 0 || stop_w2.load(Ordering::SeqCst) {
                    continue;
                }
                if fds[0].revents != 0 {
                    break;
                }
                if sig_r >= 0 && fds[2].revents != 0 {
                    let mut drain = [0u8; 16];
                    unsafe {
                        let _ = libc::read(sig_r, drain.as_mut_ptr() as *mut libc::c_void, 16);
                    }
                    ctx_wl2.invoke(|| {
                        DAEMON_INSTANCE.with(|cell| {
                            let rc_opt = cell.borrow().clone();
                            if let Some(rc) = rc_opt {
                                DaemonCore::handle_command(&rc, "quit");
                            }
                        });
                    });
                    break;
                }
                if fds[1].revents != 0 {
                    let (done_tx, done_rx) = mpsc::channel::<()>();
                    ctx_wl2.invoke(move || {
                        WL_PUMP.with(|p| {
                            if let Some(f) = p.borrow().as_ref() {
                                f();
                            }
                        });
                        let _ = done_tx.send(());
                    });
                    let _ = done_rx.recv_timeout(Duration::from_secs(2));
                }
            }
        }))
    } else {
        None
    };

    main_loop.run();

    stop_flag2.store(true, Ordering::SeqCst);
    if has_pipe2 {
        let b = [1u8];
        unsafe {
            let _ = libc::write(stop_pipe2[1], b.as_ptr() as *const libc::c_void, 1);
        }
    }
    if let Some(h) = watcher2 {
        let _ = h.join();
    }
    if has_pipe2 {
        unsafe {
            libc::close(stop_pipe2[0]);
            libc::close(stop_pipe2[1]);
        }
    }
    if has_sig_pipe {
        unsafe {
            SIGNAL_WAKE_FD = -1;
            libc::close(sig_pipe[0]);
            libc::close(sig_pipe[1]);
        }
    }

    WL_PUMP.with(|p| {
        *p.borrow_mut() = None;
    });
    DAEMON_INSTANCE.with(|cell| {
        if let Some(rc) = cell.borrow_mut().take() {
            let mut core = rc.borrow_mut();
            if let Some(s) = core.shortcuts.take() {
                s.close();
            }
            core.pointer.close();
            core.wl_state.hide_surface();
            let _ = core.conn.flush();
        }
    });
    control_server.stop();
    0
}

pub fn run_cli() -> i32 {
    let mut config_path = default_config_path();
    let mut socket_path = default_socket_path();

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-V" | "--version" => {
                println!("crosshaird 1.0");
                return 0;
            }
            "-h" | "--help" => {
                println!(
                    "Usage: crosshaird [--config PATH] [--socket PATH]\n\n\
                     Crosshair W v1.0 native Wayland overlay daemon\n\n\
                     Options:\n  \
                       --config PATH   Configuration file path\n  \
                       --socket PATH   Unix control socket path\n  \
                       -V, --version   Show version information\n  \
                       -h, --help      Show this help message"
                );
                return 0;
            }
            "--config" => {
                let Some(val) = args.next() else {
                    eprintln!("Error: --config requires a path argument");
                    return 2;
                };
                config_path = expand_tilde(&val);
            }
            s if s.starts_with("--config=") => {
                config_path = expand_tilde(&s["--config=".len()..]);
            }
            "--socket" => {
                let Some(val) = args.next() else {
                    eprintln!("Error: --socket requires a path argument");
                    return 2;
                };
                socket_path = expand_tilde(&val);
            }
            s if s.starts_with("--socket=") => {
                socket_path = expand_tilde(&s["--socket=".len()..]);
            }
            other => {
                eprintln!("Unknown argument: {other}");
                return 2;
            }
        }
    }

    run_daemon(config_path, socket_path)
}
