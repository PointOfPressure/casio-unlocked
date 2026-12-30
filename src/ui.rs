//! The window. The first screen (src/ui_plus.rs) shows what is plugged in and the one thing to do about it.
//! Around an OS write: Save files, Write, Files back, then CG100+ (or, for the menu alone, Apps).
//! Black, white text, one red accent.

use crate::apps::{self, Look};
use crate::calclog;
use crate::cgplus::{self, Got, List, Net};
use crate::cudb;
use crate::device::{self, Usb};
use crate::files::{self, Saved};
use crate::find::{self, Hit, Query};
use crate::fromcalc;
use crate::job::{Job, Msg, Why};
use crate::layout::{Known, Layout};
use crate::log;
use crate::myfiles::{self, Format};
use crate::notes;
use crate::payload::{APPS, Action, Kit, Menu};
use crate::proto::Event;
use crate::storage::{self, Drive};
use crate::update::{self, Latest};
pub(crate) use look::seconds_left;
use gpui::{
    App, Application, Bounds, ClickEvent, ExternalPaths, Context, FocusHandle, FontWeight, Hsla, Image, ImageFormat, KeyDownEvent, SharedString,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, img, prelude::*, px, relative, rgb, size,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

#[cfg(feature = "fake-drive")]
#[path = "ui_hands.rs"]
mod hands;
#[path = "ui_look.rs"]
mod look;
#[path = "ui_open.rs"]
mod open;
#[path = "ui_plus.rs"]
mod plus;
use look::{Acts, Btn, Cable, Shot, button, button_outline, dim, link, small, word};

const RED: u32 = 0xff1a08;
const RED_HOVER: u32 = 0xff4a3a;
/// Secondary text: descriptions, credits, the space line.
const GREY: u32 = 0x9a9a9a;
/// The one line about what Restore leaves behind.
const RESTORE_NOTE: &str = "Your files stay. CG100+ and other add-ins won't run until you get CG100+ again.";
/// Where people get help (look::help, the Done screens, More). Opened only when pressed.
const DISCORD: &str = "https://discord.gg/RHapgDBtj7";
const ICON: &[u8] = include_bytes!("../assets/icon-128.png");

/// What has to be typed before Erase and restore starts.
const ERASE: &str = "ERASE";
/// Erase and restore (a model 875 whose storage is broken) has only been tried from a Mac.
const CAN_RECOVER: bool = cfg!(target_os = "macos");

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Step {
    /// The first screen: what is plugged in, and the one thing to do about it.
    Connect,
    /// Everything else the app does, a line each.
    More,
    /// CG100+: its parts to tick, then (`go`) fetching and copying it.
    Plus,
    /// Small pages from the first screen's bottom row.
    Restore,
    Storage,
    Rescue,
    /// Erase and restore: what it does, and ERASE to type before it starts.
    Confirm,
    /// USB Flash mode: copy the calculator's files to this computer, because the write blanks its storage.
    Files,
    /// The files are saved (or don't need to be): waiting for OS Update mode.
    Ready,
    Flash,
    /// USB Flash mode again: the files go back.
    PutBack,
    Apps,
    /// Add files (1.0.3): the person's own files into CG100+'s My files, in USB Flash mode, nothing else.
    MyFiles,
    Done,
}

/// The Done screens' one line about My files (with an Add files button beside Quit).
const MINE_LINE: &str = "\n~Add files puts your notes, tables, pictures and PDFs in CG100+ > Database > My files.";

/// Said on every screen that starts an OS write.
const BATTERIES: &str = "\n!Put in fresh batteries first and keep the cable in. If they run out or it comes out during the write, the calculator is left without an OS.";

/// Leaving CG100+ for USB Flash mode, in one sentence.
const TO_FLASH: &str = "Press HOME on the calculator to leave CG100+, unplug the cable, plug it back in, and press OK for USB Flash.";

enum CopyMsg {
    Progress(usize, usize),
    /// Seconds the whole bar should take, from what real calculators took.
    Took(f32),
    /// My files: this many of the person's own files went into \CUDB\.
    MyFiles(usize),
    /// The notes: files written, and pages that stayed because they were changed on the calculator.
    Notes(usize, Vec<String>),
    /// Save files: all of them are on this computer, checked.
    Saved(Saved),
    /// Files back: all of them are on the calculator again, checked. The apps can go on next.
    Back,
    /// Saving or putting back stopped: headline, body, and what the log gets (no file names in it).
    FilesFailed(String, String, String),
    Ejecting,
    Failed(String, String, bool),
    Done,
}

/// One of the person's own files in the My files list (Add files, or the Apps step's panel).
struct MyFile {
    path: std::path::PathBuf,
    /// Its file name, shown while it's read and when it can't be added.
    name: String,
    state: FileState,
    /// The form it was converted for (the calculator's CG100+ decides: src/myfiles.rs).
    fmt: Format,
}

/// v200notefind: the search box over the file list (src/find.rs).
#[derive(Default)]
struct Find {
    typed: String,
    /// What `mine` and `calc` were worked out from.
    key: String,
    /// Where each of my_files, and of the calculator's own (Installer::calc_files), has the words. None: not shown.
    mine: Vec<Option<Hit>>,
    calc: Vec<Option<Hit>>,
    /// The box was on the last screen: it takes the keys from the moment it comes.
    open: bool,
    /// The texts on the calculator, read after its drive was; and how to have the reading stop.
    words: Vec<(String, String)>,
    rx: Option<Receiver<Vec<(String, String)>>>,
    stop: Arc<AtomicBool>,
}

/// A converted file coming back from the worker thread.
type FileDone = (std::path::PathBuf, Format, Result<cudb::Item, String>);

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

/// Which of CU_DEMO's states is shown.
static DEMO_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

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
    find: Find,
    find_keys: FocusHandle,
    /// Why the file chooser didn't open, shown on the panel.
    files_msg: Option<String>,
    file_tx: std::sync::mpsc::Sender<FileDone>,
    file_rx: Receiver<FileDone>,
    /// Add files was chosen on the first screen (or on Done): the My files step, no apps.
    mine_mode: bool,
    /// How many of them the last copy put on the calculator.
    files_copied: usize,
    /// The subjects ticked under Notes for eActivity (src/notes.rs), and what the last copy did with them.
    pages: Vec<bool>,
    pages_done: Option<(usize, Vec<String>)>,
    /// v110files: tables back from the calculator (src/fromcalc.rs), read with the drive; the files copied to this
    /// computer this session, and where they went.
    fetch_rx: Option<Receiver<fromcalc::Fetched>>,
    fetched: Vec<String>,
    fetch_folder: Option<std::path::PathBuf>,
    eject_only: bool,
    /// The newest CG100+ there is, and how the app knows.
    list: List,
    net: Net,
    list_rx: Option<Receiver<Result<List, Net>>>,
    /// The ticks, once someone has touched them. None: worked out from the drive (cgplus::picks).
    ticks_on: Option<cgplus::Ticks>,
    /// The CG100+ page shows every file with a tick of its own.
    by_file: bool,
    /// The page was answered: CG100+ is told the subjects.
    tell: bool,
    /// CG100+ with an OS write before it.
    flow: bool,
    /// That write is done.
    flow_written: bool,
    /// The button was pressed: carry on by itself as soon as the drive is there.
    go: bool,
    got_rx: Option<Receiver<Got>>,
    /// Bytes fetched, of how many.
    getting: Option<(u64, u64)>,
    /// The error on screen is a download that failed.
    fetch_failed: bool,
    /// CG100+ went on in this run: what the Done screen says.
    plus_done: Option<String>,
    self_up: SelfUp,
    self_up_rx: Option<Receiver<update::Msg>>,
    ticks: u32,
    icon: Arc<Image>,
    demo: bool,
    font: SharedString,
    pics: look::Pics,
    /// Since when, and from where, the job on screen runs: for the time left.
    /// The bar being timed: which job, since when, from where, and where it was last.
    pace: Option<((u8, bool), std::time::Instant, f32, f32)>,
    /// Seconds the whole bar should take, before this calculator's own speed says more.
    guess: Option<f32>,
    /// The page was opened from More: Back goes there.
    from_more: bool,
    /// How high the list of files is on screen.
    list_h: f32,
    /// An error's "More" is open.
    more: bool,
    /// The Discord was asked for on this screen: its address is shown. True: and copied.
    asked: Option<bool>,
    /// May this app write to a calculator in OS Update mode? On a Mac that takes root, checked at start.
    allowed: bool,
    /// The Mac's password prompt is open (or the app is reopening after it): its result comes here.
    admin_rx: Option<Receiver<Result<(), String>>>,
    /// Why it didn't reopen, in a few words.
    admin_msg: Option<String>,
    /// What has been typed on the Confirm step.
    typed: String,
    focus: FocusHandle,
}

