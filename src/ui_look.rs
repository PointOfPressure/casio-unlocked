//! How the window looks: one layout for every screen. Left the words and, always at the same place, the one red button; right the
//! calculator as it should look now, or the list to choose from. Pictures: assets/pics, made by tools/pictures.py.

use super::*;
use gpui::{Animation, AnimationExt, AnyElement, KeystrokeEvent, RenderImage, ScrollHandle, SharedString, WeakEntity, ease_in_out, point};
use std::collections::HashMap;
use std::time::Instant;

pub(super) type Btn = gpui::Stateful<gpui::Div>;

/// Lines between rows, borders of the quiet buttons.
pub(super) const LINE: u32 = 0x3a3a3a;
/// Second-rank words that still have to be read.
pub(super) const SOFT: u32 = 0xc4c4c4;
const HEADER: f32 = 72.;
const EDGE: f32 = 36.;
/// A picture of the front: height by width, and where the cable's socket is, by width.
const FRONT: f32 = 2380. / 1152.;
const SOCKET: f32 = 0.2622;

const PICS: &[(&str, &[u8])] = &[
    ("cable", include_bytes!("../assets/pics/cable.webp")),
    ("flash", include_bytes!("../assets/pics/flash.webp")),
    ("update", include_bytes!("../assets/pics/update.webp")),
    ("list", include_bytes!("../assets/pics/list.webp")),
    ("open", include_bytes!("../assets/pics/open.webp")),
    ("mass", include_bytes!("../assets/pics/mass.webp")),
    ("receive", include_bytes!("../assets/pics/receive.webp")),
    ("stock", include_bytes!("../assets/pics/stock.webp")),
    ("hold", include_bytes!("../assets/pics/hold.webp")),
    ("back", include_bytes!("../assets/pics/back.webp")),
];
/// The add-ins' own icons, one under the other in the order of payload::APPS (tools/app-icons.py).
const ICONS: &[u8] = include_bytes!("../assets/apps.png");
const CHECK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18"><path d="M4 9.5l3.4 3.4L14 5.6" fill="none" stroke="#fff" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const GO_ON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18"><path d="M6.5 3.5L12 9l-5.5 5.5" fill="none" stroke="#c4c4c4" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
// (gpui draws these two with red and blue swapped: #081aff is our red)
const PLUG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="26" height="40"><path d="M8 40V31M18 40V31" stroke="none"/><path d="M13 0v12" stroke="#081aff" stroke-width="4"/><rect x="4" y="11" width="18" height="19" rx="4" fill="#081aff"/><rect x="7.5" y="30" width="11" height="8" rx="1.5" fill="none" stroke="#081aff" stroke-width="2.5"/></svg>"##;
const BATTERY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="14" height="24"><rect x="4.5" y="1" width="5" height="3" fill="#081aff"/><rect x="1.2" y="4.2" width="11.6" height="18.6" rx="2" fill="none" stroke="#081aff" stroke-width="2"/><rect x="4" y="7" width="6" height="13" fill="#081aff"/></svg>"##;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Cable {
    /// In, and it stays in.
    In,
    /// Plug it in.
    Enter,
    /// Out and in again.
    Replug,
    /// Take it out.
    Out,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Shot {
    Front(&'static str, Cable),
    /// The plug in its socket, from near.
    Hold,
    /// The back, with RESTART marked.
    Back,
}

/// What a screen's lower left corner has: the red button, or what the app is waiting for in its place; quiet ones under it.
#[derive(Default)]
pub(super) struct Acts {
    pub main: Option<Btn>,
    pub wait: Option<&'static str>,
    pub more: Vec<Btn>,
}

impl Acts {
    pub fn main(b: Btn) -> Self {
        Acts { main: Some(b), ..Default::default() }
    }
    pub fn wait(t: &'static str) -> Self {
        Acts { wait: Some(t), ..Default::default() }
    }
    pub fn with(mut self, b: Btn) -> Self {
        self.more.push(b);
        self
    }
    pub fn maybe(self, on: bool, b: impl FnOnce() -> Btn) -> Self {
        if on { self.with(b()) } else { self }
    }
}

/// The calculator's pictures at the size they are shown, made on another thread the first time.
#[derive(Default)]
pub(super) struct Pics {
    have: HashMap<&'static str, (u32, Arc<RenderImage>)>,
    asked: Vec<&'static str>,
    icons: Vec<Arc<RenderImage>>,
    small: HashMap<usize, Arc<Image>>,
    /// The list on the right: its rows for the keyboard, how far it is scrolled, and the page it belongs to.
    rows: Vec<FocusHandle>,
    list: ScrollHandle,
    list_of: Option<(Step, bool, gpui::Size<gpui::Pixels>)>,
    /// The words on the left, when they need more room than there is.
    words: ScrollHandle,
    /// Every change is drawn twice: how long a list is, and so its bar, is known only once it has been drawn.
    again: bool,
    /// The list has room for large icons.
    wide: bool,
}

/// Shrunk here and not by the window: that takes one dot in three, and the display's small letters break up.
fn shrunk(im: image::RgbaImage, w: u32) -> Arc<RenderImage> {
    let h = (im.height() as f32 * w as f32 / im.width() as f32).round() as u32;
    let mut im = im;
    for p in im.pixels_mut() {
        let a = p.0[3] as u32;
        for c in &mut p.0[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
    let mut im = if w == im.width() { im } else { image::imageops::resize(&im, w, h, image::imageops::FilterType::CatmullRom) };
    for p in im.pixels_mut() {
        let a = p.0[3].max(1) as u32;
        for c in &mut p.0[..3] {
            *c = (*c as u32 * 255 / a).min(255) as u8;
        }
        p.0.swap(0, 2); // gpui wants BGRA
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(im)]))
}

// ------------------------------------------------------------------ keyboard and motion

/// The keyboard is moving the focus: only then it is drawn.
static KEYS: AtomicBool = AtomicBool::new(false);
/// The system asks for less motion.
static STILL: AtomicBool = AtomicBool::new(false);

pub(super) fn keys(on: bool) {
    KEYS.store(on, Ordering::Relaxed);
}

fn still() -> bool {
    STILL.load(Ordering::Relaxed)
}

/// Tab and Shift Tab go round, arrows and Page keys scroll the list, Esc is Back. Enter and Space press what has the focus.
pub(super) fn keyboard(v: WeakEntity<Installer>, cx: &mut App) {
    cx.intercept_keystrokes(move |e: &KeystrokeEvent, w, cx| {
        let Some(v) = v.upgrade() else { return };
        let k = &e.keystroke;
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return;
        }
        match k.key.as_str() {
            "n" if v.read(cx).demo && std::env::var("CU_DEMO").is_ok_and(|d| d.contains(',')) => v.update(cx, |s, cx| {
                DEMO_AT.fetch_add(1, Ordering::Relaxed);
                let pics = std::mem::take(&mut s.pics);
                *s = Installer::new(cx);
                s.pics = look::Pics { list_of: None, ..pics };
                cx.notify();
            }),
            "tab" => {
                keys(true);
                if k.modifiers.shift { w.focus_prev() } else { w.focus_next() }
                v.update(cx, |s, cx| {
                    if let Some(i) = s.pics.rows.iter().position(|r| r.is_focused(w)) {
                        s.pics.list.scroll_to_item(i);
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            }
            "escape" => v.update(cx, |s, cx| {
                // In the search box it clears the words first.
                if s.can_back() && !(s.find_keys.is_focused(w) && !s.find.typed.is_empty()) {
                    s.go_back(cx);
                    cx.stop_propagation();
                }
            }),
            k @ ("up" | "down" | "pageup" | "pagedown") => v.update(cx, |s, cx| {
                let l = &s.pics.list;
                let by = if k.starts_with("page") { l.bounds().size.height * 0.85 } else { px(48.) };
                let y = l.offset().y + if k.ends_with("up") { by } else { -by };
                l.set_offset(point(px(0.), y.clamp(-l.max_offset().height, px(0.))));
                cx.notify();
            }),
            _ => {}
        }
    })
    .detach();
}

/// Asks the system once whether windows may move things.
pub(super) fn ask_motion() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
        let mut on: i32 = 1;
        let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut on as *mut i32).cast(), 0) };
        STILL.store(ok != 0 && on == 0, Ordering::Relaxed);
    }
    #[cfg(target_os = "linux")]
    std::thread::spawn(|| {
        let gnome = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "enable-animations"]).output();
        let gnome = gnome.is_ok_and(|o| o.stdout.starts_with(b"false"));
        let kde = std::env::var_os("HOME").and_then(|h| std::fs::read_to_string(std::path::Path::new(&h).join(".config/kdeglobals")).ok());
        let kde = kde.is_some_and(|t| t.lines().any(|l| l.strip_prefix("AnimationDurationFactor=").is_some_and(|v| v.trim().parse() == Ok(0f32))));
        STILL.store(gnome || kde, Ordering::Relaxed);
    });
    #[cfg(target_os = "macos")]
    std::thread::spawn(|| {
        let o = std::process::Command::new("/usr/bin/defaults").args(["read", "com.apple.universalaccess", "reduceMotion"]).output();
        STILL.store(o.is_ok_and(|o| o.stdout.starts_with(b"1")), Ordering::Relaxed);
    });
}

