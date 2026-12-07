//! Pengaturan (kompatibel dengan settings.json versi Python) dan utilitas kecil.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::UdpSocket;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    pub name: String,
    pub res: String,
    pub fps: String,
    pub fullscreen: bool,
    pub audio: bool,
    pub record: bool,
    pub recdir: String,
    pub preset: String,
    pub scale: f64,
    pub speed: String,
    pub scales: HashMap<String, f64>,
    pub share_dir: String,
    pub share_port: u16,
    /// "esp32" atau "usb"
    pub ctl_mode: String,
    /// app iPhone tujuan kirim file lewat kabel
    pub usb_app: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            name: "AirMirror-PC".into(),
            res: "1920x1080".into(),
            fps: "60".into(),
            fullscreen: false,
            audio: true,
            record: false,
            recdir: home().join("Videos").to_string_lossy().into(),
            preset: "iPhone 12/13/14 (390x844)".into(),
            scale: 1.0,
            speed: "Sedang".into(),
            scales: HashMap::new(),
            share_dir: home().join("Downloads").join("AirMirror").to_string_lossy().into(),
            share_port: 8765,
            ctl_mode: "esp32".into(),
            usb_app: String::new(),
        }
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn cfg_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(crate::mirror::here)
        .join("AirMirror")
}

fn cfg_file() -> PathBuf {
    cfg_dir().join("settings.json")
}

pub fn load() -> Config {
    std::fs::read_to_string(cfg_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(c: &Config) {
    let _ = std::fs::create_dir_all(cfg_dir());
    if let Ok(s) = serde_json::to_string_pretty(c) {
        let _ = std::fs::write(cfg_file(), s);
    }
}

/// IP LAN PC ini (tidak ada paket yang benar-benar dikirim).
pub fn local_ip() -> String {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("10.255.255.255:1")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "-".into())
}

pub fn fmt_bytes(n: u64) -> String {
    let f = n as f64;
    if f >= 1e9 {
        format!("{:.2} GB", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.1} MB", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.0} KB", f / 1e3)
    } else {
        format!("{n} B")
    }
}
