#![allow(deprecated)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use cairo::{Format, ImageSurface, SvgSurface};
use gdk_pixbuf::Pixbuf;
use gtk4::accessible::Property as AccessibleProperty;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4::{
    Adjustment, AlertDialog, Align, Application, ApplicationWindow, Box as GBox, Button,
    CheckButton, ColorDialog, CssProvider, DrawingArea, DropDown, DropTarget, Entry,
    EventControllerFocus, EventControllerKey, FileChooserAction, FileChooserNative, FileFilter,
    FlowBox, FlowBoxChild, GestureClick, InputPurpose, Label, MenuButton, Orientation, Overlay,
    PolicyType, Popover, PropagationPhase, ResponseType, Scale, ScrolledWindow, SearchEntry,
    SelectionMode, Separator, SpinButton, Stack, StringList, ToggleButton, Window, WindowHandle,
};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::common::{
    backup_config, center_offsets, crosshair_extent, daemon_is_running, decode_image_bundle,
    default_config_path, default_socket_path, design_choices, design_range, dump_portable_toml,
    edit_config, encode_image_bundle, expand_tilde, find_gdk_monitor, firing_progress,
    format_monitor_res, get_control_state, hex_to_rgba, load_config, load_pixbuf, move_delta,
    parse_monitor_res, render_crosshair, save_portable_config, send_control_command,
    send_live_config, Config, ControlState, CrosshairConfig, DesignerConfig, POSITION_LIMIT,
    SUPPORTED_LANGUAGES,
};
use crate::i18n::translate;
use crate::icon_helper::{
    apply_window_icon, ensure_desktop_icon_registered, push_toplevel_icons, APP_ID, APP_NAME,
};
use crate::input::portal_trigger;
use crate::system_integration::{
    is_boot_autostart_enabled, sync_boot_autostart, TrayAction, TrayIconHandle,
};
use crate::ui::{icon, load_theme, paint_preview_backdrop, styled};

pub const PAGES: &[(&str, &str)] = &[
    ("explore", "Explore"),
    ("saved", "Saved"),
    ("designer", "Designer"),
    ("position", "Position / Toggle"),
    ("options", "Options"),
];

pub const EXPLORE_FILTERS: &[&str] = &[
    "All", "Cross", "Dot", "T-Shape", "Diagonal", "Chevron", "Outlined", "Bloom",
];

const IMAGE_MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/bmp",
    "image/svg+xml",
];

fn shape_label(choice: &str) -> &'static str {
    match choice {
        "square" => "Square",
        "diamond" => "Diamond",
        "circle" => "Circle",
        "t" => "T-shape",
        "plus" => "Cross",
        "x" => "Diagonal cross",
        "chevron" => "Chevron",
        "rectangle" => "Flat ends",
        "triangle" => "Pointed ends",
        _ => "Shape",
    }
}

pub struct PresetEntry {
    pub name: &'static str,
    pub description: &'static str,
    pub tags: &'static [&'static str],
    pub design: DesignerConfig,
}

pub fn builtin_presets() -> Vec<PresetEntry> {
    let mk = |name: &'static str,
              description: &'static str,
              tags: &'static [&'static str],
              f: fn(&mut DesignerConfig)|
     -> PresetEntry {
        let mut d = DesignerConfig::default();
        d.name = name.to_string();
        f(&mut d);
        PresetEntry {
            name,
            description,
            tags,
            design: d,
        }
    };

    vec![
        mk("Sick", "Cyan cross", &["Cross"], |_| {}),
        mk("Precision", "White center dot", &["Dot"], |d| {
            d.dot_shape = "circle".into();
            d.dot_diameter = 4;
            d.dot_color = "#FFFFFF".into();
            d.dot_opacity = 1.0;
            d.line_opacity = 0.0;
        }),
        mk("Classic", "Compact green cross", &["Cross"], |d| {
            d.line_color = "#60FF57".into();
            d.line_length = 6;
            d.line_thickness = 2;
            d.line_offset = 3;
            d.line_opacity = 1.0;
        }),
        mk("Open T", "Warm T-shape", &["T-Shape"], |d| {
            d.line_shape = "t".into();
            d.line_color = "#FFAA42".into();
            d.line_opacity = 1.0;
            d.line_thickness = 2;
            d.line_offset = 3;
        }),
        mk("Chevron", "Angled tips", &["Chevron"], |d| {
            d.line_shape = "chevron".into();
            d.line_tip = "triangle".into();
            d.line_color = "#FA6D86".into();
            d.line_length = 13;
            d.line_thickness = 4;
            d.line_offset = 1;
            d.line_opacity = 1.0;
        }),
        mk("Four Corners", "Diagonal cross", &["Diagonal"], |d| {
            d.line_shape = "x".into();
            d.line_color = "#B7ACFF".into();
            d.line_opacity = 1.0;
            d.line_length = 7;
            d.line_offset = 5;
            d.line_thickness = 2;
        }),
        mk(
            "Contrast",
            "White cross with black outline",
            &["Cross", "Outlined"],
            |d| {
                d.line_color = "#FFFFFF".into();
                d.line_opacity = 1.0;
                d.line_thickness = 2;
                d.outline_target = "both".into();
                d.outline_thickness = 2;
            },
        ),
        mk("Pulse", "Cyan with firing bloom", &["Cross", "Bloom"], |d| {
            d.firing_bloom = 10;
            d.firing_delay = 0.0;
            d.firing_shape = "plus".into();
        }),
        mk("TenZ", "Tight cyan 1-4-2-2", &["Cross"], |d| {
            d.line_color = "#00E5FF".into();
            d.line_opacity = 1.0;
            d.line_length = 4;
            d.line_thickness = 2;
            d.line_offset = 2;
        }),
        mk(
            "Demon1",
            "Crisp white outlined cross",
            &["Cross", "Outlined"],
            |d| {
                d.line_color = "#FFFFFF".into();
                d.line_opacity = 1.0;
                d.line_length = 3;
                d.line_thickness = 2;
                d.line_offset = 2;
                d.outline_target = "lines".into();
                d.outline_thickness = 1;
            },
        ),
        mk("s1mple", "Tight dot + mini cross", &["Cross", "Dot"], |d| {
            d.dot_shape = "square".into();
            d.dot_opacity = 1.0;
            d.dot_diameter = 2;
            d.dot_color = "#00FFAA".into();
            d.line_color = "#00FFAA".into();
            d.line_opacity = 1.0;
            d.line_length = 2;
            d.line_thickness = 1;
            d.line_offset = 4;
        }),
        mk("NiKo", "Ultra-small cyan cross", &["Cross"], |d| {
            d.line_color = "#00FFFF".into();
            d.line_opacity = 1.0;
            d.line_length = 3;
            d.line_thickness = 1;
            d.line_offset = 1;
        }),
        mk("ZywOo", "Clean green gapless", &["Cross"], |d| {
            d.line_color = "#4CFF4C".into();
            d.line_opacity = 1.0;
            d.line_length = 5;
            d.line_thickness = 2;
            d.line_offset = 0;
        }),
        mk(
            "Yay Dot",
            "Outlined headshot dot",
            &["Dot", "Outlined"],
            |d| {
                d.dot_shape = "circle".into();
                d.dot_opacity = 1.0;
                d.dot_diameter = 4;
                d.dot_color = "#FFFFFF".into();
                d.line_opacity = 0.0;
                d.outline_target = "dot".into();
                d.outline_thickness = 1;
            },
        ),
        mk("Scream", "Cyan pixel dot", &["Dot"], |d| {
            d.dot_shape = "square".into();
            d.dot_opacity = 1.0;
            d.dot_diameter = 3;
            d.dot_color = "#00FFFF".into();
            d.line_opacity = 0.0;
        }),
        mk(
            "Ruby Diamond",
            "Sharp red diamond dot",
            &["Dot", "Outlined"],
            |d| {
                d.dot_shape = "diamond".into();
                d.dot_opacity = 1.0;
                d.dot_diameter = 6;
                d.dot_color = "#FF3355".into();
                d.line_opacity = 0.0;
                d.outline_target = "dot".into();
                d.outline_thickness = 1;
            },
        ),
        mk(
            "Cobalt W",
            "Signature Crosshair W blue",
            &["Cross", "Dot", "Outlined"],
            |d| {
                d.dot_shape = "circle".into();
                d.dot_opacity = 0.9;
                d.dot_diameter = 2;
                d.dot_color = "#FFFFFF".into();
                d.line_color = "#3B82F6".into();
                d.line_opacity = 1.0;
                d.line_length = 6;
                d.line_thickness = 2;
                d.line_offset = 3;
                d.outline_target = "both".into();
                d.outline_thickness = 1;
            },
        ),
        mk(
            "Headhunter T",
            "Clear top view for headshots",
            &["T-Shape", "Outlined"],
            |d| {
                d.line_shape = "t".into();
                d.line_color = "#00FF88".into();
                d.line_opacity = 1.0;
                d.line_length = 6;
                d.line_thickness = 2;
                d.line_offset = 2;
                d.outline_target = "lines".into();
                d.outline_thickness = 1;
            },
        ),
        mk(
            "Tactical T",
            "T-reticle with center dot",
            &["T-Shape", "Dot"],
            |d| {
                d.dot_shape = "square".into();
                d.dot_opacity = 1.0;
                d.dot_diameter = 2;
                d.dot_color = "#FFEE55".into();
                d.line_shape = "t".into();
                d.line_color = "#FFEE55".into();
                d.line_opacity = 0.9;
                d.line_length = 7;
                d.line_thickness = 2;
                d.line_offset = 4;
            },
        ),
        mk(
            "Recoil T",
            "Reactive T-shape bloom",
            &["T-Shape", "Bloom"],
            |d| {
                d.line_shape = "t".into();
                d.line_color = "#5CA0FF".into();
                d.line_opacity = 1.0;
                d.line_length = 6;
                d.line_thickness = 2;
                d.line_offset = 3;
                d.firing_bloom = 8;
                d.firing_duration = 0.25;
                d.firing_delay = 0.0;
            },
        ),
        mk(
            "Hitmarker",
            "Crisp diagonal X",
            &["Diagonal", "Outlined"],
            |d| {
                d.line_shape = "x".into();
                d.line_color = "#FFFFFF".into();
                d.line_opacity = 0.95;
                d.line_length = 6;
                d.line_thickness = 2;
                d.line_offset = 4;
                d.outline_target = "lines".into();
                d.outline_thickness = 1;
            },
        ),
        mk(
            "Viper X",
            "Pointed emerald X",
            &["Diagonal"],
            |d| {
                d.line_shape = "x".into();
                d.line_tip = "triangle".into();
                d.line_color = "#22FF88".into();
                d.line_opacity = 1.0;
                d.line_length = 8;
                d.line_thickness = 3;
                d.line_offset = 3;
            },
        ),
        mk(
            "Plasma X",
            "Expanding diagonal reticle",
            &["Diagonal", "Bloom"],
            |d| {
                d.line_shape = "x".into();
                d.line_color = "#60A5FA".into();
                d.line_opacity = 1.0;
                d.line_length = 6;
                d.line_thickness = 2;
                d.line_offset = 3;
                d.firing_shape = "plus".into();
                d.firing_bloom = 9;
                d.firing_duration = 0.3;
                d.firing_delay = 0.0;
            },
        ),
        mk(
            "ACOG",
            "Tactical red chevron",
            &["Chevron", "Outlined"],
            |d| {
                d.line_shape = "chevron".into();
                d.line_tip = "rectangle".into();
                d.line_color = "#FF3B3B".into();
                d.line_opacity = 1.0;
                d.line_length = 9;
                d.line_thickness = 3;
                d.line_offset = 0;
                d.outline_target = "lines".into();
                d.outline_thickness = 1;
            },
        ),
        mk(
            "Predator",
            "Amber chevron with center dot",
            &["Chevron", "Dot"],
            |d| {
                d.dot_shape = "circle".into();
                d.dot_opacity = 1.0;
                d.dot_diameter = 3;
                d.dot_color = "#FFB833".into();
                d.line_shape = "chevron".into();
                d.line_tip = "triangle".into();
                d.line_color = "#FFB833".into();
                d.line_opacity = 0.9;
                d.line_length = 10;
                d.line_thickness = 3;
                d.line_offset = 4;
            },
        ),
        mk(
            "Falcon",
            "Sleek ice-blue chevron",
            &["Chevron", "Bloom"],
            |d| {
                d.line_shape = "chevron".into();
                d.line_tip = "triangle".into();
                d.line_color = "#7CC4FF".into();
                d.line_opacity = 1.0;
                d.line_length = 11;
                d.line_thickness = 3;
                d.line_offset = 2;
                d.firing_bloom = 6;
                d.firing_delay = 0.0;
            },
        ),
        mk("Box Reticle", "Hollow square frame", &["Cross", "Outlined"], |d| {
            d.dot_shape = "square".into();
            d.dot_opacity = 0.01;
            d.dot_diameter = 8;
            d.dot_color = "#FFFFFF".into();
            d.line_opacity = 0.0;
            d.outline_target = "dot".into();
            d.outline_thickness = 2;
            d.outline_color = "#00FFCC".into();
        }),
        mk("Halo Ring", "Clean circular ring", &["Dot", "Outlined"], |d| {
            d.dot_shape = "circle".into();
            d.dot_opacity = 0.01;
            d.dot_diameter = 12;
            d.dot_color = "#FFFFFF".into();
            d.line_opacity = 0.0;
            d.outline_target = "dot".into();
            d.outline_thickness = 2;
            d.outline_color = "#3B82F6".into();
        }),
        mk(
            "Dynamic Pro",
            "Plus-to-T bloom on fire",
            &["Cross", "Bloom", "Outlined"],
            |d| {
                d.line_color = "#7CFF6B".into();
                d.line_opacity = 1.0;
                d.line_length = 5;
                d.line_thickness = 2;
                d.line_offset = 3;
                d.outline_target = "lines".into();
                d.outline_thickness = 1;
                d.firing_shape = "t".into();
                d.firing_bloom = 12;
                d.firing_duration = 0.35;
                d.firing_delay = 0.0;
            },
        ),
        mk(
            "Scattergun",
            "Wide shotgun spread cross",
            &["Cross", "Bloom"],
            |d| {
                d.dot_shape = "circle".into();
                d.dot_opacity = 0.85;
                d.dot_diameter = 3;
                d.dot_color = "#FFFFFF".into();
                d.line_color = "#FFFFFF".into();
                d.line_opacity = 0.85;
                d.line_length = 6;
                d.line_thickness = 2;
                d.line_offset = 14;
                d.firing_shape = "plus".into();
                d.firing_bloom = 16;
                d.firing_delay = 0.0;
            },
        ),
        mk(
            "Sakura",
            "High-visibility pink cross",
            &["Cross", "Outlined"],
            |d| {
                d.line_color = "#FF77B7".into();
                d.line_opacity = 1.0;
                d.line_length = 5;
                d.line_thickness = 2;
                d.line_offset = 2;
                d.outline_target = "lines".into();
                d.outline_thickness = 1;
            },
        ),
        mk("Solar", "Golden high-contrast plus", &["Cross", "Outlined"], |d| {
            d.line_color = "#FFD43B".into();
            d.line_opacity = 1.0;
            d.line_length = 6;
            d.line_thickness = 2;
            d.line_offset = 3;
            d.outline_target = "lines".into();
            d.outline_thickness = 1;
        }),
    ]
}

#[derive(Clone, PartialEq)]
struct StyleSnapshot {
    designer: DesignerConfig,
    shape: String,
    image: String,
    size: i64,
    thickness: i64,
    gap: i64,
    color: String,
    opacity: f64,
}

impl StyleSnapshot {
    fn from_cfg(cfg: &Config) -> Self {
        Self {
            designer: cfg.designer.clone(),
            shape: cfg.crosshair.shape.clone(),
            image: cfg.crosshair.image.clone(),
            size: cfg.crosshair.size,
            thickness: cfg.crosshair.thickness,
            gap: cfg.crosshair.gap,
            color: cfg.crosshair.color.clone(),
            opacity: cfg.crosshair.opacity,
        }
    }

    fn apply_to(&self, cfg: &mut Config) {
        cfg.designer = self.designer.clone();
        cfg.crosshair.shape = self.shape.clone();
        cfg.crosshair.image = self.image.clone();
        cfg.crosshair.size = self.size;
        cfg.crosshair.thickness = self.thickness;
        cfg.crosshair.gap = self.gap;
        cfg.crosshair.color = self.color.clone();
        cfg.crosshair.opacity = self.opacity;
    }
}

fn hbox(spacing: i32, classes: &[&str]) -> GBox {
    styled(GBox::new(Orientation::Horizontal, spacing), classes)
}

fn vbox(spacing: i32, classes: &[&str]) -> GBox {
    styled(GBox::new(Orientation::Vertical, spacing), classes)
}

fn mk_label(text: &str, classes: &[&str], wrap: bool) -> Label {
    let l = Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(wrap);
    styled(l, classes)
}

fn mk_button<F: Fn(&Button) + 'static>(
    text: &str,
    css_class: &str,
    image: Option<(&str, &str)>,
    callback: F,
) -> Button {
    let btn = styled(Button::new(), &[css_class]);
    if let Some((img_name, icon_cls)) = image {
        btn.set_child(Some(&icon(img_name, icon_cls)));
        btn.update_property(&[AccessibleProperty::Label(text)]);
        btn.set_tooltip_text(Some(text));
    } else {
        btn.set_label(text);
    }
    btn.connect_clicked(callback);
    btn
}

fn mk_card(title: &str, children: &[&gtk4::Widget]) -> GBox {
    let b = vbox(0, &["options-card"]);
    b.append(&mk_label(title, &["section-title"], false));
    for c in children {
        b.append(*c);
    }
    b
}

fn parse_shortcut_accel(accel: &str) -> (gdk::Key, gdk::ModifierType) {
    match gtk4::accelerator_parse(accel) {
        Some((k, m)) if k != gdk::Key::VoidSymbol => (k, m),
        _ => (gdk::Key::VoidSymbol, gdk::ModifierType::empty()),
    }
}

fn replace_children(box_widget: &GBox) {
    while let Some(child) = box_widget.first_child() {
        box_widget.remove(&child);
    }
}

fn add_shortcut_keys(tip: &GBox, modifiers: gdk::ModifierType, key: Option<gdk::Key>) {
    tip.append(&mk_label("Try using the", &[], false));
    let mut keys: Vec<String> = Vec::new();
    for (mask, name) in [
        (gdk::ModifierType::CONTROL_MASK, "Ctrl"),
        (gdk::ModifierType::ALT_MASK, "Alt"),
        (gdk::ModifierType::SHIFT_MASK, "Shift"),
        (gdk::ModifierType::SUPER_MASK, "Super"),
    ] {
        if modifiers.contains(mask) {
            keys.push(name.to_string());
        }
    }
    if let Some(k) = key {
        if k != gdk::Key::VoidSymbol {
            keys.push(gtk4::accelerator_get_label(k, gdk::ModifierType::empty()).to_string());
        }
    }
    for (i, name) in keys.iter().enumerate() {
        if i > 0 {
            tip.append(&mk_label("+", &[], false));
        }
        let tile = mk_label(name, &["keycap"], false);
        tile.set_valign(Align::Center);
        tip.append(&tile);
    }
}

fn find_sibling_binary(bin_name: &str) -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return candidate;
            }
            if let Some(parent) = dir.parent() {
                let candidate2 = parent.join(bin_name);
                if candidate2.is_file() {
                    return candidate2;
                }
            }
        }
    }
    for prefix in [
        ".assets/bin",
        ".assets/target/release",
        ".assets/target/debug",
        "target/release",
        "target/debug",
    ] {
        let p = Path::new(prefix).join(bin_name);
        if p.is_file() {
            if let Ok(canon) = p.canonicalize() {
                return canon;
            }
            return p;
        }
    }
    PathBuf::from(bin_name)
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/' | b'.' | b':' | b'=')
        })
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

struct ControlWorker {
    tx: mpsc::Sender<Box<dyn FnOnce() + Send>>,
    live_tx: mpsc::Sender<(PathBuf, Config)>,
}

impl ControlWorker {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        thread::Builder::new()
            .name("crosshair-control".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job();
                }
            })
            .expect("failed to start control worker");

        let (live_tx, live_rx) = mpsc::channel::<(PathBuf, Config)>();
        thread::Builder::new()
            .name("crosshair-live-push".to_string())
            .spawn(move || {
                while let Ok((mut sock, mut cfg)) = live_rx.recv() {
                    while let Ok((newer_sock, newer_cfg)) = live_rx.try_recv() {
                        sock = newer_sock;
                        cfg = newer_cfg;
                    }
                    let _ = send_live_config(&cfg, &sock);
                }
            })
            .expect("failed to start live push worker");

        Self { tx, live_tx }
    }

    fn push_live(&self, socket_path: &Path, cfg: &Config) {
        let _ = self.live_tx.send((socket_path.to_path_buf(), cfg.clone()));
    }

    fn run_async<T, W, D>(&self, work: W, done: D)
    where
        T: Send + 'static,
        W: FnOnce() -> T + Send + 'static,
        D: FnOnce(T) + 'static,
    {
        let result_slot = std::sync::Arc::new(std::sync::Mutex::new(None::<T>));
        let result_worker = std::sync::Arc::clone(&result_slot);
        let result_main = std::sync::Arc::clone(&result_slot);

        let cb_id = register_main_callback(move || {
            if let Some(val) = result_main.lock().unwrap().take() {
                done(val);
            }
        });

        let main_ctx = glib::MainContext::default();
        let _ = self.tx.send(Box::new(move || {
            let val = work();
            *result_worker.lock().unwrap() = Some(val);
            main_ctx.invoke(move || {
                invoke_main_callback(cb_id);
            });
        }));
    }
}

thread_local! {
    static NEXT_CB_ID: Cell<u64> = const { Cell::new(1) };
    static MAIN_CALLBACKS: RefCell<BTreeMap<u64, Box<dyn FnOnce()>>> = const { RefCell::new(BTreeMap::new()) };
}

fn register_main_callback<F: FnOnce() + 'static>(cb: F) -> u64 {
    let id = NEXT_CB_ID.with(|c| {
        let v = c.get();
        c.set(v + 1);
        v
    });
    MAIN_CALLBACKS.with(|m| {
        m.borrow_mut().insert(id, Box::new(cb));
    });
    id
}

fn invoke_main_callback(id: u64) {
    let cb = MAIN_CALLBACKS.with(|m| m.borrow_mut().remove(&id));
    if let Some(f) = cb {
        f();
    }
}

pub struct GuiState {
    pub window: ApplicationWindow,
    pub brand_label: Label,
    pub config_path: PathBuf,
    pub socket_path: PathBuf,
    pub presets_dir: PathBuf,
    pub images_dir: PathBuf,
    pub cfg: Config,
    saved_cfg: Config,
    autostart: bool,
    loading: bool,
    closing: bool,
    discard_prompt: bool,
    discard_edits: bool,
    last_save_succeeded: bool,
    config_warning: String,
    recovery_backup: Option<PathBuf>,

    apply_source: Option<glib::SourceId>,
    start_source: Option<glib::SourceId>,
    toast_source: Option<glib::SourceId>,
    preview_source: Option<glib::SourceId>,
    resize_source: Option<glib::SourceId>,
    poll_source: Option<glib::SourceId>,

    worker: Option<ControlWorker>,
    status_pending: bool,
    status_epoch: u64,
    visibility_epoch: u64,
    probe_on_open: bool,
    running: bool,
    daemon_state: Option<ControlState>,
    visible: bool,
    pending_visibility: Option<bool>,
    next_visibility: Option<bool>,
    starting_process: bool,
    start_deadline: Option<Instant>,
    startup_report: Option<TempDir>,
    child_process: Option<Child>,

    rel_offset_x: i64,
    rel_offset_y: i64,
    position_dirty: bool,
    sidebar_open: bool,
    ui_scale: f64,
    shell_width: i32,
    current_mode: String,

    preview_pixbuf: Option<Pixbuf>,
    preview_image_key: Option<(String, i64)>,
    preview_firing: f64,
    preview_fired_at: Option<Instant>,
    designer_backdrop: u32,
    designer_zoom: usize,

    undo_styles: VecDeque<StyleSnapshot>,
    redo_styles: VecDeque<StyleSnapshot>,
    history_group: Option<String>,
    history_time: Option<Instant>,

    // Shell widgets
    theme_provider: CssProvider,
    pub stack: Stack,
    sidebar: ScrolledWindow,
    sidebar_button: Button,
    menu_button: MenuButton,
    maximize_button: Button,
    undo_button: Button,
    redo_button: Button,
    pub nav_buttons: BTreeMap<String, Button>,
    nav_labels: BTreeMap<String, Label>,
    nav_sec_get_started: Label,
    nav_sec_settings: Label,
    toast: Label,

    // Translatable page headers
    explore_title_lbl: Label,
    explore_sub_lbl: Label,
    explore_search_entry: SearchEntry,
    saved_title_lbl: Label,
    pos_move_title_lbl: Label,
    pos_toggle_title_lbl: Label,
    pos_hide_rc_title_lbl: Label,
    pos_hide_rc_sub_lbl: Label,

    // Position / Toggle widgets
    move_tip: GBox,
    toggle_tip: GBox,
    move_values: GBox,
    pub position_entries: [Entry; 2],
    pub visibility_buttons: [ToggleButton; 2],
    pub right_click_buttons: [ToggleButton; 2],
    right_click_status: Label,

    // Designer widgets
    designer_toolbar: GBox,
    designer_columns: GBox,
    pub design_name: Entry,
    pub design_adjustments: BTreeMap<String, Adjustment>,
    pub design_buttons: BTreeMap<String, BTreeMap<String, ToggleButton>>,
    swatches: BTreeMap<String, DrawingArea>,
    preview_area: DrawingArea,
    stage_bg_btn: Button,
    stage_zoom_btn: Button,

