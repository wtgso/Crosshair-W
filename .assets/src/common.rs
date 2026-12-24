use std::collections::BTreeMap;
use std::env;
use std::f64::consts::PI;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use cairo::{Context, Operator};
use gdk_pixbuf::{InterpType, Pixbuf, PixbufLoader};
use gtk4::gdk;
use gtk4::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::Builder as TempBuilder;

pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_IMAGE_DIMENSION: i32 = 4096;
pub const MAX_CONFIG_BYTES: usize = 12 * 1024 * 1024;
pub const DEFAULT_TOGGLE_SHORTCUT: &str = "<Alt><Shift>z";
pub const POSITION_LIMIT: i64 = 16384;

pub const CONTROL_COMMANDS: &[&str] = &[
    "toggle",
    "show",
    "hide",
    "reload",
    "quit",
    "status",
    "move-left",
    "move-right",
    "move-up",
    "move-down",
];

pub fn move_delta(action: &str) -> Option<(i64, i64)> {
    match action {
        "left" => Some((-1, 0)),
        "right" => Some((1, 0)),
        "up" => Some((0, -1)),
        "down" => Some((0, 1)),
        _ => None,
    }
}

pub fn config_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        let p = Path::new(&xdg);
        if p.is_absolute() {
            return p.join("crosshair-w");
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".config/crosshair-w")
}

pub fn default_config_path() -> PathBuf {
    config_dir().join("config.toml")
}

pub fn default_socket_path() -> PathBuf {
    let runtime = env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/tmp".to_string());
    PathBuf::from(runtime).join("crosshair-w.sock")
}

