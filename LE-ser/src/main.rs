mod app;
mod core;
mod net;

use app::application::Application;
use app::host::HostService;
use tracing::{error, info};
use tracing_subscriber::fmt::writer::MakeWriterExt;

fn print_usage() {
    eprintln!("LCN-Server v0.1.0 - LAN Remote Desktop Host (Linux)");
    eprintln!();
    eprintln!("Usage:");
    eprintln!("  lcn-server                          Run with default settings");
    eprintln!("  lcn-server --port 17520 --password SECRET");
    eprintln!();
    eprintln!("Options:");
    eprintln!("  --port <PORT>           Listen port (default: 17520)");
    eprintln!("  --password <PASS>       Connection password (default: none)");
    eprintln!("  --fps <FPS>             Capture FPS (default: 30)");
    eprintln!("  --monitor <INDEX>       Monitor index (default: 0)");
    eprintln!("  --name <NAME>           Device name for discovery");
    eprintln!("  --headless [WxH]        Headless mode with virtual display (default: 1920x1080)");
}

fn main() {
    let log_dir = dirs::data_local_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("lcn-server")
        .join("logs");
    let _ = std::fs::create_dir_all(&log_dir);

    let file_appender = tracing_appender::rolling::daily(&log_dir, "lcn-server.log");
    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "lcn_server=info".into());

    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_writer(std::io::stderr.and(non_blocking))
        .with_target(true)
        .with_thread_ids(true)
        .init();

    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_usage();
        return;
    }

    run_server(&args);
}

fn parse_arg(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1).cloned())
}

fn parse_headless_resolution(args: &[String]) -> Option<(u32, u32)> {
    let pos = args.iter().position(|a| a == "--headless")?;
    if let Some(val) = args.get(pos + 1) {
        if val.starts_with('-') {
            return Some((1920, 1080));
        }
        if let Some((w, h)) = val.split_once('x') {
            if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) {
                return Some((w, h));
            }
        }
    }
    Some((1920, 1080))
}

fn run_server(args: &[String]) {
    info!("Starting LCN-Server v0.1.0...");

    let headless = args.iter().any(|a| a == "--headless");
    let headless_res = if headless {
        parse_headless_resolution(args)
    } else {
        None
    };

    let _virtual_display = match core::virtual_display::ensure_display(headless_res) {
        Ok(vd) => {
            if let Some(ref vd) = vd {
                info!("Virtual display active: {}", vd.display_string());
            }
            vd
        }
        Err(e) => {
            error!("Failed to set up display: {}", e);
            error!("Hint: install Xvfb (apt install xvfb) or run with an active desktop session");
            return;
        }
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to create tokio runtime");

    rt.block_on(async {
        let mut app = Application::new();
        let cfg = app.settings.get().clone();

        let port = parse_arg(args, "--port")
            .and_then(|s| s.parse().ok())
            .unwrap_or(cfg.port);

        let password = parse_arg(args, "--password")
            .unwrap_or(cfg.host_password.clone());

        let fps = parse_arg(args, "--fps")
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(cfg.capture_fps)
            .clamp(1, 240);

        let monitor = parse_arg(args, "--monitor")
            .and_then(|s| s.parse().ok())
            .unwrap_or(cfg.monitor_index);

        let name = parse_arg(args, "--name")
            .unwrap_or(cfg.device_name.clone());

        info!("Configuration:");
        info!("  Device name: {}", name);
        info!("  Port: {}", port);
        info!("  FPS: {}", fps);
        info!("  Monitor: {}", monitor);
        info!(
            "  Password: {}",
            if password.is_empty() {
                "(none)"
            } else {
                "(set)"
            }
        );
        info!(
            "  Display: {}",
            std::env::var("DISPLAY").unwrap_or_else(|_| "(none)".into())
        );

        {
            let cfg = app.settings.get_mut();
            cfg.port = port;
            cfg.host_password = password.clone();
            cfg.capture_fps = fps;
            cfg.monitor_index = monitor;
            cfg.device_name = name.clone();
        }
        app.update_discovery_name(&name);
        app.enable_host(true);
        app.start_discovery();

        let host = HostService::new(port, &password, &name, fps, monitor);

        if let Err(e) = host.start().await {
            error!("Failed to start host service: {}", e);
            return;
        }

        info!("Server is running. Press Ctrl+C to stop.");

        tokio::signal::ctrl_c()
            .await
            .expect("Failed to listen for Ctrl+C");

        info!("Shutting down...");
        host.stop();
        app.shutdown();
    });
}