    // Preview popup window widgets
    pub preview_dialog: Option<Window>,
    large_preview: Option<DrawingArea>,
    pub preview_backdrop: Option<DropDown>,
    pub preview_zoom: Option<DropDown>,
    pub preview_details: Option<Label>,

    // Saved page widgets
    pub saved_search: SearchEntry,
    saved_content: GBox,
    saved_flow: Option<FlowBox>,
    pub saved_names: Vec<(FlowBoxChild, String)>,
    pub saved_empty: Option<Label>,

    // Options page widgets
    pub language_dropdown: DropDown,
    opt_lang_title: Label,
    opt_lang_sub: Label,
    pub minimize_boot_buttons: [ToggleButton; 2],
    opt_min_boot_title: Label,
    opt_min_boot_sub: Label,
    pub start_boot_buttons: [ToggleButton; 2],
    opt_start_boot_title: Label,
    opt_start_boot_sub: Label,
    pub close_tray_buttons: [ToggleButton; 2],
    opt_close_tray_title: Label,
    opt_close_tray_sub: Label,
    pub hw_accel_buttons: [ToggleButton; 2],
    opt_hw_accel_title: Label,
    opt_hw_accel_sub: Label,
    pub zoom_minus_btn: Button,
    pub zoom_plus_btn: Button,
    pub zoom_value_lbl: Label,
    opt_zoom_title: Label,
    opt_zoom_sub: Label,
    pub full_quit_btn: Button,
    full_quit_lbl: Label,
    force_quit: bool,
    tray_handle: Option<TrayIconHandle>,
    tray_hold: Option<gio::ApplicationHoldGuard>,

    // Extra overlay/classic controls (retained in state & header menu for full backward compatibility)
    output_dropdown: DropDown,
    output_values: Vec<String>,
    monitor_model: gio::ListModel,
    monitor_signal: Option<glib::SignalHandlerId>,
    start_visible_check: CheckButton,
    global_shortcuts_check: CheckButton,
    shortcut_status: Label,
    pub shape_buttons: BTreeMap<String, ToggleButton>,
    legacy_controls: GBox,
    legacy_color: Button,
    legacy_swatch: DrawingArea,
    legacy_color_label: Label,
    pub size_adj: Adjustment,
    pub opacity_adj: Adjustment,
    pub thickness_adj: Adjustment,
    pub gap_adj: Adjustment,
    pub gap_row: GBox,
    thickness_row: GBox,
    status_button: Button,
    pub applied_label: Label,
    extra_panel: GBox,
    advanced_dialog: Option<Window>,

    active_file_dialog: Option<FileChooserNative>,
}