pub fn imported_images_dir() -> PathBuf {
    config_dir().join("imported-images")
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if path == "~" {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = path.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

#[derive(Debug, Clone, PartialEq)]
pub enum SimpleValue {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CrosshairConfig {
    pub shape: String,
    pub size: i64,
    pub thickness: i64,
    pub gap: i64,
    pub color: String,
    pub opacity: f64,
    pub output: String,
    pub offset_x: i64,
    pub offset_y: i64,
    pub image: String,
    pub center_x: Option<i64>,
    pub center_y: Option<i64>,
    pub rel_offset_x: Option<f64>,
    pub rel_offset_y: Option<f64>,
    pub extra: BTreeMap<String, SimpleValue>,
}

impl Default for CrosshairConfig {
    fn default() -> Self {
        Self {
            shape: "designer".to_string(),
            size: 24,
            thickness: 2,
            gap: 4,
            color: "#00FF00".to_string(),
            opacity: 0.85,
            output: String::new(),
            offset_x: 0,
            offset_y: 0,
            image: String::new(),
            center_x: None,
            center_y: None,
            rel_offset_x: None,
            rel_offset_y: None,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DesignerConfig {
    pub name: String,
    pub dot_shape: String,
    pub dot_opacity: f64,
    pub dot_diameter: i64,
    pub dot_color: String,
    pub line_shape: String,
    pub line_tip: String,
    pub line_opacity: f64,
    pub line_length: i64,
    pub line_thickness: i64,
    pub line_offset: i64,
    pub line_color: String,
    pub outline_target: String,
    pub outline_opacity: f64,
    pub outline_thickness: i64,
    pub outline_color: String,
    pub firing_shape: String,
    pub firing_duration: f64,
    pub firing_delay: f64,
    pub firing_bloom: i64,
    pub extra: BTreeMap<String, SimpleValue>,
}

impl Default for DesignerConfig {
    fn default() -> Self {
        Self {
            name: "Sick".to_string(),
            dot_shape: "square".to_string(),
            dot_opacity: 0.0,
            dot_diameter: 8,
            dot_color: "#007F40".to_string(),
            line_shape: "plus".to_string(),
            line_tip: "rectangle".to_string(),
            line_opacity: 0.67,
            line_length: 8,
            line_thickness: 4,
            line_offset: 4,
            line_color: "#00FFFF".to_string(),
            outline_target: "off".to_string(),
            outline_opacity: 1.0,
            outline_thickness: 0,
            outline_color: "#000000".to_string(),
            firing_shape: "t".to_string(),
            firing_duration: 0.3,
            firing_delay: 0.1,
            firing_bloom: 0,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DaemonConfig {
    pub start_visible: bool,
    pub hide_on_right_click: bool,
    pub toggle_shortcut: String,
    pub global_shortcuts: bool,
    pub extra: BTreeMap<String, SimpleValue>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            start_visible: false,
            hide_on_right_click: false,
            toggle_shortcut: DEFAULT_TOGGLE_SHORTCUT.to_string(),
            global_shortcuts: false,
            extra: BTreeMap::new(),
        }
    }
}

pub const SUPPORTED_LANGUAGES: &[&str] = &[
    "English",
    "Español",
    "Français",
    "Deutsch",
    "Português",
    "Русский",
    "中文",
    "日本語",
];

#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    pub language: String,
    pub minimize_on_boot: bool,
    pub start_on_boot: bool,
    pub close_to_tray: bool,
    pub hardware_acceleration: bool,
    pub zoom_level: f64,
    pub extra: BTreeMap<String, SimpleValue>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: "English".to_string(),
            minimize_on_boot: true,
            start_on_boot: false,
            close_to_tray: false,
            hardware_acceleration: false,
            zoom_level: 1.0,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImportConfig {
    pub monitor_res: String,
    pub keep_rel_offset: String,
    pub extra: BTreeMap<String, SimpleValue>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImageBundle {
    pub filename: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub crosshair: CrosshairConfig,
    pub designer: DesignerConfig,
    pub daemon: DaemonConfig,
    pub app: AppSettings,
    pub import: ImportConfig,
    pub image_data: Option<ImageBundle>,
    pub extra_sections: BTreeMap<String, BTreeMap<String, SimpleValue>>,
}

#[derive(Debug)]
pub enum ConfigError {
    Io(io::Error),
    Validation(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "{e}"),
            ConfigError::Validation(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<io::Error> for ConfigError {
    fn from(e: io::Error) -> Self {
        ConfigError::Io(e)
    }
}

pub fn design_range(key: &str) -> Option<(f64, f64, f64)> {
    match key {
        "dot_opacity" => Some((0.0, 1.0, 0.01)),
        "dot_diameter" => Some((1.0, 64.0, 1.0)),
        "line_opacity" => Some((0.0, 1.0, 0.01)),
        "line_length" => Some((0.0, 40.0, 1.0)),
        "line_thickness" => Some((1.0, 20.0, 1.0)),
        "line_offset" => Some((0.0, 50.0, 1.0)),
        "outline_opacity" => Some((0.0, 1.0, 0.01)),
        "outline_thickness" => Some((0.0, 20.0, 1.0)),
        "firing_duration" => Some((0.0, 5.0, 0.1)),
        "firing_delay" => Some((0.0, 5.0, 0.1)),
        "firing_bloom" => Some((0.0, 50.0, 1.0)),
        _ => None,
    }
}

pub fn design_choices(key: &str) -> Option<&'static [&'static str]> {
    match key {
        "dot_shape" => Some(&["square", "diamond", "circle"]),
        "line_shape" => Some(&["t", "plus", "x", "chevron"]),
        "line_tip" => Some(&["rectangle", "triangle"]),
        "outline_target" => Some(&["off", "both", "dot", "lines"]),
        "firing_shape" => Some(&["t", "plus"]),
        _ => None,
    }
}

fn normalize_hex_color(section: &str, key: &str, raw: &str) -> Result<String, ConfigError> {
    let trimmed = raw.strip_prefix('#').unwrap_or(raw);
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ConfigError::Validation(format!(
            "{section}.{key} must be a six-digit hex color"
        )));
    }
    Ok(format!("#{}", trimmed.to_ascii_uppercase()))
}

fn toml_to_simple(val: &toml::Value) -> Option<SimpleValue> {
    match val {
        toml::Value::String(s) => Some(SimpleValue::Str(s.clone())),
        toml::Value::Integer(i) => Some(SimpleValue::Int(*i)),
        toml::Value::Float(f) => Some(SimpleValue::Float(*f)),
        toml::Value::Boolean(b) => Some(SimpleValue::Bool(*b)),
        toml::Value::Datetime(_) | toml::Value::Array(_) | toml::Value::Table(_) => None,
    }
}

fn expect_str(section: &str, key: &str, val: &SimpleValue) -> Result<String, ConfigError> {
    match val {
        SimpleValue::Str(s) => Ok(s.clone()),
        _ => Err(ConfigError::Validation(format!(
            "{section}.{key} has an invalid type or value"
        ))),
    }
}

fn expect_bool(section: &str, key: &str, val: &SimpleValue) -> Result<bool, ConfigError> {
    match val {
        SimpleValue::Bool(b) => Ok(*b),
        _ => Err(ConfigError::Validation(format!(
            "{section}.{key} has an invalid type or value"
        ))),
    }
}

fn expect_int(section: &str, key: &str, val: &SimpleValue) -> Result<i64, ConfigError> {
    match val {
        SimpleValue::Int(i) => Ok(*i),
        _ => Err(ConfigError::Validation(format!(
            "{section}.{key} has an invalid type or value"
        ))),
    }
}

fn expect_float(section: &str, key: &str, val: &SimpleValue) -> Result<f64, ConfigError> {
    match val {
        SimpleValue::Int(i) => Ok(*i as f64),
        SimpleValue::Float(f) if f.is_finite() => Ok(*f),
        _ => Err(ConfigError::Validation(format!(
            "{section}.{key} has an invalid type or value"
        ))),
    }
}

pub fn validate_config(cfg: &Config) -> Result<Config, ConfigError> {
    let mut out = cfg.clone();
    let c = &mut out.crosshair;
    for (name, val, lo, hi) in [
        ("size", c.size as f64, 4.0, 300.0),
        ("thickness", c.thickness as f64, 1.0, 20.0),
        ("gap", c.gap as f64, 0.0, 60.0),
        ("opacity", c.opacity, 0.0, 1.0),
    ] {
        if !val.is_finite() || !(lo..=hi).contains(&val) {
            return Err(ConfigError::Validation(format!(
                "crosshair.{name} must be between {lo} and {hi}"
            )));
        }
    }
    if !matches!(c.shape.as_str(), "designer" | "cross" | "dot" | "circle") {
        return Err(ConfigError::Validation(
            "crosshair.shape must be designer, cross, dot, or circle".to_string(),
        ));
    }
    c.color = normalize_hex_color("crosshair", "color", &c.color)?;
    for (name, v) in [("center_x", c.center_x), ("center_y", c.center_y)] {
        if let Some(val) = v {
            if val.abs() > POSITION_LIMIT {
                return Err(ConfigError::Validation(format!(
                    "crosshair.{name} must be an integer within +/-{POSITION_LIMIT}"
                )));
            }
        }
    }
    for (name, v) in [
        ("rel_offset_x", c.rel_offset_x),
        ("rel_offset_y", c.rel_offset_y),
    ] {
        if let Some(val) = v {
            if !val.is_finite() || !(-(POSITION_LIMIT as f64)..=(POSITION_LIMIT as f64)).contains(&val)
            {
                return Err(ConfigError::Validation(format!(
                    "crosshair.{name} must be a number within +/-{POSITION_LIMIT}"
                )));
            }
        }
    }
    for (name, val) in [("offset_x", c.offset_x), ("offset_y", c.offset_y)] {
        if !(i32::MIN as i64..=i32::MAX as i64).contains(&val) {
            return Err(ConfigError::Validation(format!(
                "crosshair.{name} must fit in a 32-bit integer"
            )));
        }
    }

    let d = &mut out.designer;
    d.dot_color = normalize_hex_color("designer", "dot_color", &d.dot_color)?;
    d.line_color = normalize_hex_color("designer", "line_color", &d.line_color)?;
    d.outline_color = normalize_hex_color("designer", "outline_color", &d.outline_color)?;

    for (key, val) in [
        ("dot_opacity", d.dot_opacity),
        ("dot_diameter", d.dot_diameter as f64),
        ("line_opacity", d.line_opacity),
        ("line_length", d.line_length as f64),
        ("line_thickness", d.line_thickness as f64),
        ("line_offset", d.line_offset as f64),
        ("outline_opacity", d.outline_opacity),
        ("outline_thickness", d.outline_thickness as f64),
        ("firing_duration", d.firing_duration),
        ("firing_delay", d.firing_delay),
        ("firing_bloom", d.firing_bloom as f64),
    ] {
        let (lo, hi, _) = design_range(key).unwrap();
        if !val.is_finite() || !(lo..=hi).contains(&val) {
            return Err(ConfigError::Validation(format!(
                "designer.{key} must be between {lo} and {hi}"
            )));
        }
    }

    for (key, current) in [
        ("dot_shape", d.dot_shape.as_str()),
        ("line_shape", d.line_shape.as_str()),
        ("line_tip", d.line_tip.as_str()),
        ("outline_target", d.outline_target.as_str()),
        ("firing_shape", d.firing_shape.as_str()),
    ] {
        let choices = design_choices(key).unwrap();
        if !choices.contains(&current) {
            return Err(ConfigError::Validation(format!(
                "designer.{key} must be one of {}",
                choices.join(", ")
            )));
        }
    }

    if d.name.chars().count() > 120
        || (!d.name.is_empty() && d.name.chars().any(|ch| ch.is_control()))
    {
        return Err(ConfigError::Validation(
            "designer.name must be at most 120 printable characters".to_string(),
        ));
    }

    let a = &mut out.app;
    if !SUPPORTED_LANGUAGES.contains(&a.language.as_str()) {
        return Err(ConfigError::Validation(format!(
            "app.language must be one of {}",
            SUPPORTED_LANGUAGES.join(", ")
        )));
    }
    if !a.zoom_level.is_finite() || !(0.5..=2.0).contains(&a.zoom_level) {
        return Err(ConfigError::Validation(
            "app.zoom_level must be between 0.5 and 2.0".to_string(),
        ));
    }

    Ok(out)
}

pub fn parse_config_bytes(data: &[u8]) -> Result<Config, ConfigError> {
    let text = std::str::from_utf8(data)
        .map_err(|e| ConfigError::Validation(format!("invalid UTF-8 in config: {e}")))?;
    let root: toml::Table = toml::from_str(text)
        .map_err(|e| ConfigError::Validation(format!("invalid TOML: {e}")))?;

    let mut raw_sections: BTreeMap<String, BTreeMap<String, SimpleValue>> = BTreeMap::new();
    for (section, value) in &root {
        let Some(tbl) = value.as_table() else {
            return Err(ConfigError::Validation(format!("[{section}] must be a table")));
        };
        let mut map = BTreeMap::new();
        for (k, v) in tbl {
            let Some(sv) = toml_to_simple(v) else {
                return Err(ConfigError::Validation(format!(
                    "[{section}] must contain simple values"
                )));
            };
            map.insert(k.clone(), sv);
        }
        raw_sections.insert(section.clone(), map);
    }

    let mut cfg = Config::default();

    let has_crosshair = raw_sections.contains_key("crosshair");
    let has_designer = raw_sections.contains_key("designer");
    let explicit_designer_shape = raw_sections
        .get("crosshair")
        .and_then(|m| m.get("shape"))
        .is_some_and(|v| matches!(v, SimpleValue::Str(s) if s == "designer"));

    if has_crosshair && !has_designer && !explicit_designer_shape {
        if !raw_sections["crosshair"].contains_key("shape") {
            cfg.crosshair.shape = "cross".to_string();
        }
        if !raw_sections
            .get("daemon")
            .is_some_and(|m| m.contains_key("start_visible"))
        {
            cfg.daemon.start_visible = true;
        }
    }

    let had_outline_target = raw_sections
        .get("designer")
        .is_some_and(|m| m.contains_key("outline_target"));

    for (section, map) in raw_sections {
        match section.as_str() {
            "crosshair" => {
                for (k, v) in map {
                    match k.as_str() {
                        "shape" => cfg.crosshair.shape = expect_str("crosshair", &k, &v)?,
                        "size" => cfg.crosshair.size = expect_int("crosshair", &k, &v)?,
                        "thickness" => cfg.crosshair.thickness = expect_int("crosshair", &k, &v)?,
                        "gap" => cfg.crosshair.gap = expect_int("crosshair", &k, &v)?,
                        "color" => cfg.crosshair.color = expect_str("crosshair", &k, &v)?,
                        "opacity" => cfg.crosshair.opacity = expect_float("crosshair", &k, &v)?,
                        "output" => cfg.crosshair.output = expect_str("crosshair", &k, &v)?,
                        "offset_x" => cfg.crosshair.offset_x = expect_int("crosshair", &k, &v)?,
                        "offset_y" => cfg.crosshair.offset_y = expect_int("crosshair", &k, &v)?,
                        "image" => cfg.crosshair.image = expect_str("crosshair", &k, &v)?,
                        "center_x" => {
                            let i = expect_int("crosshair", &k, &v).map_err(|_| {
                                ConfigError::Validation(format!(
                                    "crosshair.center_x must be an integer within +/-{POSITION_LIMIT}"
                                ))
                            })?;
                            cfg.crosshair.center_x = Some(i);
                        }
                        "center_y" => {
                            let i = expect_int("crosshair", &k, &v).map_err(|_| {
                                ConfigError::Validation(format!(
                                    "crosshair.center_y must be an integer within +/-{POSITION_LIMIT}"
                                ))
                            })?;
                            cfg.crosshair.center_y = Some(i);
                        }
                        "rel_offset_x" => {
                            let f = expect_float("crosshair", &k, &v).map_err(|_| {
                                ConfigError::Validation(format!(
                                    "crosshair.rel_offset_x must be a number within +/-{POSITION_LIMIT}"
                                ))
                            })?;
                            cfg.crosshair.rel_offset_x = Some(f);
                        }
                        "rel_offset_y" => {
                            let f = expect_float("crosshair", &k, &v).map_err(|_| {
                                ConfigError::Validation(format!(
                                    "crosshair.rel_offset_y must be a number within +/-{POSITION_LIMIT}"
                                ))
                            })?;
                            cfg.crosshair.rel_offset_y = Some(f);
                        }
                        _ => {
                            cfg.crosshair.extra.insert(k, v);
                        }
                    }
                }
            }
            "designer" => {
                for (k, v) in map {
                    match k.as_str() {
                        "name" => cfg.designer.name = expect_str("designer", &k, &v)?,
                        "dot_shape" => cfg.designer.dot_shape = expect_str("designer", &k, &v)?,
                        "dot_opacity" => {
                            cfg.designer.dot_opacity = expect_float("designer", &k, &v)?
                        }
                        "dot_diameter" => {
                            cfg.designer.dot_diameter = expect_int("designer", &k, &v)?
                        }
                        "dot_color" => cfg.designer.dot_color = expect_str("designer", &k, &v)?,
                        "line_shape" => cfg.designer.line_shape = expect_str("designer", &k, &v)?,
                        "line_tip" => cfg.designer.line_tip = expect_str("designer", &k, &v)?,
                        "line_opacity" => {
                            cfg.designer.line_opacity = expect_float("designer", &k, &v)?
                        }
                        "line_length" => cfg.designer.line_length = expect_int("designer", &k, &v)?,
                        "line_thickness" => {
                            cfg.designer.line_thickness = expect_int("designer", &k, &v)?
                        }
                        "line_offset" => cfg.designer.line_offset = expect_int("designer", &k, &v)?,
                        "line_color" => cfg.designer.line_color = expect_str("designer", &k, &v)?,
                        "outline_target" => {
                            cfg.designer.outline_target = expect_str("designer", &k, &v)?
                        }
                        "outline_opacity" => {
                            cfg.designer.outline_opacity = expect_float("designer", &k, &v)?
                        }
                        "outline_thickness" => {
                            cfg.designer.outline_thickness = expect_int("designer", &k, &v)?
                        }
                        "outline_color" => {
                            cfg.designer.outline_color = expect_str("designer", &k, &v)?
                        }
                        "firing_shape" => {
                            cfg.designer.firing_shape = expect_str("designer", &k, &v)?
                        }
                        "firing_duration" => {
                            cfg.designer.firing_duration = expect_float("designer", &k, &v)?
                        }
                        "firing_delay" => {
                            cfg.designer.firing_delay = expect_float("designer", &k, &v)?
                        }
                        "firing_bloom" => {
                            cfg.designer.firing_bloom = expect_int("designer", &k, &v)?
                        }
                        _ => {
                            cfg.designer.extra.insert(k, v);
                        }
                    }
                }
            }
            "daemon" => {
                for (k, v) in map {
                    match k.as_str() {
                        "start_visible" => {
                            cfg.daemon.start_visible = expect_bool("daemon", &k, &v)?
                        }
                        "hide_on_right_click" => {
                            cfg.daemon.hide_on_right_click = expect_bool("daemon", &k, &v)?
                        }
                        "toggle_shortcut" => {
                            cfg.daemon.toggle_shortcut = expect_str("daemon", &k, &v)?
                        }
                        "global_shortcuts" => {
                            cfg.daemon.global_shortcuts = expect_bool("daemon", &k, &v)?
                        }
                        _ => {
                            cfg.daemon.extra.insert(k, v);
                        }
                    }
                }
            }
            "app" => {
                for (k, v) in map {
                    match k.as_str() {
                        "language" => cfg.app.language = expect_str("app", &k, &v)?,
                        "minimize_on_boot" => {
                            cfg.app.minimize_on_boot = expect_bool("app", &k, &v)?
                        }
                        "start_on_boot" => cfg.app.start_on_boot = expect_bool("app", &k, &v)?,
                        "close_to_tray" => cfg.app.close_to_tray = expect_bool("app", &k, &v)?,
                        "hardware_acceleration" => {
                            cfg.app.hardware_acceleration = expect_bool("app", &k, &v)?
                        }
                        "zoom_level" => cfg.app.zoom_level = expect_float("app", &k, &v)?,
                        _ => {
                            cfg.app.extra.insert(k, v);
                        }
                    }
                }
            }
            "import" => {
                for (k, v) in map {
                    match k.as_str() {
                        "monitor_res" => cfg.import.monitor_res = expect_str("import", &k, &v)?,
                        "keep_rel_offset" => {
                            cfg.import.keep_rel_offset = expect_str("import", &k, &v)?
                        }
                        _ => {
                            cfg.import.extra.insert(k, v);
                        }
                    }
                }
            }
            "image_data" => {
                let filename = match map.get("filename") {
                    Some(v) => expect_str("image_data", "filename", v)?,
                    None => String::new(),
                };
                let data_base64 = match map.get("data_base64") {
                    Some(SimpleValue::Str(s)) => s.clone(),
                    _ => {
                        return Err(ConfigError::Validation(
                            "embedded image data is missing or malformed".to_string(),
                        ))
                    }
                };
                cfg.image_data = Some(ImageBundle {
                    filename,
                    data_base64,
                });
            }
            _ => {
                cfg.extra_sections.insert(section, map);
            }
        }
    }

    if !had_outline_target && cfg.designer.outline_thickness != 0 {
        cfg.designer.outline_target = "both".to_string();
    }

    validate_config(&cfg)
}

pub fn read_limited(path: &Path, limit: usize, kind: &str) -> io::Result<Vec<u8>> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{kind} must be a regular file"),
        ));
    }
    if meta.len() > limit as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{kind} exceeds {limit} bytes"),
        ));
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(limit + 1));
    (&mut file).take((limit + 1) as u64).read_to_end(&mut buf)?;
    if buf.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{kind} exceeds {limit} bytes"),
        ));
    }
    Ok(buf)
}

