use std::f64::consts::PI;

use cairo::Context;
use gtk4::prelude::*;
use gtk4::{Align, CssProvider, DrawingArea, Widget};

pub const THEME: &str = r#"
window.cw-app, window.cw-app > decoration {
    color: #dce2ec; background: #11151a;
    font-family: 'Segoe UI', 'Inter', 'Open Sans', sans-serif; font-size: 12.5px;
    box-shadow: none; outline: none; border: none;
}
.cw-app button, .cw-app entry {
    box-shadow: none; text-shadow: none; border-radius: 4px;
}
.cw-app button:focus-visible, .cw-app entry:focus-visible {
    outline: 1px solid #3b82f6; outline-offset: -1px;
}
.plain, .window-button, .menu-trigger > button, .navigation-button,
.filter-bar > flowboxchild, .mode-flow > flowboxchild, .action-flow > flowboxchild {
    padding: 0; margin: 0; background: transparent; border: 0; color: inherit; outline: none;
}
.plain:hover, .window-button:hover, .menu-trigger > button:hover {
    background: #1a2029;
}

/* Header & Sidebar — rock-steady across all 5 screens */
.topbar { min-height: 36px; background: #0e1217; border-bottom: 1px solid #1e242d; }
.top-brand-row { min-width: 198px; min-height: 36px; border-right: 1px solid #1e242d; }
.brand { margin-left: 18px; color: #eef2f8; font-size: 13px; font-weight: 750; letter-spacing: -0.1px; }
.menu-trigger { margin-right: 10px; }
.menu-trigger > button { min-width: 26px; min-height: 26px; border-radius: 4px; color: #7a8494; }
.compact .top-brand-row { min-width: 164px; border-right: 0; }
.compact .brand { margin-left: 14px; }
.compact .menu-trigger { margin-right: 8px; }

.window-controls { margin: 0; padding: 0; }
.cw-app button.window-button {
    min-width: 44px; min-height: 36px;
    padding: 0; margin: 0;
    border-radius: 0; border: 0;
    background: transparent; background-image: none;
    box-shadow: none; color: #adb6c4;
}
.cw-app button.window-button:hover {
    background: #1d2430; color: #ffffff;
}
.cw-app button.window-button.window-close:hover {
    background: #c42b1c; color: #ffffff;
}
.cw-app button.window-button:focus-visible {
    outline: 1px solid #3b82f6; outline-offset: -1px; border-radius: 0;
}

.shell-sidebar { min-width: 198px; border-right: 1px solid #1e242d; }
.shell-sidebar, .shell-sidebar viewport, .sidebar { background: #0e1217; }
.sidebar { padding: 16px 0; }
.nav-section { min-height: 22px; margin: 0 0 4px 18px; color: #636c7a; font-size: 11px; font-weight: 600; }
.settings-section { margin-top: 16px; }
.navigation-button {
    min-height: 34px; padding: 0 16px; margin: 1px 8px;
    border-radius: 4px; border-left: 2px solid transparent;
    color: #b7c0ce; font-weight: 500;
}
.navigation-button:hover { background: #151b23; color: #eef2f8; }
.navigation-button .nav-icon { margin-right: 11px; color: #6e7787; }
.navigation-button.selected {
    background: #142033; border-left: 2px solid #3b82f6;
    color: #eef2f8; font-weight: 650;
}
.navigation-button.selected .nav-icon { color: #4c8df6; }

.nav-icon { min-width: 14px; min-height: 14px; }
.menu-icon { min-width: 15px; min-height: 15px; }
.window-icon { min-width: 11px; min-height: 11px; }
.action-icon { min-width: 14px; min-height: 14px; }
.share-icon { min-width: 14px; min-height: 14px; margin-left: 8px; }
.chevron-icon { min-width: 12px; min-height: 12px; }

/* Shared Page Layout */
.content-page { padding: 24px 26px 30px; }
.compact .content-page { padding: 18px 14px 24px; }
.page-title { font-size: 18px; font-weight: 650; color: #eef2f8; min-height: 24px; }
.page-subtitle { color: #7c8594; font-size: 12px; margin-top: 2px; margin-bottom: 14px; }
.section-title { font-size: 15px; font-weight: 600; color: #eaeff7; min-height: 22px; }

/* Inputs & Search */
.position-entry, .design-name, .search-field {
    min-height: 32px; padding: 0 12px; color: #dce2ec; background: #0d1015;
    border: 1px solid #222934; border-radius: 4px;
}
.position-entry:focus-within, .design-name:focus-within, .search-field:focus-within {
    color: #ffffff; border-color: #3b82f6;
}
.cw-app .design-name {
    border-color: #264a84; background: #0e131a; font-size: 12.5px;
}
.cw-app .design-name:focus-within { border-color: #3b82f6; }

/* Buttons */
.secondary-button, .cw-app dropdown button, .cw-app spinbutton {
    min-height: 32px; padding: 0 12px; border: 1px solid #262e3a; border-radius: 4px;
    background: #181d25; color: #d5dce8; font-weight: 550; font-size: 11.5px;
}
.secondary-button:hover, .cw-app dropdown button:hover {
    background: #202732; border-color: #333e4f; color: #ffffff;
}
.solid-blue-button {
    min-height: 32px; padding: 0 14px; border: 1px solid #2b63c9; border-radius: 4px;
    background: #235bc4; color: #f4f7fc; font-size: 11px; font-weight: 700;
}
.solid-blue-button:hover { background: #2b67d6; border-color: #3b76e6; }

.tinted-blue-button {
    min-height: 30px; padding: 0 12px; border: 1px solid #254b8a; border-radius: 4px;
    background: #162e5b; color: #c8deff; font-size: 10.5px; font-weight: 700;
}
.tinted-blue-button:hover { background: #1d3b73; border-color: #3362b3; color: #ffffff; }

.stop-danger-button {
    min-height: 32px; padding: 0 13px; border: 1px solid #5c2830; border-radius: 4px;
    background: #211418; color: #e2828c; font-size: 11.5px; font-weight: 600;
}
.stop-danger-button:hover { background: #2e1920; border-color: #7d3540; color: #f7a4ad; }

.exit-danger-button {
    min-height: 32px; padding: 0 13px; border: 1px solid #742c36; border-radius: 4px;
    background: #36171d; color: #f29aa3; font-size: 11.5px; font-weight: 650;
}
.exit-danger-button:hover { background: #4a1e26; border-color: #963845; color: #ffffff; }

/* Explore & Saved Gallery */
.filter-pill {
    min-height: 30px; padding: 0 11px; border-radius: 4px;
    border: 1px solid #232a35; background: #14181f; color: #9aa4b4;
    font-size: 11.5px; font-weight: 550;
}
.filter-pill:hover:not(:checked) { background: #1b212b; color: #e2e8f0; }
.filter-pill:checked { background: #162e5b; border-color: #2a569e; color: #d6e6ff; font-weight: 650; }

.gallery-grid > flowboxchild {
    padding: 0; margin: 0; background: transparent; border: 0; outline: none;
}
.gallery-card {
    min-width: 174px; padding: 11px; background: #14181f;
    border: 1px solid #20262f; border-radius: 5px;
}
.gallery-card:hover { border-color: #2c3544; }
.gallery-preview { min-height: 76px; background: #0b0e13; border: 1px solid #1a2029; border-radius: 4px; }
.card-name { font-size: 12.5px; font-weight: 650; color: #edf2f8; margin-top: 2px; }
.card-desc { font-size: 11px; color: #7c8594; margin-bottom: 4px; }

/* Designer Page */
.designer-page { padding: 22px 24px 28px; }
.compact .designer-page { padding: 16px 14px; }
.designer-toolbar { margin-bottom: 14px; }
.designer-toolbar > * + *, .designer-actions > * + * { margin-left: 8px; }
.compact .designer-toolbar > .designer-actions { margin: 8px 0 0; }
.toolbar-neutral-btn, .toolbar-neutral-btn > button {
    min-height: 32px; padding: 0 13px; border: 1px solid #262e3a; border-radius: 4px;
    background: #181d25; color: #cfd7e3; font-size: 11px; font-weight: 650;
}
.toolbar-neutral-btn:hover, .toolbar-neutral-btn > button:hover {
    background: #212834; border-color: #333e4f; color: #ffffff;
}
.designer-stage-wrap {
    margin-bottom: 14px; border: 1px solid #20262f; border-radius: 5px; background: #0c0f14;
}
.designer-stage { min-height: 86px; }
.stage-badge {
    margin: 8px; padding: 2px 8px; min-height: 22px; border-radius: 3px;
    border: 1px solid #252d39; background: rgba(20, 24, 31, 0.9);
    color: #9ba5b5; font-size: 10.5px; font-weight: 600;
}
.stage-badge:hover { border-color: #3b82f6; color: #eef2f8; }

.design-card {
    padding: 14px 16px 16px; background: #14181f;
    border: 1px solid #20262f; border-radius: 5px;
}
.design-card + .design-card { margin-top: 14px; }
.card-head { min-height: 24px; margin-bottom: 4px; }
.card-title { color: #eaeff7; font-size: 13.5px; font-weight: 600; margin-right: 8px; }
.design-controls { margin-top: 8px; }
.design-row { min-height: 24px; margin-top: 3px; }
.value-label { min-width: 34px; margin-left: 12px; font-size: 11.5px; color: #9aa4b4; }
.design-row > .slider-label { min-width: 74px; margin-right: 12px; color: #b5becd; font-size: 12px; }

.cw-app scale { padding: 3px 0; }
.cw-app scale trough {
    min-height: 4px; min-width: 4px; margin: 0; border: 0; border-radius: 99px; background: #262d38;
}
.cw-app scale highlight {
    min-height: 4px; min-width: 4px; margin: 0; border: 0; border-radius: 99px; background: #3b82f6;
}
.cw-app scale slider {
    min-width: 11px; min-height: 11px; margin: -4px;
    background: #eef2f8; border: 2px solid #3b82f6; border-radius: 99px; box-shadow: none;
}

.shape-group { border: 1px solid #28303d; border-radius: 4px; background: #0e1217; padding: 1px; }
.shape-group + .shape-group { margin-left: 5px; }
.shape-group > button {
    min-width: 25px; min-height: 21px; padding: 0 3px;
    color: #7c8696; border: 0; border-radius: 3px; background: transparent;
}
.outline-targets > button { padding: 0 7px; font-size: 10.5px; font-weight: 600; }
.shape-group > button:checked { background: #1a3566; color: #e2edff; }
.shape-group > button:hover:not(:checked) { color: #e2e8f0; background: #181e27; }
.shape-icon { min-width: 10px; min-height: 10px; }

.swatch-button { min-width: 16px; min-height: 16px; padding: 0; border: 1px solid #2d3644; border-radius: 3px; }
.swatch-button:hover { border-color: #4c8df6; }
.swatch { min-width: 14px; min-height: 14px; }

/* Position / Toggle & Options Cards */
.position-section, .options-card {
    padding: 18px 20px; background: #14181f;
    border: 1px solid #20262f; border-radius: 5px;
}
.position-section + .position-section, .options-card + .options-card { margin-top: 14px; }
.options-card > * + * { margin-top: 10px; }

.move-tip, .toggle-tip { margin-top: 10px; min-height: 22px; }
.hide-tip { margin-top: 8px; min-height: 18px; }
.shortcut-tip, .position-description { color: #96a0b0; font-size: 12px; }
.keycap {
    padding: 1px 5px; min-height: 17px; border-radius: 3px;
    background: #232a35; border: 1px solid #313a48;
    color: #dce2ec; font-size: 10px; font-weight: 700;
}
.key-icon { min-width: 22px; min-height: 20px; padding: 0; border-radius: 3px; }
.axis-label { color: #7c8594; font-size: 11.5px; font-weight: 600; margin-right: 8px; }
.move-values { margin-top: 14px; }
.arrow-button {
    min-width: 34px; min-height: 32px; padding: 0; color: #95a0b2;
    border: 1px solid #262e3a; border-radius: 4px; background: #1a2029;
}
.arrow-button:hover { color: #ffffff; background: #232b37; border-color: #3b82f6; }
.position-entry { font-size: 12px; margin-left: 6px; margin-right: 6px; }

.position-choice { padding: 2px; border-radius: 4px; background: #0d1015; border: 1px solid #222934; }
.visibility-controls, .right-click-controls { margin-top: 14px; }
.position-choice > button {
    min-height: 32px; min-width: 56px; padding: 0 12px;
    font-size: 10.5px; font-weight: 700; color: #7c8594; border: 0; border-radius: 3px; background: transparent;
}
.position-choice > button.show-choice:checked { background: #235bc4; color: #ffffff; }
.position-choice > button:checked { background: #1d2430; color: #e4eaf3; }
.position-choice > button:hover:not(:checked) { color: #dce2ec; }

.text-action {
    padding: 0 4px; color: #4c8df6; background: transparent; border: 0;
    font-size: 10.5px; font-weight: 700;
}
.text-action:hover { color: #7cb0ff; }
.change-shortcut { margin-left: 14px; }
.compact .change-shortcut { margin-left: 0; }

.mode-pill { min-height: 30px; padding: 0 12px; border-radius: 4px; }
.mode-pill:checked { background: #162e5b; border-color: #2a569e; color: #dceaff; }
.legacy-row-label { min-width: 78px; color: #b5becd; font-size: 12px; }
.color-chip-btn { padding: 0 10px; min-height: 30px; }
.cw-app spinbutton { padding: 0 4px; min-height: 30px; }
.cw-app spinbutton > text { min-height: 28px; color: #dce2ec; }
.cw-app spinbutton > button {
    min-width: 22px; min-height: 28px; padding: 0; border: 0;
    background: transparent; color: #8c96a8;
}
.cw-app spinbutton > button:hover { background: #232b37; color: #ffffff; }

/* Options Page */
.options-screen-root { padding: 24px 34px 72px; }
.compact .options-screen-root { padding: 18px 16px 72px; }
.option-item { margin-bottom: 18px; }
.option-heading { font-size: 16px; font-weight: 500; color: #eef2f8; min-height: 20px; }
.option-subtext { font-size: 12px; color: #b5bdc9; margin-top: 3px; margin-bottom: 8px; }

.cw-app .language-dropdown button {
    min-width: 124px; min-height: 33px; padding: 0 12px;
    background: #11151a; background-image: none;
    border: 1px solid #2b323e; border-radius: 3px;
    box-shadow: none; outline: none;
    color: #d8dee9; font-size: 12px; font-weight: 500;
}
.cw-app .language-dropdown button:hover {
    background: #171c23; border-color: #3a4454; color: #ffffff;
}
.cw-app .language-dropdown button:focus,
.cw-app .language-dropdown button:focus-visible {
    outline: none; border-color: #3a4454; box-shadow: none;
}

.option-segmented {
    padding: 3px; border-radius: 3px; background: #242933; border: 0;
}
.cw-app .option-segmented > button {
    min-height: 29px; min-width: 46px; padding: 0 11px;
    font-size: 10.5px; font-weight: 650; color: #7e8796;
    border: 0; border-radius: 2px;
    background: transparent; background-image: none;
    box-shadow: none; outline: none;
}
.cw-app .option-segmented > button:checked {
    background: #12161c; background-image: none;
    color: #eef2f8; border: 0; box-shadow: none;
}
.cw-app .option-segmented > button:hover:not(:checked) {
    color: #cad2e0; background: transparent;
}

.zoom-controls-row { margin-top: 1px; }
.cw-app .zoom-step-btn {
    min-width: 34px; min-height: 31px; padding: 0;
    background: #242933; background-image: none;
    border: 1px solid #2b313d; border-radius: 3px;
    box-shadow: none;
    color: #e2e8f2; font-size: 15px; font-weight: 600;
}
.cw-app .zoom-step-btn:hover {
    background: #2e3542; border-color: #3e4758; color: #ffffff;
}
.cw-app .zoom-step-btn:disabled { opacity: 0.4; }
.zoom-value-box {
    min-width: 72px; min-height: 31px; padding: 0 10px;
    margin-left: 6px; margin-right: 6px;
    background: #13171d; border: 1px solid #232934; border-radius: 3px;
    color: #9da6b5; font-size: 12px; font-weight: 600;
}

.cw-app .full-quit-button {
    min-height: 38px; min-width: 116px; padding: 0 18px;
    margin-right: 28px; margin-bottom: 22px;
    background: #241820; background-image: none;
    border: 1px solid #31202a; border-radius: 3px;
    box-shadow: none;
    color: #e8ecf4; font-size: 12.5px; font-weight: 500;
}
.cw-app .full-quit-button:hover {
    background: #361e2a; border-color: #5c3042; color: #ffffff;
}
.quit-icon { min-width: 15px; min-height: 15px; margin-right: 9px; color: #e8ecf4; }

.muted, .status-label { color: #7c8594; font-size: 12px; }
.cw-app button.menu-item { min-height: 26px; padding: 0 9px; border: 0; border-radius: 3px; color: #dce2ec; background: transparent; }
.cw-app button.menu-item:hover { background: #1c2430; color: #ffffff; }
.cw-app button.menu-item:disabled, .cw-app button.menu-item:disabled label { color: #5b6472; }
.cw-app popover > contents { background: #161b22; color: #dce2ec; border: 1px solid #28303d; border-radius: 5px; padding: 5px; }
.cw-app checkbutton { color: #c7d0de; font-size: 12px; }
.cw-app checkbutton check, .cw-app switch { background: #12161d; border: 1px solid #2e3746; border-radius: 3px; }
.cw-app checkbutton check:checked, .cw-app switch:checked { background: #235bc4; border-color: #3b82f6; color: #ffffff; }

.preview-window { padding: 18px; }
.preview-stage { min-height: 220px; border: 1px solid #242c38; border-radius: 5px; }
.toast {
    background: #171d26; color: #eef2f8; border: 1px solid #2b4c85; border-radius: 4px;
    padding: 9px 14px; margin: 0 20px 18px 20px; font-size: 12px;
}
.shortcut-dialog { padding: 20px; }
.shortcut-dialog > * + * { margin-top: 12px; }
"#;

pub fn scale_theme_css(scale: f64) -> String {
    if (scale - 1.0).abs() < 1e-4 {
        return THEME.to_string();
    }
    let bytes = THEME.as_bytes();
    let mut out = String::with_capacity(THEME.len() + 128);
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        if bytes[i] == b'-'
            && i + 1 < bytes.len()
            && (bytes[i + 1].is_ascii_digit() || bytes[i + 1] == b'.')
        {
            i += 1;
        }
        let num_start = i;
        let mut saw_digit = false;
        let mut saw_dot = false;
        while i < bytes.len() {
            if bytes[i].is_ascii_digit() {
                saw_digit = true;
                i += 1;
            } else if bytes[i] == b'.' && !saw_dot {
                saw_dot = true;
                i += 1;
            } else {
                break;
            }
        }
        if saw_digit && i + 1 < bytes.len() && bytes[i] == b'p' && bytes[i + 1] == b'x' {
            let num_str = &THEME[start..i];
            if let Ok(val) = num_str.parse::<f64>() {
                let scaled = (val * scale * 100.0).round() / 100.0;
                out.push_str(&format!("{scaled}px"));
                i += 2;
                continue;
            }
        }
        if i > start && num_start >= start {
            out.push_str(&THEME[start..i]);
        } else {
            let ch = THEME[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub fn load_theme(provider: &CssProvider, scale: f64) {
    provider.load_from_string(&scale_theme_css(scale));
}

pub fn paint_preview_backdrop(ctx: &Context, width: i32, height: i32, style: u32) {
    let (r, g, b) = match style {
        1 => (0.85, 0.86, 0.82),
        2 => (0.20, 0.22, 0.25),
        _ => (0.047, 0.059, 0.078), // #0c0f14 dark preview stage
    };
    ctx.set_source_rgb(r, g, b);
    let _ = ctx.paint();
    if style == 0 {
        ctx.set_source_rgb(0.086, 0.106, 0.137); // subtle #161b23 grid lines
        ctx.set_line_width(1.0);
        let mut x = (width / 2) % 24;
        while x < width {
            ctx.move_to(x as f64 + 0.5, 0.0);
            ctx.line_to(x as f64 + 0.5, height as f64);
            x += 24;
        }
        let mut y = (height / 2) % 24;
        while y < height {
            ctx.move_to(0.0, y as f64 + 0.5);
            ctx.line_to(width as f64, y as f64 + 0.5);
            y += 24;
        }
        let _ = ctx.stroke();
    } else if style == 2 {
        ctx.set_source_rgb(0.28, 0.30, 0.34);
        let mut y = 0;
        while y < height {
            let mut x = y % 32;
            while x < width {
                ctx.rectangle(x as f64, y as f64, 16.0, 16.0);
                x += 32;
            }
            y += 16;
        }
        let _ = ctx.fill();
    }
}

pub fn styled<W: IsA<Widget>>(widget: W, classes: &[&str]) -> W {
    for cls in classes {
        if !cls.is_empty() {
            widget.add_css_class(cls);
        }
    }
    widget
}

pub fn icon(name: &str, css_class: &str) -> DrawingArea {
    let area = styled(DrawingArea::new(), &[css_class]);
    area.set_can_target(false);
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    let icon_name = name.to_string();
    area.set_draw_func(move |area, ctx, width, height| {
        draw_icon(area, ctx, width as f64, height as f64, &icon_name);
    });
    area
}

fn draw_lines(ctx: &Context, points: &[(f64, f64)]) {
    if let Some((first, rest)) = points.split_first() {
        ctx.move_to(first.0, first.1);
        for pt in rest {
            ctx.line_to(pt.0, pt.1);
        }
    }
}

fn draw_circle(ctx: &Context, x: f64, y: f64, radius: f64) {
    ctx.new_sub_path();
    ctx.arc(x, y, radius, 0.0, 2.0 * PI);
}

fn draw_icon(area: &DrawingArea, ctx: &Context, width: f64, height: f64, name: &str) {
    let rgba = area.color();
    ctx.set_source_rgba(
        rgba.red() as f64,
        rgba.green() as f64,
        rgba.blue() as f64,
        rgba.alpha() as f64,
    );
    let size = width.min(height);
    ctx.translate((width - size) / 2.0, (height - size) / 2.0);
    ctx.scale(size / 24.0, size / 24.0);
    ctx.set_line_width(1.5);

    match name {
        "left" | "right" | "up" | "down" => {
            ctx.translate(12.0, 12.0);
            let rot = match name {
                "right" => 0.0,
                "down" => PI / 2.0,
                "left" => PI,
                _ => -PI / 2.0,
            };
            ctx.rotate(rot);
            ctx.set_line_width(1.6);
            draw_lines(ctx, &[(-7.0, 0.0), (6.5, 0.0)]);
            draw_lines(ctx, &[(0.5, -6.5), (6.5, 0.0), (0.5, 6.5)]);
        }
        "menu" => {
            ctx.set_line_width(1.35);
            draw_lines(ctx, &[(3.0, 6.0), (21.0, 6.0)]);
            draw_lines(ctx, &[(6.0, 12.0), (21.0, 12.0)]);
            draw_lines(ctx, &[(9.0, 18.0), (21.0, 18.0)]);
        }
        "minimize" => draw_lines(ctx, &[(3.0, 12.0), (21.0, 12.0)]),
        "maximize" => ctx.rectangle(3.5, 3.5, 17.0, 17.0),
        "restore" => {
            ctx.rectangle(3.0, 7.0, 14.0, 14.0);
            draw_lines(
                ctx,
                &[(7.0, 7.0), (7.0, 3.0), (21.0, 3.0), (21.0, 17.0), (17.0, 17.0)],
            );
        }
        "close" => {
            draw_lines(ctx, &[(3.0, 3.0), (21.0, 21.0)]);
            draw_lines(ctx, &[(21.0, 3.0), (3.0, 21.0)]);
        }
        "explore" => {
            draw_circle(ctx, 12.0, 12.0, 10.0);
            draw_lines(
                ctx,
                &[
                    (7.2, 16.8),
                    (9.6, 9.6),
                    (16.8, 7.2),
                    (14.4, 14.4),
                    (7.2, 16.8),
                ],
            );
        }
        "position" => {
            draw_circle(ctx, 12.0, 12.0, 10.0);
            draw_circle(ctx, 12.0, 12.0, 6.5);
            draw_circle(ctx, 12.0, 12.0, 3.0);
        }
        "saved" => {
            ctx.move_to(12.0, 21.0);
            ctx.curve_to(9.0, 17.8, 1.8, 12.6, 1.8, 7.5);
            ctx.curve_to(1.8, 2.3, 8.2, 0.8, 12.0, 5.4);
            ctx.curve_to(15.8, 0.8, 22.2, 2.3, 22.2, 7.5);
            ctx.curve_to(22.2, 12.6, 15.0, 17.8, 12.0, 21.0);
            ctx.close_path();
        }
        "designer" => {
            for (x, y) in [(4.5, 14.0), (12.0, 8.0), (19.5, 15.0)] {
                draw_lines(ctx, &[(x, 2.5), (x, y - 3.0)]);
                draw_lines(ctx, &[(x, y + 3.0), (x, 21.5)]);
                draw_lines(ctx, &[(x - 2.8, y), (x + 2.8, y)]);
            }
        }
        "options" => {
            for i in 0..32 {
                let angle = (i as f64 * 360.0 / 32.0).to_radians();
                let radius = if matches!(i % 4, 1 | 2) { 10.2 } else { 8.0 };
                let (px, py) = (12.0 + angle.cos() * radius, 12.0 + angle.sin() * radius);
                if i == 0 {
                    ctx.move_to(px, py);
                } else {
                    ctx.line_to(px, py);
                }
            }
            ctx.close_path();
            draw_circle(ctx, 12.0, 12.0, 3.3);
        }
        "share" => {
            draw_lines(
                ctx,
                &[
                    (5.0, 10.0),
                    (4.0, 10.0),
                    (4.0, 21.0),
                    (20.0, 21.0),
                    (20.0, 10.0),
                    (19.0, 10.0),
                ],
            );
            draw_lines(ctx, &[(12.0, 16.5), (12.0, 2.5)]);
            draw_lines(ctx, &[(7.5, 7.0), (12.0, 2.5), (16.5, 7.0)]);
        }
        "quit-door" => {
            ctx.set_line_width(1.65);
            draw_lines(
                ctx,
                &[(13.0, 4.0), (5.0, 4.0), (5.0, 20.0), (13.0, 20.0)],
            );
            draw_lines(ctx, &[(10.0, 12.0), (20.5, 12.0)]);
            draw_lines(ctx, &[(16.5, 8.0), (20.5, 12.0), (16.5, 16.0)]);
        }
        "square" | "diamond" | "circle" | "rectangle" | "triangle" => {
            match name {
                "circle" => draw_circle(ctx, 12.0, 12.0, 4.6),
                "diamond" => draw_lines(
                    ctx,
                    &[(4.0, 12.0), (12.0, 5.0), (20.0, 12.0), (12.0, 19.0), (4.0, 12.0)],
                ),
                "triangle" => {
                    draw_lines(ctx, &[(4.0, 19.0), (12.0, 4.0), (20.0, 19.0), (4.0, 19.0)])
                }
                "rectangle" => ctx.rectangle(4.0, 2.5, 16.0, 19.0),
                _ => ctx.rectangle(7.0, 7.0, 10.0, 10.0),
            }
            let _ = ctx.fill();
            return;
        }
        _ => {
            ctx.set_line_width(2.2);
            match name {
                "t" => {
                    draw_lines(ctx, &[(4.0, 5.0), (20.0, 5.0)]);
                    draw_lines(ctx, &[(12.0, 5.0), (12.0, 20.0)]);
                }
                "plus" => {
                    draw_lines(ctx, &[(6.0, 12.0), (18.0, 12.0)]);
                    draw_lines(ctx, &[(12.0, 6.0), (12.0, 18.0)]);
                }
                "x" => {
                    draw_lines(ctx, &[(6.0, 5.0), (18.0, 19.0)]);
                    draw_lines(ctx, &[(18.0, 5.0), (6.0, 19.0)]);
                }
                "chevron" => draw_lines(ctx, &[(6.0, 17.0), (12.0, 7.0), (18.0, 17.0)]),
                _ => {}
            }
        }
    }
    let _ = ctx.stroke();
}
