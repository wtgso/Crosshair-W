use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;

pub const DEFAULT_TOGGLE_ACCELERATOR: &str = "<Alt><Shift>z";

const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";
const GLOBAL_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const SESSION_IFACE: &str = "org.freedesktop.portal.Session";
const REGISTRY_IFACE: &str = "org.freedesktop.host.portal.Registry";
const DBUS_IFACE: &str = "org.freedesktop.DBus";

const ACTIONS: &[(&str, &str)] = &[
    ("toggle", "Toggle crosshair"),
    ("left", "Move crosshair left"),
    ("up", "Move crosshair up"),
    ("down", "Move crosshair down"),
    ("right", "Move crosshair right"),
];

fn move_trigger(action: &str) -> Option<&'static str> {
    match action {
        "left" => Some("ALT+SHIFT+Left"),
        "up" => Some("ALT+SHIFT+Up"),
        "down" => Some("ALT+SHIFT+Down"),
        "right" => Some("ALT+SHIFT+Right"),
        _ => None,
    }
}

pub fn portal_trigger(accelerator: &str) -> Option<String> {
    let (key, mods) = gtk4::accelerator_parse(accelerator)?;
    let key_name = key.name()?;
    let supported = gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SHIFT_MASK
        | gdk::ModifierType::SUPER_MASK;
    if mods.is_empty()
        || !(mods - supported).is_empty()
        || !gtk4::accelerator_valid(key, mods)
        || key_name.is_empty()
        || !key_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let mut parts = Vec::with_capacity(5);
    for (mask, label) in [
        (gdk::ModifierType::CONTROL_MASK, "CTRL"),
        (gdk::ModifierType::ALT_MASK, "ALT"),
        (gdk::ModifierType::SHIFT_MASK, "SHIFT"),
        (gdk::ModifierType::SUPER_MASK, "LOGO"),
    ] {
        if mods.contains(mask) {
            parts.push(label);
        }
    }
    parts.push(key_name.as_str());
    Some(parts.join("+"))
}

fn random_hex_token() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut bytes);
    } else {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        bytes.copy_from_slice(&now.to_le_bytes());
    }
    let mut out = String::from("crosshair_");
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

thread_local! {
    static NEXT_CLOSED_CB_ID: Cell<u64> = const { Cell::new(1) };
    static CLOSED_CBS: RefCell<BTreeMap<u64, Box<dyn Fn()>>> = const { RefCell::new(BTreeMap::new()) };
}

struct ShortcutState {
    app_id: String,
    bus: Option<gio::DBusConnection>,
    cancel: Option<gio::Cancellable>,
    trigger: Option<String>,
    session: Option<String>,
    subscriptions: Vec<gio::SignalSubscription>,
    closed_handler: Option<glib::SignalHandlerId>,
    closed_cb_id: Option<u64>,
    timeout: Option<glib::SourceId>,
    bindings: BTreeMap<String, String>,
    pressed: BTreeSet<String>,
    identified: bool,
    status: String,
}

#[derive(Clone)]
pub struct ShortcutMonitor {
    state: Rc<RefCell<ShortcutState>>,
    on_action: Rc<dyn Fn(&str)>,
}

