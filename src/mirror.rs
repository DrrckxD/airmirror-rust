//! Menjalankan UxPlay (AirPlay receiver) dan membaca log-nya.
use crate::config::{self, Config};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;

pub const MSYS: &str = r"C:\msys64\ucrt64\bin";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const LOG_MAX: usize = 500;

/// Folder tempat AirMirror.exe berada.
pub fn here() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn find_uxplay() -> Option<PathBuf> {
    let h = here();
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut cands = vec![
        h.join("uxplay").join("uxplay.exe"),
        h.join("uxplay.exe"),
        cwd.join("uxplay").join("uxplay.exe"),
        PathBuf::from(MSYS).join("uxplay.exe"),
    ];
    if let Some(path) = std::env::var_os("PATH") {
        cands.extend(std::env::split_paths(&path).map(|d| d.join("uxplay.exe")));
    }
    cands.into_iter().find(|p| p.is_file())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConnState {
    Idle,
    Waiting,
    Streaming,
}

pub struct Mirror {
    child: Option<Child>,
    gen: u64,
    tx: Sender<(u64, String)>,
    rx: Receiver<(u64, String)>,
    pub state: ConnState,
    pub log: VecDeque<String>,
}

impl Mirror {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self { child: None, gen: 0, tx, rx, state: ConnState::Idle, log: VecDeque::new() }
    }

    pub fn log(&mut self, s: impl Into<String>) {
        self.log.push_back(s.into());
        while self.log.len() > LOG_MAX {
            self.log.pop_front();
        }
    }

    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    pub fn start(&mut self, cfg: &Config) -> Result<(), String> {
        let exe = find_uxplay()
            .ok_or("uxplay.exe tidak ditemukan. Taruh di folder 'uxplay' di sebelah AirMirror.exe.")?;
        let args = build_args(cfg)?;
        self.log(format!("> {} {}", exe.display(), args.join(" ")));
        let mut cmd = Command::new(&exe);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        apply_env(&mut cmd, &exe);
        let mut child = cmd.spawn().map_err(|e| format!("Gagal menjalankan uxplay: {e}"))?;
        self.gen += 1;
        if let Some(o) = child.stdout.take() {
            spawn_reader(o, self.gen, self.tx.clone());
        }
        if let Some(e) = child.stderr.take() {
            spawn_reader(e, self.gen, self.tx.clone());
        }
        self.child = Some(child);
        self.state = ConnState::Waiting;
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
        }
    }

    /// Dipanggil tiap frame: ambil baris log baru dan deteksi status koneksi.
    pub fn poll(&mut self) {
        while let Ok((g, line)) = self.rx.try_recv() {
            if g != self.gen {
                continue;
            }
            let low = line.to_lowercase();
            self.log(line);
            if self.child.is_none() {
                continue;
            }
            if low.contains("begin streaming") || low.contains("connection opened") {
                self.state = ConnState::Streaming;
            } else if self.state == ConnState::Streaming
                && (low.contains("connection closed") || low.contains("stopping"))
            {
                self.state = ConnState::Waiting;
            }
        }
        if let Some(c) = &mut self.child {
            if let Ok(Some(st)) = c.try_wait() {
                self.child = None;
                self.state = ConnState::Idle;
                self.log(format!("uxplay berhenti ({st})"));
            }
        }
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn spawn_reader(r: impl Read + Send + 'static, gen: u64, tx: Sender<(u64, String)>) {
    thread::spawn(move || {
        let mut br = BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match br.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let s = String::from_utf8_lossy(&buf).trim_end().to_string();
                    if tx.send((gen, s)).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

fn build_args(cfg: &Config) -> Result<Vec<String>, String> {
    let (w, h) = cfg.res.split_once('x').unwrap_or(("1920", "1080"));
    let name = match cfg.name.trim() {
        "" => "AirMirror-PC",
        n => n,
    };
    let mut a: Vec<String> =
        vec!["-n".into(), name.into(), "-s".into(), format!("{w}x{h}"), "-fps".into(), cfg.fps.clone(), "-nohold".into()];
    if cfg.fullscreen {
        a.push("-fs".into());
    }
    if !cfg.audio {
        a.extend(["-as".into(), "0".into()]);
    }
    if cfg.record {
        let d = match cfg.recdir.trim() {
            "" => config::home().join("Videos"),
            d => PathBuf::from(d),
        };
        std::fs::create_dir_all(&d).map_err(|e| format!("Folder rekaman tidak bisa dibuat: {e}"))?;
        let stamp = chrono::Local::now().format("AirMirror_%Y%m%d_%H%M%S").to_string();
        a.extend(["-mp4".into(), d.join(stamp).to_string_lossy().into()]);
    }
    Ok(a)
}

fn apply_env(cmd: &mut Command, exe: &Path) {
    let exedir = exe.parent().unwrap_or(Path::new("."));
    let path = std::env::var("PATH").unwrap_or_default();
    let plugins = exedir.join("plugins");
    if plugins.is_dir() {
        cmd.env("PATH", format!("{};{}", exedir.display(), path))
            .env("GST_PLUGIN_PATH", &plugins)
            .env("GST_PLUGIN_SYSTEM_PATH", &plugins)
            .env("GST_PLUGIN_SCANNER", exedir.join("gst-plugin-scanner.exe"));
        let _ = std::fs::create_dir_all(config::cfg_dir());
        cmd.env("GST_REGISTRY", config::cfg_dir().join("registry.bin"));
    } else {
        cmd.env("PATH", format!("{};{};{}", exedir.display(), MSYS, path));
        if std::env::var_os("GST_PLUGIN_PATH").is_none() {
            let gst = Path::new(MSYS).parent().unwrap_or(Path::new(MSYS)).join("lib").join("gstreamer-1.0");
            cmd.env("GST_PLUGIN_PATH", gst);
        }
    }
}