pub fn load_config(path: &Path, strict: bool, missing_ok: bool) -> Result<Config, ConfigError> {
    match read_limited(path, MAX_CONFIG_BYTES, "config") {
        Ok(bytes) => match parse_config_bytes(&bytes) {
            Ok(cfg) => Ok(cfg),
            Err(err) => {
                if strict {
                    Err(err)
                } else {
                    eprintln!("Warning: failed to parse {}: {err}", path.display());
                    Ok(Config::default())
                }
            }
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if missing_ok {
                Ok(Config::default())
            } else {
                Err(ConfigError::Io(err))
            }
        }
        Err(err) => {
            if strict {
                Err(ConfigError::Io(err))
            } else {
                eprintln!("Warning: failed to parse {}: {err}", path.display());
                Ok(Config::default())
            }
        }
    }
}

pub fn backup_config(path: &Path) -> io::Result<PathBuf> {
    let original = read_limited(path, MAX_CONFIG_BYTES, "config")?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config.toml");
    let mut tmp = TempBuilder::new()
        .prefix(&format!("{fname}.invalid-"))
        .suffix(".bak")
        .tempfile_in(parent)?;
    tmp.write_all(&original)?;
    tmp.as_file().sync_all()?;
    let (_, kept_path) = tmp.keep().map_err(|e| e.error)?;
    Ok(kept_path)
}

