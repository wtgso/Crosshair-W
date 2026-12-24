pub mod common;
pub mod control_server;
pub mod daemon;
pub mod gui;
pub mod i18n;
pub mod icon_helper;
pub mod input;
pub mod system_integration;
pub mod ui;

use std::env;
use common::{
    default_socket_path, expand_tilde, get_control_state, send_control_command, CONTROL_COMMANDS,
};

pub const VERSION: &str = "1.0";

pub fn ctl_main() -> i32 {
    let mut socket = default_socket_path();
    let mut command: Option<String> = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-V" | "--version" => {
                println!("crosshairctl 1.0");
                return 0;
            }
            "-h" | "--help" => {
                println!(
                    "Usage: crosshairctl [--socket PATH] {{{}}}\n\n\
                     Control the Crosshair W v1.0 daemon\n\n\
                     Commands:\n  \
                       toggle, show, hide, reload, quit, status,\n  \
                       move-left, move-right, move-up, move-down\n\n\
                     Options:\n  \
                       --socket PATH   Unix control socket path\n  \
                       -V, --version   Show version information\n  \
                       -h, --help      Show this help message",
                    CONTROL_COMMANDS.join(",")
                );
                return 0;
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
            other if !other.starts_with('-') && command.is_none() => {
                if !CONTROL_COMMANDS.contains(&other) {
                    eprintln!(
                        "Error: invalid command '{other}' (choose from: {})",
                        CONTROL_COMMANDS.join(", ")
                    );
                    return 2;
                }
                command = Some(other.to_string());
            }
            other => {
                eprintln!("Unknown argument: {other}");
                return 2;
            }
        }
    }

    let Some(cmd) = command else {
        eprintln!(
            "Usage: crosshairctl [--socket PATH] {{{}}}",
            CONTROL_COMMANDS.join(",")
        );
        return 2;
    };

    let ok = if cmd == "status" {
        if let Some(state) = get_control_state(&socket) {
            if let Ok(s) = serde_json::to_string(&state) {
                println!("{s}");
            }
            true
        } else {
            false
        }
    } else {
        send_control_command(&cmd, &socket)
    };

    if !ok {
        eprintln!(
            "Error: could not reach crosshaird via {}\n\
             Is it running? Start it with `crosshaird`, or open `crosshair-w` which starts it automatically.",
            socket.display()
        );
        1
    } else {
        0
    }
}
