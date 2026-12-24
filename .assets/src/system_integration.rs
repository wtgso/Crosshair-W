use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;

use crate::icon_helper::{render_icon_pixbuf, APP_ID, APP_NAME, ICON_NAME};

pub const AUTOSTART_FILENAME: &str = "io.github.crosshair_w.desktop";

pub fn autostart_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        let p = Path::new(&xdg);
        if p.is_absolute() {
            return p.join("autostart");
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".config/autostart")
}

pub fn autostart_desktop_path() -> PathBuf {
    autostart_dir().join(AUTOSTART_FILENAME)
}

pub fn is_boot_autostart_enabled() -> bool {
    let path = autostart_desktop_path();
    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };
    !content.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.eq_ignore_ascii_case("Hidden=true")
            || trimmed.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
    })
}

pub fn sync_boot_autostart(enabled: bool, exe_override: Option<&Path>) -> io::Result<()> {
    let path = autostart_desktop_path();
    if !enabled {
        if path.exists() || fs::symlink_metadata(&path).is_ok() {
            fs::remove_file(&path)?;
        }
        return Ok(());
    }

    let exe = match exe_override {
        Some(p) => p.to_path_buf(),
        None => env::current_exe().unwrap_or_else(|_| PathBuf::from("crosshair-w")),
    };
    let exe_str = exe.to_string_lossy();
    let escaped = exe_str.replace('\\', "\\\\").replace('"', "\\\"");

    let content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={APP_NAME}\n\
         Comment=Start Crosshair W on boot\n\
         Exec=\"{escaped}\" --boot\n\
         Icon={ICON_NAME}\n\
         Terminal=false\n\
         Categories=Game;Utility;Settings;\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n\
         StartupWMClass={APP_ID}\n"
    );

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, content)
}

// --- KDE / Freedesktop StatusNotifierItem System Tray ------------------------

const SNI_WATCHER_BUS: &str = "org.kde.StatusNotifierWatcher";
const SNI_WATCHER_PATH: &str = "/StatusNotifierWatcher";
const SNI_WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";
const SNI_OBJ_PATH: &str = "/StatusNotifierItem";
const MENU_OBJ_PATH: &str = "/MenuBar";

const SNI_XML: &str = r#"
<node>
  <interface name="org.kde.StatusNotifierItem">
    <method name="ContextMenu">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="Activate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="SecondaryActivate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="Scroll">
      <arg name="delta" type="i" direction="in"/>
      <arg name="orientation" type="s" direction="in"/>
    </method>
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="WindowId" type="i" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
  </interface>
</node>
"#;

const DBUSMENU_XML: &str = r#"
<node>
  <interface name="com.canonical.dbusmenu">
    <method name="GetLayout">
      <arg type="i" name="parentId" direction="in"/>
      <arg type="i" name="recursionDepth" direction="in"/>
      <arg type="as" name="propertyNames" direction="in"/>
      <arg type="u" name="revision" direction="out"/>
      <arg type="(ia{sv}av)" name="layout" direction="out"/>
    </method>
    <method name="GetGroupProperties">
      <arg type="ai" name="ids" direction="in"/>
      <arg type="as" name="propertyNames" direction="in"/>
      <arg type="a(ia{sv})" name="properties" direction="out"/>
    </method>
    <method name="GetProperty">
      <arg type="i" name="id" direction="in"/>
      <arg type="s" name="name" direction="in"/>
      <arg type="v" name="value" direction="out"/>
    </method>
    <method name="Event">
      <arg type="i" name="id" direction="in"/>
      <arg type="s" name="eventId" direction="in"/>
      <arg type="v" name="data" direction="in"/>
      <arg type="u" name="timestamp" direction="in"/>
    </method>
    <method name="EventGroup">
      <arg type="a(isvu)" name="events" direction="in"/>
      <arg type="ai" name="idErrors" direction="out"/>
    </method>
    <method name="AboutToShow">
      <arg type="i" name="id" direction="in"/>
      <arg type="b" name="needUpdate" direction="out"/>
    </method>
    <method name="AboutToShowGroup">
      <arg type="ai" name="ids" direction="in"/>
      <arg type="ai" name="updatesNeeded" direction="out"/>
      <arg type="ai" name="idErrors" direction="out"/>
    </method>
    <property name="Version" type="u" access="read"/>
    <property name="TextDirection" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="IconThemePath" type="as" access="read"/>
  </interface>
</node>
"#;