pub fn create_settings_window(
    app: &Application,
    config_path: PathBuf,
    socket_path: PathBuf,
    initial_page: &str,
    autostart: bool,
    window_size: (i32, i32),
) -> Result<Rc<RefCell<GuiState>>, std::io::Error> {
    if glib::application_name().is_none() {
        glib::set_application_name(APP_NAME);
    }

    let mut config_warning = String::new();
    let mut recovery_backup = None;
    let mut cfg = match load_config(&config_path, true, true) {
        Ok(c) => c,
        Err(exc) => {
            let backup = backup_config(&config_path)?;
            config_warning = format!(
                "Invalid config ({exc}). Original saved to {}; using defaults.",
                backup.display()
            );
            recovery_backup = Some(backup);
            Config::default()
        }
    };
    if autostart && is_boot_autostart_enabled() && !cfg.app.start_on_boot {
        cfg.app.start_on_boot = true;
    }

    let saved_cfg = cfg.clone();
    let initial_zoom = cfg.app.zoom_level.clamp(0.5, 2.0);
    let had_imported_offsets =
        cfg.crosshair.rel_offset_x.is_some() || cfg.crosshair.rel_offset_y.is_some();

    let window = ApplicationWindow::builder()
        .application(app)
        .title(APP_NAME)
        .decorated(false)
        .resizable(true)
        .default_width(window_size.0)
        .default_height(window_size.1)
        .build();
    window.set_size_request(500, 400);
    window.add_css_class("cw-app");
    apply_window_icon(&window);

    let display = WidgetExt::display(&window);
    let s = gtk4::Settings::for_display(&display);
    s.set_gtk_theme_name(Some("Adwaita"));
    let mut set_scheme = false;
    if let Some(pspec) = s.find_property("gtk-interface-color-scheme") {
        if let Some(enum_class) = glib::EnumClass::with_type(pspec.value_type()) {
            if let Some(val) = enum_class.to_value_by_nick("dark") {
                s.set_property_from_value("gtk-interface-color-scheme", &val);
                set_scheme = true;
            }
        }
    }
    if !set_scheme {
        s.set_gtk_application_prefer_dark_theme(true);
    }

    let theme_provider = CssProvider::new();
    load_theme(&theme_provider, initial_zoom);
    gtk4::style_context_add_provider_for_display(
        &display,
        &theme_provider,
        gtk4::STYLE_PROVIDER_PRIORITY_USER + 1,
    );

    let presets_dir = config_path.with_extension("presets");
    let images_dir = config_path.with_extension("images");
    let probe_on_open = autostart && fs::symlink_metadata(&socket_path).is_ok();
    let monitor_model = display.monitors();

    let brand_label = mk_label("", &["brand"], false);
    brand_label.set_markup("Crosshair <span foreground=\"#4c8df6\">W</span>");
    brand_label.set_hexpand(true);

    let sidebar_button = styled(Button::with_label("Hide sidebar"), &["plain"]);
    let undo_button = styled(Button::new(), &["menu-item"]);
    let redo_button = styled(Button::new(), &["menu-item"]);
    let menu_button = styled(MenuButton::new(), &["menu-trigger"]);
    menu_button.set_valign(Align::Center);
    let maximize_button = styled(Button::new(), &["window-button"]);

    let stack = Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);

    let sidebar = styled(
        ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .build(),
        &["shell-sidebar"],
    );

    let toast = styled(
        Label::builder()
            .wrap(true)
            .halign(Align::End)
            .valign(Align::End)
            .visible(false)
            .build(),
        &["toast"],
    );

    let move_tip = hbox(4, &["shortcut-tip", "move-tip"]);
    let toggle_tip = hbox(4, &["shortcut-tip", "toggle-tip"]);
    let move_values = hbox(22, &["move-values"]);
    move_values.set_homogeneous(true);

    let make_pos_entry = |desc: &str| {
        let e = styled(
            Entry::builder()
                .hexpand(true)
                .text("0")
                .input_purpose(InputPurpose::Number)
                .max_length(7)
                .width_chars(5)
                .build(),
            &["position-entry"],
        );
        e.update_property(&[AccessibleProperty::Label(desc)]);
        e.set_tooltip_text(Some(&format!("{desc} from center in pixels")));
        e
    };
    let position_entries = [
        make_pos_entry("Horizontal offset"),
        make_pos_entry("Vertical offset"),
    ];

    let vis_show = styled(ToggleButton::with_label("SHOW"), &["show-choice"]);
    let vis_hide = styled(ToggleButton::with_label("HIDE"), &["hide-choice"]);
    vis_hide.set_group(Some(&vis_show));
    let visibility_buttons = [vis_show, vis_hide];

    let rc_off = ToggleButton::with_label("OFF");
    let rc_on = ToggleButton::with_label("ON");
    rc_on.set_group(Some(&rc_off));
    let right_click_buttons = [rc_off, rc_on];
    let right_click_status = mk_label("", &["muted"], true);
    right_click_status.set_margin_top(8);
    right_click_status.set_visible(false);

    let designer_toolbar = hbox(0, &["designer-toolbar"]);
    let designer_columns = hbox(0, &["designer-columns"]);
    designer_columns.set_homogeneous(true);
    let design_name = styled(
        Entry::builder()
            .hexpand(true)
            .max_length(120)
            .width_chars(8)
            .placeholder_text("Crosshair name")
            .build(),
        &["design-name"],
    );
    design_name.update_property(&[AccessibleProperty::Label("Crosshair name")]);
    let preview_area = styled(
        DrawingArea::builder().hexpand(true).vexpand(true).build(),
        &["designer-stage"],
    );
    let stage_bg_btn = styled(Button::with_label("Dark Grid"), &["stage-badge"]);
    let stage_zoom_btn = styled(Button::with_label("2x"), &["stage-badge"]);

    let saved_search = styled(
        SearchEntry::builder()
            .placeholder_text("Search saved designs")
            .visible(false)
            .build(),
        &["search-field"],
    );
    let saved_content = vbox(12, &[]);

    let output_dropdown = DropDown::builder().halign(Align::Start).build();
    output_dropdown.update_property(&[AccessibleProperty::Label("Overlay display")]);
    let start_visible_check = CheckButton::with_label("Show crosshair when the overlay starts");
    let global_shortcuts_check =
        CheckButton::with_label("Register global shortcuts with the desktop");
    let shortcut_status = mk_label("", &["status-label"], true);
    let legacy_controls = vbox(8, &[]);
    let legacy_swatch = styled(DrawingArea::new(), &["swatch"]);
    let legacy_color_label = mk_label("#00FF00", &[], false);
    let legacy_color = styled(Button::new(), &["secondary-button", "color-chip-btn"]);
    legacy_color.set_halign(Align::Start);

    let size_adj = Adjustment::new(24.0, 4.0, 300.0, 1.0, 10.0, 0.0);
    let opacity_adj = Adjustment::new(0.85, 0.0, 1.0, 0.01, 0.1, 0.0);
    let thickness_adj = Adjustment::new(2.0, 1.0, 20.0, 1.0, 10.0, 0.0);
    let gap_adj = Adjustment::new(4.0, 0.0, 60.0, 1.0, 10.0, 0.0);
    let gap_row = hbox(10, &[]);
    let thickness_row = hbox(10, &[]);
    let status_button = styled(Button::with_label("Start Overlay"), &["secondary-button"]);
    let applied_label = mk_label("", &["status-label"], true);

    let nav_sec_get_started = mk_label("Get Started", &["nav-section"], false);
    let nav_sec_settings = mk_label("Settings", &["nav-section", "settings-section"], false);
    let explore_title_lbl = mk_label("Explore", &["page-title"], false);
    let explore_sub_lbl = mk_label(
        "Find a starting point or make your own.",
        &["page-subtitle"],
        true,
    );
    let explore_search_entry = styled(
        SearchEntry::builder()
            .placeholder_text("Search crosshairs")
            .hexpand(true)
            .build(),
        &["search-field"],
    );
    let saved_title_lbl = mk_label("Saved", &["page-title"], false);
    let pos_move_title_lbl = mk_label("Move Crosshair Position", &["section-title"], false);
    let pos_toggle_title_lbl = mk_label("Toggle Crosshair", &["section-title"], false);
    let pos_hide_rc_title_lbl =
        mk_label("Hide Crosshair on Right-Click", &["section-title"], false);
    let pos_hide_rc_sub_lbl = mk_label(
        "Hides the Crosshair while holding down the right mouse button.",
        &["position-description", "hide-tip"],
        true,
    );

    let language_dropdown = styled(
        DropDown::from_strings(SUPPORTED_LANGUAGES),
        &["language-dropdown"],
    );
    language_dropdown.set_halign(Align::Start);
    language_dropdown.update_property(&[AccessibleProperty::Label("Language")]);

    let make_seg_pair = || -> [ToggleButton; 2] {
        let off = ToggleButton::with_label("OFF");
        let on = ToggleButton::with_label("ON");
        on.set_group(Some(&off));
        [off, on]
    };
    let minimize_boot_buttons = make_seg_pair();
    let start_boot_buttons = make_seg_pair();
    let close_tray_buttons = make_seg_pair();
    let hw_accel_buttons = make_seg_pair();

    let opt_lang_title = mk_label("Language", &["option-heading"], false);
    let opt_lang_sub = mk_label("Choose your preferred language.", &["option-subtext"], true);
    let opt_min_boot_title = mk_label("Minimize on Boot", &["option-heading"], false);
    let opt_min_boot_sub = mk_label(
        "Choose whether or not you want the app minimized on startup.",
        &["option-subtext"],
        true,
    );
    let opt_start_boot_title = mk_label("Start on Boot", &["option-heading"], false);
    let opt_start_boot_sub = mk_label(
        "Choose whether or not you want the app to open automatically on boot.",
        &["option-subtext"],
        true,
    );
    let opt_close_tray_title = mk_label("Close to System Tray", &["option-heading"], false);
    let opt_close_tray_sub = mk_label(
        "Clicking the X on the top right of the window will minimize the app to the system tray.",
        &["option-subtext"],
        true,
    );
    let opt_hw_accel_title = mk_label("Hardware Acceleration", &["option-heading"], false);
    let opt_hw_accel_sub = mk_label(
        "Disable this if you're experiencing frame drops.",
        &["option-subtext"],
        true,
    );
    let opt_zoom_title = mk_label("Zoom Level", &["option-heading"], false);
    let opt_zoom_sub = mk_label(
        "Use Ctrl + and Ctrl - to adjust UI zoom",
        &["option-subtext"],
        true,
    );

    let zoom_minus_btn = styled(Button::with_label("−"), &["zoom-step-btn"]);
    zoom_minus_btn.update_property(&[AccessibleProperty::Label("Zoom out")]);
    let zoom_plus_btn = styled(Button::with_label("+"), &["zoom-step-btn"]);
    zoom_plus_btn.update_property(&[AccessibleProperty::Label("Zoom in")]);
    let zoom_value_lbl = styled(
        Label::builder()
            .label(&format!("{}%", (initial_zoom * 100.0).round() as i64))
            .xalign(0.5)
            .build(),
        &["zoom-value-box"],
    );

    let full_quit_lbl = mk_label("Full Quit", &[], false);
    let full_quit_btn = styled(Button::new(), &["full-quit-button"]);
    {
        let qbox = hbox(0, &[]);
        qbox.set_halign(Align::Center);
        qbox.set_valign(Align::Center);
        qbox.append(&icon("quit-door", "quit-icon"));
        qbox.append(&full_quit_lbl);
        full_quit_btn.set_child(Some(&qbox));
    }

    let rc = Rc::new(RefCell::new(GuiState {
        window: window.clone(),
        brand_label,
        config_path,
        socket_path,
        presets_dir,
        images_dir,
        cfg,
        saved_cfg,
        autostart,
        loading: true,
        closing: false,
        discard_prompt: false,
        discard_edits: false,
        last_save_succeeded: false,
        config_warning,
        recovery_backup,
        apply_source: None,
        start_source: None,
        toast_source: None,
        preview_source: None,
        resize_source: None,
        poll_source: None,
        worker: if autostart {
            Some(ControlWorker::new())
        } else {
            None
        },
        status_pending: false,
        status_epoch: 0,
        visibility_epoch: 0,
        probe_on_open,
        running: false,
        daemon_state: None,
        visible: false,
        pending_visibility: None,
        next_visibility: None,
        starting_process: false,
        start_deadline: None,
        startup_report: None,
        child_process: None,
        rel_offset_x: 0,
        rel_offset_y: 0,
        position_dirty: false,
        sidebar_open: true,
        ui_scale: initial_zoom,
        shell_width: window_size.0,
        current_mode: "designer".to_string(),
        preview_pixbuf: None,
        preview_image_key: None,
        preview_firing: 0.0,
        preview_fired_at: None,
        designer_backdrop: 0,
        designer_zoom: 1, // 2x default preview zoom
        undo_styles: VecDeque::with_capacity(50),
        redo_styles: VecDeque::with_capacity(50),
        history_group: None,
        history_time: None,
        theme_provider,
        stack,
        sidebar,
        sidebar_button,
        menu_button,
        maximize_button,
        undo_button,
        redo_button,
        nav_buttons: BTreeMap::new(),
        nav_labels: BTreeMap::new(),
        nav_sec_get_started,
        nav_sec_settings,
        toast,
        explore_title_lbl,
        explore_sub_lbl,
        explore_search_entry,
        saved_title_lbl,
        pos_move_title_lbl,
        pos_toggle_title_lbl,
        pos_hide_rc_title_lbl,
        pos_hide_rc_sub_lbl,
        move_tip,
        toggle_tip,
        move_values,
        position_entries,
        visibility_buttons,
        right_click_buttons,
        right_click_status,
        designer_toolbar,
        designer_columns,
        design_name,
        design_adjustments: BTreeMap::new(),
        design_buttons: BTreeMap::new(),
        swatches: BTreeMap::new(),
        preview_area,
        stage_bg_btn,
        stage_zoom_btn,
        preview_dialog: None,
        large_preview: None,
        preview_backdrop: None,
        preview_zoom: None,
        preview_details: None,
        saved_search,
        saved_content,
        saved_flow: None,
        saved_names: Vec::new(),
        saved_empty: None,
        language_dropdown,
        opt_lang_title,
        opt_lang_sub,
        minimize_boot_buttons,
        opt_min_boot_title,
        opt_min_boot_sub,
        start_boot_buttons,
        opt_start_boot_title,
        opt_start_boot_sub,
        close_tray_buttons,
        opt_close_tray_title,
        opt_close_tray_sub,
        hw_accel_buttons,
        opt_hw_accel_title,
        opt_hw_accel_sub,
        zoom_minus_btn,
        zoom_plus_btn,
        zoom_value_lbl,
        opt_zoom_title,
        opt_zoom_sub,
        full_quit_btn,
        full_quit_lbl,
        force_quit: false,
        tray_handle: None,
        tray_hold: None,
        output_dropdown,
        output_values: vec![String::new()],
        monitor_model,
        monitor_signal: None,
        start_visible_check,
        global_shortcuts_check,
        shortcut_status,
        shape_buttons: BTreeMap::new(),
        legacy_controls,
        legacy_color,
        legacy_swatch,
        legacy_color_label,
        size_adj,
        opacity_adj,
        thickness_adj,
        gap_adj,
        gap_row,
        thickness_row,
        status_button,
        applied_label,
        extra_panel: vbox(12, &[]),
        advanced_dialog: None,
        active_file_dialog: None,
    }));

    build_shell(&rc);
    resolve_imported_offsets(&rc);
    populate_from_cfg(&rc);
    if had_imported_offsets {
        schedule_apply(&rc);
    }
    show_page(&rc, initial_page);
    update_status(&rc, None, false);
    set_status_text(&rc, "");

    {
        let weak = Rc::downgrade(&rc);
        window.connect_close_request(move |_| {
            if let Some(s) = weak.upgrade() {
                glib::Propagation::from(on_close_request(&s))
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    {
        let weak = Rc::downgrade(&rc);
        window.connect_map(move |_| {
            if let Some(s) = weak.upgrade() {
                let need = {
                    let st = s.borrow();
                    !st.position_dirty && st.daemon_state.is_none()
                };
                if need {
                    read_positions(&s);
                }
            }
        });
    }

    if autostart {
        let weak_poll = Rc::downgrade(&rc);
        let poll_id = glib::timeout_add_local(Duration::from_millis(1000), move || {
            let Some(s) = weak_poll.upgrade() else {
                return glib::ControlFlow::Break;
            };
            {
                let mut st = s.borrow_mut();
                if st.closing {
                    return glib::ControlFlow::Break;
                }
                if let Some(child) = st.child_process.as_mut() {
                    if let Ok(Some(_)) = child.try_wait() {
                        st.child_process = None;
                    }
                }
            }
            refresh_status(&s);
            glib::ControlFlow::Continue
        });
        rc.borrow_mut().poll_source = Some(poll_id);
        if probe_on_open {
            refresh_status(&rc);
        } else {
            start_overlay(&rc);
        }
    }

    Ok(rc)
}

fn build_shell(rc: &Rc<RefCell<GuiState>>) {
    let header = build_header(rc);
    let sidebar = build_sidebar(rc);
    let exp_page = build_explore_page(rc);
    let sav_page = build_saved_page(rc);
    let des_page = build_designer_page(rc);
    let pos_page = build_position_page(rc);
    let opt_page = build_options_page(rc);

    let st = rc.borrow();
    for (name, child_widget) in [
        ("explore", exp_page.upcast::<gtk4::Widget>()),
        ("saved", sav_page.upcast::<gtk4::Widget>()),
        ("designer", des_page.upcast::<gtk4::Widget>()),
        ("position", pos_page.upcast::<gtk4::Widget>()),
    ] {
        let sc = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .child(&child_widget)
            .build();
        st.stack.add_named(&sc, Some(name));
    }
    st.stack.add_named(&opt_page, Some("options"));

    let root = vbox(0, &[]);
    root.append(&header);
    let body = hbox(0, &[]);
    body.set_vexpand(true);
    body.append(&sidebar);
    body.append(&st.stack);
    root.append(&body);

    let overlay = Overlay::builder().child(&root).build();
    let measure = DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .can_target(false)
        .build();
    let weak_resize = Rc::downgrade(rc);
    measure.connect_resize(move |_, width, _| {
        let Some(s) = weak_resize.upgrade() else {
            return;
        };
        let mut need_idle = false;
        {
            let mut st = s.borrow_mut();
            if width > 0 && width != st.shell_width {
                st.shell_width = width;
                if st.resize_source.is_none() {
                    need_idle = true;
                }
            }
        }
        if need_idle {
            let weak_idle = Rc::downgrade(&s);
            let sid = glib::idle_add_local_once(move || {
                if let Some(s2) = weak_idle.upgrade() {
                    s2.borrow_mut().resize_source = None;
                    update_layout(&s2);
                }
            });
            s.borrow_mut().resize_source = Some(sid);
        }
    });
    overlay.add_overlay(&measure);
    overlay.add_overlay(&st.toast);
    install_window_resize_handles(&st.window, &overlay);
    st.window.set_child(Some(&overlay));

    let keys = EventControllerKey::new();
    keys.set_propagation_phase(PropagationPhase::Capture);
    let weak_keys = Rc::downgrade(rc);
    keys.connect_key_pressed(move |_, key, code, mods| {
        if let Some(s) = weak_keys.upgrade() {
            glib::Propagation::from(on_key_pressed(&s, key, code, mods))
        } else {
            glib::Propagation::Proceed
        }
    });
    st.window.add_controller(keys);
}

fn install_window_resize_handles(window: &ApplicationWindow, overlay: &Overlay) {
    let specs: &[(gdk::SurfaceEdge, &str, Align, Align, i32, i32, i32, i32, i32, i32)] = &[
        // (edge, cursor, halign, valign, width, height, margin_top, margin_bottom, margin_start, margin_end)
        (
            gdk::SurfaceEdge::North,
            "n-resize",
            Align::Fill,
            Align::Start,
            -1,
            5,
            0,
            0,
            10,
            140,
        ),
        (
            gdk::SurfaceEdge::South,
            "s-resize",
            Align::Fill,
            Align::End,
            -1,
            6,
            0,
            0,
            12,
            12,
        ),
        (
            gdk::SurfaceEdge::West,
            "w-resize",
            Align::Start,
            Align::Fill,
            6,
            -1,
            10,
            12,
            0,
            0,
        ),
        (
            gdk::SurfaceEdge::East,
            "e-resize",
            Align::End,
            Align::Fill,
            6,
            -1,
            36,
            12,
            0,
            0,
        ),
        (
            gdk::SurfaceEdge::NorthWest,
            "nw-resize",
            Align::Start,
            Align::Start,
            10,
            10,
            0,
            0,
            0,
            0,
        ),
        (
            gdk::SurfaceEdge::NorthEast,
            "ne-resize",
            Align::End,
            Align::Start,
            5,
            5,
            0,
            0,
            0,
            0,
        ),
        (
            gdk::SurfaceEdge::SouthWest,
            "sw-resize",
            Align::Start,
            Align::End,
            12,
            12,
            0,
            0,
            0,
            0,
        ),
        (
            gdk::SurfaceEdge::SouthEast,
            "se-resize",
            Align::End,
            Align::End,
            12,
            12,
            0,
            0,
            0,
            0,
        ),
    ];

    let mut handles: Vec<GBox> = Vec::with_capacity(specs.len());
    for &(edge, cursor, halign, valign, w, h, mt, mb, ms, me) in specs {
        let grip = GBox::new(Orientation::Horizontal, 0);
        grip.set_halign(halign);
        grip.set_valign(valign);
        if halign == Align::Fill {
            grip.set_hexpand(true);
        }
        if valign == Align::Fill {
            grip.set_vexpand(true);
        }
        grip.set_size_request(w, h);
        grip.set_margin_top(mt);
        grip.set_margin_bottom(mb);
        grip.set_margin_start(ms);
        grip.set_margin_end(me);
        grip.set_cursor_from_name(Some(cursor));

        let gesture = GestureClick::builder().button(1).build();
        let win_weak = window.downgrade();
        let grip_weak = grip.downgrade();
        gesture.connect_pressed(move |gest, _n_press, x, y| {
            let (Some(win), Some(g)) = (win_weak.upgrade(), grip_weak.upgrade()) else {
                return;
            };
            if win.is_maximized() || win.is_fullscreen() {
                return;
            }
            let Some(surface) = win.surface() else {
                return;
            };
            let Ok(toplevel) = surface.downcast::<gdk::Toplevel>() else {
                return;
            };
            let (wx, wy) = g.translate_coordinates(&win, x, y).unwrap_or((x, y));
            let (nx, ny) = win.surface_transform();
            let device = gest.device();
            let button = gest.current_button() as i32;
            let timestamp = gest.current_event_time();
            gest.set_state(gtk4::EventSequenceState::Claimed);
            toplevel.begin_resize(
                edge,
                device.as_ref(),
                button,
                wx + nx,
                wy + ny,
                timestamp,
            );
        });
        grip.add_controller(gesture);
        overlay.add_overlay(&grip);
        handles.push(grip);
    }

    let sync_grips = {
        let handles_rc = Rc::new(handles);
        move |w: &ApplicationWindow| {
            let active = w.is_resizable() && !w.is_maximized() && !w.is_fullscreen();
            for h in handles_rc.iter() {
                h.set_visible(active);
            }
        }
    };
    sync_grips(window);
    let sync_max = sync_grips.clone();
    window.connect_maximized_notify(move |w| sync_max(w));
    window.connect_fullscreened_notify(move |w| sync_grips(w));
}

fn build_header(rc: &Rc<RefCell<GuiState>>) -> GBox {
    let st = rc.borrow();
    let brand_row = hbox(0, &["top-brand-row"]);
    brand_row.set_hexpand(false);
    brand_row.append(&st.brand_label);

    st.menu_button.set_child(Some(&icon("menu", "menu-icon")));
    st.menu_button.set_tooltip_text(Some("Navigation menu"));
    st.menu_button
        .update_property(&[AccessibleProperty::Label("Navigation menu")]);

    let menu = Popover::new();
    let items = vbox(3, &[]);
    {
        let weak = Rc::downgrade(rc);
        let pop = menu.clone();
        st.sidebar_button.connect_clicked(move |_| {
            pop.popdown();
            if let Some(s) = weak.upgrade() {
                let next = !s.borrow().sidebar.is_visible();
                s.borrow_mut().sidebar_open = next;
                update_layout(&s);
            }
        });
    }
    items.append(&st.sidebar_button);
    items.append(&Separator::new(Orientation::Horizontal));

    for &(name, text) in PAGES {
        let weak = Rc::downgrade(rc);
        let pop = menu.clone();
        let page_name = name.to_string();
        let btn = mk_button(text, "menu-item", None, move |_| {
            pop.popdown();
            if let Some(s) = weak.upgrade() {
                show_page(&s, &page_name);
            }
        });
        items.append(&btn);
    }
    items.append(&Separator::new(Orientation::Horizontal));

    let setup_menu_item = |btn: &Button, text: &str, shortcut: Option<&str>| {
        let content = hbox(18, &[]);
        let title = mk_label(text, &[], false);
        title.set_hexpand(true);
        content.append(&title);
        if let Some(sc) = shortcut {
            content.append(&mk_label(sc, &["muted"], false));
        }
        btn.set_child(Some(&content));
    };

    let make_action =
        |text: &str, shortcut: Option<&str>, cb: Box<dyn Fn(&Rc<RefCell<GuiState>>)>| {
            let weak = Rc::downgrade(rc);
            let pop = menu.clone();
            let btn = styled(Button::new(), &["menu-item"]);
            setup_menu_item(&btn, text, shortcut);
            btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(s) = weak.upgrade() {
                    cb(&s);
                }
            });
            items.append(&btn);
        };

    make_action(
        "Import file",
        Some("Ctrl+O"),
        Box::new(|s| open_file_dialog(s)),
    );
    make_action(
        "Open preview",
        Some("Ctrl+P"),
        Box::new(|s| open_preview(s)),
    );
    make_action("Save design", Some("Ctrl+S"), Box::new(|s| save_preset(s)));

    setup_menu_item(&st.undo_button, "Undo design edit", Some("Ctrl+Z"));
    {
        let weak = Rc::downgrade(rc);
        let pop = menu.clone();
        st.undo_button.connect_clicked(move |_| {
            pop.popdown();
            if let Some(s) = weak.upgrade() {
                undo_design(&s);
            }
        });
    }
    items.append(&st.undo_button);

    setup_menu_item(&st.redo_button, "Redo design edit", Some("Ctrl+Shift+Z"));
    {
        let weak = Rc::downgrade(rc);
        let pop = menu.clone();
        st.redo_button.connect_clicked(move |_| {
            pop.popdown();
            if let Some(s) = weak.upgrade() {
                redo_design(&s);
            }
        });
    }
    items.append(&st.redo_button);

    make_action("Reset design", None, Box::new(|s| reset_design(s)));
    make_action(
        "Center crosshair",
        Some("Ctrl+Home"),
        Box::new(|s| center_crosshair(s)),
    );
    make_action(
        "Export config",
        None,
        Box::new(|s| on_export_clicked(s)),
    );
    make_action(
        "Overlay & classic shapes",
        None,
        Box::new(|s| open_advanced_overlay_dialog(s)),
    );
    items.append(&Separator::new(Orientation::Horizontal));
    make_action("Full Quit", None, Box::new(|s| full_exit(s)));

    st.undo_button.set_sensitive(false);
    st.redo_button.set_sensitive(false);

    let menu_scroll = ScrolledWindow::builder()
        .child(&items)
        .hscrollbar_policy(PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(500)
        .build();
    menu.set_child(Some(&menu_scroll));
    st.menu_button.set_popover(Some(&menu));
    brand_row.append(&st.menu_button);

    let controls = hbox(0, &["window-controls"]);
    controls.set_halign(Align::End);
    controls.set_valign(Align::Fill);
    controls.set_vexpand(false);

    let win_min = st.window.downgrade();
    let min_btn = mk_button(
        "Minimize",
        "window-button",
        Some(("minimize", "window-icon")),
        move |_| {
            if let Some(w) = win_min.upgrade() {
                w.minimize();
            }
        },
    );
    min_btn.set_valign(Align::Fill);
    min_btn.set_vexpand(false);
    controls.append(&min_btn);

    st.maximize_button
        .set_child(Some(&icon("maximize", "window-icon")));
    st.maximize_button.set_tooltip_text(Some("Maximize"));
    st.maximize_button
        .update_property(&[AccessibleProperty::Label("Maximize")]);
    st.maximize_button.set_valign(Align::Fill);
    st.maximize_button.set_vexpand(false);
    {
        let win_max = st.window.downgrade();
        st.maximize_button.connect_clicked(move |_| {
            if let Some(w) = win_max.upgrade() {
                if w.is_maximized() {
                    w.unmaximize();
                } else {
                    w.maximize();
                }
            }
        });
    }
    {
        let max_btn = st.maximize_button.clone();
        st.window.connect_maximized_notify(move |w| {
            let (ic, desc) = if w.is_maximized() {
                ("restore", "Restore")
            } else {
                ("maximize", "Maximize")
            };
            max_btn.set_child(Some(&icon(ic, "window-icon")));
            max_btn.set_tooltip_text(Some(desc));
            max_btn.update_property(&[AccessibleProperty::Label(desc)]);
        });
    }
    controls.append(&st.maximize_button);

    let win_close = st.window.downgrade();
    let close_btn = mk_button(
        "Close",
        "window-button",
        Some(("close", "window-icon")),
        move |_| {
            if let Some(w) = win_close.upgrade() {
                w.close();
            }
        },
    );
    close_btn.add_css_class("window-close");
    close_btn.set_valign(Align::Fill);
    close_btn.set_vexpand(false);
    controls.append(&close_btn);

    let chrome = hbox(0, &[]);
    chrome.set_vexpand(false);
    chrome.set_valign(Align::Fill);
    chrome.append(&brand_row);
    chrome.append(&GBox::builder().hexpand(true).build());
    chrome.append(&controls);
    let handle = WindowHandle::builder()
        .hexpand(true)
        .vexpand(false)
        .valign(Align::Fill)
        .child(&chrome)
        .build();
    let header = vbox(0, &["topbar"]);
    header.set_vexpand(false);
    header.set_valign(Align::Start);
    header.append(&handle);
    header
}

fn build_sidebar(rc: &Rc<RefCell<GuiState>>) -> ScrolledWindow {
    let (sec_get_started, sec_settings) = {
        let st = rc.borrow();
        (st.nav_sec_get_started.clone(), st.nav_sec_settings.clone())
    };
    let nav = vbox(0, &["sidebar"]);
    let mut nav_buttons = BTreeMap::new();
    let mut nav_labels = BTreeMap::new();
    for (idx, &(name, text)) in PAGES.iter().enumerate() {
        if idx == 0 {
            nav.append(&sec_get_started);
        } else if idx == 2 {
            nav.append(&sec_settings);
        }
        let content = hbox(0, &[]);
        content.append(&icon(name, "nav-icon"));
        let lbl = mk_label(text, &[], false);
        content.append(&lbl);
        let weak = Rc::downgrade(rc);
        let page_name = name.to_string();
        let btn = mk_button(text, "navigation-button", None, move |_| {
            if let Some(s) = weak.upgrade() {
                show_page(&s, &page_name);
            }
        });
        btn.set_child(Some(&content));
        nav.append(&btn);
        nav_buttons.insert(name.to_string(), btn);
        nav_labels.insert(name.to_string(), lbl);
    }
    let sidebar = {
        let mut st = rc.borrow_mut();
        st.nav_buttons = nav_buttons;
        st.nav_labels = nav_labels;
        st.sidebar.set_child(Some(&nav));
        st.sidebar.clone()
    };
    sidebar
}

pub fn show_page(rc: &Rc<RefCell<GuiState>>, name: &str) {
    let valid_name = if PAGES.iter().any(|(k, _)| *k == name) {
        name
    } else {
        "position"
    };
    let is_saved = valid_name == "saved";
    let buttons: Vec<(String, Button)> = {
        let st = rc.borrow();
        st.stack.set_visible_child_name(valid_name);
        st.nav_buttons
            .iter()
            .map(|(k, b)| (k.clone(), b.clone()))
            .collect()
    };
    for (page, btn) in buttons {
        btn.set_visible(true);
        if page == valid_name {
            btn.add_css_class("selected");
            btn.update_property(&[AccessibleProperty::Description("Current page")]);
        } else {
            btn.remove_css_class("selected");
            btn.update_property(&[AccessibleProperty::Description("")]);
        }
    }
    if is_saved {
        refresh_saved(rc);
    }
    update_layout(rc);
}

fn update_layout(rc: &Rc<RefCell<GuiState>>) {
    let win_opt = {
        let mut st = rc.borrow_mut();
        let width = st.shell_width;
        let desired_scale = st.cfg.app.zoom_level.clamp(0.5, 2.0);
        if (st.ui_scale - desired_scale).abs() > 1e-4 {
            st.ui_scale = desired_scale;
            load_theme(&st.theme_provider, desired_scale);
        }
        let scale = st.ui_scale;
        let min_sidebar_width = (680.0 * scale.min(1.25)).round() as i32;
        let sidebar_px = (198.0 * scale).round() as i32;

        let show_sidebar = st.sidebar_open && width >= min_sidebar_width;
        st.sidebar.set_visible(show_sidebar);
        st.sidebar_button
            .set_label(if show_sidebar { "Hide sidebar" } else { "Show sidebar" });
        st.sidebar_button.set_sensitive(width >= min_sidebar_width);

        let body_width = width - if show_sidebar { sidebar_px } else { 0 };
        let narrow = body_width < (620.0 * scale.min(1.25)).round() as i32;
        let compact = body_width < (460.0 * scale.min(1.25)).round() as i32;
        if compact {
            st.window.add_css_class("compact");
        } else {
            st.window.remove_css_class("compact");
        }

        let compact_ori = if compact {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        };
        st.designer_toolbar.set_orientation(compact_ori);
        st.move_tip.set_orientation(compact_ori);
        st.toggle_tip.set_orientation(compact_ori);

        st.designer_columns.set_orientation(if narrow {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        });
        st.designer_columns.set_homogeneous(!narrow);
        st.designer_columns.set_spacing(14);
        st.move_values
            .set_orientation(if body_width < (520.0 * scale.min(1.25)).round() as i32 {
                Orientation::Vertical
            } else {
                Orientation::Horizontal
            });
        Some(st.window.clone())
    };
    if let Some(w) = win_opt {
        push_toplevel_icons(&w);
    }
}

// --- Screen 1: Explore -------------------------------------------------------

fn gallery_card(
    cfg: Config,
    description: &str,
    on_apply: Box<dyn Fn()>,
    on_remove: Option<Box<dyn Fn()>>,
) -> GBox {
    let card = vbox(6, &["gallery-card"]);
    let canvas = styled(DrawingArea::new(), &["gallery-preview"]);
    let pb = if !cfg.crosshair.image.is_empty() {
        load_pixbuf(&cfg.crosshair.image, cfg.crosshair.size as i32, false)
    } else {
        None
    };
    let cfg_draw = cfg.clone();
    canvas.set_draw_func(move |_, ctx, w, h| {
        paint_preview_backdrop(ctx, w, h, 0);
        paint_preview(ctx, w, h, &cfg_draw, pb.as_ref(), 0.0, 2.0);
    });
    card.append(&canvas);

    let title_str = if cfg.designer.name.is_empty() {
        "Untitled Crosshair"
    } else {
        &cfg.designer.name
    };
    let title = mk_label(title_str, &["card-name"], false);
    title.set_ellipsize(pango::EllipsizeMode::End);
    card.append(&title);

    let desc = mk_label(description, &["card-desc"], true);
    desc.set_ellipsize(pango::EllipsizeMode::End);
    card.append(&desc);

    card.append(&mk_button(
        "USE CROSSHAIR",
        "tinted-blue-button",
        None,
        move |_| {
            on_apply();
        },
    ));
    if let Some(rm) = on_remove {
        card.append(&mk_button("Remove", "secondary-button", None, move |_| {
            rm();
        }));
    }
    card
}

fn build_explore_page(rc: &Rc<RefCell<GuiState>>) -> GBox {
    let (title_lbl, sub_lbl, search) = {
        let st = rc.borrow();
        (
            st.explore_title_lbl.clone(),
            st.explore_sub_lbl.clone(),
            st.explore_search_entry.clone(),
        )
    };
    let page = vbox(0, &["content-page"]);
    page.append(&title_lbl);
    page.append(&sub_lbl);
    page.append(&search);

    let filter_bar = styled(
        FlowBox::builder()
            .selection_mode(SelectionMode::None)
            .max_children_per_line(12)
            .column_spacing(6)
            .row_spacing(6)
            .homogeneous(false)
            .halign(Align::Start)
            .build(),
        &["filter-bar"],
    );
    filter_bar.set_margin_top(10);
    filter_bar.set_margin_bottom(14);

    let active_filter = Rc::new(RefCell::new("All".to_string()));
    let mut first_pill: Option<ToggleButton> = None;
    let mut filter_pills: Vec<ToggleButton> = Vec::new();
    for &cat in EXPLORE_FILTERS {
        let pill = styled(ToggleButton::with_label(cat), &["filter-pill"]);
        if let Some(first) = &first_pill {
            pill.set_group(Some(first));
        } else {
            pill.set_active(true);
            first_pill = Some(pill.clone());
        }
        filter_bar.append(&pill);
        filter_pills.push(pill);
    }
    page.append(&filter_bar);

    let empty = mk_label("No crosshairs match that filter.", &["muted"], true);
    empty.set_visible(false);
    page.append(&empty);

    let flow = styled(
        FlowBox::builder()
            .selection_mode(SelectionMode::None)
            .max_children_per_line(5)
            .min_children_per_line(1)
            .column_spacing(12)
            .row_spacing(12)
            .homogeneous(true)
            .valign(Align::Start)
            .build(),
        &["gallery-grid"],
    );
    page.append(&flow);

    let presets = Rc::new(builtin_presets());
    let populate: Rc<dyn Fn()> = {
        let flow_c = flow.clone();
        let search_c = search.clone();
        let empty_c = empty.clone();
        let af = Rc::clone(&active_filter);
        let presets_c = Rc::clone(&presets);
        let weak = Rc::downgrade(rc);
        Rc::new(move || {
            while let Some(ch) = flow_c.first_child() {
                flow_c.remove(&ch);
            }
            let needle = search_c.text().trim().to_lowercase();
            let selected_cat = af.borrow().clone();
            for entry in presets_c.iter() {
                if selected_cat != "All" && !entry.tags.contains(&selected_cat.as_str()) {
                    continue;
                }
                if !needle.is_empty() {
                    let hay = format!(
                        "{} {} {}",
                        entry.name,
                        entry.description,
                        entry.tags.join(" ")
                    )
                    .to_lowercase();
                    if !hay.contains(&needle) {
                        continue;
                    }
                }
                let mut preset_cfg = Config::default();
                preset_cfg.crosshair = CrosshairConfig::default();
                preset_cfg.designer = entry.design.clone();
                let weak_ap = weak.clone();
                let cfg_ap = preset_cfg.clone();
                let card = gallery_card(
                    preset_cfg,
                    entry.description,
                    Box::new(move || {
                        if let Some(s) = weak_ap.upgrade() {
                            apply_preset(&s, &cfg_ap);
                        }
                    }),
                    None,
                );
                flow_c.append(&card);
            }
            empty_c.set_visible(flow_c.first_child().is_none());
        })
    };

    populate();

    {
        let pop = Rc::clone(&populate);
        search.connect_search_changed(move |_| pop());
    }
    for (pill, &cat) in filter_pills.into_iter().zip(EXPLORE_FILTERS.iter()) {
        let af = Rc::clone(&active_filter);
        let pop = Rc::clone(&populate);
        let cat_s = cat.to_string();
        pill.connect_toggled(move |b| {
            if b.is_active() {
                *af.borrow_mut() = cat_s.clone();
                pop();
            }
        });
    }

    page
}

// --- Screen 2: Saved ---------------------------------------------------------

fn build_saved_page(rc: &Rc<RefCell<GuiState>>) -> GBox {
    let (title_lbl, search, content) = {
        let st = rc.borrow();
        (
            st.saved_title_lbl.clone(),
            st.saved_search.clone(),
            st.saved_content.clone(),
        )
    };
    let page = vbox(12, &["content-page"]);
    page.append(&title_lbl);
    let weak = Rc::downgrade(rc);
    search.connect_search_changed(move |_| {
        if let Some(s) = weak.upgrade() {
            filter_saved(&s);
        }
    });
    page.append(&search);
    page.append(&content);
    page
}

pub fn refresh_saved(rc: &Rc<RefCell<GuiState>>) {
    let (saved_content, saved_search, presets_dir) = {
        let st = rc.borrow();
        (
            st.saved_content.clone(),
            st.saved_search.clone(),
            st.presets_dir.clone(),
        )
    };
    replace_children(&saved_content);

    let flow = styled(
        FlowBox::builder()
            .selection_mode(SelectionMode::None)
            .max_children_per_line(5)
            .min_children_per_line(1)
            .column_spacing(12)
            .row_spacing(12)
            .homogeneous(true)
            .halign(Align::Start)
            .valign(Align::Start)
            .build(),
        &["gallery-grid"],
    );

    let mut presets: Vec<(String, PathBuf, Config)> = Vec::new();
    if presets_dir.is_dir() {
        let mut paths: Vec<PathBuf> = fs::read_dir(&presets_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("toml"))
            .collect();
        paths.sort();
        for path in paths {
            if let Ok(cfg) = read_bundle(rc, &path) {
                presets.push((cfg.designer.name.to_lowercase(), path, cfg));
            }
        }
    }
    presets.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut saved_names: Vec<(FlowBoxChild, String)> = Vec::new();
    for (lower_name, path, cfg) in &presets {
        let weak_load = Rc::downgrade(rc);
        let p_load = path.clone();
        let weak_rm = Rc::downgrade(rc);
        let p_rm = path.clone();
        let n_rm = cfg.designer.name.clone();
        let card = gallery_card(
            cfg.clone(),
            "Saved design",
            Box::new(move || {
                if let Some(s) = weak_load.upgrade() {
                    load_preset(&s, &p_load);
                }
            }),
            Some(Box::new(move || {
                if let Some(s) = weak_rm.upgrade() {
                    remove_preset(&s, &p_rm, &n_rm);
                }
            })),
        );
        let child = FlowBoxChild::builder().child(&card).build();
        saved_names.push((child.clone(), lower_name.clone()));
        flow.append(&child);
    }

    saved_search.set_visible(!presets.is_empty());
    if !presets.is_empty() {
        let empty = mk_label("No saved designs match that search.", &["muted"], true);
        saved_content.append(&empty);
        saved_content.append(&flow);
        let weak_f = Rc::downgrade(rc);
        flow.set_filter_func(move |child| {
            let Some(s) = weak_f.upgrade() else {
                return true;
            };
            let st = s.borrow();
            let needle = st.saved_search.text().trim().to_lowercase();
            st.saved_names
                .iter()
                .find(|(c, _)| c == child)
                .map(|(_, n)| n.contains(&needle))
                .unwrap_or(false)
        });
        {
            let mut st = rc.borrow_mut();
            st.saved_flow = Some(flow);
            st.saved_names = saved_names;
            st.saved_empty = Some(empty);
        }
        filter_saved(rc);
    } else {
        {
            let mut st = rc.borrow_mut();
            st.saved_flow = None;
            st.saved_names.clear();
            st.saved_empty = None;
        }
        saved_content.append(&mk_label(
            "No saved crosshairs yet. Save a design in Designer to find it here.",
            &["muted"],
            true,
        ));
        let weak_o = Rc::downgrade(rc);
        let btn = mk_button("OPEN DESIGNER", "tinted-blue-button", None, move |_| {
            if let Some(s) = weak_o.upgrade() {
                show_page(&s, "designer");
            }
        });
        btn.set_halign(Align::Start);
        saved_content.append(&btn);
    }
}

pub fn filter_saved(rc: &Rc<RefCell<GuiState>>) {
    let (flow_opt, empty_opt, any_match) = {
        let st = rc.borrow();
        let needle = st.saved_search.text().trim().to_lowercase();
        let any = st.saved_names.iter().any(|(_, n)| n.contains(&needle));
        (st.saved_flow.clone(), st.saved_empty.clone(), any)
    };
    if let (Some(flow), Some(empty)) = (flow_opt, empty_opt) {
        flow.invalidate_filter();
        empty.set_visible(!any_match);
    }
}

pub fn save_preset(rc: &Rc<RefCell<GuiState>>) {
    let (name, entry) = {
        let st = rc.borrow();
        let raw = st.design_name.text().trim().to_string();
        let n = if raw.is_empty() {
            "Untitled Crosshair".to_string()
        } else {
            raw
        };
        (n, st.design_name.clone())
    };
    entry.set_text(&name);

    let mut hasher = Sha256::new();
    hasher.update(name.as_bytes());
    let fname = format!("{:x}.toml", hasher.finalize());
    let path = rc.borrow().presets_dir.join(fname);

    match portable_bundle(rc, false)
        .and_then(|b| save_portable_config(&b, false, &path).map_err(|e| e.to_string()))
    {
        Ok(()) => {
            notify(rc, &format!("Saved {name}"));
            let on_saved = rc.borrow().stack.visible_child_name().as_deref() == Some("saved");
            if on_saved {
                refresh_saved(rc);
            }
        }
        Err(e) => notify(rc, &format!("Could not save design: {e}")),
    }
}

pub fn load_preset(rc: &Rc<RefCell<GuiState>>, path: &Path) {
    match read_bundle(rc, path) {
        Ok(cfg) => apply_preset(rc, &cfg),
        Err(e) => notify(rc, &format!("Could not open design: {e}")),
    }
}

fn apply_preset(rc: &Rc<RefCell<GuiState>>, preset: &Config) {
    let snap = StyleSnapshot::from_cfg(preset);
    let changed = StyleSnapshot::from_cfg(&rc.borrow().cfg) != snap;
    if changed {
        remember_style(rc, None, None);
        replace_style(rc, &snap);
        apply_now(rc);
    }
    show_page(rc, "designer");
}

fn remove_preset(rc: &Rc<RefCell<GuiState>>, path: &Path, name: &str) {
    let parent = rc.borrow().window.clone();
    let msg = format!(
        "Remove {}?",
        if name.is_empty() { "this design" } else { name }
    );
    let prompt = AlertDialog::builder()
        .message(&msg)
        .modal(true)
        .detail("The saved preset will be deleted. Your current design will stay as it is.")
        .buttons(["Cancel", "Remove"])
        .default_button(0)
        .cancel_button(0)
        .build();

    let weak = Rc::downgrade(rc);
    let p_owned = path.to_path_buf();
    prompt.choose(Some(&parent), gio::Cancellable::NONE, move |res| {
        if res == Ok(1) {
            if let Some(s) = weak.upgrade() {
                if let Err(e) = fs::remove_file(&p_owned) {
                    notify(&s, &format!("Could not remove design: {e}"));
                    return;
                }
                refresh_saved(&s);
            }
        }
    });
}

// --- Screen 3: Designer ------------------------------------------------------

fn toolbar_contents(text: &str, image: &str) -> GBox {
    let c = hbox(0, &[]);
    c.set_halign(Align::Center);
    c.append(&mk_label(text, &[], false));
    c.append(&icon(image, "share-icon"));
    c
}

fn build_designer_page(rc: &Rc<RefCell<GuiState>>) -> GBox {
    let page = vbox(0, &["designer-page"]);
    let (toolbar, design_name, columns, preview_area, bg_btn, zoom_btn) = {
        let st = rc.borrow();
        (
            st.designer_toolbar.clone(),
            st.design_name.clone(),
            st.designer_columns.clone(),
            st.preview_area.clone(),
            st.stage_bg_btn.clone(),
            st.stage_zoom_btn.clone(),
        )
    };

    {
        let weak_n = Rc::downgrade(rc);
        design_name.connect_changed(move |entry| {
            if let Some(s) = weak_n.upgrade() {
                design_name_changed(&s, &entry.text());
            }
        });
    }
    toolbar.append(&design_name);

    let actions = hbox(0, &["designer-actions"]);
    {
        let weak_rst = Rc::downgrade(rc);
        let rst = mk_button("RESET", "toolbar-neutral-btn", None, move |_| {
            if let Some(s) = weak_rst.upgrade() {
                reset_design(&s);
            }
        });
        rst.set_tooltip_text(Some("Reset design to defaults"));
        actions.append(&rst);
    }

    let share = styled(MenuButton::new(), &["toolbar-neutral-btn"]);
    share.set_child(Some(&toolbar_contents("SHARE", "share")));
    let share_menu = Popover::new();
    let share_items = vbox(3, &[]);

    for (label_txt, kind) in [
        ("Import Design / Image...", "import"),
        ("Export Config (.toml)", "toml"),
        ("Export Image (.png)", "png"),
        ("Export Image (.svg)", "svg"),
        ("Copy Design TOML", "copy"),
    ] {
        let weak = Rc::downgrade(rc);
        let pop = share_menu.clone();
        let btn = mk_button(label_txt, "menu-item", None, move |_| {
            pop.popdown();
            if let Some(s) = weak.upgrade() {
                match kind {
                    "import" => open_file_dialog(&s),
                    "toml" => on_export_clicked(&s),
                    "png" => export_image(&s, "png"),
                    "svg" => export_image(&s, "svg"),
                    _ => copy_design(&s),
                }
            }
        });
        share_items.append(&btn);
    }
    share_menu.set_child(Some(&share_items));
    share.set_popover(Some(&share_menu));
    actions.append(&share);

    {
        let weak_save = Rc::downgrade(rc);
        let save_btn = mk_button("SAVE", "solid-blue-button", None, move |_| {
            if let Some(s) = weak_save.upgrade() {
                save_preset(&s);
            }
        });
        save_btn.set_child(Some(&toolbar_contents("SAVE", "saved")));
        save_btn.set_tooltip_text(Some("Save to your local presets (Ctrl+S)"));
        actions.append(&save_btn);
    }
    toolbar.append(&actions);
    page.append(&toolbar);

    // Full-width Live Preview Stage Banner
    let stage_overlay = styled(Overlay::new(), &["designer-stage-wrap"]);
    {
        let weak_draw = Rc::downgrade(rc);
        preview_area.set_draw_func(move |_, ctx, w, h| {
            let Some(s) = weak_draw.upgrade() else {
                return;
            };
            let st = s.borrow();
            paint_preview_backdrop(ctx, w, h, st.designer_backdrop);
            let zoom = [1.0, 2.0, 4.0, 8.0][st.designer_zoom % 4];
            paint_preview(
                ctx,
                w,
                h,
                &st.cfg,
                st.preview_pixbuf.as_ref(),
                st.preview_firing,
                zoom,
            );
        });
    }
    let stage_click = GestureClick::builder().button(1).build();
    {
        let weak_tf = Rc::downgrade(rc);
        stage_click.connect_pressed(move |_, _, _, _| {
            if let Some(s) = weak_tf.upgrade() {
                test_firing(&s);
            }
        });
    }
    preview_area.add_controller(stage_click);
    preview_area.set_tooltip_text(Some("Click to test firing bloom (Ctrl+P for large preview)"));
    stage_overlay.set_child(Some(&preview_area));

    bg_btn.set_halign(Align::Start);
    bg_btn.set_valign(Align::Start);
    bg_btn.set_tooltip_text(Some("Cycle preview backdrop"));
    {
        let weak_bg = Rc::downgrade(rc);
        bg_btn.connect_clicked(move |btn| {
            if let Some(s) = weak_bg.upgrade() {
                let (next_bg, area) = {
                    let mut st = s.borrow_mut();
                    st.designer_backdrop = (st.designer_backdrop + 1) % 3;
                    (st.designer_backdrop, st.preview_area.clone())
                };
                let lbl = match next_bg {
                    1 => "Light",
                    2 => "Checker",
                    _ => "Dark Grid",
                };
                btn.set_label(lbl);
                area.queue_draw();
            }
        });
    }
    stage_overlay.add_overlay(&bg_btn);

    zoom_btn.set_halign(Align::End);
    zoom_btn.set_valign(Align::Start);
    zoom_btn.set_tooltip_text(Some("Cycle preview zoom"));
    {
        let weak_zm = Rc::downgrade(rc);
        zoom_btn.connect_clicked(move |btn| {
            if let Some(s) = weak_zm.upgrade() {
                let (next_zm, area) = {
                    let mut st = s.borrow_mut();
                    st.designer_zoom = (st.designer_zoom + 1) % 4;
                    (st.designer_zoom, st.preview_area.clone())
                };
                let lbl = ["1x", "2x", "4x", "8x"][next_zm];
                btn.set_label(lbl);
                area.queue_draw();
            }
        });
    }
    stage_overlay.add_overlay(&zoom_btn);
    page.append(&stage_overlay);

    let left = vbox(0, &["design-column"]);
    let right = vbox(0, &["design-column"]);

    left.append(&build_design_card(
        rc,
        "Center Dot",
        &["dot_shape"],
        Some("dot_color"),
        &[("Opacity", "dot_opacity", ""), ("Diameter", "dot_diameter", "")],
    ));
    left.append(&build_design_card(
        rc,
        "Outline",
        &["outline_target"],
        Some("outline_color"),
        &[
            ("Opacity", "outline_opacity", ""),
            ("Thickness", "outline_thickness", ""),
        ],
    ));
    right.append(&build_design_card(
        rc,
        "Lines",
        &["line_shape", "line_tip"],
        Some("line_color"),
        &[
            ("Opacity", "line_opacity", ""),
            ("Length", "line_length", ""),
            ("Thickness", "line_thickness", ""),
            ("Offset", "line_offset", ""),
        ],
    ));
    right.append(&build_design_card(
        rc,
        "Firing",
        &["firing_shape"],
        None,
        &[
            ("Duration", "firing_duration", "s"),
            ("Start Delay", "firing_delay", "s"),
            ("Bloom", "firing_bloom", "px"),
        ],
    ));

    columns.append(&left);
    columns.append(&right);
    page.append(&columns);

    let drop = DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let weak_drop = Rc::downgrade(rc);
    drop.connect_drop(move |_, value, _, _| {
        if let Some(s) = weak_drop.upgrade() {
            if let Ok(file_list) = value.get::<gdk::FileList>() {
                return import_drop(&s, &file_list);
            }
        }
        false
    });
    page.add_controller(drop);
    page
}

fn build_design_card(
    rc: &Rc<RefCell<GuiState>>,
    title: &str,
    groups: &[&str],
    color_key: Option<&str>,
    sliders: &[(&str, &str, &str)],
) -> GBox {
    let card = vbox(0, &["design-card"]);
    let head = hbox(0, &["card-head"]);
    head.append(&mk_label(title, &["card-title"], false));

    for &grp in groups {
        head.append(&build_design_choice_group(rc, grp));
    }
    head.append(&GBox::builder().hexpand(true).build());

    if let Some(ckey) = color_key {
        let swatch = styled(DrawingArea::new(), &["swatch"]);
        let key_owned = ckey.to_string();
        let weak_sw = Rc::downgrade(rc);
        swatch.set_draw_func(move |_, ctx, width, height| {
            let Some(s) = weak_sw.upgrade() else {
                return;
            };
            let hex = {
                let st = s.borrow();
                match key_owned.as_str() {
                    "dot_color" => st.cfg.designer.dot_color.clone(),
                    "line_color" => st.cfg.designer.line_color.clone(),
                    _ => st.cfg.designer.outline_color.clone(),
                }
            };
            let (r, g, b, _) = hex_to_rgba(&hex, 1.0);
            ctx.set_source_rgba(r, g, b, 1.0);
            ctx.rectangle(0.0, 0.0, width as f64, height as f64);
            let _ = ctx.fill();
        });
        rc.borrow_mut().swatches.insert(ckey.to_string(), swatch.clone());

        let weak_pick = Rc::downgrade(rc);
        let ckey_pick = ckey.to_string();
        let label_txt = format!("{title} color");
        let pick = mk_button(&label_txt, "plain", None, move |_| {
            if let Some(s) = weak_pick.upgrade() {
                choose_color(&s, &ckey_pick, false);
            }
        });
        pick.add_css_class("swatch-button");
        pick.set_valign(Align::Center);
        pick.set_child(Some(&swatch));
        pick.set_tooltip_text(Some(&label_txt));
        pick.update_property(&[AccessibleProperty::Label(&label_txt)]);
        head.append(&pick);
    }

    card.append(&head);
    let controls = vbox(0, &["design-controls"]);
    for &(txt, key, unit) in sliders {
        controls.append(&build_designer_slider(rc, title, txt, key, unit));
    }
    card.append(&controls);
    card
}

fn build_design_choice_group(rc: &Rc<RefCell<GuiState>>, key: &str) -> GBox {
    let group = hbox(0, &["shape-group"]);
    if key == "outline_target" {
        group.add_css_class("outline-targets");
    }
    group.set_valign(Align::Center);

    let mut buttons: BTreeMap<String, ToggleButton> = BTreeMap::new();
    let mut first_btn: Option<ToggleButton> = None;

    for &choice in design_choices(key).unwrap_or(&[]) {
        let (btn, desc) = if key == "outline_target" {
            let mut titled = choice.to_string();
            if let Some(r) = titled.get_mut(0..1) {
                r.make_ascii_uppercase();
            }
            let d = match choice {
                "off" => "Hide outlines without resetting their settings",
                "both" => "Outline the visible center dot and lines",
                "dot" => "Outline only the center dot when visible",
                _ => "Outline only the lines when visible",
            };
            (ToggleButton::with_label(&titled), d)
        } else {
            let b = ToggleButton::new();
            b.set_child(Some(&icon(choice, "shape-icon")));
            let d = if key == "firing_shape" {
                if choice == "t" {
                    "Hide top arm while firing"
                } else {
                    "Keep line shape while firing"
                }
            } else {
                shape_label(choice)
            };
            (b, d)
        };

        if let Some(first) = &first_btn {
            btn.set_group(Some(first));
        } else {
            first_btn = Some(btn.clone());
        }
        btn.set_tooltip_text(Some(desc));
        btn.update_property(&[AccessibleProperty::Label(desc)]);

        let weak = Rc::downgrade(rc);
        let key_s = key.to_string();
        let choice_s = choice.to_string();
        btn.connect_clicked(move |b| {
            if !b.is_active() {
                return;
            }
            if let Some(s) = weak.upgrade() {
                design_choice_changed(&s, &key_s, &choice_s);
            }
        });
        group.append(&btn);
        buttons.insert(choice.to_string(), btn);
    }

    rc.borrow_mut()
        .design_buttons
        .insert(key.to_string(), buttons);
    group
}

fn format_slider_value(val: f64, digits: u32, unit: &str) -> String {
    if digits == 0 {
        format!("{}{unit}", val.round() as i64)
    } else {
        let mult = 10_f64.powi(digits as i32);
        let rounded = (val * mult).round() / mult;
        let mut s = format!("{rounded:.prec$}", prec = digits as usize);
        if s.contains('.') {
            while s.ends_with('0') {
                s.pop();
            }
            if s.ends_with('.') {
                s.pop();
            }
        }
        format!("{s}{unit}")
    }
}

fn build_designer_slider(
    rc: &Rc<RefCell<GuiState>>,
    title: &str,
    text: &str,
    key: &str,
    unit: &str,
) -> GBox {
    let (lower, upper, step) = design_range(key).unwrap();
    let digits: u32 = if (step - 1.0).abs() < 1e-6 {
        0
    } else if (step - 0.1).abs() < 1e-6 {
        1
    } else {
        2
    };
    let adj = Adjustment::new(lower, lower, upper, step, step * 10.0, 0.0);
    rc.borrow_mut()
        .design_adjustments
        .insert(key.to_string(), adj.clone());

    let scale = Scale::builder()
        .adjustment(&adj)
        .digits(digits as i32)
        .draw_value(false)
        .hexpand(true)
        .build();
    let full_lbl = format!("{title} {text}");
    scale.update_property(&[AccessibleProperty::Label(&full_lbl)]);
    scale.set_tooltip_text(Some(&full_lbl));
    scale.connect_change_value(move |sc, _, value| {
        let snapped = lower + ((value - lower) / step).round() * step;
        let mult = 10_f64.powi(digits as i32);
        sc.set_value(((snapped * mult).round() / mult).clamp(lower, upper));
        glib::Propagation::Proceed
    });

    let value_label = mk_label(
        &format_slider_value(adj.value(), digits, unit),
        &["value-label"],
        false,
    );
    let val_lbl_cb = value_label.clone();
    let unit_s = unit.to_string();
    let key_s = key.to_string();
    let weak = Rc::downgrade(rc);
    adj.connect_value_changed(move |a| {
        let mult = 10_f64.powi(digits as i32);
        let v = if digits == 0 {
            a.value().round()
        } else {
            (a.value() * mult).round() / mult
        };
        val_lbl_cb.set_text(&format_slider_value(v, digits, &unit_s));
        if let Some(s) = weak.upgrade() {
            design_numeric_changed(&s, &key_s, v);
        }
    });

    let control = hbox(0, &["design-row"]);
    control.append(&mk_label(text, &["slider-label"], false));
    control.append(&scale);
    control.append(&value_label);
    control
}

// --- Screen 4: Position / Toggle ---------------------------------------------

fn build_position_page(rc: &Rc<RefCell<GuiState>>) -> GBox {
    let page = vbox(0, &["content-page"]);
    let st = rc.borrow();

    let movement = vbox(0, &["position-section"]);
    movement.append(&st.pos_move_title_lbl);

    let hint = hbox(4, &[]);
    add_shortcut_keys(
        &hint,
        gdk::ModifierType::ALT_MASK | gdk::ModifierType::SHIFT_MASK,
        None,
    );
    hint.append(&mk_label("+", &[], false));
    st.move_tip.append(&hint);

    let arrows = hbox(4, &[]);
    for dir in ["left", "up", "down", "right"] {
        let tile = hbox(0, &["keycap", "key-icon"]);
        tile.set_hexpand(false);
        tile.set_halign(Align::Center);
        tile.set_valign(Align::Center);
        let sym = icon(dir, "action-icon");
        sym.set_hexpand(true);
        tile.append(&sym);
        arrows.append(&tile);
    }
    arrows.append(&mk_label("shortcut in game", &[], true));
    st.move_tip.append(&arrows);
    movement.append(&st.move_tip);

    for (idx, (axis_lbl, minus, plus)) in [("X", "left", "right"), ("Y", "down", "up")]
        .into_iter()
        .enumerate()
    {
        let group = hbox(0, &[]);
        group.append(&mk_label(axis_lbl, &["axis-label"], false));
        let weak_m = Rc::downgrade(rc);
        group.append(&mk_button(
            &format!("Move {minus}"),
            "arrow-button",
            Some((minus, "action-icon")),
            move |_| {
                if let Some(s) = weak_m.upgrade() {
                    move_crosshair(&s, minus);
                }
            },
        ));

        let entry = st.position_entries[idx].clone();
        {
            let weak_ch = Rc::downgrade(rc);
            entry.connect_changed(move |e| {
                if let Some(s) = weak_ch.upgrade() {
                    position_entered(&s, e, idx);
                }
            });
        }
        {
            let weak_act = Rc::downgrade(rc);
            entry.connect_activate(move |e| {
                if let Some(s) = weak_act.upgrade() {
                    normalize_position_entry(&s, e, idx);
                }
            });
        }
        let focus = EventControllerFocus::new();
        {
            let weak_f = Rc::downgrade(rc);
            let entry_f = entry.clone();
            focus.connect_leave(move |_| {
                if let Some(s) = weak_f.upgrade() {
                    normalize_position_entry(&s, &entry_f, idx);
                }
            });
        }
        entry.add_controller(focus);
        group.append(&entry);

        let weak_p = Rc::downgrade(rc);
        group.append(&mk_button(
            &format!("Move {plus}"),
            "arrow-button",
            Some((plus, "action-icon")),
            move |_| {
                if let Some(s) = weak_p.upgrade() {
                    move_crosshair(&s, plus);
                }
            },
        ));
        st.move_values.append(&group);
    }
    movement.append(&st.move_values);

    {
        let weak_ctr = Rc::downgrade(rc);
        let ctr_btn = mk_button("CENTER CROSSHAIR", "text-action", None, move |_| {
            if let Some(s) = weak_ctr.upgrade() {
                center_crosshair(&s);
            }
        });
        ctr_btn.set_halign(Align::Start);
        ctr_btn.set_margin_top(12);
        movement.append(&ctr_btn);
    }
    page.append(&movement);

    let toggle = vbox(0, &["position-section"]);
    toggle.append(&st.pos_toggle_title_lbl);
    toggle.append(&st.toggle_tip);

    let vis_choice = hbox(0, &["position-choice", "visibility-controls"]);
    vis_choice.set_halign(Align::Start);
    for (i, btn) in st.visibility_buttons.iter().enumerate() {
        let weak_v = Rc::downgrade(rc);
        btn.connect_clicked(move |_| {
            if let Some(s) = weak_v.upgrade() {
                set_visibility(&s, i);
            }
        });
        vis_choice.append(btn);
    }
    toggle.append(&vis_choice);
    page.append(&toggle);

    let hide = vbox(0, &["position-section"]);
    hide.append(&st.pos_hide_rc_title_lbl);
    hide.append(&st.pos_hide_rc_sub_lbl);
    let rc_choice = hbox(0, &["position-choice", "right-click-controls"]);
    rc_choice.set_halign(Align::Start);
    for (i, btn) in st.right_click_buttons.iter().enumerate() {
        let weak_r = Rc::downgrade(rc);
        btn.connect_clicked(move |_| {
            if let Some(s) = weak_r.upgrade() {
                set_right_click(&s, i);
            }
        });
        rc_choice.append(btn);
    }
    hide.append(&rc_choice);
    hide.append(&st.right_click_status);
    page.append(&hide);
    page
}

// --- Screen 5: Options -------------------------------------------------------

fn build_options_page(rc: &Rc<RefCell<GuiState>>) -> Overlay {
    init_extra_overlay_controls(rc);

    let (
        language_dropdown,
        opt_lang_title,
        opt_lang_sub,
        minimize_boot_buttons,
        opt_min_boot_title,
        opt_min_boot_sub,
        start_boot_buttons,
        opt_start_boot_title,
        opt_start_boot_sub,
        close_tray_buttons,
        opt_close_tray_title,
        opt_close_tray_sub,
        hw_accel_buttons,
        opt_hw_accel_title,
        opt_hw_accel_sub,
        zoom_minus_btn,
        zoom_plus_btn,
        zoom_value_lbl,
        opt_zoom_title,
        opt_zoom_sub,
        full_quit_btn,
    ) = {
        let st = rc.borrow();
        (
            st.language_dropdown.clone(),
            st.opt_lang_title.clone(),
            st.opt_lang_sub.clone(),
            st.minimize_boot_buttons.clone(),
            st.opt_min_boot_title.clone(),
            st.opt_min_boot_sub.clone(),
            st.start_boot_buttons.clone(),
            st.opt_start_boot_title.clone(),
            st.opt_start_boot_sub.clone(),
            st.close_tray_buttons.clone(),
            st.opt_close_tray_title.clone(),
            st.opt_close_tray_sub.clone(),
            st.hw_accel_buttons.clone(),
            st.opt_hw_accel_title.clone(),
            st.opt_hw_accel_sub.clone(),
            st.zoom_minus_btn.clone(),
            st.zoom_plus_btn.clone(),
            st.zoom_value_lbl.clone(),
            st.opt_zoom_title.clone(),
            st.opt_zoom_sub.clone(),
            st.full_quit_btn.clone(),
        )
    };

    let page = vbox(0, &["options-screen-root"]);
    page.set_hexpand(true);
    page.set_vexpand(true);

    let list = vbox(0, &[]);

    // 1. Language
    {
        let item = vbox(0, &["option-item"]);
        item.append(&opt_lang_title);
        item.append(&opt_lang_sub);
        let weak_lang = Rc::downgrade(rc);
        language_dropdown.connect_selected_notify(move |dd| {
            let Some(s) = weak_lang.upgrade() else { return };
            if s.borrow().loading {
                return;
            }
            let idx = dd.selected() as usize;
            let lang = SUPPORTED_LANGUAGES
                .get(idx)
                .copied()
                .unwrap_or("English")
                .to_string();
            let changed = {
                let mut st = s.borrow_mut();
                if st.cfg.app.language == lang {
                    false
                } else {
                    st.cfg.app.language = lang.clone();
                    true
                }
            };
            if changed {
                apply_language(&s, &lang);
                apply_now(&s);
            }
        });
        item.append(&language_dropdown);
        list.append(&item);
    }

    // Helper for OFF / ON segmented blocks
    let build_toggle_item = |title: &Label,
                             sub: &Label,
                             buttons: &[ToggleButton; 2],
                             on_toggle: Box<dyn Fn(&Rc<RefCell<GuiState>>, bool)>|
     -> GBox {
        let item = vbox(0, &["option-item"]);
        item.append(title);
        item.append(sub);
        let seg = hbox(0, &["option-segmented"]);
        seg.set_halign(Align::Start);
        let cb = Rc::new(on_toggle);
        for (i, btn) in buttons.iter().enumerate() {
            let weak = Rc::downgrade(rc);
            let cb_ref = Rc::clone(&cb);
            let enabled = i == 1;
            btn.connect_clicked(move |b| {
                if !b.is_active() {
                    return;
                }
                if let Some(s) = weak.upgrade() {
                    if s.borrow().loading {
                        return;
                    }
                    cb_ref(&s, enabled);
                }
            });
            seg.append(btn);
        }
        item.append(&seg);
        item
    };

    // 2. Minimize on Boot
    list.append(&build_toggle_item(
        &opt_min_boot_title,
        &opt_min_boot_sub,
        &minimize_boot_buttons,
        Box::new(|s, enabled| {
            let changed = {
                let mut st = s.borrow_mut();
                if st.cfg.app.minimize_on_boot == enabled {
                    false
                } else {
                    st.cfg.app.minimize_on_boot = enabled;
                    true
                }
            };
            if changed {
                apply_now(s);
            }
        }),
    ));

    // 3. Start on Boot
    list.append(&build_toggle_item(
        &opt_start_boot_title,
        &opt_start_boot_sub,
        &start_boot_buttons,
        Box::new(|s, enabled| {
            let (changed, should_sync_xdg) = {
                let mut st = s.borrow_mut();
                if st.cfg.app.start_on_boot == enabled {
                    (false, false)
                } else {
                    st.cfg.app.start_on_boot = enabled;
                    (true, st.autostart)
                }
            };
            if changed {
                if should_sync_xdg {
                    if let Err(e) = sync_boot_autostart(enabled, None) {
                        notify(s, &format!("Could not update boot autostart: {e}"));
                    }
                }
                apply_now(s);
            }
        }),
    ));

    // 4. Close to System Tray
    list.append(&build_toggle_item(
        &opt_close_tray_title,
        &opt_close_tray_sub,
        &close_tray_buttons,
        Box::new(|s, enabled| {
            let changed = {
                let mut st = s.borrow_mut();
                if st.cfg.app.close_to_tray == enabled {
                    false
                } else {
                    st.cfg.app.close_to_tray = enabled;
                    true
                }
            };
            if changed {
                sync_tray_state(s);
                apply_now(s);
            }
        }),
    ));

    // 5. Hardware Acceleration
    list.append(&build_toggle_item(
        &opt_hw_accel_title,
        &opt_hw_accel_sub,
        &hw_accel_buttons,
        Box::new(|s, enabled| {
            let changed = {
                let mut st = s.borrow_mut();
                if st.cfg.app.hardware_acceleration == enabled {
                    false
                } else {
                    st.cfg.app.hardware_acceleration = enabled;
                    true
                }
            };
            if changed {
                apply_now(s);
                notify(
                    s,
                    if enabled {
                        "Hardware acceleration enabled (takes effect on next launch)"
                    } else {
                        "Hardware acceleration disabled (takes effect on next launch)"
                    },
                );
            }
        }),
    ));

    // 6. Zoom Level
    {
        let item = vbox(0, &[]);
        item.append(&opt_zoom_title);
        item.append(&opt_zoom_sub);

        let zoom_row = hbox(0, &["zoom-controls-row"]);
        zoom_row.set_halign(Align::Start);

        {
            let weak_minus = Rc::downgrade(rc);
            zoom_minus_btn.connect_clicked(move |_| {
                if let Some(s) = weak_minus.upgrade() {
                    step_zoom(&s, -0.10);
                }
            });
        }
        {
            let weak_plus = Rc::downgrade(rc);
            zoom_plus_btn.connect_clicked(move |_| {
                if let Some(s) = weak_plus.upgrade() {
                    step_zoom(&s, 0.10);
                }
            });
        }

        zoom_row.append(&zoom_minus_btn);
        zoom_row.append(&zoom_value_lbl);
        zoom_row.append(&zoom_plus_btn);
        item.append(&zoom_row);
        list.append(&item);
    }

    page.append(&list);

    let sc = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .child(&page)
        .build();

    // Bottom-right anchored Full Quit button
    let opt_overlay = Overlay::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&sc)
        .build();
    full_quit_btn.set_halign(Align::End);
    full_quit_btn.set_valign(Align::End);
    {
        let weak_q = Rc::downgrade(rc);
        full_quit_btn.set_tooltip_text(Some(
            "Stop the overlay daemon and close Crosshair W completely",
        ));
        full_quit_btn.connect_clicked(move |_| {
            if let Some(s) = weak_q.upgrade() {
                full_exit(&s);
            }
        });
    }
    opt_overlay.add_overlay(&full_quit_btn);

    opt_overlay
}

pub fn apply_language(rc: &Rc<RefCell<GuiState>>, lang: &str) {
    let tr = translate(lang);
    let (
        nav_sec_get_started,
        nav_sec_settings,
        nav_labels,
        nav_buttons,
        opt_lang_title,
        opt_lang_sub,
        opt_min_boot_title,
        opt_min_boot_sub,
        opt_start_boot_title,
        opt_start_boot_sub,
        opt_close_tray_title,
        opt_close_tray_sub,
        opt_hw_accel_title,
        opt_hw_accel_sub,
        opt_zoom_title,
        opt_zoom_sub,
        full_quit_lbl,
        explore_title_lbl,
        explore_sub_lbl,
        explore_search_entry,
        saved_title_lbl,
        saved_search,
        pos_move_title_lbl,
        pos_toggle_title_lbl,
        pos_hide_rc_title_lbl,
        pos_hide_rc_sub_lbl,
    ) = {
        let st = rc.borrow();
        (
            st.nav_sec_get_started.clone(),
            st.nav_sec_settings.clone(),
            st.nav_labels.clone(),
            st.nav_buttons.clone(),
            st.opt_lang_title.clone(),
            st.opt_lang_sub.clone(),
            st.opt_min_boot_title.clone(),
            st.opt_min_boot_sub.clone(),
            st.opt_start_boot_title.clone(),
            st.opt_start_boot_sub.clone(),
            st.opt_close_tray_title.clone(),
            st.opt_close_tray_sub.clone(),
            st.opt_hw_accel_title.clone(),
            st.opt_hw_accel_sub.clone(),
            st.opt_zoom_title.clone(),
            st.opt_zoom_sub.clone(),
            st.full_quit_lbl.clone(),
            st.explore_title_lbl.clone(),
            st.explore_sub_lbl.clone(),
            st.explore_search_entry.clone(),
            st.saved_title_lbl.clone(),
            st.saved_search.clone(),
            st.pos_move_title_lbl.clone(),
            st.pos_toggle_title_lbl.clone(),
            st.pos_hide_rc_title_lbl.clone(),
            st.pos_hide_rc_sub_lbl.clone(),
        )
    };

    nav_sec_get_started.set_text(tr.nav_get_started);
    nav_sec_settings.set_text(tr.nav_settings);
    for (page_key, tr_txt) in [
        ("explore", tr.nav_explore),
        ("saved", tr.nav_saved),
        ("designer", tr.nav_designer),
        ("position", tr.nav_position),
        ("options", tr.nav_options),
    ] {
        if let Some(lbl) = nav_labels.get(page_key) {
            lbl.set_text(tr_txt);
        }
        if let Some(btn) = nav_buttons.get(page_key) {
            btn.update_property(&[AccessibleProperty::Label(tr_txt)]);
        }
    }

    opt_lang_title.set_text(tr.opt_language_title);
    opt_lang_sub.set_text(tr.opt_language_sub);
    opt_min_boot_title.set_text(tr.opt_minimize_boot_title);
    opt_min_boot_sub.set_text(tr.opt_minimize_boot_sub);
    opt_start_boot_title.set_text(tr.opt_start_boot_title);
    opt_start_boot_sub.set_text(tr.opt_start_boot_sub);
    opt_close_tray_title.set_text(tr.opt_close_tray_title);
    opt_close_tray_sub.set_text(tr.opt_close_tray_sub);
    opt_hw_accel_title.set_text(tr.opt_hw_accel_title);
    opt_hw_accel_sub.set_text(tr.opt_hw_accel_sub);
    opt_zoom_title.set_text(tr.opt_zoom_title);
    opt_zoom_sub.set_text(tr.opt_zoom_sub);
    full_quit_lbl.set_text(tr.opt_full_quit);

    explore_title_lbl.set_text(tr.explore_title);
    explore_sub_lbl.set_text(tr.explore_sub);
    explore_search_entry.set_placeholder_text(Some(tr.explore_search));
    saved_title_lbl.set_text(tr.saved_title);
    saved_search.set_placeholder_text(Some(tr.saved_search));
    pos_move_title_lbl.set_text(tr.pos_move_title);
    pos_toggle_title_lbl.set_text(tr.pos_toggle_title);
    pos_hide_rc_title_lbl.set_text(tr.pos_hide_rc_title);
    pos_hide_rc_sub_lbl.set_text(tr.pos_hide_rc_sub);
}

pub fn step_zoom(rc: &Rc<RefCell<GuiState>>, delta: f64) {
    let cur = rc.borrow().cfg.app.zoom_level;
    let next = ((cur + delta) * 10.0).round() / 10.0;
    set_zoom_level(rc, next);
}

pub fn set_zoom_level(rc: &Rc<RefCell<GuiState>>, zoom: f64) {
    let clamped = ((zoom.clamp(0.5, 2.0)) * 100.0).round() / 100.0;
    let (changed, is_loading, provider, lbl, minus_btn, plus_btn) = {
        let mut st = rc.borrow_mut();
        let ch = (st.cfg.app.zoom_level - clamped).abs() > 1e-4
            || (st.ui_scale - clamped).abs() > 1e-4;
        st.cfg.app.zoom_level = clamped;
        st.ui_scale = clamped;
        (
            ch,
            st.loading,
            st.theme_provider.clone(),
            st.zoom_value_lbl.clone(),
            st.zoom_minus_btn.clone(),
            st.zoom_plus_btn.clone(),
        )
    };
    lbl.set_text(&format!("{}%", (clamped * 100.0).round() as i64));
    minus_btn.set_sensitive(clamped > 0.505);
    plus_btn.set_sensitive(clamped < 1.995);
    if changed {
        load_theme(&provider, clamped);
        update_layout(rc);
        if !is_loading {
            schedule_apply(rc);
        }
    }
}

fn sync_tray_state(rc: &Rc<RefCell<GuiState>>) {
    let (want_tray, already_has_tray, win) = {
        let st = rc.borrow();
        (
            st.autostart && st.cfg.app.close_to_tray && !st.closing,
            st.tray_handle.is_some(),
            st.window.clone(),
        )
    };
    if want_tray && !already_has_tray {
        let weak = Rc::downgrade(rc);
        if let Some(handle) = TrayIconHandle::start(move |action| {
            let Some(s) = weak.upgrade() else { return };
            match action {
                TrayAction::ShowWindow => {
                    let w = s.borrow().window.clone();
                    w.set_visible(true);
                    push_toplevel_icons(&w);
                    w.present();
                }
                TrayAction::ToggleCrosshair => {
                    let cur = {
                        let st = s.borrow();
                        st.next_visibility
                            .or(st.pending_visibility)
                            .unwrap_or(st.visible)
                    };
                    set_visibility(&s, usize::from(cur));
                }
                TrayAction::ExitApp => {
                    full_exit(&s);
                }
            }
        }) {
            let hold = win.application().map(|a| a.hold());
            let mut st = rc.borrow_mut();
            st.tray_handle = Some(handle);
            st.tray_hold = hold;
        }
    } else if !want_tray && already_has_tray {
        let (old_tray, old_hold) = {
            let mut st = rc.borrow_mut();
            (st.tray_handle.take(), st.tray_hold.take())
        };
        drop(old_tray);
        drop(old_hold);
    }
}

fn init_extra_overlay_controls(rc: &Rc<RefCell<GuiState>>) {
    let (
        extra_panel,
        output_dropdown,
        monitor_model,
        start_visible_check,
        global_shortcuts_check,
        shortcut_status,
        legacy_controls,
        legacy_color,
        legacy_swatch,
        legacy_color_label,
        size_adj,
        opacity_adj,
        thickness_adj,
        gap_adj,
        gap_row,
        thickness_row,
        status_button,
        applied_label,
        socket_path,
    ) = {
        let st = rc.borrow();
        (
            st.extra_panel.clone(),
            st.output_dropdown.clone(),
            st.monitor_model.clone(),
            st.start_visible_check.clone(),
            st.global_shortcuts_check.clone(),
            st.shortcut_status.clone(),
            st.legacy_controls.clone(),
            st.legacy_color.clone(),
            st.legacy_swatch.clone(),
            st.legacy_color_label.clone(),
            st.size_adj.clone(),
            st.opacity_adj.clone(),
            st.thickness_adj.clone(),
            st.gap_adj.clone(),
            st.gap_row.clone(),
            st.thickness_row.clone(),
            st.status_button.clone(),
            st.applied_label.clone(),
            st.socket_path.clone(),
        )
    };

    {
        let weak_o = Rc::downgrade(rc);
        output_dropdown.connect_selected_notify(move |dd| {
            if let Some(s) = weak_o.upgrade() {
                if s.borrow().loading {
                    return;
                }
                let sel = dd.selected() as usize;
                let val_opt = s.borrow().output_values.get(sel).cloned();
                if let Some(val) = val_opt {
                    keep_center_position(&s);
                    s.borrow_mut().cfg.crosshair.output = val;
                    push_live_now(&s);
                    schedule_apply(&s);
                }
            }
        });
    }
    {
        let weak_m = Rc::downgrade(rc);
        let sig = monitor_model.connect_items_changed(move |_, _, _, _| {
            if let Some(s) = weak_m.upgrade() {
                update_outputs(&s);
            }
        });
        rc.borrow_mut().monitor_signal = Some(sig);
    }
    {
        let weak_sv = Rc::downgrade(rc);
        start_visible_check.connect_toggled(move |cb| {
            if let Some(s) = weak_sv.upgrade() {
                if !s.borrow().loading {
                    s.borrow_mut().cfg.daemon.start_visible = cb.is_active();
                    apply_now(&s);
                }
            }
        });
    }
    {
        let weak_gs = Rc::downgrade(rc);
        global_shortcuts_check.connect_toggled(move |cb| {
            if let Some(s) = weak_gs.upgrade() {
                if !s.borrow().loading {
                    s.borrow_mut().cfg.daemon.global_shortcuts = cb.is_active();
                    apply_now(&s);
                }
            }
        });
    }

    let ctl_bin = find_sibling_binary("crosshairctl");
    let ctl_q = shell_quote(&ctl_bin.to_string_lossy());
    let sock_arg = if socket_path != default_socket_path() {
        format!(" --socket {}", shell_quote(&socket_path.to_string_lossy()))
    } else {
        String::new()
    };
    let cli_commands: String = ["toggle", "move-left", "move-up", "move-down", "move-right"]
        .iter()
        .map(|a| format!("{ctl_q} {a}{sock_arg}"))
        .collect::<Vec<_>>()
        .join("\n");

    let disp_lbl = mk_label("Overlay display", &["muted"], false);
    extra_panel.append(&mk_card(
        "Overlay Display & Daemon",
        &[
            disp_lbl.upcast_ref(),
            output_dropdown.upcast_ref(),
            start_visible_check.upcast_ref(),
            global_shortcuts_check.upcast_ref(),
            shortcut_status.upcast_ref(),
        ],
    ));

    let choices = styled(
        FlowBox::builder()
            .selection_mode(SelectionMode::None)
            .max_children_per_line(5)
            .column_spacing(6)
            .row_spacing(6)
            .halign(Align::Start)
            .build(),
        &["mode-flow"],
    );

    let mut shape_buttons = BTreeMap::new();
    for (shape, text) in [
        ("designer", "Designer"),
        ("cross", "Cross"),
        ("dot", "Dot"),
        ("circle", "Circle"),
        ("image", "Custom Image..."),
    ] {
        let btn = styled(
            ToggleButton::with_label(text),
            &["secondary-button", "mode-pill"],
        );
        let weak_t = Rc::downgrade(rc);
        let mode_s = shape.to_string();
        btn.connect_toggled(move |b| {
            if let Some(s) = weak_t.upgrade() {
                mode_toggled(&s, b, &mode_s);
            }
        });
        choices.append(&btn);
        shape_buttons.insert(shape.to_string(), btn);
    }
    rc.borrow_mut().shape_buttons = shape_buttons;

    {
        let weak_sw = Rc::downgrade(rc);
        legacy_swatch.set_draw_func(move |_, ctx, w, h| {
            let Some(s) = weak_sw.upgrade() else { return };
            let hex = s.borrow().cfg.crosshair.color.clone();
            let (r, g, b, _) = hex_to_rgba(&hex, 1.0);
            ctx.set_source_rgba(r, g, b, 1.0);
            ctx.rectangle(0.0, 0.0, w as f64, h as f64);
            let _ = ctx.fill();
        });
        let chip_box = hbox(8, &[]);
        chip_box.set_valign(Align::Center);
        chip_box.append(&legacy_swatch);
        chip_box.append(&legacy_color_label);
        legacy_color.set_child(Some(&chip_box));

        let weak_lc = Rc::downgrade(rc);
        legacy_color.connect_clicked(move |_| {
            if let Some(s) = weak_lc.upgrade() {
                choose_color(&s, "color", true);
            }
        });
    }

    for (text, key, adj, digits, row_box) in [
        ("Size", "size", size_adj, 0u32, hbox(10, &[])),
        ("Opacity", "opacity", opacity_adj, 2u32, hbox(10, &[])),
        ("Thickness", "thickness", thickness_adj, 0u32, thickness_row),
        ("Center gap", "gap", gap_adj, 0u32, gap_row),
    ] {
        let slider = Scale::builder()
            .adjustment(&adj)
            .hexpand(true)
            .draw_value(false)
            .build();
        let spin = SpinButton::builder()
            .adjustment(&adj)
            .digits(digits)
            .width_chars(5)
            .build();
        row_box.append(&mk_label(text, &["legacy-row-label"], false));
        row_box.append(&slider);
        row_box.append(&spin);
        slider.update_property(&[AccessibleProperty::Label(text)]);
        spin.update_property(&[AccessibleProperty::Label(text)]);

        let weak_l = Rc::downgrade(rc);
        let key_s = key.to_string();
        adj.connect_value_changed(move |a| {
            if let Some(s) = weak_l.upgrade() {
                legacy_changed(&s, a.value(), &key_s);
            }
        });
        legacy_controls.append(&row_box);
    }
    legacy_controls.append(&legacy_color);
    extra_panel.append(&mk_card(
        "Custom image and classic shapes",
        &[choices.upcast_ref(), legacy_controls.upcast_ref()],
    ));

    let actions = styled(
        FlowBox::builder()
            .selection_mode(SelectionMode::None)
            .max_children_per_line(5)
            .column_spacing(8)
            .row_spacing(8)
            .halign(Align::Start)
            .build(),
        &["action-flow"],
    );
    {
        let weak_im = Rc::downgrade(rc);
        actions.append(&mk_button("Import Config", "secondary-button", None, move |_| {
            if let Some(s) = weak_im.upgrade() {
                on_import_clicked(&s);
            }
        }));
    }
    {
        let weak_ex = Rc::downgrade(rc);
        actions.append(&mk_button("Export Config", "secondary-button", None, move |_| {
            if let Some(s) = weak_ex.upgrade() {
                on_export_clicked(&s);
            }
        }));
    }
    {
        let weak_cp = Rc::downgrade(rc);
        actions.append(&mk_button(
            "Copy CLI Shortcuts",
            "secondary-button",
            None,
            move |_| {
                if let Some(s) = weak_cp.upgrade() {
                    s.borrow().window.clipboard().set_text(&cli_commands);
                    notify(&s, "CLI shortcut commands copied");
                }
            },
        ));
    }
    {
        let weak_sw = Rc::downgrade(rc);
        status_button.connect_clicked(move |_| {
            if let Some(s) = weak_sw.upgrade() {
                switch_overlay(&s);
            }
        });
    }
    actions.append(&status_button);
    extra_panel.append(&mk_card(
        "Configuration & Overlay Control",
        &[actions.upcast_ref(), applied_label.upcast_ref()],
    ));
}

pub fn open_advanced_overlay_dialog(rc: &Rc<RefCell<GuiState>>) {
    let existing = rc.borrow().advanced_dialog.clone();
    if let Some(dlg) = existing {
        dlg.present();
        return;
    }

    let (parent, extra_panel) = {
        let st = rc.borrow();
        (st.window.clone(), st.extra_panel.clone())
    };
    let dlg = Window::builder()
        .title("Overlay & Classic Shapes")
        .transient_for(&parent)
        .destroy_with_parent(true)
        .hide_on_close(true)
        .default_width(620)
        .default_height(520)
        .build();
    dlg.add_css_class("cw-app");
    apply_window_icon(&dlg);

    let sc = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .build();
    let wrap = vbox(12, &["preview-window"]);
    wrap.append(&extra_panel);
    sc.set_child(Some(&wrap));
    dlg.set_child(Some(&sc));

    let esc = EventControllerKey::new();
    let dlg_esc = dlg.clone();
    esc.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape {
            dlg_esc.close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    dlg.add_controller(esc);

    rc.borrow_mut().advanced_dialog = Some(dlg.clone());
    dlg.present();
}

pub fn full_exit(rc: &Rc<RefCell<GuiState>>) {
    rc.borrow_mut().force_quit = true;
    apply_now(rc);
    let (sock, autostart, old_tray, old_hold) = {
        let mut st = rc.borrow_mut();
        (
            st.socket_path.clone(),
            st.autostart,
            st.tray_handle.take(),
            st.tray_hold.take(),
        )
    };
    drop(old_tray);
    drop(old_hold);
    if autostart {
        let _ = send_control_command("quit", &sock);
    }
    {
        let mut st = rc.borrow_mut();
        if let Some(mut child) = st.child_process.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    let win = rc.borrow().window.clone();
    if let Some(app) = win.application() {
        let _ = on_close_request(rc);
        win.destroy();
        app.quit();
    } else {
        win.close();
    }
}

// --- Shortcuts, Live State & IPC ---------------------------------------------

fn refresh_shortcut_tip(rc: &Rc<RefCell<GuiState>>) {
    let (toggle_tip, shortcut) = {
        let st = rc.borrow();
        (st.toggle_tip.clone(), st.cfg.daemon.toggle_shortcut.clone())
    };
    replace_children(&toggle_tip);
    let (key, mods) = parse_shortcut_accel(&shortcut);
    let hint = hbox(4, &[]);
    if key != gdk::Key::VoidSymbol {
        add_shortcut_keys(&hint, mods, Some(key));
        hint.append(&mk_label("shortcut in game", &[], true));
    } else {
        hint.append(&mk_label("No toggle shortcut assigned.", &[], false));
    }
    toggle_tip.append(&hint);
    let weak = Rc::downgrade(rc);
    let change = mk_button("CHANGE SHORTCUT", "text-action", None, move |_| {
        if let Some(s) = weak.upgrade() {
            open_change_shortcut_dialog(&s);
        }
    });
    change.add_css_class("change-shortcut");
    change.set_halign(Align::Start);
    toggle_tip.append(&change);
}

fn open_change_shortcut_dialog(rc: &Rc<RefCell<GuiState>>) {
    let (parent, initial_shortcut) = {
        let st = rc.borrow();
        (st.window.clone(), st.cfg.daemon.toggle_shortcut.clone())
    };
    let dlg = Window::builder()
        .transient_for(&parent)
        .modal(true)
        .resizable(false)
        .destroy_with_parent(true)
        .title("Change Shortcut")
        .default_width(360)
        .build();
    dlg.add_css_class("cw-app");
    apply_window_icon(&dlg);

    let content = vbox(0, &["shortcut-dialog"]);
    content.append(&mk_label("Change Shortcut", &["section-title"], false));
    content.append(&mk_label(
        "Press the combination you want to use.",
        &[],
        true,
    ));

    let selected = Rc::new(RefCell::new(initial_shortcut.clone()));
    let (k, m) = parse_shortcut_accel(&initial_shortcut);
    let initial_label = if k != gdk::Key::VoidSymbol {
        gtk4::accelerator_get_label(k, m).to_string()
    } else {
        "Unassigned".to_string()
    };
    let display_lbl = mk_label(&initial_label, &["muted"], false);
    content.append(&display_lbl);

    let register = CheckButton::with_label("Register shortcuts with the desktop");
    register.set_active(true);
    content.append(&register);

    let actions = hbox(8, &[]);
    let dlg_cancel = dlg.clone();
    actions.append(&mk_button("Cancel", "secondary-button", None, move |_| {
        dlg_cancel.close();
    }));

    let weak_save = Rc::downgrade(rc);
    let sel_save = Rc::clone(&selected);
    let reg_save = register.clone();
    let dlg_save = dlg.clone();
    actions.append(&mk_button(
        "Save Shortcut",
        "solid-blue-button",
        None,
        move |_| {
            if let Some(s) = weak_save.upgrade() {
                let active = reg_save.is_active();
                let gs_check = {
                    let mut st = s.borrow_mut();
                    st.cfg.daemon.toggle_shortcut = sel_save.borrow().clone();
                    st.cfg.daemon.global_shortcuts = active;
                    st.loading = true;
                    st.global_shortcuts_check.clone()
                };
                gs_check.set_active(active);
                s.borrow_mut().loading = false;
                refresh_shortcut_tip(&s);
                apply_now(&s);
            }
            dlg_save.close();
        },
    ));
    content.append(&actions);

    let ctrl = EventControllerKey::new();
    ctrl.set_propagation_phase(PropagationPhase::Capture);
    let dlg_key = dlg.clone();
    let sel_key = Rc::clone(&selected);
    let disp_key = display_lbl.clone();
    ctrl.connect_key_pressed(move |_, key, _, state| {
        if key == gdk::Key::Escape {
            dlg_key.close();
            return glib::Propagation::Stop;
        }
        let mods = state & gtk4::accelerator_get_default_mod_mask();
        if mods.is_empty() || matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab) {
            return glib::Propagation::Proceed;
        }
        let lower = key.to_lower();
        let is_move = mods == (gdk::ModifierType::ALT_MASK | gdk::ModifierType::SHIFT_MASK)
            && matches!(
                key,
                gdk::Key::Left | gdk::Key::Right | gdk::Key::Up | gdk::Key::Down
            );
        if !is_move && gtk4::accelerator_valid(lower, mods) {
            let candidate = gtk4::accelerator_name(lower, mods).to_string();
            if portal_trigger(&candidate).is_some() {
                *sel_key.borrow_mut() = candidate;
                disp_key.set_text(&gtk4::accelerator_get_label(lower, mods));
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    });
    dlg.add_controller(ctrl);
    dlg.set_child(Some(&content));
    dlg.present();
}

pub fn on_key_pressed(
    rc: &Rc<RefCell<GuiState>>,
    key: gdk::Key,
    _code: u32,
    state: gdk::ModifierType,
) -> bool {
    let mods = state & gtk4::accelerator_get_default_mod_mask();
    let lower = key.to_lower();

    let (focus, toggle_sc, global_actions, design_name_entry) = {
        let st = rc.borrow();
        let ga = st
            .daemon_state
            .as_ref()
            .map(|d| d.global_actions.clone())
            .unwrap_or_default();
        (
            gtk4::prelude::GtkWindowExt::focus(&st.window),
            st.cfg.daemon.toggle_shortcut.clone(),
            ga,
            st.design_name.clone(),
        )
    };

    let typing_text = focus
        .as_ref()
        .is_some_and(|w| w.is::<gtk4::Editable>())
        && !(mods.intersects(
            gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK,
        ));

    if lower != gdk::Key::VoidSymbol
        && !typing_text
        && (lower, mods) == parse_shortcut_accel(&toggle_sc)
    {
        if !global_actions.iter().any(|a| a == "toggle") {
            let desired = {
                let st = rc.borrow();
                st.next_visibility
                    .or(st.pending_visibility)
                    .unwrap_or(st.visible)
            };
            set_visibility(rc, usize::from(desired));
        }
        return true;
    }

    if mods == (gdk::ModifierType::ALT_MASK | gdk::ModifierType::SHIFT_MASK) {
        let dir = match lower {
            gdk::Key::Left => Some("left"),
            gdk::Key::Right => Some("right"),
            gdk::Key::Up => Some("up"),
            gdk::Key::Down => Some("down"),
            _ => None,
        };
        if let Some(d) = dir {
            if !global_actions.iter().any(|a| a == d) {
                move_crosshair(rc, d);
            }
            return true;
        }
    }

    let ctrl = gdk::ModifierType::CONTROL_MASK;
    let shift = gdk::ModifierType::SHIFT_MASK;
    if mods == ctrl || mods == (ctrl | shift) {
        match key {
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                step_zoom(rc, 0.10);
                return true;
            }
            gdk::Key::minus | gdk::Key::underscore | gdk::Key::KP_Subtract => {
                step_zoom(rc, -0.10);
                return true;
            }
            gdk::Key::_0 | gdk::Key::KP_0 if mods == ctrl => {
                set_zoom_level(rc, 1.0);
                return true;
            }
            _ => {}
        }
    }
    if mods == ctrl {
        match lower {
            gdk::Key::o => {
                open_file_dialog(rc);
                return true;
            }
            gdk::Key::p => {
                open_preview(rc);
                return true;
            }
            gdk::Key::s => {
                save_preset(rc);
                return true;
            }
            gdk::Key::Home | gdk::Key::KP_Home => {
                center_crosshair(rc);
                return true;
            }
            _ => {}
        }
        if key == gdk::Key::Home {
            center_crosshair(rc);
            return true;
        }
    }

    let editing_other_text = focus.as_ref().is_some_and(|f| {
        f.is::<gtk4::Editable>()
            && f != design_name_entry.upcast_ref::<gtk4::Widget>()
            && !f.is_ancestor(&design_name_entry)
    });
    if !editing_other_text {
        if mods == ctrl && lower == gdk::Key::z {
            return undo_design(rc);
        }
        if (mods == (ctrl | shift) && lower == gdk::Key::z)
            || (mods == ctrl && lower == gdk::Key::y)
        {
            return redo_design(rc);
        }
    }
    false
}

fn push_live_now(rc: &Rc<RefCell<GuiState>>) {
    let st = rc.borrow();
    if st.autostart && !st.closing {
        if let Some(worker) = &st.worker {
            worker.push_live(&st.socket_path, &st.cfg);
        }
    }
}

pub fn move_crosshair(rc: &Rc<RefCell<GuiState>>, direction: &str) {
    if let Some((dx, dy)) = move_delta(direction) {
        let (rx, ry) = {
            let st = rc.borrow();
            (st.rel_offset_x + dx, st.rel_offset_y + dy)
        };
        set_position(rc, rx, ry);
        sync_position_inputs(rc);
    }
}

pub fn center_crosshair(rc: &Rc<RefCell<GuiState>>) {
    set_position(rc, 0, 0);
    sync_position_inputs(rc);
    notify(rc, "Crosshair centered");
}

fn position_entered(rc: &Rc<RefCell<GuiState>>, entry: &Entry, index: usize) {
    if rc.borrow().loading {
        return;
    }
    let Ok(val) = entry.text().parse::<i64>() else {
        return;
    };
    if val.abs() <= POSITION_LIMIT {
        let (rx, ry) = {
            let st = rc.borrow();
            if index == 0 {
                (val, st.rel_offset_y)
            } else {
                (st.rel_offset_x, -val)
            }
        };
        set_position(rc, rx, ry);
    }
}

fn normalize_position_entry(rc: &Rc<RefCell<GuiState>>, entry: &Entry, index: usize) {
    let v = {
        let st = rc.borrow();
        if index == 0 {
            st.rel_offset_x
        } else {
            -st.rel_offset_y
        }
    };
    entry.set_text(&v.to_string());
}

fn sync_position_inputs(rc: &Rc<RefCell<GuiState>>) {
    let (prev_loading, e0, e1, rx, ry) = {
        let mut st = rc.borrow_mut();
        let prev = st.loading;
        st.loading = true;
        (
            prev,
            st.position_entries[0].clone(),
            st.position_entries[1].clone(),
            st.rel_offset_x,
            st.rel_offset_y,
        )
    };
    e0.set_text(&rx.to_string());
    e1.set_text(&(-ry).to_string());
    rc.borrow_mut().loading = prev_loading;
}

pub fn set_position(rc: &Rc<RefCell<GuiState>>, x: i64, y: i64) {
    let cx = x.clamp(-POSITION_LIMIT, POSITION_LIMIT);
    let cy = y.clamp(-POSITION_LIMIT, POSITION_LIMIT);
    let changed = {
        let mut st = rc.borrow_mut();
        if (cx, cy) == (st.rel_offset_x, st.rel_offset_y) {
            false
        } else {
            st.rel_offset_x = cx;
            st.rel_offset_y = cy;
            st.cfg.crosshair.center_x = Some(cx);
            st.cfg.crosshair.center_y = Some(cy);
            st.position_dirty = true;
            true
        }
    };
    if changed {
        push_live_now(rc);
        schedule_apply(rc);
    }
}

fn set_right_click(rc: &Rc<RefCell<GuiState>>, index: usize) {
    let enabled = index != 0;
    let (btn, status_lbl, prev_loading) = {
        let mut st = rc.borrow_mut();
        if st.loading {
            return;
        }
        let prev = st.loading;
        st.loading = true;
        st.cfg.daemon.hide_on_right_click = enabled;
        (
            st.right_click_buttons[index].clone(),
            st.right_click_status.clone(),
            prev,
        )
    };
    btn.set_active(true);
    status_lbl.set_visible(enabled);
    rc.borrow_mut().loading = prev_loading;
    push_live_now(rc);
    apply_now(rc);
}

fn choose_color(rc: &Rc<RefCell<GuiState>>, key: &str, legacy: bool) {
    let (parent, current_hex) = {
        let st = rc.borrow();
        let hex = if legacy {
            st.cfg.crosshair.color.clone()
        } else {
            match key {
                "dot_color" => st.cfg.designer.dot_color.clone(),
                "line_color" => st.cfg.designer.line_color.clone(),
                _ => st.cfg.designer.outline_color.clone(),
            }
        };
        (st.window.clone(), hex)
    };

    let rgba = gdk::RGBA::parse(&current_hex)
        .unwrap_or_else(|_| gdk::RGBA::new(0.0, 1.0, 0.0, 1.0));
    let title = if legacy {
        "Choose crosshair color".to_string()
    } else {
        format!("Choose {} color", key.replace('_', " "))
    };
    let dialog = ColorDialog::builder()
        .title(&title)
        .with_alpha(false)
        .build();

    let weak = Rc::downgrade(rc);
    let key_s = key.to_string();
    dialog.choose_rgba(
        Some(&parent),
        Some(&rgba),
        gio::Cancellable::NONE,
        move |res| {
            let Ok(color) = res else { return };
            let Some(s) = weak.upgrade() else { return };
            let rgb = format!(
                "#{:02X}{:02X}{:02X}",
                (color.red() * 255.0).round() as u8,
                (color.green() * 255.0).round() as u8,
                (color.blue() * 255.0).round() as u8,
            );
            if legacy {
                let same = s.borrow().cfg.crosshair.color == rgb;
                if same {
                    return;
                }
                remember_style(&s, None, None);
                let (lbl, sw) = {
                    let mut st = s.borrow_mut();
                    st.cfg.crosshair.color = rgb.clone();
                    (st.legacy_color_label.clone(), st.legacy_swatch.clone())
                };
                lbl.set_text(&rgb);
                sw.queue_draw();
                refresh_preview(&s);
                push_live_now(&s);
                schedule_apply(&s);
            } else {
                design_choice_changed(&s, &key_s, &rgb);
                if let Some(sw) = s.borrow().swatches.get(&key_s) {
                    sw.queue_draw();
                }
            }
        },
    );
}

fn design_name_changed(rc: &Rc<RefCell<GuiState>>, raw: &str) {
    if rc.borrow().loading {
        return;
    }
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    if clean != raw {
        let entry = {
            let mut st = rc.borrow_mut();
            st.loading = true;
            st.design_name.clone()
        };
        entry.set_text(&clean);
        rc.borrow_mut().loading = false;
    }
    if rc.borrow().cfg.designer.name == clean {
        return;
    }
    remember_style(rc, Some("name"), None);
    rc.borrow_mut().cfg.designer.name = clean;
    refresh_preview(rc);
    schedule_apply(rc);
}

fn design_choice_changed(rc: &Rc<RefCell<GuiState>>, key: &str, value: &str) {
    if rc.borrow().loading {
        return;
    }
    let mut bump_thickness = false;
    let mut bump_opacity = false;
    {
        let st = rc.borrow();
        let cur = match key {
            "dot_shape" => &st.cfg.designer.dot_shape,
            "line_shape" => &st.cfg.designer.line_shape,
            "line_tip" => &st.cfg.designer.line_tip,
            "outline_target" => &st.cfg.designer.outline_target,
            "firing_shape" => &st.cfg.designer.firing_shape,
            "dot_color" => &st.cfg.designer.dot_color,
            "line_color" => &st.cfg.designer.line_color,
            "outline_color" => &st.cfg.designer.outline_color,
            _ => return,
        };
        if key == "outline_target" && value != "off" {
            if st.cfg.designer.outline_thickness == 0 {
                bump_thickness = true;
            }
            if st.cfg.designer.outline_opacity == 0.0 {
                bump_opacity = true;
            }
        }
        if cur == value && !bump_thickness && !bump_opacity {
            return;
        }
    }

    remember_style(rc, None, None);
    if key == "outline_target" {
        keep_center_position(rc);
    }

    let need_designer_mode = {
        let mut st = rc.borrow_mut();
        match key {
            "dot_shape" => st.cfg.designer.dot_shape = value.to_string(),
            "line_shape" => st.cfg.designer.line_shape = value.to_string(),
            "line_tip" => st.cfg.designer.line_tip = value.to_string(),
            "outline_target" => st.cfg.designer.outline_target = value.to_string(),
            "firing_shape" => st.cfg.designer.firing_shape = value.to_string(),
            "dot_color" => st.cfg.designer.dot_color = value.to_string(),
            "line_color" => st.cfg.designer.line_color = value.to_string(),
            "outline_color" => st.cfg.designer.outline_color = value.to_string(),
            _ => {}
        }
        if bump_thickness {
            st.cfg.designer.outline_thickness = 1;
        }
        if bump_opacity {
            st.cfg.designer.outline_opacity = 1.0;
        }
        st.current_mode != "designer"
    };

    if bump_thickness || bump_opacity {
        let (t_adj, o_adj, tv, ov) = {
            let mut st = rc.borrow_mut();
            st.loading = true;
            (
                st.design_adjustments.get("outline_thickness").cloned(),
                st.design_adjustments.get("outline_opacity").cloned(),
                st.cfg.designer.outline_thickness as f64,
                st.cfg.designer.outline_opacity,
            )
        };
        if bump_thickness {
            if let Some(a) = t_adj {
                a.set_value(tv);
            }
        }
        if bump_opacity {
            if let Some(a) = o_adj {
                a.set_value(ov);
            }
        }
        rc.borrow_mut().loading = false;
    }

    if need_designer_mode {
        select_mode(rc, "designer", "", false);
    }
    refresh_preview(rc);
    push_live_now(rc);
    schedule_apply(rc);
}

fn design_numeric_changed(rc: &Rc<RefCell<GuiState>>, key: &str, value: f64) {
    if rc.borrow().loading {
        return;
    }
    let unchanged = {
        let d = &rc.borrow().cfg.designer;
        match key {
            "dot_opacity" => (d.dot_opacity - value).abs() < 1e-9,
            "dot_diameter" => d.dot_diameter == value.round() as i64,
            "line_opacity" => (d.line_opacity - value).abs() < 1e-9,
            "line_length" => d.line_length == value.round() as i64,
            "line_thickness" => d.line_thickness == value.round() as i64,
            "line_offset" => d.line_offset == value.round() as i64,
            "outline_opacity" => (d.outline_opacity - value).abs() < 1e-9,
            "outline_thickness" => d.outline_thickness == value.round() as i64,
            "firing_duration" => (d.firing_duration - value).abs() < 1e-9,
            "firing_delay" => (d.firing_delay - value).abs() < 1e-9,
            "firing_bloom" => d.firing_bloom == value.round() as i64,
            _ => true,
        }
    };
    if unchanged {
        return;
    }

    remember_style(rc, Some(key), None);
    if matches!(key, "outline_thickness" | "outline_opacity") {
        keep_center_position(rc);
    }

    let need_designer_mode = {
        let mut st = rc.borrow_mut();
        let d = &mut st.cfg.designer;
        match key {
            "dot_opacity" => d.dot_opacity = value,
            "dot_diameter" => d.dot_diameter = value.round() as i64,
            "line_opacity" => d.line_opacity = value,
            "line_length" => d.line_length = value.round() as i64,
            "line_thickness" => d.line_thickness = value.round() as i64,
            "line_offset" => d.line_offset = value.round() as i64,
            "outline_opacity" => d.outline_opacity = value,
            "outline_thickness" => d.outline_thickness = value.round() as i64,
            "firing_duration" => d.firing_duration = value,
            "firing_delay" => d.firing_delay = value,
            "firing_bloom" => d.firing_bloom = value.round() as i64,
            _ => {}
        }
        st.current_mode != "designer"
    };

    if need_designer_mode {
        select_mode(rc, "designer", "", false);
    }
    refresh_preview(rc);
    push_live_now(rc);
    schedule_apply(rc);
}

fn remember_style(
    rc: &Rc<RefCell<GuiState>>,
    group: Option<&str>,
    explicit_snapshot: Option<StyleSnapshot>,
) {
    let (undo_btn, redo_btn, has_undo) = {
        let mut st = rc.borrow_mut();
        let now = Instant::now();
        let same_group = match (group, st.history_group.as_deref(), st.history_time) {
            (Some(g), Some(prev), Some(t)) => {
                g == prev && now.duration_since(t) <= Duration::from_millis(450)
            }
            _ => false,
        };
        if !same_group {
            let snap = explicit_snapshot.unwrap_or_else(|| StyleSnapshot::from_cfg(&st.cfg));
            if st.undo_styles.len() >= 50 {
                st.undo_styles.pop_front();
            }
            st.undo_styles.push_back(snap);
        }
        st.history_group = group.map(String::from);
        st.history_time = Some(now);
        st.redo_styles.clear();
        (
            st.undo_button.clone(),
            st.redo_button.clone(),
            !st.undo_styles.is_empty(),
        )
    };
    undo_btn.set_sensitive(has_undo);
    redo_btn.set_sensitive(false);
}

fn sync_history_buttons(rc: &Rc<RefCell<GuiState>>) {
    let (ub, rb, u, r) = {
        let st = rc.borrow();
        (
            st.undo_button.clone(),
            st.redo_button.clone(),
            !st.undo_styles.is_empty(),
            !st.redo_styles.is_empty(),
        )
    };
    ub.set_sensitive(u);
    rb.set_sensitive(r);
}

pub fn undo_design(rc: &Rc<RefCell<GuiState>>) -> bool {
    let snap_opt = {
        let mut st = rc.borrow_mut();
        let Some(prev) = st.undo_styles.pop_back() else {
            return false;
        };
        let cur = StyleSnapshot::from_cfg(&st.cfg);
        if st.redo_styles.len() >= 50 {
            st.redo_styles.pop_front();
        }
        st.redo_styles.push_back(cur);
        st.history_group = None;
        Some(prev)
    };
    sync_history_buttons(rc);
    if let Some(snap) = snap_opt {
        replace_style(rc, &snap);
        true
    } else {
        false
    }
}

pub fn redo_design(rc: &Rc<RefCell<GuiState>>) -> bool {
    let snap_opt = {
        let mut st = rc.borrow_mut();
        let Some(next) = st.redo_styles.pop_back() else {
            return false;
        };
        let cur = StyleSnapshot::from_cfg(&st.cfg);
        if st.undo_styles.len() >= 50 {
            st.undo_styles.pop_front();
        }
        st.undo_styles.push_back(cur);
        st.history_group = None;
        Some(next)
    };
    sync_history_buttons(rc);
    if let Some(snap) = snap_opt {
        replace_style(rc, &snap);
        true
    } else {
        false
    }
}

fn replace_style(rc: &Rc<RefCell<GuiState>>, snap: &StyleSnapshot) {
    keep_center_position(rc);
    snap.apply_to(&mut rc.borrow_mut().cfg);
    populate_from_cfg(rc);
    push_live_now(rc);
    schedule_apply(rc);
}

fn reset_design(rc: &Rc<RefCell<GuiState>>) {
    let mut def_cfg = Config::default();
    def_cfg.designer.name = rc.borrow().cfg.designer.name.clone();
    let target = StyleSnapshot::from_cfg(&def_cfg);
    let current = StyleSnapshot::from_cfg(&rc.borrow().cfg);
    if current != target {
        remember_style(rc, None, None);
        replace_style(rc, &target);
        notify(rc, "Design reset. Ctrl+Z to undo.");
    }
}

fn preview_description(st: &GuiState) -> &'static str {
    let (c, d) = (&st.cfg.crosshair, &st.cfg.designer);
    if !c.image.is_empty() && st.preview_pixbuf.is_none() {
        return "The custom image is missing or could not be loaded.";
    }
    if c.opacity == 0.0 && (c.shape != "designer" || !c.image.is_empty()) {
        return "This crosshair is fully transparent. Increase its opacity in Options.";
    }
    if c.shape == "designer"
        && c.image.is_empty()
        && !(d.dot_opacity > 0.0 || (d.line_opacity > 0.0 && d.line_length > 0))
    {
        return "The crosshair is invisible. Increase Center Dot or Lines opacity.";
    }
    "Changes appear here as you edit. Click the preview or Test Firing to check the animation."
}

fn refresh_preview(rc: &Rc<RefCell<GuiState>>) {
    let key = {
        let st = rc.borrow();
        (st.cfg.crosshair.image.clone(), st.cfg.crosshair.size)
    };
    let need_load = rc.borrow().preview_image_key.as_ref() != Some(&key);
    if need_load {
        let pb = if !key.0.is_empty() {
            load_pixbuf(&key.0, key.1 as i32, false)
        } else {
            None
        };
        let mut st = rc.borrow_mut();
        st.preview_image_key = Some(key);
        st.preview_pixbuf = pb;
    }
    let (pa, lp_opt, det_opt, desc) = {
        let st = rc.borrow();
        (
            st.preview_area.clone(),
            st.large_preview.clone(),
            st.preview_details.clone(),
            preview_description(&st),
        )
    };
    pa.queue_draw();
    if let Some(lp) = lp_opt {
        lp.queue_draw();
    }
    if let Some(det) = det_opt {
        det.set_text(desc);
    }
}

fn paint_preview(
    ctx: &cairo::Context,
    width: i32,
    height: i32,
    cfg: &Config,
    pixbuf: Option<&Pixbuf>,
    firing: f64,
    zoom: f64,
) {
    let (c, d) = (&cfg.crosshair, &cfg.designer);
    let extent = crosshair_extent(c, d);
    let vector = c.shape == "designer" && c.image.is_empty();
    let denom = (if vector { extent - 4 } else { extent }).max(1) as f64;
    let fit = ((width.min(height) - 2).max(1) as f64) / denom;
    let factor = zoom.min(fit);

    let _ = ctx.save();
    ctx.translate(
        (width as f64 - extent as f64 * factor) / 2.0,
        (height as f64 - extent as f64 * factor) / 2.0,
    );
    ctx.scale(factor, factor);
    render_crosshair(
        ctx,
        extent as f64,
        extent as f64,
        c,
        pixbuf,
        false,
        d,
        firing,
    );
    let _ = ctx.restore();
}

pub fn open_preview(rc: &Rc<RefCell<GuiState>>) {
    let existing = rc.borrow().preview_dialog.clone();
    if let Some(dlg) = existing {
        dlg.present();
        return;
    }

    let parent = rc.borrow().window.clone();
    let dlg = Window::builder()
        .title("Crosshair Preview")
        .transient_for(&parent)
        .destroy_with_parent(true)
        .hide_on_close(true)
        .default_width(540)
        .default_height(400)
        .build();
    dlg.add_css_class("cw-app");
    apply_window_icon(&dlg);

    let content = vbox(14, &["preview-window"]);
    let heading = hbox(8, &[]);
    let title = mk_label("Crosshair Preview", &["section-title"], false);
    title.set_hexpand(true);
    heading.append(&title);
    let dlg_close = dlg.clone();
    let close = mk_button(
        "Close Preview",
        "plain",
        Some(("close", "window-icon")),
        move |_| {
            dlg_close.close();
        },
    );
    close.set_size_request(26, 26);
    heading.append(&close);
    content.append(&heading);

    let large_preview = styled(
        DrawingArea::builder().hexpand(true).vexpand(true).build(),
        &["preview-stage"],
    );
    large_preview.update_property(&[AccessibleProperty::Label("Live crosshair preview")]);

    let backdrop = DropDown::from_strings(&["Dark Grid", "Light", "Checkerboard"]);
    backdrop.update_property(&[AccessibleProperty::Label("Preview background")]);
    let zoom_dd = DropDown::from_strings(&["Actual Size", "2x Zoom", "4x Zoom", "8x Zoom"]);
    zoom_dd.set_selected(2);
    zoom_dd.update_property(&[AccessibleProperty::Label("Preview zoom")]);

    {
        let lp = large_preview.clone();
        backdrop.connect_selected_notify(move |_| lp.queue_draw());
    }
    {
        let lp = large_preview.clone();
        zoom_dd.connect_selected_notify(move |_| lp.queue_draw());
    }

    {
        let weak_draw = Rc::downgrade(rc);
        let bd_draw = backdrop.clone();
        let zm_draw = zoom_dd.clone();
        large_preview.set_draw_func(move |_, ctx, w, h| {
            paint_preview_backdrop(ctx, w, h, bd_draw.selected());
            let zoom = match zm_draw.selected() {
                0 => 1.0,
                1 => 2.0,
                2 => 4.0,
                _ => 8.0,
            };
            if let Some(s) = weak_draw.upgrade() {
                let st = s.borrow();
                paint_preview(
                    ctx,
                    w,
                    h,
                    &st.cfg,
                    st.preview_pixbuf.as_ref(),
                    st.preview_firing,
                    zoom,
                );
            }
        });
    }

    let click = GestureClick::builder().button(1).build();
    {
        let weak_tf = Rc::downgrade(rc);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(s) = weak_tf.upgrade() {
                test_firing(&s);
            }
        });
    }
    large_preview.add_controller(click);
    content.append(&large_preview);

    let controls = hbox(8, &[]);
    controls.append(&backdrop);
    controls.append(&zoom_dd);
    controls.append(&GBox::builder().hexpand(true).build());
    {
        let weak_tf = Rc::downgrade(rc);
        controls.append(&mk_button(
            "Test Firing",
            "solid-blue-button",
            None,
            move |_| {
                if let Some(s) = weak_tf.upgrade() {
                    test_firing(&s);
                }
            },
        ));
    }
    content.append(&controls);

    let details = mk_label(preview_description(&rc.borrow()), &["muted"], true);
    content.append(&details);
    dlg.set_child(Some(&content));

    let esc = EventControllerKey::new();
    let dlg_esc = dlg.clone();
    esc.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape {
            dlg_esc.close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    dlg.add_controller(esc);

    {
        let mut st = rc.borrow_mut();
        st.preview_dialog = Some(dlg.clone());
        st.large_preview = Some(large_preview);
        st.preview_backdrop = Some(backdrop);
        st.preview_zoom = Some(zoom_dd);
        st.preview_details = Some(details);
    }
    dlg.present();
}

pub fn test_firing(rc: &Rc<RefCell<GuiState>>) {
    let (need_timer, pa, lp_opt) = {
        let mut st = rc.borrow_mut();
        st.preview_fired_at = Some(Instant::now());
        st.preview_firing = 0.0;
        (
            st.preview_source.is_none(),
            st.preview_area.clone(),
            st.large_preview.clone(),
        )
    };
    pa.queue_draw();
    if let Some(lp) = lp_opt {
        lp.queue_draw();
    }
    if need_timer {
        let weak = Rc::downgrade(rc);
        let sid = glib::timeout_add_local(Duration::from_millis(16), move || {
            let Some(s) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let (done, pa, lp_opt) = {
                let mut st = s.borrow_mut();
                let elapsed = st
                    .preview_fired_at
                    .map(|t| t.elapsed().as_secs_f64())
                    .unwrap_or(999.0);
                let val = firing_progress(&st.cfg.designer, elapsed);
                st.preview_firing = val.unwrap_or(0.0);
                if val.is_none() {
                    st.preview_source = None;
                }
                (val.is_none(), st.preview_area.clone(), st.large_preview.clone())
            };
            pa.queue_draw();
            if let Some(lp) = lp_opt {
                lp.queue_draw();
            }
            if done {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        rc.borrow_mut().preview_source = Some(sid);
    }
}

// --- Config Population & Daemon Sync -----------------------------------------

fn populate_from_cfg(rc: &Rc<RefCell<GuiState>>) {
    let (
        c,
        d,
        dm,
        app_cfg,
        design_name,
        design_adjs,
        design_btns,
        swatches,
        size_adj,
        opacity_adj,
        thickness_adj,
        gap_adj,
        legacy_color_lbl,
        legacy_sw,
        cur_mode,
        shape_buttons,
        start_visible_check,
        global_shortcuts_check,
        rc_btn,
        lang_dd,
        min_boot_btn,
        start_boot_btn,
        close_tray_btn,
        hw_accel_btn,
    ) = {
        let mut st = rc.borrow_mut();
        st.loading = true;
        let c = st.cfg.crosshair.clone();
        let d = st.cfg.designer.clone();
        let dm = st.cfg.daemon.clone();
        let app_cfg = st.cfg.app.clone();
        st.current_mode = if !c.image.is_empty() {
            "image".to_string()
        } else {
            c.shape.clone()
        };
        let cur_mode = st.current_mode.clone();
        (
            c,
            d,
            dm.clone(),
            app_cfg.clone(),
            st.design_name.clone(),
            st.design_adjustments.clone(),
            st.design_buttons.clone(),
            st.swatches.clone(),
            st.size_adj.clone(),
            st.opacity_adj.clone(),
            st.thickness_adj.clone(),
            st.gap_adj.clone(),
            st.legacy_color_label.clone(),
            st.legacy_swatch.clone(),
            cur_mode,
            st.shape_buttons.clone(),
            st.start_visible_check.clone(),
            st.global_shortcuts_check.clone(),
            st.right_click_buttons[usize::from(dm.hide_on_right_click)].clone(),
            st.language_dropdown.clone(),
            st.minimize_boot_buttons[usize::from(app_cfg.minimize_on_boot)].clone(),
            st.start_boot_buttons[usize::from(app_cfg.start_on_boot)].clone(),
            st.close_tray_buttons[usize::from(app_cfg.close_to_tray)].clone(),
            st.hw_accel_buttons[usize::from(app_cfg.hardware_acceleration)].clone(),
        )
    };

    design_name.set_text(&d.name);
    for (key, adj) in &design_adjs {
        let v = match key.as_str() {
            "dot_opacity" => d.dot_opacity,
            "dot_diameter" => d.dot_diameter as f64,
            "line_opacity" => d.line_opacity,
            "line_length" => d.line_length as f64,
            "line_thickness" => d.line_thickness as f64,
            "line_offset" => d.line_offset as f64,
            "outline_opacity" => d.outline_opacity,
            "outline_thickness" => d.outline_thickness as f64,
            "firing_duration" => d.firing_duration,
            "firing_delay" => d.firing_delay,
            "firing_bloom" => d.firing_bloom as f64,
            _ => continue,
        };
        adj.set_value(v);
    }
    for (key, buttons) in &design_btns {
        let choice = match key.as_str() {
            "dot_shape" => &d.dot_shape,
            "line_shape" => &d.line_shape,
            "line_tip" => &d.line_tip,
            "outline_target" => &d.outline_target,
            "firing_shape" => &d.firing_shape,
            _ => continue,
        };
        if let Some(btn) = buttons.get(choice) {
            btn.set_active(true);
        }
    }
    for sw in swatches.values() {
        sw.queue_draw();
    }
    size_adj.set_value(c.size as f64);
    opacity_adj.set_value(c.opacity);
    thickness_adj.set_value(c.thickness as f64);
    gap_adj.set_value(c.gap as f64);
    legacy_color_lbl.set_text(&c.color);
    legacy_sw.queue_draw();

    for (shape, btn) in &shape_buttons {
        btn.set_active(shape == &cur_mode);
    }
    start_visible_check.set_active(dm.start_visible);
    global_shortcuts_check.set_active(dm.global_shortcuts);
    rc_btn.set_active(true);

    let lang_idx = SUPPORTED_LANGUAGES
        .iter()
        .position(|&l| l == app_cfg.language)
        .unwrap_or(0) as u32;
    lang_dd.set_selected(lang_idx);
    min_boot_btn.set_active(true);
    start_boot_btn.set_active(true);
    close_tray_btn.set_active(true);
    hw_accel_btn.set_active(true);

    apply_language(rc, &app_cfg.language);
    set_zoom_level(rc, app_cfg.zoom_level);
    sync_tray_state(rc);

    update_legacy_sensitivity(rc);
    update_outputs(rc);
    refresh_shortcut_tip(rc);
    read_positions(rc);
    refresh_preview(rc);
    rc.borrow_mut().loading = false;
}

fn get_monitor_geometry(rc: &Rc<RefCell<GuiState>>) -> Option<(i32, i32)> {
    let st = rc.borrow();
    let surf = st.window.surface();
    let mon = find_gdk_monitor(
        Some(&WidgetExt::display(&st.window)),
        &st.cfg.crosshair.output,
        surf.as_ref(),
    )?;
    let rect = mon.geometry();
    Some((rect.width(), rect.height()))
}

fn read_positions(rc: &Rc<RefCell<GuiState>>) {
    let geom = get_monitor_geometry(rc);
    {
        let mut st = rc.borrow_mut();
        let extent = crosshair_extent(&st.cfg.crosshair, &st.cfg.designer);
        let (rx, ry) = center_offsets(&st.cfg.crosshair, geom, extent);
        st.rel_offset_x = rx;
        st.rel_offset_y = ry;
    }
    sync_position_inputs(rc);
}

fn update_outputs(rc: &Rc<RefCell<GuiState>>) {
    let (monitor_model, selected_out, dropdown, prev_loading) = {
        let mut st = rc.borrow_mut();
        let prev = st.loading;
        st.loading = true;
        (
            st.monitor_model.clone(),
            st.cfg.crosshair.output.clone(),
            st.output_dropdown.clone(),
            prev,
        )
    };

    let mut names = vec!["Automatic (default)".to_string()];
    let mut values = vec![String::new()];
    for i in 0..monitor_model.n_items() {
        if let Some(mon) = monitor_model.item(i).and_downcast::<gdk::Monitor>() {
            let conn = mon
                .connector()
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("output-{i}"));
            let model = mon.model().map(|s| s.to_string()).unwrap_or_default();
            let label = if !model.is_empty() {
                format!("{conn} ({model})")
            } else {
                conn.clone()
            };
            values.push(conn);
            names.push(label);
        }
    }
    if !values.contains(&selected_out) {
        values.push(selected_out.clone());
        names.push(format!("{selected_out} (disconnected)"));
    }
    let idx = values.iter().position(|v| v == &selected_out).unwrap_or(0) as u32;
    let str_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    dropdown.set_model(Some(&StringList::new(&str_refs)));
    dropdown.set_selected(idx);

    let mut st = rc.borrow_mut();
    st.output_values = values;
    st.loading = prev_loading;
}

fn keep_center_position(rc: &Rc<RefCell<GuiState>>) {
    let mut st = rc.borrow_mut();
    let rx = st.rel_offset_x;
    let ry = st.rel_offset_y;
    let c = &mut st.cfg.crosshair;
    if c.offset_x != 0 || c.offset_y != 0 || rx != 0 || ry != 0 {
        c.center_x = Some(rx);
        c.center_y = Some(ry);
    }
}

fn set_mode_toggles_silently(rc: &Rc<RefCell<GuiState>>, active_mode: &str) {
    let (prev_loading, buttons) = {
        let mut st = rc.borrow_mut();
        let prev = st.loading;
        st.loading = true;
        (prev, st.shape_buttons.clone())
    };
    for (shape, btn) in &buttons {
        btn.set_active(shape == active_mode);
    }
    rc.borrow_mut().loading = prev_loading;
}

fn mode_toggled(rc: &Rc<RefCell<GuiState>>, btn: &ToggleButton, mode: &str) {
    if rc.borrow().loading {
        return;
    }
    let cur = rc.borrow().current_mode.clone();
    if mode == "image" {
        set_mode_toggles_silently(rc, &cur);
        let filt = FileFilter::new();
        filt.set_name(Some("Images"));
        for &m in IMAGE_MIMES {
            filt.add_mime_type(m);
        }
        let weak = Rc::downgrade(rc);
        file_dialog(
            rc,
            "Choose Crosshair Image",
            FileChooserAction::Open,
            None,
            Some(&filt),
            move |path_opt| {
                if let (Some(s), Some(p)) = (weak.upgrade(), path_opt) {
                    let _ = import_image(&s, &p);
                }
            },
        );
    } else if btn.is_active() {
        select_mode(rc, mode, "", true);
    } else if mode == cur {
        set_mode_toggles_silently(rc, &cur);
    }
}

pub fn select_mode(rc: &Rc<RefCell<GuiState>>, mode: &str, path: &str, remember: bool) {
    let unchanged = {
        let st = rc.borrow();
        st.current_mode == mode && st.cfg.crosshair.image == path
    };
    if unchanged {
        return;
    }
    if remember {
        remember_style(rc, None, None);
    }
    keep_center_position(rc);
    {
        let mut st = rc.borrow_mut();
        st.current_mode = mode.to_string();
        st.cfg.crosshair.image = path.to_string();
        if mode != "image" {
            st.cfg.crosshair.shape = mode.to_string();
        }
    }
    set_mode_toggles_silently(rc, mode);
    update_legacy_sensitivity(rc);
    refresh_preview(rc);
    push_live_now(rc);
    schedule_apply(rc);
}

fn update_legacy_sensitivity(rc: &Rc<RefCell<GuiState>>) {
    let (lc, gr, tr, col, mode) = {
        let st = rc.borrow();
        (
            st.legacy_controls.clone(),
            st.gap_row.clone(),
            st.thickness_row.clone(),
            st.legacy_color.clone(),
            st.current_mode.clone(),
        )
    };
    lc.set_sensitive(mode != "designer");
    gr.set_sensitive(mode == "cross");
    tr.set_sensitive(!matches!(mode.as_str(), "image" | "designer"));
    col.set_sensitive(!matches!(mode.as_str(), "image" | "designer"));
}

fn legacy_changed(rc: &Rc<RefCell<GuiState>>, raw_val: f64, key: &str) {
    if rc.borrow().loading {
        return;
    }
    if key == "opacity" {
        let val = (raw_val * 100.0).round() / 100.0;
        if (rc.borrow().cfg.crosshair.opacity - val).abs() < 1e-9 {
            return;
        }
        remember_style(rc, Some("legacy-opacity"), None);
        keep_center_position(rc);
        rc.borrow_mut().cfg.crosshair.opacity = val;
    } else {
        let val = raw_val.round() as i64;
        let unchanged = {
            let c = &rc.borrow().cfg.crosshair;
            match key {
                "size" => c.size == val,
                "thickness" => c.thickness == val,
                "gap" => c.gap == val,
                _ => true,
            }
        };
        if unchanged {
            return;
        }
        remember_style(rc, Some(&format!("legacy-{key}")), None);
        keep_center_position(rc);
        {
            let mut st = rc.borrow_mut();
            match key {
                "size" => st.cfg.crosshair.size = val,
                "thickness" => st.cfg.crosshair.thickness = val,
                "gap" => st.cfg.crosshair.gap = val,
                _ => {}
            }
        }
    }
    refresh_preview(rc);
    push_live_now(rc);
    schedule_apply(rc);
}

pub fn import_image(rc: &Rc<RefCell<GuiState>>, path: &Path) -> bool {
    let images_dir = rc.borrow().images_dir.clone();
    let fname = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "image".to_string());
    match encode_image_bundle(path).and_then(|b| decode_image_bundle(&b, &images_dir)) {
        Ok(managed) => {
            select_mode(rc, "image", &managed.to_string_lossy(), true);
            notify(rc, &format!("Imported {fname}"));
            true
        }
        Err(e) => {
            notify(rc, &format!("Could not import {fname}: {e}"));
            false
        }
    }
}

pub fn schedule_apply(rc: &Rc<RefCell<GuiState>>) {
    if let Some(old) = rc.borrow_mut().apply_source.take() {
        old.remove();
    }
    let weak = Rc::downgrade(rc);
    let sid = glib::timeout_add_local_once(Duration::from_millis(80), move || {
        if let Some(s) = weak.upgrade() {
            s.borrow_mut().apply_source = None;
            apply_now(&s);
        }
    });
    rc.borrow_mut().apply_source = Some(sid);
}

pub fn apply_now(rc: &Rc<RefCell<GuiState>>) {
    if let Some(old) = rc.borrow_mut().apply_source.take() {
        old.remove();
    }
    rc.borrow_mut().last_save_succeeded = false;
    if let Err(e) = save_live_config(rc) {
        notify(rc, &format!("Could not save config: {e}"));
        return;
    }
    let autostart = {
        let mut st = rc.borrow_mut();
        st.last_save_succeeded = true;
        st.position_dirty = false;
        st.autostart
    };
    if autostart {
        let weak = Rc::downgrade(rc);
        send_overlay(
            rc,
            "reload",
            Some(Box::new(move |ok| {
                if let Some(s) = weak.upgrade() {
                    let toast_vis = s.borrow().toast.is_visible();
                    if !toast_vis {
                        set_status_text(
                            &s,
                            if ok {
                                "Applied"
                            } else {
                                "Saved to config, but the overlay did not acknowledge the update."
                            },
                        );
                    }
                }
            })),
        );
    } else {
        set_status_text(rc, "Saved in editor-only mode.");
    }
}

fn save_live_config(rc: &Rc<RefCell<GuiState>>) -> Result<(), crate::common::ConfigError> {
    let (config_path, old_cfg, new_cfg, position_dirty, backup_opt) = {
        let st = rc.borrow();
        (
            st.config_path.clone(),
            st.saved_cfg.clone(),
            st.cfg.clone(),
            st.position_dirty,
            st.recovery_backup.clone(),
        )
    };

    edit_config(
        &config_path,
        |latest| {
            let keep_position = !position_dirty
                && (latest.crosshair.center_x.is_some() || latest.crosshair.center_y.is_some());

            if new_cfg.crosshair.shape != old_cfg.crosshair.shape {
                latest.crosshair.shape = new_cfg.crosshair.shape.clone();
            }
            if new_cfg.crosshair.size != old_cfg.crosshair.size {
                latest.crosshair.size = new_cfg.crosshair.size;
            }
            if new_cfg.crosshair.thickness != old_cfg.crosshair.thickness {
                latest.crosshair.thickness = new_cfg.crosshair.thickness;
            }
            if new_cfg.crosshair.gap != old_cfg.crosshair.gap {
                latest.crosshair.gap = new_cfg.crosshair.gap;
            }
            if new_cfg.crosshair.color != old_cfg.crosshair.color {
                latest.crosshair.color = new_cfg.crosshair.color.clone();
            }
            if (new_cfg.crosshair.opacity - old_cfg.crosshair.opacity).abs() > 1e-9 {
                latest.crosshair.opacity = new_cfg.crosshair.opacity;
            }
            if new_cfg.crosshair.output != old_cfg.crosshair.output {
                latest.crosshair.output = new_cfg.crosshair.output.clone();
            }
            if new_cfg.crosshair.image != old_cfg.crosshair.image {
                latest.crosshair.image = new_cfg.crosshair.image.clone();
            }

            if !keep_position {
                if new_cfg.crosshair.offset_x != old_cfg.crosshair.offset_x {
                    latest.crosshair.offset_x = new_cfg.crosshair.offset_x;
                }
                if new_cfg.crosshair.offset_y != old_cfg.crosshair.offset_y {
                    latest.crosshair.offset_y = new_cfg.crosshair.offset_y;
                }
                if new_cfg.crosshair.center_x != old_cfg.crosshair.center_x {
                    latest.crosshair.center_x = new_cfg.crosshair.center_x;
                }
                if new_cfg.crosshair.center_y != old_cfg.crosshair.center_y {
                    latest.crosshair.center_y = new_cfg.crosshair.center_y;
                }
                if new_cfg.crosshair.rel_offset_x != old_cfg.crosshair.rel_offset_x {
                    latest.crosshair.rel_offset_x = new_cfg.crosshair.rel_offset_x;
                }
                if new_cfg.crosshair.rel_offset_y != old_cfg.crosshair.rel_offset_y {
                    latest.crosshair.rel_offset_y = new_cfg.crosshair.rel_offset_y;
                }
            }

            if new_cfg.designer != old_cfg.designer {
                let extra = latest.designer.extra.clone();
                latest.designer = new_cfg.designer.clone();
                for (k, v) in extra {
                    latest.designer.extra.entry(k).or_insert(v);
                }
            }
            if new_cfg.daemon != old_cfg.daemon {
                let extra = latest.daemon.extra.clone();
                latest.daemon = new_cfg.daemon.clone();
                for (k, v) in extra {
                    latest.daemon.extra.entry(k).or_insert(v);
                }
            }
            if new_cfg.import != old_cfg.import {
                let extra = latest.import.extra.clone();
                latest.import = new_cfg.import.clone();
                for (k, v) in extra {
                    latest.import.extra.entry(k).or_insert(v);
                }
            }
            if new_cfg.app != old_cfg.app {
                let extra = latest.app.extra.clone();
                latest.app = new_cfg.app.clone();
                for (k, v) in extra {
                    latest.app.extra.entry(k).or_insert(v);
                }
            }
        },
        backup_opt.as_deref(),
    )?;

    let mut st = rc.borrow_mut();
    st.recovery_backup = None;
    st.saved_cfg = st.cfg.clone();
    Ok(())
}

pub fn set_status_text(rc: &Rc<RefCell<GuiState>>, text: &str) {
    let (lbl, msg) = {
        let st = rc.borrow();
        let m = match (st.config_warning.is_empty(), text.is_empty()) {
            (true, true) => String::new(),
            (false, true) => st.config_warning.clone(),
            (true, false) => text.to_string(),
            (false, false) => format!("{}\n{text}", st.config_warning),
        };
        (st.applied_label.clone(), m)
    };
    lbl.set_text(&msg);
}

pub fn notify(rc: &Rc<RefCell<GuiState>>, text: &str) {
    set_status_text(rc, text);
    if let Some(old) = rc.borrow_mut().toast_source.take() {
        old.remove();
    }
    let toast = rc.borrow().toast.clone();
    toast.set_text(text);
    toast.set_visible(true);
    let weak = Rc::downgrade(rc);
    let sid = glib::timeout_add_local_once(Duration::from_millis(3300), move || {
        if let Some(s) = weak.upgrade() {
            let toast_w = {
                let mut st = s.borrow_mut();
                st.toast_source = None;
                st.toast.clone()
            };
            toast_w.set_visible(false);
        }
    });
    rc.borrow_mut().toast_source = Some(sid);
}

fn send_overlay(
    rc: &Rc<RefCell<GuiState>>,
    command: &str,
    done: Option<Box<dyn FnOnce(bool)>>,
) {
    let socket_path = {
        let mut st = rc.borrow_mut();
        if st.closing || st.worker.is_none() {
            return;
        }
        st.status_epoch += 1;
        st.socket_path.clone()
    };
    let cmd_s = command.to_string();
    let weak = Rc::downgrade(rc);
    let st_ref = rc.borrow();
    if let Some(worker) = &st_ref.worker {
        worker.run_async(
            move || send_control_command(&cmd_s, &socket_path),
            move |ok| {
                let Some(s) = weak.upgrade() else { return };
                if s.borrow().closing {
                    return;
                }
                if let Some(cb) = done {
                    cb(ok);
                }
                refresh_status(&s);
            },
        );
    }
}

pub fn refresh_status(rc: &Rc<RefCell<GuiState>>) {
    let (epoch, socket_path) = {
        let mut st = rc.borrow_mut();
        if st.closing || st.status_pending || st.worker.is_none() {
            return;
        }
        st.status_pending = true;
        (st.status_epoch, st.socket_path.clone())
    };

    let weak = Rc::downgrade(rc);
    let st_ref = rc.borrow();
    if let Some(worker) = &st_ref.worker {
        worker.run_async(
            move || {
                let state = get_control_state(&socket_path);
                let running = state.is_some() || daemon_is_running(&socket_path);
                (state, running)
            },
            move |(state, running)| {
                let Some(s) = weak.upgrade() else { return };
                let (closing, cur_epoch) = {
                    let mut st = s.borrow_mut();
                    st.status_pending = false;
                    (st.closing, st.status_epoch)
                };
                if closing {
                    return;
                }
                if epoch != cur_epoch {
                    refresh_status(&s);
                    return;
                }
                update_status(&s, state, running);
                let (probe, is_run, finish) = {
                    let mut st = s.borrow_mut();
                    let p = st.probe_on_open;
                    if p {
                        st.probe_on_open = false;
                    }
                    (p, st.running, st.daemon_state.is_some() && st.starting_process)
                };
                if probe && !is_run {
                    start_overlay(&s);
                }
                if finish {
                    finish_start(&s, None);
                }
            },
        );
    }
}

pub fn update_status(
    rc: &Rc<RefCell<GuiState>>,
    state: Option<ControlState>,
    running: bool,
) {
    let mut need_pos_sync = false;
    let (vis_btn, prev_loading, sc_lbl, rc_lbl, show_rc, status_btn, starting, autostart) = {
        let mut st = rc.borrow_mut();
        let vis = state
            .as_ref()
            .map(|d| d.visible)
            .unwrap_or(if running { st.visible } else { false });
        st.visible = vis;
        let prev = st.loading;
        st.loading = true;
        let vbtn = st.visibility_buttons[usize::from(!vis)].clone();

        if !st.position_dirty && st.apply_source.is_none() {
            if let Some(pos) = state.as_ref().and_then(|d| d.position) {
                if pos[0].abs() <= POSITION_LIMIT
                    && pos[1].abs() <= POSITION_LIMIT
                    && (pos[0], pos[1]) != (st.rel_offset_x, st.rel_offset_y)
                {
                    st.rel_offset_x = pos[0];
                    st.rel_offset_y = pos[1];
                    st.cfg.crosshair.center_x = Some(pos[0]);
                    st.cfg.crosshair.center_y = Some(pos[1]);
                    st.saved_cfg.crosshair.center_x = Some(pos[0]);
                    st.saved_cfg.crosshair.center_y = Some(pos[1]);
                    need_pos_sync = true;
                }
            }
        }

        st.daemon_state = state.clone();
        st.running = running;
        (
            vbtn,
            prev,
            st.shortcut_status.clone(),
            st.right_click_status.clone(),
            st.cfg.daemon.hide_on_right_click,
            st.status_button.clone(),
            st.starting_process,
            st.autostart,
        )
    };

    let shortcuts = state
        .as_ref()
        .and_then(|d| d.shortcuts.as_deref())
        .unwrap_or("Global shortcuts are not active.");
    let pointer = state
        .as_ref()
        .and_then(|d| d.pointer.as_deref())
        .unwrap_or("Global mouse input is not active.");
    sc_lbl.set_text(shortcuts);
    rc_lbl.set_text(pointer);
    rc_lbl.set_visible(show_rc);

    if running {
        status_btn.set_label("Stop Overlay");
        status_btn.remove_css_class("secondary-button");
        status_btn.add_css_class("stop-danger-button");
    } else {
        status_btn.set_label("Start Overlay");
        status_btn.remove_css_class("stop-danger-button");
        status_btn.add_css_class("secondary-button");
    }
    status_btn.set_sensitive(!starting && autostart);

    vis_btn.set_active(true);
    rc.borrow_mut().loading = prev_loading;
    if need_pos_sync {
        sync_position_inputs(rc);
    }
}

pub fn set_visibility(rc: &Rc<RefCell<GuiState>>, index: usize) {
    if rc.borrow().loading {
        return;
    }
    let visible = index == 0;
    let (autostart, starting, cur_vis) = {
        let st = rc.borrow();
        (st.autostart, st.starting_process, st.visible)
    };
    if !autostart {
        if visible {
            notify(rc, "The overlay is disconnected in editor-only mode.");
        }
    } else if starting {
        rc.borrow_mut().pending_visibility = Some(visible);
    } else {
        let attempt = {
            let mut st = rc.borrow_mut();
            st.visibility_epoch += 1;
            st.next_visibility = Some(visible);
            st.visibility_epoch
        };
        let weak = Rc::downgrade(rc);
        send_overlay(
            rc,
            if visible { "show" } else { "hide" },
            Some(Box::new(move |ok| {
                let Some(s) = weak.upgrade() else { return };
                let (same_attempt, is_running, vbtn_opt) = {
                    let mut st = s.borrow_mut();
                    if attempt != st.visibility_epoch {
                        return;
                    }
                    st.next_visibility = None;
                    let vb = if ok {
                        st.visible = visible;
                        st.loading = true;
                        Some(st.visibility_buttons[usize::from(!visible)].clone())
                    } else {
                        None
                    };
                    (true, st.running, vb)
                };
                if let Some(vb) = vbtn_opt {
                    vb.set_active(true);
                    s.borrow_mut().loading = false;
                }
                if same_attempt && !ok {
                    if visible && !is_running {
                        s.borrow_mut().pending_visibility = Some(visible);
                        start_overlay(&s);
                    } else if is_running {
                        notify(&s, "The overlay did not respond to the visibility command.");
                    }
                }
            })),
        );
    }
    let (vbtn, prev) = {
        let mut st = rc.borrow_mut();
        let p = st.loading;
        st.loading = true;
        (st.visibility_buttons[usize::from(!cur_vis)].clone(), p)
    };
    vbtn.set_active(true);
    rc.borrow_mut().loading = prev;
}

fn switch_overlay(rc: &Rc<RefCell<GuiState>>) {
    let running = rc.borrow().running;
    if running {
        let weak = Rc::downgrade(rc);
        send_overlay(
            rc,
            "quit",
            Some(Box::new(move |ok| {
                if !ok {
                    if let Some(s) = weak.upgrade() {
                        notify(&s, "Could not stop the overlay.");
                    }
                }
            })),
        );
    } else {
        start_overlay(rc);
    }
}

pub fn start_overlay(rc: &Rc<RefCell<GuiState>>) {
    {
        let mut st = rc.borrow_mut();
        if st.starting_process || !st.autostart || st.running {
            return;
        }
        if let Some(child) = st.child_process.as_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                drop(st);
                notify(rc, "The previous overlay process is still shutting down.");
                return;
            }
            st.child_process = None;
        }
        st.probe_on_open = false;
    }

    if let Err(e) = save_live_config(rc) {
        notify(rc, &format!("Could not start overlay: {e}"));
        return;
    }

    let report_dir = match tempfile::Builder::new()
        .prefix("crosshair-startup-")
        .tempdir()
    {
        Ok(d) => d,
        Err(e) => {
            notify(rc, &format!("Could not start overlay: {e}"));
            return;
        }
    };
    let err_file = report_dir.path().join("error");
    let daemon_bin = find_sibling_binary("crosshaird");
    let (cfg_path, sock_path) = {
        let st = rc.borrow();
        (st.config_path.clone(), st.socket_path.clone())
    };

    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(&daemon_bin);
    cmd.arg("--config")
        .arg(&cfg_path)
        .arg("--socket")
        .arg(&sock_path)
        .stdout(Stdio::null())
        .env("_CROSSHAIRD_STARTUP_ERROR_FILE", &err_file)
        .process_group(0);

    match cmd.spawn() {
        Ok(child) => {
            set_status_text(rc, "Starting overlay...");
            let status_btn = {
                let mut st = rc.borrow_mut();
                st.startup_report = Some(report_dir);
                st.child_process = Some(child);
                st.starting_process = true;
                st.start_deadline = Some(Instant::now() + Duration::from_secs(5));
                st.status_button.clone()
            };
            status_btn.set_sensitive(false);

            let weak = Rc::downgrade(rc);
            let sid = glib::timeout_add_local(Duration::from_millis(150), move || {
                let Some(s) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let (code_opt, before_deadline) = {
                    let mut st = s.borrow_mut();
                    let c = st
                        .child_process
                        .as_mut()
                        .and_then(|ch| ch.try_wait().ok().flatten())
                        .map(|status| status.code().unwrap_or(1));
                    let bd = st
                        .start_deadline
                        .map(|dl| Instant::now() < dl)
                        .unwrap_or(false);
                    (c, bd)
                };
                if code_opt.is_none() && before_deadline {
                    refresh_status(&s);
                    return glib::ControlFlow::Continue;
                }
                {
                    let mut st = s.borrow_mut();
                    st.start_source = None;
                    if code_opt.is_none() {
                        if let Some(ch) = st.child_process.as_mut() {
                            let _ = ch.kill();
                            let _ = ch.wait();
                        }
                    }
                }
                let detail = match code_opt {
                    None => " (timed out)".to_string(),
                    Some(c) => format!(" (exit {c})"),
                };
                finish_start(
                    &s,
                    Some(format!(
                        "Overlay did not start{detail}. Check Wayland/layer-shell support and terminal output."
                    )),
                );
                glib::ControlFlow::Break
            });
            rc.borrow_mut().start_source = Some(sid);
        }
        Err(e) => {
            notify(rc, &format!("Could not start overlay: {e}"));
        }
    }
}