impl Installer {
    fn new(cx: &mut Context<Self>) -> Self {
        // (the demo's next states come with the clock already running)
        if DEMO_AT.load(Ordering::Relaxed) == 0 {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(250)).await;
                    if this.update(cx, |s, cx| s.tick(cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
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
            apps: apps::no_picks(),
            apps_only: false,
            look: None,
            look_rx: None,
            look_err: None,
            look_failed: 0,
            copy_rx: None,
            copying: false,
            my_files: vec![],
            find: Find::default(),
            find_keys: cx.focus_handle(),
            files_msg: None,
            file_tx,
            file_rx,
            mine_mode: false,
            files_copied: 0,
            pages: vec![],
            pages_done: None,
            fetch_rx: None,
            fetched: vec![],
            fetch_folder: None,
            eject_only: false,
            list: cgplus::best(cgplus::built_in(), cgplus::kept(&cgplus::cache_dir())),
            net: Net::Asking,
            list_rx: None,
            ticks_on: None,
            by_file: false,
            tell: false,
            flow: false,
            flow_written: false,
            go: false,
            got_rx: None,
            getting: None,
            fetch_failed: false,
            plus_done: None,
            self_up: SelfUp::Idle,
            self_up_rx: None,
            ticks: 0,
            icon: Arc::new(Image::from_bytes(ImageFormat::Png, ICON.to_vec())),
            demo: false,
            font: pick_font(cx),
            pics: Default::default(),
            pace: None,
            guess: None,
            from_more: false,
            list_h: 200.,
            more: false,
            asked: None,
            allowed: device::can_write(),
            admin_rx: None,
            admin_msg: None,
            typed: String::new(),
            focus: cx.focus_handle(),
        };
        log::line(&format!("permission to write in OS Update mode: {}", if me.allowed { "yes" } else { "no" }));
        if let Ok(d) = std::env::var("CU_DEMO") {
            let all: Vec<&str> = d.split(',').collect();
            let d = all[DEMO_AT.load(Ordering::Relaxed) % all.len()];
            log::line(&format!("demo: {d}"));
            me.allowed |= !d.starts_with("noadmin");
            me.demo(d);
        } else {
            if let Ok(from) = std::env::var("CU_UPDATED_FROM") {
                log::line(&format!("update: this is {} (updated from {from})", update::VERSION));
                me.self_up = SelfUp::Updated(from);
            }
            let (tx, rx) = channel();
            update::start_check(tx);
            me.self_up_rx = Some(rx);
            me.list_rx = Some(cgplus::start_check());
        }
        me
    }

    /// CU_DEMO=<state>: shows a state without a calculator, for screenshots. <state>,<state>,...: the key n shows the next one.
    fn demo(&mut self, d: &str) {
        self.demo = true;
        self.net = Net::Fresh;
        self.list = plus::demo_list();
        let ev = |s: &mut Self| {
            s.on_flash(Msg::Ev(Event::Version("02.00.0212".into())));
            s.on_flash(Msg::Ev(Event::Model("876".into())));
            s.on_flash(Msg::Ev(Event::Image(Kit::M876.image().into())));
        };
        match d {
            "noadmin" => self.usb = Usb::None,
            "noadmin-found" => self.usb = Usb::Update,
            "noadmin-restore" => (self.usb, self.step) = (Usb::Update, Step::Restore),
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
            "selfup-offer" | "selfup-getting" | "selfup-failed" | "selfup-updated" => {
                let l = Latest { version: "0.5.1".into(), url: String::new(), sha256: String::new(), size: 9_300_000 };
                self.self_up = match d {
                    "selfup-offer" => SelfUp::Offer(l),
                    "selfup-getting" => SelfUp::Getting(l, 4_100_000, 9_300_000),
                    "selfup-failed" => SelfUp::Failed,
                    _ => SelfUp::Updated("0.4.0".into()),
                };
            }
            "addapps" | "addapps-full" | "addapps-old" | "addapps-nomenu" | "addapps-notes" | "addapps-notes-some" => {
                self.usb = Usb::Storage;
                self.add_apps();
                self.drive = Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 4_500_000 });
                let menu = match d {
                    "addapps-old" => Menu::Old,
                    "addapps-nomenu" => Menu::Missing,
                    _ => Menu::Ok,
                };
                let have = vec![("Pips.g3a", crate::payload::size("Pips.g3a"), true)];
                self.look = Some(Look { free: 4_312_000, menu, have, menu_is: None, total: 0, files: vec![], big: false, old_loader: false, fmt: Format::Folder, myfiles: vec![], plus: Default::default(), notes: Default::default() });
                if d == "addapps-full" {
                    self.apps = vec![true; APPS.len()];
                    self.look.as_mut().unwrap().free = 900_000;
                }
                if d.starts_with("addapps-notes") {
                    self.look.as_mut().unwrap().free = 9_900_000;
                    self.tick_pages(None);
                    if d.ends_with("some") {
                        self.pages = notes::pack().units.iter().map(|u| !u.id.starts_with("NOTES/GCSE") && u.id != "NOTES/FURTHER").collect();
                    }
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
            d if d.starts_with("plus-") => self.demo_plus(d),
            d if d.starts_with("err-") => self.demo_error(&d[4..]),
            d if d.starts_with("storage-") => self.demo_storage(d),
            "cutoff" => {
                self.step = Step::Flash;
                ev(self);
                self.on_flash(Msg::Failed(Why::CutOff, "36% calc stopped answering".into()));
            }
            "refused" => {
                self.step = Step::Flash;
                self.on_flash(Msg::Failed(Why::Refused, crate::payload::pick(b"875", Some("02.10.0202")).unwrap_err()));
            }
            "busy" => {
                self.step = Step::Flash;
                self.on_flash(Msg::Failed(Why::Busy, String::new()));
            }
            "oserror" => {
                self.step = Step::Flash;
                self.on_flash(Msg::Failed(Why::OsError, String::new()));
            }
            "wrongmode" => {
                self.step = Step::Flash;
                self.on_flash(Msg::Failed(Why::WrongMode, String::new()));
            }
            "apps-wait" | "apps" | "apps875" | "nospace" | "copying" => {
                let k = if d == "apps875" { Kit::M875 } else { Kit::M876 };
                self.on_flash(Msg::Done(Action::Jailbreak, k));
                if d != "apps-wait" {
                    self.drive = Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 4_500_000 });
                    self.look = Some(Look { free: 4_480_000, menu: Menu::Missing, have: vec![], menu_is: None, total: 0, files: vec![], big: false, old_loader: false, fmt: Format::Folder, myfiles: vec![], plus: Default::default(), notes: Default::default() });
                }
                if d == "nospace" {
                    self.on_copy(no_space(1_500_000, 900_000, false, false));
                }
                if d == "copying" {
                    self.copying = true;
                    self.progress = 0.66;
                }
            }
            "done" => self.step = Step::Done,
            "addapps-done" | "addapps-notes-done" => {
                self.apps_only = true;
                if d != "addapps-done" {
                    self.pages_done = Some((1290, vec!["CHEM/04AMOUNT.G4E".into(), "NOTES/MATHS/03TRIG.G4E".into()]));
                }
                self.step = Step::Done;
            }
            d if d.starts_with("addfiles-find") => self.demo_find(d),
            d if d.starts_with("addfiles") => self.demo_addfiles(d),
            _ => {}
        }
    }

    /// Add files demo states: addfiles (nothing plugged in), addfiles-drive (USB Flash, empty), addfiles-list,
    /// addfiles-old (a CG100+ from before 1.0.3), addfiles-full, addfiles-copying, addfiles-done.
    fn demo_addfiles(&mut self, d: &str) {
        self.enter_myfiles();
        if d == "addfiles" {
            return;
        }
        self.usb = Usb::Storage;
        self.drive = Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 15_000_000 });
        let old = d == "addfiles-old";
        let fmt = if old { Format::Cudb } else { Format::Folder };
        let free = if d == "addfiles-full" { 1_200_000 } else { 9_870_000 };
        let myfiles = vec![("Circle theorems.png".to_string(), 41_877)];
        self.look = Some(Look { free, menu: Menu::Ok, have: vec![], menu_is: None, total: 15_000_000, files: vec![], big: true, old_loader: false, fmt, myfiles, plus: Default::default(), notes: Default::default() });
        // v110files: tables back from the calculator (a stand-in folder for the screenshots)
        if d == "addfiles-back" || d == "addfiles-done" {
            self.fetched = vec!["TABLE.csv".into(), "FILE1.csv".into()];
            self.fetch_folder = Some(r"C:\Users\Sam\Documents\Casio Unlocked\My files".into());
        }
        if d == "addfiles-drive" || d == "addfiles-back" {
            return;
        }
        let item = |kind, name: &str, len, pages, note: Option<&str>| {
            let (title, ext) = name.rsplit_once('.').unwrap();
            let (name, ext) = if old { (String::new(), if kind == cudb::Kind::Table { ".CSV" } else if ext == "md" { ".MD" } else if ext == "txt" { ".TXT" } else { ".CUI" }) } else { (name.to_string(), "") };
            FileState::Ready(cudb::Item { src: Default::default(), kind, title: title.into(), ext, data: vec![0; len], pages, note: note.map(Into::into), name })
        };
        let photo_note = if old { "made 1152 x 864 (it was 4032 x 3024)" } else { "made 576 x 432 (it was 4032 x 3024)" };
        for (src, state) in [
            ("Revision notes.txt", item(cudb::Kind::Note, "Revision notes.txt", 12_400, 0, None)),
            ("C3 formulae.md", item(cudb::Kind::Sheet, "C3 formulae.md", 3_100, 0, None)),
            ("Results 2025.csv", item(cudb::Kind::Table, "Results 2025.csv", 1_800, 0, None)),
            ("Circle theorems.png", item(cudb::Kind::Image, "Circle theorems.png", 41_877, 1, None)),
            ("IMG_2041.jpg", item(cudb::Kind::Image, "IMG_2041.jpg", if old { 402_118 } else { 61_204 }, 1, Some(photo_note))),
            ("Mark scheme Nov 20.pdf", item(cudb::Kind::Pdf, "Mark scheme Nov 20.cui", 1_752_027, 24, if old { None } else { Some("made into pictures for the calculator") })),
            ("lecture.mp4", FileState::Bad(format!("not a file My files takes: {}", if old { cudb::TAKES } else { myfiles::TAKES }))),
            ("Textbook chapter 4.pdf", FileState::Reading),
        ] {
            self.my_files.push(MyFile { path: src.into(), name: src.into(), state, fmt });
        }
        if d == "addfiles-full" {
            self.my_files.truncate(6);
        } else if d != "addfiles-list" && !old {
            self.my_files.truncate(7);
        }
        if d == "addfiles-copying" {
            self.copying = true;
            self.progress = 0.42;
        }
        if d == "addfiles-done" {
            self.files_copied = 5;
            self.step = Step::Done;
        }
    }

    /// addfiles-find-many (20 files to copy and 31 on the calculator, nothing typed), addfiles-find (words of notes typed),
    /// addfiles-find-none, addfiles-find-calc (no files to copy, only the calculator's).
    fn demo_find(&mut self, d: &str) {
        self.demo_addfiles("addfiles-drive");
        let topics = ["Algebra", "Binomial expansion", "Calculus rules", "Circles", "Differentiation", "Exponentials", "Forces", "Functions", "Integration", "Kinematics", "Logarithms", "Moments", "Normal distribution", "Numerical methods", "Projectiles", "Proof", "Sequences", "Trigonometry", "Vectors", "Vocabulary"];
        if d != "addfiles-find-calc" {
            for (i, t) in topics.iter().enumerate() {
                let (kind, name) = if i == 19 { (cudb::Kind::Table, format!("{t}.csv")) } else if i % 5 == 3 { (cudb::Kind::Pdf, format!("{t}.pdf")) } else { (cudb::Kind::Note, format!("{t}.txt")) };
                let text = match i {
                    2 => "The rules\nUse the chain rule for a function of a function, then multiply by the derivative of the inside.".into(),
                    11 => "A uniform chain hangs from the end of the beam.".into(),
                    _ => format!("{t}: what to remember.\n"),
                };
                let item = cudb::Item { src: Default::default(), kind, title: t.to_string(), ext: "", data: text.into_bytes(), pages: 4, note: None, name: name.clone() };
                self.my_files.push(MyFile { path: name.clone().into(), name, state: FileState::Ready(item), fmt: Format::Folder });
            }
        }
        let look = self.look.as_mut().unwrap();
        look.myfiles = (1..=28).map(|k| (format!("Homework {k}.txt"), 900)).chain([("Chain rule.md".into(), 700), ("Unit circle.png".into(), 9000), ("Word list.csv".into(), 400)]).collect();
        self.find.words = vec![("Homework 7.txt".into(), "Differentiate with the chain rule: questions 1 to 9.".into()), ("Word list.csv".into(), "derivative,the gradient function\nchain,links one after the other".into())];
        self.find.typed = match d {
            "addfiles-find-many" => "",
            "addfiles-find-none" => "photosynthesis",
            _ => "chain",
        }
        .into();
    }

    /// Every error and refusal with the longest names it can have (err-long-...: the same with a long path): for the pictures and
    /// for the check that all of it fits (the log says how much of the words doesn't).
    fn demo_error(&mut self, d: &str) {
        const NAME: &str = "Further Mechanics revision notes, chapter 12 (final version 3).txt";
        const WHY: &str = "The process cannot access the file because it is being used by another process. (os error 32)";
        let place = r"C:\Users\Alexandra Montgomery\OneDrive - St Bartholomew's Sixth Form College\Documents\Casio Unlocked\Calculator files 2026-12-24 10-04";
        let saved = Saved { folder: place.into(), list: vec![files::Entry { name: NAME.into(), size: 2_100_000, sha: String::new(), dir: false }] };
        let from = saved.files();
        let drive = || Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 15_000_000 });
        let flash = |s: &mut Self, w: Why, t: &str| {
            s.step = Step::Flash;
            s.saved = Some(saved.clone());
            s.on_flash(Msg::Failed(w, t.into()));
        };
        self.flow = true;
        match d {
            "cutoff" => flash(self, Why::CutOff, "77% calc stopped answering"),
            "cutoff-more" => {
                flash(self, Why::CutOff, "77% calc stopped answering");
                self.more = true;
            }
            "cutoff-asked" => {
                flash(self, Why::CutOff, "77% calc stopped answering");
                self.asked = Some(false);
            }
            "cutoff-lit" => {
                self.usb = Usb::Update;
                flash(self, Why::CutOff, "77% calc stopped answering");
            }
            "cutoff-restore" => {
                self.action = Action::Restore;
                flash(self, Why::CutOff, "77% calc stopped answering");
            }
            "wipecut" => flash(self, Why::WipeCut, "19% calc stopped answering"),
            "oserror" => flash(self, Why::OsError, ""),
            "rescued" => flash(self, Why::OsError, device::RESCUED),
            "norescue" => flash(self, Why::OsError, WHY),
            "wrongmode" => flash(self, Why::WrongMode, ""),
            "busy" => flash(self, Why::Busy, ""),
            "noauth" => flash(self, Why::NoAuth, ""),
            "before" => flash(self, Why::Before, WHY),
            // The same after a write that was cut off.
            "before-again" => {
                flash(self, Why::CutOff, "77%");
                flash(self, Why::Before, WHY);
            }
            "refused" => flash(self, Why::Refused, &crate::payload::pick(b"875", Some("02.10.0202")).unwrap_err()),
            "read" | "read-mount" | "computer" => {
                self.enter_files(false);
                self.on_copy(save_failed(match d {
                    "read" => files::Fail::Read(NAME.into(), WHY.into()),
                    "read-mount" => files::Fail::Read(NOT_OPEN.into(), WHY.into()),
                    _ => files::Fail::Computer(WHY.into()),
                }));
            }
            "back-changed" | "back-full" | "back-write" | "back-mount" | "back-computer" => {
                (self.step, self.saved) = (Step::PutBack, Some(saved.clone()));
                self.on_copy(back_failed(
                    match d {
                        "back-changed" => files::Fail::Changed(NAME.into()),
                        "back-full" => files::Fail::NoSpace { need: 14_900_000, free: 13_100_000 },
                        "back-write" => files::Fail::Write(NAME.into(), WHY.into()),
                        "back-mount" => files::Fail::Write(NOT_OPEN.into(), WHY.into()),
                        _ => files::Fail::Computer(WHY.into()),
                    },
                    &from,
                ));
            }
            "space" | "addspace" => {
                (self.step, self.drive, self.mine_mode) = (if d == "space" { Step::Apps } else { Step::MyFiles }, drive(), d == "addspace");
                self.on_copy(no_space(1_500_000, 900_000, self.mine_mode, false));
            }
            "copy" => {
                self.step = Step::Plus;
                self.on_copy(plus::copy_stopped(WHY));
            }
            "download" | "download-done" => {
                (self.step, self.flow_written) = (Step::Plus, d == "download-done");
                self.demo_no_net();
            }
            // Not errors of a job, but the screen says no all the same.
            "noread" | "noread-files" | "noread-back" | "noread-plus" => {
                (self.usb, self.flow) = (Usb::Storage, d != "noread");
                match d {
                    "noread" => {}
                    "noread-files" => self.enter_files(false),
                    "noread-back" => (self.step, self.saved) = (Step::PutBack, Some(saved.clone())),
                    _ => (self.step, self.go) = (Step::Plus, true),
                }
                (self.drive, self.look_err) = (drive(), Some(WHY.into()));
            }
            "strange" => (self.usb, self.flow) = (Usb::Other("07cf:6101".into()), false),
            "oldmenu" | "oldmenu-games" => {
                self.demo("addapps-old");
                self.flow = false;
                if d == "oldmenu" {
                    (self.step, self.apps_only) = (Step::Connect, false);
                }
            }
            "done" => {
                self.demo_plus("plus-done");
                self.kept = Some(place.into());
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
            fmt: Format::Folder,
            myfiles: vec![],
            plus: Default::default(),
            notes: Default::default(),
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

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticks += 1;
        self.poll_admin(cx);
        let mut got = false;
        while let Ok((p, fmt, r)) = self.file_rx.try_recv() {
            if let Some(f) = self.my_files.iter_mut().find(|f| f.path == p && f.fmt == fmt && matches!(f.state, FileState::Reading)) {
                log::line(&format!("my files: {}", match &r { Ok(i) => format!("{} of {} B", i.kind.tag(), i.data.len()), Err(e) => format!("not added: {e}") }));
                f.state = match r {
                    Ok(i) => FileState::Ready(i),
                    Err(e) => FileState::Bad(e),
                };
                got = true;
            }
        }
        // The calculator (or the apps picked) turned out to want the other form: the files are converted again.
        let want = self.files_fmt();
        if !self.demo && !self.copying {
            let redo: Vec<_> = self
                .my_files
                .iter_mut()
                .filter(|f| f.fmt != want)
                .map(|f| {
                    f.fmt = want;
                    f.state = FileState::Reading;
                    f.path.clone()
                })
                .collect();
            if !redo.is_empty() {
                log::line(&format!("my files: {} converted again for {want:?}", redo.len()));
                self.convert_bg(redo, want);
                got = true;
            }
        }
        if got {
            cx.notify();
        }
        if self.demo {
            cx.notify();
            return;
        }
        self.poll_self_up(cx);
        self.poll_plus(cx);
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
        if matches!(self.step, Step::Connect | Step::Plus | Step::Apps | Step::Files | Step::PutBack | Step::MyFiles) && !self.copying && self.ticks % 4 == 0 {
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
                // v200notefind: where files are added, the words in the calculator's own can be looked for
                let (wtx, wrx) = channel();
                self.stop_words();
                self.find.words.clear();
                let stop = matches!(self.step, Step::MyFiles | Step::Apps).then(|| {
                    self.find.rx = Some(wrx);
                    self.find.stop.clone()
                });
                // v110files: the tables saved on the calculator come to this computer whenever its drive is read
                // in USB Flash (not around a flash: those steps copy every file their own way).
                let (ftx, frx) = channel();
                if !files {
                    self.fetch_rx = Some(frx);
                }
                std::thread::spawn(move || {
                    let root = storage::mount(&drive);
                    let errors = root.as_ref().ok().and_then(|r| calclog::read(r));
                    let at = root.as_ref().ok().cloned();
                    let r = root.and_then(|root| if files { apps::look_files(&root) } else { Ok(apps::look(&root, storage::free(&root))) });
                    let _ = tx.send(r.map_err(|e| e.to_string()));
                    if let (Some(root), false) = (&at, files) {
                        let _ = ftx.send(fromcalc::fetch(root, &crate::files::place().join(fromcalc::DIR)));
                    }
                    drop(ftx);
                    if let (Some(root), Some(stop)) = (&at, stop) {
                        let names = crate::myfiles::read_drive(root);
                        let _ = wtx.send(find::read_calc(root, &names, &stop));
                    }
                    drop(wtx);
                    // After the window has its answer: sending can take as long as the internet does.
                    if let (Some(root), Some(d)) = (at, errors) {
                        calclog::deliver(&calclog::STATE, &root, d, log::send_calc);
                    }
                });
                self.look_rx = Some(rx);
            }
        }
        if let Some(rx) = &self.fetch_rx {
            match rx.try_recv() {
                Ok(f) => {
                    log::line(&format!("from calc: {} copied ({} beside a file of that name), {} failed", f.copied.len(), f.beside.len(), f.failed.len()));
                    for (c, e) in &f.failed {
                        log::line(&format!("from calc: {c} not copied: {e}"));
                    }
                    for c in f.copied {
                        if !self.fetched.contains(&c) {
                            self.fetched.push(c);
                        }
                    }
                    self.fetch_folder = Some(f.folder);
                    self.fetch_rx = None;
                    cx.notify();
                }
                Err(TryRecvError::Disconnected) => self.fetch_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.find.rx {
            match rx.try_recv() {
                Ok(w) => {
                    log::line(&format!("my files: words of {} on the calculator read", w.len()));
                    self.find.words = w;
                    self.find.rx = None;
                    cx.notify();
                }
                Err(TryRecvError::Disconnected) => self.find.rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.look_rx {
            match rx.try_recv() {
                Ok(Ok(l)) => {
                    if l.total > 0 {
                        log::line(&format!("storage: {} bytes ({}), {} files in {} bytes, {} free", l.total, l.layout().tag(), l.count(), l.used(), l.free));
                    }
                    log::line(&format!("drive read: {} free, menu {:?}, ours {:?}, have {:?}, my files {:?} ({} there)", l.free, l.menu, l.menu_is, l.have, l.fmt, l.myfiles.len()));
                    self.look = Some(l);
                    self.look_err = None;
                    self.look_rx = None;
                    log::line(&format!("home: {:?}", self.home()));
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
        self.carry_on(cx);
    }

    fn on_flash(&mut self, m: Msg) {
        match &m {
            // One line per whole percent, not per packet.
            Msg::Ev(Event::Progress(n, t)) if *n > 1 && n * 100 / t == (n - 1) * 100 / t => {}
            m => log::line(&m.line()),
        }
        match m {
            Msg::Ev(Event::Version(v)) => self.version = Some(v),
            Msg::Ev(Event::Model(m)) => {
                crate::cgplus::keep_model(&crate::cgplus::cache_dir(), &m);
                self.model = Some(m);
            }
            Msg::Ev(Event::Image(i)) => {
                self.kit = Some(Kit::from_image(&i).unwrap_or(Kit::M876));
                self.big_image = Kit::ALL.iter().any(|k| Some(i.as_str()) == k.storage_image());
            }
            Msg::Ev(Event::WipeStarted) => (self.writing, self.wiping) = (true, true),
            Msg::Ev(Event::WriteStarted) => (self.writing, self.wiping) = (true, false),
            Msg::Ev(Event::Progress(n, t)) => {
                self.progress = n as f32 / t as f32;
                // 58 ms a packet: 67 writes in the install logs, Dec 2026 (the OS 3 minutes, the storage 4 and a half).
                self.guess = Some(t as f32 * 0.058);
            }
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
                    self.after_write()
                };
                self.flow_written = self.flow;
                self.look_rx = None;
                self.look_err = None;
                self.look_failed = 0;
                self.progress = 0.0;
                self.drive = None;
                self.look = None;
                self.apps = apps::no_picks();
                (self.pages, self.pages_done) = (vec![], None);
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
                let mut e = flash_error(why.clone(), &text, self.action, self.go_label(), self.saved.as_ref());
                if self.rescuing && why == Why::NoAuth {
                    e.1 = "The rescue needs administrator rights.\n>Press Rescue and enter your password.".into();
                }
                if !matches!(why, Why::CutOff | Why::WipeCut | Why::OsError) {
                    e.1 = format!("{}{}", still(before), e.1);
                }
                log::line(&format!("shown: {} {}", e.0, plain(&e.1)));
                log::send(&format!("{} failed: {text}", self.action.tag()), false);
                self.error = Some(e);
            }
        }
    }

    fn on_copy(&mut self, m: CopyMsg) {
        match m {
            CopyMsg::Progress(n, t) => self.progress = n as f32 / t as f32,
            CopyMsg::Took(s) => self.guess = Some(s),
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
                self.step = self.after_write();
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
            CopyMsg::Notes(n, kept) => {
                log::line(&format!("notes: {n} files copied, {} pages left as they are", kept.len()));
                self.pages_done = Some((n, kept));
            }
            CopyMsg::Ejecting => {
                log::line("copied, ejecting");
                self.progress = 1.0;
            }
            CopyMsg::Failed(h, b, eject_only) => {
                log::line(&format!("copy failed, shown: {h} {}", plain(&b)));
                log::send(&format!("copy failed: {h}"), false);
                self.copying = false;
                self.copy_rx = None;
                self.look = None; // read the drive again: the copy may have got part way
                self.go = false;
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
                if self.step == Step::Plus {
                    self.plus_done = Some(self.list.version.clone());
                    (self.ticks_on, self.tell, self.by_file) = (None, false, false);
                }
                (self.go, self.look) = (false, None);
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
            storage: self.storage_on && self.action == Action::Jailbreak && !self.apps_only,
            plus: self.flow && self.action == Action::Jailbreak,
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
        self.apps_only = false;
        self.mine_mode = false;
        self.flow = false;
        self.plus_done = None;
        self.action = action;
        self.start_flash(e, w, cx);
    }

    /// Will everything on the drive fit in the storage this write makes? (bytes used, bytes it holds)
    fn fits(&self, l: &Look) -> Result<(), (u64, u64)> {
        // Room for the add-in menu and its .bak, which the next step writes.
        const SPARE: u64 = 64 << 10;
        let holds = self.want().bytes() - SPARE;
        if l.used() <= holds { Ok(()) } else { Err((l.used(), holds)) }
    }

    fn start_save(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.save_files(cx);
    }

    fn save_files(&mut self, cx: &mut Context<Self>) {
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
        self.put_back(cx);
    }

    fn put_back(&mut self, cx: &mut Context<Self>) {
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
        if !self.allowed {
            return;
        }
        log::line("pressed Rescue");
        self.step = Step::Flash;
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

    fn set_storage(&mut self, big: bool, cx: &mut Context<Self>) {
        self.storage_on = big;
        log::line(&format!("legacy storage (4.7 MB) ticked: {}", !self.storage_on));
        cx.notify();
    }

    fn start_jailbreak(&mut self, e: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.begin(Action::Jailbreak, e, w, cx);
    }

    fn start_restore(&mut self, e: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.begin(Action::Restore, e, w, cx);
    }

    /// Runs `self.action`. Also the retry after an error, which repeats the same action.
    fn start_flash(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.write_os(cx);
    }

    fn write_os(&mut self, cx: &mut Context<Self>) {
        // The buttons ask for permission first, so this isn't reached without it.
        if !self.allowed {
            log::line("no permission to write in OS Update mode: nothing started");
            return;
        }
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
        log::line(&format!("pressed {} ({})", self.go_label(), job.arg()));
        self.flash_rx = Some(device::start_flash(job));
        cx.notify();
    }

    /// This page leads to an OS write (or a rescue), and macOS won't let the app send one yet: its button asks for that first.
    /// Up front, because the app reopens then and forgets what it was doing.
    fn asks_admin(&self) -> bool {
        !self.allowed
            && self.error.is_none()
            && match self.step {
                Step::Connect => matches!(self.home(), cgplus::Home::First | cgplus::Home::OsMode | cgplus::Home::NeedsOs(_)),
                Step::Restore | Step::Storage | Step::Rescue | Step::Confirm => true,
                _ => false,
            }
    }

    fn admin_acts(&self, cx: &mut Context<Self>) -> Acts {
        let b = button("admin", "Get permission");
        Acts::main(if self.admin_rx.is_some() || self.self_updating() { dim(b) } else { b.on_click(cx.listener(Self::start_admin)) })
    }

    /// Under the words of a page whose button is Get permission.
    fn admin_note(&self) -> Option<gpui::Div> {
        self.asks_admin().then(|| {
            small(match (&self.admin_msg, self.admin_rx.is_some()) {
                (_, true) => "Type your Mac password in the macOS window. This app then reopens by itself.".to_string(),
                (Some(m), _) => format!("The app didn't get permission: {m}. Press Get permission to try again."),
                _ => "macOS needs your password before this app can write to the calculator. The app then reopens by itself. Nothing is written until you press the next button.".to_string(),
            })
            .text_color(white())
        })
    }

    /// Reopens this app as root, through the Mac's own password prompt. This window closes once the new one runs.
    fn start_admin(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.flashing || self.copying || self.admin_rx.is_some() || self.self_updating() || self.demo {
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

    /// Erase and restore, from the first screen or after a try that wrote nothing: always through the
    /// question, because another calculator may be plugged in by now.
    fn ask_recover(&mut self, _: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.flashing {
            return;
        }
        log::line("pressed Erase and restore: asking first");
        self.apps_only = false;
        self.mine_mode = false;
        self.flow = false;
        self.plus_done = None;
        // (an error screen comes here too: only the More page may be gone back to)
        self.from_more |= self.step == Step::More;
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

    fn add_apps(&mut self) {
        log::line("pressed Games and apps");
        self.flow = false;
        self.plus_done = None;
        self.mine_mode = false;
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
        self.apps = apps::no_picks();
        (self.pages, self.pages_done) = (vec![], None);
    }

    /// Dropped or chosen files: each is read and converted on a worker thread, one after another. A folder
    /// adds the files in it (not its folders). Names already in the list are skipped.
    fn add_files(&mut self, paths: &[std::path::PathBuf]) {
        if self.blocked().is_some() || self.copying || self.step != Step::MyFiles {
            return;
        }
        self.files_msg = None;
        let mut all = vec![];
        for p in paths {
            if p.is_dir() {
                let mut inner: Vec<_> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|q| q.is_file() && myfiles::kind_of(q).is_some()).collect();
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
            self.my_files.push(MyFile { path: p.clone(), name, state: FileState::Reading, fmt: self.files_fmt() });
            new.push(p);
        }
        log::line(&format!("my files: {} added", new.len()));
        if new.is_empty() {
            return;
        }
        self.convert_bg(new, self.files_fmt());
    }

    /// Reads and converts files one after another on a worker thread, for `fmt`.
    fn convert_bg(&self, paths: Vec<std::path::PathBuf>, fmt: Format) {
        let tx = self.file_tx.clone();
        std::thread::spawn(move || {
            for p in paths {
                let r = myfiles::convert(&p, fmt, |_, _| {});
                if tx.send((p, fmt, r)).is_err() {
                    break;
                }
            }
        });
    }

    /// Where the files go: the calculator's CG100+ decides (src/myfiles.rs). Before the drive is read: the folder,
    /// as every CG100+ from 1.0.3 on reads it.
    fn files_fmt(&self) -> Format {
        self.look.as_ref().map_or(Format::Folder, |l| l.fmt)
    }

    /// Add files, fresh: from the first screen or a Done screen.
    fn enter_myfiles(&mut self) {
        log::line(&format!("pressed Add files (usb {:?})", self.usb));
        self.mine_mode = true;
        self.flow = false;
        self.plus_done = None;
        self.apps_only = false;
        self.action = Action::Jailbreak;
        self.step = Step::MyFiles;
        self.kit = None;
        self.error = None;
        self.eject_only = false;
        self.drive = None;
        self.look = None;
        self.look_rx = None;
        self.look_err = None;
        self.look_failed = 0;
        self.progress = 0.0;
        self.files_copied = 0;
        self.files_msg = None;
        self.my_files.clear();
        self.find.typed.clear();
        // Test builds: the files of this folder, as if they had been dropped (tools/find-window.py).
        #[cfg(feature = "fake-drive")]
        if let Some(d) = std::env::var_os("CU_FAKE_FILES") {
            self.add_files(&[d.into()]);
        }
    }

    fn start_myfiles(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.enter_myfiles();
        cx.notify();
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

    /// The files ready to copy (none when the apps are off here: My files lives in CG100+).
    fn files_ready(&self) -> Vec<&cudb::Item> {
        if self.blocked().is_some() {
            return vec![];
        }
        let want = self.files_fmt();
        self.my_files.iter().filter(|f| f.fmt == want || self.demo).filter_map(|f| if let FileState::Ready(i) = &f.state { Some(i) } else { None }).collect()
    }

    /// The calculator's My files has this file already (same name and size; Copy checks the bytes).
    fn on_calc(&self, it: &cudb::Item) -> bool {
        !it.name.is_empty()
            && self.look.as_ref().is_some_and(|l| l.myfiles.iter().any(|(n, s)| n.eq_ignore_ascii_case(&it.name) && *s == it.data.len() as u64))
    }

    /// Tells the thread that reads the calculator's texts to stop; what is given back hears when it has.
    fn stop_words(&mut self) -> Option<Receiver<Vec<(String, String)>>> {
        self.find.stop.store(true, Ordering::Relaxed);
        self.find.stop = Default::default();
        self.find.rx.take()
    }

    /// The files in the calculator's My files that aren't in the list to copy as well, A to Z: (name, what it is).
    fn calc_files(&self) -> Vec<(&str, &'static str)> {
        let Some(l) = &self.look else { return vec![] };
        let here: Vec<&str> = self.my_files.iter().filter_map(|f| if let FileState::Ready(i) = &f.state { Some(i) } else { None }).filter(|i| self.on_calc(i)).map(|i| i.name.as_str()).collect();
        let mut v: Vec<_> = l
            .myfiles
            .iter()
            .filter(|(n, _)| !here.iter().any(|h| h.eq_ignore_ascii_case(n)))
            .filter_map(|(n, _)| {
                let kind = if n.to_lowercase().ends_with(".cui") { Some("Pictures") } else { cudb::kind_of(std::path::Path::new(n)).map(|k| k.label()) };
                kind.map(|k| (n.as_str(), k))
            })
            .collect();
        v.sort_by_key(|(n, _)| n.to_lowercase());
        v
    }

    fn files_overflow(&self) -> bool {
        (self.my_files.len() + self.calc_files().len()) as f32 * 49. - 10. > self.list_h
    }


    /// The search box is there when it is of use: more files than the list shows, or something typed in it.
    fn find_shown(&self) -> bool {
        self.blocked().is_none() && (self.files_overflow() || !self.find.typed.is_empty())
    }

    /// Looks for the words again when they, the files or the calculator's texts have changed.
    fn refind(&mut self) {
        use std::fmt::Write;
        let mut key = format!("{}\n{}\n", self.find.typed, self.find.words.len());
        for f in &self.my_files {
            let _ = writeln!(key, "{}{}", f.name, matches!(f.state, FileState::Ready(_)));
        }
        for (n, _) in self.calc_files() {
            let _ = writeln!(key, "{n}");
        }
        if key == self.find.key {
            return;
        }
        let q = Query::new(&self.find.typed);
        let mine = self.my_files.iter().map(|f| match &f.state {
            FileState::Ready(i) => {
                let text = find::is_text(i.kind).then(|| find::text_of(&i.data));
                q.hit(if i.name.is_empty() { &f.name } else { &i.name }, text.as_deref())
            }
            _ => q.hit(&f.name, None),
        }).collect();
        let calc = self.calc_files().iter().map(|(n, _)| {
            q.hit(n, self.find.words.iter().find(|(w, _)| w == n).map(|(_, t)| t.as_str()))
        }).collect();
        (self.find.mine, self.find.calc, self.find.key) = (mine, calc, key);
    }

    fn find_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let t = &mut self.find.typed;
        let cmd = k.modifiers.control || k.modifiers.platform;
        match k.key.as_str() {
            "escape" => t.clear(),
            "backspace" if cmd => t.clear(),
            "backspace" => {
                t.pop();
            }
            "v" if cmd => {
                if let Some(s) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    t.extend(s.chars().map(|c| if c.is_control() { ' ' } else { c }));
                }
            }
            _ if cmd || k.modifiers.alt && k.key_char.is_none() => return,
            _ => match &k.key_char {
                Some(c) if !c.chars().any(char::is_control) => t.push_str(c),
                _ => return,
            },
        }
        *t = t.trim_start().chars().take(60).collect();
        cx.stop_propagation();
        cx.notify();
    }

    fn clear_find(&mut self, _: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.find.typed.clear();
        w.focus(&self.find_keys);
        cx.notify();
    }

    /// The box itself: what is typed, how many files that leaves, and a cross to clear it.
    fn find_box(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let typed = self.find.typed.clone();
        let empty = typed.is_empty();
        div()
            .id("find")
            .track_focus(&self.find_keys)
            .on_key_down(cx.listener(Self::find_key))
            .on_click(cx.listener(|this, _: &ClickEvent, w, _| w.focus(&this.find_keys)))
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(36.))
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(0x6e6e6e))
            .focus(|s| s.border_color(white()))
            .cursor_text()
            .text_size(px(15.))
            .child(
                div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().flex().items_center()
                    .child(div().when(empty, |d| d.text_color(rgb(GREY))).when(!empty, |d| d.child(typed)))
                    .child(div().flex_none().w(px(1.)).h(px(15.)).mx(px(1.)).bg(white()))
                    .when(empty, |d| d.child(div().text_color(rgb(GREY)).child("Search: a name, or words in it"))),
            )
            .when(!empty, |d| {
                d.child(
                    div().id("find-clear").flex_none().px(px(6.)).cursor_pointer().text_color(rgb(GREY)).hover(|s| s.text_color(white())).child("Clear ×").on_click(cx.listener(Self::clear_find)),
                )
            })
    }

    /// "3 of 20 shown, all 20 will be copied.": a search hides files, it doesn't take them out.
    fn found_line(&self) -> String {
        let count = |v: &[Option<Hit>]| v.iter().filter(|h| h.is_some()).count();
        let ready = self.files_ready();
        let copied = ready.iter().filter(|i| !self.on_calc(i)).count();
        let full = self.look.as_ref().is_some_and(|l| l.need(&self.plan()) + self.files_need() > l.free);
        let wait = if self.files_reading() { Wait::Reading } else if full { Wait::Full } else { Wait::No };
        shown_line(count(&self.find.mine), self.my_files.len(), copied, count(&self.find.calc), self.find.calc.len(), wait)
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
        let new: Vec<_> = ready.iter().filter(|i| !self.on_calc(i)).collect();
        if new.is_empty() {
            return 0;
        }
        new.iter().map(|i| (i.data.len() as u64).div_ceil(4096) * 4096).sum::<u64>() + 2 * 4096
    }

    /// " 5 of your files are in CG100+: Database, then My files." after a copy that put some there.
    fn files_line(&self) -> String {
        match self.files_copied {
            0 => String::new(),
            1 => " Your file is in CG100+ > Database > My files.".into(),
            n => format!(" Your {n} files are in CG100+ > Database > My files."),
        }
    }

    /// On the Done screen: where the notes are, and which pages the copy left alone.
    fn pages_line(&self) -> String {
        let Some((_, kept)) = &self.pages_done else { return String::new() };
        let mut s = String::from("\nThe notes are in eActivity, in folders by subject.");
        if !kept.is_empty() {
            let names: Vec<&str> = kept.iter().take(4).map(|k| k.strip_suffix(".G4E").unwrap_or(k)).collect();
            let more = if kept.len() > 4 { format!(" and {} more", kept.len() - 4) } else { String::new() };
            let what = if kept.len() == 1 { "1 page on the calculator was changed, or isn't from this app. It stayed as it is.".into() } else { format!("{} pages on the calculator were changed, or aren't from this app. They stayed as they are.", kept.len()) };
            s += &format!("\n{what}\n~{}{more}. To get the original, delete the page on the calculator and copy again.", names.join(", "));
        }
        s
    }

    /// The subjects Copy will write: none where apps can't be picked.
    fn picked_pages(&self) -> Vec<bool> {
        if self.mine_mode || self.blocked().is_some() { vec![] } else { self.pages.clone() }
    }

    fn pages_need(&self) -> u64 {
        self.look.as_ref().map_or(0, |l| notes::need(&l.notes, &self.picked_pages()))
    }

    /// The notes are pages of eActivity: a tick on them brings it, and without it they go.
    fn tick_pages(&mut self, unit: Option<usize>) {
        let mut on = if self.pages.is_empty() { notes::none() } else { self.pages.clone() };
        match unit {
            Some(i) => on[i] = !on[i],
            None => {
                let all = !on.contains(&true);
                on.fill(all);
            }
        }
        if on.contains(&true) {
            self.apps[apps::eactivity()] = true;
        }
        self.pages = on;
    }

    fn tick_app(&mut self, i: usize) {
        self.apps[i] = !self.apps[i];
        if i == apps::eactivity() && !self.apps[i] {
            self.pages.clear();
        }
    }

    fn start_add_apps(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.add_apps();
        cx.notify();
    }

    /// Why the apps can't be picked on this calc, in one line. None: they can.
    fn blocked(&self) -> Option<&'static str> {
        if self.mine_mode {
            None
        } else if self.apps_only {
            (self.look.as_ref()?.menu == Menu::Old)
                .then_some("Apps are off: this calculator has model 875's old add-in menu, where CG100+ and DOOM crash.")
        } else {
            None
        }
    }

    /// (payload, drive name) for everything Copy will write.
    fn plan(&self) -> Vec<(&'static str, &'static str)> {
        if self.mine_mode {
            return vec![];
        }
        let look = self.look.as_ref();
        // Add apps leaves the menu alone, unless it's one of our older loaders. One that came with an OS that is too old
        // stays too: the first screen writes both, and knows by the loader that it has to.
        let menu = if self.apps_only {
            look.filter(|l| l.old_loader && self.list.old_os(l.plus.loader.as_ref()).is_none()).map(|_| Kit::M876.menu_bin())
        } else {
            self.kit.map(|k| k.menu_bin())
        };
        let picks = if self.blocked().is_some() { vec![false; APPS.len()] } else { self.apps.clone() };
        apps::plan(menu, &picks)
    }

    /// Copy is offered only when the drive has been read, something is picked, and it fits.
    fn can_copy(&self) -> bool {
        let plan = self.plan();
        let files = self.files_need();
        let pages = self.picked_pages().contains(&true);
        self.drive.is_some()
            && !self.files_reading()
            && self.fetch_rx.is_none()
            && (!plan.is_empty() || files > 0 || pages)
            && self.look.as_ref().is_some_and(|l| l.need(&plan) + files + self.pages_need() <= l.free)
    }

    fn start_copy(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drive) = self.drive.clone() else { return };
        let eject_only = self.eject_only;
        if !eject_only && !self.can_copy() {
            return;
        }
        let plan = self.plan();
        let files: Vec<cudb::Item> = if eject_only { vec![] } else { self.files_ready().into_iter().cloned().collect() };
        let pages = if eject_only { vec![] } else { self.picked_pages() };
        log::line(&format!("pressed {}: {drive:?} {plan:?}, {} of my files, {} subjects of the notes", if eject_only { "Eject" } else { "Copy" }, files.len(), pages.iter().filter(|p| **p).count()));
        let (tx, rx) = channel();
        let mine = self.mine_mode;
        // The reading of the calculator's texts ends first: one job at a time on the drive.
        let words = self.stop_words();
        std::thread::spawn(move || {
            if let Some(w) = words {
                let _ = w.recv();
            }
            copy_job(drive, plan, files, pages, eject_only, mine, tx)
        });
        self.copy_rx = Some(rx);
        self.copying = true;
        self.error = None;
        self.progress = 0.0;
        cx.notify();
    }

    fn reset(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.go_back(cx);
    }

    /// Is there a way back from here? Then Esc takes it too.
    fn can_back(&self) -> bool {
        self.error.is_none()
            && !(self.flashing || self.copying || self.getting.is_some())
            && match self.step {
                Step::More | Step::Restore | Step::Storage | Step::Rescue | Step::Confirm | Step::MyFiles => true,
                Step::Plus => !self.go && !self.flow_written,
                Step::Apps => self.apps_only,
                // Once the calculator's been cleared there's no way back, only on.
                Step::Files | Step::Ready => !(self.broken.is_some() && self.saved.is_some()),
                _ => false,
            }
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        log::line("pressed Start over / Back");
        // From the list of files back to the subjects: what is ticked stays.
        if self.step == Step::Plus && self.by_file && self.error.is_none() {
            self.by_file = false;
            cx.notify();
            return;
        }
        let more = self.from_more && self.error.is_none();
        self.error = None;
        self.cut_off = false;
        self.eject_only = false;
        self.typed.clear();
        if self.broken.is_some() && self.saved.is_some() {
            // The files are only on this computer now: this run goes on until they're back.
            self.fail = None;
            self.step = Step::Ready;
            cx.notify();
            return;
        }
        // Nothing was written: the backup folder stays on the computer, but this run forgets it.
        if matches!(self.step, Step::Confirm | Step::Flash | Step::Files | Step::Ready) {
            self.saved = None;
            self.seen = None;
            self.asked_files = false;
        }
        self.fail = None;
        let page = matches!(self.step, Step::Restore | Step::Storage | Step::Rescue | Step::Confirm | Step::Apps | Step::MyFiles);
        self.to_start();
        if more && page {
            self.step = Step::More;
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
            && self.getting.is_none()
            && self.error.is_none()
            && !self.flashing
            && !self.copying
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
        let grey = |t: String| div().min_w_0().text_color(rgb(look::SOFT)).child(t);
        let row = div().flex().flex_wrap().gap_x(px(14.)).text_size(px(14.)).line_height(px(20.));
        Some(match &self.self_up {
            SelfUp::Idle => return None,
            SelfUp::Offer(l) => row
                .child(grey(format!("Casio Unlocked {} is out (this is {}).", l.version, update::VERSION)))
                .child(link("selfup", "Update").on_click(cx.listener(Self::start_self_update)))
                .child(link("selfup-skip", "Not now").on_click(cx.listener(Self::skip_self_update))),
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
    if saved.is_some() { " Your files are safe on this computer.".into() } else { String::new() }
}

/// After a failure that changed nothing itself: what an earlier one left.
fn still(broken: Option<Why>) -> &'static str {
    match broken {
        Some(Why::WipeCut) => "From the try before: the calculator has its old OS, and its storage is empty.\n",
        Some(_) => "From the try before: the calculator still has no complete OS.\n",
        None => "",
    }
}

/// A body without its marks (look::paragraphs), for the log.
fn plain(body: &str) -> String {
    body.split('\n').map(|p| p.trim_start_matches(['!', '~', '>'])).collect::<Vec<_>>().join(" ")
}


/// `go`: the button that starts the write again.
fn flash_error(why: Why, text: &str, action: Action, go: &str, saved: Option<&Saved>) -> (String, String) {
    let safe = files_safe(saved);
    let at = || text.split_once("% ").unwrap_or((text.trim_end_matches('%'), ""));
    let (h, b) = match why {
        // Erase and restore has its own words: no files to keep, and OS ERROR isn't promised a way back.
        Why::OsError if action == Action::Recover875 => (
            "OS ERROR screen.".to_string(),
            "Nothing was written now. Erase and restore only works from OS Update mode, and this calculator is on its OS ERROR screen.\n>Ask on Discord before you try anything else: there's no proven way back from this screen for a model 875.".to_string(),
        ),
        Why::WipeCut if action == Action::Recover875 => {
            let (pct, why) = at();
            (
                format!("Stopped at {pct}%, before the OS."),
                format!("The OS on the calculator wasn't touched; its storage is partly erased.\n>Leave the cable in and press {go} again. If the calculator has restarted, choose OS Update on it first.\n~({why})"),
            )
        }
        Why::CutOff if action == Action::Recover875 => {
            let (pct, why) = at();
            (
                format!("Write stopped at {pct}%."),
                format!("The calculator has no complete OS now.\n!Don't unplug, restart or switch it off: Casio's update program may still be running in its memory, and that's what makes another try possible.\n>Press {go} again now. If it stops again, leave everything plugged in and ask on Discord.\n~({why})"),
            )
        }
        Why::Before if action == Action::Recover875 => (
            "Stopped. Nothing was written.".into(),
            format!(">Unplug the cable, plug it back in, choose OS Update, and press {go}.\nDoes the calculator show System ERROR? Press RESTART on its back first.\n~If it stops here every time, quit other CASIO programs and turn off fxASPIDriver2 in the Mac's System Settings.\n~({text})"),
        ),
        Why::WrongMode => (
            "That's not OS Update mode.".to_string(),
            "The calculator is plugged in, but in another mode.\n>Unplug the cable, plug it back in, and choose OS Update on the calculator.".to_string(),
        ),
        Why::Refused | Why::NeedFiles => ("Not supported.".into(), text.to_string()),
        Why::OsError if text == device::RESCUED => (
            "Rescue sent.".into(),
            format!("The calculator's screen doesn't react now; that's right.{safe}\n>Unplug the cable and press RESTART on the back: it shows OS ERROR again. Plug the cable in, keep it in, and press {go} within a minute.\nIt shows something else? Press More.\n~If it shows anything else than OS ERROR, press RESTART while holding HOME, 4 and AC, let go after 2 seconds, then press 9 for 2 seconds and × for 2 seconds."),
        ),
        Why::OsError if !text.is_empty() && !text.contains("OS ERROR mode") => (
            "The rescue didn't get through.".into(),
            format!("The calculator has no working OS, and nothing has changed on it.{safe}\n>Unplug the cable, press RESTART on the back so it shows OS ERROR, plug the cable in and press Rescue again.\nIf it keeps failing, ask on Discord before you try anything else.\n~Rescue isn't proven on every calculator.\n~({text})"),
        ),
        Why::OsError => (
            "The calculator shows OS ERROR.".into(),
            format!("It has no working OS.{safe}\n>Unplug the cable, plug it back in, and press Rescue.\nRescue may bring it back, but that isn't proven. It writes nothing to the calculator.\n~Rescue has worked on one model 876 with our test tool, not yet from this app, and never on a model 875."),
        ),
        Why::WipeCut => {
            let (pct, why) = at();
            (
                format!("Stopped at {pct}%."),
                format!("The calculator still has its old OS, but its storage is empty.{safe}\n>Unplug the cable. If the calculator says \"one moment please\", let it finish. Plug it back in, choose OS Update, and press {go} again.\nFile System ERROR on it? Don't choose Initialize All: OS Update still works from there.\n~It stopped while the storage was being blanked, before the OS was touched.\n~({why})"),
            )
        }
        Why::CutOff => {
            let (pct, why) = at();
            (
                format!("Write stopped at {pct}%."),
                format!("The calculator has no complete OS now and needs a full write.{safe}\n!Don't press RESTART, and leave the batteries in.\n>Plug the cable back in, keep it in, and press {go} again.\n~While the calculator's screen still says it's updating, a new write goes straight in.\n~If it shows OS ERROR, press {go} too: the app then offers Rescue, which may work but isn't proven.\n~({why})"),
            )
        }
        Why::NoAuth => (
            "Password needed.".into(),
            format!("Writing the OS needs administrator rights.\n>Press {go} and enter your password."),
        ),
        // Another copy may be in the middle of a write: never tell anyone to pull the cable here.
        Why::Busy => (
            "Another Casio Unlocked is busy.".into(),
            "It's working on the calculator now. This window hasn't sent anything.\n>Keep the cable in and let it finish.".into(),
        ),
        Why::Before => (
            "Stopped. Nothing was written.".into(),
            format!("{}\n>Unplug the cable, plug it back in, choose OS Update, and press {go}.\n~({text})", safe.trim_start()),
        ),
    };
    (h, saved.map_or(b.clone(), |s| format!("{b}\n~Your files are in {}.", s.folder.display())))
}

/// A file's name for the words on the left: the start and the end of a long one (all of it is behind More).
fn short(name: &str) -> String {
    let c: Vec<char> = name.chars().collect();
    if c.len() <= 32 {
        return name.into();
    }
    c[..18].iter().chain(&['\u{2026}']).chain(&c[c.len() - 12..]).collect()
}

/// A folder in the words beside its "Show the folder": its name and the folder it is in, as whole paths can be five lines.
fn place(p: &std::path::Path) -> String {
    let n: Vec<_> = p.iter().map(|c| c.to_string_lossy()).collect();
    // (the demo's Windows path on Linux is one name)
    let n: Vec<&str> = n.iter().flat_map(|c| c.split('\\')).collect();
    n[n.len().saturating_sub(2)..].join(std::path::MAIN_SEPARATOR_STR)
}

/// In place of a file's name: the drive itself.
const NOT_OPEN: &str = "The calculator's storage";

/// Save files didn't finish. Nothing on the calculator has changed, and nothing will until it does.
fn save_failed(f: files::Fail) -> CopyMsg {
    const SAME: &str = "Nothing was written: the calculator is as it was.";
    let (h, b, log) = match f {
        files::Fail::Read(name, e) if name == NOT_OPEN => (
            "The calculator's storage can't be read.",
            format!("{SAME}\n>Unplug the cable, plug it back in, choose USB Flash and try again.\n~({e})"),
            format!("read: {e}"),
        ),
        files::Fail::Read(name, e) => (
            "A file on the calculator can't be read.",
            format!("{SAME}\n>Unplug the cable, plug it back in, choose USB Flash and try again.\nIt was {}. Always this one? Delete it from the calculator, then try again.\n~You can copy it off by hand before you delete it.\n~{name}: {e}.", short(&name)),
            format!("read: {e}"),
        ),
        files::Fail::Computer(e) => (
            "Couldn't save the files on this computer.",
            format!("{SAME}\n>Check that this computer has free space, then press OK and try again.\n~They go to a new folder in {}.\n~({e})", files::place().display()),
            format!("computer: {e}"),
        ),
        f => ("Couldn't save the files.", format!("{SAME}\n~({f:?})"), "unexpected".into()),
    };
    CopyMsg::FilesFailed(h.into(), b, log)
}

/// Putting the files back didn't finish. The OS is on and works; what's missing is in `from`.
fn back_failed(f: files::Fail, from: &std::path::Path) -> CopyMsg {
    let by_hand = format!("~You can also copy everything in {} onto the calculator's drive yourself.", from.display());
    // (Show the folder is on this screen)
    const COPY: &str = "The new OS is on the calculator and works.\n>Press Show the folder, and copy everything in it onto the calculator's drive yourself.";
    let (h, b, log) = match f {
        files::Fail::Changed(name) => (
            "A saved file has changed.",
            format!("The copy of {} on this computer isn't the one that was saved, so nothing was copied. {COPY}\n~{name}\n~The folder: {}", short(&name), from.display()),
            "a saved file changed".to_string(),
        ),
        files::Fail::NoSpace { need, free } => (
            "Not enough space.",
            format!("The files need {} and the calculator has {} free. Nothing was copied; the new OS is on it and works.\n>Delete something from its drive, then press OK and try again.\n{by_hand}", mb(need), mb(free)),
            format!("needs {need}, {free} free"),
        ),
        files::Fail::Write(name, e) | files::Fail::Read(name, e) => (
            "Couldn't put all the files back.",
            format!("{}. The new OS works, and your files are all still on this computer.\n>Unplug the cable, plug it back in, choose USB Flash, press OK and then Put files back: it carries on where it stopped.\n{by_hand}\n~{name}: {e}", if name == NOT_OPEN { format!("{NOT_OPEN} didn't open") } else { format!("It stopped at {}", short(&name)) }),
            format!("write: {e}"),
        ),
        files::Fail::Computer(e) => ("Couldn't put the files back.", format!("{COPY}\n~The folder: {}\n~({e})", from.display()), format!("computer: {e}")),
    };
    CopyMsg::FilesFailed(h.into(), b, log)
}

/// Save files, on its own thread: copy everything off, check it, eject.
fn save_job(drive: Drive, tx: std::sync::mpsc::Sender<CopyMsg>) {
    let _hold = calclog::job(&calclog::STATE);
    let root = match storage::mount(&drive) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(save_failed(files::Fail::Read(NOT_OPEN.into(), e.to_string())));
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
            calclog::empty_if_sent(&calclog::STATE, &root);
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
    let _hold = calclog::job(&calclog::STATE);
    let root = match storage::mount(&drive) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(back_failed(files::Fail::Write(NOT_OPEN.into(), e.to_string()), &saved.files()));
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
    calclog::empty_if_sent(&calclog::STATE, &root); // the files put back can hold the log that was sent before
    if !eject {
        let _ = tx.send(CopyMsg::Back);
        return;
    }
    let _ = tx.send(CopyMsg::Ejecting);
    if let Err(e) = storage::eject(&drive) {
        // The files are on and checked: pressing the button again finds them there and only ejects.
        let _ = tx.send(CopyMsg::FilesFailed(
            "Couldn't eject.".into(),
            format!("Your files are back on the calculator.\n>Close any window showing them, press OK, then Put files back: it only ejects now. Keep the cable in until then.\n~({e})"),
            format!("eject: {e}"),
        ));
        return;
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
fn no_space(need: u64, free: u64, mine: bool, pages: bool) -> CopyMsg {
    CopyMsg::Failed(
        "Not enough space.".into(),
        format!(
            "This needs {} and the calculator has {} free. Nothing was copied.\n>Press OK, then {} or delete files from its storage.",
            mb(need),
            mb(free),
            if mine { "remove a file from the list" } else if pages { "untick an app or a subject of the notes" } else { "untick an app" }
        ),
        false,
    )
}

/// Mount, check space, copy, eject, power off. Runs on its own thread.
fn copy_job(drive: Drive, plan: Vec<(&'static str, &'static str)>, files: Vec<cudb::Item>, pages: Vec<bool>, eject_only: bool, mine: bool, tx: std::sync::mpsc::Sender<CopyMsg>) {
    let _hold = calclog::job(&calclog::STATE);
    let fail = |h: &str, b: String, eject_only: bool| {
        let _ = tx.send(CopyMsg::Failed(h.into(), b, eject_only));
    };
    if !eject_only {
        let root = match storage::mount(&drive) {
            Ok(r) => r,
            Err(e) => return fail("Couldn't open the calculator's storage.", format!("Nothing was copied.\n>Unplug it, plug it back in, choose USB Flash, and press Copy.\n~({e})"), false),
        };
        let mut progress = |n, t| {
            let _ = tx.send(CopyMsg::Progress(n, t));
        };
        match apps::install_with(&root, storage::free(&root), &plan, &files, &pages, &mut progress) {
            Ok(did) => {
                if did.mine > 0 || !files.is_empty() {
                    let _ = tx.send(CopyMsg::MyFiles(did.mine));
                }
                if pages.contains(&true) {
                    let _ = tx.send(CopyMsg::Notes(did.notes, did.kept));
                }
            }
            Err(apps::Fail::NoSpace { need, free }) => {
                let _ = tx.send(no_space(need, free, mine, pages.contains(&true)));
                return;
            }
            Err(apps::Fail::Damaged(e)) => return fail("This download is damaged.", format!("One of the files inside it isn't right.\n>Download the installer again.\n~({e})"), false),
            Err(apps::Fail::Refused(e)) => return fail("Your files can't be added.", format!("{e}. Nothing was copied.\n>Press OK, then remove some from the list."), false),
            Err(apps::Fail::Io(e)) => {
                return fail("Copy failed.", format!("Some of it may be on the calculator already; the calculator still works.\n>Unplug the cable, plug it back in, choose USB Flash, and press Copy.\n~({e})"), false);
            }
        }
        calclog::empty_if_sent(&calclog::STATE, &root);
    }
    let _ = tx.send(CopyMsg::Ejecting);
    if let Err(e) = storage::eject(&drive) {
        return fail(
            "Couldn't eject.",
            format!("Everything is copied.\n>Close any window showing the calculator's files, then press Eject. Keep the cable in until then.\n~({e})"),
            true,
        );
    }
    let _ = tx.send(CopyMsg::Done);
}

// ------------------------------------------------------------------ drawing

fn white() -> Hsla {
    gpui::white()
}




impl Installer {
    fn screen(&self) -> (String, String, Option<f32>) {
        if let Some((h, b)) = &self.error {
            return (h.clone(), b.clone(), None);
        }
        let none = None;
        match self.step {
            Step::Connect => self.home_words(),
            Step::More => ("Games and more.".into(), "What else this app does with your calculator.".into(), None),
            Step::Plus => self.plus_words(),
            Step::Restore | Step::Storage | Step::Rescue => self.page_words(),
            Step::Confirm => (
                "This erases the whole calculator.".into(),
                "For a model 875 on 02.00 or 02.20 that starts but says File System ERROR.\nEvery file on it is deleted, and Casio's own OS of the same version is written. That can't be undone.".into(),
                None,
            ),
            Step::Files => self.files_screen(),
            Step::Ready => self.ready_screen(),
            Step::PutBack => self.back_screen(),
            Step::Flash if self.rescuing => ("Sending the rescue.".into(), "This writes nothing to the calculator.".into(), Some(0.0)),
            Step::Flash => {
                let was = match (&self.version, &self.model) {
                    (Some(v), Some(m)) => format!("\n~Model {m}, with {v} until now."),
                    (Some(v), None) => format!("\n~The calculator has {v}."),
                    _ => String::new(),
                };
                if !self.writing {
                    return ("Getting ready.".into(), format!("Reading the calculator, and checking the OS that goes on it.{was}"), Some(0.0));
                }
                let os = self.kit.map_or("02.20", |k| k.os_label());
                let (h, b) = match self.action {
                    Action::Recover875 if self.wiping => ("Clearing the storage.", "It takes about 8 minutes in all.\n!Don't touch the calculator, the cable or this computer until it's done.".to_string()),
                    Action::Recover875 => ("Restoring stock OS.", format!("Your calculator gets Casio's own OS {os} back.\n!This is the part that must not be cut off: don't touch the calculator, the cable or this computer.")),
                    _ if self.wiping => ("Clearing the storage.", "The storage is made another size, and that empties it. The OS comes right after.".to_string()),
                    Action::Jailbreak if self.big_image => ("Writing the OS.", format!("Your calculator gets OS {os} with the add-in menu and 15 MB of storage.")),
                    Action::Jailbreak => ("Writing the OS.", format!("Your calculator gets OS {os} with the add-in menu.")),
                    Action::Restore => ("Restoring stock OS.", format!("Your calculator gets Casio's own OS {os} back.")),
                };
                (h.into(), format!("{b}{was}"), Some(self.progress))
            }
            Step::Apps => {
                if self.copying {
                    return ("Copying.".into(), "The files go on the calculator, and each is checked.".into(), Some(self.progress));
                }
                match (&self.drive, self.apps_only) {
                    (None, false) => (
                        "The OS is on. Now the add-in menu.".into(),
                        format!(
                            "Wait until the calculator has restarted. Then unplug the cable, plug it back in, and press OK for USB Flash.\nThe add-in menu (HOME, then TOOLS) only works after this step copies it.\n~SETTINGS, System, Version still reads {}: that's right, this doesn't change it.",
                            self.kit.map_or("02.20", |k| k.os_label())
                        ),
                        none,
                    ),
                    (None, true) => (
                        "Games and apps.".into(),
                        "Pick the ones you want. Then plug in the calculator and press OK for USB Flash.".into(),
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
                        "Games and apps.".into(),
                        "Pick the ones you want. Nothing else on the calculator changes.".into(),
                        none,
                    ),
                }
            }
            Step::MyFiles => self.myfiles_screen(),
            Step::Done if self.mine_mode => (
                "Your files are on the calculator.".into(),
                match self.files_copied {
                    0 => "They were all there already, so nothing was copied.\nUnplug the cable, then open CG100+ > Database > My files.".into(),
                    n => format!(
                        "{} copied and checked.\nUnplug the cable. Press HOME, then TOOLS, and open CG100+: they are in Database > My files.",
                        if n == 1 { "1 file".to_string() } else { format!("{n} files") }
                    ),
                },
                none,
            ),
            Step::Done if self.plus_done.is_some() => self.plus_done_words(),
            Step::Done if self.action == Action::Recover875 => (
                "Casio's OS is back.".into(),
                "The calculator checked both parts: the storage is empty and Casio's own OS is written.\nUnplug the cable. If the screen stays blank, press RESTART on the back. If it asks to initialise, choose Initialize All.\n~Add-ins won't run until you get CG100+ again.".into(),
                none,
            ),
            Step::Done if self.action == Action::Restore => (
                "Stock OS restored.".into(),
                format!(
                    "Unplug the cable. {RESTORE_NOTE}\n~SETTINGS, System, Version should show {}.{}",
                    self.kit.map_or("02.xx", |k| k.os_label()),
                    self.kept_line()
                ),
                none,
            ),
            Step::Done if self.apps_only => (
                "Done.".into(),
                format!("Unplug the cable.\nOn the calculator press HOME, then TOOLS, and pick an app.{}{}{MINE_LINE}", self.files_line(), self.pages_line()),
                none,
            ),
            Step::Done => (
                "Done.".into(),
                format!(
                    "Unplug the cable.\nOn the calculator press HOME, then TOOLS, to open the add-in menu.{}{}{}{}\n~SETTINGS, System, Version still reads {}: this doesn't change it.{MINE_LINE}",
                    self.storage_line(),
                    self.files_line(),
                    self.pages_line(),
                    self.kept_line(),
                    self.kit.map_or("02.20", |k| k.os_label())
                ),
                none,
            ),
        }
    }
}

/// "5 files, 2.1 MB"
/// What keeps Copy from being pressed, as far as the searched list's line has to say it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Wait {
    No,
    Reading,
    /// More than the calculator has room for.
    Full,
}

/// The line under a searched list. `mine` of `all` files to copy shown, `copied` of them new to the calculator; `calc` of
/// `there` files already on it shown.
pub(crate) fn shown_line(mine: usize, all: usize, copied: usize, calc: usize, there: usize, wait: Wait) -> String {
    let mut s = match (all, copied) {
        (0, _) => String::new(),
        _ if wait == Wait::Reading => format!("{mine} of {all} shown. The files are still being read."),
        _ if wait == Wait::Full => format!("{mine} of {all} shown. The space is counted for all of them."),
        (_, 0) => format!("{mine} of {all} shown."),
        _ if copied == all => format!("{mine} of {all} shown, {} will be copied.", if all == 1 { "it".into() } else { format!("all {all}") }),
        _ => format!("{mine} of {all} shown. {copied} will be copied, shown or not."),
    };
    if there > 0 {
        let more = format!("{calc} of {there} on the calculator shown.");
        s = if s.is_empty() { more } else { format!("{s} {more}") };
    }
    s
}

fn count_mb(count: usize, bytes: u64) -> String {
    format!("{count} file{}, {}", if count == 1 { "" } else { "s" }, kb(bytes))
}

/// The steps around a write that changes the storage layout.
impl Installer {
    fn files_screen(&self) -> (String, String, Option<f32>) {
        if self.copying {
            return (
                "Copying your files off.".into(),
                "Each file is read twice to be sure it's right. Nothing on the calculator changes.".into(),
                Some(self.progress),
            );
        }
        let size = |l: Layout| if l == Layout::Big { "15 MB" } else { "4.7 MB" };
        let (Some(_), Some(l)) = (&self.drive, &self.look) else {
            if self.drive.is_some() {
                let b = self.look_err.as_ref().map_or("Reading the calculator's storage.".to_string(), |e| {
                    format!("The calculator's storage can't be read. Nothing was written.\nUnplug the cable, plug it back in, and press OK for USB Flash.\n~({e})")
                });
                return ("Reading the calculator.".into(), b, None);
            }
            let why = if self.asked_files && self.want() == Layout::Big {
                "\nThe new OS makes the storage 15 MB, and that clears it: your files are copied to this computer first, and put back after. Nothing has been written yet.\n!You plug the calculator in 3 times; it takes about 15 to 20 minutes, so put in fresh batteries first.".to_string()
            } else if self.asked_files {
                format!("\nThis write makes the calculator's storage {}, and that clears it: your files are copied to this computer first, and put back after. Nothing has been written yet.", size(self.want()))
            } else {
                "\nYour files are copied to this computer first.".into()
            };
            let how = if self.usb == Usb::None { "Plug in the calculator and" } else { "Unplug the cable, plug it back in, and" };
            return ("First, your files.".into(), format!("{how} press OK for USB Flash.{why}"), None);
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
                    "They take {}, and after this write the storage holds {}. Nothing was written.\nDelete or move some files and plug the calculator back in{}",
                    mb(used),
                    mb(holds),
                    if self.action == Action::Jailbreak && !self.storage_on { ", or go Back, then Storage size, to keep 15 MB." } else { "." }
                ),
                None,
            );
        }
        let keep = if self.action == Action::Jailbreak && !self.storage_on && l.layout() == Layout::Big {
            "\n~To keep 15 MB, go Back, then Storage size."
        } else {
            ""
        };
        (
            "Copy your files off.".into(),
            format!(
                "{n}. The write clears the calculator's storage and makes it {}; then they're put back.{keep}\n~They go to a new folder in {}.",
                size(self.want()),
                files::place().display()
            ),
            None,
        )
    }

    fn ready_screen(&self) -> (String, String, Option<f32>) {
        let (h, files, mins) = match &self.saved {
            Some(s) => (
                "Files saved. Now the OS.",
                format!("\n~{} in {}.", count_mb(s.count(), s.list.iter().map(|e| e.size).sum()), s.folder.display()),
                "about 8 minutes",
            ),
            None if self.flow => ("Now the OS.", String::new(), "3 to 8 minutes"),
            // Blanking the storage as well (it held no files to save) is the longer write.
            None if self.asked_files => ("Ready.", String::new(), "about 8 minutes"),
            None => ("Ready.", String::new(), "about 3 minutes"),
        };
        if self.usb == Usb::Update {
            (
                "Ready to write the OS.".into(),
                format!("Press {}. It takes {mins}.{BATTERIES}{files}", self.go_label()),
                None,
            )
        } else {
            (h.into(), format!("Unplug the cable and plug it back in. When the calculator asks, press down, then OK, for OS Update.{files}"), None)
        }
    }

    fn back_screen(&self) -> (String, String, Option<f32>) {
        if self.copying {
            return ("Putting your files back.".into(), "Each file is checked after it's copied.".into(), Some(self.progress));
        }
        let Some(s) = &self.saved else { return ("Done.".into(), String::new(), None) };
        let n = count_mb(s.count(), s.list.iter().map(|e| e.size).sum());
        match (&self.drive, &self.look, &self.look_err) {
            (None, ..) => (
                "The OS is on. Next, your files.".into(),
                format!(
                    "The calculator restarts and says \"one moment please\" for about 20 seconds. Wait until that's gone.\nThen unplug the cable, plug it back in, and press OK for USB Flash.\n~Your files are safe in {}.",
                    s.folder.display()
                ),
                None,
            ),
            (_, None, Some(e)) => (
                "Reading the calculator.".into(),
                format!("The calculator's storage can't be read.\nUnplug the cable, plug it back in, and press OK for USB Flash.\n~Your files are safe in {}. ({e})", place(&s.folder)),
                None,
            ),
            (_, None, None) => ("Reading the calculator.".into(), "This takes a few seconds.".into(), None),
            (_, Some(l), _) => {
                ("Put your files back.".into(), format!("{n}. The storage is {} now.\n~From {}.", mb(l.total), s.folder.display()), None)
            }
        }
    }

    /// On the Done screen: what the storage is now, when it's worth saying.
    fn storage_line(&self) -> String {
        match (self.kit, self.big_image) {
            (Some(_), true) => " The storage is 15 MB now.".into(),
            // Not on 02.20 before this write, so it got the normal jailbreak. It is on 02.20 now.
            (Some(Kit::M876 | Kit::M875Os220), false) if self.storage_on => "\nThe storage stayed 4.7 MB this time, because the calculator wasn't on OS 02.20 yet. Now it is: Storage size on the first screen makes it 15 MB.".into(),
            _ => String::new(),
        }
    }

    /// On the Done screen: the backup is still there.
    fn kept_line(&self) -> String {
        self.kept.as_ref().map_or(String::new(), |k| {
            format!("\n~Your files are back on it. The copy in {} isn't needed any more; delete it when you like.", place(k))
        })
    }

}

impl Installer {
    /// The games and apps to tick.
    fn picker(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let blocked = self.blocked();
        let rows: Vec<Btn> = APPS.iter().enumerate().map(|(i, a)| {
            let on = blocked.is_none() && self.apps[i];
            let installed = self.look.as_ref().is_some_and(|l| l.installed(i));
            let size = if installed { "On calculator".to_string() } else { kb(apps::app_bytes(i)) };
            let (tick, icon) = (self.tick_box(on, false).mt(px(6.)), self.app_icon(i));
            self.list_row(i, SharedString::from(a.key), cx)
                .py(px(8.))
                .when(blocked.is_none(), |d| {
                    d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.tick_app(i);
                        cx.notify();
                    }))
                })
                .when(blocked.is_some(), |d| d.opacity(0.35).cursor_default())
                .child(tick)
                .children(icon)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(8.))
                                .line_height(px(21.))
                                .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(a.label))
                                .when(a.beta, |d| d.child(div().text_size(px(13.)).text_color(rgb(GREY)).child("Beta")))
                                .child(div().flex_1())
                                .child(div().flex_none().text_size(px(13.)).text_color(rgb(GREY)).child(size)),
                        )
                        .child(small(a.desc))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_x(px(6.))
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(rgb(GREY))
                                .child(div().min_w_0().child(a.credit))
                                .when(!a.page.is_empty(), |d| d.child(page_link(SharedString::from(format!("{}-page", a.key)), "Original project", a.page))),
                        ),
                )
        }).collect();
        let pages = self.pages_rows(cx);
        self.panel_box().child(self.list("apps-list").gap(px(4.)).children(rows).children(pages))
    }

    /// Notes for eActivity, under it in the list: one tick for all, and once it is on one for each subject.
    fn pages_rows(&mut self, cx: &mut Context<Self>) -> Vec<Btn> {
        let units = &notes::pack().units;
        let blocked = self.blocked().is_some();
        let on = if blocked || self.pages.is_empty() { notes::none() } else { self.pages.clone() };
        let there: Vec<bool> = (0..units.len()).map(|i| self.look.as_ref().is_some_and(|l| notes::installed(&l.notes, i))).collect();
        let any = on.contains(&true);
        let size = |t: String| div().flex_none().text_size(px(13.)).text_color(rgb(GREY)).child(t);
        let sum = |f: &dyn Fn(usize) -> bool| units.iter().enumerate().filter(|(i, _)| f(*i)).map(|(_, u)| u.room).sum::<u64>();
        let all = if there.iter().all(|t| *t) { "On calculator".to_string() } else { kb(sum(&|i| !any || on[i])) };
        let (tick, icon) = (self.tick_box(any, false).mt(px(6.)), self.app_icon(apps::eactivity()));
        let count: usize = units.iter().map(|u| u.pages).sum();
        let head = self
            .list_row(APPS.len(), SharedString::from("notes"), cx)
            .py(px(8.))
            .when(!blocked, |d| {
                d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.tick_pages(None);
                    cx.notify();
                }))
            })
            .when(blocked, |d| d.opacity(0.35).cursor_default())
            .child(tick)
            .children(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .line_height(px(21.))
                            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Notes for eActivity"))
                            .child(div().text_size(px(13.)).text_color(rgb(GREY)).child("Beta"))
                            .child(div().flex_1())
                            .child(size(all)),
                    )
                    .child(small(format!("CG100+'s notes as {count} pages you can change (.g4e). Brings eActivity. Pages you changed stay.")))
                    .child(div().text_size(px(12.)).line_height(px(17.)).text_color(rgb(GREY)).child("Each page takes at least 4 KB, so this needs a lot of room. The copy takes a while.")),
            );
        let mut out = vec![head];
        for (i, u) in units.iter().enumerate().filter(|_| any) {
            let tick = self.tick_box(on[i], false);
            out.push(
                self.list_row(APPS.len() + 1 + i, SharedString::from(format!("notes-{}", u.id)), cx)
                    .py(px(4.))
                    .ml(px(34.))
                    .items_center()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.tick_pages(Some(i));
                        cx.notify();
                    }))
                    .child(tick)
                    .child(div().flex_1().min_w_0().text_size(px(14.)).child(u.title.clone()))
                    .child(size(if there[i] { "On calculator".into() } else { format!("{} pages, {}", u.pages, kb(u.room)) })),
            );
        }
        out
    }

}

