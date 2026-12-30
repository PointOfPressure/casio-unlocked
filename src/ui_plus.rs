//! The first screen, the CG100+ section and the small pages (DESIGN-v200inst.md). What the first screen is about comes from
//! cgplus::home; here are its words, its one red button, and what pressing it does. No part is known by name.

use super::*;
use crate::cgplus::{Home, OnCalc, PFile, Plan, Row, Ticks};
use crate::layout::{BIG_BYTES, STOCK_BYTES};

/// Room for the add-in menu's .bak and the record.
const SPARE: u64 = 64 << 10;

impl Installer {
    pub(super) fn home(&self) -> Home {
        cgplus::home(&self.usb, self.drive.is_some(), self.look.as_ref(), self.look_err.as_deref(), &self.list)
    }

    /// The button that starts the OS write, as its errors name it too.
    pub(super) fn go_label(&self) -> &'static str {
        match self.action {
            a @ (Action::Restore | Action::Recover875) => a.label(),
            Action::Jailbreak => "Write the OS",
        }
    }

    /// After the OS write (and the files): CG100+ goes on by itself, or the Apps step for the menu alone.
    pub(super) fn after_write(&mut self) -> Step {
        if self.flow {
            self.go = true;
            Step::Plus
        } else {
            Step::Apps
        }
    }

    /// Back to the first screen; the drive that is plugged in stays read.
    pub(super) fn to_start(&mut self) {
        // The files steps read the drive without CG100+ in it.
        if matches!(self.step, Step::Files | Step::PutBack) {
            (self.look, self.look_rx) = (None, None);
        }
        self.step = Step::Connect;
        self.apps_only = false;
        self.mine_mode = false;
        self.flow = false;
        self.flow_written = false;
        self.go = false;
        self.ticks_on = None;
        self.by_file = false;
        self.tell = false;
        self.fetch_failed = false;
        self.plus_done = None;
        self.action = Action::Jailbreak;
    }

    pub(super) fn home_again(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.eject_only = false;
        if self.flow_written {
            // The OS is on: only CG100+ is left, and its ticks may have to change.
            (self.step, self.go) = (Step::Plus, false);
        } else {
            self.to_start();
        }
        cx.notify();
    }

    // -------------------------------------------------------------- the ticks and the plan

    /// Is the storage CG100+ goes on the 15 MB one? Before an OS write: the one that write makes.
    fn on_big(&self) -> bool {
        match &self.look {
            Some(l) if !self.flow || self.flow_written => l.big,
            _ => self.storage_on,
        }
    }

    fn on_calc_now(&self) -> OnCalc {
        self.look.as_ref().map(|l| l.plus.clone()).unwrap_or_default()
    }

    /// Bytes free on it, as it will be when CG100+ goes on.
    fn room(&self) -> u64 {
        match &self.look {
            Some(l) if !self.flow || self.flow_written => l.free,
            l => {
                let all = if self.storage_on { BIG_BYTES } else { STOCK_BYTES } - SPARE;
                // The files that are on it now go back on after the write.
                all.saturating_sub(l.as_ref().map_or(0, |l| if l.total > 0 { l.total.saturating_sub(l.free) } else { 0 }))
            }
        }
    }

    /// The ticks before anyone touches them.
    fn first_ticks(&self) -> Ticks {
        let on = self.on_calc_now();
        cgplus::picks(&self.list, &on, self.on_big(), self.room() + cgplus::takes_now(&self.list, &on))
    }

    fn ticked(&self) -> Ticks {
        self.ticks_on.clone().unwrap_or_else(|| self.first_ticks())
    }

    /// Does the page's button tell CG100+ the subjects? When they are new to it. An update, or Python alone, leaves the
    /// list the person has on the calculator as it is.
    fn tells(&self) -> bool {
        self.tell || self.on_calc_now().fresh() || !self.list.same_subjects(&self.first_ticks(), &self.ticked())
    }

    fn plan_for(&self, t: &Ticks) -> Plan {
        let tell = self.tell || (self.step == Step::Plus && !self.go && self.tells());
        cgplus::plan(&self.list, t, &self.on_calc_now(), self.on_big(), tell)
    }

    fn plus_plan(&self) -> Plan {
        self.plan_for(&self.ticked())
    }

    /// Another list in the middle of it all: the answers stay.
    fn use_list(&mut self, l: List) {
        let old = std::mem::replace(&mut self.list, l);
        if let Some(t) = self.ticks_on.take() {
            self.ticks_on = Some(self.list.carry(&old, &t, self.first_ticks()));
        }
    }

    // -------------------------------------------------------------- one press, then by itself

    fn press_main(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let h = self.home();
        log::line(&format!("pressed the first screen's button: {h:?}, CG100+ {}", self.list.version));
        self.action = Action::Jailbreak;
        self.plus_done = None;
        self.flow = matches!(h, Home::First | Home::OsMode | Home::NeedsOs(_));
        self.flow_written = false;
        // Once: later the choice is behind "Your subjects", and an update keeps it.
        let ask = matches!(h, Home::First | Home::OsMode | Home::Add) && self.list.choices(self.on_big());
        if ask || cgplus::asks(&self.list, &self.on_calc_now(), self.on_big()) {
            self.step = Step::Plus;
            cx.notify();
            return;
        }
        // An OS write may clear the drive: what is ticked now is what goes back on.
        if self.flow {
            self.ticks_on = Some(self.ticked());
        }
        self.start_go(cx);
    }

    fn open_parts(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        log::line("pressed Your subjects");
        self.step = Step::Plus;
        cx.notify();
    }

    fn press_go(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let t = self.ticked();
        // Settled now: after an OS write the drive looks different.
        self.tell = self.tells();
        let on: Vec<String> = self.list.rows().iter().enumerate().filter(|(i, _)| t.on[*i]).map(|(i, r)| t.board[i].and_then(|b| r.boards.get(b)).map_or(r.id.clone(), |b| format!("{}={b}", r.id))).collect();
        log::line(&format!("pressed the CG100+ page's button: {} (tell {})", on.join(" "), self.tell));
        if t.files.is_some() {
            let take = self.list.wanted(&t, self.on_big());
            log::line(&format!("cg100+: file by file: {}", self.list.parts.iter().zip(take).filter(|p| p.1).map(|p| p.0.id.as_str()).collect::<Vec<_>>().join(" ")));
        }
        self.ticks_on = Some(t);
        self.start_go(cx);
    }

    /// Fetches what isn't on this computer yet, then goes on with the OS write or the copy.
    fn start_go(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.fetch_failed = false;
        let plan = self.plus_plan();
        // For a first install the loader too: nothing may be missing once the OS is written.
        let mut want: Vec<PFile> = plan.files();
        if self.flow && !want.iter().any(|f| f.sha256 == self.list.loader.sha256) {
            want.push(self.list.loader.clone());
        }
        let missing = cgplus::missing(&cgplus::cache_dir(), &want.iter().collect::<Vec<_>>()).len();
        if missing > 0 {
            log::line(&format!("cg100+: {missing} files to fetch"));
            self.getting = Some((0, want.iter().map(|f| f.size).sum()));
            self.got_rx = Some(cgplus::start_fetch(want));
        } else {
            self.have_files(cx);
        }
        cx.notify();
    }

    /// Everything is on this computer.
    fn have_files(&mut self, cx: &mut Context<Self>) {
        self.getting = None;
        if self.flow && !self.flow_written {
            match self.look.as_ref().filter(|_| self.usb == Usb::Storage && self.drive.is_some()).map(|l| l.layout()) {
                // The write leaves the files alone.
                Some(l) if l == self.want() => {
                    self.seen = Some(l);
                    self.step = Step::Ready;
                }
                None if self.usb == Usb::Update => self.write_os(cx),
                _ => self.enter_files(false),
            }
        } else {
            (self.step, self.go) = (Step::Plus, true);
        }
    }

    /// Runs every tick: the steps that need no press, once the drive they wait for is there.
    pub(super) fn carry_on(&mut self, cx: &mut Context<Self>) {
        if self.copying || self.flashing || self.getting.is_some() || self.error.is_some() || self.fetch_rx.is_some() || self.drive.is_none() {
            return;
        }
        let Some(l) = &self.look else { return };
        match self.step {
            Step::Files if self.flow => {
                if l.layout() == self.want() || self.fits(l).is_ok() {
                    self.save_files(cx);
                }
            }
            Step::PutBack if self.flow => self.put_back(cx),
            Step::Plus if self.go => {
                let plan = self.plus_plan();
                if plan.more > l.free as i64 {
                    log::line(&format!("cg100+: needs {} more, {} free: back to the ticks", plan.more, l.free));
                    self.go = false;
                } else if !cgplus::missing(&cgplus::cache_dir(), &plan.files().iter().collect::<Vec<_>>()).is_empty() {
                    self.start_go(cx);
                } else {
                    self.copy_plus(plan, cx);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    fn copy_plus(&mut self, plan: Plan, cx: &mut Context<Self>) {
        let Some(drive) = self.drive.clone() else { return };
        if self.is_875() {
            log::line("cg100+: onto a model 875 (experimental)");
        }
        log::line(&format!("cg100+ {}: {} files, {} to remove, {} B more", self.list.version, plan.want.len(), plan.remove.len(), plan.more));
        let (tx, rx) = channel();
        std::thread::spawn(move || plus_job(drive, Some(plan), tx));
        self.copy_rx = Some(rx);
        self.copying = true;
        self.progress = 0.0;
        cx.notify();
    }

    pub(super) fn eject_plus(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drive) = self.drive.clone() else { return };
        let (tx, rx) = channel();
        std::thread::spawn(move || plus_job(drive, None, tx));
        (self.copy_rx, self.copying, self.error, self.eject_only) = (Some(rx), true, None, false);
        cx.notify();
    }

    /// The list and the downloads.
    pub(super) fn poll_plus(&mut self, cx: &mut Context<Self>) {
        // A list that comes in later never changes what is under way.
        if self.step == Step::Connect && self.getting.is_none() && self.error.is_none() {
            match self.list_rx.as_ref().map(|rx| rx.try_recv()) {
                Some(Ok(r)) => {
                    match r {
                        Ok(l) => (self.list, self.net) = (cgplus::best(cgplus::built_in(), Some(l)), Net::Fresh),
                        Err(n) => self.net = n,
                    }
                    log::line(&format!("cg100+: {} it is ({:?})", self.list.version, self.net));
                    (self.ticks_on, self.list_rx) = (None, None);
                    cx.notify();
                }
                Some(Err(TryRecvError::Disconnected)) => (self.net, self.list_rx) = (Net::Offline, None),
                _ => {}
            }
        }
        while let Some(m) = self.got_rx.as_ref().map(|rx| rx.try_recv()) {
            match m {
                Ok(Got::Progress(n, t)) => self.getting = Some((n, t)),
                Ok(Got::Done) => {
                    self.got_rx = None;
                    self.have_files(cx);
                }
                Ok(Got::Failed) | Err(TryRecvError::Disconnected) => {
                    self.got_rx = None;
                    self.fetch_error();
                }
                Err(TryRecvError::Empty) => break,
            }
            cx.notify();
        }
    }

    fn fetch_error(&mut self) {
        self.getting = None;
        self.fetch_failed = true;
        let own = if self.own_helps() { format!(" Or put on {}, which is inside this app.", cgplus::built_in().version) } else { String::new() };
        let changed = if self.flow_written { "The new OS is on the calculator and works." } else { "Nothing has changed on the calculator." };
        self.error = Some((
            format!("Couldn't download CG100+ {}.", self.list.version),
            format!("{changed}\n>Check this computer's internet connection, then try again.{own}"),
        ));
    }

    pub(super) fn demo_no_net(&mut self) {
        self.fetch_error();
    }

    /// The CG100+ inside this app would be a step forward for this calculator.
    fn own_helps(&self) -> bool {
        let own = cgplus::built_in();
        let on = self.on_calc_now();
        own.version != self.list.version && (on.core.is_none() || on.version(&self.list).is_some_and(|v| update::newer(&own.version, &v)))
    }

    pub(super) fn fetch_acts(&self, cx: &mut Context<Self>) -> Acts {
        Acts::main(button("again", "Try again").on_click(cx.listener(|this, _, _, cx| this.start_go(cx))))
            .with(button_outline("back", "Back").on_click(cx.listener(|this, e, w, cx| {
                this.fetch_failed = false;
                this.home_again(e, w, cx)
            })))
            .maybe(self.own_helps(), || {
                button_outline("own", "Use the one in this app").on_click(cx.listener(|this, _, _, cx| {
                    this.use_list(cgplus::built_in());
                    log::line(&format!("cg100+: the app's own {} instead", this.list.version));
                    this.start_go(cx);
                }))
            })
    }


    // -------------------------------------------------------------- words

    /// While CG100+ is fetched: shown in place of whatever step started it.
    fn getting_words(&self) -> Option<(String, String, Option<f32>)> {
        let (n, t) = self.getting?;
        let after = if self.flow && !self.flow_written { "It's fetched first, so nothing is missing later. Nothing is written yet." } else { "It goes on the calculator next." };
        Some((format!("Downloading CG100+ {}.", self.list.version), after.into(), Some(n as f32 / t.max(1) as f32)))
    }

    pub(super) fn home_words(&self) -> (String, String, Option<f32>) {
        if let Some(w) = self.getting_words() {
            return w;
        }
        let v = &self.list.version;
        let storage = if self.storage_on { "CG100+, an add-in menu and 15 MB of storage" } else { "CG100+ and an add-in menu" };
        let (h, b): (String, String) = match self.home() {
            Home::Plug => (
                format!("Get CG100+ {v}."),
                "Exact answers with the working, your subjects, 3D graphs, Python and themes, on your calculator.\nPlug in the calculator. When it asks, press OK for USB Flash.\nAlready have CG100+? Plug in the same way to update it or change your subjects.".into(),
            ),
            Home::Strange(p) => (format!("The calculator is in a mode this app doesn't know ({p})."), "Unplug the cable, plug it back in, and press OK for USB Flash.".into()),
            Home::OsMode => (
                format!("Get CG100+ {v}."),
                format!("Your calculator gets {storage}. It takes about 20 minutes, most of it waiting.{BATTERIES}\nCG100+ already on it? Unplug the cable, plug it back in, and press OK for USB Flash: that only takes a minute."),
            ),
            Home::Open => ("CG100+ is open.".into(), format!("To update it or change your subjects: {}{}", TO_FLASH[..1].to_lowercase(), &TO_FLASH[1..])),
            Home::Reading => ("Reading the calculator.".into(), "This takes a few seconds.\n~If nothing happens, unplug the cable, plug it back in, and press OK for USB Flash.".into()),
            Home::CantRead(e) => ("The calculator's storage can't be read.".into(), format!("Unplug the cable, plug it back in, and press OK for USB Flash.\n~({e})")),
            Home::First => (
                format!("Get CG100+ {v}."),
                format!("Your calculator gets {storage}. Your files are saved first and put back after.\nIt takes about 20 minutes, most of it waiting.\n!Put in fresh batteries first."),
            ),
            Home::Add => (format!("Add CG100+ {v}."), "This calculator has the add-in menu but not CG100+. Adding it takes a minute, and nothing else changes.".into()),
            Home::Update(Some(on)) if on == *v => (format!("Another build of CG100+ {v}."), "Your calculator has the same version, but not the same build. Update puts this app's build on it; your settings and files stay.".into()),
            Home::Update(Some(on)) => (format!("CG100+ {v} is out."), format!("Your calculator has {on}. Updating takes a few minutes; your settings and files stay.")),
            Home::Update(None) => (format!("CG100+ {v} is out."), "Your calculator has a CG100+ this app doesn't know, maybe a test version. Update replaces it; your settings and files stay.".into()),
            Home::Current(on) if on == *v => (format!("CG100+ {on} is up to date."), self.net_words().unwrap_or("It's the newest there is.").into()),
            Home::Current(on) => (format!("CG100+ {on} is on your calculator."), format!("That's newer than the {v} this app knows about, so there's nothing to do.")),
            Home::Mend { cut: true } => ("The last update was cut off.".into(), "CG100+ may not start, or some of it may be missing. One press puts it right; your settings and files stay.".into()),
            Home::Mend { cut: false } => ("CG100+ on your calculator is damaged.".into(), "Some of its files are cut short or don't belong together. One press puts it right; your settings and files stay.".into()),
            Home::Partial => (format!("Some of CG100+ {v} is missing."), "One press puts the missing files back; your settings and files stay.".into()),
            Home::NeedsOs(why) => {
                let on = self.on_calc_now();
                let has = on.version(&self.list);
                // The write leaves the files alone when the storage keeps its size.
                let time = if self.look.as_ref().is_some_and(|l| l.layout() == self.want()) {
                    "It takes about 5 minutes, and your files stay."
                } else {
                    "It takes about 20 minutes. Your files are saved first and put back after."
                };
                let no = match (&on.core, &has) {
                    (Some(_), Some(h)) if h != v => format!("\n~Not now? CG100+ {h} keeps working as it is."),
                    (Some((_, true)), None) => "\n~Not now? Your CG100+ keeps working as it is.".into(),
                    _ => String::new(),
                };
                (
                    if on.core.is_none() { format!("Get CG100+ {v}.") } else if has.as_ref() == Some(v) { format!("CG100+ {v} needs a newer OS.") } else { format!("CG100+ {v} is out.") },
                    format!("{why} So the OS has to be written once more. {time}\n!Put in fresh batteries first.{no}"),
                )
            }
            Home::OldMenu => (
                "This calculator has an old add-in menu.".into(),
                "It's from the first kit for model 875, and CG100+ crashes under it.\n>Unplug the cable, plug it back in and choose OS Update: writing the OS once more brings the new menu, and then CG100+ can go on.".into(),
            ),
        };
        (h, b, None)
    }

    /// When the newest version isn't certain: why.
    fn net_words(&self) -> Option<&'static str> {
        match self.net {
            Net::Fresh => None,
            Net::Asking => Some("Checking for a newer one."),
            Net::Offline => Some("It's the newest this app knows about. It couldn't check for a newer one: no internet."),
            Net::NewerApp => Some("There's a newer CG100+, but it needs a newer Casio Unlocked."),
        }
    }

    fn home_label(&self) -> Option<&'static str> {
        match self.home() {
            Home::First | Home::OsMode => Some("Get CG100+"),
            Home::Add => Some("Add CG100+"),
            Home::NeedsOs(_) if self.on_calc_now().core.is_none() => Some("Get CG100+"),
            Home::Update(_) | Home::NeedsOs(_) => Some("Update"),
            Home::Mend { .. } => Some("Repair"),
            Home::Partial => Some("Put them back"),
            _ => None,
        }
    }

    pub(super) fn home_acts(&self, cx: &mut Context<Self>) -> Acts {
        let h = self.home();
        let free = !self.self_updating();
        let more = |cx: &mut Context<Self>| button_outline("more", "Games and more").on_click(cx.listener(|this, _, _, cx| this.open_page(Step::More, cx)));
        if self.asks_admin() {
            return self.admin_acts(cx).maybe(free, || more(cx));
        }
        let main = self.home_label().map(|t| if free { button("main", t).on_click(cx.listener(Self::press_main)) } else { dim(button("main", t)) });
        let wait = match h {
            Home::Plug => Some("Waiting for the calculator"),
            Home::Reading => Some("One moment"),
            Home::Open | Home::Strange(_) | Home::CantRead(_) => Some("Waiting for USB Flash"),
            _ => None,
        };
        // A later CG100+ than this app knows: changing its subjects from here would put an older one back.
        let later = matches!(&h, Home::Current(on) if *on != self.list.version);
        let has = matches!(h, Home::Update(_) | Home::Current(_) | Home::Partial) && !later;
        Acts { main, wait, more: vec![] }
            .maybe(has && self.list.choices(self.on_big()), || button_outline("parts", "Your subjects").on_click(cx.listener(Self::open_parts)))
            .maybe(matches!(h, Home::Current(_)), || button_outline("mine", "Add files").on_click(cx.listener(Self::start_myfiles)))
            .maybe(free, || more(cx))
    }

    /// Under the first screen's words: what's new, and whether it is the newest.
    pub(super) fn home_notes(&self, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        let h = self.home();
        let news = matches!(h, Home::Update(_) | Home::NeedsOs(_)) && !self.list.news.is_empty();
        let net = self.net_words().filter(|_| !matches!(self.net, Net::Asking) && matches!(h, Home::Plug | Home::First | Home::OsMode | Home::Add | Home::Update(_) | Home::NeedsOs(_)));
        let news = news.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(small(format!("New in {} ({})", self.list.version, cgplus::nice_date(&self.list.date))).text_color(white()).font_weight(FontWeight::SEMIBOLD))
                .children(self.list.news.iter().map(|n| small(n.clone())))
        });
        // In USB Flash mode an 875 with the menu can't be told from an 876 that lacks CG100+.
        let model = matches!(h, Home::Add | Home::NeedsOs(_)).then(|| self.maybe_875()).flatten();
        self.admin_note().into_iter().chain(news).chain(model).chain(net.map(|t| small(t.replace("It's the newest", &format!("{} is the newest CG100+", self.list.version))))).chain(self.fetched_line()).chain(self.self_up_line(cx)).collect()
    }

    /// The older screen, as the OS step said it; or, after a restart of the app, the last calculator that was met.
    pub(super) fn is_875(&self) -> bool {
        self.kit.map_or(!self.on_big() && cgplus::last_is_875(&cgplus::cache_dir()), |k| k.is_875())
    }

    /// Said while CG100+ goes onto a model 875, and when it is on.
    pub(super) fn note_875(&self) -> Option<gpui::Div> {
        self.is_875().then(|| {
            small(format!("Model 875: CG100+ is experimental on it. It runs, but expect bugs, and tell us about them on Discord. {}If the screen stays dark after ON, hold DEL and press ON: Casio's HOME opens.", if self.big_image || self.on_big() { "" } else { "The storage stays 4.7 MB. " }))
                .text_color(white())
        })
    }

    /// Said where CG100+ or games are offered and this may be a model 875.
    pub(super) fn maybe_875(&self) -> Option<gpui::Div> {
        self.look.as_ref().filter(|l| l.menu == Menu::Ok && !l.big && l.plus.core.is_none())?;
        Some(small("A model 875 (the older screen; SETTINGS, System, Version says 02.00.0202 or ends in 2202)? CG100+ is experimental on it: expect bugs.").text_color(white()))
    }

    /// A page of its own, from the first screen or from More.
    fn open_page(&mut self, s: Step, cx: &mut Context<Self>) {
        self.from_more = self.step == Step::More;
        self.step = s;
        cx.notify();
    }


    /// The rest of what the app does.
    pub(super) fn more_view(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let what: [(&'static str, &'static str, &'static str); 8] = [
            ("q-plus", "CG100+", "Exact answers, working and your subjects. Get it, update it or change your subjects."),
            ("q-games", "Games and apps", "DOOM, a Game Boy emulator, eActivity with all the notes, and more."),
            ("q-files", "Add files", "Your notes, tables, pictures and PDFs, to read in CG100+."),
            ("q-size", "Storage size", "15 MB instead of the 4.7 MB the calculator came with, or back."),
            ("q-restore", "Restore stock OS", "Puts Casio's own OS back. Your files stay."),
            ("q-rescue", "Rescue", "For a calculator that only shows OS ERROR."),
            ("q-erase", "Erase and restore", "Only for a model 875 that says File System ERROR. Deletes every file on it and puts Casio's own OS back."),
            ("q-discord", "Discord", "Help, questions, ideas and new versions. Opens in your browser."),
        ];
        let rows: Vec<Btn> = what
            .into_iter()
            .enumerate()
            .filter(|(_, (id, ..))| CAN_RECOVER || *id != "q-erase")
            .map(|(i, (id, name, line))| {
                let go = self.chevron();
                self.list_row(i, id, cx)
                    .items_center()
                    .py(px(13.))
                    .child(div().flex_1().min_w_0().child(div().text_size(px(18.)).line_height(px(25.)).font_weight(FontWeight::SEMIBOLD).child(name)).child(small(line)))
                    .child(go)
                    .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| match i {
                        0 => {
                            this.to_start();
                            cx.notify();
                        }
                        1 => {
                            this.start_add_apps(e, w, cx);
                            this.from_more = true;
                        }
                        2 => {
                            this.start_myfiles(e, w, cx);
                            this.from_more = true;
                        }
                        3 => this.open_page(Step::Storage, cx),
                        4 => this.open_page(Step::Restore, cx),
                        5 => this.open_page(Step::Rescue, cx),
                        6 => this.ask_recover(e, w, cx),
                        _ => this.ask_discord(cx),
                    }))
            })
            .collect();
        self.panel_box().child(self.list("more-list").gap(px(4.)).children(rows))
    }


    // -------------------------------------------------------------- the CG100+ page

    pub(super) fn plus_words(&self) -> (String, String, Option<f32>) {
        if let Some(w) = self.getting_words() {
            return w;
        }
        let v = &self.list.version;
        if self.copying {
            return (format!("Putting CG100+ {v} on the calculator."), "The files are copied, then read back from the calculator to be sure.".into(), Some(self.progress));
        }
        if self.go {
            return match (&self.drive, &self.look_err) {
                (Some(_), Some(e)) => ("The calculator's storage can't be read.".into(), format!("Unplug the cable, plug it back in, and press OK for USB Flash.\n~({e})"), None),
                (Some(_), None) => ("Reading the calculator.".into(), "This takes a few seconds. Keep the cable in.".into(), None),
                (None, _) if self.flow_written && self.kept.is_none() => (
                    "The OS is on. Next, CG100+.".into(),
                    "Wait until the calculator has restarted. Then unplug the cable, plug it back in, and press OK for USB Flash.\nCG100+ goes on by itself.".into(),
                    None,
                ),
                (None, _) => ("Next, CG100+.".into(), "Unplug the cable, plug it back in, and press OK for USB Flash.\nCG100+ goes on by itself.".into(), None),
            };
        }
        if self.by_file {
            return ("Choose the files.".into(), "Each one adds something to CG100+. What needs a file that isn't there is grey on the calculator.\nA tick also ticks the files it needs.".into(), None);
        }
        let rows = self.list.rows();
        let new: Vec<&str> = cgplus::new_rows(&self.list, &self.on_calc_now(), self.on_big()).iter().map(|i| rows[*i].title.as_str()).collect();
        let body = if new.is_empty() {
            "Tick your subjects: CG100+ shows you these.\nYou can change this later, and your own files and settings always stay.".into()
        } else {
            format!("New in {v}: {}. Tick it if you want it; everything else stays as you have it.", and(&new))
        };
        ("What do you study?".into(), body, None)
    }

    /// The subjects, one under the other; then what is no subject.
    pub(super) fn ticks_view(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        if self.by_file {
            return self.files_view(cx);
        }
        let big = self.on_big();
        let t = self.ticked();
        let new = cgplus::new_rows(&self.list, &self.on_calc_now(), big);
        let rows = self.list.rows();
        let left = self.left_with(&t);
        let offered = |subject: bool| (0..rows.len()).filter(|i| rows[*i].subject == subject && self.list.row_offered(&rows[*i], big)).collect::<Vec<_>>();
        let (subjects, rest) = (offered(true), offered(false));
        let first = rest.first().copied();
        let tiles: Vec<Btn> = subjects
            .into_iter()
            .chain(rest)
            .enumerate()
            .map(|(at, i)| {
                let mut with = t.clone();
                self.list.set_row(&mut with, i, true, big);
                // Said on the tile before anyone ticks it, unless nothing fits anyway.
                let full = !t.on[i] && left >= 0 && self.left_with(&with) < 0;
                self.tile(at + 1, i, &rows[i], &t, full, new.contains(&i), cx).when(first == Some(i), |d| d.mt(px(18.)))
            })
            .collect();
        let go = self.chevron();
        let files = self
            .list_row(0, "by-file", cx)
            .items_center()
            .mb(px(10.))
            .child(div().flex_1().min_w_0().child(div().text_size(px(17.)).line_height(px(24.)).font_weight(FontWeight::SEMIBOLD).child("Choose file by file")).child(small("Every .CGP file of this version, each with its own tick.").text_color(rgb(GREY))))
            .child(go)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                log::line("pressed Choose file by file");
                // It starts with everything ticked, unless they chose by file before.
                let mut t = this.ticked();
                if t.files.is_none() {
                    this.list.set_all(&mut t, true, this.on_big());
                }
                (this.by_file, this.ticks_on) = (true, Some(t));
                cx.notify();
            }));
        self.panel_box().child(self.list("subjects").gap(px(2.)).child(files).children(tiles))
    }

    /// Every file of this version, with a tick of its own.
    fn files_view(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let (big, t, on) = (self.on_big(), self.ticked(), self.on_calc_now());
        let (take, locked, left) = (self.list.wanted(&t, big), self.list.locked(), self.left_with(&t));
        let all = |id: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>| {
            word(id, label).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let mut t = this.ticked();
                this.list.set_all(&mut t, on, this.on_big());
                this.ticks_on = Some(t);
                cx.notify();
            }))
        };
        let top = div().flex().flex_none().gap(px(8.)).pb(px(8.)).child(all("all-files", "Tick all", true, cx)).child(all("no-files", "Untick all", false, cx));
        let parts = self.list.parts.clone();
        let offered: Vec<usize> = (0..parts.len()).filter(|k| self.list.offered(*k, big)).collect();
        let rows: Vec<Btn> = offered
            .into_iter()
            .enumerate()
            .map(|(at, k)| {
                let (p, files) = (&parts[k], self.list.files_of(k, big));
                let name = files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
                let there = files.iter().any(|f| on.size(&f.name).is_some() || cgplus::other_name(&f.name).is_some_and(|o| on.size(&o).is_some()));
                let mut with = t.clone();
                self.list.set_file(&mut with, k, true, big);
                let size = if !take[k] && left >= 0 && self.left_with(&with) < 0 { "No room".into() } else { kb(self.list.part_bytes(k, big)) };
                let needs: Vec<&str> = p.needs.iter().filter_map(|n| parts.iter().find(|q| q.id == *n)).flat_map(|q| &q.files).map(|f| f.name.as_str()).collect();
                let note = if locked[k] {
                    Some(small("Always copied: CG100+ needs it.").text_color(rgb(GREY)))
                } else if there && !take[k] {
                    Some(small("On the calculator now. It will be taken off.").text_color(rgb(RED)))
                } else {
                    (!needs.is_empty()).then(|| small(format!("Needs {}", and(&needs))).text_color(rgb(GREY)))
                };
                let tick = self.tick_box(take[k], false).mt(px(2.)).when(locked[k], |d| d.opacity(0.45));
                self.list_row(at, SharedString::from(format!("file-{}", p.id)), cx)
                    .py(px(7.))
                    .when(!locked[k], |d| {
                        d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let (mut t, big) = (this.ticked(), this.on_big());
                            let now = this.list.wanted(&t, big)[k];
                            this.list.set_file(&mut t, k, !now, big);
                            this.ticks_on = Some(t);
                            cx.notify();
                        }))
                    })
                    .child(tick)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(8.))
                                    .line_height(px(24.))
                                    .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(p.title.clone()))
                                    .child(div().text_size(px(13.)).text_color(rgb(GREY)).child(name))
                                    .child(div().flex_1())
                                    .child(div().flex_none().text_size(px(13.)).text_color(rgb(GREY)).child(size)),
                            )
                            .when(!p.about.is_empty(), |d| d.child(small(p.about.clone())))
                            .children(note),
                    )
            })
            .collect();
        let eact = small(format!("eActivity has a file of its own, {}. It comes with eActivity, in Games and apps.", crate::payload::EACT_PART)).text_color(rgb(GREY)).pt(px(10.));
        self.panel_box().child(top).child(self.list("files").gap(px(2.)).children(rows).child(eact))
    }

    /// Under the page's words: what goes, what it takes and leaves, or what stands in the way.
    pub(super) fn ticks_notes(&self) -> Vec<gpui::Div> {
        let (line, warn) = self.room_line();
        self.going_line().map(small).into_iter().chain([small(line).when(warn, |d| d.text_color(rgb(RED)))]).chain(self.note_875()).collect()
    }


    fn tile(&mut self, at: usize, i: usize, r: &Row, t: &Ticks, full: bool, new: bool, cx: &mut Context<Self>) -> Btn {
        let on = t.on[i];
        let size = match self.list.row_bytes(r, self.on_big()) {
            _ if full => "No room".into(),
            0 => String::new(),
            n => kb(n),
        };
        // "A-level Maths" says its level already; "New" takes its place.
        let level = (!new && !r.level.is_empty() && !r.title.contains(&r.level)).then(|| r.level.clone());
        let boards = match r.boards.as_slice() {
            [] => None,
            [b] => Some(small(format!("Made for {}", board_name(b))).text_color(rgb(GREY))),
            many => Some(div().pt(px(5.)).flex().flex_wrap().gap(px(6.)).children(many.iter().enumerate().map(|(k, b)| {
                let lit = on && t.board[i] == Some(k);
                let chip = word(SharedString::from(format!("board-{}-{b}", r.id)), board_name(b));
                // (white on the lit one's white wouldn't show)
                let chip = if lit { look::focus_in(chip, rgb(RED).into()) } else { chip };
                chip
                    .px(px(8.))
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .border_color(if lit { white() } else { rgb(0x6e6e6e).into() })
                    .when(lit, |d| d.bg(white()).text_color(rgb(0x000000)).font_weight(FontWeight::SEMIBOLD))
                    .when(!lit, |d| d.hover(|d| d.bg(rgb(0x2c2c2c))))
                    // A board is an answer too: it ticks its subject.
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let mut t = this.ticked();
                        this.list.set_row(&mut t, i, true, this.on_big());
                        t.board[i] = Some(k);
                        this.ticks_on = Some(t);
                        cx.notify();
                    }))
            }))),
        };
        let tick = self.tick_box(on, false).mt(px(2.));
        self.list_row(at, SharedString::from(format!("row-{}", r.id)), cx)
            .py(px(8.))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let mut t = this.ticked();
                let on = !t.on[i];
                this.list.set_row(&mut t, i, on, this.on_big());
                this.ticks_on = Some(t);
                cx.notify();
            }))
            .child(tick)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .line_height(px(24.))
                            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(r.title.clone()))
                            .children(level.map(|l| div().text_size(px(14.)).text_color(rgb(GREY)).child(l)))
                            .when(new, |d| d.child(div().text_size(px(14.)).text_color(rgb(RED)).child("New")))
                            .child(div().flex_1())
                            .child(div().flex_none().text_size(px(13.)).text_color(rgb(GREY)).child(size)),
                    )
                    .children(boards),
            )
    }


    /// Bytes free on the calculator with these ticks. Negative: they don't fit.
    fn left_with(&self, t: &Ticks) -> i64 {
        self.room() as i64 - self.plan_for(t).more
    }

    /// Before anything goes: what the button takes off the calculator.
    fn going_line(&self) -> Option<String> {
        let (was, t, on) = (self.first_ticks(), self.ticked(), self.on_calc_now());
        let gone = self.plan_for(&t).remove;
        let big = self.on_big();
        // File by file, the rows say which; here is how many.
        if self.by_file || t.files.is_some() {
            let take = self.list.wanted(&t, big);
            let n = (0..take.len()).filter(|k| !take[*k] && self.list.files_of(*k, big).iter().any(|f| gone.contains(&f.name) || cgplus::other_name(&f.name).is_some_and(|o| gone.contains(&o)))).count();
            return (n > 0).then(|| format!("{n} file{} will be taken off the calculator. Your settings and files stay.", if n == 1 { "" } else { "s" }));
        }
        let off: Vec<String> = self
            .list
            .rows()
            .into_iter()
            .enumerate()
            .filter(|(i, r)| was.on[*i] && !t.on[*i] && r.parts.iter().any(|p| self.list.files_of(*p, big).iter().any(|f| gone.contains(&f.name) || cgplus::other_name(&f.name).is_some_and(|o| gone.contains(&o)))))
            .map(|(_, r)| r.title)
            .collect();
        (on.core.is_some() && !off.is_empty()).then(|| format!("{} will be taken off the calculator. Your settings and files stay.", and(&off.iter().map(String::as_str).collect::<Vec<_>>())))
    }

    /// (what it takes and what is left on the calculator, or what stands in the way; it can't go on like this)
    fn room_line(&self) -> (String, bool) {
        let t = self.ticked();
        let rows = self.list.rows();
        let subjects = || rows.iter().enumerate().filter(|(_, r)| r.subject);
        if t.files.is_none() && subjects().next().is_some() && !subjects().any(|(i, _)| t.on[i]) {
            return ("Tick at least one subject.".into(), true);
        }
        if self.tells() {
            if let Some((_, r)) = subjects().find(|(i, r)| t.on[*i] && r.boards.len() > 1 && t.board[*i].is_none()) {
                let back = if self.by_file { "Go back and pick" } else { "Pick" };
                return (format!("{back} your exam board for {}: this app can't see which one the calculator has.", r.title), true);
            }
        }
        let left = self.left_with(&t);
        // Before a first install the size of the files on it isn't known in OS Update mode.
        let about = if self.flow && !self.flow_written && self.look.is_none() { "about " } else { "" };
        if left < 0 {
            (format!("This needs {} more than the calculator has free. Untick something, or delete files from its storage.", kb(-left as u64)), true)
        } else {
            (format!("CG100+ takes {} and leaves {about}{} free on the calculator.", mb(self.list.takes(&t, self.on_big())), mb(left as u64)), false)
        }
    }

    pub(super) fn plus_acts(&self, cx: &mut Context<Self>) -> Acts {
        if self.go {
            return if self.drive.is_none() || self.look_err.is_some() { Acts::wait("Waiting for USB Flash") } else { Acts::default() };
        }
        let installed = !self.flow && self.on_calc_now().core.is_some();
        let same = self.on_calc_now().version(&self.list).as_ref() == Some(&self.list.version);
        let b = button("go", match (self.flow && !self.flow_written, installed, same) {
            (true, ..) => "Get CG100+",
            (_, true, true) => "Save changes",
            (_, true, false) => "Update",
            _ => "Add CG100+",
        });
        let can = !self.room_line().1 && (!installed || cgplus::changes(&self.plus_plan(), &self.on_calc_now()) || !cgplus::new_rows(&self.list, &self.on_calc_now(), self.on_big()).is_empty());
        Acts::main(if can { b.on_click(cx.listener(Self::press_go)) } else { dim(b) })
            .maybe(!self.flow_written, || button_outline("back", "Back").on_click(cx.listener(Self::reset)))
            .maybe(installed, || button_outline("mine", "Add files").on_click(cx.listener(Self::start_myfiles)))
    }


    pub(super) fn plus_done_words(&self) -> (String, String, Option<f32>) {
        let v = self.plus_done.as_deref().unwrap_or_default();
        (
            format!("CG100+ {v} is on your calculator."),
            format!("Unplug the cable.\nOn the calculator press HOME, then TOOLS, and open CG100+.{}{}", if self.flow_written { self.storage_line() } else { String::new() }, self.kept_line()),
            None,
        )
    }

    // -------------------------------------------------------------- the small pages

    pub(super) fn page_words(&self) -> (String, String, Option<f32>) {
        let mode = if self.usb == Usb::Update { "" } else { "\nUnplug the cable and plug it back in. When the calculator asks, press down, then OK, for OS Update." };
        match self.step {
            Step::Restore => ("Restore stock OS.".into(), format!("Puts Casio's own OS back. {RESTORE_NOTE}\nIt takes about 3 minutes, longer when the storage goes back to 4.7 MB.{BATTERIES}{mode}"), None),
            Step::Storage => (
                "Storage size.".into(),
                format!("Get CG100+ uses the size picked here.\nTo change a calculator that already has CG100+, press Change now: its files are saved, the OS is written, and the files go back.{BATTERIES}{mode}"),
                None,
            ),
            _ => (
                "Rescue.".into(),
                format!("For a calculator that shows OS ERROR. It has no working OS then, and Rescue may bring it back.\nThat isn't proven: it has worked on one model 876 with our test tool, not yet from this app, and never on a model 875. It writes nothing to the calculator.{}", if self.usb == Usb::Update { "" } else { "\nPlug the calculator in while it shows OS ERROR." }),
                None,
            ),
        }
    }


    pub(super) fn sizes_view(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let rows: Vec<Btn> = [
            ("size-big", true, "15 MB", "Room for CG100+, games and your own files. For OS 02.20; any other keeps 4.7 MB."),
            ("size-small", false, "4.7 MB", "What the calculator came with."),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (id, big, name, what))| {
            let tick = self.tick_box(self.storage_on == big, true).mt(px(3.));
            self.list_row(i, id, cx)
                .py(px(13.))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_storage(big, cx)))
                .child(tick)
                .child(div().flex_1().min_w_0().child(div().text_size(px(20.)).line_height(px(26.)).font_weight(FontWeight::SEMIBOLD).child(name)).child(small(what)))
        })
        .collect();
        self.panel_box().child(self.list("sizes").gap(px(4.)).children(rows))
    }


    pub(super) fn page_acts(&self, cx: &mut Context<Self>) -> Acts {
        if self.asks_admin() {
            return self.admin_acts(cx);
        }
        if self.usb != Usb::Update {
            return Acts::wait(if self.step == Step::Rescue { "Waiting for the calculator" } else { "Waiting for OS Update" });
        }
        Acts::main(match self.step {
            Step::Restore => button("restore", Action::Restore.label()).on_click(cx.listener(Self::start_restore)),
            Step::Storage => button("size", "Change now").on_click(cx.listener(Self::start_jailbreak)),
            _ => button("rescue", "Rescue").on_click(cx.listener(Self::start_rescue)),
        })
    }


    // -------------------------------------------------------------- demo states

    pub(super) fn demo_plus(&mut self, d: &str) {
        if d.starts_with("plus-files") {
            self.list = cgplus::built_in();
        }
        let core = |l: &List| l.parts[0].files[0].clone();
        let drive = || Some(Drive { dev: "/dev/sdx1".into(), disk: "/dev/sdx".into(), size: 15_000_000 });
        let look = |plus: OnCalc, big: bool, free: u64| Look {
            free,
            menu: if plus.loader.is_some() { Menu::Ok } else { Menu::Missing },
            have: vec![],
            menu_is: None,
            total: if big { BIG_BYTES } else { STOCK_BYTES },
            files: vec![],
            big,
            old_loader: false,
            fmt: Format::Folder,
            myfiles: vec![],
            plus,
            notes: Default::default(),
        };
        let own = Some(self.list.loader.sha256.clone());
        let stock = look(OnCalc::default(), false, STOCK_BYTES - 40_960);
        let old = {
            let k = self.list.known.iter().find(|k| k.1 == "1.0.2").expect("1.0.2 is known").0.clone();
            look(OnCalc { core: Some((k, true)), loader: own.clone(), files: vec![("CGOS.g3a".into(), 5_035_240)], ..Default::default() }, true, 8_900_000)
        };
        // 2.0.0 with A-level Maths (Edexcel), Biology and Physics, without Geometry and Financial.
        let rows = self.list.rows();
        let row = |id: &str| rows.iter().position(|r| r.id == id).expect("a row of the demo list");
        let none = || Ticks { on: vec![false; rows.len()], board: rows.iter().map(|_| Some(0)).collect(), files: None };
        let mut some = none();
        for id in ["maths", "biology", "physics", "cgpython"] {
            some.on[row(id)] = true;
        }
        some.board[row("maths")] = Some(1);
        let full = {
            let p = cgplus::plan(&self.list, &some, &OnCalc { loader: own.clone(), ..Default::default() }, true, true);
            look(
                OnCalc { core: Some((core(&self.list).sha256, true)), record: Some(p.record), loader: own.clone(), files: p.want.iter().map(|f| (f.name.clone(), f.size)).collect(), ..Default::default() },
                true,
                10_300_000,
            )
        };
        let all = Ticks { on: vec![true; rows.len()], ..none() };
        let mut plug = |l: Look| {
            self.usb = Usb::Storage;
            self.drive = drive();
            self.look = Some(l);
        };
        match d {
            "plus-plug" | "plus-offline" => self.usb = Usb::None,
            "plus-osmode" => self.usb = Usb::Update,
            "plus-open" => self.usb = Usb::Link,
            "plus-reading" => self.usb = Usb::Storage,
            "plus-first" | "plus-first-parts" | "plus-first-some" | "plus-first-none" | "plus-first-getting" | "plus-first-nonet" => plug(stock),
            "plus-small" | "plus-small-full" => {
                let mut l = stock;
                l.free = 3_900_000;
                plug(l);
                self.storage_on = false;
            }
            "plus-update" | "plus-updating" | "plus-update-parts" | "plus-getting" | "plus-nonet" => plug(old),
            "plus-current" | "plus-current-offline" | "plus-parts" | "plus-parts-off" | "plus-parts-full" | "plus-files" | "plus-files-off" => plug(full),
            // Put on by hand: files, no record.
            "plus-hand" | "plus-hand-more" => {
                let mut l = full;
                l.plus.record = None;
                l.plus.parts = l.plus.files.iter().filter(|f| f.0.ends_with(".CGP")).map(|f| (f.0.clone(), String::new(), true)).collect();
                plug(l);
            }
            // A later version with a subject this calculator has never been offered.
            "plus-new" => {
                let mut l = full;
                let r = l.plus.record.as_mut().expect("a record");
                r.subjects.retain(|s| s.0 != "computing");
                l.plus.core = Some(("ab".repeat(32), true));
                r.core = "ab".repeat(32);
                self.list.version = "2.1.0".into();
                plug(l);
            }
            "plus-add" | "plus-add-parts" => plug(look(OnCalc { loader: own, ..Default::default() }, true, 14_600_000)),
            "plus-mend" => {
                let mut l = full;
                l.plus.record.as_mut().expect("a record").writing = true;
                plug(l);
            }
            "plus-needsos" => {
                plug(old);
                let h = self.look.as_ref().and_then(|l| l.plus.loader.clone()).unwrap_or_default();
                self.list.os = Some(cgplus::OsNeed { why: "It needs the add-in menu's newer start code, which is part of the OS.".into(), small: false, loaders: vec![h] });
            }
            _ => {}
        }
        match d {
            "plus-offline" | "plus-current-offline" => self.net = Net::Offline,
            "plus-first-parts" | "plus-small" => (self.flow, self.step) = (true, Step::Plus),
            "plus-first-some" => {
                let mut t = some.clone();
                t.on[row("further")] = true;
                t.board[row("further")] = Some(3);
                (self.flow, self.step, self.ticks_on) = (true, Step::Plus, Some(t));
            }
            "plus-first-none" => (self.flow, self.step, self.ticks_on) = (true, Step::Plus, Some(none())),
            "plus-small-full" => (self.flow, self.step, self.ticks_on) = (true, Step::Plus, Some(all)),
            "plus-parts-off" => {
                let mut t = some.clone();
                t.on[row("physics")] = false;
                t.on[row("cgpython")] = false;
                t.on[row("chemistry")] = true;
                (self.step, self.ticks_on) = (Step::Plus, Some(t));
            }
            "plus-files" | "plus-files-off" => {
                let mut t = some.clone();
                self.list.set_all(&mut t, true, true);
                if d == "plus-files-off" {
                    self.list.set_file(&mut t, self.list.parts.iter().position(|p| p.id == "cgpython").expect("Python"), false, true);
                }
                (self.step, self.by_file, self.ticks_on) = (Step::Plus, true, Some(t));
            }
            "plus-hand-more" => {
                self.step = Step::Plus;
                let mut t = self.first_ticks();
                t.on[row("chemistry")] = true;
                self.ticks_on = Some(t);
            }
            "plus-first-getting" => (self.flow, self.step, self.getting) = (true, Step::Plus, Some((1_900_000, 3_600_000))),
            "plus-first-nonet" => {
                (self.flow, self.step) = (true, Step::Plus);
                self.fetch_error();
            }
            "plus-getting" => self.getting = Some((1_200_000, 3_600_000)),
            "plus-nonet" => self.fetch_error(),
            "plus-parts" | "plus-update-parts" | "plus-add-parts" | "plus-hand" | "plus-new" => self.step = Step::Plus,
            "plus-parts-full" => {
                self.step = Step::Plus;
                self.ticks_on = Some(some.clone());
                self.look.as_mut().expect("a drive").free = 60_000;
            }
            "plus-updating" => (self.step, self.go, self.copying, self.progress) = (Step::Plus, true, true, 0.6),
            "plus-small-875" => (self.flow, self.flow_written, self.step, self.kit) = (true, true, Step::Plus, Some(Kit::M875)),
            "plus-wait-875" => {
                self.flow = true;
                self.on_flash(Msg::Done(Action::Jailbreak, Kit::M875));
            }
            "plus-wait" | "plus-copying" => {
                self.flow = true;
                self.on_flash(Msg::Done(Action::Jailbreak, Kit::M876));
                if d == "plus-copying" {
                    (self.copying, self.progress) = (true, 0.35);
                }
            }
            "plus-cutoff" => {
                self.step = Step::Plus;
                self.on_copy(copy_stopped("Input/output error (os error 5)"));
            }
            "plus-done" => {
                (self.flow, self.flow_written, self.step, self.big_image, self.kit) = (true, true, Step::Done, true, Some(Kit::M876));
                self.kept = Some("/home/you/Documents/Casio Unlocked/Calculator files 2026-12-24 10-04".into());
                self.plus_done = Some(self.list.version.clone());
            }
            "plus-done-875" => {
                (self.flow, self.flow_written, self.step, self.kit) = (true, true, Step::Done, Some(Kit::M875));
                self.plus_done = Some(self.list.version.clone());
            }
            "plus-updated" => (self.step, self.plus_done) = (Step::Done, Some(self.list.version.clone())),
            "plus-more" => self.step = Step::More,
            "plus-restore" => self.step = Step::Restore,
            "plus-size" => self.step = Step::Storage,
            "plus-rescue" => self.step = Step::Rescue,
            _ => {}
        }
        if self.step == Step::Plus && matches!(d, "plus-first-parts" | "plus-first-some" | "plus-first-none" | "plus-small" | "plus-small-full") {
            self.usb = Usb::Storage;
        }
    }
}

