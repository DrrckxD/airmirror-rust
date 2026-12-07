//! Komponen UI "glass" ala iOS di atas egui: latar gradasi dengan blob warna yang bergerak pelan,
//! kartu kaca tembus pandang, toggle, segmented control, tombol, tab bar, dan alert.
use eframe::egui::{self, *};
use egui::epaint::{Mesh, PathShape, Shadow};
use std::path::PathBuf;

pub const BLUE: Color32 = Color32::from_rgb(10, 132, 255);
pub const GREEN: Color32 = Color32::from_rgb(48, 209, 88);
pub const RED: Color32 = Color32::from_rgb(255, 69, 58);
pub const AMBER: Color32 = Color32::from_rgb(255, 159, 10);
pub const TEXT: Color32 = Color32::WHITE;

pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}
pub fn white(a: u8) -> Color32 {
    rgba(255, 255, 255, a)
}
pub fn muted() -> Color32 {
    rgba(235, 235, 245, 150)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()), f(a.a(), b.a()))
}

// ---------- font & gaya ----------
pub fn sb(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("sb".into()))
}
pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn install_fonts(ctx: &Context) {
    let mut f = FontDefinitions::default();
    let dir = PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into())).join("Fonts");
    let load = |n: &str| std::fs::read(dir.join(n)).ok();
    let prop = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut regular = Vec::new();
    if let Some(b) = load("segoeui.ttf") {
        f.font_data.insert("segoe".into(), FontData::from_owned(b));
        regular.push("segoe".to_string());
    }
    let mut semibold = Vec::new();
    if let Some(b) = load("seguisb.ttf").or_else(|| load("segoeuib.ttf")) {
        f.font_data.insert("segoe_sb".into(), FontData::from_owned(b));
        semibold.push("segoe_sb".to_string());
    }
    let mut tail = prop.clone();
    if let Some(b) = load("seguisym.ttf") {
        f.font_data.insert("segoe_sym".into(), FontData::from_owned(b));
        tail.push("segoe_sym".into());
    }
    semibold.extend(regular.iter().cloned());
    semibold.extend(tail.iter().cloned());
    regular.extend(tail);
    f.families.insert(FontFamily::Proportional, regular);
    f.families.insert(FontFamily::Name("sb".into()), semibold);
    if let Some(b) = load("consola.ttf") {
        f.font_data.insert("consolas".into(), FontData::from_owned(b));
        f.families.entry(FontFamily::Monospace).or_default().insert(0, "consolas".into());
    }
    ctx.set_fonts(f);
}

pub fn install_style(ctx: &Context) {
    let mut v = Visuals::dark();
    v.panel_fill = Color32::TRANSPARENT;
    v.window_fill = rgba(30, 30, 44, 235);
    v.extreme_bg_color = white(16);
    v.faint_bg_color = white(8);
    v.selection.bg_fill = BLUE.gamma_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0_f32, BLUE);
    v.hyperlink_color = BLUE;
    v.text_cursor.stroke = Stroke::new(2.0_f32, BLUE);
    let r = Rounding::same(10.0);
    for (w, a) in [
        (&mut v.widgets.inactive, 22u8),
        (&mut v.widgets.hovered, 34),
        (&mut v.widgets.active, 46),
        (&mut v.widgets.open, 34),
        (&mut v.widgets.noninteractive, 0),
    ] {
        w.rounding = r;
        w.bg_stroke = Stroke::NONE;
        if a > 0 {
            w.bg_fill = white(a);
            w.weak_bg_fill = white(a);
        }
        w.fg_stroke = Stroke::new(1.0_f32, TEXT);
    }
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, rgba(235, 235, 245, 200));
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, white(25));
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 7.0);
        s.spacing.slider_width = 260.0;
        s.spacing.interact_size.y = 28.0;
        s.text_styles.insert(TextStyle::Body, body(15.0));
        s.text_styles.insert(TextStyle::Button, body(15.0));
        s.text_styles.insert(TextStyle::Small, body(12.0));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.0));
        s.text_styles.insert(TextStyle::Heading, sb(20.0));
    });
}

