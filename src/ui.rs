//! The window: Connect, Flash, Apps, Done (Restore: Connect, Flash, Done; Add apps: Connect, Apps, Done).
//! A write that changes the storage layout has the files around it: Save files, Flash, Files back (layout.rs).
//! Jailbreak makes the storage 15 MB by default (model 876 on 02.20; any other calculator quietly gets the
//! normal jailbreak). "Legacy storage" on the first screen keeps 4.7 MB.
//! Black, white text, one red accent.

use crate::apps::{self, Look};
use crate::cudb;
use crate::device::{self, Usb};
use crate::files::{self, Saved};
use crate::job::{Job, Msg, Why};
use crate::layout::{Known, Layout};
use crate::link::{self, UpEv, UpFail, UpMsg};
use crate::log;
use crate::payload::{self, APPS, Action, Kit, Menu};
use crate::proto::Event;
use crate::storage::{self, Drive};
use crate::update::{self, Latest};
use gpui::{
    App, Application, Bounds, ClickEvent, ExternalPaths, Context, FocusHandle, FontWeight, Hsla, Image, ImageFormat, KeyDownEvent, SharedString,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, img, prelude::*, px, relative, rgb, size,
};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

const RED: u32 = 0xff1a08;
const RED_HOVER: u32 = 0xff4a3a;
const TRACK: u32 = 0x262626;
/// Secondary text: descriptions, credits, the space line.
const GREY: u32 = 0x9a9a9a;
fn restore_line() -> String {
    format!("Puts Casio's own OS back. {RESTORE_NOTE}")
}

/// The one line about what Restore leaves behind.
const RESTORE_NOTE: &str = "Your files stay. Add-ins won't run until you jailbreak again.";
/// What has to be typed before Erase and restore may start.
const ERASE: &str = "ERASE";
/// Only a Mac has done this to a real 875, so only a Mac offers it.
const CAN_RECOVER: bool = cfg!(target_os = "macos");
const ICON: &[u8] = include_bytes!("../assets/icon-128.png");

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Step {
    Connect,
    /// Erase and restore: says what is lost, and waits for ERASE to be typed.
    Confirm,
    /// USB Flash mode: copy the calculator's files to this computer, because the write blanks its storage.
    Files,
    /// The files are saved (or don't need to be): waiting for OS Update mode.
    Ready,
    Flash,
    /// USB Flash mode again: the files go back.
    PutBack,
    Apps,
    /// Update CG100+: its own screen, over the cable or in USB Flash mode.
    Update,
    Done,
}

/// How Update CG100+ gets the file there.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Route {
    /// CG100+ is open with the cable in: it receives the file over its own link, saves it and restarts.
    Cable,
    /// USB Flash mode: the file is copied to the drive, read back and the drive ejected.
    Flash,
}

/// Where a cable update is.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Asking,
    Sending(usize, usize),
    /// Seconds since the last part went (the demo sets it; a real run counts from `up_t`).
    Saving(u64),
}

/// Leaving CG100+ for USB Flash mode, in one sentence.
const TO_FLASH: &str = "Press HOME on the calculator to leave CG100+, unplug the cable, plug it back in, and choose USB Flash.";

enum CopyMsg {
    Progress(usize, usize),
    /// My files: this many of the person's own files went into \CUDB\.
    MyFiles(usize),
    /// Save files: all of them are on this computer, checked.
    Saved(Saved),
    /// Files back: all of them are on the calculator again, checked. The apps can go on next.
    Back,
    /// Saving or putting back stopped: headline, body, and what the log gets (no file names in it).
    FilesFailed(String, String, String),
    /// Update CG100+: the calculator already had this one; nothing was written.
    Same,
    Ejecting,
    Failed(String, String, bool),
    Done,
}

/// One of the person's own files in the Apps step's My files list.
struct MyFile {
    path: std::path::PathBuf,
    /// Its file name, shown while it's read and when it can't be added.
    name: String,
    state: FileState,
}

enum FileState {
    Reading,
    Ready(cudb::Item),
    Bad(String),
}

/// The app's own update, offered quietly on the first screen.
enum SelfUp {
    Idle,
    /// A newer build is out; the first screen offers it.
    Offer(Latest),
    /// Downloading and checking it (bytes, total). The actions wait meanwhile.
    Getting(Latest, u64, u64),
    /// It didn't work (the reason is in the log); this build carries on.
    Failed,
    /// This run was started by an update from that version.
    Updated(String),
}

struct Installer {
    step: Step,
    /// Jailbreak with the 15 MB storage: on unless "Legacy storage (4.7 MB)" is ticked on the first screen.
    storage_on: bool,
    /// The image the write uses is the 15 MB one (from the job's Image line). False when a calculator that
    /// can't take it got the normal jailbreak instead.
    big_image: bool,
    /// The calculator said its storage layout changes with this write, so the files come first.
    asked_files: bool,
    /// Its drive as seen in the Save files step.
    seen: Option<Layout>,
    /// The backup, from when it's complete until the files are back.
    saved: Option<Saved>,
    /// Where the backup is, once the files are back.
    kept: Option<std::path::PathBuf>,
    /// Blanking the storage (the OS on the calculator is still the old one).
    wiping: bool,
    /// What an earlier try in this session left behind: CutOff (no OS) or WipeCut (old OS, empty storage).
    broken: Option<Why>,
    /// The flash job running is the OS ERROR rescue.
    rescuing: bool,
    /// Jailbreak or Restore stock OS, chosen on the first screen.
    action: Action,
    usb: Usb,
    flash_rx: Option<Receiver<Msg>>,
    flashing: bool,
    version: Option<String>,
    model: Option<String>,
    kit: Option<Kit>,
    writing: bool,
    progress: f32,
    /// (headline, body, button) shown instead of the normal screen for the step.
    error: Option<(String, String)>,
    cut_off: bool,
    fail: Option<Why>,
    drive: Option<Drive>,
    apps: Vec<bool>,
    /// Add apps on its own: a calc that's already jailbroken, in USB Flash mode. No OS write, no menu copy.
    apps_only: bool,
    /// The drive as read when it showed up (free space, menu, which apps are already there).
    look: Option<Look>,
    look_rx: Option<Receiver<Result<Look, String>>>,
    look_err: Option<String>,
    /// Tick of the last failed read, so a drive that won't mount isn't retried every second.
    look_failed: u32,
    copy_rx: Option<Receiver<CopyMsg>>,
    copying: bool,
    /// My files: notes, sheets, tables, pictures and PDFs to copy with the apps (src/cudb.rs).
    my_files: Vec<MyFile>,
    /// The Apps step shows the My files panel instead of the app list.
    files_view: bool,
    /// Why the file chooser didn't open, shown on the panel.
    files_msg: Option<String>,
    file_tx: std::sync::mpsc::Sender<(std::path::PathBuf, Result<cudb::Item, String>)>,
    file_rx: Receiver<(std::path::PathBuf, Result<cudb::Item, String>)>,
    /// How many of them the last copy put on the calculator.
    files_copied: usize,
    eject_only: bool,
    /// Update CG100+ was chosen on the first screen.
    up_mode: bool,
    /// The cable update while it runs (Linux helper).
    up_rx: Option<Receiver<UpMsg>>,
    up_phase: Phase,
    /// When the saving began, for the clock on screen.
    up_t: Option<Instant>,
    /// Why the cable isn't used any more this session (it failed once): USB Flash then.
    up_cable_off: Option<String>,
    up_by_cable: bool,
    up_same: bool,
    self_up: SelfUp,
    self_up_rx: Option<Receiver<update::Msg>>,
    ticks: u32,
    icon: Arc<Image>,
    demo: bool,
    /// May this app write to a calculator in OS Update mode? On a Mac that takes root, checked at start.
    allowed: bool,
    /// The Mac's password prompt is open (or the app is reopening after it): its result comes here.
    admin_rx: Option<Receiver<Result<(), String>>>,
    /// Why it didn't reopen, in a few words.
    admin_msg: Option<String>,
    /// What has been typed on the Confirm step.
    typed: String,
    focus: FocusHandle,
    font: SharedString,
}

impl Installer {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                if this.update(cx, |s, cx| s.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (file_tx, file_rx) = channel();
        let mut me = Installer {
            step: Step::Connect,
            storage_on: true,
            big_image: false,
            asked_files: false,
            seen: None,
            saved: None,
            kept: None,
            wiping: false,
            broken: None,
            rescuing: false,
            action: Action::Jailbreak,
            usb: device::usb(),
            flash_rx: None,
            flashing: false,
            version: None,
            model: None,
            kit: None,
            writing: false,
            progress: 0.0,
            error: None,
            cut_off: false,
            fail: None,
            drive: None,
            apps: apps::default_picks(true),
            apps_only: false,
            look: None,
            look_rx: None,
            look_err: None,
            look_failed: 0,
            copy_rx: None,
            copying: false,
            my_files: vec![],
            files_view: false,
            files_msg: None,
            file_tx,
            file_rx,
            files_copied: 0,
            eject_only: false,
            up_mode: false,
            up_rx: None,
            up_phase: Phase::Asking,
            up_t: None,
            up_cable_off: None,
            up_by_cable: false,
            up_same: false,
            self_up: SelfUp::Idle,
            self_up_rx: None,
            ticks: 0,
            icon: Arc::new(Image::from_bytes(ImageFormat::Png, ICON.to_vec())),
            demo: false,
            allowed: device::can_write(),
            admin_rx: None,
            admin_msg: None,
            typed: String::new(),
            focus: cx.focus_handle(),
            font: pick_font(cx),
        };
        log::line(&format!("permission to write in OS Update mode: {}", if me.allowed { "yes" } else { "no" }));
        if let Ok(d) = std::env::var("CU_DEMO") {
            me.allowed |= !d.starts_with("noadmin");
            me.demo(&d);
        } else {
            if let Ok(from) = std::env::var("CU_UPDATED_FROM") {
                log::line(&format!("update: this is {} (updated from {from})", update::VERSION));
                me.self_up = SelfUp::Updated(from);
            }
            let (tx, rx) = channel();
            update::start_check(tx);
            me.self_up_rx = Some(rx);
        }
        me
    }

