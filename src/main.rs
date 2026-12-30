#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod apps;
mod calclog;
mod cgplus;
mod cudb;
mod device;
#[cfg(feature = "fake-drive")]
mod disktest;
mod files;
mod fromcalc;
mod hold;
mod job;
mod layout;
mod log;
mod find;
mod myfiles;
mod notes;
mod payload;
mod proto;
mod recover;
mod selftest;
#[cfg(target_os = "linux")]
mod sg;
#[cfg(windows)]
mod spt;
#[cfg(target_os = "macos")]
mod mac;
mod storage;
mod ui;
mod update;
#[cfg(target_os = "linux")]
mod usbfs;

const USAGE: &str = "casio-unlocked            open the installer
casio-unlocked selftest [--capture FILE] [--dump DIR]
                          offline: mock calc, packet parity with cg100_restore.py
casio-unlocked version    prints its version (the self-update runs it on a new build)
casio-unlocked latest FILE
                          reads a latest.json as the self-update does: this platform's entry
casio-unlocked cgplus LIST
                          reads a CG100+ list (cgplus.json) as the window does: its files, sizes and SHA-256
casio-unlocked cudb DIR FILE...
                          My files for CG100+ 1.0.0 to 1.0.2: converts notes, sheets, tables, pictures and PDFs into DIR/CUDB/
casio-unlocked myfiles DIR FILE...
                          My files as Add files does: into DIR/My files/ as they are (PDFs and big pictures
                          converted), or DIR/CUDB/ when DIR/CGOS.g3a is a CG100+ from before 1.0.3
casio-unlocked fromcalc DRIVE FOLDER
                          tables back from the calculator, as the window does when it reads the drive: the new and
                          changed CSVs of DRIVE (a stand-in for the calculator's drive) into FOLDER
casio-unlocked drivetest  Linux: finds, mounts, re-reads and ejects the calculator's drive (USB Flash), writes nothing
casio-unlocked info       live, read-only: handshake and OS version, then ends the session
casio-unlocked dryrun [restore|storage|recover-875]
                          live, no write: uploads the flasher, reads model ID and
                          storage layout, picks the jailbreak (or stock OS, or storage unlock)
                          image, runs every check, stops (recover-875: the checks of
                          Erase and restore; on a Mac, start it with sudo)";

/// The release exe is a GUI app; give the command-line modes a console to print to.
#[cfg(windows)]
fn console() -> bool {
    use windows_sys::Win32::System::Console::*;
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if !out.is_null() && out != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return false; // already redirected (pipe, file, CI)
        }
        AttachConsole(ATTACH_PARENT_PROCESS) == 0 && AllocConsole() != 0
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    let own_console = !args.is_empty() && console();
    let opt = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).map(|s| s.as_str());
    let code = match args.first().map(|s| s.as_str()) {
        None => {
            log::start("window");
            ui::run();
            0
        }
        Some("version") => {
            println!("casio-unlocked {}", update::VERSION);
            0
        }
        Some("latest") => match args.get(1).map(std::fs::read_to_string) {
            Some(Ok(t)) => match update::parse_latest(&t, update::PLATFORM) {
                Some(l) => {
                    println!("{} {} {} {} {}", update::PLATFORM, l.version, l.url, l.sha256, l.size);
                    0
                }
                None => {
                    eprintln!("not a usable latest.json for {}", update::PLATFORM);
                    1
                }
            },
            _ => {
                eprintln!("{USAGE}");
                2
            }
        },
        Some("selftest") => selftest::run(opt("--capture"), opt("--dump")),
        Some("cgplus") => cgplus::cli(&args[1..]),
        #[cfg(windows)]
        Some("discord") => ui::discord(),
        Some("cudb") => cudb::cli(&args[1..]),
        Some("myfiles") => myfiles::cli(&args[1..]),
        Some("fromcalc") => fromcalc::cli(&args[1..]),
        #[cfg(feature = "fake-drive")]
        Some("calclog") => calclog::cli(&args[1..]),
        #[cfg(feature = "fake-drive")]
        Some("copytest") => cgplus::copytest(std::path::Path::new(&args[1]), None, &mut || {}),
        #[cfg(feature = "fake-drive")]
        Some("disktest") => disktest::cli(&args[1..]),
        #[cfg(target_os = "linux")]
        Some("drivetest") => storage::drivetest(),
        Some("--helper") => {
            log::helper();
            device::helper_main(args.get(1).map(|s| s.as_str()))
        }
        Some("info") => device::cli(proto::Stage::Info, job::Job::plain(payload::Action::Jailbreak)),
        Some("dryrun") => match args.get(1).map(|s| s.as_str()) {
            None => device::cli(proto::Stage::Readback, job::Job::plain(payload::Action::Jailbreak)),
            Some("restore") => device::cli(proto::Stage::Readback, job::Job::plain(payload::Action::Restore)),
            Some("recover-875") => device::cli(proto::Stage::Readback, job::Job::plain(payload::Action::Recover875)),
            Some("storage") => device::cli(
                proto::Stage::Readback,
                job::Job { storage: true, ..job::Job::plain(payload::Action::Jailbreak) },
            ),
            Some(_) => {
                eprintln!("{USAGE}");
                2
            }
        },
        _ => {
            eprintln!("{USAGE}");
            2
        }
    };
    #[cfg(windows)]
    if own_console {
        println!("Press Enter to close.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    std::process::exit(code);
}