fn finish_start(rc: &Rc<RefCell<GuiState>>, mut error: Option<String>) {
    let (desired, status_btn, autostart) = {
        let mut st = rc.borrow_mut();
        if let Some(src) = st.start_source.take() {
            src.remove();
        }
        let des = st.pending_visibility.take();
        st.starting_process = false;
        if error.is_some() {
            if let Some(rep) = st.startup_report.as_ref() {
                if let Ok(reason) = fs::read_to_string(rep.path().join("error")) {
                    let trimmed = reason.trim();
                    if !trimmed.is_empty() {
                        error = Some(format!("Could not start overlay: {trimmed}"));
                    }
                }
            }
        }
        st.startup_report = None;
        (des, st.status_button.clone(), st.autostart)
    };
    status_btn.set_sensitive(autostart);

    if let Some(err) = error {
        notify(rc, &err);
    } else {
        set_status_text(rc, "Overlay running");
        if let Some(vis) = desired {
            set_visibility(rc, usize::from(!vis));
        }
    }
}

pub fn on_close_request(rc: &Rc<RefCell<GuiState>>) -> bool {
    if rc.borrow().closing {
        return false;
    }
    let needs_save = {
        let st = rc.borrow();
        !st.discard_edits
            && (st.apply_source.is_some()
                || st.cfg != st.saved_cfg
                || st.recovery_backup.is_some())
    };
    if needs_save {
        apply_now(rc);
        let ok = rc.borrow().last_save_succeeded;
        if !ok {
            let already_prompting = rc.borrow().discard_prompt;
            if !already_prompting {
                rc.borrow_mut().discard_prompt = true;
                let parent = rc.borrow().window.clone();
                let prompt = AlertDialog::builder()
                    .message("Changes couldn't be saved")
                    .modal(true)
                    .detail("Keep the editor open to retry, or close without saving.")
                    .buttons(["Keep Editing", "Close Without Saving"])
                    .default_button(0)
                    .cancel_button(0)
                    .build();
                let weak = Rc::downgrade(rc);
                prompt.choose(Some(&parent), gio::Cancellable::NONE, move |res| {
                    if let Some(s) = weak.upgrade() {
                        s.borrow_mut().discard_prompt = false;
                        if res == Ok(1) {
                            let win = {
                                let mut st = s.borrow_mut();
                                st.discard_edits = true;
                                st.window.clone()
                            };
                            win.close();
                        }
                    }
                });
            }
            return true;
        }
    }

    let should_hide_to_tray = {
        let st = rc.borrow();
        st.autostart && st.cfg.app.close_to_tray && !st.force_quit
    };
    if should_hide_to_tray {
        sync_tray_state(rc);
        let (has_tray, win, prev_dlg, adv_dlg) = {
            let st = rc.borrow();
            (
                st.tray_handle.is_some(),
                st.window.clone(),
                st.preview_dialog.clone(),
                st.advanced_dialog.clone(),
            )
        };
        if has_tray {
            if let Some(d) = prev_dlg {
                d.set_visible(false);
            }
            if let Some(d) = adv_dlg {
                d.set_visible(false);
            }
            win.set_visible(false);
            return true;
        }
    }

    let (file_dlg, prev_dlg, adv_dlg, old_tray, old_hold, disp, prov) = {
        let mut st = rc.borrow_mut();
        st.closing = true;
        st.startup_report = None;
        st.worker = None;
        if let Some(sig) = st.monitor_signal.take() {
            st.monitor_model.disconnect(sig);
        }
        for src in [
            st.poll_source.take(),
            st.start_source.take(),
            st.toast_source.take(),
            st.preview_source.take(),
            st.resize_source.take(),
        ]
        .into_iter()
        .flatten()
        {
            src.remove();
        }
        (
            st.active_file_dialog.take(),
            st.preview_dialog.take(),
            st.advanced_dialog.take(),
            st.tray_handle.take(),
            st.tray_hold.take(),
            WidgetExt::display(&st.window),
            st.theme_provider.clone(),
        )
    };
    drop(old_tray);
    drop(old_hold);
    if let Some(dlg) = file_dlg {
        dlg.destroy();
    }
    if let Some(pdlg) = prev_dlg {
        pdlg.destroy();
    }
    if let Some(adlg) = adv_dlg {
        adlg.destroy();
    }
    gtk4::style_context_remove_provider_for_display(&disp, &prov);
    false
}

