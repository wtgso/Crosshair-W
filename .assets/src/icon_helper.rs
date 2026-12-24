use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use gdk_pixbuf::PixbufLoader;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;

pub const APP_NAME: &str = "Crosshair W";
pub const APP_ID: &str = "io.github.crosshair_w";
pub const ICON_NAME: &str = "crosshair-w";
pub const DESKTOP_FILENAME: &str = "io.github.crosshair_w.desktop";
pub const APP_ICON_SVG: &[u8] = include_bytes!("../crosshair-w.svg");

pub fn render_icon_pixbuf(size: i32) -> Option<gdk_pixbuf::Pixbuf> {
    let loader = PixbufLoader::new();
    loader.set_size(size, size);
    loader.write(APP_ICON_SVG).ok()?;
    loader.close().ok()?;
    let pixbuf = loader.pixbuf()?;
    if pixbuf.width() != size || pixbuf.height() != size {
        pixbuf.scale_simple(size, size, gdk_pixbuf::InterpType::Bilinear)
    } else {
        Some(pixbuf)
    }
}

fn pixbuf_to_memory_texture(pixbuf: &gdk_pixbuf::Pixbuf) -> gdk::MemoryTexture {
    let width = pixbuf.width();
    let height = pixbuf.height();
    let n_channels = pixbuf.n_channels() as usize;
    let rowstride = pixbuf.rowstride() as usize;
    let has_alpha = pixbuf.has_alpha();
    let pixels = unsafe { pixbuf.pixels() };

    let out_stride = (width as usize) * 4;
    let mut rgba = vec![0u8; out_stride * (height as usize)];
    for y in 0..(height as usize) {
        let src_row = &pixels[y * rowstride..];
        let dst_row = &mut rgba[y * out_stride..(y + 1) * out_stride];
        for x in 0..(width as usize) {
            let s = x * n_channels;
            let d = x * 4;
            dst_row[d] = src_row[s];
            dst_row[d + 1] = src_row[s + 1];
            dst_row[d + 2] = src_row[s + 2];
            dst_row[d + 3] = if has_alpha { src_row[s + 3] } else { 255 };
        }
    }

    let bytes = glib::Bytes::from_owned(rgba);
    gdk::MemoryTexture::new(
        width,
        height,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        out_stride,
    )
}

pub fn app_icon_textures() -> Vec<gdk::Texture> {
    thread_local! {
        static CACHE: OnceLock<Vec<gdk::Texture>> = const { OnceLock::new() };
    }
    CACHE.with(|cell| {
        cell.get_or_init(|| {
            [16, 24, 32, 48, 64, 128, 256]
                .into_iter()
                .filter_map(render_icon_pixbuf)
                .map(|pb| pixbuf_to_memory_texture(&pb).upcast::<gdk::Texture>())
                .collect()
        })
        .clone()
    })
}

pub fn register_icon_theme_paths(display: &gdk::Display) {
    let theme = gtk4::IconTheme::for_display(display);
    let mut candidates = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.to_path_buf());
            candidates.push(dir.join(".assets"));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.to_path_buf());
                candidates.push(parent.join(".assets"));
                if let Some(grand) = parent.parent() {
                    candidates.push(grand.to_path_buf());
                    candidates.push(grand.join(".assets"));
                }
            }
        }
    }
    candidates.push(PathBuf::from(".assets"));

    let existing: Vec<PathBuf> = theme.search_path();
    for dir in candidates {
        if dir.is_dir() {
            if let Ok(canon) = dir.canonicalize() {
                if !existing.contains(&canon) {
                    theme.add_search_path(&canon);
                }
            }
        }
    }
}

pub fn push_toplevel_icons(window: &impl IsA<gtk4::Window>) {
    let win: &gtk4::Window = window.as_ref();
    if let Some(surface) = win.surface() {
        if let Ok(toplevel) = surface.downcast::<gdk::Toplevel>() {
            let textures = app_icon_textures();
            if !textures.is_empty() {
                toplevel.set_icon_list(&textures);
            }
        }
    }
}

