//! Jendela utama: tab Mirror, Kontrol, dan Pindah Data.
use crate::config::{self, fmt_bytes, Config};
use crate::glass::{self, *};
use crate::mirror::{self, ConnState, Mirror};
use crate::phone::{self, Cmd, PhoneCtl};
use crate::transfer::{self, AState, Kind};
use crate::usb::{self, Usb, WdaState};
use crate::{screen, win};
use eframe::egui::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TAB_MIRROR: usize = 0;
const TAB_CONTROL: usize = 1;
const TAB_DATA: usize = 2;

pub struct App {
    cfg: Config,
    dirty: bool,
    tab: usize,
    t0: Instant,
    blob: TextureHandle,
    mirror: Mirror,
    phone: PhoneCtl,
    hook: Option<&'static win::HookShared>,
    ctl_on: bool,
    video_rect: Option<[f64; 4]>,
    last_tick: Instant,
    ip: String,
    alert: Option<(String, String)>,
    toast: Option<(String, Instant)>,
    xfer: Arc<transfer::Shared>,
    server: Option<transfer::Server>,
    qr: Option<TextureHandle>,
    pc_text: String,
    show_log: bool,
    usb: Usb,
    /// jendela "Layar iPhone (kabel)"
    view: Option<screen::Stream>,
    view_tex: Option<TextureHandle>,
    view_seq: u64,
    view_drag: bool,
    /// jendela "Pilih foto & video"
    picker: bool,
    picker_sel: HashSet<String>,
    picker_filter: String,
    picker_live: bool,
    picker_last: Option<usize>,
    picker_rev: u64,
    picker_was_importing: bool,
    thumbs: HashMap<String, Option<TextureHandle>>,
    /// foto/video yang sedang dipratinjau (path iPhone) dan gambar besarnya
    preview: Option<String>,
    preview_tex: Option<(String, Option<TextureHandle>)>,
    #[cfg(debug_assertions)]
    script: Option<crate::uitest::Script>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        glass::install_fonts(&cc.egui_ctx);
        glass::install_style(&cc.egui_ctx);
        let cfg = config::load();
        let xfer = transfer::Shared::new(PathBuf::from(&cfg.share_dir), cfg.name.clone());
        let mut app = Self {
            blob: glass::blob_texture(&cc.egui_ctx),
            dirty: false,
            tab: TAB_MIRROR,
            t0: Instant::now(),
            mirror: Mirror::new(),
            phone: PhoneCtl::new(),
            hook: None,
            ctl_on: false,
            video_rect: None,
            last_tick: Instant::now(),
            ip: config::local_ip(),
            alert: None,
            toast: None,
            xfer,
            server: None,
            qr: None,
            pc_text: String::new(),
            show_log: false,
            usb: Usb::new(),
            view: None,
            view_tex: None,
            view_seq: 0,
            view_drag: false,
            picker: false,
            picker_sel: HashSet::new(),
            picker_filter: "all".into(),
            picker_live: false,
            picker_last: None,
            picker_rev: u64::MAX,
            picker_was_importing: false,
            thumbs: HashMap::new(),
            preview: None,
            preview_tex: None,
            #[cfg(debug_assertions)]
            script: crate::uitest::Script::from_args(),
            cfg,
        };
        app.push_params();
        app.phone.send(Cmd::Backend(app.usb_mode()));
        if mirror::find_uxplay().is_none() {
            app.mirror.log("uxplay.exe tidak ditemukan. Taruh di folder 'uxplay' di sebelah AirMirror.exe.");
            app.show_log = true;
        }
        for a in std::env::args() {
            match a.as_str() {
                "--autostart" => app.toggle_mirror(),
                "--tab=Kontrol" => app.tab = TAB_CONTROL,
                #[cfg(debug_assertions)]
                "--demo-gallery" | "--demo-preview" => {
                    // hanya build debug: isi galeri contoh untuk mengecek tampilan tanpa iPhone
                    let thumb = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/testdata/frame.jpg");
                    let items = (0..40)
                        .map(|i| usb::Item {
                            remote: format!("/DCIM/100APPLE/IMG_{:04}.HEIC", 200 - i),
                            dir: "100APPLE".into(),
                            name: format!("IMG_{:04}.HEIC", 200 - i),
                            video: i % 7 == 3,
                            live: (i % 5 == 1).then(|| format!("/DCIM/100APPLE/IMG_{:04}.MOV", 200 - i)),
                            on_pc: i >= 30,
                            thumb: (i % 9 != 4).then(|| thumb.clone()),
                        })
                        .collect();
                    *app.usb.sh.gallery.lock().unwrap() = items;
                    app.picker = true;
                    app.picker_sel.insert("/DCIM/100APPLE/IMG_0199.HEIC".into());
                    app.picker_sel.insert("/DCIM/100APPLE/IMG_0197.HEIC".into());
                    if a == "--demo-preview" {
                        app.preview = Some("/DCIM/100APPLE/IMG_0197.HEIC".into());
                    }
                }
                "--tab=Kabel" => {
                    app.tab = TAB_CONTROL;
                    app.cfg.ctl_mode = "usb".into();
                    app.phone.send(Cmd::Backend(true));
                }
                "--tab=Data" | "--tab=Pindah" => app.tab = TAB_DATA,
                "--share" => {
                    app.tab = TAB_DATA;
                    app.set_share(&cc.egui_ctx, true);
                }
                _ => {}
            }
        }
        app
    }

    fn alert(&mut self, t: &str, m: impl Into<String>) {
        self.alert = Some((t.into(), m.into()));
    }

    fn toast(&mut self, m: &str) {
        self.toast = Some((m.into(), Instant::now()));
    }

    fn usb_mode(&self) -> bool {
        self.cfg.ctl_mode == "usb"
    }

    fn push_params(&self) {
        let (w, h) = phone::preset_size(&self.cfg.preset);
        self.phone.send(Cmd::Params { w, h, scale: self.cfg.scale, speed: self.cfg.speed.clone() });
    }

    fn set_share(&mut self, ctx: &Context, on: bool) {
        self.server = None;
        self.qr = None;
        if !on {
            return;
        }
        *self.xfer.dir.lock().unwrap() = PathBuf::from(&self.cfg.share_dir);
        *self.xfer.device.lock().unwrap() = self.cfg.name.clone();
        match transfer::Server::start(self.xfer.clone(), self.cfg.share_port) {
            Ok(s) => {
                self.qr = transfer::qr_image(&s.url).map(|img| ctx.load_texture("qr", img, TextureOptions::NEAREST));
                self.mirror.log(format!("Berbagi Wi-Fi aktif: {}", s.url));
                eprintln!("share-url {}", s.url);
                self.server = Some(s);
            }
            Err(e) => self.alert("Pindah Data", e),
        }
    }

    fn toggle_mirror(&mut self) {
        if self.mirror.running() {
            self.mirror.stop();
            return;
        }
        config::save(&self.cfg);
        self.ip = config::local_ip();
        if let Err(e) = self.mirror.start(&self.cfg) {
            self.mirror.log(e.clone());
            self.alert("AirMirror", e);
        }
    }

    /// Tiap 250 ms: lacak posisi video di jendela uxplay untuk hook mouse.
    fn tick(&mut self) {
        if self.last_tick.elapsed() < Duration::from_millis(240) {
            return;
        }
        self.last_tick = Instant::now();
        let (w, h) = phone::preset_size(&self.cfg.preset);
        let pid = self.mirror.pid();
        self.video_rect = pid.and_then(|p| win::video_rect(p, w / h));
        if let Some(hk) = self.hook {
            *hk.rect.lock().unwrap() = self.video_rect;
            hk.pid.store(pid.unwrap_or(0), SeqCst);
        }
        let sh = &self.phone.shared;
        if let Some((t, m)) = sh.alert.lock().unwrap().take() {
            self.alert = Some((t, m));
        }
        if let Some(s) = sh.cal_scale.lock().unwrap().take() {
            self.cfg.scale = s.clamp(0.1, 6.0);
            self.cfg.scales.insert(self.cfg.speed.clone(), self.cfg.scale);
            self.dirty = true;
            self.push_params();
        }
        if let Some(a) = self.usb.sh.alert.lock().unwrap().take() {
            self.alert = Some(a);
        }
        self.usb.check_wda();
    }

    // ---------- header ----------
    fn header(&mut self, ui: &mut Ui) {
        ui.add_space(26.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("AirMirror").font(sb(32.0)).color(TEXT));
                let sub = match self.tab {
                    TAB_CONTROL => "Kendalikan iPhone dari PC",
                    TAB_DATA => "Pindah data lewat Wi-Fi atau kabel",
                    _ => "iPhone ke Windows, tanpa kabel",
                };
                ui.label(RichText::new(sub).font(body(15.0)).color(muted()));
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let (txt, col) = match self.mirror.state {
                    ConnState::Streaming => ("LIVE", GREEN),
                    ConnState::Waiting => ("SIAP", AMBER),
                    ConnState::Idle => return,
                };
                ui.add_space(4.0);
                let g = ui.painter().layout_no_wrap(txt.into(), sb(12.0), col);
                let size = g.size() + vec2(30.0, 12.0);
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                let r = r.translate(vec2(0.0, 10.0));
                ui.painter().rect_filled(r, size.y / 2.0, col.gamma_multiply(0.2));
                ui.painter().circle_filled(r.left_center() + vec2(11.0, 0.0), 3.5, col);
                ui.painter().galley(r.left_center() + vec2(19.0, -g.size().y / 2.0), g, col);
            });
        });
        ui.add_space(16.0);
    }

    // ---------- tab Mirror ----------
    fn ui_mirror(&mut self, d: &mut Deck) {
        let (dot, status, sub, btn, btn_col) = match self.mirror.state {
            ConnState::Idle => (muted(), "Tidak aktif", "Tekan Mulai untuk membuat PC ini terlihat di iPhone.", "Mulai", BLUE_FILL),
            ConnState::Waiting => (AMBER, "Menunggu iPhone", "Siap. Pilih perangkat ini di Screen Mirroring.", "Berhenti", RED_FILL),
            ConnState::Streaming => (GREEN, "Terhubung", "iPhone sedang di-mirror.", "Berhenti", RED_FILL),
        };
        let mut clicked = false;
        card(d.ui(), |ui| {
            ui.horizontal(|ui| {
                status_dot(ui, dot);
                ui.label(RichText::new(status).font(sb(21.0)).color(TEXT));
            });
            ui.label(RichText::new(sub).font(body(14.0)).color(muted()));
            ui.add_space(6.0);
            clicked = button(ui, btn, btn_col, true).clicked();
        });
        if clicked {
            self.toggle_mirror();
        }

        let name = match self.cfg.name.trim() {
            "" => "AirMirror-PC".to_string(),
            n => n.to_string(),
        };
        card(d.ui(), |ui| {
            title(ui, "Cara menyambung");
            for (i, s) in [
                "Pastikan iPhone dan PC di Wi-Fi yang sama.".to_string(),
                "Di iPhone buka Control Center, lalu Screen Mirroring.".to_string(),
                format!("Pilih \"{name}\"."),
            ]
            .iter()
            .enumerate()
            {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 11.0, Color32::from_black_alpha(110));
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, (i + 1).to_string(), sb(12.0), TEXT);
                    wrapped(ui, RichText::new(s).font(body(14.0)).color(TEXT));
                });
            }
            note(ui, &format!("IP PC ini: {}", self.ip));
        });

        let mut pick_dir = false;
        card(d.ui(), |ui| {
            title(ui, "Pengaturan");
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.set_min_height(38.0);
                let name = label(ui, "Nama perangkat");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let r = ui
                        .add(TextEdit::singleline(&mut self.cfg.name).desired_width(190.0).margin(vec2(10.0, 7.0)))
                        .labelled_by(name.id);
                    if r.changed() {
                        self.dirty = true;
                        *self.xfer.device.lock().unwrap() = self.cfg.name.clone();
                    }
                });
            });
            sep(ui);
            label(ui, "Resolusi");
            let w = ui.available_width();
            self.dirty |= segmented(
                ui,
                "res",
                &mut self.cfg.res,
                &[("1280x720", "720p"), ("1920x1080", "1080p"), ("2560x1440", "1440p")],
                w,
            );
            ui.add_space(4.0);
            sep(ui);
            row(ui, "Frame rate", |ui| {
                self.dirty |= segmented(ui, "fps", &mut self.cfg.fps, &[("30", "30 fps"), ("60", "60 fps")], 150.0);
            });
            sep(ui);
            row(ui, "Fullscreen", |ui| self.dirty |= toggle(ui, "Fullscreen", &mut self.cfg.fullscreen).changed());
            sep(ui);
            row(ui, "Suara", |ui| self.dirty |= toggle(ui, "Suara", &mut self.cfg.audio).changed());
            sep(ui);
            row(ui, "Rekam ke MP4", |ui| self.dirty |= toggle(ui, "Rekam ke MP4", &mut self.cfg.record).changed());
            if self.cfg.record {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.cfg.recdir).font(body(13.0)).color(muted()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| pick_dir = chip(ui, "Pilih").clicked());
                });
            }
            if self.mirror.running() {
                note(ui, "Perubahan berlaku saat mirroring dimulai ulang.");
            }
        });
        if pick_dir {
            if let Some(d) = rfd::FileDialog::new().set_directory(&self.cfg.recdir).pick_folder() {
                self.cfg.recdir = d.to_string_lossy().into();
                self.dirty = true;
            }
        }

        card(d.ui(), |ui| {
            ui.horizontal(|ui| {
                title(ui, "Log");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chip(ui, if self.show_log { "Sembunyikan" } else { "Tampilkan" }).clicked() {
                        self.show_log = !self.show_log;
                    }
                    if self.show_log && chip(ui, "Bersihkan").clicked() {
                        self.mirror.log.clear();
                    }
                });
            });
            if self.show_log {
                Frame::none().fill(Color32::from_black_alpha(60)).rounding(12.0).inner_margin(10.0).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.push_id("log", |ui| {
                        ScrollArea::vertical().max_height(180.0).stick_to_bottom(true).auto_shrink([false, true]).show(
                            ui,
                            |ui| {
                                let text = self.mirror.log.iter().cloned().collect::<Vec<_>>().join("\n");
                                let text = if text.is_empty() { "(kosong)".to_string() } else { text };
                                ui.label(RichText::new(text).monospace().size(11.0).color(rgba(235, 235, 245, 170)));
                            },
                        );
                    });
                });
            }
        });
    }

    // ---------- tab Kontrol ----------
    fn ui_control(&mut self, d: &mut Deck) {
        let mut changed = false;
        card(d.ui(), |ui| {
            title(ui, "Metode kontrol");
            let w = ui.available_width();
            changed = segmented(ui, "ctl_mode", &mut self.cfg.ctl_mode, &[("esp32", "ESP32 (Bluetooth)"), ("usb", "Kabel USB")], w);
            note(
                ui,
                if self.usb_mode() {
                    "Lewat kabel: tap tepat tanpa kalibrasi, bisa mengetik, dan layar iPhone bisa tampil lewat kabel. Butuh setup sekali."
                } else {
                    "Lewat ESP32: iPhone melihatnya sebagai mouse Bluetooth (AssistiveTouch)."
                },
            );
        });
        if changed {
            self.dirty = true;
            self.phone.send(Cmd::Backend(self.usb_mode()));
            if !self.usb_mode() {
                self.view = None;
            }
        }
        if self.usb_mode() {
            self.ui_control_usb(d);
        } else {
            self.ui_control_esp32(d);
        }
    }

    fn set_hook(&mut self, on: bool) {
        self.ctl_on = on;
        if on && self.hook.is_none() {
            self.hook = Some(win::install_hook(self.phone.tx.clone()));
        }
        if let Some(h) = self.hook {
            h.enabled.store(on, SeqCst);
        }
    }

    fn ui_control_usb(&mut self, d: &mut Deck) {
        let sh = self.usb.sh.clone();
        let dev = sh.device();
        let err = sh.list_error.lock().unwrap().clone();
        let state = sh.wda_state();
        let step = sh.wda_step.lock().unwrap().clone();
        let mut start = false;
        let mut stop = false;
        let mut open_view = false;
        let mut hook_changed = false;
        card(d.ui(), |ui| {
            title(ui, "iPhone lewat kabel");
            ui.horizontal(|ui| {
                status_dot(ui, if dev.is_some() { GREEN } else { white(90) });
                let t = match &dev {
                    Some(d) => format!("{} · iOS {}", d.name, d.version),
                    None => "Belum ada iPhone tersambung".into(),
                };
                wrapped(ui, RichText::new(t).font(body(14.5)).color(if dev.is_some() { TEXT } else { muted() }));
            });
            if dev.is_none() && !err.is_empty() {
                note(ui, &err);
            }
            ui.horizontal(|ui| {
                let (c, t) = match state {
                    WdaState::Running => (GREEN, "WebDriverAgent berjalan".to_string()),
                    WdaState::Starting => (AMBER, if step.is_empty() { "Memulai...".to_string() } else { step.clone() }),
                    WdaState::Off => (white(90), "WebDriverAgent belum berjalan".to_string()),
                };
                status_dot(ui, c);
                wrapped(ui, RichText::new(t).font(body(14.5)).color(if state == WdaState::Off { muted() } else { TEXT }));
            });
            ui.add_space(4.0);
            match state {
                WdaState::Off => start = button(ui, "Mulai kontrol kabel", BLUE_FILL, dev.is_some()).clicked(),
                WdaState::Starting => {
                    button(ui, "Memulai...", BLUE_FILL, false);
                }
                WdaState::Running => {
                    open_view = button(ui, "Buka layar iPhone", BLUE_FILL, true).clicked();
                    ui.add_space(2.0);
                    stop = button2(ui, "Hentikan", true).clicked();
                }
            }
        });
        if start {
            self.usb.start_wda();
        }
        if stop {
            self.usb.stop_wda();
            self.view = None;
        }
        if open_view {
            self.view = Some(screen::Stream::start());
        }

        let running = state == WdaState::Running;
        card(d.ui(), |ui| {
            title(ui, "Kendalikan");
            row(ui, "Klik di jendela AirPlay", |ui| hook_changed = toggle(ui, "Klik di jendela AirPlay", &mut self.ctl_on).changed());
            note(ui, "Klik, geser, dan scroll di jendela mirror AirPlay diteruskan ke iPhone lewat kabel. Atau pakai \"Buka layar iPhone\" yang tidak butuh AirPlay/Wi-Fi.");
            ui.add_space(4.0);
            ui.columns(2, |c| {
                if button2(&mut c[0], "Home", running).clicked() {
                    self.phone.send(Cmd::Home);
                }
                if button2(&mut c[1], "Tes: tap di tengah", running).clicked() {
                    self.phone.send(Cmd::TestTap);
                }
            });
        });
        if hook_changed {
            let on = self.ctl_on;
            self.set_hook(on);
        }

        let mut devmode = false;
        let mut open_tools = false;
        card(d.ui(), |ui| {
            title(ui, "Setup sekali (kabel)");
            for s in [
                "1. Pasang iTunes dan iCloud versi web dari apple.com (bukan Microsoft Store), colok iPhone, buka kuncinya, lalu ketuk \"Percayai\".",
                "2. Pasang Sideloadly (sideloadly.io). Tarik file WebDriverAgentRunner.ipa dari folder tools ke Sideloadly, masuk dengan Apple ID-mu, lalu Start.",
                "3. Di iPhone: Settings > General > VPN & Device Management, percayai Apple ID-mu.",
                "4. Nyalakan Developer Mode (tombol di bawah), lalu restart iPhone.",
                "Apple ID gratis: tanda tangan berlaku 7 hari, ulangi langkah 2 kalau WebDriverAgent tidak mau jalan.",
            ] {
                ui.label(RichText::new(s).font(body(13.5)).color(rgba(235, 235, 245, 210)));
            }
            ui.add_space(4.0);
            ui.columns(2, |c| {
                open_tools = button2(&mut c[0], "Buka folder tools", true).clicked();
                devmode = button2(&mut c[1], "Developer Mode", dev.is_some()).clicked();
            });
        });
        if devmode {
            self.usb.reveal_devmode();
        }
        if open_tools {
            match usb::tools_dir() {
                Some(d) => {
                    let _ = std::process::Command::new("explorer").arg(d).spawn();
                }
                None => self.alert("Kontrol kabel", "Folder tools (berisi ios.exe) tidak ditemukan di sebelah AirMirror.exe."),
            }
        }
    }

    fn ui_data_usb(&mut self, d: &mut Deck) {
        let sh = self.usb.sh.clone();
        let dev = sh.device();
        let importing = sh.importing.load(SeqCst);
        let pushing = sh.pushing.load(SeqCst);
        let loading = sh.apps_loading.load(SeqCst);
        let progress = sh.progress.lock().unwrap().clone();
        let apps = sh.apps.lock().unwrap().clone();
        let has_tool = usb::ios_exe().is_some();
        let (mut import, mut cancel, mut load, mut push, mut pick) = (false, false, false, false, false);
        card(d.ui(), |ui| {
            title(ui, "Lewat kabel USB");
            ui.horizontal(|ui| {
                status_dot(ui, if dev.is_some() { GREEN } else { white(90) });
                let t = match &dev {
                    Some(d) => format!("{} · iOS {}", d.name, d.version),
                    None if !has_tool => "go-ios tidak ditemukan di folder tools".into(),
                    None => "Colok iPhone, buka kunci, ketuk \"Percayai\"".into(),
                };
                wrapped(ui, RichText::new(t).font(body(14.5)).color(if dev.is_some() { TEXT } else { muted() }));
            });
            if dev.is_none() {
                let e = sh.list_error.lock().unwrap().clone();
                if !e.is_empty() {
                    note(ui, &e);
                }
            }
            note(ui, "Lebih cepat dari Wi-Fi dan tidak butuh jaringan.");
            ui.add_space(4.0);
            if importing {
                ui.label(RichText::new(if progress.is_empty() { "Menyalin..." } else { &progress }).font(body(13.5)).color(TEXT));
                progress_spin(ui, self.t0.elapsed().as_secs_f32());
                cancel = button2(ui, "Batalkan", true).clicked();
            } else {
                pick = button(ui, "Pilih foto & video...", BLUE_FILL, dev.is_some()).clicked();
                ui.add_space(2.0);
                import = button2(ui, "Salin semua yang belum ada di PC", dev.is_some()).clicked();
            }
            note(ui, "Disalin ke folder berbagi > subfolder nama iPhone. File yang sudah ada di PC dilewati.");
            ui.add_space(6.0);
            sep(ui);
            ui.label(RichText::new("KIRIM FILE KE APP IPHONE").font(body(12.0)).color(muted()));
            if apps.is_empty() {
                note(ui, "File masuk ke app yang mendukung berbagi file (misalnya VLC, Documents) dan muncul di app Files > Di iPhone saya.");
                load = button2(ui, if loading { "Memuat daftar app..." } else { "Muat daftar app" }, dev.is_some() && !loading).clicked();
            } else {
                note(ui, &format!("{} app bisa menerima file. Pilih satu:", apps.len()));
                ui.push_id("usb_apps", |ui| {
                    ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                        for (id, name) in &apps {
                            if check_row(ui, name, self.cfg.usb_app == *id).clicked() {
                                self.cfg.usb_app = id.clone();
                                self.dirty = true;
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                let ok = dev.is_some() && !pushing && apps.iter().any(|a| a.0 == self.cfg.usb_app);
                let t = if pushing { if progress.is_empty() { "Mengirim..." } else { &progress } } else { "Pilih file & kirim..." };
                push = button2(ui, t, ok).clicked();
            }
        });
        if import {
            self.usb.import_photos(self.usb_dest(), self.xfer.clone(), None);
        }
        if pick {
            self.picker = true;
            self.picker_sel.clear();
            self.picker_last = None;
            self.thumbs.clear();
            self.usb.sh.gallery.lock().unwrap().clear();
            self.usb.load_gallery(self.usb_dest());
        }
        if cancel {
            sh.cancel.store(true, SeqCst);
        }
        if load {
            self.usb.load_apps();
        }
        if push {
            if let Some(files) = rfd::FileDialog::new().set_title("Pilih file untuk dikirim ke iPhone").pick_files() {
                self.usb.push_files(self.cfg.usb_app.clone(), files, self.xfer.clone());
            }
        }
    }

    /// Folder tujuan salinan dari iPhone: <folder berbagi>\<nama iPhone>.
    fn usb_dest(&self) -> PathBuf {
        let name = self.usb.sh.device().map(|d| d.name).unwrap_or_else(|| "iPhone".into());
        PathBuf::from(&self.cfg.share_dir).join(transfer::sanitize(&name))
    }

    // ---------- jendela "Pilih foto & video" ----------
    fn ui_picker(&mut self, ctx: &Context) {
        if !self.picker {
            return;
        }
        let sh = self.usb.sh.clone();
        let rev = sh.gallery_rev.load(SeqCst);
        let importing = sh.importing.load(SeqCst);
        // thumbnail baru datang: coba lagi yang tadinya belum ada
        if rev != self.picker_rev {
            self.picker_rev = rev;
            self.thumbs.retain(|_, t| t.is_some());
        }
        // salinan selesai: tandai yang sudah ada di PC
        if self.picker_was_importing && !importing {
            let dest = self.usb_dest();
            for it in sh.gallery.lock().unwrap().iter_mut() {
                it.on_pc = std::fs::metadata(dest.join(&it.dir).join(&it.name)).map(|m| m.len() > 0).unwrap_or(false);
            }
            self.picker_sel.retain(|r| {
                !sh.gallery.lock().unwrap().iter().any(|i| &i.remote == r && i.on_pc)
            });
        }
        self.picker_was_importing = importing;

        let all = sh.gallery.lock().unwrap().clone();
        let items: Vec<&usb::Item> = all
            .iter()
            .filter(|i| match self.picker_filter.as_str() {
                "photo" => !i.video,
                "video" => i.video,
                "new" => !i.on_pc,
                _ => true,
            })
            .collect();
        let loading = sh.gallery_loading.load(SeqCst);
        let msg = sh.gallery_msg.lock().unwrap().clone();
        let progress = sh.progress.lock().unwrap().clone();
        let n_sel = self.picker_sel.len();
        let mut close = false;
        let mut copy = false;
        let mut select_all = false;
        let mut clear = false;
        let mut clicked: Option<(usize, bool)> = None;
        let mut open_preview: Option<usize> = None;
        let mut pv: Option<Pv> = None;
        let preview_idx = self.preview.as_ref().and_then(|r| items.iter().position(|i| &i.remote == r));
        if preview_idx.is_none() {
            self.preview = None;
        }
        if let Some(i) = preview_idx {
            let it = items[i];
            if self.preview_tex.as_ref().map(|t| &t.0) != Some(&it.remote) {
                let tex = it
                    .thumb
                    .as_ref()
                    .and_then(|t| usb::find_thumb_large(t))
                    .and_then(|p| screen::load_thumb(&p, 2048))
                    .map(|img| ctx.load_texture("preview", img, TextureOptions::LINEAR));
                self.preview_tex = Some((it.remote.clone(), tex));
            }
        }
        let opening = sh.opening.load(SeqCst);
        let mut budget = 16; // thumbnail yang di-decode per frame
        let bg = Color32::from_rgb(20, 20, 20);

        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("usb_picker"),
            ViewportBuilder::default()
                .with_title("Pilih foto & video")
                .with_inner_size([940.0, 740.0])
                .with_min_inner_size([520.0, 420.0]),
            |ctx, _| {
                TopBottomPanel::top("pk_top").frame(Frame::none().fill(bg).inner_margin(Margin::symmetric(18.0, 14.0))).show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Pilih foto & video").font(sb(22.0)).color(TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            clear = chip(ui, "Kosongkan").clicked();
                            select_all = chip(ui, "Pilih semua").clicked();
                        });
                    });
                    ui.add_space(6.0);
                    let w = ui.available_width().min(460.0);
                    segmented(
                        ui,
                        "pk_filter",
                        &mut self.picker_filter,
                        &[("all", "Semua"), ("photo", "Foto"), ("video", "Video"), ("new", "Belum di PC")],
                        w,
                    );
                    let info = if loading && msg.is_empty() { "Memuat..." } else { &msg };
                    let count = format!("{} item{}", items.len(), if info.is_empty() { String::new() } else { format!(" · {info}") });
                    ui.label(RichText::new(count).font(body(12.5)).color(muted()));
                });
                TopBottomPanel::bottom("pk_bottom").frame(Frame::none().fill(bg).inner_margin(Margin::symmetric(18.0, 12.0))).show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if importing {
                            ui.label(RichText::new(if progress.is_empty() { "Menyalin..." } else { &progress }).font(body(14.0)).color(TEXT));
                        } else {
                            ui.label(RichText::new(format!("{n_sel} dipilih")).font(sb(15.0)).color(TEXT));
                            ui.add_space(14.0);
                            toggle(ui, "Ikut video Live Photo", &mut self.picker_live);
                            ui.label(RichText::new("Ikut video Live Photo").font(body(13.5)).color(muted()));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let t = if importing { "Menyalin...".to_string() } else { format!("Salin {n_sel} ke PC") };
                            copy = button_sized(ui, &t, BLUE_FILL, n_sel > 0 && !importing, 200.0, 44.0, 15.0).clicked();
                        });
                    });
                });
                CentralPanel::default().frame(Frame::none().fill(Color32::from_rgb(12, 12, 12)).inner_margin(Margin::same(12.0))).show(ctx, |ui| {
                    if let Some(pi) = preview_idx {
                        let tex = self.preview_tex.as_ref().and_then(|t| t.1.clone());
                        let sel = self.picker_sel.contains(&items[pi].remote);
                        pv = preview_ui(ui, items[pi], tex.as_ref(), sel, pi, items.len(), opening);
                        return;
                    }
                    if items.is_empty() {
                        ui.centered_and_justified(|ui| {
                            let t = if loading { "Membaca isi iPhone..." } else if msg.is_empty() { "Tidak ada foto atau video." } else { &msg };
                            ui.label(RichText::new(t).font(body(15.0)).color(muted()));
                        });
                        return;
                    }
                    let (cell, gap) = (124.0f32, 6.0f32);
                    let cols = (((ui.available_width() + gap) / (cell + gap)).floor() as usize).max(1);
                    let rows = (items.len() + cols - 1) / cols;
                    ui.spacing_mut().item_spacing = vec2(gap, gap);
                    let shift = ui.input(|i| i.modifiers.shift);
                    ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, cell, rows, |ui, range| {
                        for row in range {
                            ui.horizontal(|ui| {
                                for c in 0..cols {
                                    let idx = row * cols + c;
                                    let Some(it) = items.get(idx) else { break };
                                    let sel = self.picker_sel.contains(&it.remote);
                                    // muat thumbnail hanya untuk sel yang terlihat
                                    if !self.thumbs.contains_key(&it.remote) && budget > 0 {
                                        if let Some(p) = &it.thumb {
                                            budget -= 1;
                                            let t = screen::load_thumb(p, 256)
                                                .map(|img| ctx.load_texture(format!("th:{}", it.remote), img, TextureOptions::LINEAR));
                                            self.thumbs.insert(it.remote.clone(), t);
                                        }
                                    }
                                    let tex = self.thumbs.get(&it.remote).cloned().flatten();
                                    let (resp, view) = picker_cell(ui, it, tex.as_ref(), sel, cell);
                                    if view || resp.double_clicked() {
                                        open_preview = Some(idx);
                                    } else if resp.clicked() {
                                        clicked = Some((idx, shift));
                                    }
                                }
                            });
                        }
                    });
                });
                if ctx.input(|i| i.viewport().close_requested()) {
                    close = true;
                }
                ctx.request_repaint_after(Duration::from_millis(if loading || importing || budget == 0 { 60 } else { 400 }));
            },
        );

        if let Some(i) = open_preview {
            self.preview = Some(items[i].remote.clone());
        }
        if let (Some(a), Some(pi)) = (pv, preview_idx) {
            let it = items[pi];
            match a {
                Pv::Close => self.preview = None,
                Pv::Prev if pi > 0 => self.preview = Some(items[pi - 1].remote.clone()),
                Pv::Next if pi + 1 < items.len() => self.preview = Some(items[pi + 1].remote.clone()),
                Pv::Toggle => {
                    if !self.picker_sel.remove(&it.remote) {
                        self.picker_sel.insert(it.remote.clone());
                    }
                }
                Pv::Open => self.usb.open_original(it.clone(), self.usb_dest()),
                _ => {}
            }
        }
        if let Some((idx, shift)) = clicked {
            match (shift, self.picker_last) {
                (true, Some(last)) => {
                    let (a, b) = (last.min(idx), last.max(idx));
                    for it in &items[a..=b.min(items.len() - 1)] {
                        self.picker_sel.insert(it.remote.clone());
                    }
                }
                _ => {
                    let r = &items[idx].remote;
                    if !self.picker_sel.remove(r) {
                        self.picker_sel.insert(r.clone());
                    }
                }
            }
            self.picker_last = Some(idx);
        }
        if select_all {
            self.picker_sel.extend(items.iter().map(|i| i.remote.clone()));
        }
        if clear {
            self.picker_sel.clear();
        }
        if copy {
            let mut list = Vec::new();
            for it in all.iter().filter(|i| self.picker_sel.contains(&i.remote)) {
                list.push(it.remote.clone());
                if self.picker_live {
                    if let Some(l) = &it.live {
                        list.push(l.clone());
                    }
                }
            }
            self.usb.import_photos(self.usb_dest(), self.xfer.clone(), Some(list));
        }
        if close {
            self.picker = false;
            self.thumbs.clear();
            self.preview = None;
            self.preview_tex = None;
        }
    }

    // ---------- jendela "Layar iPhone (kabel)" ----------
    fn ui_view(&mut self, ctx: &Context) {
        let Some(stream) = &self.view else { return };
        let sh = stream.sh.clone();
        let seq = sh.seq.load(SeqCst);
        if seq != self.view_seq {
            self.view_seq = seq;
            if let Some(img) = sh.frame.lock().unwrap().take() {
                match &mut self.view_tex {
                    Some(t) => t.set(img, TextureOptions::LINEAR),
                    None => self.view_tex = Some(ctx.load_texture("usb_screen", img, TextureOptions::LINEAR)),
                }
            }
        }
        let status = sh.status.lock().unwrap().clone();
        let tex = self.view_tex.clone();
        let mut close = false;
        let mut cmds: Vec<Cmd> = Vec::new();
        let mut drag = self.view_drag;
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("usb_screen"),
            ViewportBuilder::default().with_title("Layar iPhone (kabel)").with_inner_size([400.0, 820.0]).with_min_inner_size([240.0, 400.0]),
            |ctx, _class| {
                CentralPanel::default().frame(Frame::none().fill(Color32::from_rgb(10, 10, 10))).show(ctx, |ui| {
                    let full = ui.available_rect_before_wrap();
                    let bar_h = 52.0;
                    let area = Rect::from_min_max(full.min, pos2(full.max.x, full.max.y - bar_h));
                    let resp = ui.allocate_rect(area, Sense::click_and_drag());
                    let mut img_rect = None;
                    if let Some(t) = &tex {
                        let s = t.size_vec2();
                        let k = (area.width() / s.x).min(area.height() / s.y);
                        let r = Rect::from_center_size(area.center(), s * k);
                        ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        img_rect = Some(r);
                    } else {
                        let msg = if status.is_empty() { "Menunggu gambar..." } else { &status };
                        ui.painter().text(area.center(), Align2::CENTER_CENTER, msg, body(14.0), muted());
                    }
                    if let (Some(r), Some(p)) = (img_rect, resp.interact_pointer_pos().or(resp.hover_pos())) {
                        let f = ((p.x - r.left()) / r.width(), (p.y - r.top()) / r.height());
                        let (fx, fy) = (f.0 as f64, f.1 as f64);
                        let inside = r.contains(p);
                        let (pressed, down, released) =
                            ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released()));
                        if pressed && inside {
                            drag = true;
                            cmds.push(Cmd::Press(fx, fy));
                        } else if drag && down && resp.dragged() {
                            cmds.push(Cmd::DragTo(fx.clamp(0.0, 1.0), fy.clamp(0.0, 1.0)));
                        } else if drag && released {
                            drag = false;
                            cmds.push(Cmd::DragTo(fx.clamp(0.0, 1.0), fy.clamp(0.0, 1.0)));
                            cmds.push(Cmd::Release);
                        }
                        let wheel = ui.input(|i| i.raw_scroll_delta.y);
                        if inside && wheel.abs() > 0.5 {
                            cmds.push(Cmd::Scroll(if wheel > 0.0 { 1 } else { -1 }));
                        }
                    }
                    // ketikan keyboard PC diteruskan ke iPhone
                    let typed: String = ui.input(|i| {
                        let mut s = String::new();
                        for e in &i.events {
                            match e {
                                Event::Text(t) => s.push_str(t),
                                Event::Key { key: Key::Enter, pressed: true, .. } => s.push('\n'),
                                Event::Key { key: Key::Backspace, pressed: true, .. } => s.push('\u{8}'),
                                _ => {}
                            }
                        }
                        s
                    });
                    if !typed.is_empty() {
                        cmds.push(Cmd::Type(typed));
                    }
                    // bar bawah
                    let bar = Rect::from_min_max(pos2(full.min.x, full.max.y - bar_h), full.max);
                    let mut child = ui.new_child(UiBuilder::new().max_rect(bar.shrink2(vec2(12.0, 8.0))).layout(Layout::left_to_right(Align::Center)));
                    if chip(&mut child, "Home").clicked() {
                        cmds.push(Cmd::Home);
                    }
                    child.label(RichText::new("Klik = tap · tahan = tekan lama · geser = swipe · ketik untuk mengetik").font(body(11.5)).color(muted()));
                });
                if ctx.input(|i| i.viewport().close_requested()) {
                    close = true;
                }
                ctx.request_repaint_after(Duration::from_millis(30));
            },
        );
        self.view_drag = drag;
        for c in cmds {
            self.phone.send(c);
        }
        if close {
            self.view = None;
            self.view_tex = None;
        }
    }

    fn ui_control_esp32(&mut self, d: &mut Deck) {
        let sh = self.phone.shared.clone();
        let usb = sh.usb_ok.load(SeqCst);
        let phone_ok = sh.phone.load(SeqCst);
        let connecting = sh.connecting.load(SeqCst);
        let calibrating = sh.calibrating.load(SeqCst);
        let port = sh.port.lock().unwrap().clone();

        card(d.ui(), |ui| {
            title(ui, "Koneksi");
            let line = |ui: &mut Ui, ok: bool, text: String| {
                ui.horizontal(|ui| {
                    status_dot(ui, if ok { GREEN } else { white(90) });
                    wrapped(ui, RichText::new(text).font(body(14.5)).color(if ok { TEXT } else { muted() }));
                });
            };
            line(ui, usb, format!("ESP32 (USB): {}", if usb { format!("terhubung di {port}") } else { "belum terhubung".into() }));
            line(ui, phone_ok, format!("iPhone (Bluetooth): {}", if phone_ok { "terhubung" } else { "belum terhubung" }));
            ui.add_space(4.0);
            if button2(ui, if connecting { "Mencari..." } else { "Cari & hubungkan ESP32" }, !connecting).clicked() {
                sh.connecting.store(true, SeqCst);
                self.phone.send(Cmd::Connect);
            }
        });

        let mut ctl_changed = false;
        let mut calibrate = false;
        card(d.ui(), |ui| {
            title(ui, "Kontrol");
            row(ui, "Aktifkan di jendela mirror", |ui| ctl_changed = toggle(ui, "Aktifkan di jendela mirror", &mut self.ctl_on).changed());
            note(ui, "Klik = tap, tahan lalu geser = swipe, scroll mouse = scroll.");
            ui.add_space(6.0);
            sep(ui);
            ui.label(RichText::new("MODEL IPHONE").font(body(12.0)).color(muted()));
            for (name, _, _) in phone::PRESETS {
                if check_row(ui, name, self.cfg.preset == name).clicked() {
                    self.cfg.preset = name.into();
                    self.dirty = true;
                    self.push_params();
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new("KECEPATAN KURSOR").font(body(12.0)).color(muted()));
            let w = ui.available_width();
            let opts: Vec<(&str, &str)> = phone::SPEEDS.iter().map(|s| (s.0, s.0)).collect();
            if segmented(ui, "speed", &mut self.cfg.speed, &opts, w) {
                self.dirty = true;
                match self.cfg.scales.get(&self.cfg.speed) {
                    Some(s) => self.cfg.scale = *s,
                    None => {
                        self.alert = Some((
                            "Kecepatan".into(),
                            format!(
                                "Kecepatan \"{}\" belum dikalibrasi. Klik Kalibrasi otomatis supaya tap tetap pas.",
                                self.cfg.speed
                            ),
                        ))
                    }
                }
                self.push_params();
            }
            note(ui, "Lebih cepat = lebih sedikit delay.");
            ui.add_space(6.0);
            let mut cal_label = None;
            ui.horizontal(|ui| {
                cal_label = Some(label(ui, "Kalibrasi").id);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("x{:.2}", self.cfg.scale)).font(sb(15.0)).color(TEXT));
                });
            });
            ui.spacing_mut().slider_width = ui.available_width() - 4.0;
            let mut r = ui.add(Slider::new(&mut self.cfg.scale, 0.1..=6.0).show_value(false));
            if let Some(id) = cal_label {
                r = r.labelled_by(id);
            }
            focus_ring(ui, &r, r.rect, 6.0);
            if r.changed() {
                self.cfg.scale = (self.cfg.scale * 100.0).round() / 100.0;
                self.cfg.scales.insert(self.cfg.speed.clone(), self.cfg.scale);
                self.dirty = true;
                self.push_params();
            }
            ui.add_space(4.0);
            let txt = if calibrating { "Mengkalibrasi... jangan sentuh mouse" } else { "Kalibrasi otomatis" };
            calibrate = button(ui, txt, BLUE_FILL, !calibrating).clicked();
            ui.add_space(2.0);
            // firmware ESP32 hanya menjalankan perintah ini kalau iPhone juga sudah tersambung ke mouse-nya
            let ready = usb && phone_ok;
            ui.columns(2, |c| {
                if button2(&mut c[0], "Tes: tap di tengah", ready).clicked() {
                    self.phone.send(Cmd::TestTap);
                }
                if button2(&mut c[1], "Home ulang kursor", ready).clicked() {
                    self.phone.send(Cmd::Home);
                }
            });
            if !ready {
                note(ui, "Dua tombol ini aktif setelah ESP32 dan iPhone terhubung.");
            }
        });

        if ctl_changed {
            if self.ctl_on && !usb {
                self.ctl_on = false;
                self.alert("Kontrol", "Hubungkan ESP32 dulu.");
            }
            let on = self.ctl_on;
            self.set_hook(on);
        }
        if calibrate {
            if !usb {
                self.alert("Kalibrasi", "Hubungkan ESP32 dulu.");
            } else if !phone_ok {
                self.alert("Kalibrasi", "iPhone belum terpasang ke \"AirMirror Mouse\" lewat Bluetooth.");
            } else {
                match self.video_rect {
                    Some(r) if r[2] >= 100.0 => {
                        sh.calibrating.store(true, SeqCst);
                        self.phone.send(Cmd::Calibrate(r));
                    }
                    _ => self.alert("Kalibrasi", "Mulai mirroring dulu, dan jangan minimize jendela mirror."),
                }
            }
        }

        card(d.ui(), |ui| {
            title(ui, "Setup sekali di iPhone");
            for s in [
                "1. Settings > Accessibility > Touch > AssistiveTouch: ON.",
                "2. Di situ buka Devices > Bluetooth Devices > pilih \"AirMirror Mouse\".",
                "3. Kalau kursor meleset, jalankan Kalibrasi otomatis lalu coba \"Tes: tap di tengah\".",
            ] {
                ui.label(RichText::new(s).font(body(14.0)).color(rgba(235, 235, 245, 210)));
            }
        });
    }

    // ---------- tab Pindah Data ----------
    fn ui_data(&mut self, d: &mut Deck) {
        let mut on = self.server.is_some();
        let mut toggled = false;
        let mut copy_url = false;
        card(d.ui(), |ui| {
            title(ui, "Berbagi lewat Wi-Fi");
            row(ui, "Aktifkan", |ui| toggled = toggle(ui, "Aktifkan berbagi lewat Wi-Fi", &mut on).changed());
            if let (Some(s), Some(qr)) = (&self.server, &self.qr) {
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    let side = 230.0;
                    let (r, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
                    ui.painter().rect_filled(r, 20.0, Color32::WHITE);
                    ui.painter().image(
                        qr.id(),
                        r.shrink(14.0),
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new(&s.url).font(body(13.0)).color(muted()));
                    copy_url = chip(ui, "Salin link").clicked();
                });
                ui.add_space(4.0);
                note(ui, "Scan pakai Kamera iPhone, lalu buka di Safari. iPhone dan PC harus di Wi-Fi yang sama. Link berganti setiap kali berbagi diaktifkan.");
            } else {
                note(ui, "Kirim foto, video, file, dan teks antara iPhone dan PC tanpa kabel dan tanpa app tambahan di iPhone.");
            }
        });
        if copy_url {
            if let Some(s) = &self.server {
                d.ui().ctx().copy_text(s.url.clone());
                self.toast("Link disalin");
            }
        }
        if toggled {
            let ctx = d.ui().ctx().clone();
            self.set_share(&ctx, on);
        }

        self.ui_data_usb(d);

        let mut open = false;
        let mut change = false;
        let mut send_files = false;
        card(d.ui(), |ui| {
            title(ui, "Folder berbagi");
            ui.label(RichText::new(&self.cfg.share_dir).font(body(13.0)).color(muted()));
            note(ui, "File dari iPhone disimpan di sini. Semua file di folder ini bisa diambil dari iPhone.");
            ui.add_space(2.0);
            send_files = button(ui, "Kirim file ke iPhone...", BLUE_FILL, true).clicked();
            ui.add_space(2.0);
            ui.columns(2, |c| {
                open = button2(&mut c[0], "Buka folder", true).clicked();
                change = button2(&mut c[1], "Ganti folder", true).clicked();
            });
        });
        if open {
            let _ = std::fs::create_dir_all(&self.cfg.share_dir);
            let _ = std::process::Command::new("explorer").arg(&self.cfg.share_dir).spawn();
        }
        if change {
            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                self.cfg.share_dir = d.to_string_lossy().into();
                *self.xfer.dir.lock().unwrap() = d;
                self.dirty = true;
            }
        }
        if send_files {
            if let Some(files) = rfd::FileDialog::new().set_title("Pilih file untuk iPhone").pick_files() {
                *self.xfer.dir.lock().unwrap() = PathBuf::from(&self.cfg.share_dir);
                let n = files.len();
                transfer::prepare_files(self.xfer.clone(), files);
                self.toast(&format!("{n} file disiapkan untuk iPhone"));
            }
        }

        let mut send_text = false;
        let mut copy: Option<String> = None;
        card(d.ui(), |ui| {
            let head = title(ui, "Teks & clipboard");
            ui.add(
                TextEdit::multiline(&mut self.pc_text)
                    .hint_text(RichText::new("Tulis teks untuk iPhone...").color(muted()))
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .margin(vec2(10.0, 8.0)),
            )
            .labelled_by(head.id);
            ui.columns(2, |c| {
                send_text = button2(&mut c[0], "Kirim ke iPhone", !self.pc_text.trim().is_empty()).clicked();
                if button2(&mut c[1], "Tempel clipboard", true).clicked() {
                    if let Some(t) = clipboard_text() {
                        self.pc_text = t;
                    }
                }
            });
            let texts = self.xfer.texts.lock().unwrap().clone();
            if !texts.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new("DARI IPHONE").font(body(12.0)).color(muted()));
                for (time, t) in texts.iter().take(6) {
                    sep(ui);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(time).font(body(12.0)).color(muted()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if chip(ui, "Salin").clicked() {
                                copy = Some(t.clone());
                            }
                        });
                    });
                    let short: String = t.chars().take(300).collect();
                    ui.label(RichText::new(short).font(body(14.0)).color(TEXT));
                }
            }
        });
        if send_text {
            *self.xfer.pc_text.lock().unwrap() = self.pc_text.clone();
            self.toast(if self.server.is_some() { "Teks muncul di iPhone" } else { "Teks siap. Aktifkan berbagi dulu." });
        }
        if let Some(t) = copy {
            d.ui().ctx().copy_text(t);
            self.toast("Disalin ke clipboard");
        }

        card(d.ui(), |ui| {
            title(ui, "Aktivitas");
            let acts = self.xfer.activity.lock().unwrap().clone();
            if acts.is_empty() {
                note(ui, "Belum ada transfer.");
            }
            for (i, a) in acts.iter().take(12).enumerate() {
                if i > 0 {
                    sep(ui);
                }
                let (arrow, verb) = match a.kind {
                    Kind::FromPhone => ("↓", "dari iPhone"),
                    Kind::ToPhone => ("↑", "ke iPhone"),
                    Kind::Prepared => ("+", "disiapkan"),
                };
                let col = match a.state {
                    AState::Running => BLUE,
                    AState::Done => GREEN,
                    AState::Failed => RED,
                };
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                    ui.painter().rect_filled(r, 10.0, col.gamma_multiply(0.22));
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, arrow, sb(18.0), col);
                    ui.vertical(|ui| {
                        ui.add(Label::new(RichText::new(&a.name).font(body(14.5)).color(TEXT)).truncate());
                        let status = match a.state {
                            AState::Running => match a.total {
                                Some(t) => format!("{} / {}", fmt_bytes(a.done), fmt_bytes(t)),
                                None => fmt_bytes(a.done),
                            },
                            AState::Done => format!("{} · {}", fmt_bytes(a.total.unwrap_or(a.done)), verb),
                            AState::Failed => "Gagal / dibatalkan".into(),
                        };
                        ui.label(RichText::new(format!("{} · {status}", a.time)).font(body(12.0)).color(muted()));
                        if a.state == AState::Running {
                            let f = a.total.map(|t| a.done as f32 / t.max(1) as f32).unwrap_or(0.0);
                            progress(ui, f, BLUE);
                        }
                    });
                });
            }
        });
    }
}