// --- Portable Designs, Import & Export ---------------------------------------

fn file_dialog<F>(
    rc: &Rc<RefCell<GuiState>>,
    title: &str,
    action: FileChooserAction,
    default_name: Option<&str>,
    filt: Option<&FileFilter>,
    callback: F,
) where
    F: FnOnce(Option<PathBuf>) + 'static,
{
    if rc.borrow().active_file_dialog.is_some() {
        return;
    }
    let parent = rc.borrow().window.clone();
    let accept_lbl = if action == FileChooserAction::Save {
        "_Save"
    } else {
        "_Open"
    };
    let dialog = FileChooserNative::new(
        Some(title),
        Some(&parent),
        action,
        Some(accept_lbl),
        Some("_Cancel"),
    );
    if let Some(name) = default_name {
        dialog.set_current_name(name);
    }
    if let Some(f) = filt {
        dialog.add_filter(f);
    }

    let weak = Rc::downgrade(rc);
    let cb_cell = Rc::new(RefCell::new(Some(callback)));
    dialog.connect_response(move |dlg, response| {
        let mut chosen = None;
        if let Some(s) = weak.upgrade() {
            s.borrow_mut().active_file_dialog = None;
            if response == ResponseType::Accept {
                if let Some(file) = dlg.file() {
                    if let Some(p) = file.path() {
                        chosen = Some(p);
                    } else {
                        notify(&s, "Select a local file.");
                    }
                }
            }
        }
        dlg.destroy();
        if let Some(cb) = cb_cell.borrow_mut().take() {
            cb(chosen);
        }
    });
    rc.borrow_mut().active_file_dialog = Some(dialog.clone());
    dialog.show();
}

