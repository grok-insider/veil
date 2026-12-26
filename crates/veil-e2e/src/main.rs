//! End-to-end checks for Veil: the real binary, a real compositor and a simulated person, all
//! inside a private headless sway. Nothing appears on, or reads from, the real desktop.
//!
//! ```text
//! cargo build --release -p veil
//! cargo e2e target/release/veil            # every scenario
//! cargo e2e target/release/veil escape     # those whose name contains "escape"
//! cargo e2e target/release/veil --bench    # latency and memory, as a table
//! ```
//!
//! Needs `sway`, `swaymsg`, `wl-clipboard` and `dbus-daemon` on PATH, and a GPU render node.
//!
//! `--here` uses the compositor it is started in instead of a sway of its own, to try another one.
//! It refuses the session of a person: that compositor has to be a nested one too. Scenarios that
//! give orders to sway are left out then.

#[cfg(target_os = "linux")]
mod bench;
#[cfg(target_os = "linux")]
mod desk;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
mod rig;
#[cfg(target_os = "linux")]
mod scenarios;
#[cfg(target_os = "linux")]
mod session;
#[cfg(target_os = "linux")]
mod veil;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("veil-e2e drives a headless Wayland compositor, so it runs on Linux only");
}

#[cfg(target_os = "linux")]
fn main() {
    let mut args = std::env::args().skip(1);
    let Some(binary) = args.next().filter(|a| !a.starts_with('-')) else {
        eprintln!("usage: veil-e2e <path to veil> [--here] [--bench] [--list] [filter]...");
        std::process::exit(2);
    };
    let rest: Vec<String> = args.collect();
    if rest.iter().any(|a| a == "--list") {
        for (name, _) in scenarios::all() {
            println!("{name}");
        }
        return;
    }
    let binary = std::fs::canonicalize(&binary).unwrap_or_else(|e| {
        eprintln!("veil-e2e: {binary}: {e}");
        std::process::exit(2);
    });
    let nested = if rest.iter().any(|a| a == "--here") {
        session::Nested::here()
    } else {
        session::Nested::start(2, &binary)
    };
    let nested = match nested {
        Ok(nested) => nested,
        Err(err) => {
            eprintln!("veil-e2e: no compositor to work in: {err}");
            std::process::exit(2);
        }
    };
    veil::warm_up(&binary, nested.root());
    let failed = if rest.iter().any(|a| a == "--bench") {
        bench::run(&binary, nested.root());
        0
    } else {
        let filters: Vec<String> = rest.into_iter().filter(|a| !a.starts_with('-')).collect();
        scenarios::run(&binary, nested.root(), &filters)
    };
    nested.finish(failed > 0);
    if failed > 0 {
        std::process::exit(1);
    }
}