fn format_toml_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        key.to_string()
    } else {
        format_toml_str(key)
    }
}

fn format_toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x7f' => out.push_str("\\u007f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_toml_float(v: f64) -> String {
    let s = format!("{v}");
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

fn format_simple_value(val: &SimpleValue) -> String {
    match val {
        SimpleValue::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        SimpleValue::Int(i) => i.to_string(),
        SimpleValue::Float(f) => format_toml_float(*f),
        SimpleValue::Str(s) => format_toml_str(s),
    }
}

pub fn dump_toml(cfg: &Config) -> String {
    let mut lines = Vec::new();

    lines.push("[crosshair]".to_string());
    let c = &cfg.crosshair;
    lines.push(format!("shape = {}", format_toml_str(&c.shape)));
    lines.push(format!("size = {}", c.size));
    lines.push(format!("thickness = {}", c.thickness));
    lines.push(format!("gap = {}", c.gap));
    lines.push(format!("color = {}", format_toml_str(&c.color)));
    lines.push(format!("opacity = {}", format_toml_float(c.opacity)));
    lines.push(format!("output = {}", format_toml_str(&c.output)));
    lines.push(format!("offset_x = {}", c.offset_x));
    lines.push(format!("offset_y = {}", c.offset_y));
    lines.push(format!("image = {}", format_toml_str(&c.image)));
    if let Some(cx) = c.center_x {
        lines.push(format!("center_x = {cx}"));
    }
    if let Some(cy) = c.center_y {
        lines.push(format!("center_y = {cy}"));
    }
    if let Some(rx) = c.rel_offset_x {
        lines.push(format!("rel_offset_x = {}", format_toml_float(rx)));
    }
    if let Some(ry) = c.rel_offset_y {
        lines.push(format!("rel_offset_y = {}", format_toml_float(ry)));
    }
    for (k, v) in &c.extra {
        lines.push(format!("{} = {}", format_toml_key(k), format_simple_value(v)));
    }
    lines.push(String::new());

    lines.push("[designer]".to_string());
    let d = &cfg.designer;
    lines.push(format!("name = {}", format_toml_str(&d.name)));
    lines.push(format!("dot_shape = {}", format_toml_str(&d.dot_shape)));
    lines.push(format!("dot_opacity = {}", format_toml_float(d.dot_opacity)));
    lines.push(format!("dot_diameter = {}", d.dot_diameter));
    lines.push(format!("dot_color = {}", format_toml_str(&d.dot_color)));
    lines.push(format!("line_shape = {}", format_toml_str(&d.line_shape)));
    lines.push(format!("line_tip = {}", format_toml_str(&d.line_tip)));
    lines.push(format!("line_opacity = {}", format_toml_float(d.line_opacity)));
    lines.push(format!("line_length = {}", d.line_length));
    lines.push(format!("line_thickness = {}", d.line_thickness));
    lines.push(format!("line_offset = {}", d.line_offset));
    lines.push(format!("line_color = {}", format_toml_str(&d.line_color)));
    lines.push(format!(
        "outline_target = {}",
        format_toml_str(&d.outline_target)
    ));
    lines.push(format!(
        "outline_opacity = {}",
        format_toml_float(d.outline_opacity)
    ));
    lines.push(format!("outline_thickness = {}", d.outline_thickness));
    lines.push(format!(
        "outline_color = {}",
        format_toml_str(&d.outline_color)
    ));
    lines.push(format!(
        "firing_shape = {}",
        format_toml_str(&d.firing_shape)
    ));
    lines.push(format!(
        "firing_duration = {}",
        format_toml_float(d.firing_duration)
    ));
    lines.push(format!(
        "firing_delay = {}",
        format_toml_float(d.firing_delay)
    ));
    lines.push(format!("firing_bloom = {}", d.firing_bloom));
    for (k, v) in &d.extra {
        lines.push(format!("{} = {}", format_toml_key(k), format_simple_value(v)));
    }
    lines.push(String::new());

    lines.push("[daemon]".to_string());
    let dm = &cfg.daemon;
    lines.push(format!("start_visible = {}", dm.start_visible));
    lines.push(format!("hide_on_right_click = {}", dm.hide_on_right_click));
    lines.push(format!(
        "toggle_shortcut = {}",
        format_toml_str(&dm.toggle_shortcut)
    ));
    lines.push(format!("global_shortcuts = {}", dm.global_shortcuts));
    for (k, v) in &dm.extra {
        lines.push(format!("{} = {}", format_toml_key(k), format_simple_value(v)));
    }
    lines.push(String::new());

    lines.push("[app]".to_string());
    let ap = &cfg.app;
    lines.push(format!("language = {}", format_toml_str(&ap.language)));
    lines.push(format!("minimize_on_boot = {}", ap.minimize_on_boot));
    lines.push(format!("start_on_boot = {}", ap.start_on_boot));
    lines.push(format!("close_to_tray = {}", ap.close_to_tray));
    lines.push(format!(
        "hardware_acceleration = {}",
        ap.hardware_acceleration
    ));
    lines.push(format!("zoom_level = {}", format_toml_float(ap.zoom_level)));
    for (k, v) in &ap.extra {
        lines.push(format!("{} = {}", format_toml_key(k), format_simple_value(v)));
    }
    lines.push(String::new());

    lines.push("[import]".to_string());
    lines.push(format!(
        "monitor_res = {}",
        format_toml_str(&cfg.import.monitor_res)
    ));
    lines.push(format!(
        "keep_rel_offset = {}",
        format_toml_str(&cfg.import.keep_rel_offset)
    ));
    for (k, v) in &cfg.import.extra {
        lines.push(format!("{} = {}", format_toml_key(k), format_simple_value(v)));
    }
    lines.push(String::new());

    if let Some(bundle) = &cfg.image_data {
        lines.push("[image_data]".to_string());
        lines.push(format!("filename = {}", format_toml_str(&bundle.filename)));
        lines.push(format!(
            "data_base64 = {}",
            format_toml_str(&bundle.data_base64)
        ));
        lines.push(String::new());
    }

    for (sec, map) in &cfg.extra_sections {
        lines.push(format!("[{}]", format_toml_key(sec)));
        for (k, v) in map {
            lines.push(format!("{} = {}", format_toml_key(k), format_simple_value(v)));
        }
        lines.push(String::new());
    }

    lines.join("\n")
}