// ---------- latar ----------
pub fn blob_texture(ctx: &Context) -> TextureHandle {
    let n = 256usize;
    let mut px = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let dx = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let dy = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let d = (dx * dx + dy * dy).sqrt();
            let a = (1.0 - d).clamp(0.0, 1.0);
            let a = a * a * (3.0 - 2.0 * a);
            px.extend_from_slice(&[255, 255, 255, (a * 255.0) as u8]);
        }
    }
    ctx.load_texture("blob", ColorImage::from_rgba_unmultiplied([n, n], &px), TextureOptions::LINEAR)
}

pub fn background(ctx: &Context, blob: &TextureHandle, t: f32) {
    let rect = ctx.screen_rect();
    let p = ctx.layer_painter(LayerId::background());
    let mut mesh = Mesh::default();
    let (top, bot) = (Color32::from_rgb(9, 11, 26), Color32::from_rgb(24, 10, 40));
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bot);
    mesh.colored_vertex(rect.left_bottom(), bot);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(Shape::mesh(mesh));

    let (w, h) = (rect.width(), rect.height());
    // (warna, posisi dasar x/y, radius relatif lebar, kecepatan, fase)
    let blobs = [
        (rgba(40, 80, 240, 70), 0.10, 0.08, 0.80, 0.13, 0.0),
        (rgba(150, 50, 240, 60), 0.95, 0.45, 0.70, 0.10, 2.0),
        (rgba(0, 170, 145, 50), 0.20, 0.95, 0.80, 0.08, 4.0),
        (rgba(255, 60, 130, 28), 0.85, 0.88, 0.55, 0.11, 1.0),
    ];
    for (c, bx, by, rf, sp, ph) in blobs {
        let center = rect.min
            + vec2(w * (bx + 0.10 * (t * sp + ph).sin()), h * (by + 0.06 * (t * sp * 0.8 + ph).cos()));
        let r = w.max(h * 0.55).min(h * 1.3) * rf; // jangan terlalu besar di layar lebar
        p.image(
            blob.id(),
            Rect::from_center_size(center, vec2(2.0 * r, 2.0 * r)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            c,
        );
    }
}

// ---------- kartu kaca ----------
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = Frame::none()
        .fill(white(13))
        .stroke(Stroke::new(1.0_f32, white(30)))
        .rounding(Rounding::same(22.0))
        .inner_margin(Margin::symmetric(18.0, 16.0))
        .shadow(Shadow { offset: vec2(0.0, 10.0), blur: 28.0, spread: 0.0, color: Color32::from_black_alpha(45) });
    let resp = frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        add(ui)
    });
    let r = resp.response.rect;
    // garis kilau di tepi atas, seperti kaca
    ui.painter().line_segment(
        [pos2(r.left() + 24.0, r.top() + 0.5), pos2(r.right() - 24.0, r.top() + 0.5)],
        Stroke::new(1.0_f32, white(80)),
    );
    ui.add_space(14.0);
    resp.inner
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(sb(18.0)).color(TEXT));
}

pub fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(body(13.0)).color(muted()));
}

pub fn label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(body(15.0)).color(TEXT));
}

/// Garis pemisah tipis antar baris list.
pub fn sep(ui: &mut Ui) {
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(0.5_f32, white(28)));
    ui.add_space(2.0);
}

/// Baris list: label kiri, kontrol kanan.
pub fn row(ui: &mut Ui, text: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(38.0);
        label(ui, text);
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
}

pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(51.0, 31.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.18);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(15.5), lerp_color(rgba(120, 120, 128, 85), GREEN, t));
        let x = lerp(rect.left() + 15.5..=rect.right() - 15.5, t);
        let c = pos2(x, rect.center().y);
        p.circle_filled(c + vec2(0.0, 1.5), 13.5, Color32::from_black_alpha(45));
        p.circle_filled(c, 13.5, Color32::WHITE);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Segmented control iOS. `opts` = (nilai, label). Mengembalikan true kalau berubah.