    /// CU_DEMO=<state>: shows a state without a calculator, for screenshots.
    fn demo(&mut self, d: &str) {
        self.demo = true;
        let ev = |s: &mut Self| {
            s.on_flash(Msg::Ev(Event::Version("02.00.0212".into())));
            s.on_flash(Msg::Ev(Event::Model("876".into())));
            s.on_flash(Msg::Ev(Event::Image(Kit::M876.image().into())));
        };
        match d {
            "found" | "noadmin-found" => self.usb = Usb::Update,
            "noadmin" => self.usb = Usb::None,
            "restoring" => {
                self.action = Action::Restore;
                self.step = Step::Flash;
                self.flashing = true;
                self.on_flash(Msg::Ev(Event::Version("02.20.0202".into())));
                self.on_flash(Msg::Ev(Event::Model("876".into())));
                self.on_flash(Msg::Ev(Event::Image(Kit::M876.stock_image().unwrap().into())));
                self.on_flash(Msg::Ev(Event::WriteStarted));
                self.on_flash(Msg::Ev(Event::Progress(2100, 2880)));
            }
            "restored" => {
                self.action = Action::Restore;
                self.on_flash(Msg::Done(Action::Restore, Kit::M876));
            }
            "recover-confirm" | "recover-typed" => {
                self.usb = Usb::Update;
                self.action = Action::Recover875;
                self.step = Step::Confirm;
                self.typed = if d == "recover-typed" { ERASE.into() } else { "ERA".into() };
            }
            "recover-wiping" | "recover-writing" | "recover-cutoff" | "recover-wipecut" | "recover-before" | "recover-oserror" => {
                self.usb = Usb::Update;
                self.action = Action::Recover875;
                self.step = Step::Flash;
                self.flashing = true;
                if !matches!(d, "recover-before" | "recover-oserror") {
                    self.on_flash(Msg::Ev(Event::Version("02.00.2202".into())));
                    self.on_flash(Msg::Ev(Event::Model("875".into())));
                    self.on_flash(Msg::Ev(Event::Image(Kit::M875.stock_image().unwrap().into())));
                    self.on_flash(Msg::Ev(Event::WipeStarted));
                    self.on_flash(Msg::Ev(Event::Progress(2100, 7872)));
                }
                if matches!(d, "recover-writing" | "recover-cutoff") {
                    self.on_flash(Msg::Ev(Event::WriteStarted));
                    self.on_flash(Msg::Ev(Event::Progress(6400, 7872)));
                }
                match d {
                    "recover-cutoff" => self.on_flash(Msg::Failed(Why::CutOff, "81% OS packet 1409/2880: bulk IN: Pipe error".into())),
                    "recover-wipecut" => self.on_flash(Msg::Failed(Why::WipeCut, "26% storage packet 2101/4992: DATA OUT: Input/Output Error".into())),
                    "recover-before" => self.on_flash(Msg::Failed(Why::Before, "calc did not come back on USB within 120 s".into())),
                    "recover-oserror" => self.on_flash(Msg::Failed(Why::OsError, "calc is in OS ERROR mode (check answered with NAK 04)".into())),
                    _ => {}
                }
            }
            "recover-done" => {
                self.action = Action::Recover875;
                self.on_flash(Msg::Done(Action::Recover875, Kit::M875));
            }
            "storage" => self.usb = Usb::Storage,
            "selfup-offer" | "selfup-getting" | "selfup-failed" | "selfup-updated" => {
                let l = Latest { version: "0.5.1".into(), url: String::new(), sha256: String::new(), size: 9_300_000 };
                self.self_up = match d {
                    "selfup-offer" => SelfUp::Offer(l),
                    "selfup-getting" => SelfUp::Getting(l, 4_100_000, 9_300_000),
                    "selfup-failed" => SelfUp::Failed,
                    _ => SelfUp::Updated("0.4.0".into()),
                };
            }
            "addapps" | "addapps-full" | "addapps-old" | "addapps-nomenu" => {
                self.usb = Usb::Storage;
                self.add_apps();
                self.drive = Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 4_500_000 });
                let menu = match d {
                    "addapps-old" => Menu::Old,
                    "addapps-nomenu" => Menu::Missing,
                    _ => Menu::Ok,
                };
                // CG100+ already there and current, as on a calc that had it copied before.
                let have = vec![("CGOS.g3a", crate::payload::size("CGOS.g3a"), true)];
                self.look = Some(Look { free: 4_312_000, menu, have, menu_is: None, total: 0, files: vec![], big: false, old_loader: false });
                if d == "addapps-full" {
                    self.apps = vec![true; APPS.len()];
                    self.look.as_mut().unwrap().free = 900_000;
                }
            }
            "reading" => {
                self.step = Step::Flash;
                self.flashing = true;
                self.on_flash(Msg::Ev(Event::Version("02.00.0212".into())));
            }
            "flashing" => {
                self.step = Step::Flash;
                self.flashing = true;
                ev(self);
                self.on_flash(Msg::Ev(Event::WriteStarted));
                self.on_flash(Msg::Ev(Event::Progress(1065, 2880)));
            }
            d if d.starts_with("storage-") => self.demo_storage(d),
            "cutoff" => {
                self.step = Step::Flash;
                ev(self);
                self.on_flash(Msg::Failed(Why::CutOff, "36% calc stopped answering".into()));
            }
            "refused" => {
                self.step = Step::Flash;
                self.on_flash(Msg::Failed(Why::Refused, crate::payload::pick(b"875", Some("02.10.0202"), false).unwrap_err()));
            }
            "oserror" => {
                self.step = Step::Flash;
                self.on_flash(Msg::Failed(Why::OsError, String::new()));
            }
            "wrongmode" => {
                self.step = Step::Flash;
                self.on_flash(Msg::Failed(Why::WrongMode, String::new()));
            }
            "apps-wait" | "apps" | "apps875" | "apps875-15" | "nospace" | "copying" => {
                let k = if d.starts_with("apps875") { Kit::M875 } else { Kit::M876 };
                self.storage_on = d != "apps875";
                if let Some(i) = k.storage_image().filter(|_| d == "apps875-15") {
                    self.on_flash(Msg::Ev(Event::Image(i.into())));
                }
                self.on_flash(Msg::Done(Action::Jailbreak, k));
                if d != "apps-wait" {
                    self.drive = Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 4_500_000 });
                    self.look = Some(Look { free: 4_480_000, menu: Menu::Missing, have: vec![], menu_is: None, total: 0, files: vec![], big: false, old_loader: false });
                }
                if d == "apps875-15" {
                    let l = self.look.as_mut().unwrap();
                    (l.free, l.total) = (14_900_000, crate::layout::BIG_BYTES);
                }
                if d == "nospace" {
                    self.on_copy(no_space(1_500_000, 900_000));
                }
                if d == "copying" {
                    self.copying = true;
                    self.progress = 0.66;
                }
            }
            "found-link" => self.usb = Usb::Link,
            d if d.starts_with("update") => self.demo_update(d),
            "done" => self.step = Step::Done,
            "addapps-done" => {
                self.apps_only = true;
                self.step = Step::Done;
            }
            "myfiles" | "myfiles-empty" | "myfiles-done" => {
                self.usb = Usb::Storage;
                self.add_apps();
                self.drive = Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 15_000_000 });
                let have = vec![("CGOS.g3a", crate::payload::size("CGOS-giac.g3a"), true)];
                self.look = Some(Look { free: 9_870_000, menu: Menu::Ok, have, menu_is: None, total: 15_000_000, files: vec![], big: true, old_loader: false });
                self.files_view = true;
                if d != "myfiles-empty" {
                    let item = |kind, title: &str, ext, len, pages, note: Option<&str>| {
                        FileState::Ready(cudb::Item { src: Default::default(), kind, title: title.into(), ext, data: vec![0; len], pages, note: note.map(Into::into) })
                    };
                    for (name, state) in [
                        ("Revision notes.txt", item(cudb::Kind::Note, "Revision notes", ".TXT", 12_400, 0, None)),
                        ("C3 formulae.md", item(cudb::Kind::Sheet, "C3 formulae", ".MD", 3_100, 0, None)),
                        ("Results.csv", item(cudb::Kind::Table, "Results", ".CSV", 1_800, 0, None)),
                        ("Unit circle.png", item(cudb::Kind::Image, "Unit circle", ".CUI", 96_000, 1, Some("made 1152 x 648 (it was 4000 x 2250)"))),
                        ("Mark scheme Nov 20.pdf", item(cudb::Kind::Pdf, "Mark scheme Nov 20", ".CUI", 1_752_027, 24, None)),
                        ("song.mp3", FileState::Bad(format!("not a file My files takes: {}", cudb::TAKES))),
                        ("Textbook.pdf", FileState::Reading),
                    ] {
                        self.my_files.push(MyFile { path: name.into(), name: name.into(), state });
                    }
                }
                if d == "myfiles-done" {
                    self.my_files.truncate(5);
                    self.files_copied = 5;
                    self.step = Step::Done;
                }
            }
            _ => {}
        }
    }

    /// The storage unlock's demo states.
    fn demo_storage(&mut self, d: &str) {
        let entry = |n: &str, size| files::Entry { name: n.into(), size, sha: String::new(), dir: false };
        let list = vec![entry("mpm.bin", 8512), entry("CGOS.g3a", 1_105_000), entry("CGDoom.g3a", 284_308), entry("DOOM1.WAD", 773_077), entry("CG100P.CFG", 412)];
        let look = |total: u64, list: &[files::Entry]| Look {
            free: total - files::need(list),
            menu: Menu::Ok,
            have: vec![],
            menu_is: None,
            total,
            files: list.to_vec(),
            big: apps::is_big(total),
            old_loader: false,
        };
        let drive = || Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 4_766_208 });
        let saved = Saved { folder: "/home/you/Documents/Casio Unlocked/Calculator files 2026-12-09 22-04".into(), list: list.clone() };
        // "storage-off-...": Legacy storage ticked.
        self.storage_on = !d.starts_with("storage-off");
        if d.starts_with("storage-off-restore") {
            self.action = Action::Restore;
        }
        match d {
            "storage-tick" => self.usb = Usb::Update,
            "storage-tick-flash" => self.usb = Usb::Storage,
            "storage-save-wait" => self.enter_files(false),
            "storage-off-wait" | "storage-off-restore-wait" => self.enter_files(true),
            "storage-save" | "storage-save-same" | "storage-save-full" | "storage-off-save" | "storage-saving" => {
                self.usb = Usb::Storage;
                self.enter_files(false);
                self.drive = drive();
                self.look = Some(match d {
                    "storage-save" | "storage-saving" => look(crate::layout::STOCK_BYTES, &list),
                    "storage-off-save" => look(crate::layout::BIG_BYTES, &list),
                    "storage-save-same" => look(crate::layout::BIG_BYTES, &list),
                    _ => look(crate::layout::BIG_BYTES, &[entry("BIG.BIN", 9_000_000)]),
                });
                if d == "storage-save-full" {
                    self.storage_on = false;
                }
                if d == "storage-saving" {
                    self.copying = true;
                    self.progress = 0.4;
                }
            }
            "storage-save-failed" => {
                self.enter_files(false);
                self.on_copy(save_failed(files::Fail::Read("CGDoom.g3a".into(), "Input/output error (os error 5)".into())));
            }
            "storage-ready" | "storage-ready-update" => {
                self.usb = if d == "storage-ready" { Usb::None } else { Usb::Update };
                self.seen = Some(Layout::Stock);
                self.on_copy(CopyMsg::Saved(saved));
            }
            "storage-wiping" | "storage-writing" | "storage-wipecut" | "storage-cutoff" | "storage-oserror" | "storage-rescued" => {
                self.saved = Some(saved);
                self.step = Step::Flash;
                self.flashing = true;
                self.on_flash(Msg::Ev(Event::Version("02.20.0202".into())));
                self.on_flash(Msg::Ev(Event::Model("876".into())));
                self.on_flash(Msg::Ev(Event::Image(Kit::M876.storage_image().unwrap().into())));
                self.on_flash(Msg::Ev(Event::WipeStarted));
                self.on_flash(Msg::Ev(Event::Progress(1500, 7872)));
                if d == "storage-writing" || d == "storage-cutoff" {
                    self.on_flash(Msg::Ev(Event::WriteStarted));
                    self.on_flash(Msg::Ev(Event::Progress(6100, 7872)));
                }
                match d {
                    "storage-wipecut" => self.on_flash(Msg::Failed(Why::WipeCut, "19% calc stopped answering".into())),
                    "storage-cutoff" => self.on_flash(Msg::Failed(Why::CutOff, "77% calc stopped answering".into())),
                    "storage-oserror" => {
                        self.usb = Usb::Update;
                        self.on_flash(Msg::Failed(Why::OsError, String::new()));
                    }
                    "storage-rescued" => self.on_flash(Msg::Failed(Why::OsError, device::RESCUED.into())),
                    _ => {}
                }
            }
            "storage-back-wait" | "storage-back" | "storage-back-failed" => {
                self.saved = Some(saved);
                self.on_flash(Msg::Done(Action::Jailbreak, Kit::M876));
                if d != "storage-back-wait" {
                    self.usb = Usb::Storage;
                    self.drive = drive();
                    self.look = Some(look(crate::layout::BIG_BYTES, &[]));
                }
                if d == "storage-back-failed" {
                    let f = self.saved.as_ref().unwrap().files();
                    self.on_copy(back_failed(files::Fail::Write("DOOM1.WAD".into(), "Input/output error (os error 5)".into()), &f));
                }
            }
            "storage-done" => {
                self.kept = Some(saved.folder);
                self.seen = Some(Layout::Big);
                self.kit = Some(Kit::M876);
                self.big_image = true;
                self.step = Step::Done;
            }
            "storage-off-restore-done" => {
                self.kept = Some(saved.folder);
                self.on_flash(Msg::Done(Action::Restore, Kit::M876));
            }
            _ => {}
        }
    }

    /// Update CG100+ demo states.
    fn demo_update(&mut self, d: &str) {
        self.enter_update();
        let drive = || Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 4_500_000 });
        // An older CG100+ on the drive, CG100P.CFG and DOOM beside it.
        let old = vec![("CGOS.g3a", 776_696, false), ("CGDoom.g3a", 276_376, false)];
        match d {
            "update" => self.usb = Usb::None,
            "update-osmode" => self.usb = Usb::Update,
            "update-link" => self.usb = Usb::Link,
            "update-fallback" => {
                self.usb = Usb::Link;
                self.up_cable_off = Some("CG100+ didn't come back after saving".into());
            }
            "update-flash" | "update-full" | "update-same" | "update-copying" => {
                self.usb = Usb::Storage;
                self.drive = drive();
                let have = if d == "update-same" { vec![("CGOS.g3a", payload::size("CGOS.g3a"), true)] } else { old };
                let free = if d == "update-full" { 120_000 } else { 1_850_000 };
                self.look = Some(Look { free, menu: Menu::Ok, have, menu_is: None, total: 0, files: vec![], big: false, old_loader: false });
                if d == "update-copying" {
                    self.copying = true;
                    self.progress = 0.4;
                }
            }
            "update-asking" | "update-sending" | "update-saving" => {
                self.usb = Usb::Link;
                self.up_rx = Some(channel().1);
                self.up_phase = match d {
                    "update-asking" => Phase::Asking,
                    "update-sending" => Phase::Sending(301_000, link::packed_cgos()),
                    _ => Phase::Saving(135),
                };
            }
            "update-noanswer" | "update-timeout" | "update-notsaved" | "update-refused" => {
                self.usb = Usb::Link;
                self.on_up(UpMsg::Failed(match d {
                    "update-noanswer" => UpFail::NoAnswer,
                    "update-timeout" => UpFail::Timeout(601),
                    "update-refused" => UpFail::Refused("error 5".into()),
                    _ => UpFail::NotSaved("put CGOS.g3a 412672 -5".into()),
                }));
            }
            "update-nospace" => {
                self.usb = Usb::Storage;
                self.drive = drive();
                self.on_copy(CopyMsg::Failed("Not enough space.".into(), update_no_space(1_056_768, 120_000), false));
            }
            "update-done-cable" => self.on_up(UpMsg::Done(format!("put CGOS.g3a {} 0", payload::size("CGOS.g3a")))),
            "update-done" => self.on_copy(CopyMsg::Done),
            "update-done-same" => {
                self.on_copy(CopyMsg::Same);
                self.on_copy(CopyMsg::Done);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticks += 1;
        self.poll_admin(cx);
        let mut got = false;
        while let Ok((p, r)) = self.file_rx.try_recv() {
            if let Some(f) = self.my_files.iter_mut().find(|f| f.path == p && matches!(f.state, FileState::Reading)) {
                log::line(&format!("my files: {}", match &r { Ok(i) => format!("{} of {} B", i.kind.tag(), i.data.len()), Err(e) => format!("not added: {e}") }));
                f.state = match r {
                    Ok(i) => FileState::Ready(i),
                    Err(e) => FileState::Bad(e),
                };
                got = true;
            }
        }
        if got {
            cx.notify();
        }
        if self.demo {
            return;
        }
        self.poll_self_up(cx);
        // No device enumeration while the write runs.
        let usb = if self.flashing { self.usb.clone() } else { device::usb() };
        if usb != self.usb {
            log::line(&format!("usb: {usb:?}"));
            self.usb = usb;
            cx.notify();
        }
        if let Some(rx) = &self.flash_rx {
            let mut msgs = vec![];
            loop {
                match rx.try_recv() {
                    Ok(m) => msgs.push(m),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        // The job sends its result and then closes the channel, so both can land in one tick.
                        let ended = msgs.iter().any(|m| matches!(m, Msg::Done(..) | Msg::Failed(..)));
                        if self.flashing && !ended {
                            msgs.push(Msg::Failed(Why::Before, "the flash job ended without a result".into()));
                        }
                        break;
                    }
                }
            }
            for m in msgs {
                self.on_flash(m);
            }
            cx.notify();
        }
        if let Some(rx) = &self.copy_rx {
            let mut msgs = vec![];
            while let Ok(m) = rx.try_recv() {
                msgs.push(m);
            }
            for m in msgs {
                self.on_copy(m);
            }
            cx.notify();
        }
        if let Some(rx) = &self.up_rx {
            let mut msgs = vec![];
            let mut closed = false;
            loop {
                match rx.try_recv() {
                    Ok(m) => msgs.push(m),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
            let ended = msgs.iter().any(|m| matches!(m, UpMsg::Done(_) | UpMsg::Failed(_)));
            for m in msgs {
                self.on_up(m);
            }
            if closed && !ended && self.up_rx.is_some() {
                self.on_up(UpMsg::Failed(UpFail::Helper("the cable job ended without a result".into())));
            }
            cx.notify(); // also keeps the saving clock moving
        }
        if matches!(self.step, Step::Apps | Step::Update | Step::Files | Step::PutBack) && !self.copying && self.ticks % 4 == 0 {
            let d = storage::find();
            if d != self.drive {
                log::line(&format!("drive: {d:?}"));
                self.drive = d;
                self.look = None;
                self.look_rx = None;
                self.look_err = None;
                self.look_failed = 0;
                cx.notify();
            }
            let retry = self.look_failed == 0 || self.ticks.wrapping_sub(self.look_failed) >= 20;
            if let (Some(drive), None, None, true) = (&self.drive, &self.look, &self.look_rx, retry) {
                let drive = drive.clone();
                let (tx, rx) = channel();
                let files = matches!(self.step, Step::Files | Step::PutBack);
                let kit = self.kit;
                std::thread::spawn(move || {
                    let r = storage::mount(&drive)
                        .and_then(|root| if files { apps::look_files(&root) } else { Ok(apps::look_for(&root, storage::free(&root), storage::total(&root), kit)) });
                    let _ = tx.send(r.map_err(|e| e.to_string()));
                });
                self.look_rx = Some(rx);
            }
        }
        if let Some(rx) = &self.look_rx {
            match rx.try_recv() {
                Ok(Ok(l)) => {
                    if l.total > 0 {
                        log::line(&format!("storage: {} bytes ({}), {} files in {} bytes, {} free", l.total, l.layout().tag(), l.count(), l.used(), l.free));
                    }
                    log::line(&format!("drive read: {} free, menu {:?}, ours {:?}, have {:?}", l.free, l.menu, l.menu_is, l.have));
                    self.look = Some(l);
                    self.look_err = None;
                    self.look_rx = None;
                    cx.notify();
                }
                Ok(Err(e)) => {
                    log::line(&format!("drive read failed: {e}"));
                    self.look_err = Some(e);
                    self.look_failed = self.ticks.max(1);
                    self.look_rx = None;
                    cx.notify();
                }
                Err(TryRecvError::Disconnected) => self.look_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    fn on_flash(&mut self, m: Msg) {
        match &m {
            // One line per whole percent, not per packet.
            Msg::Ev(Event::Progress(n, t)) if *n > 1 && n * 100 / t == (n - 1) * 100 / t => {}
            m => log::line(&m.line()),
        }
        match m {
            Msg::Ev(Event::Version(v)) => self.version = Some(v),
            Msg::Ev(Event::Model(m)) => self.model = Some(m),
            Msg::Ev(Event::Image(i)) => {
                self.kit = Some(if i.contains("875") { Kit::M875 } else { Kit::M876 });
                self.big_image = [Kit::M876, Kit::M875].iter().any(|k| Some(i.as_str()) == k.storage_image());
            }
            Msg::Ev(Event::WipeStarted) => (self.writing, self.wiping) = (true, true),
            Msg::Ev(Event::WriteStarted) => (self.writing, self.wiping) = (true, false),
            Msg::Ev(Event::Progress(n, t)) => self.progress = n as f32 / t as f32,
            Msg::Ev(_) => {}
            Msg::Done(a, k) => {
                log::send(&format!("{} done", a.tag()), false);
                self.kit = Some(k);
                self.flashing = false;
                self.flash_rx = None;
                self.seen = Some(self.written());
                self.broken = None;
                // An empty storage has nothing to put back.
                if let Some(s) = self.saved.take_if(|s| s.list.is_empty()) {
                    self.kept = Some(s.folder);
                }
                // Restore has no Apps step: the files already on the drive stay as they are.
                self.step = if self.saved.is_some() {
                    Step::PutBack
                } else if matches!(a, Action::Restore | Action::Recover875) {
                    Step::Done
                } else {
                    Step::Apps
                };
                self.look_rx = None;
                self.look_err = None;
                self.look_failed = 0;
                self.progress = 0.0;
                self.drive = None;
                self.look = None;
                self.apps = apps::default_picks(true);
            }
            // Not an error: this calculator's files have to come off first.
            Msg::Failed(Why::NeedFiles, text) => {
                log::send(&format!("{} needs the files saved: {text}", self.action.tag()), false);
                self.flashing = false;
                self.flash_rx = None;
                self.enter_files(true);
            }
            Msg::Failed(why, text) => {
                self.flashing = false;
                self.flash_rx = None;
                let why = match why {
                    // The job died without a word in the middle of the write.
                    Why::Before if self.wiping => Why::WipeCut,
                    Why::Before if self.writing => Why::CutOff,
                    // A rescue that didn't get through: the calculator still shows OS ERROR.
                    Why::Before | Why::WrongMode if self.rescuing => Why::OsError,
                    w => w,
                };
                (self.wiping, self.writing) = (false, false);
                let before = self.broken.clone();
                match why {
                    Why::WipeCut => self.broken = Some(Why::WipeCut),
                    Why::CutOff | Why::OsError => self.broken = Some(Why::CutOff),
                    _ => {}
                }
                self.cut_off = matches!(why, Why::CutOff | Why::WipeCut) || text == device::RESCUED;
                self.fail = Some(why.clone());
                if why == Why::CutOff {
                    // The storage is either blank or was in this layout already.
                    self.seen = Some(self.written());
                }
                let mut e = flash_error(why.clone(), &text, self.action, self.saved.as_ref());
                if self.rescuing && why == Why::NoAuth {
                    e.1 = "The rescue needs administrator rights. Press Rescue and enter your password.".into();
                }
                if !matches!(why, Why::CutOff | Why::WipeCut | Why::OsError) {
                    e.1 += still(before);
                }
                log::line(&format!("shown: {} {}", e.0, e.1));
                log::send(&format!("{} failed: {text}", self.action.tag()), false);
                self.error = Some(e);
            }
        }
    }

    fn on_copy(&mut self, m: CopyMsg) {
        match m {
            CopyMsg::Progress(n, t) => self.progress = n as f32 / t as f32,
            CopyMsg::Saved(s) => {
                log::line(&format!("files saved: {} files, {} bytes", s.count(), files::need(&s.list)));
                self.copying = false;
                self.copy_rx = None;
                self.progress = 0.0;
                self.saved = Some(s);
                self.step = Step::Ready;
            }
            CopyMsg::Back => {
                log::line("files are back on the calculator");
                log::send("files back", false);
                self.copying = false;
                self.copy_rx = None;
                self.progress = 0.0;
                self.kept = self.saved.take().map(|s| s.folder);
                self.look = None;
                self.look_rx = None;
                self.step = Step::Apps;
            }
            CopyMsg::FilesFailed(h, b, log) => {
                log::line(&format!("files: {h} ({log})"));
                log::send(&format!("files: {h}"), false);
                self.copying = false;
                self.copy_rx = None;
                self.progress = 0.0;
                self.look = None;
                self.error = Some((h, b));
            }
            CopyMsg::MyFiles(n) => {
                log::line(&format!("my files: {n} copied"));
                self.files_copied = n;
            }
            CopyMsg::Same => {
                log::line("CG100+ on the calculator is already this one");
                self.up_same = true;
            }
            CopyMsg::Ejecting => {
                log::line("copied, ejecting");
                self.progress = 1.0;
            }
            CopyMsg::Failed(h, b, eject_only) => {
                log::line(&format!("copy failed, shown: {h} {b}"));
                log::send(&format!("copy failed: {h}"), false);
                self.copying = false;
                self.copy_rx = None;
                self.look = None; // read the drive again: the copy may have got part way
                self.eject_only = eject_only;
                self.error = Some((h, b));
            }
            CopyMsg::Done => {
                log::line("copy done, ejected");
                log::send("copy done", false);
                self.copying = false;
                self.copy_rx = None;
                if let Some(s) = self.saved.take() {
                    self.kept = Some(s.folder); // Restore's files went back
                }
                self.step = Step::Done;
            }
        }
    }

    /// The storage layout of the OS the chosen action writes.
    fn want(&self) -> Layout {
        self.job().want()
    }

    /// The layout of the OS this write used, once its image is known (a calculator that can't take the 15 MB
    /// storage gets the normal jailbreak), else the one asked for.
    fn written(&self) -> Layout {
        match self.kit {
            Some(_) if self.big_image => Layout::Big,
            Some(_) => Layout::Stock,
            None => self.want(),
        }
    }

    fn job(&self) -> Job {
        Job {
            action: self.action,
            // The tick only counts for Jailbreak, not for the other buttons pressed while it's on.
            storage: self.storage_on && self.action == Action::Jailbreak && !self.apps_only && !self.up_mode,
            known: Known { seen: self.seen, saved: self.saved.is_some() },
        }
    }

    /// The Save files step, fresh. `asked`: the calculator's storage turned out to be in another layout.
    fn enter_files(&mut self, asked: bool) {
        log::line(&format!("save files first ({}, asked {asked})", self.job().arg()));
        self.asked_files = asked;
        self.step = Step::Files;
        self.error = None;
        self.seen = None;
        self.drive = None;
        self.look = None;
        self.look_rx = None;
        self.look_err = None;
        self.look_failed = 0;
        self.progress = 0.0;
    }

    /// Jailbreak and Restore go straight to the write. The calculator itself says (in the same session, before
    /// anything is written) whether its storage layout changes; if it does, the files come off first.
    fn begin(&mut self, action: Action, e: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allowed {
            return;
        }
        self.apps_only = false;
        self.up_mode = false;
        self.action = action;
        self.start_flash(e, w, cx);
    }

    /// Is the first screen asking for permission? Add apps and Update CG100+ don't need it.
    fn asks_admin(&self) -> bool {
        !self.allowed && self.step == Step::Connect && matches!(self.usb, Usb::None | Usb::Update)
    }

    /// Reopens this app as root, through the Mac's own password prompt. This window closes once the new one runs.
    fn start_admin(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.idle() || self.admin_rx.is_some() || self.self_updating() || self.demo {
            return;
        }
        log::line("pressed Get permission");
        self.admin_msg = None;
        self.admin_rx = Some(device::reopen_as_admin());
        cx.notify();
    }

    fn poll_admin(&mut self, cx: &mut Context<Self>) {
        let Some(rx) = &self.admin_rx else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("the password prompt didn't open".into()),
        };
        self.admin_rx = None;
        match r {
            Ok(()) => {
                log::line("reopened with permission; closing this window");
                cx.quit();
            }
            Err(e) => {
                log::line(&format!("not reopened: {e}"));
                self.admin_msg = Some(e);
            }
        }
        cx.notify();
    }

    /// Will everything on the drive fit in the storage this write makes? (bytes used, bytes it holds)
    fn fits(&self, l: &Look) -> Result<(), (u64, u64)> {
        // Room for the add-in menu and its .bak, which the next step writes.
        const SPARE: u64 = 64 << 10;
        let holds = self.want().bytes() - SPARE;
        if l.used() <= holds { Ok(()) } else { Err((l.used(), holds)) }
    }

    fn start_save(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(drive), Some(l)) = (self.drive.clone(), &self.look) else { return };
        let layout = l.layout();
        if layout == self.want() {
            // Same layout: the write leaves the files alone.
            log::line("storage is already in this layout: the files stay");
            self.seen = Some(layout);
            self.step = Step::Ready;
            cx.notify();
            return;
        }
        if self.fits(l).is_err() {
            return;
        }
        log::line(&format!("pressed Save files: {} files, storage {}", l.count(), layout.tag()));
        self.seen = Some(layout);
        let (tx, rx) = channel();
        std::thread::spawn(move || save_job(drive, tx));
        self.copy_rx = Some(rx);
        self.copying = true;
        self.error = None;
        self.progress = 0.0;
        cx.notify();
    }

    fn start_back(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(drive), Some(saved)) = (self.drive.clone(), self.saved.clone()) else { return };
        log::line(&format!("pressed Put files back: {} files", saved.count()));
        // Restore ends here; a jailbreak goes on to the menu and apps on the same drive.
        let eject = matches!(self.action, Action::Restore | Action::Recover875);
        let (tx, rx) = channel();
        std::thread::spawn(move || back_job(drive, saved, eject, tx));
        self.copy_rx = Some(rx);
        self.copying = true;
        self.error = None;
        self.progress = 0.0;
        cx.notify();
    }

    /// The OS ERROR rescue: frees the calculator's USB so the next write can get in.
    fn start_rescue(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        log::line("pressed Rescue");
        self.error = None;
        self.fail = None;
        self.cut_off = false;
        self.rescuing = true;
        self.writing = false;
        self.wiping = false;
        self.progress = 0.0;
        self.flashing = true;
        self.flash_rx = Some(device::start_rescue());
        cx.notify();
    }

    fn toggle_storage(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.storage_on = !self.storage_on;
        log::line(&format!("legacy storage (4.7 MB) ticked: {}", !self.storage_on));
        cx.notify();
    }

    fn on_up(&mut self, m: UpMsg) {
        match &m {
            // One line per 10% of the upload, one per half minute of waiting.
            UpMsg::Ev(UpEv::Sent(n, t)) if n * 10 / t == (n.saturating_sub(1024)) * 10 / t && n < t => {}
            UpMsg::Ev(UpEv::Waiting(s)) if s % 30 != 0 => {}
            m => log::line(&m.line()),
        }
        match m {
            UpMsg::Ev(UpEv::Packed(..)) => {}
            UpMsg::Ev(UpEv::Asked(_)) => self.up_phase = Phase::Sending(0, link::packed_cgos()),
            UpMsg::Ev(UpEv::Sent(n, t)) => self.up_phase = Phase::Sending(n, t),
            UpMsg::Ev(UpEv::Saving) => {
                self.up_phase = Phase::Saving(0);
                self.up_t = Some(Instant::now());
            }
            UpMsg::Ev(UpEv::Waiting(s) | UpEv::Back(s)) => {
                if self.up_t.is_none() {
                    self.up_phase = Phase::Saving(s);
                }
            }
            UpMsg::Done(_) => {
                self.up_rx = None;
                self.up_t = None;
                self.up_by_cable = true;
                self.up_cable_off = None;
                self.step = Step::Done;
            }
            UpMsg::Failed(f) => {
                self.up_rx = None;
                self.up_t = None;
                if let Some(why) = cable_off_reason(&f) {
                    self.up_cable_off = Some(why);
                }
                let e = cable_error(&f);
                log::line(&format!("shown: {} {}", e.0, e.1));
                self.error = Some(e);
            }
        }
    }

    /// Update CG100+'s screen, fresh.
    fn enter_update(&mut self) {
        log::line(&format!("pressed Update CG100+ ({}, usb {:?})", payload::cgos_build(), self.usb));
        self.up_mode = true;
        self.apps_only = false;
        self.step = Step::Update;
        self.error = None;
        self.eject_only = false;
        self.drive = None;
        self.look = None;
        self.look_rx = None;
        self.look_err = None;
        self.look_failed = 0;
        self.progress = 0.0;
        self.up_same = false;
        self.up_by_cable = false;
        self.up_phase = Phase::Asking;
    }

    fn start_update_screen(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.enter_update();
        cx.notify();
    }

    /// Why the cable can't be used right now. None: it can (if CG100+ is open).
    fn cable_why_not(&self) -> Option<String> {
        if !link::CABLE {
            Some("Windows has no driver for CG100+'s cable link".into())
        } else if let Some(r) = &self.up_cable_off {
            Some(r.clone())
        } else if link::packed_cgos() > link::CAP {
            Some(format!("this CG100+ is too big for the cable link ({} packed, it takes {})", kb(link::packed_cgos() as u64), kb(link::CAP as u64)))
        } else {
            None
        }
    }

    fn up_route(&self) -> Option<Route> {
        match self.usb {
            Usb::Storage => Some(Route::Flash),
            Usb::Link if self.cable_why_not().is_none() => Some(Route::Cable),
            _ => None,
        }
    }

    fn can_update(&self) -> bool {
        match self.up_route() {
            Some(Route::Cable) => true,
            Some(Route::Flash) => {
                self.drive.is_some() && self.look.as_ref().is_some_and(|l| l.need(apps::update_list(l.big)) <= l.free)
            }
            None => false,
        }
    }

    fn start_update(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let eject_only = self.eject_only;
        match self.up_route() {
            Some(Route::Cable) if !eject_only => {
                log::line(&format!("pressed Update: cable, {} packed", link::packed_cgos()));
                self.error = None;
                self.up_phase = Phase::Asking;
                self.up_t = None;
                self.up_rx = Some(device::start_cable_update());
            }
            Some(Route::Flash) | None if eject_only || self.can_update() => {
                let Some(drive) = self.drive.clone() else { return };
                log::line(&format!("pressed {}: USB Flash, {drive:?}", if eject_only { "Eject" } else { "Update" }));
                let (tx, rx) = channel();
                std::thread::spawn(move || update_job(drive, eject_only, tx));
                self.copy_rx = Some(rx);
                self.copying = true;
                self.error = None;
                self.progress = 0.0;
            }
            _ => return,
        }
        cx.notify();
    }

    fn start_jailbreak(&mut self, e: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.begin(Action::Jailbreak, e, w, cx);
    }

    fn start_restore(&mut self, e: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.begin(Action::Restore, e, w, cx);
    }

    /// Erase and restore, from the first screen or after a try that wrote nothing: always through the
    /// question, because another calculator may be plugged in by now.
    fn ask_recover(&mut self, _: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allowed || self.flashing {
            return;
        }
        log::line("pressed Erase and restore: asking first");
        self.apps_only = false;
        self.up_mode = false;
        self.action = Action::Recover875;
        self.typed.clear();
        self.error = None;
        self.fail = None;
        self.step = Step::Confirm;
        w.focus(&self.focus);
        cx.notify();
    }

    fn can_erase(&self) -> bool {
        self.step == Step::Confirm && self.allowed && self.usb == Usb::Update && self.typed == ERASE
    }

    fn start_recover(&mut self, e: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.can_erase() {
            log::line("ERASE was typed");
            self.start_flash(e, w, cx);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if self.step != Step::Confirm || k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
            return;
        }
        if k.key == "backspace" {
            self.typed.pop();
        } else if let Some(c) = k.key_char.as_deref().or(Some(k.key.as_str())).filter(|c| c.len() == 1 && c.as_bytes()[0].is_ascii_alphabetic())
            && self.typed.len() < 12
        {
            self.typed += &c.to_ascii_uppercase();
        }
        cx.notify();
    }

    /// Runs `self.action`. Also the retry after an error, which repeats the same action.
    fn start_flash(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::Flash;
        self.error = None;
        self.fail = None;
        self.cut_off = false;
        self.version = None;
        self.model = None;
        self.kit = None;
        self.writing = false;
        self.wiping = false;
        self.progress = 0.0;
        self.flashing = true;
        self.rescuing = false;
        self.big_image = false;
        let job = self.job();
        log::line(&format!("pressed {} ({})", self.action.label(), job.arg()));
        self.flash_rx = Some(device::start_flash(job));
        cx.notify();
    }

    fn add_apps(&mut self) {
        log::line("pressed Add apps");
        self.up_mode = false;
        self.apps_only = true;
        self.action = Action::Jailbreak;
        self.step = Step::Apps;
        self.kit = None;
        self.error = None;
        self.eject_only = false;
        self.drive = None;
        self.look = None;
        self.look_rx = None;
        self.look_err = None;
        self.look_failed = 0;
        self.progress = 0.0;
        self.apps = apps::default_picks(true);
        self.files_view = false;
    }

    /// Dropped or chosen files: each is read and converted on a worker thread, one after another. A folder
    /// adds the files in it (not its folders). Names already in the list are skipped.
    fn add_files(&mut self, paths: &[std::path::PathBuf]) {
        if self.blocked().is_some() || self.copying || self.step != Step::Apps {
            return;
        }
        self.files_view = true;
        self.files_msg = None;
        let mut all = vec![];
        for p in paths {
            if p.is_dir() {
                let mut inner: Vec<_> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|q| q.is_file() && cudb::kind_of(q).is_some()).collect();
                inner.sort();
                all.extend(inner);
            } else {
                all.push(p.clone());
            }
        }
        let mut new = vec![];
        for p in all {
            if self.my_files.iter().any(|f| f.path == p) {
                continue;
            }
            if self.my_files.len() >= cudb::MAX_ENTRIES {
                self.files_msg = Some(format!("My files holds {} files at most.", cudb::MAX_ENTRIES));
                break;
            }
            let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
            self.my_files.push(MyFile { path: p.clone(), name, state: FileState::Reading });
            new.push(p);
        }
        log::line(&format!("my files: {} added", new.len()));
        if new.is_empty() {
            return;
        }
        let tx = self.file_tx.clone();
        std::thread::spawn(move || {
            for p in new {
                let r = cudb::convert(&p, |_, _| {});
                if tx.send((p, r)).is_err() {
                    break;
                }
            }
        });
    }

    fn choose_files(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        log::line("pressed Choose files");
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Add".into()) });
        cx.spawn(async move |this, cx| {
            let r = rx.await;
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok(Ok(Some(paths))) => s.add_files(&paths),
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => {
                        log::line(&format!("file chooser: {e}"));
                        s.files_msg = Some("The file chooser didn't open here: drag the files onto this window instead.".into());
                    }
                    Err(_) => s.files_msg = Some("The file chooser didn't open here: drag the files onto this window instead.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_files_view(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.files_view = !self.files_view;
        log::line(if self.files_view { "pressed Add files" } else { "pressed Apps" });
        cx.notify();
    }

    /// The files ready to copy (none when the apps are off here: My files lives in CG100+).
    fn files_ready(&self) -> Vec<&cudb::Item> {
        if self.blocked().is_some() {
            return vec![];
        }
        self.my_files.iter().filter_map(|f| if let FileState::Ready(i) = &f.state { Some(i) } else { None }).collect()
    }

    fn files_reading(&self) -> bool {
        self.my_files.iter().any(|f| matches!(f.state, FileState::Reading))
    }

    /// Space the files take, from their sizes: whole clusters, plus the folder and its index. Copy checks
    /// again with the drive's own numbers before it writes anything.
    fn files_need(&self) -> u64 {
        let ready = self.files_ready();
        if ready.is_empty() {
            return 0;
        }
        ready.iter().map(|i| (i.data.len() as u64).div_ceil(4096) * 4096).sum::<u64>() + 2 * 4096
    }

    /// " 5 of your files are in CG100+: Database, then My files." after a copy that put some there.
    fn files_line(&self) -> String {
        match self.files_copied {
            0 => String::new(),
            1 => " Your file is in CG100+: Database, then My files.".into(),
            n => format!(" Your {n} files are in CG100+: Database, then My files."),
        }
    }

    fn start_add_apps(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.add_apps();
        cx.notify();
    }

    /// Why the apps can't be picked on this calc, in one line. None: they can.
    fn blocked(&self) -> Option<&'static str> {
        // After a jailbreak the menu is copied with the apps, so an old one there doesn't matter.
        (self.apps_only && self.look.as_ref()?.menu == Menu::Old)
            .then_some("Apps are off: this calculator has model 875's old add-in menu, where CG100+ and DOOM crash.")
    }

    /// (payload, drive name) for everything Copy will write.
    fn plan(&self) -> Vec<(&'static str, &'static str)> {
        let look = self.look.as_ref();
        // Add apps leaves the menu alone, unless it's one of our older loaders: this build's has flash mode
        // (the CG100+ with giac runs from flash) and starts CG100+ at power-on when that's set.
        let menu = if self.apps_only {
            look.filter(|l| l.old_loader).map(|_| Kit::M876.menu_bin())
        } else {
            self.kit.map(|k| k.menu_bin())
        };
        let picks = if self.blocked().is_some() { vec![false; APPS.len()] } else { self.apps.clone() };
        apps::plan(menu, &picks, look.is_some_and(|l| l.big))
    }

    /// Copy is offered only when the drive has been read, something is picked, and it fits.
    fn can_copy(&self) -> bool {
        let plan = self.plan();
        let files = self.files_need();
        self.drive.is_some()
            && !self.files_reading()
            && (!plan.is_empty() || files > 0)
            && self.look.as_ref().is_some_and(|l| l.need(&plan) + files <= l.free)
    }

    fn start_copy(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drive) = self.drive.clone() else { return };
        let eject_only = self.eject_only;
        if !eject_only && !self.can_copy() {
            return;
        }
        let plan = self.plan();
        let files: Vec<cudb::Item> = if eject_only { vec![] } else { self.files_ready().into_iter().cloned().collect() };
        log::line(&format!("pressed {}: {drive:?} {plan:?}, {} of my files", if eject_only { "Eject" } else { "Copy" }, files.len()));
        let (tx, rx) = channel();
        std::thread::spawn(move || copy_job(drive, plan, files, eject_only, tx));
        self.copy_rx = Some(rx);
        self.copying = true;
        self.error = None;
        self.progress = 0.0;
        cx.notify();
    }

    fn reset(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        log::line("pressed Start over / Back");
        self.error = None;
        self.cut_off = false;
        self.eject_only = false;
        if self.broken.is_some() && self.saved.is_some() {
            // The files are only on this computer now: this run goes on until they're back.
            self.fail = None;
            self.step = Step::Ready;
            cx.notify();
            return;
        }
        self.typed.clear();
        if matches!(self.step, Step::Confirm | Step::Flash | Step::Files | Step::Ready) {
            // Nothing was written: the backup folder stays on the computer, but this run forgets it.
            self.saved = None;
            self.seen = None;
            self.asked_files = false;
            self.step = Step::Connect;
        }
        self.fail = None;
        if self.step == Step::Flash || (self.step == Step::Apps && self.apps_only) || self.step == Step::Update {
            self.step = Step::Connect;
            self.apps_only = false;
            self.up_mode = false;
        }
        cx.notify();
    }

    fn dismiss(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    fn quit(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }

    /// Nothing is being written: the only time the app's own update is offered or started.
    fn idle(&self) -> bool {
        self.step == Step::Connect
            && self.error.is_none()
            && !self.flashing
            && !self.copying
            && self.up_rx.is_none()
            && self.flash_rx.is_none()
    }

    fn self_updating(&self) -> bool {
        matches!(self.self_up, SelfUp::Getting(..))
    }

    fn poll_self_up(&mut self, cx: &mut Context<Self>) {
        let Some(rx) = &self.self_up_rx else { return };
        let mut msgs = vec![];
        let mut closed = false;
        loop {
            match rx.try_recv() {
                Ok(m) => msgs.push(m),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    closed = true;
                    break;
                }
            }
        }
        for m in msgs {
            match m {
                update::Msg::Found(l) => {
                    if !matches!(self.self_up, SelfUp::Getting(..)) {
                        self.self_up = SelfUp::Offer(l);
                    }
                }
                update::Msg::Progress(n, t) => {
                    if let SelfUp::Getting(_, got, total) = &mut self.self_up {
                        (*got, *total) = (n, t);
                    }
                }
                update::Msg::Ready(exe) => update::relaunch(&exe),
                update::Msg::Failed => self.self_up = SelfUp::Failed,
            }
            cx.notify();
        }
        if closed {
            self.self_up_rx = None;
            if self.self_updating() {
                self.self_up = SelfUp::Failed;
                cx.notify();
            }
        }
    }

    fn start_self_update(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let SelfUp::Offer(l) = &self.self_up else { return };
        if !self.idle() || self.demo {
            return;
        }
        log::line(&format!("pressed Update to {}", l.version));
        let l = l.clone();
        self.self_up_rx = Some(update::start_install(l.clone()));
        self.self_up = SelfUp::Getting(l, 0, 0);
        cx.notify();
    }

    fn skip_self_update(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let SelfUp::Offer(l) = &self.self_up {
            log::line(&format!("pressed Not now ({})", l.version));
        }
        self.self_up = SelfUp::Idle;
        cx.notify();
    }

    /// The quiet line under the first screen's choices: an update offer, its progress, or how it went.
    fn self_up_line(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !self.idle() {
            return None;
        }
        let grey = |t: String| div().text_color(rgb(GREY)).child(t);
        let link = |id: &'static str, label: &'static str, red: bool| {
            div()
                .id(id)
                .cursor_pointer()
                .text_color(if red { rgb(RED) } else { rgb(GREY) })
                .hover(|d| d.text_color(white()))
                .child(label)
        };
        let row = div().flex().gap(px(14.)).text_size(px(13.)).line_height(px(18.));
        Some(match &self.self_up {
            SelfUp::Idle => return None,
            SelfUp::Offer(l) => row
                .child(grey(format!("Casio Unlocked {} is out (this is {}).", l.version, update::VERSION)))
                .child(link("selfup", "Update", true).on_click(cx.listener(Self::start_self_update)))
                .child(link("selfup-skip", "Not now", false).on_click(cx.listener(Self::skip_self_update))),
            SelfUp::Getting(l, n, t) => {
                let pct = if *t > 0 { n * 100 / t } else { 0 };
                row.child(grey(format!("Getting Casio Unlocked {}: {pct}%. It reopens when it's ready.", l.version)))
            }
            SelfUp::Failed => row.child(grey(format!("The update didn't work, so this is still {}.", update::VERSION))),
            SelfUp::Updated(from) => row.child(grey(format!("Updated to {} (was {from}).", update::VERSION))),
        })
    }
}

/// Where the calculator's files are, for every screen that comes while they're only on this computer.
fn files_safe(saved: Option<&Saved>) -> String {
    saved.map_or(String::new(), |s| format!(" Your files are safe in {}.", s.folder.display()))
}

/// After a failure that changed nothing itself: what an earlier one left.
fn still(broken: Option<Why>) -> &'static str {
    match broken {
        Some(Why::WipeCut) => " From the try before: the calculator has its old OS, and its storage is empty.",
        Some(_) => " From the try before: the calculator still has no complete OS.",
        None => "",
    }
}