fn clipboard_text() -> Option<String> {
    // PowerShell bawaan Windows; cukup untuk tombol sesekali.
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-Clipboard -Raw"])
        .creation_flags_no_window()
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
    (!s.is_empty()).then_some(s)
}

trait NoWindow {
    fn creation_flags_no_window(&mut self) -> &mut Self;
}
impl NoWindow for std::process::Command {
    fn creation_flags_no_window(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.creation_flags(0x0800_0000)
    }
}

impl eframe::App for App {
    #[cfg(debug_assertions)]
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        if input.viewport_id != ViewportId::ROOT {
            return;
        }
        match self.script.as_mut().and_then(|s| s.feed(ctx, input)).as_deref() {
            Some("apps") => {
                *self.usb.sh.apps.lock().unwrap() = (1..=25).map(|i| (format!("id.contoh.{i}"), format!("App contoh {i}"))).collect()
            }
            Some("state") => eprintln!("tab={} cfg={}", self.tab, serde_json::to_string(&self.cfg).unwrap_or_default()),
            _ => {}
        }
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.mirror.poll();
        self.tick();
        glass::background(ctx, &self.blob);

        CentralPanel::default().frame(Frame::none().inner_margin(Margin::symmetric(16.0, 0.0))).show(ctx, |ui| {
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                // tata letak responsif: 1 kolom di jendela sempit, 2-3 kolom saat lebar/fullscreen
                let avail = ui.available_width();
                let (gap, col_min, max_w) = (16.0, 380.0, 1500.0);
                let n = (((avail.min(max_w) + gap) / (col_min + gap)).floor() as usize).clamp(1, 3);
                let content_w = if n == 1 { avail.min(620.0) } else { avail.min(max_w) };
                let pad = ((avail - content_w) / 2.0).max(0.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        ui.set_width(content_w);
                        self.header(ui);
                        let tab = self.tab;
                        let draw = |me: &mut Self, d: &mut Deck| match tab {
                            TAB_CONTROL => me.ui_control(d),
                            TAB_DATA => me.ui_data(d),
                            _ => me.ui_mirror(d),
                        };
                        if n == 1 {
                            draw(self, &mut Deck { cols: std::slice::from_mut(ui), width: content_w });
                        } else {
                            // kolom dibuat manual (bukan ui.columns) supaya teks tetap rata kiri, tidak diregangkan
                            let col_w = (content_w - gap * (n as f32 - 1.0)) / n as f32;
                            let top = ui.cursor().min;
                            let mut cols: Vec<Ui> = (0..n)
                                .map(|i| {
                                    let r = Rect::from_min_size(pos2(top.x + i as f32 * (col_w + gap), top.y), vec2(col_w, f32::INFINITY));
                                    ui.new_child(UiBuilder::new().id_salt(("deck_col", i)).max_rect(r).layout(Layout::top_down(Align::Min)))
                                })
                                .collect();
                            draw(self, &mut Deck { cols: &mut cols, width: col_w });
                            let bottom = cols.iter().map(|c| c.min_rect().bottom()).fold(top.y, f32::max);
                            ui.allocate_space(vec2(content_w, bottom - top.y));
                        }
                    });
                });
                ui.add_space(96.0);
            });
        });

        self.ui_view(ctx);
        self.ui_picker(ctx);

        glass::tab_bar(
            ctx,
            &mut self.tab,
            &[(Icon::Mirror, "Mirror"), (Icon::Control, "Kontrol"), (Icon::Transfer, "Pindah Data")],
        );

        if let Some((tt, m)) = self.alert.clone() {
            if glass::alert(ctx, &tt, &m) {
                self.alert = None;
            }
        }
        if let Some((m, at)) = &self.toast {
            let age = at.elapsed().as_secs_f32();
            if age > 2.0 {
                self.toast = None;
            } else {
                glass::toast(ctx, m, age);
            }
        }
        if self.dirty {
            config::save(&self.cfg);
            self.dirty = false;
        }
        // Latar diam, jadi cukup gambar ulang berkala untuk membaca log dan status perangkat.
        // Transisi dan input memicu gambar ulangnya sendiri; toast butuh lebih rapat untuk memudar.
        let next = if self.toast.is_some() { 33 } else { 260 };
        ctx.request_repaint_after(Duration::from_millis(next));
    }
}

