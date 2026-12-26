//! rdisk: mount, remove, partition, format and check drives, and see free space, on Raspberry Pi 1.

mod disk;
mod draw;
mod helper;
mod partition;
mod ruztpi;
mod scan;
mod view;
mod x;

use ruztpi_dialog::Secret;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use view::{Action, Dialog, View};
use x::{Res, X};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;

const HELP: &str = "\
rdisk - pasang, lepas, partisi, dan format USB / mount, remove and partition USB drives

Usage: rdisk            jendela / window
       rdisk --list     daftar di terminal / list in the terminal
       rdisk --help | --version";

/// How often to look for drives that were plugged in or pulled out.
const TICK: Duration = Duration::from_secs(2);

/// Indonesian, or English when the locale asks for it.
pub fn tr(id: &'static str, en: &'static str) -> &'static str {
    static EN: OnceLock<bool> = OnceLock::new();
    let en_locale = *EN.get_or_init(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
            .is_some_and(|v| v.starts_with("en"))
    });
    if en_locale {
        en
    } else {
        id
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => {}
        Some("--help" | "-h") => return println!("{HELP}"),
        Some("--version" | "-V") => return println!("rdisk {}", env!("CARGO_PKG_VERSION")),
        Some("--list") => return list(),
        Some("--helper") => std::process::exit(helper::main(&args[1..])),
        Some(a) => {
            eprintln!("rdisk: unknown argument: {a}\n\n{HELP}");
            std::process::exit(2);
        }
    }
    if let Err(e) = App::new().and_then(|mut a| a.run()) {
        eprintln!("rdisk: {e}");
        std::process::exit(1);
    }
}

fn list() {
    for d in disk::current() {
        for v in &d.volumes {
            let row = view::describe(&d, v);
            println!("{}\t{}\t{}", v.name, row.title, row.detail);
        }
    }
}

/// A request to the helper that is running.
struct Job {
    child: Child,
    args: Vec<String>,
    /// Sent with the password the user typed, not with `sudo -n`.
    typed: bool,
}

struct App {
    x: X,
    f: draw::Fonts,
    win: Window,
    view: View,
    canvas: draw::Canvas,
    shown: Vec<u32>,
    job: Option<Job>,
    /// The password, when the person asked to keep it while the window is open.
    kept: Option<Secret>,
    /// Unshifted and shifted keysym of every keycode.
    keys: Vec<[Keysym; 2]>,
    first_key: Keycode,
    quit: bool,
}

impl App {
    fn new() -> Res<Self> {
        let f = draw::Fonts::load()?;
        let x = X::open()?;
        let win = x.window(view::W, view::H, "Ruztpi Disk", &ruztpi::net_wm_icon())?;
        // Do not keep a drive busy by starting on it.
        let _ = std::env::set_current_dir("/");
        let mut a = App {
            x,
            f,
            win,
            view: View::new(disk::current()),
            canvas: draw::Canvas::new(view::W, view::H),
            shown: Vec::new(),
            job: None,
            kept: None,
            keys: Vec::new(),
            first_key: 0,
            quit: false,
        };
        a.load_keys()?;
        Ok(a)
    }

    fn load_keys(&mut self) -> Res<()> {
        let s = self.x.conn.setup();
        let (min, max) = (s.min_keycode, s.max_keycode);
        let m = self.x.conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        let per = m.keysyms_per_keycode.max(1) as usize;
        self.first_key = min;
        self.keys = m
            .keysyms
            .chunks(per)
            .map(|c| [c[0], c.get(1).copied().unwrap_or(0)])
            .collect();
        Ok(())
    }

    fn translate(&self, e: &KeyPressEvent) -> Option<view::Key> {
        use view::Key;
        let [plain, shifted] = *self.keys.get(e.detail.checked_sub(self.first_key)? as usize)?;
        let has = |m: ModMask| u16::from(e.state) & u16::from(m) != 0;
        Some(match plain {
            0xff08 => Key::Backspace,
            0xff09 | 0xfe20 => Key::Tab,
            0xff51 => Key::Left,
            0xff53 => Key::Right,
            0xff52 => Key::Up,
            0xff54 => Key::Down,
            0xff50 => Key::Home,
            0xff57 => Key::End,
            0xff0d | 0xff8d => Key::Enter,
            0xff1b => Key::Escape,
            0xffc2 => Key::Refresh,
            _ if has(ModMask::CONTROL) || has(ModMask::M1) => return None,
            _ => {
                let letter = (0x61..=0x7a).contains(&plain);
                let upper = has(ModMask::SHIFT) != (letter && has(ModMask::LOCK));
                let sym = match (upper, shifted) {
                    (true, 0) if letter => plain - 32,
                    (true, s) if s != 0 => s,
                    _ => plain,
                };
                // Latin-1 keysyms equal their code points.
                Key::Char(char::from_u32(sym).filter(|c| matches!(c, ' '..='~' | '\u{a0}'..='\u{ff}'))?)
            }
        })
    }