pub fn portable_bundle(
    rc: &Rc<RefCell<GuiState>>,
    include_position: bool,
) -> Result<Config, String> {
    let geo = if include_position {
        get_monitor_geometry(rc)
    } else {
        None
    };
    let st = rc.borrow();
    let mut bundle = Config::default();
    bundle.crosshair = st.cfg.crosshair.clone();
    bundle.crosshair.offset_x = 0;
    bundle.crosshair.offset_y = 0;
    bundle.crosshair.center_x = None;
    bundle.crosshair.center_y = None;
    bundle.crosshair.output.clear();
    bundle.crosshair.rel_offset_x = None;
    bundle.crosshair.rel_offset_y = None;
    bundle.designer = st.cfg.designer.clone();

    if include_position {
        bundle.crosshair.rel_offset_x = Some(st.rel_offset_x as f64);
        bundle.crosshair.rel_offset_y = Some(st.rel_offset_y as f64);
        bundle.import.monitor_res = geo
            .map(|(w, h)| format_monitor_res(w, h))
            .unwrap_or_default();
        bundle.import.keep_rel_offset.clear();
    }
    if !bundle.crosshair.image.is_empty() {
        let img_path = expand_tilde(&bundle.crosshair.image);
        let encoded =
            encode_image_bundle(&img_path).map_err(|e| format!("Could not embed image: {e}"))?;
        bundle.image_data = Some(encoded);
        bundle.crosshair.image.clear();
    }
    Ok(bundle)
}