fn build_argb32_pixmaps() -> Vec<(i32, i32, Vec<u8>)> {
    let mut out = Vec::new();
    for size in [24, 32, 48] {
        let Some(pb) = render_icon_pixbuf(size) else {
            continue;
        };
        let w = pb.width();
        let h = pb.height();
        let nc = pb.n_channels() as usize;
        let rs = pb.rowstride() as usize;
        let has_alpha = pb.has_alpha();
        let pixels = unsafe { pb.pixels() };
        let mut argb = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..(h as usize) {
            let row = &pixels[y * rs..];
            for x in 0..(w as usize) {
                let s = x * nc;
                let r = row[s];
                let g = row[s + 1];
                let b = row[s + 2];
                let a = if has_alpha { row[s + 3] } else { 255 };
                // SNI IconPixmap uses network byte order ARGB32: A, R, G, B
                argb.push(a);
                argb.push(r);
                argb.push(g);
                argb.push(b);
            }
        }
        out.push((w, h, argb));
    }
    out
}

pub enum TrayAction {
    ShowWindow,
    ToggleCrosshair,
    ExitApp,
}

pub struct TrayIconHandle {
    bus: gio::DBusConnection,
    sni_reg: Option<gio::RegistrationId>,
    menu_reg: Option<gio::RegistrationId>,
    owner_id: Option<gio::OwnerId>,
    watcher_sub: Option<gio::SignalSubscription>,
}

impl TrayIconHandle {
    pub fn start<F: Fn(TrayAction) + 'static>(on_action: F) -> Option<Self> {
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
        let sni_node = gio::DBusNodeInfo::for_xml(SNI_XML).ok()?;
        let sni_iface = sni_node.lookup_interface("org.kde.StatusNotifierItem")?;
        let menu_node = gio::DBusNodeInfo::for_xml(DBUSMENU_XML).ok()?;
        let menu_iface = menu_node.lookup_interface("com.canonical.dbusmenu")?;

        let pixmaps = Rc::new(build_argb32_pixmaps());
        let cb = Rc::new(on_action);

        let cb_sni = Rc::clone(&cb);
        let pix_sni = Rc::clone(&pixmaps);
        let sni_reg = bus
            .register_object(SNI_OBJ_PATH, &sni_iface)
            .method_call(move |_, _, _, _, method, _, invocation| {
                match method {
                    "Activate" => cb_sni(TrayAction::ShowWindow),
                    "SecondaryActivate" => cb_sni(TrayAction::ToggleCrosshair),
                    "ContextMenu" => cb_sni(TrayAction::ShowWindow),
                    _ => {}
                }
                invocation.return_value(None);
            })
            .property(move |_, _, _, _, prop| match prop {
                "Category" => "ApplicationStatus".to_variant(),
                "Id" => APP_ID.to_variant(),
                "Title" => APP_NAME.to_variant(),
                "Status" => "Active".to_variant(),
                "WindowId" => 0i32.to_variant(),
                "IconName" => ICON_NAME.to_variant(),
                "IconPixmap" => (*pix_sni).to_variant(),
                "ItemIsMenu" => false.to_variant(),
                "Menu" => glib::variant::ObjectPath::try_from(MENU_OBJ_PATH)
                    .unwrap()
                    .to_variant(),
                "ToolTip" => (
                    ICON_NAME.to_string(),
                    (*pix_sni).clone(),
                    APP_NAME.to_string(),
                    "Click to open Crosshair W, middle-click to toggle crosshair".to_string(),
                )
                    .to_variant(),
                _ => "".to_variant(),
            })
            .build()
            .ok()?;