/// A made-up 2.0.0 for the pictures, with the parts and sizes of the build of 25 Dec: the real list comes from parts.json.
pub(super) fn demo_list() -> List {
    let f = |name: &str, size: u32, n: u8| format!(r#"{{"name":"{name}","size":{size},"sha256":"{}","url":"https://example.org/{name}"}}"#, format!("{n:02x}").repeat(32));
    let part = |id: &str, title: &str, needed: bool, subject: &str, needs: &str, file: String| {
        format!(r#"{{"id":"{id}","title":"{title}","about":"","needed":{needed},"on":true,"needs":[{needs}],{subject}"files":[{file}]}}"#)
    };
    let sub = |id: &str, level: &str, boards: &str| format!(r#""subject":"{id}","level":"{level}","boards":[{boards}],"#);
    let further = sub("further", "A-level", r#""aqa","edexcel","ocr","mei","all""#);
    let parts = [
        part("cgos", "CG100+", true, "", "", f("CGOS.g3a", 1_845_028, 1)),
        part("cgpython", "Python", false, "", "", f("CGPYTHON.CGP", 207_796, 4)),
        part("cgmaths", "A-level Maths", true, &sub("maths", "A-level", r#""aqa","edexcel""#), "", f("CGMATHS.CGP", 882_788, 2)),
        part("cgfurth", "Further Maths", false, &further, r#""cgmaths""#, f("CGFURTH.CGP", 471_660, 5)),
        part("cgbio", "Biology", false, &sub("biology", "A-level", r#""aqa""#), "", f("CGBIO.CGP", 44_788, 6)),
        part("cgchem", "Chemistry", false, &sub("chemistry", "A-level", r#""aqa""#), "", f("CGCHEM.CGP", 65_652, 7)),
        part("cgphys", "Physics", false, &sub("physics", "A-level", r#""aqa""#), "", f("CGPHYS.CGP", 73_828, 8)),
        part("cggcse", "GCSE Maths", false, &sub("gcse", "GCSE", r#""aqa","edexcel""#), r#""cgmaths""#, f("CGGCSE.CGP", 229_060, 3)),
        part("cgcs", "Computer Science", false, &sub("computing", "A-level", r#""aqa""#), "", f("CGCS.CGP", 98_384, 10)),
        part("cgdisc", "Discrete", false, &further, r#""cgcs""#, f("CGDISC.CGP", 94_356, 11)),
        part("cgapps", "Geometry, Financial", false, "", "", f("CGAPPS.CGP", 126_676, 12)),
    ];
    let known: Vec<String> = cgplus::built_in()
        .parts
        .iter()
        .flat_map(|p| p.files.iter().map(|f| format!(r#"{{"version":"1.0.2","sha256":"{}"}}"#, f.sha256)))
        .collect();
    let text = format!(
        r#"{{"format":1,"version":"2.0.0","date":"2026-12-24","news":["GCSE Maths, Sciences and Python are parts you can add or leave out.","Binomial expansions show every line of working.","Starts faster, and no lag when a key is held."],
        "loader":{},"parts":[{}],"known":[{}]}}"#,
        f("mpm.bin", 14_176, 9),
        parts.join(","),
        known.join(",")
    );
    cgplus::parse_list(&text).expect("the demo list reads")
}

/// The boards by the names their students know; one this app has never heard of keeps the release's word.
fn board_name(b: &str) -> String {
    match b {
        "edexcel" => "Edexcel".into(),
        "mei" => "OCR MEI".into(),
        "all" => "All boards".into(),
        _ => b.to_uppercase(),
    }
}

/// "Biology", "Biology and Physics", "Biology, Chemistry and Physics".
fn and(v: &[&str]) -> String {
    match v {
        [] => String::new(),
        [a] => a.to_string(),
        [a @ .., z] => format!("{} and {z}", a.join(", ")),
    }
}

pub(super) fn copy_stopped(e: &str) -> CopyMsg {
    CopyMsg::Failed(
        "The copy stopped.".into(),
        format!("The calculator still works, but part of CG100+ may be on it already.\n>Press OK, unplug the cable, plug it back in, and choose USB Flash: the first screen then has one button that puts it right.\n~({e})"),
        false,
    )
}

/// CG100+ onto the drive, on its own thread: copy, read back from the calculator, eject. None: only eject.
fn plus_job(drive: Drive, plan: Option<Plan>, tx: std::sync::mpsc::Sender<CopyMsg>) {
    let _hold = calclog::job(&calclog::STATE);
    let fail = |h: &str, b: String, eject_only: bool| {
        let _ = tx.send(CopyMsg::Failed(h.into(), b, eject_only));
    };
    if let Some(plan) = plan {
        let data = match cgplus::gather(&cgplus::cache_dir(), &plan) {
            Ok(d) => d,
            Err(n) => return fail("A downloaded file is damaged.", format!("Nothing was copied.\n>Press OK and try again: it's downloaded again.\n~({n})"), false),
        };
        let root = match storage::mount(&drive) {
            Ok(r) => r,
            Err(e) => return fail("The calculator's storage didn't open.", format!("Nothing was copied.\n>Unplug the cable, plug it back in, and choose USB Flash.\n~({e})"), false),
        };
        let total = std::cell::Cell::new(0);
        let (began, mut tenth) = (std::time::Instant::now(), 0);
        let mut progress = |n: u64, t: u64| {
            total.set(t);
            if n * 10 / t > tenth {
                tenth = n * 10 / t;
                log::line(&format!("cg100+: {tenth}0% of {t} after {} s", began.elapsed().as_secs()));
            }
            let _ = tx.send(CopyMsg::Took(t as f32 / cgplus::A_SECOND as f32));
            let _ = tx.send(CopyMsg::Progress(n as usize, t as usize));
        };
        match cgplus::put(&root, storage::free(&root), &plan, &data, &mut || Ok(()), &mut progress) {
            Ok(()) => {}
            Err(apps::Fail::NoSpace { need, free }) => {
                return fail("Not enough space.", format!("This needs {} and the calculator has {} free. Nothing was copied.\n>Press OK, then untick something or delete files from its storage.", kb(need), kb(free)), false);
            }
            Err(apps::Fail::Damaged(e)) => return fail("A file of CG100+ is damaged.", format!("Nothing was copied.\n>Press OK and try again.\n~({e})"), false),
            Err(apps::Fail::Io(e)) | Err(apps::Fail::Refused(e)) => {
                let _ = tx.send(copy_stopped(&e));
                return;
            }
        }
        // Reading back is the last stretch of the same bar.
        let total = total.get();
        let mut progress = |read: u64, all: u64| {
            let total = total.max(all);
            let _ = tx.send(CopyMsg::Progress((total - all + read) as usize, total.max(1) as usize));
        };
        if let Err(e) = storage::reread(&drive).map_err(|e| e.to_string()).and_then(|root| cgplus::finish(&root, &plan, &mut progress)) {
            let _ = tx.send(copy_stopped(&e));
            return;
        }
        log::line("cg100+: every file read back from the calculator");
        calclog::empty_if_sent(&calclog::STATE, &root);
    }
    let _ = tx.send(CopyMsg::Ejecting);
    if let Err(e) = storage::eject(&drive) {
        return fail("Couldn't eject.", format!("CG100+ is on the calculator.\n>Close any window showing its files, then press Eject. Keep the cable in until then.\n~({e})"), true);
    }
    let _ = tx.send(CopyMsg::Done);
}