pub fn export_config_to_path(rc: &Rc<RefCell<GuiState>>, path: &Path) {
    match portable_bundle(rc, true)
        .and_then(|b| save_portable_config(&b, true, path).map_err(|e| e.to_string()))
    {
        Ok(()) => {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            notify(rc, &format!("Exported to {name}"));
        }
        Err(e) => notify(rc, &format!("Export failed: {e}")),
    }
}

fn on_export_clicked(rc: &Rc<RefCell<GuiState>>) {
    let weak = Rc::downgrade(rc);
    file_dialog(
        rc,
        "Export Crosshair Config",
        FileChooserAction::Save,
        Some("crosshair-config.toml"),
        None,
        move |path_opt| {
            if let (Some(s), Some(p)) = (weak.upgrade(), path_opt) {
                export_config_to_path(&s, &p);
            }
        },
    );
}

fn copy_design(rc: &Rc<RefCell<GuiState>>) {
    match portable_bundle(rc, true) {
        Ok(b) => {
            let text = dump_portable_toml(&b, true);
            let win = rc.borrow().window.clone();
            win.clipboard().set_text(&text);
            notify(rc, "Design copied");
        }
        Err(e) => notify(rc, &format!("Could not copy design: {e}")),
    }
}

pub fn export_image_to_path(rc: &Rc<RefCell<GuiState>>, path: &Path, extension: &str) {
    let (c, d, pb) = {
        let st = rc.borrow();
        (
            st.cfg.crosshair.clone(),
            st.cfg.designer.clone(),
            st.preview_pixbuf.clone(),
        )
    };
    let res = (|| -> Result<(), String> {
        if !c.image.is_empty() && pb.is_none() {
            return Err("custom image is missing or unreadable".to_string());
        }
        let extent = crosshair_extent(&c, &d);
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("crosshair");
        let tmp = tempfile::Builder::new()
            .prefix(&format!(".{fname}."))
            .tempfile_in(parent)
            .map_err(|e| e.to_string())?;

        if extension == "svg" {
            let surface = SvgSurface::new(extent as f64, extent as f64, Some(tmp.path()))
                .map_err(|e| e.to_string())?;
            let ctx = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
            render_crosshair(
                &ctx,
                extent as f64,
                extent as f64,
                &c,
                pb.as_ref(),
                false,
                &d,
                0.0,
            );
            drop(ctx);
            surface.finish();
            surface.status().map_err(|e| e.to_string())?;
        } else {
            let surface =
                ImageSurface::create(Format::ARgb32, extent, extent).map_err(|e| e.to_string())?;
            let ctx = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
            render_crosshair(
                &ctx,
                extent as f64,
                extent as f64,
                &c,
                pb.as_ref(),
                false,
                &d,
                0.0,
            );
            drop(ctx);
            let mut out_file = tmp.as_file().try_clone().map_err(|e| e.to_string())?;
            surface.write_to_png(&mut out_file).map_err(|e| e.to_string())?;
        }

        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        tmp.persist(path).map_err(|e| e.error.to_string())?;
        Ok(())
    })();

    match res {
        Ok(()) => {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            notify(rc, &format!("Exported to {name}"));
        }
        Err(e) => notify(rc, &format!("Export failed: {e}")),
    }
}