pub fn dump_portable_toml(cfg: &Config, include_position: bool) -> String {
    let mut lines = Vec::new();
    lines.push("[crosshair]".to_string());
    let c = &cfg.crosshair;
    lines.push(format!("shape = {}", format_toml_str(&c.shape)));
    lines.push(format!("size = {}", c.size));
    lines.push(format!("thickness = {}", c.thickness));
    lines.push(format!("gap = {}", c.gap));
    lines.push(format!("color = {}", format_toml_str(&c.color)));
    lines.push(format!("opacity = {}", format_toml_float(c.opacity)));
    lines.push(format!("image = {}", format_toml_str(&c.image)));
    if include_position {
        if let Some(rx) = c.rel_offset_x {
            lines.push(format!("rel_offset_x = {}", format_toml_float(rx)));
        }
        if let Some(ry) = c.rel_offset_y {
            lines.push(format!("rel_offset_y = {}", format_toml_float(ry)));
        }
    }
    lines.push(String::new());

    lines.push("[designer]".to_string());
    let d = &cfg.designer;
    lines.push(format!("name = {}", format_toml_str(&d.name)));
    lines.push(format!("dot_shape = {}", format_toml_str(&d.dot_shape)));
    lines.push(format!("dot_opacity = {}", format_toml_float(d.dot_opacity)));
    lines.push(format!("dot_diameter = {}", d.dot_diameter));
    lines.push(format!("dot_color = {}", format_toml_str(&d.dot_color)));
    lines.push(format!("line_shape = {}", format_toml_str(&d.line_shape)));
    lines.push(format!("line_tip = {}", format_toml_str(&d.line_tip)));
    lines.push(format!("line_opacity = {}", format_toml_float(d.line_opacity)));
    lines.push(format!("line_length = {}", d.line_length));
    lines.push(format!("line_thickness = {}", d.line_thickness));
    lines.push(format!("line_offset = {}", d.line_offset));
    lines.push(format!("line_color = {}", format_toml_str(&d.line_color)));
    lines.push(format!(
        "outline_target = {}",
        format_toml_str(&d.outline_target)
    ));
    lines.push(format!(
        "outline_opacity = {}",
        format_toml_float(d.outline_opacity)
    ));
    lines.push(format!("outline_thickness = {}", d.outline_thickness));
    lines.push(format!(
        "outline_color = {}",
        format_toml_str(&d.outline_color)
    ));
    lines.push(format!(
        "firing_shape = {}",
        format_toml_str(&d.firing_shape)
    ));
    lines.push(format!(
        "firing_duration = {}",
        format_toml_float(d.firing_duration)
    ));
    lines.push(format!(
        "firing_delay = {}",
        format_toml_float(d.firing_delay)
    ));
    lines.push(format!("firing_bloom = {}", d.firing_bloom));
    lines.push(String::new());

    if include_position {
        lines.push("[import]".to_string());
        lines.push(format!(
            "monitor_res = {}",
            format_toml_str(&cfg.import.monitor_res)
        ));
        lines.push(format!(
            "keep_rel_offset = {}",
            format_toml_str(&cfg.import.keep_rel_offset)
        ));
        lines.push(String::new());
    }

    if let Some(bundle) = &cfg.image_data {
        lines.push("[image_data]".to_string());
        lines.push(format!("filename = {}", format_toml_str(&bundle.filename)));
        lines.push(format!(
            "data_base64 = {}",
            format_toml_str(&bundle.data_base64)
        ));
        lines.push(String::new());
    }

    lines.join("\n")
}

pub fn write_atomic(path: &Path, data: &[u8], replace: bool) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let prefix = if replace {
        format!(".{fname}.")
    } else {
        ".import-image.".to_string()
    };
    let mut tmp = TempBuilder::new().prefix(&prefix).tempfile_in(parent)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path).map_err(|e| e.error)?;
    } else {
        fs::hard_link(tmp.path(), path)?;
    }
    Ok(())
}

pub fn save_config(cfg: &Config, path: &Path) -> io::Result<()> {
    write_atomic(path, dump_toml(cfg).as_bytes(), true)
}

pub fn save_portable_config(cfg: &Config, include_position: bool, path: &Path) -> io::Result<()> {
    write_atomic(path, dump_portable_toml(cfg, include_position).as_bytes(), true)
}