fn flash_error(why: Why, text: &str, action: Action, saved: Option<&Saved>) -> (String, String) {
    let go = action.label();
    let safe = files_safe(saved);
    let at = || text.split_once("% ").unwrap_or((text.trim_end_matches('%'), ""));
    let (h, b) = match why {
        // Erase and restore has its own words: no files to keep, and OS ERROR isn't promised a way back.
        Why::OsError if action == Action::Recover875 => (
            "OS ERROR screen.".to_string(),
            "Erase and restore only works from OS Update mode, and this calculator is on its OS ERROR screen. Nothing was written now. There's no proven way back from this screen for a model 875: ask for help before trying anything else.".to_string(),
        ),
        Why::WipeCut if action == Action::Recover875 => {
            let (pct, why) = at();
            (
                format!("Stopped at {pct}%, before the OS."),
                format!("The OS on the calculator wasn't touched; its storage is partly erased. Leave the cable in and press {go} again. If the calculator has restarted, choose OS Update on it first. ({why})"),
            )
        }
        Why::CutOff if action == Action::Recover875 => {
            let (pct, why) = at();
            (
                format!("The write stopped at {pct}%."),
                format!("The calculator has no complete OS now. Don't unplug, restart or switch it off: Casio's update program may still be running in its memory, and that's what makes another try possible. Press {go} again now. If it stops again, leave everything plugged in and ask for help. ({why})"),
            )
        }
        Why::Before if action == Action::Recover875 => (
            "Stopped. Nothing was written.".into(),
            format!("If the calculator shows System ERROR, press RESTART on its back. Unplug the cable, plug it back in, choose OS Update, and press {go}. If it stops here every time, quit other CASIO programs and turn off fxASPIDriver2 in the Mac's System Settings. ({text})"),
        ),
        Why::WrongMode => (
            "That's not OS Update mode.".to_string(),
            "Unplug the cable, plug it back in, and choose OS Update on the calculator.".to_string(),
        ),
        Why::Refused | Why::NeedFiles => ("Not supported.".into(), text.to_string()),
        Why::OsError if text == device::RESCUED => (
            "Rescue sent.".into(),
            format!("The calculator's screen doesn't react now; that's right. Unplug the cable and press RESTART on the back: it shows OS ERROR again. Plug the cable in and press {go} within a minute. If it shows anything else, press RESTART while holding HOME, 4 and AC, let go after 2 seconds, then press 9 for 2 seconds and × for 2 seconds.{safe}"),
        ),
        Why::OsError if !text.is_empty() && !text.contains("OS ERROR mode") => (
            "The rescue didn't get through.".into(),
            format!("The calculator has no working OS, and nothing has changed on it. Unplug the cable, press RESTART on the back so it shows OS ERROR, plug the cable in and press Rescue again.{safe} ({text})"),
        ),
        Why::OsError => (
            "OS ERROR screen.".into(),
            format!("The calculator has no working OS, but it can be saved. Unplug the cable, plug it back in, and press Rescue: it clears a fault that blocks the cable on this screen. Nothing is erased.{safe}"),
        ),
        Why::WipeCut => {
            let (pct, why) = at();
            (
                format!("Stopped at {pct}%, before the OS."),
                format!("The calculator still has the OS it had, but its storage was being blanked and is empty.{safe} Unplug the cable. If the calculator says \"one moment please\", let it finish. If it says File System ERROR, don't choose Initialize All: it may clear only part of the storage. Plug the cable back in, choose OS Update, and press {go} again, which clears all of it. ({why})"),
            )
        }
        Why::CutOff => {
            let (pct, why) = at();
            (
                format!("The write stopped at {pct}%."),
                format!("The calculator has no complete OS now and needs a full write.{safe} Don't restart it. Plug the cable back in and press {go} again. If it does restart and shows OS ERROR, plug it in and press {go}: the app takes it from there. ({why})"),
            )
        }
        Why::NoAuth => (
            "Password needed.".into(),
            format!("Writing the OS needs administrator rights. Press {go} and enter your password."),
        ),
        Why::Before => (
            "Stopped. Nothing was written.".into(),
            format!("Unplug the cable, plug it back in, choose OS Update, and press {go}.{safe} ({text})"),
        ),
    };
    (h, b)
}