impl ShortcutMonitor {
    pub fn new<F: Fn(&str) + 'static>(on_action: F, app_id: &str) -> Self {
        Self {
            state: Rc::new(RefCell::new(ShortcutState {
                app_id: app_id.to_string(),
                bus: None,
                cancel: None,
                trigger: None,
                session: None,
                subscriptions: Vec::new(),
                closed_handler: None,
                closed_cb_id: None,
                timeout: None,
                bindings: BTreeMap::new(),
                pressed: BTreeSet::new(),
                identified: false,
                status: "Global shortcuts are off.".to_string(),
            })),
            on_action: Rc::new(on_action),
        }
    }

    pub fn status(&self) -> String {
        self.state.borrow().status.clone()
    }

    pub fn active_actions(&self) -> BTreeSet<String> {
        self.state
            .borrow()
            .bindings
            .iter()
            .filter(|(_, desc)| !desc.is_empty())
            .map(|(act, _)| act.clone())
            .collect()
    }

    pub fn update(&self, accelerator: &str, parent_window: &str) -> String {
        self.update_with_address(accelerator, parent_window, None)
    }

    pub fn update_with_address(
        &self,
        accelerator: &str,
        parent_window: &str,
        override_address: Option<String>,
    ) -> String {
        let accel = accelerator.trim();
        let trigger = if accel.is_empty() {
            None
        } else {
            portal_trigger(accel)
        };
        if trigger.is_some() && trigger == self.state.borrow().trigger {
            return self.status();
        }
        self.close();
        if accel.is_empty() {
            return self.status();
        }
        let Some(trigger) = trigger else {
            let msg = "Global toggle needs a supported modified shortcut, e.g. <Alt><Shift>z."
                .to_string();
            self.state.borrow_mut().status = msg.clone();
            return msg;
        };
        if ["Left", "Up", "Down", "Right"]
            .iter()
            .any(|d| trigger == format!("ALT+SHIFT+{d}"))
        {
            let msg = "The global toggle conflicts with a move shortcut.".to_string();
            self.state.borrow_mut().status = msg.clone();
            return msg;
        }

        let address = match override_address {
            Some(a) => a,
            None => match gio::dbus_address_get_for_bus_sync(
                gio::BusType::Session,
                gio::Cancellable::NONE,
            ) {
                Ok(a) => a.to_string(),
                Err(_) => {
                    self.fail("No desktop session bus is available");
                    return self.status();
                }
            },
        };

        let cancel = gio::Cancellable::new();
        let this_timeout = self.clone();
        let timeout_id = glib::timeout_add_seconds_local_once(120, move || {
            this_timeout.state.borrow_mut().timeout = None;
            this_timeout.fail("Desktop shortcut setup timed out");
        });

        {
            let mut st = self.state.borrow_mut();
            st.trigger = Some(trigger);
            st.cancel = Some(cancel.clone());
            st.timeout = Some(timeout_id);
            st.status = "Waiting for desktop shortcut setup.".to_string();
        }

        let flags = gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION;
        let this = self.clone();
        let cancel_expect = cancel.clone();
        let parent_win = parent_window.to_string();

        gio::DBusConnection::for_address(
            &address,
            flags,
            None::<&gio::DBusAuthObserver>,
            Some(&cancel),
            move |res| {
                let current_same = this
                    .state
                    .borrow()
                    .cancel
                    .as_ref()
                    .is_some_and(|c| c == &cancel_expect);
                match res {
                    Ok(bus) => {
                        if !current_same {
                            bus.close(
                                gio::Cancellable::NONE,
                                |_: Result<(), glib::Error>| {},
                            );
                            return;
                        }
                        this.on_connected(bus, &parent_win);
                    }
                    Err(_) => {
                        if current_same {
                            this.fail("Could not connect to the desktop session bus");
                        }
                    }
                }
            },
        );

        self.status()
    }

    fn on_connected(&self, bus: gio::DBusConnection, parent_window: &str) {
        let cb_id = NEXT_CLOSED_CB_ID.with(|c| {
            let id = c.get();
            c.set(id + 1);
            id
        });
        let this_closed = self.clone();
        let bus_expect = bus.clone();
        CLOSED_CBS.with(|m| {
            m.borrow_mut().insert(
                cb_id,
                Box::new(move || {
                    if this_closed
                        .state
                        .borrow()
                        .bus
                        .as_ref()
                        .is_some_and(|cur| cur == &bus_expect)
                    {
                        this_closed.fail("The desktop session bus disconnected");
                    }
                }),
            );
        });
        let main_ctx = glib::MainContext::default();
        let closed_id = bus.connect_closed(move |_, _, _| {
            main_ctx.invoke(move || {
                let f_opt = CLOSED_CBS.with(|m| m.borrow_mut().remove(&cb_id));
                if let Some(f) = f_opt {
                    f();
                }
            });
        });

        let this_owner = self.clone();
        let owner_sub = bus.subscribe_to_signal(
            Some(DBUS_IFACE),
            Some(DBUS_IFACE),
            Some("NameOwnerChanged"),
            Some("/org/freedesktop/DBus"),
            Some(PORTAL_BUS),
            gio::DBusSignalFlags::NONE,
            move |sig| {
                if let Some((_, old_owner, new_owner)) =
                    sig.parameters.get::<(String, String, String)>()
                {
                    if !old_owner.is_empty() && old_owner != new_owner {
                        this_owner.fail("The desktop shortcut portal disconnected");
                    }
                }
            },
        );

        let app_id = {
            let mut st = self.state.borrow_mut();
            st.bus = Some(bus.clone());
            st.closed_handler = Some(closed_id);
            st.closed_cb_id = Some(cb_id);
            st.subscriptions.push(owner_sub);
            st.app_id.clone()
        };

        let parent_win = parent_window.to_string();
        if !app_id.is_empty() {
            let empty_dict: BTreeMap<String, glib::Variant> = BTreeMap::new();
            let args = (app_id, empty_dict).to_variant();
            let this_reg = self.clone();
            self.dbus_call(REGISTRY_IFACE, "Register", &args, "()", move |reply| {
                this_reg.create_session(reply.is_some(), &parent_win);
            });
        } else {
            self.create_session(false, &parent_win);
        }
    }

    fn dbus_call<F>(
        &self,
        interface: &str,
        method: &str,
        args: &glib::Variant,
        reply_type: &str,
        callback: F,
    ) where
        F: FnOnce(Option<glib::Variant>) + 'static,
    {
        let (bus, cancel) = {
            let st = self.state.borrow();
            let Some(b) = st.bus.clone() else { return };
            (b, st.cancel.clone())
        };
        let bus_expect = bus.clone();
        let this = self.clone();
        let vtype = glib::VariantTy::new(reply_type).ok();
        bus.call(
            Some(PORTAL_BUS),
            DESKTOP_PATH,
            interface,
            method,
            Some(args),
            vtype,
            gio::DBusCallFlags::NONE,
            10_000,
            cancel.as_ref(),
            move |res| {
                if !this
                    .state
                    .borrow()
                    .bus
                    .as_ref()
                    .is_some_and(|cur| cur == &bus_expect)
                {
                    return;
                }
                callback(res.ok());
            },
        );
    }

    fn portal_request<F>(
        &self,
        method: &str,
        build_args: impl FnOnce(BTreeMap<String, glib::Variant>) -> glib::Variant,
        mut options: BTreeMap<String, glib::Variant>,
        callback: F,
    ) where
        F: FnOnce(BTreeMap<String, glib::Variant>) + 'static,
    {
        let Some(bus) = self.state.borrow().bus.clone() else {
            return;
        };
        let Some(unique) = bus.unique_name() else {
            self.fail("Could not determine D-Bus unique name");
            return;
        };
        let token = random_hex_token();
        options.insert("handle_token".to_string(), token.to_variant());
        let sender = unique.as_str().trim_start_matches(':').replace('.', "_");
        let handle = format!("{DESKTOP_PATH}/request/{sender}/{token}");

        let responded = Rc::new(RefCell::new(false));
        let responded_sig = Rc::clone(&responded);
        let callback_cell = Rc::new(RefCell::new(Some(callback)));
        let this_sig = self.clone();

        let sub_id = bus.subscribe_to_signal(
            Some(PORTAL_BUS),
            Some(REQUEST_IFACE),
            Some("Response"),
            Some(&handle),
            None,
            gio::DBusSignalFlags::NONE,
            move |sig| {
                if *responded_sig.borrow() {
                    return;
                }
                if sig.parameters.type_().as_str() != "(ua{sv})" {
                    return;
                }
                *responded_sig.borrow_mut() = true;
                let code: u32 = sig.parameters.child_value(0).get().unwrap_or(2);
                if code == 0 {
                    let results: BTreeMap<String, glib::Variant> =
                        sig.parameters.child_value(1).get().unwrap_or_default();
                    if let Some(cb) = callback_cell.borrow_mut().take() {
                        cb(results);
                    }
                } else if code == 1 {
                    this_sig.fail("Desktop shortcut setup was cancelled");
                } else {
                    this_sig.fail("The desktop did not grant global shortcuts");
                }
            },
        );
        self.state.borrow_mut().subscriptions.push(sub_id);

        let args = build_args(options);
        let this_rep = self.clone();
        let responded_rep = Rc::clone(&responded);
        let expected_handle = handle;
        self.dbus_call(GLOBAL_IFACE, method, &args, "(o)", move |reply| {
            if *responded_rep.borrow() {
                return;
            }
            let ok = reply
                .and_then(|v| v.child_value(0).str().map(|s| s == expected_handle))
                .unwrap_or(false);
            if !ok {
                this_rep.fail("The desktop does not provide a usable GlobalShortcuts portal");
            }
        });
    }

    fn create_session(&self, identified: bool, parent_window: &str) {
        self.state.borrow_mut().identified = identified;
        let mut opts = BTreeMap::new();
        opts.insert(
            "session_handle_token".to_string(),
            random_hex_token().to_variant(),
        );
        let this = self.clone();
        let parent_win = parent_window.to_string();
        self.portal_request(
            "CreateSession",
            |options| (options,).to_variant(),
            opts,
            move |results| {
                this.bind_shortcuts(results, &parent_win);
            },
        );
    }

    fn bind_shortcuts(&self, results: BTreeMap<String, glib::Variant>, parent_window: &str) {
        let Some(session_var) = results.get("session_handle") else {
            self.fail("The desktop shortcut portal returned an invalid session");
            return;
        };
        let Some(session) = session_var.get::<String>() else {
            self.fail("The desktop shortcut portal returned an invalid session");
            return;
        };
        if !glib::Variant::is_object_path(&session) {
            self.fail("The desktop shortcut portal returned an invalid session");
            return;
        }

        let (bus, trigger) = {
            let mut st = self.state.borrow_mut();
            st.session = Some(session.clone());
            let Some(b) = st.bus.clone() else { return };
            let Some(t) = st.trigger.clone() else { return };
            (b, t)
        };

        let this_closed = self.clone();
        let sess_expect = session.clone();
        let sub_closed = bus.subscribe_to_signal(
            Some(PORTAL_BUS),
            Some(SESSION_IFACE),
            Some("Closed"),
            Some(&session),
            None,
            gio::DBusSignalFlags::NONE,
            move |_| {
                if this_closed.state.borrow().session.as_deref() == Some(sess_expect.as_str()) {
                    this_closed.fail("The desktop closed the global shortcut session");
                }
            },
        );

        let this_sig = self.clone();
        let sub_global = bus.subscribe_to_signal(
            Some(PORTAL_BUS),
            Some(GLOBAL_IFACE),
            None,
            Some(DESKTOP_PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |sig| {
                this_sig.on_shortcut_signal(&sig.signal_name, &sig.parameters);
            },
        );

        {
            let mut st = self.state.borrow_mut();
            st.subscriptions.push(sub_closed);
            st.subscriptions.push(sub_global);
        }

        let mut shortcut_items: Vec<(String, BTreeMap<String, glib::Variant>)> = Vec::new();
        for &(action, desc) in ACTIONS {
            let mut meta = BTreeMap::new();
            meta.insert("description".to_string(), desc.to_variant());
            let pref = if action == "toggle" {
                trigger.as_str()
            } else {
                move_trigger(action).unwrap_or("")
            };
            meta.insert("preferred_trigger".to_string(), pref.to_variant());
            shortcut_items.push((action.to_string(), meta));
        }

        let Ok(session_path) = glib::variant::ObjectPath::try_from(session) else {
            self.fail("The desktop shortcut portal returned an invalid session");
            return;
        };
        let parent = parent_window.to_string();
        let this_bound = self.clone();
        self.portal_request(
            "BindShortcuts",
            move |options| (session_path, shortcut_items, parent, options).to_variant(),
            BTreeMap::new(),
            move |res| {
                this_bound.on_bound(res);
            },
        );
    }

    fn on_bound(&self, results: BTreeMap<String, glib::Variant>) {
        let Some(shortcuts_var) = results.get("shortcuts") else {
            self.fail("The desktop shortcut portal returned no binding information");
            return;
        };
        let Some(shortcuts) =
            shortcuts_var.get::<Vec<(String, BTreeMap<String, glib::Variant>)>>()
        else {
            self.fail("The desktop shortcut portal returned no binding information");
            return;
        };
        if let Some(tid) = self.state.borrow_mut().timeout.take() {
            tid.remove();
        }
        self.set_bindings(shortcuts);
    }

    fn set_bindings(&self, shortcuts: Vec<(String, BTreeMap<String, glib::Variant>)>) {
        let mut st = self.state.borrow_mut();
        let mut bindings = BTreeMap::new();
        for (action, info) in shortcuts {
            if ACTIONS.iter().any(|(a, _)| *a == action) {
                let desc = info
                    .get("trigger_description")
                    .and_then(|v| v.get::<String>())
                    .unwrap_or_default();
                bindings.insert(action, desc);
            }
        }
        st.pressed.retain(|a| bindings.contains_key(a));
        st.bindings = bindings;

        let active: BTreeSet<String> = st
            .bindings
            .iter()
            .filter(|(_, d)| !d.is_empty())
            .map(|(k, _)| k.clone())
            .collect();
        let desktop = env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let is_hyprland = desktop.split(':').any(|p| p == "hyprland");

        let mut status = if active.is_empty() && !st.bindings.is_empty() && is_hyprland {
            let ident = if st.identified {
                format!("{}:", st.app_id)
            } else {
                ":".to_string()
            };
            format!("Hyprland needs compositor binds for {ident}toggle and the four move actions.")
        } else if !active.is_empty() {
            let names: Vec<String> = ACTIONS
                .iter()
                .filter(|(a, _)| active.contains(*a))
                .map(|(a, _)| format!("{a}: {}", st.bindings[*a]))
                .collect();
            let mut s = format!("Global shortcuts assigned ({}).", names.join(", "));
            if active.len() != ACTIONS.len() {
                s.push_str(" Unassigned actions can use focused shortcuts.");
            }
            s
        } else {
            "No global shortcuts assigned. Use focused shortcuts or desktop settings.".to_string()
        };
        if !st.identified {
            status.push_str(" The desktop could not confirm the application identity.");
        }
        st.status = status;
    }

    fn on_shortcut_signal(&self, signal: &str, params: &glib::Variant) {
        if self.state.borrow().timeout.is_some() {
            return;
        }
        if signal == "ShortcutsChanged" && params.type_().as_str() == "(oa{sv})" {
            return;
        }
        if signal == "ShortcutsChanged" && params.type_().as_str() == "(oa(sa{sv}))" {
            let sess = params.child_value(0).str().unwrap_or_default().to_string();
            if self.state.borrow().session.as_deref() == Some(sess.as_str()) {
                if let Some(list) = params
                    .child_value(1)
                    .get::<Vec<(String, BTreeMap<String, glib::Variant>)>>()
                {
                    self.set_bindings(list);
                }
            }
        } else if matches!(signal, "Activated" | "Deactivated")
            && params.type_().as_str() == "(osta{sv})"
        {
            let sess = params.child_value(0).str().unwrap_or_default().to_string();
            let action = params.child_value(1).str().unwrap_or_default().to_string();
            let mut fire = false;
            {
                let mut st = self.state.borrow_mut();
                if st.session.as_deref() == Some(sess.as_str()) && st.bindings.contains_key(&action)
                {
                    if signal == "Deactivated" {
                        st.pressed.remove(&action);
                    } else if st.pressed.insert(action.clone()) {
                        fire = true;
                    }
                }
            }
            if fire {
                (self.on_action)(&action);
            }
        }
    }

    fn fail(&self, reason: &str) {
        self.close();
        self.state.borrow_mut().status =
            format!("{reason}. Use focused or desktop-configured shortcuts.");
    }

    pub fn close(&self) {
        let (timeout, cancel, bus, subs, closed_handler, closed_cb_id) = {
            let mut st = self.state.borrow_mut();
            st.session = None;
            st.trigger = None;
            st.bindings.clear();
            st.pressed.clear();
            st.status = "Global shortcuts are off.".to_string();
            (
                st.timeout.take(),
                st.cancel.take(),
                st.bus.take(),
                std::mem::take(&mut st.subscriptions),
                st.closed_handler.take(),
                st.closed_cb_id.take(),
            )
        };
        if let Some(cid) = closed_cb_id {
            CLOSED_CBS.with(|m| {
                m.borrow_mut().remove(&cid);
            });
        }
        if let Some(tid) = timeout {
            tid.remove();
        }
        if let Some(c) = cancel {
            c.cancel();
        }
        if let Some(b) = bus {
            drop(subs);
            if let Some(hid) = closed_handler {
                b.disconnect(hid);
            }
            if !b.is_closed() {
                b.close(gio::Cancellable::NONE, |_: Result<(), glib::Error>| {});
            }
        }
    }
}