pub fn edit_config<F>(
    path: &Path,
    mutate: F,
    recovery_backup: Option<&Path>,
) -> Result<Config, ConfigError>
where
    F: FnOnce(&mut Config),
{
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let canon_parent = parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf());
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid config path"))?;
    let resolved = canon_parent.join(file_name);
    let lock_path = canon_parent.join(format!(".{}.lock", file_name.to_string_lossy()));

    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(&lock_path)?;
    let meta = lock_file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(ConfigError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "config lock must be a regular file",
        )));
    }

    let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err(ConfigError::Io(io::Error::last_os_error()));
    }

    let original = match read_limited(&resolved, MAX_CONFIG_BYTES, "config") {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(ConfigError::Io(e)),
    };

    let mut cfg = match parse_config_bytes(&original) {
        Ok(c) => c,
        Err(err) => {
            let Some(backup_path) = recovery_backup else {
                return Err(err);
            };
            let canon_backup = backup_path
                .canonicalize()
                .unwrap_or_else(|_| backup_path.to_path_buf());
            let backup_bytes = read_limited(&canon_backup, MAX_CONFIG_BYTES, "recovery backup")?;
            if canon_backup == resolved || backup_bytes != original {
                return Err(ConfigError::Validation(
                    "invalid config does not match its recovery backup".to_string(),
                ));
            }
            Config::default()
        }
    };

    mutate(&mut cfg);
    let validated = validate_config(&cfg)?;
    let data = dump_toml(&validated).into_bytes();
    if data.len() > MAX_CONFIG_BYTES {
        return Err(ConfigError::Validation(format!(
            "config exceeds {MAX_CONFIG_BYTES} bytes"
        )));
    }
    write_atomic(&resolved, &data, true)?;
    drop(lock_file);
    Ok(validated)
}

pub fn parse_monitor_res(value: &str) -> Option<(i32, i32)> {
    if value.is_empty() {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    let (w_str, h_str) = lower.split_once('x')?;
    let w: i64 = w_str.parse().ok()?;
    let h: i64 = h_str.parse().ok()?;
    if (1..i32::MAX as i64).contains(&w) && (1..i32::MAX as i64).contains(&h) {
        Some((w as i32, h as i32))
    } else {
        None
    }
}

pub fn format_monitor_res(width: i32, height: i32) -> String {
    format!("{width}x{height}")
}

pub fn hex_to_rgba(hex_color: &str, alpha: f64) -> (f64, f64, f64, f64) {
    let hex = hex_color.trim_start_matches('#');
    if hex.len() != 6 {
        return (0.0, 1.0, 0.0, alpha);
    }
    let Ok(r) = u8::from_str_radix(&hex[0..2], 16) else {
        return (0.0, 1.0, 0.0, alpha);
    };
    let Ok(g) = u8::from_str_radix(&hex[2..4], 16) else {
        return (0.0, 1.0, 0.0, alpha);
    };
    let Ok(b) = u8::from_str_radix(&hex[4..6], 16) else {
        return (0.0, 1.0, 0.0, alpha);
    };
    (
        r as f64 / 255.0,
        g as f64 / 255.0,
        b as f64 / 255.0,
        alpha,
    )
}

pub fn crosshair_extent(c: &CrosshairConfig, design: &DesignerConfig) -> i32 {
    if !c.image.is_empty() || c.shape != "designer" {
        return c.size.max(4) as i32;
    }
    let mut dot = if design.dot_opacity > 0.0 {
        design.dot_diameter as f64 / 2.0
    } else {
        0.0
    };
    let mut arms = if design.line_opacity > 0.0 && design.line_length > 0 {
        design.line_offset as f64
            + design.line_length as f64
            + design.firing_bloom as f64
            + design.line_thickness as f64 / 2.0
    } else {
        0.0
    };
    let outline = if design.outline_opacity > 0.0 {
        design.outline_thickness as f64
    } else {
        0.0
    };
    if dot > 0.0 && matches!(design.outline_target.as_str(), "both" | "dot") {
        dot += outline;
    }
    if arms > 0.0 && matches!(design.outline_target.as_str(), "both" | "lines") {
        arms += outline;
    }
    let max_r = dot.max(arms);
    (2 * ((max_r + 1.0).ceil() as i32)).max(4)
}

pub fn center_offsets(
    c: &CrosshairConfig,
    geometry: Option<(i32, i32)>,
    extent: i32,
) -> (i64, i64) {
    if c.center_x.is_some() || c.center_y.is_some() {
        return (c.center_x.unwrap_or(0), c.center_y.unwrap_or(0));
    }
    let (mut x, mut y) = (c.offset_x, c.offset_y);
    if (x != 0 || y != 0) && geometry.is_some() {
        let (w, h) = geometry.unwrap();
        x -= ((w - extent) / 2) as i64;
        y -= ((h - extent) / 2) as i64;
    }
    (x, y)
}

pub fn find_gdk_monitor(
    display: Option<&gdk::Display>,
    connector: &str,
    surface: Option<&gdk::Surface>,
) -> Option<gdk::Monitor> {
    let display = display?;
    let monitors = display.monitors();
    if !connector.is_empty() {
        for i in 0..monitors.n_items() {
            if let Some(mon) = monitors.item(i).and_downcast::<gdk::Monitor>() {
                let name = mon
                    .connector()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("output-{i}"));
                if name == connector {
                    return Some(mon);
                }
            }
        }
    }
    if let Some(surf) = surface {
        if let Some(mon) = display.monitor_at_surface(surf) {
            return Some(mon);
        }
    }
    monitors.item(0).and_downcast::<gdk::Monitor>()
}

pub fn firing_progress(design: &DesignerConfig, elapsed: f64) -> Option<f64> {
    let (delay, duration) = (design.firing_delay, design.firing_duration);
    if duration <= 0.0 || elapsed >= delay + duration {
        None
    } else if elapsed < delay {
        Some(0.0)
    } else {
        Some(1.0 - (elapsed - delay) / duration)
    }
}

fn render_design(ctx: &Context, width: f64, height: f64, d: &DesignerConfig, firing: f64) {
    let _ = ctx.save();
    ctx.translate(width / 2.0, height / 2.0);
    ctx.new_path();

    let mut layers: Vec<(&str, cairo::Path, &str, f64)> = Vec::new();
    if d.line_opacity > 0.0 && d.line_length > 0 {
        let mut angles: Vec<f64> = match d.line_shape.as_str() {
            "t" => vec![0.0, 90.0, 180.0],
            "x" => vec![45.0, 135.0, 225.0, 315.0],
            "chevron" => vec![45.0, 135.0],
            _ => vec![0.0, 90.0, 180.0, -90.0],
        };
        if firing > 0.0 && d.line_shape == "plus" && d.firing_shape == "t" {
            angles.pop();
        }
        let start = d.line_offset as f64 + d.firing_bloom as f64 * firing;
        let end = start + d.line_length as f64;
        let half = d.line_thickness as f64 / 2.0;
        for angle in angles {
            let _ = ctx.save();
            ctx.rotate(angle.to_radians());
            if d.line_tip == "triangle" {
                ctx.move_to(start, -half);
                ctx.line_to(end, 0.0);
                ctx.line_to(start, half);
                ctx.close_path();
            } else {
                ctx.rectangle(start, -half, end - start, 2.0 * half);
            }
            let _ = ctx.restore();
        }
        if let Ok(path) = ctx.copy_path() {
            layers.push(("lines", path, &d.line_color, d.line_opacity));
        }
        ctx.new_path();
    }

    if d.dot_opacity > 0.0 {
        let radius = d.dot_diameter as f64 / 2.0;
        match d.dot_shape.as_str() {
            "circle" => ctx.arc(0.0, 0.0, radius, 0.0, 2.0 * PI),
            "diamond" => {
                ctx.move_to(0.0, -radius);
                ctx.line_to(radius, 0.0);
                ctx.line_to(0.0, radius);
                ctx.line_to(-radius, 0.0);
                ctx.close_path();
            }
            _ => ctx.rectangle(-radius, -radius, 2.0 * radius, 2.0 * radius),
        }
        if let Ok(path) = ctx.copy_path() {
            layers.push(("dot", path, &d.dot_color, d.dot_opacity));
        }
        ctx.new_path();
    }

    let target = d.outline_target.as_str();
    let outlined: Vec<&cairo::Path> = layers
        .iter()
        .filter(|(kind, _, _, _)| target == "both" || target == *kind)
        .map(|(_, p, _, _)| p)
        .collect();

    if !outlined.is_empty() && d.outline_thickness > 0 && d.outline_opacity > 0.0 {
        ctx.push_group();
        ctx.set_line_width((d.outline_thickness * 2) as f64);
        ctx.set_line_join(cairo::LineJoin::Round);
        let (r, g, b, _) = hex_to_rgba(&d.outline_color, 1.0);
        ctx.set_source_rgba(r, g, b, 1.0);
        for path in outlined {
            ctx.append_path(path);
            let _ = ctx.stroke();
        }
        ctx.set_operator(Operator::Clear);
        for (_, path, _, _) in &layers {
            ctx.append_path(path);
            let _ = ctx.fill();
        }
        ctx.set_operator(Operator::Over);
        let _ = ctx.pop_group_to_source();
        let _ = ctx.paint_with_alpha(d.outline_opacity);
    }

    for (_, path, color, alpha) in &layers {
        ctx.append_path(path);
        let (r, g, b, a) = hex_to_rgba(color, *alpha);
        ctx.set_source_rgba(r, g, b, a);
        let _ = ctx.fill();
    }
    let _ = ctx.restore();
}