/// Save files didn't finish. Nothing on the calculator has changed, and nothing will until it does.
fn save_failed(f: files::Fail) -> CopyMsg {
    const SAME: &str = "Nothing was written: the calculator is as it was.";
    let (h, b, log) = match f {
        files::Fail::Read(name, e) => (
            "A file on the calculator can't be read.",
            format!("{name}: {e}. {SAME} Unplug the cable, plug it back in, choose USB Flash and try again. If it's always this file, delete it from the calculator (or copy it off by hand), then try again."),
            format!("read: {e}"),
        ),
        files::Fail::Computer(e) => (
            "Couldn't save the files on this computer.",
            format!("{SAME} Check that there's free space in {}, then press OK and try again. ({e})", files::place().display()),
            format!("computer: {e}"),
        ),
        f => ("Couldn't save the files.", format!("{SAME} ({f:?})"), "unexpected".into()),
    };
    CopyMsg::FilesFailed(h.into(), b, log)
}

/// Putting the files back didn't finish. The OS is on and works; what's missing is in `from`.
fn back_failed(f: files::Fail, from: &std::path::Path) -> CopyMsg {
    let by_hand = format!("Or copy everything in {} onto the calculator's drive yourself.", from.display());
    let (h, b, log) = match f {
        files::Fail::Changed(name) => (
            "A saved file has changed.",
            format!("The copy of {name} on this computer isn't the one that was saved. Nothing was copied. The new OS is on the calculator and works. {by_hand}"),
            "a saved file changed".to_string(),
        ),
        files::Fail::NoSpace { need, free } => (
            "Not enough space.",
            format!("The files need {} and the calculator has {} free. Nothing was copied. The new OS is on the calculator and works. Delete something from its drive, then press OK and try again. {by_hand}", mb(need), mb(free)),
            format!("needs {need}, {free} free"),
        ),
        files::Fail::Write(name, e) | files::Fail::Read(name, e) => (
            "Couldn't put all the files back.",
            format!("It stopped at {name}. The new OS is on the calculator and works; your files are all still on this computer. Unplug the cable, plug it back in, choose USB Flash, press OK and then Put files back: it carries on where it stopped. {by_hand} ({e})"),
            format!("write: {e}"),
        ),
        files::Fail::Computer(e) => ("Couldn't put the files back.", format!("{by_hand} ({e})"), format!("computer: {e}")),
    };
    CopyMsg::FilesFailed(h.into(), b, log)
}