        let cb_menu = Rc::clone(&cb);
        let menu_reg = bus
            .register_object(MENU_OBJ_PATH, &menu_iface)
            .method_call(move |_, _, _, _, method, params, invocation| match method {
                "GetLayout" => {
                    let item = |id: i32, label: &str| -> glib::Variant {
                        let mut props: BTreeMap<String, glib::Variant> = BTreeMap::new();
                        props.insert("label".into(), label.to_variant());
                        props.insert("enabled".into(), true.to_variant());
                        props.insert("visible".into(), true.to_variant());
                        let children: Vec<glib::Variant> = Vec::new();
                        (id, props, children).to_variant()
                    };
                    let sep = |id: i32| -> glib::Variant {
                        let mut props: BTreeMap<String, glib::Variant> = BTreeMap::new();
                        props.insert("type".into(), "separator".to_variant());
                        props.insert("visible".into(), true.to_variant());
                        let children: Vec<glib::Variant> = Vec::new();
                        (id, props, children).to_variant()
                    };

                    let mut root_props: BTreeMap<String, glib::Variant> = BTreeMap::new();
                    root_props.insert("children-display".into(), "submenu".to_variant());
                    let children = vec![
                        item(1, "Open Crosshair W"),
                        item(2, "Toggle Crosshair"),
                        sep(3),
                        item(4, "Exit Crosshair W"),
                    ];
                    let layout = (0i32, root_props, children);
                    invocation.return_value(Some(&(1u32, layout).to_variant()));
                }
                "GetGroupProperties" => {
                    let empty: Vec<(i32, BTreeMap<String, glib::Variant>)> = Vec::new();
                    invocation.return_value(Some(&(empty,).to_variant()));
                }
                "GetProperty" => {
                    invocation.return_value(Some(&("".to_variant(),).to_variant()));
                }
                "Event" => {
                    if let Some((id, event_id, _, _)) =
                        params.get::<(i32, String, glib::Variant, u32)>()
                    {
                        if event_id == "clicked" {
                            match id {
                                1 => cb_menu(TrayAction::ShowWindow),
                                2 => cb_menu(TrayAction::ToggleCrosshair),
                                4 => cb_menu(TrayAction::ExitApp),
                                _ => {}
                            }
                        }
                    }
                    invocation.return_value(None);
                }
                "EventGroup" => {
                    if let Some((events,)) =
                        params.get::<(Vec<(i32, String, glib::Variant, u32)>,)>()
                    {
                        for (id, event_id, _, _) in events {
                            if event_id == "clicked" {
                                match id {
                                    1 => cb_menu(TrayAction::ShowWindow),
                                    2 => cb_menu(TrayAction::ToggleCrosshair),
                                    4 => cb_menu(TrayAction::ExitApp),
                                    _ => {}
                                }
                            }
                        }
                    }
                    let errs: Vec<i32> = Vec::new();
                    invocation.return_value(Some(&(errs,).to_variant()));
                }
                "AboutToShow" => {
                    invocation.return_value(Some(&(false,).to_variant()));
                }
                "AboutToShowGroup" => {
                    let empty: Vec<i32> = Vec::new();
                    invocation.return_value(Some(&(empty.clone(), empty).to_variant()));
                }
                _ => {
                    invocation.return_value(None);
                }
            })
            .property(|_, _, _, _, prop| match prop {
                "Version" => 3u32.to_variant(),
                "TextDirection" => "ltr".to_variant(),
                "Status" => "normal".to_variant(),
                "IconThemePath" => Vec::<String>::new().to_variant(),
                _ => "".to_variant(),
            })
            .build()
            .ok()?;

        let well_known = format!(
            "org.kde.StatusNotifierItem-{}-1",
            std::process::id()
        );
        let bus_register = bus.clone();
        let wk_acquire = well_known.clone();
        let owner_id = gio::bus_own_name_on_connection(
            &bus,
            &well_known,
            gio::BusNameOwnerFlags::NONE,
            move |conn, name| {
                register_with_watcher(&conn, name);
            },
            move |_, _| {
                let _ = (&bus_register, &wk_acquire);
            },
        );

        let wk_watch = well_known;
        let bus_watch = bus.clone();
        let watcher_sub = bus.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameOwnerChanged"),
            Some("/org/freedesktop/DBus"),
            Some(SNI_WATCHER_BUS),
            gio::DBusSignalFlags::NONE,
            move |sig| {
                if let Some((_, _, new_owner)) = sig.parameters.get::<(String, String, String)>() {
                    if !new_owner.is_empty() {
                        register_with_watcher(&bus_watch, &wk_watch);
                    }
                }
            },
        );

        Some(Self {
            bus,
            sni_reg: Some(sni_reg),
            menu_reg: Some(menu_reg),
            owner_id: Some(owner_id),
            watcher_sub: Some(watcher_sub),
        })
    }
}

fn register_with_watcher(bus: &gio::DBusConnection, service_name: &str) {
    bus.call(
        Some(SNI_WATCHER_BUS),
        SNI_WATCHER_PATH,
        SNI_WATCHER_IFACE,
        "RegisterStatusNotifierItem",
        Some(&(service_name,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        3000,
        gio::Cancellable::NONE,
        |_| {},
    );
}

impl Drop for TrayIconHandle {
    fn drop(&mut self) {
        drop(self.watcher_sub.take());
        if let Some(oid) = self.owner_id.take() {
            gio::bus_unown_name(oid);
        }
        if let Some(reg) = self.sni_reg.take() {
            let _ = self.bus.unregister_object(reg);
        }
        if let Some(reg) = self.menu_reg.take() {
            let _ = self.bus.unregister_object(reg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_autostart_creates_and_removes_desktop_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let prev = env::var("XDG_CONFIG_HOME").ok();
        env::set_var("XDG_CONFIG_HOME", tmp.path());

        assert!(!is_boot_autostart_enabled());
        sync_boot_autostart(true, Some(Path::new("/usr/local/bin/crosshair-w"))).unwrap();
        assert!(is_boot_autostart_enabled());
        let txt = fs::read_to_string(autostart_desktop_path()).unwrap();
        assert!(txt.contains("Exec=\"/usr/local/bin/crosshair-w\" --boot"));
        assert!(txt.contains("X-GNOME-Autostart-enabled=true"));

        sync_boot_autostart(false, None).unwrap();
        assert!(!is_boot_autostart_enabled());
        assert!(!autostart_desktop_path().exists());

        match prev {
            Some(v) => env::set_var("XDG_CONFIG_HOME", v),
            None => env::remove_var("XDG_CONFIG_HOME"),
        }
    }
}