pub fn segmented(ui: &mut Ui, id: &str, value: &mut String, opts: &[(&str, &str)], width: f32) -> bool {
    let h = 32.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    let p = ui.painter().clone();
    p.rect_filled(rect, 9.0, rgba(118, 118, 128, 62));
    let n = opts.len().max(1);
    let seg = width / n as f32;
    let idx = opts.iter().position(|o| o.0 == value).unwrap_or(0);
    let id = ui.id().with(id);
    let pos = ui.ctx().animate_value_with_time(id, idx as f32, 0.2);
    let sel = Rect::from_min_size(pos2(rect.left() + pos * seg + 2.0, rect.top() + 2.0), vec2(seg - 4.0, h - 4.0));
    p.add(Shadow { offset: vec2(0.0, 2.0), blur: 8.0, spread: 0.0, color: Color32::from_black_alpha(60) }.as_shape(sel, 7.0));
    p.rect_filled(sel, 7.0, Color32::from_rgb(99, 99, 102));
    let mut changed = false;
    for (i, (v, l)) in opts.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * seg, rect.top()), vec2(seg, h));
        let resp = ui.interact(r, id.with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() && i != idx {
            *value = v.to_string();
            changed = true;
        }
        if i > 0 && i != idx && i != idx + 1 {
            p.vline(r.left(), r.y_range().shrink(8.0), Stroke::new(1.0_f32, white(40)));
        }
        let font = if i == idx { sb(13.5) } else { body(13.5) };
        p.text(r.center(), Align2::CENTER_CENTER, *l, font, TEXT);
    }
    changed
}

/// Tombol penuh selebar kartu (gaya iOS "filled").
pub fn button(ui: &mut Ui, text: &str, fill: Color32, enabled: bool) -> Response {
    button_sized(ui, text, fill, enabled, ui.available_width(), 50.0, 17.0)
}

/// Tombol sekunder (kaca).
pub fn button2(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    button_sized(ui, text, white(22), enabled, ui.available_width(), 44.0, 15.0)
}

pub fn button_sized(ui: &mut Ui, text: &str, fill: Color32, enabled: bool, w: f32, h: f32, fs: f32) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), sense);
    let c = if !enabled {
        fill.gamma_multiply(0.45)
    } else if resp.is_pointer_button_down_on() {
        fill.gamma_multiply(0.7)
    } else if resp.hovered() {
        lerp_color(fill, Color32::WHITE, 0.1)
    } else {
        fill
    };
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(h.min(28.0) * 0.3), c);
    p.text(rect.center(), Align2::CENTER_CENTER, text, sb(fs), if enabled { TEXT } else { white(130) });
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Tombol kapsul kecil berwarna biru.
pub fn chip(ui: &mut Ui, text: &str) -> Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), sb(13.5), BLUE);
    let size = g.size() + vec2(26.0, 12.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let a = if resp.is_pointer_button_down_on() { 25 } else if resp.hovered() { 60 } else { 45 };
    ui.painter().rect_filled(rect, size.y / 2.0, rgba(10, 132, 255, a));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, BLUE);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Baris pilihan dengan tanda centang (seperti list Settings iOS).
