//! The flash job: proto::run with the model/version rule plugged in, plus failure classes the UI can act on.
//! On Linux it runs in a root helper and talks to the window through text lines (`Msg::line`).

use crate::hold;
use crate::layout::{self, Data, Found, Known, Layout};
use crate::payload::{self, Action, Kit};
use crate::proto::{self, CheckOpts, Event, Fail, Stage, Transport, Write};

/// One OS write, as the window asks for it. On Linux it goes to the root helper as one argument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Job {
    pub action: Action,
    /// Jailbreak with the 15 MB storage (the default; only models 876 and 875 on 02.20 can take it, any other calculator
    /// gets the normal jailbreak, see `prepare`).
    pub storage: bool,
    pub known: Known,
    /// It's for CG100+, so a model CG100+ hasn't run on is refused while its own OS still works.
    pub plus: bool,
}

impl Job {
    pub fn plain(action: Action) -> Job {
        Job { action, storage: false, known: Known::default(), plus: false }
    }
    /// The storage layout of the OS this writes.
    pub fn want(&self) -> Layout {
        if self.storage { Layout::Big } else { Layout::Stock }
    }
    /// "jailbreak+storage,seen=stock,saved"
    pub fn arg(&self) -> String {
        let mut s = self.action.tag().to_string();
        if self.storage {
            s += "+storage";
        }
        if let Some(l) = self.known.seen {
            s += &format!(",seen={}", l.tag());
        }
        if self.known.saved {
            s += ",saved";
        }
        if self.plus {
            s += ",plus";
        }
        s
    }
    /// Anything it doesn't know is None: the helper writes flash, so it never guesses.
    pub fn from_arg(s: &str) -> Option<Job> {
        let mut it = s.split(',');
        let mut j = match it.next()? {
            "jailbreak+storage" => Job { storage: true, ..Job::plain(Action::Jailbreak) },
            a => Job::plain(Action::from_tag(a)?),
        };
        for p in it {
            match p.split_once('=') {
                Some(("seen", l)) => j.known.seen = Some(Layout::from_tag(l)?),
                None if p == "saved" => j.known.saved = true,
                None if p == "plus" => j.plus = true,
                _ => return None,
            }
        }
        Some(j)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// Not in OS Update mode (e.g. USB Flash mode).
    WrongMode,
    /// Bootcode OS ERROR screen answered the check.
    OsError,
    /// Unsupported model/version. Nothing written.
    Refused,
    /// Failed before the write began. Nothing written.
    Before,
    /// Failed after the write began (cable pulled, calc stopped answering, sum rejected): no OS on the calc.
    CutOff,
    /// Failed while the storage was being blanked: the calc still has the OS it had, with empty storage.
    WipeCut,
    /// The storage layout changes and the files aren't saved yet. Nothing written: USB Flash mode first.
    NeedFiles,
    /// Linux: the password prompt was cancelled.
    NoAuth,
    /// Another copy of this app is working on the calculator (hold.rs). Nothing was sent.
    Busy,
}

impl Why {
    fn tag(&self) -> &'static str {
        match self {
            Why::WrongMode => "wrongmode",
            Why::OsError => "oserror",
            Why::Refused => "refused",
            Why::Before => "before",
            Why::CutOff => "cutoff",
            Why::WipeCut => "wipecut",
            Why::NeedFiles => "needfiles",
            Why::NoAuth => "noauth",
            Why::Busy => "busy",
        }
    }
    fn from_tag(s: &str) -> Why {
        match s {
            "wrongmode" => Why::WrongMode,
            "oserror" => Why::OsError,
            "refused" => Why::Refused,
            "cutoff" => Why::CutOff,
            "wipecut" => Why::WipeCut,
            "needfiles" => Why::NeedFiles,
            "noauth" => Why::NoAuth,
            "busy" => Why::Busy,
            _ => Why::Before,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Ev(Event),
    Done(Action, Kit),
    Failed(Why, String),
}

fn clean(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

impl Msg {
    pub fn line(&self) -> String {
        match self {
            Msg::Ev(Event::Status(s)) => format!("status {}", clean(s)),
            Msg::Ev(Event::Version(s)) => format!("version {}", clean(s)),
            Msg::Ev(Event::Model(s)) => format!("model {}", clean(s)),
            Msg::Ev(Event::Image(s)) => format!("image {}", clean(s)),
            Msg::Ev(Event::WipeStarted) => "wipe".into(),
            Msg::Ev(Event::WriteStarted) => "write".into(),
            Msg::Ev(Event::Progress(n, t)) => format!("progress {n} {t}"),
            Msg::Ev(Event::Verified) => "verified".into(),
            Msg::Done(a, k) => format!("done {} {}", k.tag(), a.tag()),
            Msg::Failed(w, s) => format!("failed {} {}", w.tag(), clean(s)),
        }
    }

    pub fn parse(l: &str) -> Option<Msg> {
        let (k, rest) = l.split_once(' ').unwrap_or((l, ""));
        Some(match k {
            "status" => Msg::Ev(Event::Status(rest.into())),
            "version" => Msg::Ev(Event::Version(rest.into())),
            "model" => Msg::Ev(Event::Model(rest.into())),
            "image" => Msg::Ev(Event::Image(rest.into())),
            "wipe" => Msg::Ev(Event::WipeStarted),
            "write" => Msg::Ev(Event::WriteStarted),
            "progress" => {
                let (a, b) = rest.split_once(' ')?;
                Msg::Ev(Event::Progress(a.parse().ok()?, b.parse().ok()?))
            }
            "verified" => Msg::Ev(Event::Verified),
            "done" => {
                let (k, a) = rest.split_once(' ')?;
                Msg::Done(Action::from_tag(a)?, Kit::from_tag(k))
            }
            "failed" => {
                let (w, s) = rest.split_once(' ').unwrap_or((rest, ""));
                Msg::Failed(Why::from_tag(w), s.into())
            }
            _ => return None,
        })
    }
}

/// Once the calc is known: the model/version rule, its storage layout, then the image for this
/// job, checked, with the calc's 6-byte ID in it. Shared by the flash job and `dryrun`, so both decide the
/// same way. `ask`: ask the flasher about the calc's memory (off on the last tries, see device.rs).
pub fn prepare(
    job: Job,
    ask: bool,
    tr: &mut dyn Transport,
    ver: Option<&str>,
    boot: &[u8],
    ev: &mut dyn FnMut(Event),
) -> proto::R<(Kit, Write)> {
    if job.action == Action::Recover875 {
        return Ok((crate::recover::kit(ver), crate::recover::prepare(tr, ver, boot, ev)?));
    }
    let id = &boot[proto::ID_IN_BOOT..];
    let silent_875 = ver.is_none() && &id[..3] == b"875";
    let known = if silent_875 { None } else { Some(payload::pick(id, ver).map_err(Fail::Refused)?) };
    let found = if ask { layout::probe(tr, boot)? } else { Found::Unknown };
    let k = match known {
        Some(k) => k,
        None => {
            let is_0200 = matches!(found, Found::Runs(_)) && layout::is_0200(tr)?;
            let is_0220 = matches!(found, Found::Runs(_)) && !is_0200 && layout::is_0220(tr)?;
            let k = payload::pick_silent_875(matches!(found, Found::NoOs(_)), is_0200, is_0220).map_err(Fail::Refused)?;
            ev(Event::Status(format!("the 875 reported no version; its flash says {}", if is_0200 { "02.00.0000" } else if is_0220 { "02.20.0000" } else { "no OS" })));
            k
        }
    };
    // No version: the calc skipped device info (the flasher was running already) or has no OS any more.
    let on_220 = ver.map_or(found != Found::Unknown, |v| v.starts_with("02.20")) || matches!(found, Found::NoOs(_));
    let job = plain_unless_220(job, k, on_220, ev);
    // A cut-off write on an 875 whose files are still there and aren't saved: the OS they fit, which brings both back. (What
    // the calculator had can't be told any more: an 875 on 02.00 never was to get 15 MB, and pressing again has to work.)
    let job = if job.storage && silent_875 && found == Found::NoOs(Data::Stock) && !job.known.saved {
        ev(Event::Status("no OS on the 875, and its files are in the 4.7 MB storage: the normal jailbreak, which keeps them".into()));
        Job { storage: false, ..job }
    } else {
        job
    };
    let name = if job.storage {
        k.storage_image().ok_or_else(|| Fail::Refused("no 15 MB image for this model".into()))?
    } else {
        k.image_for(job.action).map_err(Fail::Refused)?
    };
    ev(layout::log_line(found, job.known, job.want()));
    let wipe = match found {
        // An 875 on 02.00 with bigger storage: this build has no image that reads it, so it comes from another one, and its
        // files would be lost. Hands off as long as the calculator works.
        Found::Runs(l) if k.is_875() && k.storage_image().is_none() && l != Layout::Stock => {
            return Err(Fail::Refused(
                "This model 875 has bigger storage from another build, which this app's OS can't read: its files would be lost. Nothing was written. Use the app that made the storage bigger.".into(),
            ));
        }
        _ => layout::decide(found, job.known, job.want())?,
    };
    ev(Event::Image(name.into()));
    let mut img = payload::get(name).map_err(|e| Fail::Proto(e.to_string()))?;
    proto::check_image(&img)?;
    let opts = CheckOpts {
        // The images carry CASIO's bootcode, not this calc's; the bootcode is never written.
        allow_boot_mismatch: true,
        allow_model_mismatch: false,
        expect_version: None,
    };
    proto::check_before_write(&mut img, boot, ver, &opts, ev)?;
    if found == Found::NoOs(Data::Blank) {
        ev(Event::Status("no OS on the calc and its storage is blank: writing the OS".into()));
    }
    Ok((k, Write { img, wipe }))
}

/// The 15 MB storage only exists for 02.20. A calculator on another version gets the normal jailbreak, with no error (all but an
/// 875 on 02.00 are on 02.20 after it, and the next Jailbreak makes it 15 MB).
pub fn plain_unless_220(job: Job, k: Kit, on_220: bool, ev: &mut dyn FnMut(Event)) -> Job {
    if !job.storage || (k.storage_image().is_some() && on_220) {
        return job;
    }
    ev(Event::Status(format!("15 MB storage: not for model {}{}, so the normal jailbreak", k.model(), if on_220 { "" } else { " off 02.20" })));
    Job { storage: false, ..job }
}

/// Marks the write as begun (hold::Writing) with the first message that says so, and passes every message on.
pub struct Held<'a> {
    send: &'a mut dyn FnMut(Msg),
    writing: Option<hold::Writing>,
}

impl<'a> Held<'a> {
    pub fn new(send: &'a mut dyn FnMut(Msg)) -> Self {
        Held { send, writing: None }
    }
    pub fn send(&mut self, m: Msg) {
        if matches!(m, Msg::Ev(Event::WipeStarted | Event::WriteStarted)) && self.writing.is_none() {
            self.writing = Some(hold::writing());
        }
        (self.send)(m);
    }
}

/// Runs the whole OS write on an open transport. Every outcome ends in exactly one Done or Failed.
pub fn flash(tr: &mut dyn Transport, job: Job, ask: bool, send: &mut dyn FnMut(Msg)) {
    let flasher = match payload::get("flasher-bfd.bin") {
        Ok(f) => f,
        Err(e) => return send(Msg::Failed(Why::Before, e.to_string())),
    };
    let mut kit = None;
    let mut wiping = false;
    let mut writing = false;
    let mut last = (0usize, 1usize);
    let res = {
        let mut choose = |tr: &mut dyn Transport, ver: Option<&str>, boot: &[u8], ev: &mut dyn FnMut(Event)| -> proto::R<Write> {
            let (k, w) = prepare(job, ask, tr, ver, boot, ev)?;
            kit = Some(k);
            Ok(w)
        };
        let mut ev = |e: Event| {
            match &e {
                Event::WipeStarted => wiping = true,
                Event::WriteStarted => writing = true,
                Event::Progress(n, t) => last = (*n, *t),
                _ => {}
            }
            // Stream progress out immediately; it is the only thing the user watches for minutes.
            send(Msg::Ev(e));
        };
        proto::run(tr, Stage::Write, &flasher, &mut choose, &mut ev)
    };
    match res {
        Ok(_) => send(Msg::Done(job.action, kit.unwrap_or(Kit::M876))),
        Err(f) => {
            let pct = last.0 * 100 / last.1.max(1);
            let why = match (&f, wiping || writing) {
                (Fail::OsErrorMode, _) => Why::OsError,
                (Fail::Refused(_), false) => Why::Refused,
                (Fail::NeedFiles(_), false) => Why::NeedFiles,
                (_, true) if writing => Why::CutOff,
                (_, true) => Why::WipeCut,
                _ => Why::Before,
            };
            let text = if wiping || writing { format!("{pct}% {f}") } else { f.to_string() };
            send(Msg::Failed(why, text));
        }
    }
}