/// Save files, on its own thread: copy everything off, check it, eject.
fn save_job(drive: Drive, tx: std::sync::mpsc::Sender<CopyMsg>) {
    let root = match storage::mount(&drive) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(save_failed(files::Fail::Read("The calculator's storage".into(), e.to_string())));
            return;
        }
    };
    let mut progress = |n: u64, t: u64| {
        let _ = tx.send(CopyMsg::Progress(n as usize, t as usize));
    };
    // "2026-12-09 22:04:31.123" -> "2026-12-09 22-04"
    let stamp = log::stamp()[..16].replace(':', "-");
    match files::save(&root, &files::place(), &stamp, &mut progress) {
        Ok(s) => {
            // Only read from, so a drive that won't eject is no reason to stop.
            if let Err(e) = storage::eject(&drive) {
                log::line(&format!("files saved; eject: {e}"));
            }
            let _ = tx.send(CopyMsg::Saved(s));
        }
        Err(f) => {
            let _ = tx.send(save_failed(f));
        }
    }
}

/// Files back, on its own thread. Ejects only when nothing more is copied after it.
fn back_job(drive: Drive, saved: Saved, eject: bool, tx: std::sync::mpsc::Sender<CopyMsg>) {
    let root = match storage::mount(&drive) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(back_failed(files::Fail::Write("the calculator's storage, which didn't open".into(), e.to_string()), &saved.files()));
            return;
        }
    };
    let mut progress = |n: u64, t: u64| {
        let _ = tx.send(CopyMsg::Progress(n as usize, t as usize));
    };
    if let Err(f) = files::put_back(&saved, &root, storage::free(&root), &mut || storage::reread(&drive), &mut progress) {
        let _ = tx.send(back_failed(f, &saved.files()));
        return;
    }
    if !eject {
        let _ = tx.send(CopyMsg::Back);
        return;
    }
    let _ = tx.send(CopyMsg::Ejecting);
    if let Err(e) = storage::eject(&drive) {
        // The files are on and checked: pressing the button again finds them there and only ejects.
        let _ = tx.send(CopyMsg::FilesFailed(
            "Couldn't eject.".into(),
            format!("Your files are back on the calculator. Close any window showing them, press OK, then Put files back: it only ejects now. ({e})"),
            format!("eject: {e}"),
        ));
        return;
    }
    let _ = tx.send(CopyMsg::Done);
}

/// The cable route is dropped for the rest of the session after these, with this reason.
fn cable_off_reason(f: &UpFail) -> Option<String> {
    Some(match f {
        UpFail::NoAuth => return None,
        UpFail::NoLink => "CG100+ wasn't on the cable any more".into(),
        UpFail::NoAnswer => "CG100+ didn't answer on the cable".into(),
        UpFail::TooBig(n) => format!("this CG100+ is too big for the cable link ({} packed)", kb(*n as u64)),
        UpFail::Refused(r) => format!("CG100+ refused the upload ({r})"),
        UpFail::Broke(_) => "the cable upload stopped part way".into(),
        UpFail::Timeout(_) => "CG100+ didn't come back after saving".into(),
        UpFail::NotSaved(_) => "the calculator couldn't save it".into(),
        UpFail::Helper(_) => "the cable helper didn't run".into(),
    })
}

/// (headline, body) for a cable update that didn't finish. Every one ends on the USB Flash route.
fn cable_error(f: &UpFail) -> (String, String) {
    let (h, b) = match f {
        UpFail::NoLink | UpFail::NoAnswer => ("CG100+ didn't answer.", format!("Nothing was sent. Use USB Flash instead. {TO_FLASH}")),
        UpFail::TooBig(n) => (
            "Too big for the cable.",
            format!("This CG100+ packs to {} and the cable link takes {}. Nothing was sent. Use USB Flash instead. {TO_FLASH}", kb(*n as u64), kb(link::CAP as u64)),
        ),
        UpFail::Refused(r) => (
            "CG100+ said no.",
            format!("It answered \"{r}\" before anything was sent, so nothing changed. Use USB Flash instead. {TO_FLASH}"),
        ),
        UpFail::Broke(r) => (
            "The cable update stopped.",
            format!("Nothing was saved: CG100+ on the calculator is as it was. Use USB Flash instead. {TO_FLASH} ({r})"),
        ),
        UpFail::Timeout(s) => (
            "CG100+ didn't come back.",
            format!(
                "The calculator was still saving after {} minutes. Give it a few more minutes: if CG100+ opens again by itself, the update may have worked. If it doesn't, or the screen stays frozen, press the RESTART button on the back, then unplug the cable, plug it back in, choose USB Flash, and press Update CG100+: it copies CG100+ as a file.",
                s / 60
            ),
        ),
        UpFail::NotSaved(r) => (
            "The calculator didn't save CG100+.",
            format!("It answered \"{r}\". CG100+ on the calculator may be missing or damaged. Copy it as a file instead: press HOME on the calculator if CG100+ is open, unplug the cable, plug it back in, choose USB Flash, and press Update CG100+."),
        ),
        UpFail::NoAuth => (
            "Password needed.",
            "The cable link needs administrator rights on Linux. Press Update and enter your password, or use USB Flash.".into(),
        ),
        UpFail::Helper(r) => ("Stopped. Nothing was sent.", format!("Use USB Flash instead. {TO_FLASH} ({r})")),
    };
    (h.to_string(), b)
}

/// Update CG100+ in USB Flash mode refused for space.
fn update_no_space(need: u64, free: u64) -> String {
    format!(
        "CG100+ needs {} more and the calculator has {} free (the old CG100+ it replaces is already counted). Nothing was copied. Delete a file from the calculator's storage, then press Update.",
        kb(need),
        kb(free)
    )
}

/// Update CG100+ by USB Flash: mount, copy CGOS.g3a only (space checked first), read it back from the
/// calculator (Linux: after a remount), eject. Runs on its own thread.
fn update_job(drive: Drive, eject_only: bool, tx: std::sync::mpsc::Sender<CopyMsg>) {
    let fail = |h: &str, b: String, eject_only: bool| {
        let _ = tx.send(CopyMsg::Failed(h.into(), b, eject_only));
    };
    if !eject_only {
        let root = match storage::mount(&drive) {
            Ok(r) => r,
            Err(e) => return fail("Couldn't open the calculator's storage.", format!("Unplug it, plug it back in, choose USB Flash, and press Update. ({e})"), false),
        };
        let mut progress = |n, t| {
            let _ = tx.send(CopyMsg::Progress(n, t));
        };
        let big = apps::giac(&root, storage::total(&root), None);
        let list = apps::update_list(big);
        log::line(&format!("update: {} for this drive", list[0].0));
        match apps::update(&root, storage::free(&root), big, &mut progress) {
            Ok(apps::Updated::Same) => {
                let _ = tx.send(CopyMsg::Same);
            }
            Ok(apps::Updated::Copied) => {
                let want = payload::get(list[0].0).unwrap_or_default();
                let back = storage::reread(&drive).and_then(|r| Ok(std::fs::read(r.join(list[0].1))?));
                match back {
                    Ok(d) if d == want => log::line("CGOS.g3a read back from the calculator: same bytes"),
                    Ok(d) => {
                        return fail(
                            "CG100+ didn't read back the same.",
                            format!("The calculator holds {} bytes that differ from what was copied. Press OK, then Update to copy it again.", d.len()),
                            false,
                        );
                    }
                    Err(e) => return fail("Couldn't check the copy.", format!("Unplug the cable, plug it back in, choose USB Flash, and press Update. ({e})"), false),
                }
            }
            Err(apps::Fail::NoSpace { need, free }) => return fail("Not enough space.", update_no_space(need, free), false),
            Err(apps::Fail::Damaged(e)) => return fail("This download is damaged.", format!("Download the installer again. ({e})"), false),
            Err(apps::Fail::Io(e)) | Err(apps::Fail::Refused(e)) => {
                return fail(
                    "Copy failed.",
                    format!("CG100+ on the calculator may be incomplete. Unplug the cable, plug it back in, choose USB Flash, and press Update. ({e})"),
                    false,
                );
            }
        }
    }
    let _ = tx.send(CopyMsg::Ejecting);
    if let Err(e) = storage::eject(&drive) {
        return fail("Couldn't eject.", format!("Close any window showing the calculator's files, then press Eject. ({e})"), true);
    }
    let _ = tx.send(CopyMsg::Done);
}

/// Inter where it's installed (most Linux desktops), Segoe UI on Windows, else the system font.
fn pick_font(cx: &mut Context<Installer>) -> SharedString {
    let names = cx.text_system().all_font_names();
    for want in ["Inter", "Segoe UI"] {
        if names.iter().any(|n| n == want) {
            return want.into();
        }
    }
    ".SystemUIFont".into()
}

fn mb(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1_000_000.0)
}

fn kb(n: u64) -> String {
    if n >= 1_000_000 { mb(n) } else { format!("{} KB", n.div_ceil(1000)) }
}

/// The copy's own space check refused (the drive filled up after it was read, say).
fn no_space(need: u64, free: u64) -> CopyMsg {
    CopyMsg::Failed(
        "Not enough space.".into(),
        format!(
            "This needs {} and the calculator has {} free. Nothing was copied. Press OK, then untick an app or delete files from its storage.",
            mb(need),
            mb(free)
        ),
        false,
    )
}