pub fn check_row(ui: &mut Ui, text: &str, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect.expand2(vec2(6.0, 0.0)), 10.0, white(10));
    }
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, text, body(15.0), TEXT);
    if selected {
        let c = rect.right_center() - vec2(10.0, 0.0);
        ui.painter().add(PathShape::line(
            vec![c + vec2(-7.0, 0.0), c + vec2(-2.0, 5.0), c + vec2(7.0, -6.0)],
            Stroke::new(2.2_f32, BLUE),
        ));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn status_dot(ui: &mut Ui, color: Color32, pulse: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
    let c = rect.center();
    ui.painter().circle_filled(c, 6.0 + 5.0 * pulse, color.gamma_multiply(0.35 * (1.0 - pulse)));
    ui.painter().circle_filled(c, 6.0, color);
}

pub fn progress(ui: &mut Ui, frac: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    ui.painter().rect_filled(rect, 2.0, white(30));
    let mut f = rect;
    f.set_width(rect.width() * frac.clamp(0.0, 1.0));
    ui.painter().rect_filled(f, 2.0, color);
}

// ---------- ikon kecil (digambar, tidak butuh font ikon) ----------
#[derive(Clone, Copy)]
pub enum Icon {
    Mirror,
    Control,
    Transfer,
}

pub fn icon(p: &Painter, kind: Icon, c: Pos2, color: Color32) {
    let s = Stroke::new(1.8_f32, color);
    match kind {
        Icon::Mirror => {
            let phone = Rect::from_center_size(c + vec2(-4.0, 0.0), vec2(10.0, 17.0));
            p.rect_stroke(phone, 3.0, s);
            p.line_segment([phone.center_bottom() + vec2(-2.0, -2.5), phone.center_bottom() + vec2(2.0, -2.5)], s);
            for (i, r) in [5.0f32, 9.0].iter().enumerate() {
                let o = c + vec2(3.0, 0.0);
                let pts: Vec<Pos2> = (0..=8)
                    .map(|k| {
                        let a = -0.7 + 1.4 * k as f32 / 8.0;
                        o + vec2(a.cos(), a.sin()) * (*r + i as f32)
                    })
                    .collect();
                p.add(PathShape::line(pts, s));
            }
        }
        Icon::Control => {
            let pts = [(0.0, 0.0), (0.0, 15.0), (4.0, 11.0), (7.0, 17.0), (9.5, 16.0), (6.5, 10.0), (12.0, 10.0)]
                .iter()
                .map(|(x, y)| c + vec2(x - 5.0, y - 9.0))
                .collect();
            p.add(PathShape::closed_line(pts, s));
        }
        Icon::Transfer => {
            let (a, b) = (c + vec2(-4.5, 0.0), c + vec2(4.5, 0.0));
            p.line_segment([a + vec2(0.0, 8.0), a + vec2(0.0, -8.0)], s);
            p.add(PathShape::line(vec![a + vec2(-4.0, -4.0), a + vec2(0.0, -8.0), a + vec2(4.0, -4.0)], s));
            p.line_segment([b + vec2(0.0, -8.0), b + vec2(0.0, 8.0)], s);
            p.add(PathShape::line(vec![b + vec2(-4.0, 4.0), b + vec2(0.0, 8.0), b + vec2(4.0, 4.0)], s));
        }
    }
}

/// Tab bar mengambang di bawah, seperti iOS.
pub fn tab_bar(ctx: &Context, current: &mut usize, tabs: &[(Icon, &str)]) {
    Area::new(Id::new("tabbar"))
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -16.0))
        .order(Order::Foreground)
        .show(ctx, |ui| {
            let w = (ctx.screen_rect().width() - 32.0).min(400.0);
            let h = 64.0;
            let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
            let p = ui.painter().clone();
            p.add(Shadow { offset: vec2(0.0, 12.0), blur: 32.0, spread: 0.0, color: Color32::from_black_alpha(90) }
                .as_shape(rect, h / 2.0));
            p.rect_filled(rect, h / 2.0, rgba(30, 28, 46, 240));
            p.rect_stroke(rect, h / 2.0, Stroke::new(1.0_f32, white(40)));
            p.line_segment(
                [pos2(rect.left() + 30.0, rect.top() + 0.5), pos2(rect.right() - 30.0, rect.top() + 0.5)],
                Stroke::new(1.0_f32, white(90)),
            );
            let n = tabs.len() as f32;
            let seg = (w - 12.0) / n;
            let pos = ctx.animate_value_with_time(Id::new("tabbar_sel"), *current as f32, 0.22);
            let hl = Rect::from_min_size(pos2(rect.left() + 6.0 + pos * seg, rect.top() + 6.0), vec2(seg, h - 12.0));
            p.rect_filled(hl, (h - 12.0) / 2.0, rgba(10, 132, 255, 45));
            for (i, (ic, l)) in tabs.iter().enumerate() {
                let r = Rect::from_min_size(pos2(rect.left() + 6.0 + i as f32 * seg, rect.top()), vec2(seg, h));
                let resp = ui.interact(r, Id::new(("tab", i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                if resp.clicked() {
                    *current = i;
                }
                let col = if i == *current { Color32::from_rgb(110, 180, 255) } else { white(175) };
                icon(&p, *ic, r.center() - vec2(0.0, 8.0), col);
                p.text(r.center() + vec2(0.0, 15.0), Align2::CENTER_CENTER, *l, sb(11.0), col);
            }
        });
}

/// Alert modal iOS. Mengembalikan true kalau ditutup.
pub fn alert(ctx: &Context, title: &str, msg: &str) -> bool {
    let mut closed = false;
    Area::new(Id::new("alert"))
        .fixed_pos(pos2(0.0, 0.0))
        .order(Order::Foreground)
        .show(ctx, |ui| {
            let screen = ctx.screen_rect();
            let bg = ui.allocate_rect(screen, Sense::click());
            let p = ui.painter().clone();
            p.rect_filled(screen, 0.0, Color32::from_black_alpha(110));
            let w = 290.0;
            let tg = p.layout(title.to_string(), sb(17.0), TEXT, w - 32.0);
            let mg = p.layout(msg.to_string(), body(13.5), rgba(235, 235, 245, 210), w - 32.0);
            let h = 20.0 + tg.size().y + 6.0 + mg.size().y + 20.0 + 46.0;
            let rect = Rect::from_center_size(screen.center(), vec2(w, h));
            p.add(Shadow { offset: vec2(0.0, 16.0), blur: 40.0, spread: 0.0, color: Color32::from_black_alpha(120) }
                .as_shape(rect, 16.0));
            p.rect_filled(rect, 16.0, rgba(44, 44, 58, 245));
            p.rect_stroke(rect, 16.0, Stroke::new(1.0_f32, white(30)));
            let mut y = rect.top() + 20.0;
            p.galley(pos2(rect.center().x - tg.size().x / 2.0, y), tg.clone(), TEXT);
            y += tg.size().y + 6.0;
            p.galley(pos2(rect.center().x - mg.size().x / 2.0, y), mg.clone(), TEXT);
            let btn = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 46.0), rect.max);
            p.hline(btn.x_range(), btn.top(), Stroke::new(0.5_f32, white(50)));
            let r = ui.interact(btn, Id::new("alert_ok"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            if r.hovered() {
                p.rect_filled(btn.shrink(1.0), Rounding { nw: 0.0, ne: 0.0, sw: 15.0, se: 15.0 }, white(14));
            }
            p.text(btn.center(), Align2::CENTER_CENTER, "OK", sb(17.0), BLUE);
            let enter = ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape));
            closed = r.clicked() || enter || (bg.clicked() && !rect.contains(bg.interact_pointer_pos().unwrap_or_default()));
        });
    closed
}

