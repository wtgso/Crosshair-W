use std::fs;
use std::path::PathBuf;
use std::process::Command;

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;

use crosshair_w::common::{edit_config, load_config, Config};
use crosshair_w::gui::{
    apply_now, builtin_presets, create_settings_window, export_config_to_path,
    export_image_to_path, filter_saved, import_bundle, load_preset, move_crosshair,
    on_close_request, on_key_pressed, open_preview, redo_design, save_preset, set_position,
    show_page, undo_design, PAGES,
};
use crosshair_w::icon_helper::{app_icon_textures, render_icon_pixbuf, APP_ID, APP_NAME};
use crosshair_w::input::portal_trigger;

#[test]
fn embedded_icon_renders_all_sizes_and_gui_behaves_correctly() {
    gtk4::init().expect("GTK4 init failed (run under xvfb-run or active display)");

    // 1. Verify embedded icon renders non-empty RGBA textures across all sizes:
    let pb256 = render_icon_pixbuf(256).expect("256x256 icon pixbuf");
    assert_eq!((pb256.width(), pb256.height()), (256, 256));
    let textures = app_icon_textures();
    assert_eq!(textures.len(), 7);
    assert_eq!(
        textures
            .iter()
            .map(|t| (t.width(), t.height()))
            .collect::<Vec<_>>(),
        vec![
            (16, 16),
            (24, 24),
            (32, 32),
            (48, 48),
            (64, 64),
            (128, 128),
            (256, 256)
        ]
    );

    // 2. Verify exact 5-screen navigation scope & rich preset library:
    assert_eq!(
        PAGES.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        vec!["explore", "saved", "designer", "position", "options"]
    );
    assert!(builtin_presets().len() >= 30);

    // 3. Verify portal shortcut trigger normalization:
    assert_eq!(
        portal_trigger("<Alt><Shift>z").as_deref(),
        Some("ALT+SHIFT+z")
    );
    assert_eq!(portal_trigger("z"), None);

    // 4. Exercise full GTK4 Crosshair W window in editor-only mode:
    let app = gtk4::Application::builder()
        .application_id("io.github.crosshair_w.integration_tests")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gio::Cancellable::NONE).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    let sock_path = tmp.path().join("control.sock");

    let gui = create_settings_window(
        &app,
        cfg_path.clone(),
        sock_path.clone(),
        "position",
        false,
        (1180, 720),
    )
    .expect("create_settings_window");

    let win = gui.borrow().window.clone();
    win.present();

    let ctx = glib::MainContext::default();
    for _ in 0..10 {
        ctx.iteration(false);
    }

    {
        let st = gui.borrow();
        assert_eq!(st.window.title().as_deref(), Some(APP_NAME));
        assert!(st.window.is_resizable());
        assert_eq!(st.window.icon_name(), None);
        assert_eq!(st.brand_label.text().as_str(), APP_NAME);
        assert_eq!(st.stack.visible_child_name().as_deref(), Some("position"));
        // Options tab must NEVER disappear when on Position / Toggle!
        assert!(st.nav_buttons["options"].get_visible());
        assert_eq!(st.nav_buttons.len(), 5);
    }

    // Switching across all 5 tabs keeps Options visible and sidebar steady:
    for &(page_id, _) in PAGES {
        show_page(&gui, page_id);
        let st = gui.borrow();
        assert_eq!(st.stack.visible_child_name().as_deref(), Some(page_id));
        for btn in st.nav_buttons.values() {
            assert!(btn.get_visible());
        }
    }

    // Designer controls + outline undo/redo + external position nudge preservation:
    show_page(&gui, "designer");
    {
        let btn = gui.borrow().design_buttons["outline_target"]["both"].clone();
        btn.emit_clicked();
    }
    assert_eq!(
        gui.borrow().design_adjustments["outline_thickness"].value() as i64,
        1
    );
    assert!(undo_design(&gui));
    assert_eq!(
        gui.borrow().design_adjustments["outline_thickness"].value() as i64,
        0
    );
    assert!(redo_design(&gui));
    assert_eq!(
        gui.borrow().design_adjustments["outline_thickness"].value() as i64,
        1
    );

    // External nudge is preserved when saving style changes:
    let line_len_adj = gui.borrow().design_adjustments["line_length"].clone();
    line_len_adj.set_value(24.0);
    edit_config(
        &cfg_path,
        |c| {
            c.crosshair.center_x = Some(17);
            c.crosshair.center_y = Some(-6);
        },
        None,
    )
    .unwrap();
    apply_now(&gui);
    let disk_cfg = load_config(&cfg_path, true, false).unwrap();
    assert_eq!(disk_cfg.designer.line_length, 24);
    assert_eq!(
        (disk_cfg.crosshair.center_x, disk_cfg.crosshair.center_y),
        (Some(17), Some(-6))
    );

    // Position entries & nudging:
    let (pos0, pos1) = {
        let st = gui.borrow();
        (st.position_entries[0].clone(), st.position_entries[1].clone())
    };
    pos0.set_text("24");
    pos1.set_text("9");
    move_crosshair(&gui, "left");
    move_crosshair(&gui, "down");
    apply_now(&gui);
    let moved_cfg = load_config(&cfg_path, true, false).unwrap();
    assert_eq!(
        (moved_cfg.crosshair.center_x, moved_cfg.crosshair.center_y),
        (Some(23), Some(-8))
    );

    // PNG & SVG export:
    let png_out = tmp.path().join("out.png");
    export_image_to_path(&gui, &png_out, "png");
    assert_eq!(&fs::read(&png_out).unwrap()[..8], b"\x89PNG\r\n\x1a\n");

    let svg_out = tmp.path().join("out.svg");
    export_image_to_path(&gui, &svg_out, "svg");
    assert!(fs::read_to_string(&svg_out).unwrap().contains("<svg"));

    // Embedded custom image export/import round-trip:
    let custom_png = tmp.path().join("🎯.png");
    {
        let surf = cairo::ImageSurface::create(cairo::Format::ARgb32, 24, 24).unwrap();
        let mut f = fs::File::create(&custom_png).unwrap();
        surf.write_to_png(&mut f).unwrap();
    }
    gui.borrow_mut().cfg.crosshair.image = custom_png.to_string_lossy().to_string();
    let exported_toml = tmp.path().join("bundle.toml");
    export_config_to_path(&gui, &exported_toml);
    assert!(exported_toml.is_file());
    assert!(!fs::read_to_string(&exported_toml)
        .unwrap()
        .contains(&custom_png.to_string_lossy().to_string()));
    assert!(import_bundle(&gui, &exported_toml));
    let imported_img_path = PathBuf::from(&gui.borrow().cfg.crosshair.image);
    assert_eq!(
        fs::read(&imported_img_path).unwrap(),
        fs::read(&custom_png).unwrap()
    );

    // Saved presets & search:
    let dn_entry = gui.borrow().design_name.clone();
    for name in ["Blue Dot", "Cyan Lines"] {
        dn_entry.set_text(name);
        save_preset(&gui);
    }
    show_page(&gui, "saved");
    let sv_search = gui.borrow().saved_search.clone();
    assert!(sv_search.is_visible());
    sv_search.set_text("CYAN");
    filter_saved(&gui);
    assert!(!gui.borrow().saved_empty.as_ref().unwrap().is_visible());
    sv_search.set_text("unmatched");
    filter_saved(&gui);
    assert!(gui.borrow().saved_empty.as_ref().unwrap().is_visible());

    // Recall preset preserves display position:
    set_position(&gui, 13, -4);
    let first_preset = fs::read_dir(&gui.borrow().presets_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    load_preset(&gui, &first_preset);
    assert_eq!(gui.borrow().position_entries[0].text().as_str(), "13");
    assert_eq!(gui.borrow().position_entries[1].text().as_str(), "4");

    // Live preview dialog & invisible warning:
    open_preview(&gui);
    assert!(gui.borrow().preview_dialog.as_ref().unwrap().is_visible());
    gui.borrow_mut().cfg.crosshair.image.clear();
    gui.borrow_mut().cfg.crosshair.shape = "designer".to_string();
    let (line_op_adj, dot_op_adj) = {
        let st = gui.borrow();
        (
            st.design_adjustments["line_opacity"].clone(),
            st.design_adjustments["dot_opacity"].clone(),
        )
    };
    line_op_adj.set_value(0.0);
    dot_op_adj.set_value(0.0);
    assert!(gui
        .borrow()
        .preview_details
        .as_ref()
        .unwrap()
        .text()
        .contains("invisible"));

    // Options tab controls (Language, Minimize on Boot, Start on Boot,
    // Close to System Tray, Hardware Acceleration, Zoom Level + Ctrl +/-/0, Full Quit):
    show_page(&gui, "options");
    {
        let st = gui.borrow();
        assert_eq!(st.language_dropdown.selected(), 0);
        assert!(st.minimize_boot_buttons[1].is_active()); // ON by default
        assert!(st.start_boot_buttons[0].is_active()); // OFF by default
        assert!(st.close_tray_buttons[0].is_active()); // OFF by default
        assert!(st.hw_accel_buttons[0].is_active()); // OFF by default
        assert_eq!(st.zoom_value_lbl.text().as_str(), "100%");
        assert!(st.full_quit_btn.get_visible());
    }

    // Switch Language live and back:
    {
        let dd = gui.borrow().language_dropdown.clone();
        dd.set_selected(1); // Español
    }
    assert_eq!(gui.borrow().cfg.app.language, "Español");
    {
        let dd = gui.borrow().language_dropdown.clone();
        dd.set_selected(0); // English
    }
    assert_eq!(gui.borrow().cfg.app.language, "English");

    // Toggle all 4 [OFF | ON] segmented settings and verify config persistence:
    {
        let min_off = gui.borrow().minimize_boot_buttons[0].clone();
        let start_on = gui.borrow().start_boot_buttons[1].clone();
        let tray_on = gui.borrow().close_tray_buttons[1].clone();
        let hw_on = gui.borrow().hw_accel_buttons[1].clone();
        min_off.set_active(true);
        min_off.emit_clicked();
        start_on.set_active(true);
        start_on.emit_clicked();
        tray_on.set_active(true);
        tray_on.emit_clicked();
        hw_on.set_active(true);
        hw_on.emit_clicked();
    }

    // Zoom Level buttons + Ctrl + / Ctrl - / Ctrl 0 keyboard shortcuts:
    {
        let zplus = gui.borrow().zoom_plus_btn.clone();
        zplus.emit_clicked();
    }
    assert_eq!(gui.borrow().zoom_value_lbl.text().as_str(), "110%");
    assert!(on_key_pressed(
        &gui,
        gtk4::gdk::Key::plus,
        0,
        gtk4::gdk::ModifierType::CONTROL_MASK
    ));
    assert_eq!(gui.borrow().zoom_value_lbl.text().as_str(), "120%");
    assert!(on_key_pressed(
        &gui,
        gtk4::gdk::Key::minus,
        0,
        gtk4::gdk::ModifierType::CONTROL_MASK
    ));
    assert_eq!(gui.borrow().zoom_value_lbl.text().as_str(), "110%");
    apply_now(&gui);

    let saved_app_cfg = load_config(&cfg_path, true, false).unwrap();
    assert_eq!(saved_app_cfg.app.language, "English");
    assert!(!saved_app_cfg.app.minimize_on_boot);
    assert!(saved_app_cfg.app.start_on_boot);
    assert!(saved_app_cfg.app.close_to_tray);
    assert!(saved_app_cfg.app.hardware_acceleration);
    assert!((saved_app_cfg.app.zoom_level - 1.1).abs() < 1e-6);

    assert!(on_key_pressed(
        &gui,
        gtk4::gdk::Key::_0,
        0,
        gtk4::gdk::ModifierType::CONTROL_MASK
    ));
    assert_eq!(gui.borrow().zoom_value_lbl.text().as_str(), "100%");

    on_close_request(&gui);
    win.destroy();

    // 5. Invalid config backup on startup:
    let bad_path = tmp.path().join("invalid.toml");
    let bad_bytes = b"[crosshair]\nsize = 301\n";
    fs::write(&bad_path, bad_bytes).unwrap();
    let gui2 = create_settings_window(
        &app,
        bad_path.clone(),
        sock_path,
        "position",
        false,
        (800, 600),
    )
    .expect("recover invalid config");
    let win2 = gui2.borrow().window.clone();
    on_close_request(&gui2);
    win2.destroy();
    let backups: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().contains("invalid.toml.invalid-"))
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read(&backups[0]).unwrap(), bad_bytes);
    assert_eq!(load_config(&bad_path, true, false).unwrap(), Config::default());
    assert_eq!(APP_ID, "io.github.crosshair_w");
}