/// Mount, check space, copy, eject, power off. Runs on its own thread.
fn copy_job(drive: Drive, plan: Vec<(&'static str, &'static str)>, files: Vec<cudb::Item>, eject_only: bool, tx: std::sync::mpsc::Sender<CopyMsg>) {
    let fail = |h: &str, b: String, eject_only: bool| {
        let _ = tx.send(CopyMsg::Failed(h.into(), b, eject_only));
    };
    if !eject_only {
        let root = match storage::mount(&drive) {
            Ok(r) => r,
            Err(e) => return fail("Couldn't open the calculator's storage.", format!("Unplug it, plug it back in, choose USB Flash, and press Copy. ({e})"), false),
        };
        let mut progress = |n, t| {
            let _ = tx.send(CopyMsg::Progress(n, t));
        };
        match apps::install_all(&root, storage::free(&root), &plan, &files, &mut progress) {
            Ok(n) => {
                if n > 0 || !files.is_empty() {
                    let _ = tx.send(CopyMsg::MyFiles(n));
                }
            }
            Err(apps::Fail::NoSpace { need, free }) => {
                let _ = tx.send(no_space(need, free));
                return;
            }
            Err(apps::Fail::Damaged(e)) => return fail("This download is damaged.", format!("Download the installer again. ({e})"), false),
            Err(apps::Fail::Refused(e)) => return fail("Your files can't be added.", format!("{e}. Nothing was copied. Press OK, then remove them from the list."), false),
            Err(apps::Fail::Io(e)) => {
                return fail("Copy failed.", format!("Unplug the cable, plug it back in, choose USB Flash, and press Copy. ({e})"), false);
            }
        }
    }
    let _ = tx.send(CopyMsg::Ejecting);
    if let Err(e) = storage::eject(&drive) {
        return fail(
            "Couldn't eject.",
            format!("Close any window showing the calculator's files, then press Eject. ({e})"),
            true,
        );
    }
    let _ = tx.send(CopyMsg::Done);
}

// ------------------------------------------------------------------ drawing

fn white() -> Hsla {
    gpui::white()
}

/// The quieter of two side-by-side actions: outlined, not filled.
fn button_outline(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(20.))
        .py(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(RED))
        .hover(|s| s.bg(rgb(0x2a0603)))
        .cursor_pointer()
        .text_color(white())
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

/// Shown before the calc is in OS Update mode: visible, so the first screen names both actions, but inert.
fn dim(b: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    b.opacity(0.35).cursor_default()
}

fn button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(22.))
        .py(px(9.))
        .rounded(px(8.))
        .bg(rgb(RED))
        .hover(|s| s.bg(rgb(RED_HOVER)))
        .cursor_pointer()
        .text_color(white())
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

impl Installer {
    fn screen(&self) -> (String, String, Option<f32>) {
        if let Some((h, b)) = &self.error {
            return (h.clone(), b.clone(), None);
        }
        let none = None;
        match self.step {
            Step::Connect if self.asks_admin() => (
                if self.admin_rx.is_some() { "Enter your Mac password.".into() } else { "Permission needed.".into() },
                match &self.admin_msg {
                    Some(m) => format!("It didn't reopen: {m}. Press Get permission to try again. Nothing was written."),
                    None => "macOS won't let this app write to the calculator yet. Press Get permission and type your Mac password in the macOS window. The app then reopens by itself. Nothing is written until you press Jailbreak or Restore.".into(),
                },
                none,
            ),
            Step::Connect => match &self.usb {
                Usb::None => (
                    "Plug in the calculator.".into(),
                    "On its screen, choose OS Update to jailbreak or restore, or USB Flash to add apps or update CG100+.".into(),
                    none,
                ),
                Usb::Storage => (
                    "USB Flash mode.".into(),
                    "Press Add apps or Update CG100+. To jailbreak or restore, unplug the cable, plug it back in, and choose OS Update.".into(),
                    none,
                ),
                Usb::Link => (
                    "CG100+ is open.".into(),
                    "Press Update CG100+ to update it. To jailbreak, restore or add apps, press HOME on the calculator to leave CG100+, unplug the cable, plug it back in, and choose a mode.".into(),
                    none,
                ),
                Usb::Other(p) => (
                    format!("Unknown CASIO mode (07cf:{p})."),
                    "Unplug the cable, plug it back in, and choose OS Update.".into(),
                    none,
                ),
                Usb::Update => (
                    "Calculator found.".into(),
                    "Jailbreak takes 3 to 8 minutes (8 when it makes the storage 15 MB), Restore about 3. Put in fresh batteries first, and keep the cable in until it's done.".into(),
                    none,
                ),
            },
            Step::Confirm => (
                "This erases the whole calculator.".into(),
                "For a model 875 on 02.00 that starts but says File System ERROR. Every file on it is deleted, and Casio's own OS 02.00 is written. That can't be undone.".into(),
                none,
            ),
            Step::Files => self.files_screen(),
            Step::Ready => self.ready_screen(),
            Step::PutBack => self.back_screen(),
            Step::Flash if self.rescuing => ("Sending the rescue.".into(), "Keep the cable in.".into(), Some(0.0)),
            Step::Flash => {
                let mut who = vec![];
                if let Some(v) = &self.version {
                    who.push(v.clone());
                }
                if let Some(m) = &self.model {
                    who.push(format!("model {m}"));
                }
                if let Some(k) = self.kit {
                    who.push(match self.action {
                        Action::Jailbreak if self.big_image => format!("to {} with the add-in menu and 15 MB storage", k.os_label()),
                        Action::Jailbreak => format!("to {} with the add-in menu", k.os_label()),
                        Action::Restore | Action::Recover875 => format!("to Casio's stock {}", k.os_label()),
                    });
                }
                let who = if who.is_empty() { "Reading the calculator.".to_string() } else { who.join(", ") + "." };
                if self.writing {
                    let h = match self.action {
                        _ if self.wiping => "Clearing the storage.",
                        Action::Jailbreak => "Jailbreaking.",
                        Action::Restore | Action::Recover875 => "Restoring stock OS.",
                    };
                    let keep = match self.action {
                        Action::Recover875 if self.wiping => "About 8 minutes in all. Don't touch the calculator, the cable or this computer until it's done.",
                        Action::Recover875 => "This is the part that must not be cut off: don't touch the calculator, the cable or this computer.",
                        _ => "Keep the cable in.",
                    };
                    (h.into(), format!("{who} {keep}"), Some(self.progress))
                } else {
                    ("Getting ready.".into(), format!("{who} Keep the cable in."), Some(0.0))
                }
            }
            Step::Apps => {
                if self.copying {
                    return ("Copying.".into(), "Keep the cable in.".into(), Some(self.progress));
                }
                match (&self.drive, self.apps_only) {
                    (None, false) => (
                        "The OS is on. Now choose USB Flash.".into(),
                        format!(
                            "SETTINGS, System, Version still reads {}: that's right, the jailbreak doesn't change it. The add-in menu (HOME, then TOOLS) only works after this step copies it. Wait until the calculator has restarted, then unplug the cable, plug it back in, and choose USB Flash.",
                            self.kit.map_or("02.20", |k| k.os_label())
                        ),
                        none,
                    ),
                    (None, true) => (
                        "Choose USB Flash.".into(),
                        "Plug in the calculator and choose USB Flash on its screen.".into(),
                        none,
                    ),
                    (Some(_), _) if self.files_view && self.blocked().is_none() => (
                        "Add your own files.".into(),
                        "Notes, formula sheets, tables, pictures and PDFs for CG100+'s My files. They're converted here, on this computer, and copied with the apps.".into(),
                        none,
                    ),
                    (Some(_), false) if self.blocked().is_some() => (
                        "Copy the menu.".into(),
                        "The add-in menu is copied.".into(),
                        none,
                    ),
                    (Some(_), false) => (
                        "Copy the menu and apps.".into(),
                        "The add-in menu is always copied. Pick the apps to go with it.".into(),
                        none,
                    ),
                    (Some(_), true) => (
                        "Add apps.".into(),
                        "Pick the apps to copy. Nothing else on the calculator changes.".into(),
                        none,
                    ),
                }
            }
            Step::Update => self.update_screen(),
            Step::Done if self.up_mode && self.up_by_cable => (
                "CG100+ updated.".into(),
                format!("CG100+ saved the new version ({}) and started again with it. You can unplug the cable.", payload::cgos_build()),
                none,
            ),
            Step::Done if self.up_mode && self.up_same => (
                "CG100+ is up to date.".into(),
                "The calculator already had this CG100+, so nothing was copied. Unplug the cable.".into(),
                none,
            ),
            Step::Done if self.up_mode => (
                "CG100+ updated.".into(),
                "Copied and checked. Unplug the cable. On the calculator press HOME, then TOOLS, and open CG100+.".into(),
                none,
            ),
            Step::Done if self.action == Action::Restore => (
                "Stock OS restored.".into(),
                format!(
                    "Unplug the cable. SETTINGS, System, Version should show {}. {RESTORE_NOTE}{}",
                    self.kit.map_or("02.xx", |k| k.os_label()),
                    self.kept_line()
                ),
                none,
            ),
            Step::Done if self.action == Action::Recover875 && !self.apps_only => (
                "Casio's OS is back.".into(),
                "The calculator checked both parts: the storage is empty and OS 02.00 is written. Unplug the cable. If the screen stays blank, press RESTART on the back. If it asks to initialise, choose Initialize All. Add-ins won't run until you jailbreak again.".into(),
                none,
            ),
            Step::Done if self.apps_only => (
                "Done.".into(),
                format!("Unplug the cable. On the calculator press HOME, then TOOLS, and pick an app.{}", self.files_line()),
                none,
            ),
            Step::Done => (
                "Done.".into(),
                format!(
                    "Unplug the cable. On the calculator press HOME, then TOOLS, to open the add-in menu. SETTINGS, System, Version still reads {}: the jailbreak doesn't change it.{}{}{}",
                    self.kit.map_or("02.20", |k| k.os_label()),
                    self.storage_line(),
                    self.files_line(),
                    self.kept_line()
                ),
                none,
            ),
        }
    }
}

/// "5 files, 2.1 MB"
fn count_mb(count: usize, bytes: u64) -> String {
    format!("{count} file{}, {}", if count == 1 { "" } else { "s" }, mb(bytes))
}

/// The steps around a write that changes the storage layout.
impl Installer {
    fn files_screen(&self) -> (String, String, Option<f32>) {
        if self.copying {
            return (
                "Copying your files off.".into(),
                "Each file is read twice to be sure it's right. Nothing on the calculator changes. Keep the cable in.".into(),
                Some(self.progress),
            );
        }
        let size = |l: Layout| {
            if l == Layout::Big { "15 MB" } else { "4.7 MB" }
        };
        let (Some(_), Some(l)) = (&self.drive, &self.look) else {
            if self.drive.is_some() {
                let b = self.look_err.as_ref().map_or("Reading the calculator's storage.".to_string(), |e| {
                    format!("Couldn't read the calculator's storage: {e}. Nothing was written. Unplug the cable, plug it back in, and choose USB Flash.")
                });
                return ("USB Flash mode.".into(), b, None);
            }
            let why = if self.asked_files && self.want() == Layout::Big {
                "Jailbreak makes the calculator's storage 15 MB (it was 4.7 MB), and that clears it. Nothing has been written yet: your files are copied to this computer first, and put back after. You plug the calculator in 3 times; it takes about 15 to 20 minutes, so charge it first. To keep 4.7 MB instead, go Back and tick Legacy storage. ".to_string()
            } else if self.asked_files {
                format!("This write changes the calculator's storage to {}, and that clears it. Nothing has been written yet: your files are copied to this computer first, and put back after. ", size(self.want()))
            } else {
                "Your files are copied to this computer first. ".into()
            };
            // The calculator Erase and restore is for never gets to USB Flash.
            let stuck = if CAN_RECOVER && self.action == Action::Restore {
                " If a model 875 says File System ERROR and can't open USB Flash, go Back and use Erase and restore."
            } else {
                ""
            };
            let how = if self.usb == Usb::None { "Plug in the calculator and" } else { "Unplug the cable, plug it back in, and" };
            return ("First, your files.".into(), format!("{why}{how} choose USB Flash on its screen.{stuck}"), None);
        };
        let n = count_mb(l.count(), l.files.iter().map(|e| e.size).sum());
        if l.layout() == self.want() {
            return (
                "Your files can stay.".into(),
                format!("The storage is already {}, so this write doesn't touch it ({n}).", size(self.want())),
                None,
            );
        }
        if let Err((used, holds)) = self.fits(l) {
            return (
                "Your files won't fit.".into(),
                format!(
                    "They take {}, and after this write the storage holds {}. Nothing was written. Delete or move some files and plug the calculator back in{}",
                    mb(used),
                    mb(holds),
                    if self.action == Action::Jailbreak && !self.storage_on { ", or go Back and untick Legacy storage to keep 15 MB." } else { "." }
                ),
                None,
            );
        }
        let keep = if self.action == Action::Jailbreak && !self.storage_on && l.layout() == Layout::Big {
            " To keep 15 MB, go Back and untick Legacy storage."
        } else {
            ""
        };
        (
            "Copy your files off.".into(),
            format!(
                "{n}. They go to a new folder in {}. The write clears the calculator's storage and makes it {}; then they're put back.{keep}",
                files::place().display(),
                size(self.want())
            ),
            None,
        )
    }

    fn ready_screen(&self) -> (String, String, Option<f32>) {
        let (h, files, mins) = match &self.saved {
            Some(s) => (
                "Files saved.",
                format!("{} in {}. ", count_mb(s.count(), s.list.iter().map(|e| e.size).sum()), s.folder.display()),
                "about 8 minutes",
            ),
            // Blanking the storage as well (it held no files to save) is the longer write.
            None if self.asked_files => ("Ready.", String::new(), "about 8 minutes"),
            None => ("Ready.", String::new(), "about 3 minutes"),
        };
        if self.usb == Usb::Update {
            ("Ready to write.".into(), format!("{files}Press {}. It takes {mins}; keep the cable in.", self.action.label()), None)
        } else {
            (h.into(), format!("{files}Now unplug the cable, plug it back in, and choose OS Update."), None)
        }
    }

    fn back_screen(&self) -> (String, String, Option<f32>) {
        if self.copying {
            return ("Putting your files back.".into(), "Each file is checked after it's copied. Keep the cable in.".into(), Some(self.progress));
        }
        let Some(s) = &self.saved else { return ("Done.".into(), String::new(), None) };
        let n = count_mb(s.count(), s.list.iter().map(|e| e.size).sum());
        match (&self.drive, &self.look, &self.look_err) {
            (None, ..) => (
                "The OS is on. Next, your files.".into(),
                format!(
                    "The calculator restarts and says \"one moment please\" for about 20 seconds. Wait until that's gone, then unplug the cable, plug it back in, and choose USB Flash. Your files are safe in {}.",
                    s.folder.display()
                ),
                None,
            ),
            (_, None, Some(e)) => (
                "USB Flash mode.".into(),
                format!("Couldn't read the calculator's storage: {e}. Unplug the cable, plug it back in, and choose USB Flash. Your files are safe in {}.", s.folder.display()),
                None,
            ),
            (_, None, None) => ("USB Flash mode.".into(), "Reading the calculator's storage.".into(), None),
            (_, Some(l), _) => {
                ("Put your files back.".into(), format!("{n}, from {}. The storage is {} now.", s.folder.display(), mb(l.total)), None)
            }
        }
    }

    /// On the Done screen: what the storage is now, when it's worth saying.
    fn storage_line(&self) -> String {
        match (self.kit, self.big_image) {
            (Some(_), true) => " The storage is 15 MB.".into(),
            // Not on 02.20 before this write, so it got the normal jailbreak. It is on 02.20 now.
            (Some(Kit::M876), false) if self.storage_on => " The storage stayed 4.7 MB this time: press Jailbreak once more to make it 15 MB.".into(),
            _ => String::new(),
        }
    }