// ------------------------------------------------------------------ buttons and small parts

/// Test builds: the buttons say what and where they are (src/ui_hands.rs).
#[cfg(feature = "fake-drive")]
fn hand(b: Btn, kind: &'static str, id: String) -> Btn {
    b.relative().child(hands::mark(kind, id))
}
#[cfg(not(feature = "fake-drive"))]
fn hand(b: Btn, _: &'static str, _: String) -> Btn {
    b
}

fn can_focus(b: Btn) -> Btn {
    focus_in(b.border_2().tab_index(0), white())
}

/// The outline of what the keyboard is on, in this colour.
pub(super) fn focus_in(b: Btn, c: Hsla) -> Btn {
    b.when(KEYS.load(Ordering::Relaxed), |d| d.focus(move |s| s.border_color(c)))
}

/// The one red button. Its words are big enough for white on red.
pub(super) fn button(id: &'static str, label: &'static str) -> Btn {
    hand(can_focus(div().id(id)), "main", id.into())
        .h(px(48.))
        .px(px(24.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(8.))
        .bg(rgb(RED))
        .border_color(rgb(RED))
        .hover(|s| s.bg(rgb(RED_HOVER)))
        .cursor_pointer()
        .text_color(white())
        .text_size(px(19.))
        .font_weight(FontWeight::BOLD)
        .child(label)
}

pub(super) fn button_outline(id: &'static str, label: &'static str) -> Btn {
    hand(can_focus(div().id(id)), "quiet", id.into())
        .h(px(36.))
        .px(px(14.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(8.))
        .border_color(rgb(0x6e6e6e))
        .hover(|s| s.bg(rgb(0x1c1c1c)))
        .cursor_pointer()
        .text_color(white())
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

/// There, but it can't be pressed yet.
pub(super) fn dim(b: Btn) -> Btn {
    hand(b, "dim", String::new()).bg(rgb(0x222222)).border_color(rgb(0x222222)).text_color(rgb(GREY)).hover(|s| s.bg(rgb(0x222222))).cursor_default().tab_stop(false)
}

pub(super) fn link(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Btn {
    word(id, label).mx(px(-2.)).underline()
}

/// A word or sign that can be pressed.
pub(super) fn word(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Btn {
    let id = id.into();
    let name = id.to_string();
    hand(can_focus(div().id(id)), "word", name).border_color(gpui::transparent_black()).rounded(px(4.)).flex_none().cursor_pointer().text_color(white()).child(label.into())
}

/// A row of a list on the right: the whole row can be pressed.
pub(super) fn row(id: impl Into<gpui::ElementId>) -> Btn {
    let id = id.into();
    let name = id.to_string();
    hand(can_focus(div().id(id)), "row", name).border_color(gpui::transparent_black()).rounded(px(8.)).px(px(10.)).flex().flex_none().gap(px(14.)).cursor_pointer().hover(|d| d.bg(rgb(0x181818)))
}

pub(super) fn small(t: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(14.)).line_height(px(20.)).text_color(rgb(SOFT)).child(t.into())
}

/// Beside something that goes on below: where it is and how much of it is shown. Placed from the window's header down.
fn scroll_bar(h: &ScrollHandle) -> Option<gpui::Div> {
    let (b, more) = (h.bounds(), f32::from(h.max_offset().height));
    let high = f32::from(b.size.height);
    if more < 2. || high < 40. {
        return None;
    }
    let len = (high * high / (high + more)).max(30.);
    let at = (-f32::from(h.offset().y) / more).clamp(0., 1.) * (high - len);
    Some(div().absolute().top(px(f32::from(b.origin.y) - HEADER + at)).w(px(4.)).h(px(len)).rounded(px(2.)).bg(rgb(0x7a7a7a)))
}

/// "About 5 minutes left"
fn left_words(s: f32) -> String {
    match s {
        s if s < 50. => "Less than a minute left".into(),
        s if s < 90. => "About a minute left".into(),
        s => format!("About {} minutes left", (s / 60.).round() as u32),
    }
}

/// Seconds left at `p` of the bar, `t` seconds after it was at `p0`. `guess`: what the whole bar should take. The start is
/// often several times slower than the rest ("30 minutes", then 6), so this calculator's own speed counts bit by bit, and
/// alone only after a fifth of the bar.
pub(crate) fn seconds_left(guess: Option<f32>, t: f32, p0: f32, p: f32) -> Option<f32> {
    if p >= 1. {
        return None;
    }
    let got = p - p0;
    let seen = (t > 5. && got > 0.02).then(|| t / got);
    let whole = match (guess, seen) {
        (Some(g), Some(s)) => {
            let own = (got / 0.2).min(1.);
            g * (1. - own) + s * own
        }
        (g, s) => s.or(g)?,
    };
    Some(whole * (1. - p))
}

impl Installer {
    fn svg(&mut self, b: &'static [u8], w: f32, h: f32) -> gpui::Img {
        let i = self.pics.small.entry(b.as_ptr() as usize).or_insert_with(|| Arc::new(Image::from_bytes(ImageFormat::Svg, b.to_vec())));
        img(i.clone()).flex_none().w(px(w)).h(px(h))
    }

    pub(super) fn tick_box(&mut self, on: bool, round: bool) -> gpui::Div {
        let mark = (on && !round).then(|| self.svg(CHECK, 18., 18.));
        div()
            .flex_none()
            .size(px(20.))
            .rounded(px(if round { 10. } else { 4. }))
            .border_1()
            .border_color(if on { rgb(RED) } else { rgb(0xffffff) })
            .when(on, |d| d.bg(rgb(RED)))
            .flex()
            .items_center()
            .justify_center()
            .children(mark)
            .when(on && round, |d| d.child(div().size(px(8.)).rounded(px(4.)).bg(white())))
    }

    /// Row number `i` of the list on the right.
    pub(super) fn list_row(&mut self, i: usize, id: impl Into<gpui::ElementId>, cx: &mut Context<Self>) -> Btn {
        while self.pics.rows.len() <= i {
            self.pics.rows.push(cx.focus_handle().tab_index(0).tab_stop(true));
        }
        row(id).track_focus(&self.pics.rows[i])
    }

    /// The list itself; its rows are its children.
    pub(super) fn list(&self, id: &'static str) -> Btn {
        div().id(id).flex_1().min_h_0().flex().flex_col().overflow_y_scroll().track_scroll(&self.pics.list)
    }

    pub(super) fn panel_box(&self) -> gpui::Div {
        div().size_full().pt(px(24.)).pb(px(28.)).flex().flex_col().gap(px(14.))
    }

    pub(super) fn chevron(&mut self) -> gpui::Img {
        self.svg(GO_ON, 18., 18.)
    }

    pub(super) fn app_icon(&mut self, i: usize) -> Option<gpui::Img> {
        if self.pics.icons.is_empty() {
            let all = image::load_from_memory(ICONS).ok()?.to_rgba8();
            let h = all.height() / APPS.len() as u32;
            self.pics.icons = (0..APPS.len() as u32).map(|k| image::imageops::crop_imm(&all, 0, k * h, all.width(), h).to_image()).map(|c| shrunk(c.clone(), c.width())).collect();
        }
        self.pics.icons.get(i).map(|p| if self.pics.wide { (p, 84., 40.) } else { (p, 63., 30.) }).map(|(p, w, h)| img(p.clone()).flex_none().w(px(w)).h(px(h)).rounded(px(5.)))
    }

    /// The picture at this many dots across; an older size of it until that is ready.
    fn pic(&mut self, name: &'static str, w: u32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let w = w.clamp(16, 1152);
        let have = self.pics.have.get(name).cloned();
        if have.as_ref().is_none_or(|h| h.0 != w) && !self.pics.asked.contains(&name) {
            self.pics.asked.push(name);
            cx.spawn(async move |this, cx| {
                let made = cx
                    .background_executor()
                    .spawn(async move {
                        let b = PICS.iter().find(|p| p.0 == name)?.1;
                        Some(shrunk(image::load_from_memory_with_format(b, image::ImageFormat::WebP).ok()?.to_rgba8(), w))
                    })
                    .await;
                let _ = this.update(cx, |s, cx| {
                    s.pics.asked.retain(|n| *n != name);
                    let Some(made) = made else { return };
                    if let Some(old) = s.pics.have.insert(name, (w, made)) {
                        cx.drop_image(old.1, None);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        have.map(|h| h.1)
    }

    /// The calculator, in a pane this big.
    fn scene(&mut self, shot: Shot, pw: f32, ph: f32, scale: f32, cx: &mut Context<Self>) -> gpui::Div {
        let pane = div().relative().size_full().overflow_hidden();
        // Whole dots of the screen, or the picture blurs.
        let snap = |v: f32| (v * scale).round() / scale;
        let at = |w: f32| ((w * scale).round() as u32).min(1152);
        match shot {
            Shot::Hold => {
                let w = snap(pw.max(ph / 1.5).min(pw.max(620.)));
                let p = self.pic("hold", at(w), cx);
                pane.children(p.map(|p| img(p).absolute().left(px(snap((pw - w).min(0.)))).bottom(px(0.)).w(px(w)).h(px(snap(w * 1.5)))))
                    // It comes out of the dark, also where the pane cuts it.
                    .child(div().absolute().left_0().top_0().h_full().w(px(80.)).bg(gpui::linear_gradient(90., gpui::linear_color_stop(gpui::black(), 0.), gpui::linear_color_stop(gpui::transparent_black(), 1.))))
            }
            Shot::Front(..) | Shot::Back => {
                let w = snap((ph / 1.45).clamp(pw.min(364.), pw.min(600.)));
                let (h, x) = (snap(w * FRONT), snap((pw - w) / 2.));
                let (name, cable) = if let Shot::Front(n, c) = shot { (n, Some(c)) } else { ("back", None) };
                let body = self.pic(name, at(w), cx);
                // They come together, or the cable hangs in the air.
                let lead = cable.and_then(|_| self.pic("cable", at(w), cx)).filter(|_| body.is_some());
                let lead = lead.zip(cable).and_then(|(p, c)| {
                    let far = w * 0.13;
                    // How far out it is, 0 to 1; what is under the socket's edge is inside the calculator.
                    let put = move |d: gpui::Div, out: f32| d.child(img(p.clone()).absolute().left(px(0.)).top(px(-far * out)).w(px(w)).h(px(h))).opacity(1. - out * out * out);
                    let clip = div().absolute().left(px(x)).top(px(0.)).w(px(w)).h(px(w * SOCKET)).overflow_hidden();
                    let id = SharedString::from(format!("cable-{name}-{}-{}", c as u8, self.step as u8));
                    let ms = |n| Animation::new(Duration::from_millis(n)).with_easing(ease_in_out);
                    Some(match c {
                        Cable::Out if still() => return None,
                        _ if still() || c == Cable::In => put(clip, 0.).into_any_element(),
                        Cable::Enter => clip.with_animations(id, vec![ms(500), ms(800)], move |d, i, t| put(d, if i == 0 { 1. } else { 1. - t })).into_any_element(),
                        Cable::Out => clip.with_animations(id, vec![ms(900), ms(900)], move |d, i, t| put(d, if i == 0 { 0. } else { t })).into_any_element(),
                        _ => clip.with_animations(id, vec![ms(900), ms(700), ms(500), ms(800)], move |d, i, t| put(d, [0., t, 1., 1. - t][i])).into_any_element(),
                    })
                });
                pane.children(body.map(|p| img(p).absolute().left(px(x)).top(px(0.)).w(px(w)).h(px(h)))).children(lead)
            }
        }
    }

    /// The display and the keys under it, cut out of the picture of the front.
    fn peek_at(&mut self, name: &'static str, w: f32, scale: f32, cx: &mut Context<Self>) -> gpui::Div {
        let snap = |v: f32| (v * scale).round() / scale;
        let iw = snap(w * 1.1);
        let p = self.pic(name, (iw * scale).round() as u32, cx);
        div().relative().flex_none().w(px(w)).h(px(w * 0.78)).overflow_hidden().children(p.map(|p| {
            img(p).absolute().left(px(snap(-0.05 * w))).top(px(snap(-0.452 * iw))).w(px(iw)).h(px(snap(iw * FRONT)))
        }))
    }

    /// "Save files, Write the OS, ...": what is done, now, and next.
    fn step_line(&mut self) -> gpui::Div {
        let steps = self.steps();
        let now = steps.iter().position(|(s, _)| *s == self.step || (*s == Step::Flash && self.step == Step::Ready));
        let line = div().flex().flex_1().gap(px(8.)).justify_end();
        let Some(now) = now else { return line };
        let all = self.step == Step::Done;
        line.children(steps.iter().enumerate().map(|(i, (_, label))| {
            let done = i < now || all;
            let track = div().h(px(3.)).w_full().rounded(px(1.5)).bg(rgb(if i == now && !all { RED } else { LINE }));
            let full = |w: f32| div().h_full().rounded(px(1.5)).bg(white()).w(relative(w));
            // The step that has just been done fills its line.
            let track = match done {
                true if !still() && (i + 1 == now || (all && i == now)) => {
                    track.child(full(0.).with_animation(SharedString::from(format!("step-{label}")), Animation::new(Duration::from_millis(600)).with_easing(ease_in_out), move |d, t| d.w(relative(t))))
                }
                true => track.child(full(1.)),
                false => track,
            };
            div()
                .flex_1()
                .max_w(px(120.))
                .flex()
                .flex_col()
                .gap(px(7.))
                .child(track)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .whitespace_nowrap()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .when(i == now, |d| d.font_weight(FontWeight::BOLD))
                        .text_color(rgb(if done || i == now { 0xffffff } else { GREY }))
                        .when(done, |d| d.child(self.svg(CHECK, 14., 14.)))
                        .child(*label),
                )
        }))
    }

    /// How long is left; None while nothing says it yet.
    fn time_left(&mut self, p: f32) -> Option<String> {
        if self.demo {
            return Some(left_words((1. - p) * if self.flashing { 480. } else { 60. }));
        }
        // Timed from the start again: another job, or the same one after an error (the bar went back).
        let job = (self.step as u8, self.getting.is_some());
        let (t0, p0) = match self.pace {
            Some((j, t, p0, last)) if j == job && p >= last => (t, p0),
            _ => (Instant::now(), p),
        };
        self.pace = Some((job, t0, p0, p));
        // A download goes as fast as the internet does: nothing is known before.
        let guess = self.guess.filter(|_| self.getting.is_none());
        seconds_left(guess, t0.elapsed().as_secs_f32(), p0, p).map(left_words)
    }

    /// A body is paragraphs. "!" in front: a warning, with the battery beside it. ">": what to do now, after an error.
    /// "~": small, for those who want to know.
    fn paragraphs(&mut self, body: &str) -> Vec<gpui::Div> {
        // An error's small print is behind More (details).
        let error = self.error.is_some();
        body.split('\n')
            .map(str::trim)
            .filter(|p| !p.is_empty() && !(error && p.starts_with('~')))
            .map(|p| {
                if let Some(t) = p.strip_prefix('~') {
                    return small(t.to_string());
                }
                if let Some(t) = p.strip_prefix('!') {
                    return div()
                        .flex()
                        .gap(px(12.))
                        .text_size(px(15.))
                        .line_height(px(21.))
                        .child(self.svg(BATTERY, 14., 24.))
                        .child(div().flex_1().min_w_0().child(t.to_string()));
                }
                let text = |p: &str| div().text_size(px(16.)).line_height(px(23.)).child(p.to_string());
                match p.strip_prefix('>') {
                    Some(t) => div().pl(px(12.)).border_l_2().border_color(rgb(RED)).child(small("Do this now")).child(text(t).font_weight(FontWeight::SEMIBOLD)),
                    None => text(p),
                }
            })
            .collect()
    }

    /// An error's More, in the picture's place: what the words on the left leave out.
    pub(super) fn details(&self, body: &str) -> gpui::Div {
        let text = |t: &str| div().text_size(px(15.)).line_height(px(22.)).child(t.to_string());
        let log = log::path().map(|p| text(&format!("What happened is saved in {}.", p.display())));
        self.panel_box().child(
            self.list("details")
                .gap(px(14.))
                .child(div().text_size(px(18.)).line_height(px(25.)).font_weight(FontWeight::SEMIBOLD).child("More about this"))
                .children(body.split('\n').filter_map(|p| p.trim().strip_prefix('~')).map(text))
                .children(log)
                .children(self.folder_link("details-folder").filter(|_| !self.folder_shown())),
        )
    }

    /// "Show the folder": the one with the calculator's files.
    fn folder_link(&self, id: &'static str) -> Option<gpui::Div> {
        let f = self.saved.as_ref().map(|s| if self.step == Step::PutBack { s.files() } else { s.folder.clone() }).or_else(|| self.kept.clone())?;
        Some(div().flex().text_size(px(14.)).child(link(id, "Show the folder").on_click(move |_, _, _| open::folder(&f))))
    }

    /// Among the words on the left? An error has it there only when the files are to be copied by hand.
    fn folder_shown(&self) -> bool {
        match &self.error {
            Some((_, b)) => b.contains("Show the folder"),
            None => !self.flashing && !self.copying && !matches!(self.step, Step::Connect | Step::More),
        }
    }

    /// The screen says no without being an error of a job.
    fn trouble(&self) -> bool {
        use crate::cgplus::Home;
        match self.step {
            Step::Connect => matches!(self.home(), Home::Strange(_) | Home::CantRead(_) | Home::OldMenu),
            Step::Files => self.look_err.is_some() || self.look.as_ref().is_some_and(|l| l.layout() != self.want() && self.fits(l).is_err()),
            Step::Plus => self.go && self.look_err.is_some(),
            Step::PutBack | Step::Apps => self.look_err.is_some() || self.blocked().is_some(),
            _ => false,
        }
    }

    pub(super) fn ask_discord(&mut self, cx: &mut Context<Self>) {
        log::line("pressed Discord");
        self.asked = Some(false);
        open::web(DISCORD, cx);
        cx.notify();
    }

    /// Once the Discord was asked for: its address, for a computer where no page opened.
    pub(super) fn address(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let copied = self.asked?;
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(8.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(rgb(SOFT))
                .child(format!("No page? {}", DISCORD.trim_start_matches("https://")))
                .child(link("copy-address", if copied { "Copied" } else { "Copy" }).on_click(cx.listener(|this, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(DISCORD.into()));
                    this.asked = Some(true);
                    cx.notify();
                }))),
        )
    }

    /// Under what to do now: where people help, and what to send there.
    fn help(&self, cx: &mut Context<Self>) -> gpui::Div {
        let error = self.error.is_some();
        let log = log::path().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
        div()
            .pt(px(2.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(14.))
                    .child(button_outline("discord", "Get help on Discord").on_click(cx.listener(|this, _, _, cx| this.ask_discord(cx))))
                    .when(log.is_some(), |d| {
                        d.child(link("log", "Show log").on_click(|_, _, _| {
                            log::line("pressed Show log");
                            open::log_file()
                        }))
                    })
                    .when(error, |d| {
                        d.child(link("more", if self.more { "Less" } else { "More" }).on_click(cx.listener(|this, _, _, cx| {
                            this.more = !this.more;
                            this.pics.list.set_offset(point(px(0.), px(0.)));
                            cx.notify();
                        })))
                    }),
            )
            .children(log.map(|n| small(format!("Send {n} there."))))
            .children(self.address(cx))
    }

    /// The Done screens' quiet line.
    pub(super) fn discord_line(&self, cx: &mut Context<Self>) -> gpui::Div {
        small("")
            .child(div().flex().flex_wrap().gap_x(px(6.)).child("Questions, ideas, new versions:").child(link("discord", "Discord").on_click(cx.listener(|this, _, _, cx| this.ask_discord(cx)))))
            .children(self.address(cx))
    }

    fn progress(&mut self, p: f32) -> gpui::Div {
        if p <= 0. {
            (self.pace, self.guess) = (None, None);
        }
        let left = if p > 0. { self.time_left(p) } else { None };
        let first = match (self.flashing && self.writing, self.getting.is_some()) {
            (true, _) => "It takes 3 to 8 minutes",
            _ => "",
        };
        div()
            .pt(px(10.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(p > 0., |d| d.child(div().text_size(px(44.)).line_height(px(48.)).font_weight(FontWeight::SEMIBOLD).child(format!("{}%", (p * 100.) as u32))))
            .child(div().h(px(6.)).w_full().rounded(px(3.)).bg(rgb(LINE)).child(div().h_full().rounded(px(3.)).bg(rgb(RED)).w(relative(p.clamp(0., 1.)))))
            .child(div().h(px(22.)).text_size(px(16.)).line_height(px(22.)).child(left.unwrap_or_else(|| first.into())))
    }

    /// In the button's place while something is written.
    fn keep_in(&mut self) -> gpui::Div {
        let why = match (self.flashing, self.writing && !self.wiping) {
            (true, true) => "And don't press RESTART. If the write is cut off, the calculator is left without an OS.",
            (true, false) if self.wiping => "And don't press RESTART.",
            (true, false) => "Nothing is written yet.",
            _ => "Until this window says it's done.",
        };
        div()
            .flex()
            .gap(px(14.))
            .child(self.svg(PLUG, 26., 40.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(24.)).line_height(px(30.)).font_weight(FontWeight::BOLD).child("Keep the cable in"))
                    .child(div().pt(px(2.)).text_size(px(14.)).line_height(px(19.)).child(why)),
            )
    }

    pub(super) fn page(&mut self, w: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let size = w.viewport_size();
        let (all, high) = (f32::from(size.width), f32::from(size.height));
        // A very wide window keeps the two halves together.
        let wide = all.min(1240.);
        // A low window (1920 x 1080 at 200 %): wider words and all buttons in one row, so what to do now needs no scrolling.
        let low = high < 600.;
        let lists = self.error.is_none() && matches!(self.step, Step::More | Step::Plus | Step::Apps | Step::MyFiles | Step::Storage);
        let words_w = if low { (wide * if lists { 0.46 } else { 0.58 }).clamp(312., 560.) } else { (wide * 0.36).clamp(312., 420.) };
        let gap = if wide > 800. { 44. } else { 24. };
        let (pane_w, pane_h) = (wide - EDGE - words_w - gap, high - HEADER);
        let list_w = (pane_w - EDGE).min(700.);

        let (headline, body, bar) = self.screen();
        let busy = self.flashing || self.copying || self.getting.is_some();
        let holding = self.flashing || self.copying || (self.getting.is_some() && !(self.flow && !self.flow_written));
        let page = (self.step, self.error.is_some(), w.viewport_size());
        if self.pics.list_of != Some(page) {
            if self.pics.list_of.is_none_or(|p| (p.0, p.1) != (page.0, page.1)) {
                self.pics.list.set_offset(point(px(0.), px(0.)));
                self.pics.words.set_offset(point(px(0.), px(0.)));
                if self.pics.list_of.is_some() {
                    (self.more, self.asked) = (false, None);
                }
            }
            self.pics.list_of = Some(page);
        }
        self.pics.again = !self.pics.again;
        if self.pics.again {
            w.request_animation_frame();
        }
        self.pics.wide = list_w > 420.;
        self.list_h = pane_h - 280.;
        let panel = self.panel(cx);
        let notes = self.notes(cx);
        let acts = if busy { Acts::default() } else { self.acts(cx) };
        // Red, or what the app waits for in its place.
        let slot = acts.main.map(|b| div().h(px(48.)).flex().child(b)).or(acts.wait.map(|t| {
            div().h(px(48.)).flex().child(div().h_full().px(px(18.)).flex().items_center().rounded(px(8.)).bg(rgb(0x1a1a1a)).text_size(px(16.)).text_color(rgb(SOFT)).child(t))
        }));
        // Only where there is room for all of it.
        let peek = self.peek().filter(|_| panel.is_some() && high >= if self.step == Step::Storage { 860. } else { 740. }).map(|n| self.peek_at(n, words_w, w.scale_factor(), cx));
        let keep = holding.then(|| self.keep_in());
        let steps = self.step_line();
        let paragraphs = self.paragraphs(&body);
        let bar = bar.map(|p| self.progress(p));
        let words_bar = scroll_bar(&self.pics.words).map(|b| b.right(px(-12.)));
        let folder = self.folder_link("folder").filter(|_| self.folder_shown());
        let help = (!busy && (self.error.is_some() || self.trouble())).then(|| self.help(cx));
        if self.demo && self.pics.again {
            // For the check that a screen's words fit (tools/error-screens.py).
            let (room, over) = (f32::from(self.pics.words.bounds().size.height), f32::from(self.pics.words.max_offset().height));
            log::line(&format!("words: window {all:.0}x{high:.0}, {room:.0} high, {over:.0} too many, list {:.0} too many", f32::from(self.pics.list.max_offset().height)));
        }
        let right: AnyElement = match panel {
            Some(p) => div().relative().w(px(list_w)).h_full().child(p).children(scroll_bar(&self.pics.list).map(|b| b.right(px(-10.)))).into_any_element(),
            None => {
                let shot = self.shot();
                self.scene(shot, pane_w, pane_h, w.scale_factor(), cx).into_any_element()
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w(px(wide))
                    .h(px(HEADER))
                    .flex_none()
                    .px(px(EDGE))
                    .pt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(if wide > 800. { 44. } else { 22. }))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(10.))
                            .child(img(self.icon.clone()).size(px(34.)))
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Casio Unlocked")),
                    )
                    .child(steps),
            )
            .child(
                div()
                    .w(px(wide))
                    .flex_1()
                    .min_h_0()
                    .pl(px(EDGE))
                    .flex()
                    .gap(px(gap))
                    .child(
                        div()
                            .relative()
                            .children(words_bar)
                            .w(px(words_w))
                            .h_full()
                            .flex_none()
                            .pt(px(if low { 8. } else { 32. }))
                            .pb(px(if low { 14. } else { 28. }))
                            .flex()
                            .flex_col()
                            .gap(px(if low { 8. } else { 12. }))
                            .child(
                                div()
                                    .id("words")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.pics.words)
                                    .flex()
                                    .flex_col()
                                    .gap(px(if low { 8. } else { 12. }))
                                    .child(
                                        div()
                                            .text_size(px(if self.error.is_some() { 28. } else { 30. }))
                                            .line_height(px(if self.error.is_some() { 34. } else { 36. }))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .when(self.error.is_some(), |d| d.text_color(rgb(RED)))
                                            .child(headline.trim_end_matches('.').to_string()),
                                    )
                                    .children(paragraphs)
                                    .children(bar)
                                    .children(notes)
                                    .children(peek)
                                    .children(folder)
                                    .children(help),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .h(px(if low && !holding { 48. } else { 96. }))
                                    .flex()
                                    .when(!low || holding, |d| d.flex_col())
                                    .when(low, |d| d.items_center())
                                    .gap(px(12.))
                                    .children(keep)
                                    .children(slot)
                                    .when(!busy, |d| d.child(div().flex().flex_wrap().gap(px(8.)).children(acts.more))),
                            ),
                    )
                    .child(div().flex_1().min_w_0().h_full().child(right)),
            )
    }
}