// --- Read-only Linux evdev PointerMonitor ------------------------------------

const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;

fn kernel_word_bits() -> usize {
    std::mem::size_of::<usize>() * 8
}

fn parse_capability_mask(text: &str) -> Option<u128> {
    // Only need bits around 0x110..0x2FF -> check per word from right (LSB) to left!
    None.or_else(|| {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            return None;
        }
        Some(0)
    })
}

fn check_mouse_key_caps(text: &str) -> bool {
    let word_bits = kernel_word_bits();
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    let mut saw_left = false;
    let mut saw_right = false;
    for (i, word_str) in words.iter().rev().enumerate() {
        let Ok(mut val) = u128::from_str_radix(word_str, 16) else {
            return false;
        };
        let base_bit = i * word_bits;
        while val != 0 {
            let tz = val.trailing_zeros() as usize;
            let bit = base_bit + tz;
            if bit == BTN_LEFT as usize {
                saw_left = true;
            } else if bit == BTN_RIGHT as usize {
                saw_right = true;
            } else if !(0x110..0x118).contains(&bit) {
                return false;
            }
            val &= val - 1;
        }
    }
    let _ = parse_capability_mask;
    saw_left && saw_right
}

pub fn mouse_nodes_in(sys_input: &Path, dev_input: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut names = BTreeSet::new();
    if let Ok(entries) = fs::read_dir(sys_input) {
        for entry in entries.flatten() {
            let fname = entry.file_name();
            let s = fname.to_string_lossy();
            if s.starts_with("mouse") && s[5..].bytes().all(|b| b.is_ascii_digit()) && s.len() > 5 {
                let dev_dir = entry.path().join("device");
                if let Ok(sub) = fs::read_dir(dev_dir) {
                    for ev in sub.flatten() {
                        let ev_name = ev.file_name().to_string_lossy().to_string();
                        if ev_name.starts_with("event")
                            && ev_name.len() > 5
                            && ev_name[5..].bytes().all(|b| b.is_ascii_digit())
                        {
                            names.insert(ev_name);
                        }
                    }
                }
            }
        }
    }
    for sub in ["by-id", "by-path"] {
        if let Ok(entries) = fs::read_dir(dev_input.join(sub)) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with("-event-mouse")
                {
                    if let Ok(target) = fs::canonicalize(entry.path()) {
                        if let Some(n) = target.file_name() {
                            names.insert(n.to_string_lossy().to_string());
                        }
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    for name in names {
        if !name.starts_with("event")
            || name.len() <= 5
            || !name[5..].bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let Ok(event_sys) = fs::canonicalize(sys_input.join(&name)) else {
            continue;
        };
        let Some(parent) = event_sys.parent() else {
            continue;
        };
        let caps = parent.join("capabilities");
        let Ok(rel_txt) = fs::read_to_string(caps.join("rel")) else {
            continue;
        };
        let Ok(rel_val) = u64::from_str_radix(rel_txt.trim(), 16) else {
            continue;
        };
        if rel_val & 3 != 3 {
            continue;
        }
        let Ok(key_txt) = fs::read_to_string(caps.join("key")) else {
            continue;
        };
        if check_mouse_key_caps(&key_txt) {
            out.push((dev_input.join(&name), event_sys));
        }
    }
    out
}

fn eviocgkey_request(len: usize) -> libc::c_ulong {
    let dir_read: libc::c_ulong = 2;
    let shift: libc::c_ulong = 30;
    (dir_read << shift) | ((len as libc::c_ulong) << 16) | 0x4518
}

fn read_evdev_buttons(fd: i32) -> u8 {
    let word_bytes = std::mem::size_of::<libc::c_ulong>();
    let state_bytes = ((BTN_RIGHT as usize) / (8 * word_bytes) + 1) * word_bytes;
    let mut state = vec![0u8; state_bytes];
    let rc = unsafe { libc::ioctl(fd, eviocgkey_request(state_bytes), state.as_mut_ptr()) };
    if rc < 0 {
        return 0;
    }
    let last_word = &state[state_bytes - word_bytes..];
    let mut arr = [0u8; 8];
    let copy_len = word_bytes.min(8);
    arr[..copy_len].copy_from_slice(&last_word[..copy_len]);
    let word = u64::from_ne_bytes(arr);
    let shift = (BTN_LEFT as usize) % (8 * word_bytes);
    ((word >> shift) & 3) as u8
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InputEvent {
    tv_sec: libc::time_t,
    tv_usec: libc::suseconds_t,
    type_: u16,
    code: u16,
    value: i32,
}

struct OpenMouse {
    event_sys: PathBuf,
    file: File,
    held: u8,
    dropped: bool,
}

pub struct PointerMonitor {
    status: Arc<Mutex<String>>,
    stop_flag: Option<Arc<AtomicBool>>,
    wake_write_fd: Option<i32>,
    worker: Option<JoinHandle<()>>,
    on_change: Arc<dyn Fn(u8, bool) + Send + Sync>,
}

impl PointerMonitor {
    pub fn new<F>(on_change: F) -> Self
    where
        F: Fn(u8, bool) + Send + Sync + 'static,
    {
        Self {
            status: Arc::new(Mutex::new(
                "Global mouse button monitoring is off.".to_string(),
            )),
            stop_flag: None,
            wake_write_fd: None,
            worker: None,
            on_change: Arc::new(on_change),
        }
    }

    pub fn status(&self) -> String {
        self.status.lock().unwrap().clone()
    }

    pub fn update(&mut self, enabled: bool) -> String {
        if enabled && self.worker.is_none() {
            let mut pipe_fds = [0i32; 2];
            if unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) }
                != 0
            {
                return self.status();
            }
            let read_fd = pipe_fds[0];
            let write_fd = pipe_fds[1];
            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_worker = Arc::clone(&stop_flag);
            let status_worker = Arc::clone(&self.status);
            let cb_worker = Arc::clone(&self.on_change);

            let (init_tx, init_rx) = std::sync::mpsc::channel();
            let handle = thread::spawn(move || {
                Self::run_loop(read_fd, stop_worker, status_worker, cb_worker, init_tx);
                unsafe {
                    libc::close(read_fd);
                }
            });
            let _ = init_rx.recv_timeout(Duration::from_millis(500));
            self.stop_flag = Some(stop_flag);
            self.wake_write_fd = Some(write_fd);
            self.worker = Some(handle);
        } else if !enabled {
            self.close();
        }
        self.status()
    }

    pub fn close(&mut self) {
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(wfd) = self.wake_write_fd.take() {
            let b = [1u8];
            unsafe {
                let _ = libc::write(wfd, b.as_ptr() as *const libc::c_void, 1);
                libc::close(wfd);
            }
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        *self.status.lock().unwrap() = "Global mouse button monitoring is off.".to_string();
    }

    fn run_loop(
        wake_fd: i32,
        stop: Arc<AtomicBool>,
        status: Arc<Mutex<String>>,
        on_change: Arc<dyn Fn(u8, bool) + Send + Sync>,
        init_tx: std::sync::mpsc::Sender<()>,
    ) {
        let sys_input = Path::new("/sys/class/input");
        let dev_input = Path::new("/dev/input");
        let mut mice: BTreeMap<PathBuf, OpenMouse> = BTreeMap::new();
        let mut global_held: u8 = 0;

        let publish = |mice: &BTreeMap<PathBuf, OpenMouse>, global_held: &mut u8| {
            for (bit, btn) in [(1u8, 1u8), (2u8, 3u8)] {
                let pressed = mice.values().any(|m| (m.held & bit) != 0);
                if pressed != ((*global_held & bit) != 0) {
                    *global_held ^= bit;
                    on_change(btn, pressed);
                }
            }
        };

        let scan = |mice: &mut BTreeMap<PathBuf, OpenMouse>, global_held: &mut u8| {
            let candidates: BTreeMap<PathBuf, PathBuf> =
                mouse_nodes_in(sys_input, dev_input).into_iter().collect();
            let mut denied = false;
            mice.retain(|node, mouse| {
                candidates.get(node) == Some(&mouse.event_sys)
                    && unsafe {
                        use std::os::unix::ffi::OsStrExt;
                        let mut cpath = node.as_os_str().as_bytes().to_vec();
                        cpath.push(0);
                        libc::access(cpath.as_ptr() as *const libc::c_char, libc::R_OK) == 0
                    }
            });

            for (node, event_sys) in candidates {
                if mice.contains_key(&node) {
                    continue;
                }
                let Ok(dev_txt) = fs::read_to_string(event_sys.join("dev")) else {
                    continue;
                };
                let Some((maj_s, min_s)) = dev_txt.trim().split_once(':') else {
                    continue;
                };
                let (Ok(maj), Ok(min)) = (maj_s.parse::<u32>(), min_s.parse::<u32>()) else {
                    continue;
                };
                let expected_rdev = libc::makedev(maj, min);
                let file = match OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                    .open(&node)
                {
                    Ok(f) => f,
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                        denied = true;
                        continue;
                    }
                    Err(_) => continue,
                };
                let Ok(meta) = file.metadata() else {
                    continue;
                };
                let Some(fname) = node.file_name() else {
                    continue;
                };
                let same_sys = fs::canonicalize(sys_input.join(fname))
                    .map(|p| p == event_sys)
                    .unwrap_or(false);
                if !meta.file_type().is_char_device() || meta.rdev() != expected_rdev || !same_sys {
                    continue;
                }
                let held = read_evdev_buttons(file.as_raw_fd());
                mice.insert(
                    node,
                    OpenMouse {
                        event_sys,
                        file,
                        held,
                        dropped: false,
                    },
                );
            }

            let msg = if !mice.is_empty() {
                let mut s = "Global mouse buttons are active (read-only evdev).".to_string();
                if denied {
                    s.push_str(" Some mouse devices are not readable.");
                }
                s
            } else if denied {
                "No pointer-only mouse is readable with current permissions. Mouse effects are off."
                    .to_string()
            } else {
                "No supported pointer-only evdev mouse found. Mouse effects are off.".to_string()
            };
            *status.lock().unwrap() = msg;
            publish(mice, global_held);
        };

        scan(&mut mice, &mut global_held);
        let _ = init_tx.send(());
        let mut next_scan = Instant::now() + Duration::from_secs(2);
        let ev_size = std::mem::size_of::<InputEvent>();

        while !stop.load(Ordering::SeqCst) {
            let now = Instant::now();
            if now >= next_scan {
                scan(&mut mice, &mut global_held);
                next_scan = Instant::now() + Duration::from_secs(2);
            }
            let timeout_ms = next_scan
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(2000) as i32;

            let keys: Vec<PathBuf> = mice.keys().cloned().collect();
            let mut pollfds = Vec::with_capacity(1 + keys.len());
            pollfds.push(libc::pollfd {
                fd: wake_fd,
                events: libc::POLLIN,
                revents: 0,
            });
            for k in &keys {
                pollfds.push(libc::pollfd {
                    fd: mice[k].file.as_raw_fd(),
                    events: libc::POLLIN | libc::POLLERR | libc::POLLHUP,
                    revents: 0,
                });
            }

            let rc =
                unsafe { libc::poll(pollfds.as_mut_ptr(), pollfds.len() as libc::nfds_t, timeout_ms) };
            if rc <= 0 || stop.load(Ordering::SeqCst) {
                continue;
            }
            if pollfds[0].revents != 0 {
                break;
            }

            for (idx, node) in keys.iter().enumerate() {
                let revents = pollfds[idx + 1].revents;
                if revents == 0 {
                    continue;
                }
                if (revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0 {
                    mice.remove(node);
                    publish(&mice, &mut global_held);
                    continue;
                }
                let mut events = [InputEvent {
                    tv_sec: 0,
                    tv_usec: 0,
                    type_: 0,
                    code: 0,
                    value: 0,
                }; 64];
                let fd = mice[node].file.as_raw_fd();
                let n = unsafe {
                    libc::read(
                        fd,
                        events.as_mut_ptr() as *mut libc::c_void,
                        events.len() * ev_size,
                    )
                };
                if n < 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::WouldBlock {
                        continue;
                    }
                    mice.remove(node);
                    publish(&mice, &mut global_held);
                    continue;
                }
                let n = n as usize;
                if n == 0 || n % ev_size != 0 {
                    mice.remove(node);
                    publish(&mice, &mut global_held);
                    continue;
                }

                let count = n / ev_size;
                for ev in &events[..count] {
                    let Some(mouse) = mice.get_mut(node) else {
                        break;
                    };
                    if ev.type_ == 0 && ev.code == 3 {
                        mouse.dropped = true;
                        continue;
                    }
                    if mouse.dropped {
                        if ev.type_ != 0 || ev.code != 0 {
                            continue;
                        }
                        mouse.dropped = false;
                        mouse.held = read_evdev_buttons(fd);
                    } else if ev.type_ == 1
                        && (ev.code == BTN_LEFT || ev.code == BTN_RIGHT)
                        && (ev.value == 0 || ev.value == 1)
                    {
                        let bit = 1u8 << (ev.code - BTN_LEFT);
                        if ev.value == 1 {
                            mouse.held |= bit;
                        } else {
                            mouse.held &= !bit;
                        }
                    } else {
                        continue;
                    }
                    publish(&mice, &mut global_held);
                }
            }
        }

        mice.clear();
        publish(&mice, &mut global_held);
    }
}

impl Drop for PointerMonitor {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn classification_excludes_mixed_keyboard_pointer_devices() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let dev = root.join("dev");
        fs::create_dir_all(&dev).unwrap();
        let word_bits = kernel_word_bits();
        let word_mask = if word_bits == 64 {
            u64::MAX as u128
        } else {
            (1u128 << word_bits) - 1
        };

        // index 0: pure mouse (BTN_LEFT | BTN_RIGHT)
        // index 1: keyboard key bit 30
        // index 2: gamepad bit 0x210
        let extras: &[usize] = &[0, 30, 0x210];
        for (idx, &extra_bit) in extras.iter().enumerate() {
            let device = root.join(format!("input{idx}"));
            let event = device.join(format!("event{idx}"));
            fs::create_dir_all(&event).unwrap();
            symlink(&event, root.join(format!("event{idx}"))).unwrap();
            let mouse = root.join(format!("mouse{idx}"));
            fs::create_dir_all(&mouse).unwrap();
            symlink(&device, mouse.join("device")).unwrap();
            let caps = device.join("capabilities");
            fs::create_dir_all(&caps).unwrap();
            fs::write(caps.join("rel"), "3\n").unwrap();

            let max_bit = extra_bit.max(BTN_RIGHT as usize);
            let num_words = max_bit / word_bits + 1;
            let mut words = Vec::new();
            for w in (0..num_words).rev() {
                let mut val: u128 = 0;
                for b in [BTN_LEFT as usize, BTN_RIGHT as usize, extra_bit] {
                    if b != 0 && b / word_bits == w {
                        val |= 1u128 << (b % word_bits);
                    }
                }
                val &= word_mask;
                words.push(format!("{val:x}"));
            }
            fs::write(caps.join("key"), words.join(" ") + "\n").unwrap();
        }

        let found = mouse_nodes_in(root, &dev);
        assert_eq!(
            found,
            vec![(
                dev.join("event0"),
                fs::canonicalize(root.join("input0/event0")).unwrap()
            )]
        );
    }
}