#[test]
fn shell_scripts_syntax_and_isolated_install_uninstall() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir
        .parent()
        .expect("Crosshair-W parent directory")
        .to_path_buf();
    for script in [
        root.join("run.sh"),
        root.join("install.sh"),
        root.join("uninstall.sh"),
        root.join("update.sh"),
        manifest_dir.join("crosshair-w"),
    ] {
        let status = Command::new("sh").arg("-n").arg(&script).status().unwrap();
        assert!(status.success(), "sh -n failed for {}", script.display());
    }

    let release_dir = manifest_dir.join("target/release");
    let prebuilt_dir = manifest_dir.join("bin");
    if !release_dir.join("crosshair-w").is_file() && !prebuilt_dir.join("crosshair-w").is_file() {
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();

    let out = Command::new(root.join("install.sh"))
        .args(["--user", "--no-deps"])
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_BIN_HOME", home.join(".local/bin"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("WAYLAND_DISPLAY", "")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "install.sh failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let bin_dir = home.join(".local/bin");
    for cmd in [
        "crosshair-w",
        "crosshair-gui",
        "crosshaird",
        "crosshairctl",
    ] {
        assert!(bin_dir.join(cmd).is_file(), "missing {cmd}");
    }

    let desktop = home.join(".local/share/applications/io.github.crosshair_w.desktop");
    assert!(desktop.is_file());
    let desktop_txt = fs::read_to_string(&desktop).unwrap();
    assert!(desktop_txt.contains("Name=Crosshair W"));
    assert!(desktop_txt.contains("Icon=crosshair-w"));
    assert!(desktop_txt.contains("StartupWMClass=io.github.crosshair_w"));
    assert!(home
        .join(".local/share/icons/hicolor/scalable/apps/crosshair-w.svg")
        .is_file());

    let ver = Command::new(bin_dir.join("crosshair-w"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(ver.status.success());
    assert!(String::from_utf8_lossy(&ver.stdout).contains("1.0"));

    let help = Command::new(bin_dir.join("crosshair-w"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--no-overlay"));

    let ctl_help = Command::new(bin_dir.join("crosshairctl"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(ctl_help.status.success());
    assert!(String::from_utf8_lossy(&ctl_help.stdout).contains("toggle"));

    let cfg_dir = home.join(".config/crosshair-w");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(cfg_dir.join("config.toml"), "[crosshair]\nsize = 24\n").unwrap();

    let uninst = Command::new(root.join("uninstall.sh"))
        .arg("--user")
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_BIN_HOME", &bin_dir)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .status()
        .unwrap();
    assert!(uninst.success());
    assert!(!bin_dir.join("crosshair-w").exists());
    assert!(!desktop.exists());
    assert!(cfg_dir.join("config.toml").is_file());

    let purge = Command::new(root.join("uninstall.sh"))
        .args(["--user", "--purge"])
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_BIN_HOME", &bin_dir)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .status()
        .unwrap();
    assert!(purge.success());
    assert!(!cfg_dir.exists());
}
