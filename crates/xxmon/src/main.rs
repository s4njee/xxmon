use gpui::*;
use std::sync::Arc;
use xm_core::{
    capture::{Bundle, Replay},
    source::{Live, Source},
};
fn main() {
    if std::env::args().any(|a| a == "--version") {
        println!("xxmon {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // SAFETY: geteuid has no arguments or ownership requirements.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("xxmon refuses to run as root. Use sudo xhw for privileged read-only sources.");
        std::process::exit(77);
    }
    let source: Arc<dyn Source> = match std::env::var_os("XM_REPLAY") {
        Some(path) => match Bundle::load(std::path::Path::new(&path)) {
            Ok(b) => Arc::new(Replay::new(b)),
            Err(e) => {
                eprintln!("xxmon: {e}");
                std::process::exit(65);
            }
        },
        None => Arc::new(Live),
    };
    // Foundation inventory is collected before entering the UI event loop.
    let inventory = xm_core::inventory::collect(source.as_ref());
    gpui_platform::application().run(move |cx| {
        cx.open_window(WindowOptions::default(), |_, cx| {
            cx.new(|_| xm_ui::Summary { inventory })
        })
        .expect("open xxmon window");
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