/// Toast kapsul di atas layar.
pub fn toast(ctx: &Context, text: &str, age: f32) {
    let a = (1.0 - ((age - 1.6) / 0.4).clamp(0.0, 1.0)) * (age / 0.15).clamp(0.0, 1.0);
    let p = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("toast")));
    let g = p.layout_no_wrap(text.to_string(), sb(14.0), TEXT.gamma_multiply(a));
    let screen = ctx.screen_rect();
    let size = g.size() + vec2(36.0, 20.0);
    let rect = Rect::from_center_size(pos2(screen.center().x, screen.top() + 30.0 + 10.0 * a), size);
    p.rect_filled(rect, size.y / 2.0, rgba(44, 44, 58, (235.0 * a) as u8));
    p.rect_stroke(rect, size.y / 2.0, Stroke::new(1.0_f32, white((40.0 * a) as u8)));
    p.galley(rect.center() - g.size() / 2.0, g, TEXT);
}

/// Bar progres tanpa total (berjalan bolak-balik).
pub fn progress_spin(ui: &mut Ui, t: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    ui.painter().rect_filled(rect, 2.0, white(30));
    let w = rect.width() * 0.3;
    let x = rect.left() + (rect.width() - w) * (0.5 + 0.5 * (t * 2.2).sin());
    ui.painter().rect_filled(Rect::from_min_size(pos2(x, rect.top()), vec2(w, 4.0)), 2.0, BLUE);
    ui.ctx().request_repaint();
}