fn export_image(rc: &Rc<RefCell<GuiState>>, extension: &'static str) {
    let weak = Rc::downgrade(rc);
    let title = format!("Export Crosshair {}", extension.to_ascii_uppercase());
    let def_name = format!("crosshair.{extension}");
    file_dialog(
        rc,
        &title,
        FileChooserAction::Save,
        Some(&def_name),
        None,
        move |path_opt| {
            if let (Some(s), Some(p)) = (weak.upgrade(), path_opt) {
                export_image_to_path(&s, &p, extension);
            }
        },
    );
}

fn on_import_clicked(rc: &Rc<RefCell<GuiState>>) {
    let filt = FileFilter::new();
    filt.set_name(Some("Crosshair config (*.toml)"));
    filt.add_suffix("toml");
    let weak = Rc::downgrade(rc);
    file_dialog(
        rc,
        "Import Crosshair Config",
        FileChooserAction::Open,
        None,
        Some(&filt),
        move |path_opt| {
            if let (Some(s), Some(p)) = (weak.upgrade(), path_opt) {
                let _ = import_bundle(&s, &p);
            }
        },
    );
}

fn open_file_dialog(rc: &Rc<RefCell<GuiState>>) {
    let filt = FileFilter::new();
    filt.set_name(Some("Crosshair designs and images"));
    filt.add_suffix("toml");
    for &m in IMAGE_MIMES {
        filt.add_mime_type(m);
    }
    let weak = Rc::downgrade(rc);
    file_dialog(
        rc,
        "Open Crosshair File",
        FileChooserAction::Open,
        None,
        Some(&filt),
        move |path_opt| {
            if let (Some(s), Some(p)) = (weak.upgrade(), path_opt) {
                let _ = import_file(&s, &p);
            }
        },
    );
}

pub fn import_drop(rc: &Rc<RefCell<GuiState>>, file_list: &gdk::FileList) -> bool {
    let files = file_list.files();
    if files.len() == 1 {
        if let Some(path) = files[0].path() {
            return import_file(rc, &path);
        }
    }
    notify(rc, "Drop one local TOML design or image at a time.");
    false
}

pub fn import_file(rc: &Rc<RefCell<GuiState>>, path: &Path) -> bool {
    let is_toml = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("toml"));
    let ok = if is_toml {
        import_bundle(rc, path)
    } else {
        import_image(rc, path)
    };
    if ok {
        show_page(rc, "designer");
    }
    ok
}

fn read_bundle(rc: &Rc<RefCell<GuiState>>, path: &Path) -> Result<Config, String> {
    let mut bundle = load_config(path, true, false).map_err(|e| e.to_string())?;
    let images_dir = rc.borrow().images_dir.clone();
    if let Some(image_data) = bundle.image_data.take() {
        let decoded = decode_image_bundle(&image_data, &images_dir)?;
        bundle.crosshair.image = decoded.to_string_lossy().to_string();
    } else if !bundle.crosshair.image.is_empty() {
        let expanded = expand_tilde(&bundle.crosshair.image);
        let resolved = if expanded.is_absolute() {
            expanded
        } else {
            let parent = path
                .canonicalize()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .or_else(|| path.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| PathBuf::from("."));
            parent.join(expanded)
        };
        if load_pixbuf(&resolved.to_string_lossy(), bundle.crosshair.size as i32, false).is_none() {
            return Err("custom image is missing or unreadable".to_string());
        }
        bundle.crosshair.image = resolved.to_string_lossy().to_string();
    }
    Ok(bundle)
}

pub fn import_bundle(rc: &Rc<RefCell<GuiState>>, path: &Path) -> bool {
    let fname = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "config.toml".to_string());
    let mut candidate = match read_bundle(rc, path) {
        Ok(c) => c,
        Err(e) => {
            notify(rc, &format!("Could not import {fname}: {e}"));
            return false;
        }
    };

    let (previous, was_moved, pending_edits, snapshot) = {
        let mut st = rc.borrow_mut();
        let prev = st.cfg.clone();
        let wm = st.position_dirty;
        let pend = st.apply_source.is_some() || prev != st.saved_cfg;
        let snap = StyleSnapshot::from_cfg(&prev);
        candidate.daemon = prev.daemon.clone();
        candidate.app = prev.app.clone();
        candidate.crosshair.output = prev.crosshair.output.clone();
        st.cfg = candidate;
        st.position_dirty = true;
        (prev, wm, pend, snap)
    };

    let prompt = resolve_imported_offsets(rc);
    push_live_now(rc);
    apply_now(rc);
    let saved_ok = rc.borrow().last_save_succeeded;
    if !saved_ok {
        {
            let mut st = rc.borrow_mut();
            st.cfg = previous;
            st.position_dirty = was_moved;
        }
        if let Some(p) = prompt {
            p.destroy();
        }
        if pending_edits {
            schedule_apply(rc);
        }
        return false;
    }

    let changed_style = StyleSnapshot::from_cfg(&rc.borrow().cfg) != snapshot;
    if changed_style {
        remember_style(rc, None, Some(snapshot));
    }
    populate_from_cfg(rc);
    notify(rc, &format!("Imported {fname}"));
    true
}

fn resolve_imported_offsets(rc: &Rc<RefCell<GuiState>>) -> Option<Window> {
    let (has_rel, x, y, old_res, mode) = {
        let mut st = rc.borrow_mut();
        if st.cfg.crosshair.rel_offset_x.is_none() && st.cfg.crosshair.rel_offset_y.is_none() {
            return None;
        }
        let rx = st.cfg.crosshair.rel_offset_x.take().unwrap_or(0.0);
        let ry = st.cfg.crosshair.rel_offset_y.take().unwrap_or(0.0);
        let old = parse_monitor_res(&st.cfg.import.monitor_res);
        let m = st.cfg.import.keep_rel_offset.clone();
        st.cfg.import.monitor_res.clear();
        st.cfg.import.keep_rel_offset.clear();
        (true, rx, ry, old, m)
    };
    if !has_rel {
        return None;
    }

    let new_res = get_monitor_geometry(rc);

    let apply_res = |s: &Rc<RefCell<GuiState>>, scaled: bool| {
        let mut st = s.borrow_mut();
        let (px, py) = if scaled {
            let (ow, oh) = old_res.unwrap();
            let (nw, nh) = new_res.unwrap();
            (
                (x * nw as f64 / ow as f64).round() as i64,
                (y * nh as f64 / oh as f64).round() as i64,
            )
        } else {
            (x.round() as i64, y.round() as i64)
        };
        let px = px.clamp(-POSITION_LIMIT, POSITION_LIMIT);
        let py = py.clamp(-POSITION_LIMIT, POSITION_LIMIT);
        let extent = crosshair_extent(&st.cfg.crosshair, &st.cfg.designer) as i64;
        let (raw_x, raw_y) = if px != 0 || py != 0 {
            if let Some((nw, nh)) = new_res {
                ((nw as i64 - extent) / 2 + px, (nh as i64 - extent) / 2 + py)
            } else {
                (px, py)
            }
        } else {
            (0, 0)
        };
        st.cfg.crosshair.offset_x = raw_x;
        st.cfg.crosshair.offset_y = raw_y;
        st.cfg.crosshair.center_x = Some(px);
        st.cfg.crosshair.center_y = Some(py);
        st.position_dirty = true;
    };

    apply_res(rc, old_res.is_some() && new_res.is_some() && mode == "scaled");

    if let (Some(old), Some(new)) = (old_res, new_res) {
        if old != new && !matches!(mode.as_str(), "raw" | "scaled") {
            let parent = rc.borrow().window.clone();
            let prompt = Window::builder()
                .transient_for(&parent)
                .modal(true)
                .destroy_with_parent(true)
                .title("Different Monitor Resolution")
                .build();
            prompt.add_css_class("cw-app");
            apply_window_icon(&prompt);

            let content = vbox(0, &["shortcut-dialog"]);
            content.append(&mk_label(
                &format!(
                    "This design was exported for {}. Your display is {}.",
                    format_monitor_res(old.0, old.1),
                    format_monitor_res(new.0, new.1)
                ),
                &[],
                true,
            ));
            let actions = hbox(8, &[]);
            let p_keep = prompt.clone();
            actions.append(&mk_button(
                "Keep pixel offsets",
                "secondary-button",
                None,
                move |_| p_keep.close(),
            ));

            let p_scale = prompt.clone();
            let weak_sc = Rc::downgrade(rc);
            actions.append(&mk_button(
                "Scale offsets",
                "solid-blue-button",
                None,
                move |_| {
                    p_scale.close();
                    if let Some(s) = weak_sc.upgrade() {
                        let (ow, oh) = old;
                        let (nw, nh) = new;
                        let px = ((x * nw as f64 / ow as f64).round() as i64)
                            .clamp(-POSITION_LIMIT, POSITION_LIMIT);
                        let py = ((y * nh as f64 / oh as f64).round() as i64)
                            .clamp(-POSITION_LIMIT, POSITION_LIMIT);
                        {
                            let mut st = s.borrow_mut();
                            let extent =
                                crosshair_extent(&st.cfg.crosshair, &st.cfg.designer) as i64;
                            let (raw_x, raw_y) = if px != 0 || py != 0 {
                                ((nw as i64 - extent) / 2 + px, (nh as i64 - extent) / 2 + py)
                            } else {
                                (0, 0)
                            };
                            st.cfg.crosshair.offset_x = raw_x;
                            st.cfg.crosshair.offset_y = raw_y;
                            st.cfg.crosshair.center_x = Some(px);
                            st.cfg.crosshair.center_y = Some(py);
                            st.position_dirty = true;
                        }
                        read_positions(&s);
                        push_live_now(&s);
                        apply_now(&s);
                    }
                },
            ));
            content.append(&actions);
            prompt.set_child(Some(&content));
            prompt.present();
            return Some(prompt);
        }
    }
    None
}

// --- CLI Entrypoint ----------------------------------------------------------

pub struct GuiArgs {
    pub config: PathBuf,
    pub socket: PathBuf,
    pub page: String,
    pub no_overlay: bool,
    pub boot: bool,
    pub minimized: bool,
    pub window_size: (i32, i32),
}

pub fn run_cli() -> i32 {
    let mut config = default_config_path();
    let mut socket = default_socket_path();
    let mut page = "position".to_string();
    let mut no_overlay = false;
    let mut boot = false;
    let mut minimized = false;
    let mut window_size = (1180, 720);

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-V" | "--version" => {
                println!("Crosshair W 1.0");
                return 0;
            }
            "-h" | "--help" => {
                let page_names: Vec<&str> = PAGES.iter().map(|(k, _)| *k).collect();
                println!(
                    "Usage: crosshair-w [OPTIONS]\n\n\
                     Crosshair W v1.0 — designer and Wayland overlay settings\n\n\
                     Options:\n  \
                       --config PATH               Configuration file path\n  \
                       --socket PATH               Unix control socket path\n  \
                       --page {{{}}}  Page to open first (default: position)\n  \
                       --no-overlay                Edit designs without connecting to the live overlay\n  \
                       --boot                      Launch in boot/autostart mode (respects Minimize on Boot)\n  \
                       --minimized                 Start with the editor window minimized\n  \
                       --window-size WIDTHxHEIGHT  Initial window size (default: 1180x720)\n  \
                       -V, --version               Show version information\n  \
                       -h, --help                  Show this help message",
                    page_names.join(",")
                );
                return 0;
            }
            "--no-overlay" => {
                no_overlay = true;
            }
            "--boot" => {
                boot = true;
            }
            "--minimized" => {
                minimized = true;
            }
            "--config" => {
                let Some(v) = args.next() else {
                    eprintln!("Error: --config requires a path");
                    return 2;
                };
                config = expand_tilde(&v);
            }
            s if s.starts_with("--config=") => {
                config = expand_tilde(&s["--config=".len()..]);
            }
            "--socket" => {
                let Some(v) = args.next() else {
                    eprintln!("Error: --socket requires a path");
                    return 2;
                };
                socket = expand_tilde(&v);
            }
            s if s.starts_with("--socket=") => {
                socket = expand_tilde(&s["--socket=".len()..]);
            }
            "--page" => {
                let Some(v) = args.next() else {
                    eprintln!("Error: --page requires a page name");
                    return 2;
                };
                if !PAGES.iter().any(|(k, _)| *k == v) {
                    eprintln!("Error: invalid page '{v}'");
                    return 2;
                }
                page = v;
            }
            s if s.starts_with("--page=") => {
                let v = &s["--page=".len()..];
                if !PAGES.iter().any(|(k, _)| *k == v) {
                    eprintln!("Error: invalid page '{v}'");
                    return 2;
                }
                page = v.to_string();
            }
            "--window-size" => {
                let Some(v) = args.next() else {
                    eprintln!("Error: --window-size requires WIDTHxHEIGHT");
                    return 2;
                };
                let Some(sz) = parse_monitor_res(&v) else {
                    eprintln!("Error: expected WIDTHxHEIGHT for --window-size");
                    return 2;
                };
                window_size = sz;
            }
            s if s.starts_with("--window-size=") => {
                let v = &s["--window-size=".len()..];
                let Some(sz) = parse_monitor_res(v) else {
                    eprintln!("Error: expected WIDTHxHEIGHT for --window-size");
                    return 2;
                };
                window_size = sz;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                return 2;
            }
        }
    }

    // Apply Hardware Acceleration preference before GTK4 initializes GSK renderer:
    if env::var_os("GSK_RENDERER").is_none() {
        let pre_cfg = load_config(&config, false, true).unwrap_or_default();
        if !pre_cfg.app.hardware_acceleration {
            env::set_var("GSK_RENDERER", "cairo");
        }
    }

    let isolated =
        no_overlay || config != default_config_path() || socket != default_socket_path();
    if !isolated {
        ensure_desktop_icon_registered();
    }

    if glib::prgname().is_none() {
        glib::set_prgname(Some(APP_ID));
    }
    if glib::application_name().is_none() {
        glib::set_application_name(APP_NAME);
    }

    let flags = if isolated {
        gio::ApplicationFlags::NON_UNIQUE
    } else {
        gio::ApplicationFlags::FLAGS_NONE
    };

    let app = Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();

    let gui_args = Rc::new(GuiArgs {
        config,
        socket,
        page,
        no_overlay,
        boot,
        minimized,
        window_size,
    });
    let active_state: Rc<RefCell<Option<Rc<RefCell<GuiState>>>>> = Rc::new(RefCell::new(None));
    let state_slot = Rc::clone(&active_state);

    app.connect_activate(move |app| {
        if let Some(win) = app.active_window().or_else(|| app.windows().into_iter().next()) {
            win.set_visible(true);
            push_toplevel_icons(&win);
            win.present();
            return;
        }
        match create_settings_window(
            app,
            gui_args.config.clone(),
            gui_args.socket.clone(),
            &gui_args.page,
            !gui_args.no_overlay,
            gui_args.window_size,
        ) {
            Ok(state) => {
                let (win, start_minimized, hide_to_tray) = {
                    let st = state.borrow();
                    let min_boot = st.cfg.app.minimize_on_boot;
                    let tray_ready = st.cfg.app.close_to_tray && st.tray_handle.is_some();
                    (
                        st.window.clone(),
                        gui_args.minimized || (gui_args.boot && min_boot),
                        tray_ready,
                    )
                };
                *state_slot.borrow_mut() = Some(state);
                if start_minimized {
                    if hide_to_tray {
                        win.set_visible(false);
                    } else {
                        win.present();
                        win.minimize();
                    }
                } else {
                    win.present();
                }
            }
            Err(e) => {
                eprintln!("Fatal: failed to initialize settings window: {e}");
                app.quit();
            }
        }
    });

    let empty_args: Vec<String> = Vec::new();
    app.run_with_args(&empty_args).into()
}