    fn present(&mut self) -> Res<()> {
        self.view.draw(&mut self.canvas, &mut self.f);
        self.view.draw_dialog(&mut self.canvas, &mut self.f);
        if self.shown != self.canvas.px {
            let r = draw::Rect::new(0, 0, self.canvas.w, self.canvas.h);
            self.x.put(self.win, &self.canvas, r)?;
            self.shown.clone_from(&self.canvas.px);
        }
        Ok(())
    }

    fn run(&mut self) -> Res<()> {
        let mut next = None;
        let mut tick = Instant::now() + TICK;
        while !self.quit {
            while let Some(ev) = match next.take() {
                Some(ev) => Some(ev),
                None => self.x.conn.poll_for_event()?,
            } {
                self.event(ev)?;
            }
            self.reap();
            if Instant::now() >= tick {
                tick = Instant::now() + TICK;
                if self.job.is_none() {
                    self.view.update(disk::current());
                }
            }
            self.present()?;
            self.x.conn.flush()?;
            // Waiting for replies above may have queued events that poll() cannot see.
            next = self.x.conn.poll_for_event()?;
            if next.is_none() && !self.quit {
                let ms = if self.job.is_some() {
                    100
                } else {
                    tick.saturating_duration_since(Instant::now()).as_millis() as i32 + 1
                };
                let mut p = libc::pollfd {
                    fd: self.x.conn.stream().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid pollfd is passed.
                if unsafe { libc::poll(&mut p, 1, ms) } < 0 {
                    let e = std::io::Error::last_os_error();
                    if e.kind() != std::io::ErrorKind::Interrupted {
                        return Err(e.into());
                    }
                }
            }
        }
        Ok(())
    }

    fn event(&mut self, ev: Event) -> Res<()> {
        let action = match ev {
            Event::Expose(_) => {
                self.shown.clear();
                None
            }
            Event::MappingNotify(e) if e.request != Mapping::POINTER => {
                self.load_keys()?;
                None
            }
            Event::ClientMessage(e) if e.data.as_data32()[0] == self.x.a.WM_DELETE_WINDOW => {
                // A running change is waited for.
                self.quit = self.job.is_none();
                None
            }
            Event::ButtonPress(e) => self
                .view
                .press(e.event_x as i32, e.event_y as i32, e.detail, e.time),
            Event::ButtonRelease(e) if e.detail == 1 => self.view.release(e.event_x as i32, e.event_y as i32),
            Event::KeyPress(e) => self.translate(&e).and_then(|k| self.view.key(k)),
            _ => None,
        };
        if let Some(a) = action {
            self.act(a);
        }
        Ok(())
    }

    fn act(&mut self, a: Action) {
        match a {
            Action::Quit => self.quit = self.job.is_none(),
            Action::Refresh => self.view.update(disk::current()),
            Action::Run(args) => self.start(args, None),
            Action::Password(args, password, keep) => {
                self.start(args, Some(&password));
                self.kept = keep.then_some(password);
            }
            Action::Open(point) => self.open(&point),
        }
    }

    fn open(&mut self, point: &str) {
        for program in ["rfm", "xdg-open"] {
            let c = Command::new(program).arg(point).stdin(Stdio::null()).spawn();
            if let Ok(mut child) = c {
                // Collect it when it ends, so it does not stay behind as a zombie.
                std::thread::spawn(move || child.wait());
                return;
            }
        }
        self.view.dialog = Some(Dialog::message(tr(
            "Ruztpi File Manager belum terpasang.\nPasang dengan: apk add rfm",
            "Ruztpi File Manager is not installed.\nInstall it with: apk add rfm",
        )));
    }

    /// Run the helper as root. Without a password sudo is tried without asking; the password goes to
    /// standard input so that it shows up nowhere.
    fn start(&mut self, args: Vec<String>, password: Option<&Secret>) {
        // SAFETY: plain libc call.
        let root = unsafe { libc::geteuid() } == 0;
        let run = || -> std::io::Result<Child> {
            let exe = std::env::current_exe()?;
            let mut c = if root {
                Command::new(&exe)
            } else {
                let mut c = Command::new("sudo");
                match password {
                    // -k: the password given is the one that is checked.
                    Some(_) => c.args(["-k", "-S", "-p", "", "--"]),
                    None => c.args(["-n", "--"]),
                };
                c.arg(&exe);
                c
            };
            c.arg("--helper").args(&args).env("LC_ALL", "C");
            let mut child = c
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            if let (Some(p), Some(mut pipe)) = (password, child.stdin.take()) {
                // Fails only when sudo already gave up, which reap() reports.
                let _ = p.send(&mut pipe);
            }
            Ok(child)
        };
        match run() {
            Ok(child) => {
                self.view.busy = Some(match args[0].as_str() {
                    "mount" => tr("Memasang...", "Mounting..."),
                    "eject" => tr(
                        "Menulis data dan melepas, jangan cabut dulu...",
                        "Writing data, do not pull it out yet...",
                    ),
                    "apps-check" => tr(
                        "Memeriksa aplikasi, bisa beberapa menit...",
                        "Checking the programs, this takes minutes...",
                    ),
                    "apps-fix" => tr(
                        "Memasang ulang, jangan matikan Pi...",
                        "Installing again, do not switch off...",
                    ),
                    "scan" => tr(
                        "Memeriksa disk, jangan cabut dulu...",
                        "Checking the disk, do not pull it out yet...",
                    ),
                    _ => tr(
                        "Mengubah disk, jangan cabut dulu...",
                        "Changing the disk, do not pull it out yet...",
                    ),
                });
                self.job = Some(Job {
                    child,
                    args,
                    typed: password.is_some(),
                });
            }
            Err(e) => self.view.dialog = Some(Dialog::message(&format!("sudo: {e}"))),
        }
    }

    /// Report a finished helper.
    fn reap(&mut self) {
        let Some(job) = &mut self.job else { return };
        let status = match job.child.try_wait() {
            Ok(None) => return,
            s => s.ok().flatten(),
        };
        let Some(mut job) = self.job.take() else { return };
        self.view.busy = None;
        self.view.update(disk::current());
        let code = status.and_then(|s| s.code());
        if code == Some(0) {
            // The helper prints a few lines at most, so they fit in the pipe.
            let mut out = String::new();
            if let Some(o) = job.child.stdout.take() {
                let _ = o.take(4096).read_to_string(&mut out);
            }
            self.view.dialog = view::finished(&job.args[0], out.trim());
            return;
        }
        let mut err = String::new();
        if let Some(e) = job.child.stderr.take() {
            // A file system helper may stay running and keep the pipe open, so do not wait for its end.
            let mut buf = [0; 1024];
            let n = e.take(1024).read(&mut buf).unwrap_or(0);
            err = String::from_utf8_lossy(&buf[..n]).trim().to_string();
        }
        if code == Some(helper::FAILED) {
            let head = match job.args[0].as_str() {
                "mount" => tr("Gagal memasang.", "Could not mount."),
                "eject" => tr(
                    "Belum bisa dilepas. Jangan cabut dulu.",
                    "Could not remove it. Do not pull it out yet.",
                ),
                "scan" | "schedule" | "report" => tr("Pemeriksaan gagal.", "The check failed."),
                "apps-check" | "apps-fix" => tr(
                    "Aplikasi tidak bisa diperiksa atau dipasang ulang.",
                    "Could not check or repair the programs.",
                ),
                "reboot" => tr("Tidak bisa mulai ulang.", "Could not restart."),
                _ => tr("Perubahan disk gagal.", "The disk could not be changed."),
            };
            self.view.dialog = Some(Dialog::message(&format!("{head}\n\n{err}")));
            return;
        }
        // sudo wants a password, or refused the one it got.
        if job.typed {
            self.kept = None;
            self.view.dialog = Some(Dialog::password(job.args, true));
        } else if let Some(p) = self.kept.take() {
            self.start(job.args, Some(&p));
            self.kept = Some(p);
        } else {
            self.view.dialog = Some(Dialog::password(job.args, false));
        }
    }
}