pub fn apply_window_icon(window: &impl IsA<gtk4::Window>) {
    let win: &gtk4::Window = window.as_ref();
    register_icon_theme_paths(&gtk4::prelude::WidgetExt::display(win));
    // Deliberately keep GtkWindow:icon-name unset so gtk_window_update_icon()
    // never overwrites our raw GdkTexture pixel buffers on CSS or scale reloads!
    win.set_icon_name(None);

    push_toplevel_icons(win);
    win.connect_realize(|w| {
        push_toplevel_icons(w);
    });
    win.connect_map(|w| {
        push_toplevel_icons(w);
        let weak = w.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(w) = weak.upgrade() {
                push_toplevel_icons(&w);
            }
        });
    });
    win.connect_scale_factor_notify(|w| {
        push_toplevel_icons(w);
    });
    win.connect_is_active_notify(|w| {
        push_toplevel_icons(w);
    });
}

fn user_data_home() -> Option<PathBuf> {
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        let p = Path::new(&xdg);
        if p.is_absolute() {
            return Some(p.to_path_buf());
        }
    }
    env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".local/share"))
}

/// Ensures that on live Wayland desktops (KDE Plasma / GNOME / Hyprland), the XDG icon
/// and desktop app-id entry are installed and indexed BEFORE opening the Wayland connection,
/// so the compositor and panel task manager always display the real Crosshair W icon.
pub fn ensure_desktop_icon_registered() {
    if env::var("WAYLAND_DISPLAY").unwrap_or_default().is_empty() {
        return;
    }
    let Some(data_home) = user_data_home() else {
        return;
    };

    let mut updated_cache = false;
    let scalable_dir = data_home.join("icons/hicolor/scalable/apps");
    let svg_dest = scalable_dir.join("crosshair-w.svg");
    if fs::read(&svg_dest).ok().as_deref() != Some(APP_ICON_SVG) {
        let _ = fs::create_dir_all(&scalable_dir);
        if fs::write(&svg_dest, APP_ICON_SVG).is_ok() {
            updated_cache = true;
        }
    }

    let png_256_path = data_home.join("icons/hicolor/256x256/apps/crosshair-w.png");
    for sz in [48, 128, 256] {
        let png_dir = data_home.join(format!("icons/hicolor/{sz}x{sz}/apps"));
        let png_dest = png_dir.join("crosshair-w.png");
        if updated_cache || !png_dest.is_file() {
            if let Some(pb) = render_icon_pixbuf(sz) {
                let _ = fs::create_dir_all(&png_dir);
                if pb.savev(&png_dest, "png", &[]).is_ok() {
                    updated_cache = true;
                }
            }
        }
    }

    let apps_dir = data_home.join("applications");
    // Remove older desktop entry filenames so desktops only index one canonical entry.
    for old_name in [
        "io.github.crosshair-w.settings.desktop",
        "crosshair-w.desktop",
    ] {
        let old_p = apps_dir.join(old_name);
        if old_p.exists() && fs::remove_file(&old_p).is_ok() {
            updated_cache = true;
        }
    }

    let desktop_dest = apps_dir.join(DESKTOP_FILENAME);
    let exe = env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(String::from))
        .unwrap_or_else(|| "crosshair-w".to_string());
    let escaped_exec = exe.replace('\\', "\\\\").replace('"', "\\\"");
    let icon_val = if png_256_path.is_file() {
        png_256_path.to_string_lossy().to_string()
    } else {
        ICON_NAME.to_string()
    };
    let content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Crosshair W\n\
         Comment=Configure a click-through Wayland crosshair overlay for gaming\n\
         Exec=\"{escaped_exec}\"\n\
         Icon={icon_val}\n\
         Terminal=false\n\
         Categories=Game;Utility;Settings;\n\
         StartupNotify=true\n\
         StartupWMClass={APP_ID}\n"
    );
    if fs::read_to_string(&desktop_dest).ok().as_deref() != Some(content.as_str()) {
        let _ = fs::create_dir_all(&apps_dir);
        if fs::write(&desktop_dest, content).is_ok() {
            updated_cache = true;
        }
    }

    if updated_cache {
        let hicolor = data_home.join("icons/hicolor");
        let _ = Command::new("gtk-update-icon-cache")
            .args(["-f", "-t"])
            .arg(&hicolor)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("update-desktop-database")
            .arg(&apps_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("kbuildsycoca6")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}