impl Installer {
    /// One line on space for the apps and My files together (or why the apps are off). (text, a warning)
    fn space_line(&self) -> (String, bool) {
        let plan = self.plan();
        let files = self.files_need();
        let pages = self.picked_pages();
        let some = pages.contains(&true);
        match (self.blocked(), &self.look) {
            (Some(why), _) => (why.to_string(), false),
            (None, _) if self.drive.is_none() && self.mine_mode => (String::new(), false),
            (None, _) if self.drive.is_none() => (format!("Picked: {}.", mb(plan.iter().map(|p| crate::payload::size(p.0)).sum::<u64>() + files + notes::need(&Default::default(), &pages))), false),
            (None, None) => match &self.look_err {
                Some(e) => (format!("Couldn't read the calculator's storage: {e}"), true),
                None => ("Reading the calculator's storage.".into(), false),
            },
            (None, Some(l)) if self.mine_mode && files == 0 && !self.files_ready().is_empty() => (format!("Already on the calculator. {} free.", mb(l.free)), false),
            (None, Some(l)) if self.mine_mode && files == 0 => (format!("{} free on the calculator.", mb(l.free)), false),
            (None, Some(_)) if plan.is_empty() && files == 0 && !some => ("Nothing picked.".into(), false),
            (None, Some(l)) => {
                let need = l.need(&plan) + files + self.pages_need();
                if need == 0 {
                    (format!("Already on the calculator. {} free.", mb(l.free)), false)
                } else if need <= l.free {
                    (format!("Needs {} of the {} free on the calculator.", kb(need), mb(l.free)), false)
                } else if self.mine_mode {
                    (format!("Needs {}, and the calculator has {} free. Remove a file from the list.", kb(need), mb(l.free)), true)
                } else if some {
                    (format!("Needs {}, and the calculator has {} free. Untick some subjects of the notes, or an app.", mb(need), mb(l.free)), true)
                } else if files > 0 {
                    (format!("Needs {}, and the calculator has {} free. Untick an app or remove a file.", mb(need), mb(l.free)), true)
                } else {
                    (format!("Needs {}, and the calculator has {} free. Untick an app.", mb(need), mb(l.free)), true)
                }
            }
        }
    }