pub fn render_crosshair(
    ctx: &Context,
    width: f64,
    height: f64,
    crosshair_cfg: &CrosshairConfig,
    pixbuf: Option<&Pixbuf>,
    clear: bool,
    design: &DesignerConfig,
    firing: f64,
) {
    if clear {
        let _ = ctx.save();
        ctx.set_operator(Operator::Clear);
        let _ = ctx.paint();
        let _ = ctx.restore();
    }

    let opacity = crosshair_cfg.opacity;

    if let Some(pb) = pixbuf {
        let img_w = pb.width() as f64;
        let img_h = pb.height() as f64;
        let x = (width - img_w) / 2.0;
        let y = (height - img_h) / 2.0;
        ctx.set_source_pixbuf(pb, x, y);
        let _ = ctx.paint_with_alpha(opacity);
        return;
    }

    if crosshair_cfg.shape == "designer" {
        render_design(ctx, width, height, design, firing);
        return;
    }

    let thickness = crosshair_cfg.thickness as f64;
    let gap = (crosshair_cfg.gap as f64).min(width.min(height) / 2.0);
    let (r, g, b, a) = hex_to_rgba(&crosshair_cfg.color, opacity);

    ctx.set_source_rgba(r, g, b, a);
    ctx.set_line_width(thickness);
    let (cx, cy) = (width / 2.0, height / 2.0);
    let half = width.min(height) / 2.0;

    match crosshair_cfg.shape.as_str() {
        "dot" => {
            ctx.arc(cx, cy, thickness * 1.5, 0.0, 2.0 * PI);
            let _ = ctx.fill();
        }
        "circle" => {
            ctx.arc(cx, cy, (half - thickness).max(1.0), 0.0, 2.0 * PI);
            let _ = ctx.stroke();
        }
        _ => {
            ctx.move_to(cx - half, cy);
            ctx.line_to(cx - gap, cy);
            ctx.move_to(cx + gap, cy);
            ctx.line_to(cx + half, cy);
            ctx.move_to(cx, cy - half);
            ctx.line_to(cx, cy - gap);
            ctx.move_to(cx, cy + gap);
            ctx.line_to(cx, cy + half);
            let _ = ctx.stroke();
        }
    }
}

pub fn decode_pixbuf(data: &[u8], size: i32) -> Result<Pixbuf, String> {
    use std::cell::Cell;
    use std::rc::Rc;

    let oversized = Rc::new(Cell::new(false));
    let loader = PixbufLoader::new();
    let oversized_cb = Rc::clone(&oversized);
    loader.connect_size_prepared(move |ldr, w, h| {
        let bad = !(1..=MAX_IMAGE_DIMENSION).contains(&w) || !(1..=MAX_IMAGE_DIMENSION).contains(&h);
        if bad {
            oversized_cb.set(true);
        }
        let target = if oversized_cb.get() { 1 } else { size };
        ldr.set_size(target, target);
    });

    let mut first_frame_complete = false;
    let mut write_err: Option<String> = None;
    for chunk in data.chunks(4096) {
        if let Err(e) = loader.write(chunk) {
            write_err = Some(format!("could not decode crosshair image: {e}"));
            break;
        }
        if oversized.get() {
            break;
        }
        if let Some(anim) = loader.animation() {
            if !anim.is_static_image() {
                let iter = anim.iter(None);
                if !iter.on_currently_loading_frame() {
                    first_frame_complete = true;
                    break;
                }
            }
        }
    }

    let close_res = loader.close();
    if oversized.get() {
        return Err(format!(
            "crosshair image dimensions must be at most {MAX_IMAGE_DIMENSION}x{MAX_IMAGE_DIMENSION}"
        ));
    }
    if let Some(err) = write_err {
        if !first_frame_complete {
            return Err(err);
        }
    }
    if let Err(e) = close_res {
        if !first_frame_complete {
            return Err(format!("could not decode crosshair image: {e}"));
        }
    }

    let Some(mut pixbuf) = loader.pixbuf() else {
        return Err("could not decode crosshair image".to_string());
    };
    if (pixbuf.width(), pixbuf.height()) != (size, size) {
        pixbuf = pixbuf
            .scale_simple(size, size, InterpType::Bilinear)
            .ok_or_else(|| "could not scale crosshair image".to_string())?;
    }
    Ok(pixbuf)
}

pub fn load_pixbuf(image_path: &str, size: i32, warn: bool) -> Option<Pixbuf> {
    let expanded = expand_tilde(image_path);
    let target = size.max(4);
    let result = (|| -> Result<Pixbuf, String> {
        if target > MAX_IMAGE_DIMENSION {
            return Err("crosshair image target size is too large".to_string());
        }
        let bytes = read_limited(&expanded, MAX_IMAGE_BYTES, "crosshair image")
            .map_err(|e| e.to_string())?;
        decode_pixbuf(&bytes, target)
    })();
    match result {
        Ok(pb) => Some(pb),
        Err(err) => {
            if warn {
                eprintln!("Warning: could not load crosshair image {image_path:?}: {err}");
            }
            None
        }
    }
}

pub fn encode_image_bundle(image_path: &Path) -> Result<ImageBundle, String> {
    let data =
        read_limited(image_path, MAX_IMAGE_BYTES, "crosshair image").map_err(|e| e.to_string())?;
    decode_pixbuf(&data, 4)?;
    let filename = image_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "imported-crosshair.png".to_string());
    Ok(ImageBundle {
        filename,
        data_base64: BASE64.encode(&data),
    })
}