    /// On the Done screen: the backup is still there.
    fn kept_line(&self) -> String {
        self.kept.as_ref().map_or(String::new(), |k| {
            format!(" Your files are back on it. The copy in {} isn't needed any more; delete it when you like.", k.display())
        })
    }

    /// The tick under Jailbreak on the first screen: Legacy storage, off by default.
    fn storage_tick(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let on = !self.storage_on;
        div()
            .id("storage")
            .flex()
            .gap(px(10.))
            .pl(px(138.))
            .cursor_pointer()
            .on_click(cx.listener(Self::toggle_storage))
            .child(
                div()
                    .mt(px(3.))
                    .flex_none()
                    .size(px(14.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(if on { rgb(RED) } else { rgb(0xffffff) })
                    .when(on, |d| d.bg(rgb(RED))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .child("Legacy storage (4.7 MB)")
                    .child(div().text_size(px(13.)).line_height(px(18.)).text_color(rgb(GREY)).child(
                        if cfg!(feature = "storage-875") {
                            "Keeps the storage the calculator came with. Without it, a model 876 on 02.20 or 875 on 02.00 gets 15 MB. Safest for an 875: tick this. 15 MB isn't fully tested on one."
                        } else {
                            "Keeps the storage the calculator came with. Without it, a model 876 on 02.20 gets 15 MB."
                        },
                    )),
            )
    }
}

impl Installer {
    /// Update CG100+'s screen: what's going on, or which route it will take and why.
    fn update_screen(&self) -> (String, String, Option<f32>) {
        let build = payload::cgos_build();
        if self.up_rx.is_some() {
            return match self.up_phase {
                Phase::Asking => ("Updating CG100+ over the cable.".into(), "Asking CG100+ on the calculator. Keep the cable in.".into(), Some(0.0)),
                Phase::Sending(n, t) => (
                    "Sending CG100+.".into(),
                    "Over the cable, to CG100+ on the calculator. Keep the cable in and don't press any keys.".into(),
                    Some(n as f32 / t.max(1) as f32),
                ),
                Phase::Saving(s) => {
                    let s = self.up_t.map_or(s, |t| t.elapsed().as_secs());
                    (
                        "Saving on the calculator.".into(),
                        format!(
                            "CG100+ is saving the new version, then it starts again by itself. This takes 1 to 6 minutes ({}:{:02} so far). Keep the cable in and don't press any keys.",
                            s / 60,
                            s % 60
                        ),
                        None,
                    )
                }
            };
        }
        if self.copying {
            return ("Copying CG100+.".into(), "Keep the cable in.".into(), Some(self.progress));
        }
        match (self.up_route(), &self.usb) {
            (Some(Route::Cable), _) => (
                "CG100+ is open.".into(),
                format!("Using the cable link: CG100+ on the calculator receives the new version ({build}), saves it and starts again with it. Takes 1 to 6 minutes. Nothing else on the calculator changes."),
                None,
            ),
            (Some(Route::Flash), _) => (
                "USB Flash mode.".into(),
                format!("Using USB Flash mode: copies CG100+ ({build}) as CGOS.g3a, reads it back to check it, then ejects. Nothing else on the calculator changes."),
                None,
            ),
            (None, Usb::Link) => (
                "CG100+ is open.".into(),
                format!("Using USB Flash mode: {}. {TO_FLASH}", self.cable_why_not().unwrap_or_default()),
                None,
            ),
            (None, Usb::Update) => (
                "That's OS Update mode.".into(),
                "Unplug the cable, plug it back in, and choose USB Flash.".into(),
                None,
            ),
            (None, _) if link::CABLE && self.cable_why_not().is_none() => (
                "Plug in the calculator.".into(),
                "Open CG100+ on the calculator, then plug in the cable: it updates over the cable. Or plug it in and choose USB Flash on its screen.".into(),
                None,
            ),
            (None, _) => ("Plug in the calculator.".into(), "Choose USB Flash on its screen.".into(), None),
        }
    }

    /// Lines under the Update screen: the space check (USB Flash), why the cable isn't used, which build.
    fn update_lines(&self) -> gpui::Div {
        let mut lines: Vec<(String, bool)> = vec![];
        if self.up_route() == Some(Route::Flash) {
            if let Some(why) = self.cable_why_not().filter(|_| self.up_cable_off.is_some()) {
                lines.push((format!("Not over the cable this time: {why}."), false));
            }
            lines.push(match (&self.drive, &self.look, &self.look_err) {
                (None, _, _) => ("Looking for the calculator's storage.".into(), false),
                (Some(_), None, Some(e)) => (format!("Couldn't read the calculator's storage: {e}"), true),
                (Some(_), None, None) => ("Reading the calculator's storage.".into(), false),
                (Some(_), Some(l), _) => {
                    let need = l.need(apps::update_list(l.big));
                    if l.installed(apps::CGOS) {
                        ("This CG100+ is already on the calculator. Update just checks and ejects.".into(), false)
                    } else if need <= l.free {
                        (format!("Needs {} of the {} free on the calculator.", kb(need), kb(l.free)), false)
                    } else {
                        (format!("Needs {} more, and the calculator has {} free. Delete a file from its storage first.", kb(need), kb(l.free)), true)
                    }
                }
            });
        }
        let big = self.look.as_ref().is_some_and(|l| l.big);
        let with = if big { " with giac, for a 15 MB storage" } else { "" };
        lines.push((format!("CG100+ in this app: {}{with}, {}.", payload::cgos_build(), kb(payload::size(apps::cgos_src(big)))), false));
        div().flex().flex_col().gap(px(4.)).children(lines.into_iter().map(|(t, warn)| {
            div().text_size(px(13.)).line_height(px(18.)).text_color(if warn { rgb(RED) } else { rgb(GREY) }).child(t)
        }))
    }

    /// The Apps step's list: tick box, name, tag, one line on what it is, size; the credit under it.
    /// Then one line on space (or why the apps are off).
    fn picker(&self, cx: &mut Context<Self>) -> gpui::Div {
        if self.files_view {
            return self.files_panel(cx);
        }
        let blocked = self.blocked();
        let kit = self.kit;
        let rows = APPS.iter().enumerate().filter(move |(_, a)| kit.is_none_or(|k| k.has_app(a))).map(|(i, a)| {
            let on = blocked.is_none() && self.apps[i];
            let installed = self.look.as_ref().is_some_and(|l| l.installed(i));
            let tag = if i == 0 {
                Some(div().text_color(rgb(RED)).child("Main"))
            } else if a.beta {
                Some(div().text_color(rgb(GREY)).child("Beta"))
            } else {
                None
            };
            let big = self.look.as_ref().is_some_and(|l| l.big);
            let size = if installed { "On calc".to_string() } else { kb(apps::app_bytes(i, big)) };
            div()
                .id(SharedString::from(a.key))
                .flex()
                .gap(px(10.))
                .when(blocked.is_none(), |d| {
                    d.cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.apps[i] = !this.apps[i];
                        cx.notify();
                    }))
                })
                .when(blocked.is_some(), |d| d.opacity(0.35))
                .child(
                    div()
                        .mt(px(2.))
                        .flex_none()
                        .size(px(14.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(if on { rgb(RED) } else { rgb(0xffffff) })
                        .when(on, |d| d.bg(rgb(RED))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .child(div().w(px(104.)).flex_none().font_weight(FontWeight::SEMIBOLD).child(a.label))
                                .child(div().w(px(36.)).flex_none().text_size(px(12.)).children(tag))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(13.))
                                        .child(a.desc),
                                )
                                .child(div().w(px(56.)).flex_none().text_right().text_size(px(13.)).text_color(rgb(GREY)).child(size)),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .text_size(px(12.))
                                .line_height(px(15.))
                                .text_color(rgb(GREY))
                                .child(a.credit)
                                .when(!a.page.is_empty(), |d| {
                                    let label = if i == apps::CGOS { "Source" } else { "Original project" };
                                    d.child(page_link(SharedString::from(format!("{}-page", a.key)), label, a.page))
                                }),
                        ),
                )
        });

        let (line, warn) = self.space_line();
        let mine = self.files_ready();
        let mine_line = (!mine.is_empty()).then(|| {
            format!("With {} of your own files ({}): Add files to change them.", mine.len(), mb(mine.iter().map(|i| i.data.len() as u64).sum()))
        });
        let nomenu = self.apps_only && self.look.as_ref().is_some_and(|l| l.menu == Menu::Missing);

        div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .children(rows)
            .children(mine_line.map(|t| div().pt(px(4.)).text_size(px(13.)).line_height(px(18.)).child(t)))
            .child(
                div()
                    .pt(px(4.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .when(warn, |d| d.text_color(rgb(RED)))
                    .child(line),
            )
            .when(nomenu, |d| {
                d.child(div().text_size(px(13.)).text_color(rgb(RED)).child(
                    "There's no add-in menu on this calculator. Jailbreak it first, or these apps won't open.",
                ))
            })
            .child(div().text_size(px(12.)).text_color(rgb(GREY)).child("Beta: built for the CG100, not yet played on one."))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .text_color(rgb(GREY))
                    .child("Built with gint and the fxSDK by Lephenixnoir, and giac by Bernard Parisse."),
            )
    }
}

impl Installer {
    /// One line on space for the apps and My files together (or why the apps are off). (text, a warning)
    fn space_line(&self) -> (String, bool) {
        let plan = self.plan();
        let files = self.files_need();
        match (self.blocked(), &self.look) {
            (Some(why), _) => (why.to_string(), false),
            (None, _) if self.drive.is_none() => (format!("Picked: {}.", mb(plan.iter().map(|p| crate::payload::size(p.0)).sum::<u64>() + files)), false),
            (None, None) => match &self.look_err {
                Some(e) => (format!("Couldn't read the calculator's storage: {e}"), true),
                None => ("Reading the calculator's storage.".into(), false),
            },
            (None, Some(_)) if plan.is_empty() && files == 0 => ("Nothing picked.".into(), false),
            (None, Some(l)) => {
                let need = l.need(&plan) + files;
                if need == 0 {
                    (format!("Already on the calculator. {} free.", mb(l.free)), false)
                } else if need <= l.free {
                    (format!("Needs {} of the {} free on the calculator.", mb(need), mb(l.free)), false)
                } else if files > 0 {
                    (format!("Needs {}, and the calculator has {} free. Untick an app or remove a file.", mb(need), mb(l.free)), true)
                } else {
                    (format!("Needs {}, and the calculator has {} free. Untick an app.", mb(need), mb(l.free)), true)
                }
            }
        }
    }

    /// The Apps step's My files panel: where to drop files, then one row per file (what it became and its
    /// size, or why it can't go), then space.
    fn files_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        if let Some(why) = self.blocked() {
            return div().text_size(px(13.)).line_height(px(18.)).child(why);
        }
        let drop = div()
            .id("drop")
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .px(px(16.))
            .py(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(TRACK))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.border_color(rgb(RED)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("Drop files on this window"))
                    .child(div().text_size(px(12.)).line_height(px(16.)).text_color(rgb(GREY)).child(format!("{}.", capital(cudb::TAKES)))),
            )
            .child(button_outline("choose", "Choose files").flex_none().on_click(cx.listener(Self::choose_files)));
        let rows = self.my_files.iter().enumerate().map(|(i, f)| {
            let (kind, title, size, note, bad) = match &f.state {
                FileState::Reading => ("Reading", f.name.clone(), String::new(), None, false),
                FileState::Ready(it) => {
                    let pages = (it.kind == cudb::Kind::Pdf).then(|| format!("{} page{}", it.pages, if it.pages == 1 { "" } else { "s" }));
                    let note = match (pages, &it.note) {
                        (Some(p), Some(n)) => Some(format!("{p}, {n}")),
                        (Some(p), None) => Some(p),
                        (None, n) => n.clone(),
                    };
                    (it.kind.label(), it.title.clone(), kb(it.data.len() as u64), note, false)
                }
                FileState::Bad(e) => ("Can't add", f.name.clone(), String::new(), Some(e.clone()), true),
            };
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .child(div().w(px(104.)).flex_none().font_weight(FontWeight::SEMIBOLD).when(bad, |d| d.text_color(rgb(RED))).child(kind))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.)).child(title))
                        .child(div().w(px(64.)).flex_none().text_right().text_size(px(13.)).text_color(rgb(GREY)).child(size))
                        .child(
                            div()
                                .id(SharedString::from(format!("rm-{i}")))
                                .flex_none()
                                .w(px(18.))
                                .text_center()
                                .cursor_pointer()
                                .text_color(rgb(GREY))
                                .hover(|s| s.text_color(white()))
                                .child("×")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if i < this.my_files.len() && !this.copying {
                                        this.my_files.remove(i);
                                        log::line("my files: removed one");
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .children(note.map(|n| {
                    div().pl(px(112.)).pr(px(26.)).text_size(px(12.)).line_height(px(15.)).text_color(if bad { rgb(RED) } else { rgb(GREY) }).child(n)
                }))
        });
        let ready = self.files_ready();
        let total: u64 = ready.iter().map(|i| i.data.len() as u64).sum();
        let summary = if self.my_files.is_empty() {
            "Nothing added yet. Each file shows the space it takes on the calculator.".to_string()
        } else if self.files_reading() {
            "Reading the files. Copy waits until they're done.".to_string()
        } else {
            format!("{}, ready. On the calculator: CG100+, Database, then My files.", count_mb(ready.len(), total))
        };
        let (line, warn) = self.space_line();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(drop)
            .children(self.files_msg.clone().map(|m| div().text_size(px(13.)).text_color(rgb(RED)).child(m)))
            .child(div().id("files-list").flex().flex_col().gap(px(6.)).max_h(px(260.)).overflow_y_scroll().children(rows))
            .child(div().pt(px(2.)).text_size(px(13.)).line_height(px(18.)).child(summary))
            .child(div().text_size(px(13.)).line_height(px(18.)).when(warn, |d| d.text_color(rgb(RED))).child(line))
            .child(div().text_size(px(12.)).line_height(px(16.)).text_color(rgb(GREY)).child(
                "Nothing is uploaded. Text goes as it is; pictures and PDF pages are redrawn for the calculator's screen, which zooms in on them.",
            ))
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