    /// The My files panel (Add files, and the Apps step's Add files): a big drop area with Choose files, then one
    /// row per file (what it is on the calculator and its size, or why it can't go), then space.
    fn files_panel(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let fmt = self.files_fmt();
        let takes = if fmt == Format::Folder { myfiles::TAKES } else { cudb::TAKES };
        let empty = self.my_files.is_empty() && self.calc_files().is_empty();
        let drop = div()
            .id("drop")
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .px(px(16.))
            .map(|d| if empty { d.flex_1() } else { d.h(px(150.)).flex_none() })
            .rounded(px(10.))
            .border_1()
            .border_dashed()
            .border_color(rgb(0x7a7a7a))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.border_color(rgb(RED)).bg(rgb(0x1a0402)))
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Drop files here"))
            .child(small(format!("{}.", capital(takes))).text_center())
            .child(button_outline("choose", "Choose files...").on_click(cx.listener(Self::choose_files)));
        // What can't be added comes first: the list is short and scrolls.
        let bad = |f: &MyFile| matches!(f.state, FileState::Bad(_));
        // (v200notefind: with something in the search box, only the files that have it; then the calculator's own)
        let looking = !self.find.typed.trim().is_empty();
        let line_of = |h: &Option<Hit>| match h {
            Some(Hit::Line(l)) if looking => Some(l.clone()),
            _ => None,
        };
        let under = |t: String, bad: bool| div().pr(px(34.)).text_size(px(13.)).line_height(px(18.)).text_color(if bad { rgb(RED) } else { rgb(GREY) }).child(t);
        let on_it: Vec<_> = self.calc_files().into_iter().zip(&self.find.calc).filter(|(_, h)| h.is_some()).map(|((n, kind), h)| {
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(10.))
                        .line_height(px(21.))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(15.)).child(n.to_string()))
                        .child(div().flex_none().text_size(px(13.)).text_color(rgb(GREY)).child("On calculator"))
                        .child(div().flex_none().w(px(24.))),
                )
                .child(under(format!("{kind}{}", line_of(h).map_or(String::new(), |l| format!(": {l}"))), false))
        }).collect();
        let (top, rest): (Vec<_>, Vec<_>) = self.my_files.iter().enumerate().filter(|(i, _)| self.find.mine.get(*i).is_none_or(|h| h.is_some())).partition(|(_, f)| bad(f));
        let none = looking && top.is_empty() && rest.is_empty() && on_it.is_empty();
        let find_open = self.find_shown();
        let find_box = find_open.then(|| self.find_box(cx));
        let rows: Vec<_> = top.into_iter().chain(rest).map(|(i, f)| {
            let (kind, title, size, note, bad) = match &f.state {
                FileState::Reading => ("Reading", f.name.clone(), String::new(), None, false),
                FileState::Ready(it) => {
                    let pages = (it.kind == cudb::Kind::Pdf).then(|| format!("{} page{}", it.pages, if it.pages == 1 { "" } else { "s" }));
                    let note = match (pages, &it.note) {
                        (Some(p), Some(n)) => Some(format!("{p}, {n}")),
                        (Some(p), None) => Some(p),
                        (None, n) => n.clone(),
                    };
                    let shown = if it.name.is_empty() { it.title.clone() } else { it.name.clone() };
                    let size = if self.on_calc(it) { "On calculator".to_string() } else { kb(it.data.len() as u64) };
                    (it.kind.label(), shown, size, note, false)
                }
                FileState::Bad(e) => ("Can't add", f.name.clone(), String::new(), Some(e.clone()), true),
            };
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(10.))
                        .line_height(px(21.))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().flex_none().text_size(px(13.)).text_color(rgb(GREY)).child(size))
                        .child(
                            word(SharedString::from(format!("rm-{i}")), "×")
                                .w(px(24.))
                                .text_size(px(17.))
                                .text_center()
                                .text_color(rgb(look::SOFT))
                                .hover(|s| s.text_color(white()))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if i < this.my_files.len() && !this.copying {
                                        this.my_files.remove(i);
                                        log::line("my files: removed one");
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(under(match self.find.mine.get(i).and_then(line_of).or(note) {
                    Some(n) => format!("{kind}: {n}"),
                    None => kind.to_string(),
                }, bad))
        }).collect();
        self.panel_box()
            .child(drop)
            .children(find_box.map(|b| b.flex_none()))
            .when(!empty, |d| {
                d.child(
                    self.list("files-list").gap(px(10.)).children(rows).children(on_it).when(none, |d| d.child(small("No file has this. PDFs and pictures are found by their name only."))),
                )
            })
    }

    /// Beside the files: how many, the space they take, and what happens to them.
    fn files_notes(&self) -> Vec<gpui::Div> {
        let looking = !self.find.typed.trim().is_empty();
        let ready = self.files_ready();
        let total: u64 = ready.iter().map(|i| i.data.len() as u64).sum();
        let summary = if looking {
            self.found_line()
        } else if self.my_files.is_empty() {
            String::new()
        } else if self.files_reading() {
            "Reading the files. Copy waits until they're done.".to_string()
        } else {
            format!("{}, ready to copy.", count_mb(ready.len(), total))
        };
        // A CG100+ from before 1.0.3 on the calculator reads only \CUDB\: the files are converted for it.
        let old = (self.files_fmt() == Format::Cudb && self.look.is_some())
            .then(|| "This calculator's CG100+ is older than 1.0.3, so the files are converted for it. Press Back, then Update, to have them copied as they are.");
        let (line, warn) = self.space_line();
        let foot = if self.files_fmt() == Format::Folder {
            "Nothing is uploaded. Files go on as they are; only PDFs and pictures it can't read, or far bigger than its screen, are redrawn here."
        } else {
            "Nothing is uploaded. Text goes as it is; pictures and PDF pages are redrawn for the calculator's screen, which zooms in on them."
        };
        let line = (!line.is_empty()).then(|| small(line).when(warn, |d| d.text_color(rgb(RED))));
        let msg = self.files_msg.clone().map(|m| small(m).text_color(rgb(RED)));
        self.fetched_line().into_iter().chain(msg).chain((!summary.is_empty()).then(|| small(summary))).chain(line).chain(old.map(small)).chain([small(foot).text_color(rgb(GREY))]).collect()
    }

    /// v110files: "2 tables saved on the calculator copied to ...", with Open folder; None when none came.
    fn fetched_line(&self) -> Option<gpui::Div> {
        let folder = self.fetch_folder.clone()?;
        let line = fromcalc::line(&fromcalc::Fetched { copied: self.fetched.clone(), folder: folder.clone(), ..Default::default() })?;
        Some(small(line).child(div().flex().child(link("fetched", "Open folder").on_click(move |_, _, _| log::open_folder(&folder)))))
    }


    /// Add files' headline and line: plug in with USB Flash, then drop or choose.
    fn myfiles_screen(&self) -> (String, String, Option<f32>) {
        if self.copying {
            return ("Copying.".into(), "Your files go in CG100+'s My files.".into(), Some(self.progress));
        }
        let meanwhile = " You can pick the files meanwhile.";
        let body = match (&self.drive, &self.usb) {
            (Some(_), _) => "Drop them here or press Choose files. They go in CG100+'s My files.".to_string(),
            (None, Usb::Update) => format!("The calculator is in OS Update mode. Unplug the cable, plug it back in, and press OK for USB Flash.{meanwhile}"),
            (None, Usb::Link) => format!("{TO_FLASH}{meanwhile}"),
            (None, Usb::Storage) => "Opening the calculator's storage.".to_string(),
            (None, _) => format!("Plug in the calculator and press OK for USB Flash.{meanwhile}"),
        };
        ("Add files.".into(), body, None)
    }

}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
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
            open::web(url, cx);
        })
}