pub fn decode_image_bundle(bundle: &ImageBundle, dest_dir: &Path) -> Result<PathBuf, String> {
    if bundle.data_base64.is_empty() {
        return Err("embedded image data is missing or malformed".to_string());
    }
    if bundle.data_base64.len() > 4 * ((MAX_IMAGE_BYTES + 2) / 3) {
        return Err(format!("embedded image exceeds {MAX_IMAGE_BYTES} bytes"));
    }
    let raw = BASE64
        .decode(bundle.data_base64.as_bytes())
        .map_err(|_| "embedded image data is not valid base64".to_string())?;
    if raw.len() > MAX_IMAGE_BYTES {
        return Err(format!("embedded image exceeds {MAX_IMAGE_BYTES} bytes"));
    }
    if bundle.filename.contains('\0') {
        return Err("invalid filename in embedded image".to_string());
    }
    let base_name = Path::new(&bundle.filename)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty() && s != "." && s != "..")
        .unwrap_or_else(|| "imported-crosshair.png".to_string());
    decode_pixbuf(&raw, 4)?;

    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let canon_dir = dest_dir
        .canonicalize()
        .unwrap_or_else(|_| dest_dir.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(&raw);
    let hex_digest = format!("{:x}", hasher.finalize());
    let prefix = &hex_digest[..8];
    let dest = canon_dir.join(format!("{prefix}-{base_name}"));

    if !dest.exists() && fs::symlink_metadata(&dest).is_err() {
        match write_atomic(&dest, &raw, false) {
            Ok(()) => return Ok(dest),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }

    let sym = fs::symlink_metadata(&dest).map_err(|e| e.to_string())?;
    if sym.file_type().is_symlink() {
        return Err("embedded image destination already exists with different content".to_string());
    }
    let existing = read_limited(&dest, MAX_IMAGE_BYTES, "imported image")
        .map_err(|_| "embedded image destination already exists with different content".to_string())?;
    if existing != raw {
        return Err("embedded image destination already exists with different content".to_string());
    }
    Ok(dest)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ControlState {
    pub visible: bool,
    #[serde(default)]
    pub position: Option<[i64; 2]>,
    #[serde(default)]
    pub shortcuts: Option<String>,
    #[serde(default)]
    pub global_actions: Vec<String>,
    #[serde(default)]
    pub pointer: Option<String>,
}

pub fn daemon_is_running(socket_path: &Path) -> bool {
    match UnixStream::connect(socket_path) {
        Ok(stream) => {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            true
        }
        Err(_) => false,
    }
}

fn control_request(command: &str, socket_path: &Path) -> Vec<u8> {
    if fs::symlink_metadata(socket_path).is_err() {
        return Vec::new();
    }
    let Ok(mut stream) = UnixStream::connect(socket_path) else {
        return Vec::new();
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(600)));
    if stream.write_all(command.as_bytes()).is_err() {
        return Vec::new();
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut reader = BufReader::new(stream.take(4096));
    let mut line = Vec::new();
    let _ = reader.read_until(b'\n', &mut line);
    line
}

pub fn send_control_command(command: &str, socket_path: &Path) -> bool {
    let reply = control_request(command, socket_path);
    std::str::from_utf8(&reply)
        .map(|s| s.trim() == "ok")
        .unwrap_or(false)
}

pub fn send_live_config(cfg: &Config, socket_path: &Path) -> bool {
    if fs::symlink_metadata(socket_path).is_err() {
        return false;
    }
    let Ok(mut stream) = UnixStream::connect(socket_path) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let mut payload = String::from("live\n");
    payload.push_str(&dump_toml(cfg));
    if stream.write_all(payload.as_bytes()).is_err() {
        return false;
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut reader = BufReader::new(stream.take(256));
    let mut line = Vec::new();
    let _ = reader.read_until(b'\n', &mut line);
    std::str::from_utf8(&line)
        .map(|s| s.trim() == "ok")
        .unwrap_or(false)
}

pub fn get_control_state(socket_path: &Path) -> Option<ControlState> {
    let reply = control_request("status", socket_path);
    if reply.is_empty() {
        return None;
    }
    serde_json::from_slice::<ControlState>(&reply).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_and_quoted_keys_round_trip() {
        let mut cfg = Config::default();
        cfg.crosshair.image = "/tmp/🎯.png".to_string();
        let mut extra = BTreeMap::new();
        extra.insert("a.b".to_string(), SimpleValue::Str("hello\x7f".to_string()));
        cfg.extra_sections
            .insert("extra.section".to_string(), extra);

        let dumped = dump_toml(&cfg);
        let parsed = parse_config_bytes(dumped.as_bytes()).unwrap();
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn validation_and_legacy_migration() {
        let legacy =
            parse_config_bytes(b"[crosshair]\noffset_x = 955\noffset_y = 520\nsize = 30\n")
                .unwrap();
        assert_eq!(legacy.crosshair.shape, "cross");
        assert!(legacy.daemon.start_visible);
        assert_eq!(
            center_offsets(&legacy.crosshair, Some((1920, 1080)), 30),
            (10, -5)
        );

        let old_outline =
            parse_config_bytes(b"[designer]\noutline_thickness = 3\n").unwrap();
        assert_eq!(old_outline.designer.outline_target, "both");

        assert!(parse_config_bytes(b"[crosshair]\nsize = 301\n").is_err());
        assert!(parse_config_bytes(b"[crosshair]\ncolor = \"#GGGGGG\"\n").is_err());
        assert!(parse_config_bytes(b"[designer]\nname = \"bad\\nname\"\n").is_err());
    }

    #[test]
    fn edit_config_preserves_extra_and_recovers_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[crosshair]\nsize = 80\n[extra]\nvalue = \"keep\"\n").unwrap();

        let updated = edit_config(
            &path,
            |cfg| {
                cfg.crosshair.color = "abbcdd".to_string();
            },
            None,
        )
        .unwrap();
        assert_eq!(updated.crosshair.size, 80);
        assert_eq!(updated.crosshair.color, "#ABBCDD");
        assert_eq!(
            updated.extra_sections["extra"]["value"],
            SimpleValue::Str("keep".to_string())
        );

        fs::write(&path, b"[crosshair]\nsize = 301\n").unwrap();
        let backup = backup_config(&path).unwrap();
        let recovered = edit_config(
            &path,
            |cfg| cfg.crosshair.size = 50,
            Some(&backup),
        )
        .unwrap();
        assert_eq!(recovered.crosshair.size, 50);
    }

    #[test]
    fn dot_fill_remains_translucent_with_opaque_outline() {
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 64, 64).unwrap();
        let ctx = cairo::Context::new(&surface).unwrap();
        let c = CrosshairConfig::default();
        let mut d = DesignerConfig::default();
        d.line_opacity = 0.0;
        d.dot_opacity = 0.5;
        d.dot_diameter = 20;
        d.dot_color = "#00FF00".to_string();
        d.outline_target = "both".to_string();
        d.outline_thickness = 4;
        d.outline_opacity = 1.0;
        d.outline_color = "#000000".to_string();

        render_crosshair(&ctx, 64.0, 64.0, &c, None, true, &d, 0.0);
        drop(ctx);
        surface.flush();
        let data = surface.data().unwrap();
        let center_idx = (32 * 64 + 32) * 4;
        let alpha = data[center_idx + 3];
        assert!((120..=135).contains(&alpha), "expected ~128 alpha, got {alpha}");
    }
}
