use anyhow::{Context, Result};
use std::process::{Child, Command};
use tracing::{info, warn};

pub struct VirtualDisplay {
    process: Option<Child>,
    display: String,
    width: u32,
    height: u32,
}

impl VirtualDisplay {
    pub fn start(display_num: u32, width: u32, height: u32, depth: u32) -> Result<Self> {
        let display = format!(":{}", display_num);
        let screen_spec = format!("{}x{}x{}", width, height, depth);

        let child = Command::new("Xvfb")
            .args([
                &display,
                "-screen",
                "0",
                &screen_spec,
                "-ac",
                "-nolisten",
                "tcp",
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("Failed to start Xvfb. Is xvfb installed?")?;

        std::thread::sleep(std::time::Duration::from_millis(500));

        std::env::set_var("DISPLAY", &display);

        let disp_name = &display;
        info!(
            "Virtual display started: {} ({}x{}x{}), pid={}",
            disp_name,
            width,
            height,
            depth,
            child.id()
        );

        Ok(Self {
            process: Some(child),
            display,
            width,
            height,
        })
    }

    pub fn find_free_display() -> u32 {
        for num in 99..1000 {
            let lock_path = format!("/tmp/.X{}-lock", num);
            let socket_path = format!("/tmp/.X11-unix/X{}", num);
            if !std::path::Path::new(&lock_path).exists()
                && !std::path::Path::new(&socket_path).exists()
            {
                return num;
            }
        }
        warn!("Could not find free display number in range 99..1000, using 9999");
        9999
    }

    pub fn display_string(&self) -> &str {
        &self.display
    }

    #[allow(dead_code)]
    pub fn resolution(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn shutdown(&mut self) {
        if let Some(ref mut child) = self.process {
            let pid = child.id();
            match child.kill() {
                Ok(()) => {
                    let _ = child.wait();
                    info!("Virtual display {} shut down (pid={})", self.display, pid);
                }
                Err(e) => {
                    warn!("Failed to kill Xvfb (pid={}): {}", pid, e);
                }
            }
        }
        self.process = None;
    }
}

impl Drop for VirtualDisplay {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn try_connect_display(display: &str, xauthority: Option<&str>) -> bool {
    let mut cmd = Command::new("xdpyinfo");
    cmd.env("DISPLAY", display);
    if let Some(auth) = xauthority {
        cmd.env("XAUTHORITY", auth);
    }
    cmd.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    matches!(cmd.status(), Ok(s) if s.success())
}

fn try_find_physical_display() -> Option<(String, String)> {
    let output = Command::new("sh")
        .args([
            "-c",
            "ps aux | grep '[X]org' | grep -oP '(?<=-auth )\\S+'",
        ])
        .output()
        .ok()?;

    let auth_path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if auth_path.is_empty() {
        return None;
    }

    for display_num in 0..10 {
        let display = format!(":{}", display_num);
        let socket = format!("/tmp/.X11-unix/X{}", display_num);
        if std::path::Path::new(&socket).exists()
            && try_connect_display(&display, Some(&auth_path))
        {
            return Some((display, auth_path));
        }
    }
    None
}

pub fn ensure_display(headless_resolution: Option<(u32, u32)>) -> Result<Option<VirtualDisplay>> {
    if let Ok(current) = std::env::var("DISPLAY") {
        if try_connect_display(&current, None) {
            info!("Using existing display: {}", current);
            return Ok(None);
        }
        warn!(
            "DISPLAY is set to '{}' but cannot connect",
            current
        );
    }

    if let Some((phys_display, auth)) = try_find_physical_display() {
        info!(
            "Found physical display {} with auth {}",
            phys_display, auth
        );
        std::env::set_var("DISPLAY", &phys_display);
        std::env::set_var("XAUTHORITY", &auth);
        return Ok(None);
    }

    info!("No accessible display found, starting virtual display (Xvfb)");
    let (w, h) = headless_resolution.unwrap_or((1920, 1080));
    let w = w.clamp(320, 7680);
    let h = h.clamp(240, 4320);
    let display_num = VirtualDisplay::find_free_display();
    let vd = VirtualDisplay::start(display_num, w, h, 24)?;
    Ok(Some(vd))
}