impl Installer {
    /// The steps of what is under way, for the line at the top.
    fn steps(&self) -> &'static [(Step, &'static str)] {
        // A write with the files around it, from the moment that's known.
        let around = self.saved.is_some() || self.kept.is_some() || matches!(self.step, Step::Files | Step::Ready);
        if matches!(self.step, Step::Connect | Step::More | Step::Restore | Step::Storage | Step::Rescue) || self.apps_only || self.mine_mode {
            return &[];
        }
        // Choosing the parts comes before the steps, not at the CG100+ one.
        if self.step == Step::Plus && !self.flow_written {
            return &[];
        }
        if self.action == Action::Recover875 {
            return &[(Step::Confirm, "Confirm"), (Step::Flash, "Restore"), (Step::Done, "Done")];
        }
        if self.flow && around {
            &[(Step::Files, "Save files"), (Step::Flash, "Write the OS"), (Step::PutBack, "Files back"), (Step::Plus, "CG100+"), (Step::Done, "Done")]
        } else if self.flow {
            &[(Step::Flash, "Write the OS"), (Step::Plus, "CG100+"), (Step::Done, "Done")]
        } else if self.step == Step::Plus || self.plus_done.is_some() {
            &[]
        } else if around && self.action == Action::Restore {
            &[(Step::Files, "Save files"), (Step::Flash, "Restore"), (Step::PutBack, "Files back"), (Step::Done, "Done")]
        } else if around {
            &[(Step::Files, "Save files"), (Step::Flash, "Write the OS"), (Step::PutBack, "Files back"), (Step::Apps, "Menu"), (Step::Done, "Done")]
        } else if self.action == Action::Restore {
            &[(Step::Flash, "Restore"), (Step::Done, "Done")]
        } else {
            &[(Step::Flash, "Write the OS"), (Step::Apps, "Menu"), (Step::Done, "Done")]
        }
    }

    /// The list on the right, on the pages that have one instead of the calculator.
    fn panel(&mut self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if let Some((_, b)) = self.error.clone().filter(|_| self.more) {
            return Some(self.details(&b));
        }
        if self.error.is_some() || self.copying || self.getting.is_some() {
            return None;
        }
        match self.step {
            Step::More => Some(self.more_view(cx)),
            // After an OS write the cable comes first, and the list once the calculator is there.
            Step::Apps if self.apps_only || self.drive.is_some() => Some(self.picker(cx)),
            Step::MyFiles => Some(self.files_panel(cx)),
            Step::Plus if !self.go => Some(self.ticks_view(cx)),
            Step::Storage => Some(self.sizes_view(cx)),
            Step::Confirm => Some(self.confirm_panel()),
            _ => None,
        }
    }

    /// Erase and restore: what to know first, and the word to type.
    fn confirm_panel(&self) -> gpui::Div {
        let line = |s: &'static str| div().flex().gap(px(8.)).child(div().flex_none().child("•")).child(div().flex_1().min_w_0().child(s));
        self.panel_box()
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(px(16.))
            .line_height(px(23.))
            .child(line("Put fresh batteries in the calculator, and plug the computer into its charger."))
            .child(line("It takes about 8 minutes. Don't unplug or restart the calculator before it's done: cut off while the OS is being written, it may not start again."))
            .child(line("Quit other CASIO programs, and turn off fxASPIDriver2 in the Mac's System Settings if it's there."))
            .child(line("If the calculator shows OS ERROR instead, stop: this can't restore it."))
            .child(div().pt(px(8.)).font_weight(FontWeight::SEMIBOLD).child(if self.usb == Usb::Update {
                "To go on, type ERASE:"
            } else {
                "Choose OS Update on the calculator. Then type ERASE:"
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

    /// Small lines under the words.
    fn notes(&self, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        if self.error.is_some() || self.copying || self.flashing || self.getting.is_some() {
            return vec![];
        }
        match self.step {
            Step::Connect => self.home_notes(cx),
            Step::Done => self.note_875().filter(|_| self.plus_done.is_some()).into_iter().chain([self.discord_line(cx)]).collect(),
            Step::More => self.address(cx).into_iter().collect(),
            Step::Plus if !self.go => self.ticks_notes(),
            Step::Plus => self.note_875().into_iter().collect(),
            Step::MyFiles => self.files_notes(),
            Step::Restore | Step::Storage | Step::Rescue | Step::Confirm => self.admin_note().into_iter().collect(),
            Step::Apps if self.apps_only || self.drive.is_some() => {
                let (line, warn) = self.space_line();
                let nomenu = self.apps_only && self.look.as_ref().is_some_and(|l| l.menu == Menu::Missing);
                let mut v = vec![small(line).when(warn, |d| d.text_color(rgb(RED)))];
                if nomenu {
                    v.push(small("There's no add-in menu on this calculator, so these won't open yet. Get CG100+ puts it on; for the menu alone, choose OS Update and press Add-in menu only.").text_color(rgb(RED)));
                }
                v.extend(self.maybe_875().filter(|_| self.apps_only));
                v.push(small("Beta: built for the CG100, not yet played on one.").text_color(rgb(GREY)));
                v.push(small("Built with gint and the fxSDK by Lephenixnoir.").text_color(rgb(GREY)));
                v
            }
            _ => vec![],
        }
    }

    /// The buttons of this screen. The red one is always the first, in the same place.
    fn acts(&self, cx: &mut Context<Self>) -> Acts {
        const FLASH: &str = "Waiting for USB Flash";
        const UPDATE: &str = "Waiting for OS Update";
        let back = |cx: &mut Context<Self>| button_outline("back", "Back").on_click(cx.listener(Self::reset));
        let over = |cx: &mut Context<Self>| button_outline("back", "Start over").on_click(cx.listener(Self::reset));
        if self.error.is_some() {
            // After a rescue the next step is the write itself.
            let retry = self.cut_off || !matches!(self.fail, Some(Why::OsError) | Some(Why::Refused));
            let rescue = matches!(self.fail, Some(Why::OsError)) || (self.rescuing && !self.cut_off);
            return match self.step {
                _ if self.fetch_failed => self.fetch_acts(cx),
                Step::Plus if self.eject_only => Acts::main(button("eject", "Eject").on_click(cx.listener(Self::eject_plus))),
                Step::Plus => Acts::main(button("ok", "OK").on_click(cx.listener(Self::home_again))),
                // Cut off: go on at once, while the flasher may still be running. Nothing written: ask again.
                Step::Flash if self.action == Action::Recover875 && !self.cut_off && !self.rescuing => {
                    let a = if !retry {
                        Acts::default()
                    } else if self.usb == Usb::Update {
                        Acts::main(button("again", Action::Recover875.label()).on_click(cx.listener(Self::ask_recover)))
                    } else {
                        Acts::wait(UPDATE)
                    };
                    a.with(over(cx))
                }
                Step::Flash if rescue && !self.cut_off => {
                    let a = if self.usb == Usb::Update { Acts::main(button("rescue", "Rescue").on_click(cx.listener(Self::start_rescue))) } else { Acts::wait("Waiting for the calculator") };
                    a.with(over(cx))
                }
                Step::Flash if retry && self.usb == Usb::Update => Acts::main(button("flash", self.go_label()).on_click(cx.listener(Self::start_flash))),
                Step::Flash if self.cut_off => Acts::wait("Waiting for the calculator"),
                Step::Flash => Acts::main(button("back", "Start over").on_click(cx.listener(Self::reset))),
                Step::Apps | Step::MyFiles if self.eject_only => Acts::main(button("eject", "Eject").on_click(cx.listener(Self::start_copy))),
                // Back to the same step, where the button is (after a space refusal the picks need changing).
                Step::Files | Step::PutBack | Step::Apps | Step::MyFiles => Acts::main(button("ok", "OK").on_click(cx.listener(Self::dismiss))),
                _ => Acts::default(),
            };
        }
        match self.step {
            Step::Confirm if self.asks_admin() => self.admin_acts(cx).with(back(cx)),
            Step::Confirm if self.usb != Usb::Update => Acts::wait(UPDATE).with(back(cx)),
            Step::Confirm => {
                let b = button("erase", Action::Recover875.label());
                Acts::main(if self.can_erase() { b.on_click(cx.listener(Self::start_recover)) } else { dim(b) }).with(back(cx))
            }
            Step::Connect => self.home_acts(cx),
            Step::More => Acts::default().with(back(cx)),
            Step::Plus => self.plus_acts(cx),
            Step::Restore | Step::Storage | Step::Rescue => self.page_acts(cx).with(back(cx)),
            Step::Apps | Step::MyFiles => {
                let copy = button("copy", "Copy");
                let a = if self.can_copy() {
                    Acts::main(copy.on_click(cx.listener(Self::start_copy)))
                } else if self.drive.is_none() {
                    Acts::wait(FLASH)
                } else {
                    Acts::main(dim(copy))
                };
                a.maybe(self.apps_only || self.step == Step::MyFiles, || back(cx))
                    .maybe(self.step == Step::Apps && self.apps_only && self.usb == Usb::Update && self.allowed, || button_outline("menu-only", "Add-in menu only").on_click(cx.listener(Self::start_jailbreak)))
            }
            Step::Files | Step::Ready => {
                let a = if self.step == Step::Ready {
                    if self.usb == Usb::Update { Acts::main(button("flash", self.go_label()).on_click(cx.listener(Self::start_flash))) } else { Acts::wait(UPDATE) }
                } else if self.drive.is_none() {
                    Acts::wait(FLASH)
                } else {
                    let same = self.look.as_ref().is_some_and(|l| l.layout() == self.want());
                    let b = button("save", if same { "Next" } else { "Copy files off" });
                    Acts::main(if self.look.as_ref().is_some_and(|l| same || self.fits(l).is_ok()) { b.on_click(cx.listener(Self::start_save)) } else { dim(b) })
                };
                a.maybe(self.can_back(), || back(cx))
            }
            Step::PutBack if self.drive.is_none() => Acts::wait(FLASH),
            Step::PutBack => {
                let b = button("putback", "Put files back");
                Acts::main(if self.look.is_some() { b.on_click(cx.listener(Self::start_back)) } else { dim(b) })
            }
            // Every Done but Restore's offers Add files (My files' own: Add more).
            Step::Done => {
                let quit = Acts::main(button("quit", "Quit").on_click(cx.listener(Self::quit)));
                if matches!(self.action, Action::Restore | Action::Recover875) && !self.mine_mode && !self.apps_only {
                    return quit;
                }
                quit.with(button_outline("addfiles", if self.mine_mode { "Add more" } else { "Add files" }).on_click(cx.listener(Self::start_myfiles)))
            }
            Step::Flash => Acts::default(),
        }
    }

    /// What the calculator looks like now, or has to.
    fn shot(&self) -> Shot {
        let cable = if self.usb == Usb::None { Cable::Enter } else { Cable::Replug };
        let (flash, update) = (Shot::Front("flash", cable), Shot::Front("update", cable));
        if self.error.is_some() {
            let stopped = matches!(self.step, Step::Files | Step::PutBack | Step::Apps | Step::MyFiles | Step::Plus);
            return match self.fail {
                _ if self.fetch_failed && self.usb == Usb::Storage => Shot::Front("mass", Cable::In),
                _ if self.fetch_failed => flash,
                _ if self.eject_only => Shot::Front("mass", Cable::In),
                _ if stopped => flash,
                Some(Why::OsError) => Shot::Back,
                Some(Why::WrongMode | Why::Before | Why::WipeCut) => update,
                _ => Shot::Hold,
            };
        }
        if self.flashing || self.copying {
            return Shot::Hold;
        }
        let here = match self.usb {
            Usb::Update => Shot::Front("receive", Cable::In),
            _ => Shot::Front("mass", Cable::In),
        };
        match self.step {
            _ if self.getting.is_some() => here,
            Step::Connect => match self.usb {
                Usb::Link => Shot::Front("open", Cable::In),
                Usb::Storage if self.look.is_some() || self.look_err.is_none() => here,
                Usb::Update => here,
                _ => flash,
            },
            Step::Ready | Step::Restore if self.usb == Usb::Update => here,
            Step::Ready | Step::Restore => update,
            Step::Rescue => Shot::Hold,
            Step::Done if matches!(self.action, Action::Restore | Action::Recover875) && !self.mine_mode && !self.apps_only => Shot::Front("stock", Cable::Out),
            Step::Done => Shot::Front("list", Cable::Out),
            _ if self.drive.is_some() && self.look_err.is_none() => here,
            _ => flash,
        }
    }

    /// Beside a list there is room for the calculator's display alone, when the cable is what's next.
    fn peek(&self) -> Option<&'static str> {
        match self.step {
            _ if self.error.is_some() || self.drive.is_some() => None,
            Step::Apps | Step::MyFiles => Some("flash"),
            Step::Storage if self.usb != Usb::Update => Some("update"),
            Step::Confirm if self.usb != Usb::Update => Some("update"),
            _ => None,
        }
    }
}

impl Render for Installer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "fake-drive")]
        hands::new_frame();
        if self.step == Step::MyFiles && self.error.is_none() && !self.copying {
            self.refind();
            let open = self.find_shown();
            if open && !self.find.open {
                w.focus(&self.find_keys);
            }
            self.find.open = open;
        } else {
            self.find.open = false;
        }
        let takes_drop = self.step == Step::MyFiles && self.error.is_none() && !self.copying && self.blocked().is_none();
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
            .on_any_mouse_down(cx.listener(|_, _, _, cx| {
                look::keys(false);
                cx.notify();
            }))
            .font_family(self.font.clone())
            .bg(rgb(0x000000))
            .text_color(white())
            .child(self.page(w, cx))
    }
}