impl Drop for App {
    fn drop(&mut self) {
        config::save(&self.cfg);
        self.phone.send(Cmd::Shutdown);
        self.usb.shutdown();
        self.mirror.stop();
        self.server = None;
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Satu kotak di galeri: thumbnail (dipotong persegi), lingkaran pilih, label video & "Di PC".
fn picker_cell(ui: &mut Ui, it: &usb::Item, tex: Option<&TextureHandle>, sel: bool, size: f32) -> (Response, bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    if !ui.is_rect_visible(rect) {
        return (resp, false);
    }
    let p = ui.painter();
    let r = Rounding::same(10.0);
    match tex {
        Some(t) => {
            let s = t.size_vec2();
            let uv = if s.x > s.y {
                let m = (1.0 - s.y / s.x) / 2.0;
                Rect::from_min_max(pos2(m, 0.0), pos2(1.0 - m, 1.0))
            } else {
                let m = (1.0 - s.x / s.y) / 2.0;
                Rect::from_min_max(pos2(0.0, m), pos2(1.0, 1.0 - m))
            };
            let mut shape = eframe::egui::epaint::RectShape::filled(rect, r, Color32::WHITE);
            shape.fill_texture_id = t.id();
            shape.uv = uv;
            p.add(shape);
        }
        None => {
            p.rect_filled(rect, r, white(16));
            p.text(rect.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, if it.video { "▶" } else { "◻" }, body(26.0), white(120));
            let short: String = it.name.chars().take(16).collect();
            p.text(rect.center() + vec2(0.0, 22.0), Align2::CENTER_CENTER, short, body(11.0), muted());
        }
    }
    if it.on_pc {
        p.rect_filled(rect, r, Color32::from_black_alpha(110));
    }
    if resp.hovered() && !sel {
        p.rect_filled(rect, r, white(22));
    }
    let badge = |text: &str, anchor: Pos2, left: bool| {
        let g = p.layout_no_wrap(text.to_string(), sb(10.5), Color32::WHITE);
        let sz = g.size() + vec2(12.0, 6.0);
        let br = if left { Rect::from_min_size(anchor - vec2(0.0, sz.y), sz) } else { Rect::from_min_size(anchor - sz, sz) };
        p.rect_filled(br, sz.y / 2.0, Color32::from_black_alpha(150));
        p.galley(br.center() - g.size() / 2.0, g, Color32::WHITE);
    };
    if it.video {
        badge("▶ VIDEO", rect.left_bottom() + vec2(6.0, -6.0), true);
    } else if it.live.is_some() {
        badge("LIVE", rect.left_bottom() + vec2(6.0, -6.0), true);
    }
    if it.on_pc {
        badge("Di PC", rect.right_bottom() + vec2(-6.0, -6.0), false);
    }
    let c = rect.right_top() + vec2(-15.0, 15.0);
    if sel {
        p.rect_stroke(rect.shrink(1.5), r, Stroke::new(3.0_f32, BLUE));
        p.circle_filled(c, 10.0, BLUE);
        p.circle_stroke(c, 10.0, Stroke::new(1.5_f32, Color32::WHITE));
        p.add(eframe::egui::epaint::PathShape::line(
            vec![c + vec2(-4.5, 0.0), c + vec2(-1.2, 3.3), c + vec2(4.5, -3.5)],
            Stroke::new(2.0_f32, Color32::WHITE),
        ));
    } else {
        p.circle_filled(c, 10.0, Color32::from_black_alpha(70));
        p.circle_stroke(c, 10.0, Stroke::new(1.5_f32, Color32::WHITE));
    }
    // tombol "Lihat" muncul saat kursor di atas kotak
    let mut view = false;
    if resp.hovered() || resp.has_focus() {
        // lewat keyboard: Spasi memilih, V membuka preview
        let g = p.layout_no_wrap(if resp.has_focus() { "Lihat (V)" } else { "Lihat" }.into(), sb(11.5), Color32::WHITE);
        let sz = g.size() + vec2(16.0, 8.0);
        let br = Rect::from_min_size(rect.left_top() + vec2(6.0, 6.0), sz);
        let over = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| br.contains(p));
        p.rect_filled(br, sz.y / 2.0, if over { BLUE_FILL } else { Color32::from_black_alpha(160) });
        p.galley(br.center() - g.size() / 2.0, g, Color32::WHITE);
        view = (resp.clicked() && resp.interact_pointer_pos().is_some_and(|p| br.contains(p)))
            || (resp.has_focus() && ui.input(|i| i.key_pressed(Key::V)));
    }
    let resp = finish(ui, resp, rect.shrink(4.0), 6.0, true, || WidgetInfo::selected(WidgetType::Checkbox, true, sel, &it.name));
    (resp.on_hover_text(&it.name), view)
}

#[derive(Clone, Copy, PartialEq)]
enum Pv {
    Close,
    Prev,
    Next,
    Toggle,
    Open,
}

/// Tampilan besar satu foto/video di jendela galeri.
fn preview_ui(ui: &mut Ui, it: &usb::Item, tex: Option<&TextureHandle>, sel: bool, idx: usize, total: usize, opening: bool) -> Option<Pv> {
    let mut act = None;
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let bar_h = 58.0;
    let area = Rect::from_min_max(full.min, pos2(full.max.x, full.max.y - bar_h)).shrink(4.0);
    let p = ui.painter().clone();
    match tex {
        Some(t) => {
            let s = t.size_vec2();
            let k = (area.width() / s.x).min(area.height() / s.y);
            let r = Rect::from_center_size(area.center(), s * k);
            p.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            if sel {
                p.rect_stroke(r.expand(2.0), 4.0, Stroke::new(3.0_f32, BLUE));
            }
        }
        None => {
            p.text(area.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, if it.video { "▶" } else { "◻" }, body(48.0), white(110));
            p.text(
                area.center() + vec2(0.0, 30.0),
                Align2::CENTER_CENTER,
                "Pratinjau kecil tidak tersedia. Klik \"Buka asli\".",
                body(14.0),
                muted(),
            );
        }
    }
    // tombol putar di tengah video
    if it.video {
        let c = area.center();
        let r = Rect::from_center_size(c, vec2(76.0, 76.0));
        let resp = ui.interact(r, Id::new("pv_play"), Sense::click());
        let resp = finish(ui, resp, r, 38.0, true, || WidgetInfo::labeled(WidgetType::Button, true, "Putar video"));
        p.circle_filled(c, 38.0, Color32::from_black_alpha(if resp.hovered() { 200 } else { 150 }));
        p.add(Shape::convex_polygon(
            vec![c + vec2(-10.0, -16.0), c + vec2(18.0, 0.0), c + vec2(-10.0, 16.0)],
            Color32::WHITE,
            Stroke::NONE,
        ));
        if resp.clicked() {
            act = Some(Pv::Open);
        }
    }
    // panah kiri/kanan di tepi
    for (left, a) in [(true, Pv::Prev), (false, Pv::Next)] {
        let enabled = if left { idx > 0 } else { idx + 1 < total };
        if !enabled {
            continue;
        }
        let c = if left { area.left_center() + vec2(30.0, 0.0) } else { area.right_center() - vec2(30.0, 0.0) };
        let r = Rect::from_center_size(c, vec2(44.0, 44.0));
        let resp = ui.interact(r, Id::new(("pv_nav", left)), Sense::click());
        let name = if left { "Sebelumnya" } else { "Berikutnya" };
        let resp = finish(ui, resp, r, 22.0, true, || WidgetInfo::labeled(WidgetType::Button, true, name));
        p.circle_filled(c, 22.0, Color32::from_black_alpha(if resp.hovered() { 210 } else { 140 }));
        let d = if left { -1.0 } else { 1.0 };
        p.add(eframe::egui::epaint::PathShape::line(
            vec![c + vec2(-4.0 * d, -9.0), c + vec2(5.0 * d, 0.0), c + vec2(-4.0 * d, 9.0)],
            Stroke::new(2.5_f32, Color32::WHITE),
        ));
        if resp.clicked() {
            act = Some(a);
        }
    }
    // bar bawah
    let bar = Rect::from_min_max(pos2(full.min.x, full.max.y - bar_h), full.max);
    let mut b = ui.new_child(UiBuilder::new().max_rect(bar.shrink2(vec2(6.0, 8.0))).layout(Layout::left_to_right(Align::Center)));
    if button_sized(&mut b, "‹ Galeri", white(26), true, 96.0, 38.0, 14.0).clicked() {
        act = Some(Pv::Close);
    }
    b.add_space(10.0);
    b.vertical(|ui| {
        let kind = if it.video { " · Video" } else if it.live.is_some() { " · Live Photo" } else { "" };
        let pc = if it.on_pc { " · sudah di PC" } else { "" };
        ui.label(RichText::new(&it.name).font(sb(15.0)).color(TEXT));
        ui.label(RichText::new(format!("{} dari {total}{kind}{pc}", idx + 1)).font(body(12.0)).color(muted()));
    });
    b.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let open_t = if opening { "Membuka..." } else if it.video { "Putar video" } else { "Buka asli" };
        if button_sized(ui, open_t, white(26), !opening, 130.0, 38.0, 14.0).clicked() {
            act = Some(Pv::Open);
        }
        ui.add_space(6.0);
        let (t, c) = if sel { ("✓ Dipilih", BLUE_FILL) } else { ("Pilih", white(26)) };
        if button_sized(ui, t, c, true, 120.0, 38.0, 14.0).clicked() {
            act = Some(Pv::Toggle);
        }
    });
    // keyboard: ← → pindah, Spasi pilih, Enter buka, Esc kembali.
    // Kalau sebuah tombol sedang fokus, Spasi dan Enter milik tombol itu.
    let on_button = ui.memory(|m| m.focused().is_some());
    ui.input(|i| {
        if i.key_pressed(Key::ArrowLeft) && idx > 0 {
            act = Some(Pv::Prev);
        } else if i.key_pressed(Key::ArrowRight) && idx + 1 < total {
            act = Some(Pv::Next);
        } else if i.key_pressed(Key::Space) && !on_button {
            act = Some(Pv::Toggle);
        } else if i.key_pressed(Key::Escape) {
            act = Some(Pv::Close);
        } else if i.key_pressed(Key::Enter) && !opening && !on_button {
            act = Some(Pv::Open);
        }
    });
    act
}


/// Kumpulan kolom untuk kartu. Tiap kartu baru masuk ke kolom yang paling pendek (gaya masonry),
/// jadi tampilan menyesuaikan lebar jendela: 1 kolom saat sempit, 2-3 kolom saat lebar/fullscreen.
pub struct Deck<'a> {
    cols: &'a mut [Ui],
    /// lebar tetap tiap kolom
    width: f32,
}

impl Deck<'_> {
    pub fn ui(&mut self) -> &mut Ui {
        let i = (0..self.cols.len())
            .min_by(|&a, &b| self.cols[a].cursor().top().total_cmp(&self.cols[b].cursor().top()))
            .unwrap_or(0);
        // satu kartu yang isinya kepanjangan tidak boleh ikut melebarkan kartu-kartu di bawahnya
        self.cols[i].set_max_width(self.width);
        &mut self.cols[i]
    }
}