impl Installer {
    /// First screen: Erase and restore, a link and not a button, so it isn't pressed by habit.
    fn recover_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let on = self.allowed && self.usb == Usb::Update && !self.self_updating() && self.admin_rx.is_none();
        let link = div().id("recover").text_color(white()).underline().child("Erase and restore");
        div()
            .flex()
            .gap(px(10.))
            .text_size(px(14.))
            .line_height(px(20.))
            .child(div().w(px(128.)).flex_none().font_weight(FontWeight::SEMIBOLD).child(if on {
                link.cursor_pointer().on_click(cx.listener(Self::ask_recover))
            } else {
                link.opacity(0.5)
            }))
            .child(div().flex_1().min_w_0().child(
                "Only for a model 875 that says File System ERROR. Deletes every file on it and puts Casio's OS 02.00 back. Choose OS Update for this.",
            ))
    }

    fn confirm_panel(&self) -> gpui::Div {
        let line = |s: &'static str| div().flex().gap(px(8.)).child(div().flex_none().child("•")).child(div().flex_1().min_w_0().child(s));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(14.))
            .line_height(px(20.))
            .child(line("Put fresh batteries in the calculator, and plug the computer into its charger."))
            .child(line("It takes about 8 minutes. Don't unplug or restart the calculator before it's done: cut off while the OS is being written, it may not start again."))
            .child(line("Quit other CASIO programs, and turn off fxASPIDriver2 in the Mac's System Settings if it's there."))
            .child(line("If the calculator shows OS ERROR instead, stop: this can't restore it."))
            .child(div().pt(px(8.)).font_weight(FontWeight::SEMIBOLD).child(if self.usb == Usb::Update {
                "To go on, type ERASE:"
            } else {
                "Plug the calculator in and choose OS Update. Then type ERASE:"
            }))
            .child(
                div()
                    .w(px(200.))
                    .h(px(40.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if self.typed == ERASE { rgb(RED) } else { rgb(GREY) })
                    .text_size(px(16.))
                    .child(format!("{}|", self.typed)),
            )
    }
}

/// A small underlined link that opens `url` in the browser and doesn't tick the row under it.
fn page_link(id: impl Into<SharedString>, text: &'static str, url: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex_none()
        .cursor_pointer()
        .text_color(white())
        .underline()
        .child(text)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            log::line(&format!("open {url}"));
            cx.open_url(url);
        })
}

impl Render for Installer {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (headline, body, bar) = self.screen();

        // A write with the files around it, from the moment that's known.
        let around = self.step != Step::Connect
            && (self.saved.is_some() || self.kept.is_some() || (self.step == Step::Files) || (self.step == Step::Ready));
        let shown: &[(Step, &str)] = if around && self.action == Action::Restore {
            &[
                (Step::Connect, "Connect"),
                (Step::Files, "Save files"),
                (Step::Flash, "Restore"),
                (Step::PutBack, "Files back"),
                (Step::Done, "Done"),
            ]
        } else if around {
            &[
                (Step::Connect, "Connect"),
                (Step::Files, "Save files"),
                (Step::Flash, "Flash"),
                (Step::PutBack, "Files back"),
                (Step::Apps, "Apps"),
                (Step::Done, "Done"),
            ]
        } else if self.up_mode && self.step != Step::Connect {
            &[(Step::Connect, "Connect"), (Step::Update, "Update"), (Step::Done, "Done")]
        } else if self.apps_only && self.step != Step::Connect {
            &[(Step::Connect, "Connect"), (Step::Apps, "Apps"), (Step::Done, "Done")]
        } else if self.action == Action::Recover875 && self.step != Step::Connect {
            &[(Step::Connect, "Connect"), (Step::Confirm, "Confirm"), (Step::Flash, "Restore"), (Step::Done, "Done")]
        } else if self.action == Action::Restore && self.step != Step::Connect {
            &[(Step::Connect, "Connect"), (Step::Flash, "Restore"), (Step::Done, "Done")]
        } else {
            &[(Step::Connect, "Connect"), (Step::Flash, "Flash"), (Step::Apps, "Apps"), (Step::Done, "Done")]
        };
        let steps = div().flex().gap(px(18.)).text_size(px(13.)).children(
            shown.iter().map(
                |&(s, label)| {
                    let d = div().child(label);
                    if s == self.step || (s == Step::Flash && self.step == Step::Ready) {
                        d.text_color(rgb(RED)).font_weight(FontWeight::SEMIBOLD)
                    } else {
                        d.text_color(white())
                    }
                },
            ),
        );

        let progress_track = div().h(px(3.)).w_full().rounded(px(2.)).bg(rgb(TRACK)).child(
            div().h_full().rounded(px(2.)).bg(rgb(RED)).w(relative(bar.unwrap_or(0.0).clamp(0.0, 1.0))),
        );

        let picker = (self.step == Step::Apps && self.error.is_none() && !self.copying).then(|| self.picker(cx));
        let up_lines =
            (self.step == Step::Update && self.error.is_none() && !self.copying && self.up_rx.is_none()).then(|| self.update_lines());

        // First screen: what each action does, in plain words.
        let choices = (self.step == Step::Connect && self.error.is_none() && !self.copying).then(|| {
            let row = |name: &'static str, what: String| {
                div()
                    .flex()
                    .gap(px(10.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .child(div().w(px(128.)).flex_none().font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(div().flex_1().min_w_0().child(what))
            };
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(row("Jailbreak", "Installs the add-in menu and makes the storage 15 MB. Open the menu with HOME, then TOOLS.".into()))
                .child(self.storage_tick(cx))
                .child(row("Restore stock OS", restore_line()))
                .children(CAN_RECOVER.then(|| self.recover_row(cx)))
                .child(row("Add apps", "Copies games and apps to a calculator that's already jailbroken. Choose USB Flash for this.".into()))
                .child(row(
                    "Update CG100+",
                    format!(
                        "Puts this app's CG100+ ({}) on the calculator and changes nothing else. Open CG100+ with the cable in, or choose USB Flash.",
                        payload::cgos_build()
                    ),
                ))
        });

        let confirm = (self.step == Step::Confirm && self.error.is_none()).then(|| self.confirm_panel());

        let self_up = self.self_up_line(cx);
        let folder = self.saved.as_ref().map(|s| s.folder.clone()).or_else(|| self.kept.clone()).filter(|_| !self.flashing && !self.copying);
        let action: Option<gpui::Stateful<gpui::Div>> = if self.flashing || self.copying || self.up_rx.is_some() {
            None
        } else if self.error.is_some() {
            // After a rescue the next step is the write itself.
            let retry = self.cut_off || !matches!(self.fail, Some(Why::OsError) | Some(Why::Refused));
            let rescue = matches!(self.fail, Some(Why::OsError)) || (self.rescuing && !self.cut_off);
            match self.step {
                // Cut off: go on at once, while the flasher may still be running. Nothing written: ask again.
                Step::Flash if self.action == Action::Recover875 && !self.cut_off => {
                    let back = button_outline("back", "Start over").on_click(cx.listener(Self::reset));
                    let again = (retry && self.usb == Usb::Update)
                        .then(|| button("again", Action::Recover875.label()).on_click(cx.listener(Self::ask_recover)));
                    Some(div().id("actions").flex().gap(px(12.)).child(back).children(again))
                }
                Step::Flash if rescue && !self.cut_off => {
                    let r = button("rescue", "Rescue");
                    let r = if self.usb == Usb::Update { r.on_click(cx.listener(Self::start_rescue)) } else { dim(r) };
                    Some(
                        div()
                            .id("actions")
                            .flex()
                            .gap(px(12.))
                            .child(button_outline("back", "Start over").on_click(cx.listener(Self::reset)))
                            .child(r),
                    )
                }
                Step::Flash if retry && self.usb == Usb::Update => {
                    Some(button("flash", self.action.label()).on_click(cx.listener(Self::start_flash)))
                }
                Step::Flash if self.cut_off => None,
                Step::Flash => Some(button("back", "Start over").on_click(cx.listener(Self::reset))),
                Step::Apps if self.eject_only => {
                    Some(button("eject", "Eject").on_click(cx.listener(Self::start_copy)))
                }
                // Back to the same step, where the button is.
                Step::Files | Step::PutBack => Some(button("ok", "OK").on_click(cx.listener(Self::dismiss))),
                // Back to the picker, where Copy is (after a space refusal the picks need changing).
                Step::Apps => Some(button("ok", "OK").on_click(cx.listener(Self::dismiss))),
                Step::Update if self.eject_only => Some(button("eject", "Eject").on_click(cx.listener(Self::start_update))),
                // Back to the Update screen, which now says which route is left.
                Step::Update => Some(button("ok", "OK").on_click(cx.listener(Self::dismiss))),
                _ => None,
            }
        } else {
            match self.step {
                Step::Connect => {
                    // The app's own update is being fetched: nothing starts until it's in (or failed).
                    let free = !self.self_updating() && self.admin_rx.is_none();
                    let update = free && self.allowed && self.usb == Usb::Update;
                    let flash = free && self.usb == Usb::Storage;
                    let restore = button_outline("restore", Action::Restore.label());
                    let add = button_outline("addapps", "Add apps");
                    let upd = button_outline("update", "Update CG100+");
                    let upd_lit = free && matches!(self.usb, Usb::Storage | Usb::Link);
                    let jb = button("jailbreak", Action::Jailbreak.label());
                    Some(
                        div()
                            .id("actions")
                            .flex()
                            .gap(px(12.))
                            .child(if update {
                                restore.on_click(cx.listener(Self::start_restore))
                            } else {
                                dim(restore)
                            })
                            .child(if flash { add.on_click(cx.listener(Self::start_add_apps)) } else { dim(add) })
                            .child(if upd_lit { upd.on_click(cx.listener(Self::start_update_screen)) } else { dim(upd) })
                            .child(if self.asks_admin() {
                                let b = button("admin", "Get permission");
                                if free { b.on_click(cx.listener(Self::start_admin)) } else { dim(b) }
                            } else if update {
                                jb.on_click(cx.listener(Self::start_jailbreak))
                            } else {
                                dim(jb)
                            }),
                    )
                }
                Step::Apps => {
                    let copy = button("copy", "Copy");
                    let copy = if self.can_copy() { copy.on_click(cx.listener(Self::start_copy)) } else { dim(copy) };
                    let files = button_outline("files", if self.files_view { "Apps" } else { "Add files" });
                    let files = if self.blocked().is_none() { files.on_click(cx.listener(Self::toggle_files_view)) } else { dim(files) };
                    Some(
                        div()
                            .id("actions")
                            .flex()
                            .gap(px(12.))
                            .when(self.apps_only, |d| d.child(button_outline("back", "Back").on_click(cx.listener(Self::reset))))
                            .child(files)
                            .child(copy),
                    )
                }
                Step::Confirm => {
                    let go = button("erase", Action::Recover875.label());
                    let go = if self.can_erase() { go.on_click(cx.listener(Self::start_recover)) } else { dim(go) };
                    Some(
                        div()
                            .id("actions")
                            .flex()
                            .gap(px(12.))
                            .child(button_outline("back", "Back").on_click(cx.listener(Self::reset)))
                            .child(go),
                    )
                }
                Step::Files | Step::Ready => {
                    let back = button_outline("back", "Back").on_click(cx.listener(Self::reset));
                    let go = if self.step == Step::Ready {
                        let b = button("flash", self.action.label());
                        if self.usb == Usb::Update { b.on_click(cx.listener(Self::start_flash)) } else { dim(b) }
                    } else {
                        let look = self.look.as_ref().filter(|_| self.drive.is_some());
                        let same = look.is_some_and(|l| l.layout() == self.want());
                        let b = button("save", if same { "Next" } else { "Copy files off" });
                        if look.is_some_and(|l| same || self.fits(l).is_ok()) { b.on_click(cx.listener(Self::start_save)) } else { dim(b) }
                    };
                    // Once the calculator's been cleared there's no way back, only on.
                    let done = self.broken.is_some() && self.saved.is_some();
                    Some(div().id("actions").flex().gap(px(12.)).when(!done, |d| d.child(back)).child(go))
                }
                Step::PutBack => {
                    let b = button("putback", "Put files back");
                    Some(if self.drive.is_some() && self.look.is_some() { b.on_click(cx.listener(Self::start_back)) } else { dim(b) })
                }
                Step::Update => {
                    let go = button("go", "Update");
                    let go = if self.can_update() { go.on_click(cx.listener(Self::start_update)) } else { dim(go) };
                    Some(
                        div()
                            .id("actions")
                            .flex()
                            .gap(px(12.))
                            .child(button_outline("back", "Back").on_click(cx.listener(Self::reset)))
                            .child(go),
                    )
                }
                Step::Done => Some(button("quit", "Quit").on_click(cx.listener(Self::quit))),
                _ => None,
            }
        };

        let takes_drop = self.step == Step::Apps && self.error.is_none() && !self.copying && self.blocked().is_none();
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .when(takes_drop, |d| {
                d.on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| {
                    this.add_files(p.paths());
                    cx.notify();
                }))
            })
            .font_family(self.font.clone())
            .bg(rgb(0x000000))
            .text_color(white())
            .flex()
            .flex_col()
            .px(px(36.))
            .pt(px(28.))
            .pb(px(30.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(img(self.icon.clone()).size(px(34.)))
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Casio Unlocked")),
                    )
                    .child(steps),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(self.error.is_some(), |d| d.text_color(rgb(RED)))
                            .child(headline),
                    )
                    .child(div().text_size(px(15.)).line_height(px(22.)).child(body))
                    .children(self.error.as_ref().and(log::path()).map(|p| {
                        div().pt(px(6.)).text_size(px(13.)).line_height(px(18.)).text_color(rgb(GREY)).child(format!(
                            "What happened is saved in {}. Send that file when you ask for help.",
                            p.display()
                        ))
                    }))
                    .children(choices.map(|c| div().pt(px(10.)).child(c)))
                    .children(confirm.map(|c| div().pt(px(6.)).child(c)))
                    .children(self_up.map(|t| div().pt(px(8.)).child(t)))
                    .children(picker.map(|t| div().pt(px(6.)).child(t)))
                    .children(up_lines.map(|t| div().pt(px(6.)).child(t))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(24.))
                    .h(px(40.))
                    .child(div().flex_1().child(if bar.is_some() { progress_track } else { div() }))
                    .children(bar.filter(|b| *b > 0.0).map(|b| {
                        div().w(px(40.)).text_size(px(13.)).text_right().child(format!("{}%", (b * 100.0) as u32))
                    }))
                    .children(
                        (self.error.is_some() && log::path().is_some())
                            .then(|| button_outline("log", "Show log").on_click(|_, _, _| log::show())),
                    )
                    .children(folder.map(|f| button_outline("folder", "Show folder").on_click(move |_, _, _| log::open_folder(&f))))
                    .children(action),
            )
    }
}

pub fn run() {
    Application::new().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(720.), px(800.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Casio Unlocked".into()),
                        ..Default::default()
                    }),
                    is_resizable: false,
                    app_id: Some("casio-unlocked".into()),
                    ..Default::default()
                },
                |_, cx| cx.new(Installer::new),
            )
            .expect("open window");
        // Never let the window close in the middle of a write.
        let _ = window.update(cx, |view, window, cx| {
            let v = cx.entity().downgrade();
            let _ = view;
            window.on_window_should_close(cx, move |_, cx| {
                v.upgrade().is_none_or(|v| {
                    let s = v.read(cx);
                    !(s.flashing || s.copying || s.up_rx.is_some() || s.self_updating())
                })
            });
        });
        cx.on_window_closed(|cx| {
            log::line("window closed");
            log::send("closed", true);
            cx.quit()
        })
        .detach();
        cx.activate(true);
    });
}