/// `casio-unlocked discord`: what the Discord button does, without a window (Wine can't draw this one).
#[cfg(windows)]
pub fn discord() -> i32 {
    open::win_web(DISCORD);
    0
}

pub fn run() {
    Application::new().run(|cx: &mut App| {
        look::ask_motion();
        // It opens with room for the calculator; a small display gets a small window.
        let area = cx.primary_display().map_or(size(px(1280.), px(800.)), |d| d.bounds().size);
        // (lower only where the button would be off the display: 1920 x 1080 at 200 %)
        let least = size(px(720.), px(640.).min(area.height - px(90.)).max(px(450.)));
        let fit = size(px(960.).min(area.width - px(40.)), px(760.).min(area.height - px(90.)));
        let bounds = Bounds::centered(None, size(fit.width.max(least.width), fit.height.max(least.height)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(least),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Casio Unlocked".into()),
                        ..Default::default()
                    }),
                    is_resizable: true,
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
            look::keyboard(v.clone(), cx);
            window.on_window_should_close(cx, move |_, cx| {
                v.upgrade().is_none_or(|v| {
                    let s = v.read(cx);
                    !(s.flashing || s.copying || s.self_updating())
                })
            });
        });
        #[cfg(feature = "fake-drive")]
        hands::start(window.into(), cx);
        cx.on_window_closed(|cx| {
            log::line("window closed");
            log::send("closed", true);
            cx.quit()
        })
        .detach();
        cx.activate(true);
    });
}
