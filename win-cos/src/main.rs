mod app;
mod core;
mod net;
mod ui;

use app::application::Application;
use tracing::{error, info};
use tracing_subscriber::fmt::writer::MakeWriterExt;

fn main() {
    std::panic::set_hook(Box::new(|info| {
        let log_dir = dirs::data_local_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("lcn-viewer")
            .join("logs");
        let _ = std::fs::create_dir_all(&log_dir);
        let crash_path = log_dir.join("crash.log");
        let msg = format!(
            "LCN-Viewer PANIC at {}: {}\nBacktrace:\n{:?}",
            chrono_now(),
            info,
            std::backtrace::Backtrace::capture()
        );
        let _ = std::fs::write(&crash_path, &msg);
        eprintln!("{}", msg);
    }));

    let log_dir = dirs::data_local_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("lcn-viewer")
        .join("logs");
    let _ = std::fs::create_dir_all(&log_dir);

    let file_appender = tracing_appender::rolling::daily(&log_dir, "lcn-viewer.log");
    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "lcn_viewer=info".into());

    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_writer(std::io::stderr.and(non_blocking))
        .with_target(true)
        .init();

    run_gui();
}

fn run_gui() {
    use ui::main_window::LcnScreenApp;

    info!("Starting LCN-Viewer v0.1.0...");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to create tokio runtime");

    let _guard = rt.enter();

    let app = Application::new();
    app.start_discovery();

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("LCN-Viewer")
            .with_inner_size([800.0, 600.0])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };

    if let Err(e) = eframe::run_native(
        "LCN-Viewer",
        options,
        Box::new(|_cc| Ok(Box::new(LcnScreenApp::new(app)))),
    ) {
        error!("GUI error: {}", e);
    }
}

pub fn chrono_now() -> String {
    use std::time::SystemTime;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let total_secs = now.as_secs();
    let days = total_secs / 86400;
    let day_secs = total_secs % 86400;
    let hours = day_secs / 3600;
    let mins = (day_secs % 3600) / 60;
    let s = day_secs % 60;

    let mut y: u64 = 1970;
    let mut remaining = days;
    loop {
        let dy = if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 366 } else { 365 };
        if remaining < dy { break; }
        remaining -= dy;
        y += 1;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let md: [u64; 12] = if leap {
        [31,29,31,30,31,30,31,31,30,31,30,31]
    } else {
        [31,28,31,30,31,30,31,31,30,31,30,31]
    };
    let mut m = 0u64;
    for &d in &md {
        if remaining < d { break; }
        remaining -= d;
        m += 1;
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m + 1, remaining + 1, hours, mins, s)
}
