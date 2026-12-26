//! The window: a list of drives, four buttons, a status line and dialogs. Knows nothing about X.

use crate::disk::{human, Bus, Disk, Volume};
use crate::draw::*;
use crate::partition::{label_char, FsType, LABEL_MAX};
use crate::tr;
use ruztpi_dialog::{PasswordDialog, PasswordOutcome, Secret};

pub const W: i32 = 440;
pub const H: i32 = 300;
const ROW: i32 = 42;
const ROWS: usize = 5;
const LIST: Rect = Rect {
    x: 6,
    y: 6,
    w: W - 12,
    h: ROWS as i32 * ROW + 4,
};
const BAR: i32 = 16;
const BUTTON_Y: i32 = H - 54;
const DOUBLE: u32 = 400;
const BERRY: u32 = 0xb8143c;
const DIM: u32 = 0x5a6d52;

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// A request for the root helper.
    Run(Vec<String>),
    Open(String),
    /// The same request with the password, and whether to keep it.
    Password(Vec<String>, Secret, bool),
    Refresh,
    Quit,
}

fn run<const N: usize>(args: [&str; N]) -> Action {
    Action::Run(args.map(String::from).into())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Backspace,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Enter,
    Escape,
    Refresh,
}

/// What can be done to a disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Task {
    Format,
    Delete,
    Create,
    Wipe,
    Check,
    Repair,
    Schedule,
    Report,
    Apps,
}

impl Task {
    fn name(self) -> &'static str {
        match self {
            Task::Format => tr("Format partisi ini", "Format this partition"),
            Task::Delete => tr("Hapus partisi ini", "Delete this partition"),
            Task::Create => tr("Buat partisi di ruang kosong", "New partition in free space"),
            Task::Wipe => tr("Kosongkan seluruh disk", "Erase the whole disk"),
            Task::Check => tr("Periksa saja", "Check only"),
            Task::Repair => tr("Periksa dan perbaiki", "Check and repair"),
            Task::Schedule => tr(
                "Periksa kartu SD saat mulai ulang",
                "Check the SD card at next start",
            ),
            Task::Report => tr("Hasil pemeriksaan kartu SD", "Result of the SD card check"),
            Task::Apps => tr("Periksa aplikasi yang rusak", "Look for damaged programs"),
        }
    }
}

/// The disk and partition a task works on, as they were when the person chose it.
#[derive(Clone)]
pub struct Target {
    disk: String,
    disk_sectors: u64,
    model: String,
    /// Name and sectors of the partition.
    part: Option<(String, u64)>,
    /// First sector and length of the free space.
    gap: Option<(u64, u64)>,
}

/// File system, name and size of what is about to be made.
pub struct Setup {
    task: Task,
    on: Target,
    fs: usize,
    label: String,
    /// Size in MB, for a new partition.
    size: String,
    /// 0 file system, 1 name, 2 size.
    field: usize,
}

pub enum Dialog {
    Message(String),
    Password(Box<PasswordDialog>, Vec<String>),
    Menu(Vec<Task>, usize, Target),
    Setup(Setup),
    /// The last question before something changes; the flag says which button has the focus.
    Confirm(String, Vec<String>, bool),
}

impl Dialog {
    pub fn message(text: &str) -> Self {
        Dialog::Message(text.into())
    }
    pub fn password(args: Vec<String>, wrong: bool) -> Self {
        let d = if wrong {
            PasswordDialog::wrong()
        } else {
            PasswordDialog::new()
        };
        Dialog::Password(Box::new(d), args)
    }
}

/// What to show when a request of the helper succeeded and printed `out`.
pub fn finished(request: &str, out: &str) -> Option<Dialog> {
    Some(match request {
        "mount" | "reboot" => return None,
        "eject" => Dialog::message(tr(
            "Sudah aman. USB boleh dicabut.",
            "It is now safe to pull out the drive.",
        )),
        "scan" | "report" | "apps-fix" => Dialog::message(out),
        "schedule" => Dialog::Confirm(
            tr(
                "Kartu SD diperiksa saat Pi mulai lagi.\nBerkas yang rusak parah bisa terhapus.\nBisa beberapa menit, jangan cabut listrik.\n\n\
                 Simpan pekerjaan Anda.\nMulai ulang sekarang?",
                "The SD card is checked when the Pi starts again.\nBadly damaged files may be deleted.\nIt takes minutes, do not cut the power.\n\n\
                 Save your work.\nRestart now?",
            )
            .into(),
            vec!["reboot".into()],
            false,
        ),
        "apps-check" if out.is_empty() => Dialog::message(tr(
            "Semua berkas aplikasi utuh.",
            "No damaged program files.",
        )),
        "apps-check" => {
            let names: Vec<&str> = out.lines().collect();
            let mut list = names.iter().take(4).copied().collect::<Vec<_>>().join("\n");
            if names.len() > 4 {
                list.push_str(&format!("\n+{}", names.len() - 4));
            }
            Dialog::Confirm(
                format!(
                    "{}\n{list}\n\n{}",
                    tr("Berkas paket ini rusak atau hilang:", "These packages have damaged files:"),
                    tr("Pasang ulang? Perlu internet.", "Install them again? Needs the internet.")
                ),
                vec!["apps-fix".into()],
                false,
            )
        }
        _ => Dialog::message(tr("Selesai.", "Done.")),
    })
}

/// The last question, naming the disk and what is lost.
fn confirm(task: Task, t: &Target, args: Vec<String>) -> Dialog {
    let model = if t.model.is_empty() { "USB" } else { &t.model };
    let disk = format!("{model} ({}, {})", t.disk, human(t.disk_sectors * 512));
    let what = match (task, &t.part) {
        (Task::Repair, Some((name, _))) => format!(
            "{name}: {}",
            tr(
                "salin dulu berkas penting bila bisa.\nBerkas yang rusak bisa terpotong atau hilang.",
                "copy important files first if you can.\nDamaged files may be cut short or lost."
            )
        ),
        (Task::Wipe, _) | (Task::Format, None) => tr(
            "SEMUA partisi dan berkas di disk ini akan hilang.",
            "ALL partitions and files on this disk will be lost.",
        )
        .to_string(),
        (Task::Create, _) => tr(
            "Partisi baru dibuat di ruang kosong. Partisi lain dilepas dulu.",
            "A new partition is made in free space. The others are unmounted first.",
        )
        .to_string(),
        (_, Some((name, sectors))) => format!(
            "{} {name} ({}) {}",
            tr("Semua berkas di partisi", "All files on partition"),
            human(sectors * 512),
            tr("akan hilang.", "will be lost.")
        ),
        _ => String::new(),
    };
    let warn = match task {
        Task::Create | Task::Repair => "",
        _ => tr("Tidak bisa dibatalkan.", "This cannot be undone."),
    };
    Dialog::Confirm(format!("{}\n{disk}\n\n{what}\n{warn}", task.name()), args, false)
}

impl Setup {
    fn new(task: Task, on: Target) -> Self {
        let size = on.gap.map(|g| (g.1 / 2048).to_string()).unwrap_or_default();
        Setup {
            task,
            on,
            fs: 0,
            label: "DATA".into(),
            size,
            field: 0,
        }
    }

    fn fields(&self) -> usize {
        if self.task == Task::Create {
            3
        } else {
            2
        }
    }

    /// The request, or why the values do not do.
    fn request(&self) -> Result<Vec<String>, String> {
        let t = &self.on;
        let disk_sectors = t.disk_sectors.to_string();
        let mut v: Vec<String> = Vec::new();
        match (self.task, &t.part, t.gap) {
            (Task::Create, _, Some((start, room))) => {
                let mb: u64 = self.size.parse().unwrap_or(0);
                let max = room / 2048;
                if !(64..=max).contains(&mb) {
                    return Err(format!(
                        "{} 64 - {max} MB.",
                        tr("Ukuran harus", "The size must be")
                    ));
                }
                v.extend(["create".into(), t.disk.clone(), disk_sectors, start.to_string()]);
                v.push((mb * 2048).to_string());
            }
            (Task::Format, Some((name, sectors)), _) => {
                v.extend(["format".into(), name.clone(), sectors.to_string()]);
            }
            _ => v.extend(["wipe".into(), t.disk.clone(), disk_sectors]),
        }
        v.extend([FsType::ALL[self.fs].key().into(), self.label.clone()]);
        Ok(v)
    }
}

pub struct Row {
    pub title: String,
    pub detail: String,
}

/// The two lines shown for a volume.
pub fn describe(d: &Disk, v: &Volume) -> Row {
    let what = match d.bus {
        Bus::Sd => tr("Kartu SD", "SD card").to_string(),
        Bus::Usb if d.model.is_empty() => "USB".to_string(),
        Bus::Usb => format!("USB {}", d.model),
        Bus::Fixed => tr("Disk", "Disk").to_string(),
        Bus::Gone => tr("Sudah dicabut", "Pulled out").to_string(),
    };
    let place = v.mounts.first().map_or(v.name.as_str(), String::as_str);
    let title = format!("{what} - {}", place.strip_prefix("/media/").unwrap_or(place));
    let detail = if d.bus == Bus::Gone {
        tr(
            "Dicabut sebelum dilepas. Klik Lepas.",
            "Pulled out while mounted. Click Remove.",
        )
        .to_string()
    } else if let Some((total, free)) = v.space {
        let ro = if v.read_only {
            tr(", hanya baca", ", read only")
        } else {
            ""
        };
        format!(
            "{} {} {} ({}{ro})",
            human(free),
            tr("kosong dari", "free of"),
            human(total),
            v.fstype
        )
    } else {
        let state = if d.system() || !d.removable() {
            tr("Tidak terpasang", "Not mounted")
        } else {
            tr("Belum terpasang", "Not mounted yet")
        };
        format!("{state}, {}", human(v.size))
    };
    Row { title, detail }
}

pub struct View {
    disks: Vec<Disk>,
    /// Disk number of every row, and volume number unless the row is free space.
    rows: Vec<(usize, Option<usize>)>,
    sel: usize,
    top: usize,
    pub busy: Option<&'static str>,
    pub dialog: Option<Dialog>,
    held: Option<usize>,
    last: (u32, usize),
}

/// Where the buttons are.
fn button(i: usize) -> Rect {
    Rect::new(6 + 86 * i as i32, BUTTON_Y, 82, 26)
}

/// A box of `h` pixels in the middle of the window.
fn dialog_box(h: i32) -> Rect {
    Rect::new(30, (H - h) / 2, W - 60, h)
}

fn menu_item(b: Rect, i: usize) -> Rect {
    Rect::new(b.x + 14, b.y + 34 + 30 * i as i32, b.w - 28, 26)
}

fn menu_height(n: usize) -> i32 {
    34 + 30 * n as i32 + 40
}

const SETUP_H: i32 = 180;
const CONFIRM_H: i32 = 190;

fn radio(b: Rect, i: usize) -> Rect {
    Rect::new(b.x + 110 + 84 * i as i32, b.y + 34, 76, 20)
}

fn field(b: Rect, row: usize) -> Rect {
    Rect::new(b.x + 110, b.y + 30 + 30 * row as i32, 150, 22)
}

/// Where the password box sits.
fn password_at(d: &PasswordDialog) -> (i32, i32) {
    let (w, h) = d.size();
    ((W - w) / 2, (H - h) / 2)
}

impl View {
    pub fn new(disks: Vec<Disk>) -> Self {
        let mut v = View {
            disks: Vec::new(),
            rows: Vec::new(),
            sel: 0,
            top: 0,
            busy: None,
            dialog: None,
            held: None,
            last: (0, usize::MAX),
        };
        v.update(disks);
        // Start on the first USB drive, the one there is something to do with.
        if let Some(i) = v
            .rows
            .iter()
            .position(|r| v.disks[r.0].removable() && r.1.is_some())
        {
            v.select(i);
        }
        v
    }

    /// What a row stands for, to find it again after a new scan.
    fn key_of(&self, row: (usize, Option<usize>)) -> String {
        let d = &self.disks[row.0];
        row.1
            .map_or_else(|| format!("free:{}", d.name), |v| d.volumes[v].name.clone())
    }

    /// Take a fresh scan, keeping the selected row.
    pub fn update(&mut self, disks: Vec<Disk>) {
        let name = self.rows.get(self.sel).map(|&r| self.key_of(r));
        let new_usb = disks
            .iter()
            .find(|d| d.removable() && !self.disks.iter().any(|o| o.name == d.name))
            .map(|d| d.name.clone());
        let first = self.disks.is_empty();
        self.disks = disks;
        self.rows = self
            .disks
            .iter()
            .enumerate()
            .flat_map(|(i, d)| {
                let free = d.removable() && d.bus == Bus::Usb && (d.gap.is_some() || d.volumes.is_empty());
                (0..d.volumes.len())
                    .map(move |j| (i, Some(j)))
                    .chain(free.then_some((i, None)))
            })
            .collect();
        // Jump to a drive that was just plugged in.
        let at = new_usb
            .filter(|_| !first)
            .and_then(|n| self.rows.iter().position(|r| self.disks[r.0].name == n))
            .or_else(|| self.rows.iter().position(|&r| Some(self.key_of(r)) == name));
        self.select(at.unwrap_or(self.sel.min(self.rows.len().saturating_sub(1))));
    }

    fn select(&mut self, i: usize) {
        self.sel = i;
        self.top = self.top.clamp((i + 1).saturating_sub(ROWS), i);
        self.top = self.top.min(self.rows.len().saturating_sub(ROWS));
    }

    fn selected(&self) -> Option<(&Disk, Option<&Volume>)> {
        let &(d, v) = self.rows.get(self.sel)?;
        let d = &self.disks[d];
        Some((d, v.map(|v| &d.volumes[v])))
    }

    /// The tasks for the selected row, and what they work on.
    fn tasks(&self) -> Option<(Vec<Task>, Target)> {
        let (d, v) = self.selected()?;
        if d.bus != Bus::Usb || !d.removable() {
            return None;
        }
        let part = v.filter(|v| v.number > 0);
        let mut tasks = Vec::new();
        if part.is_some() {
            tasks.extend([Task::Format, Task::Delete]);
        }
        if d.gap.is_some() {
            tasks.push(Task::Create);
        }
        tasks.push(Task::Wipe);
        let target = Target {
            disk: d.name.clone(),
            disk_sectors: d.size / 512,
            model: d.model.clone(),
            part: part.map(|v| (v.name.clone(), v.size / 512)),
            gap: d.gap,
        };
        Some((tasks, target))
    }

    /// The checks for the selected row.
    fn checks(&self) -> (Vec<Task>, Target) {
        let mut target = Target {
            disk: String::new(),
            disk_sectors: 0,
            model: String::new(),
            part: None,
            gap: None,
        };
        let mut tasks = Vec::new();
        if let Some((d, v)) = self.selected() {
            if d.bus == Bus::Sd {
                tasks.extend([Task::Schedule, Task::Report]);
            } else if d.bus == Bus::Usb && d.removable() {
                if let Some(v) = v {
                    tasks.extend([Task::Check, Task::Repair]);
                    target.disk = d.name.clone();
                    target.disk_sectors = d.size / 512;
                    target.model = d.model.clone();
                    target.part = Some((v.name.clone(), v.size / 512));
                }
            }
        }
        tasks.push(Task::Apps);
        (tasks, target)
    }

    /// What the first three buttons do now; `None` greys one out.
    fn actions(&self) -> [Option<Action>; 3] {
        let Some((d, v)) = self.selected().filter(|_| self.busy.is_none()) else {
            return [None, None, None];
        };
        let usb = d.removable();
        let v = v.filter(|_| d.bus != Bus::Gone);
        [
            v.filter(|v| usb && v.mounts.is_empty())
                .map(|v| run(["mount", &v.name])),
            v.and_then(|v| v.mounts.first()).map(|m| Action::Open(m.clone())),
            usb.then(|| run(["eject", &d.name])),
        ]
    }

    fn enabled(&self, i: usize) -> bool {
        match i {
            3 => self.busy.is_none() && self.tasks().is_some(),
            4 => self.busy.is_none(),
            _ => self.actions()[i].is_some(),
        }
    }

    fn activate(&mut self, i: usize) -> Option<Action> {
        if i < 3 {
            return self.actions()[i].take();
        }
        if i == 4 && self.enabled(4) {
            let (tasks, target) = self.checks();
            self.dialog = Some(Dialog::Menu(tasks, 0, target));
        } else if i == 3 && self.enabled(3) {
            self.dialog = self.tasks().map(|(tasks, target)| Dialog::Menu(tasks, 0, target));
        }
        None
    }

    pub fn press(&mut self, x: i32, y: i32, mouse: u8, time: u32) -> Option<Action> {
        if self.dialog.is_some() {
            return if mouse == 1 { self.click(x, y) } else { None };
        }
        if mouse == 4 || mouse == 5 {
            let max = self.rows.len().saturating_sub(ROWS);
            self.top = if mouse == 4 {
                self.top.saturating_sub(1)
            } else {
                (self.top + 1).min(max)
            };
            return None;
        }
        if mouse != 1 {
            return None;
        }
        if LIST.contains(x, y) {
            let i = self.top + ((y - LIST.y - 2).max(0) / ROW) as usize;
            if i >= self.rows.len() {
                return None;
            }
            let double = self.last.1 == i && time.wrapping_sub(self.last.0) < DOUBLE;
            self.last = (time, i);
            self.select(i);
            return double.then(|| self.key(Key::Enter)).flatten();
        }
        self.held = (0..labels().len()).find(|&i| button(i).contains(x, y) && self.enabled(i));
        None
    }

    /// The left button went down on a dialog.
    fn click(&mut self, x: i32, y: i32) -> Option<Action> {
        match self.dialog.as_mut()? {
            Dialog::Password(d, _) => {
                let (dx, dy) = password_at(d);
                d.press(x - dx, y - dy);
                None
            }
            Dialog::Message(_) => self.key(Key::Enter),
            Dialog::Menu(tasks, sel, _) => {
                let b = dialog_box(menu_height(tasks.len()));
                if let Some(i) = (0..tasks.len()).find(|&i| menu_item(b, i).contains(x, y)) {
                    *sel = i;
                    return self.key(Key::Enter);
                }
                let cancel = dialog_buttons(b, false).0;
                cancel.contains(x, y).then(|| self.key(Key::Escape)).flatten()
            }
            Dialog::Setup(s) => {
                let b = dialog_box(SETUP_H);
                if let Some(i) = (0..3).find(|&i| radio(b, i).contains(x, y)) {
                    (s.fs, s.field) = (i, 0);
                }
                if let Some(row) = (1..s.fields()).find(|&r| field(b, r).contains(x, y)) {
                    s.field = row;
                }
                let (ok, cancel) = dialog_buttons(b, true);
                if ok.contains(x, y) {
                    return self.key(Key::Enter);
                }
                cancel
                    .is_some_and(|c| c.contains(x, y))
                    .then(|| self.key(Key::Escape))
                    .flatten()
            }
            Dialog::Confirm(_, _, yes) => {
                let (ok, cancel) = dialog_buttons(dialog_box(CONFIRM_H), true);
                if ok.contains(x, y) {
                    *yes = true;
                } else if cancel.is_some_and(|c| c.contains(x, y)) {
                    *yes = false;
                } else {
                    return None;
                }
                self.key(Key::Enter)
            }
        }
    }

    pub fn release(&mut self, x: i32, y: i32) -> Option<Action> {
        if let Some(Dialog::Password(d, _)) = &mut self.dialog {
            let (dx, dy) = password_at(d);
            let keep = d.remember();
            let outcome = d.release(x - dx, y - dy);
            return self.answered(outcome, keep);
        }
        let i = self.held.take()?;
        button(i).contains(x, y).then(|| self.activate(i)).flatten()
    }

    fn answered(&mut self, outcome: PasswordOutcome, keep: bool) -> Option<Action> {
        match outcome {
            PasswordOutcome::Stay => None,
            PasswordOutcome::Cancel => {
                self.dialog = None;
                None
            }
            PasswordOutcome::Accept(secret) => match self.dialog.take()? {
                Dialog::Password(_, args) => Some(Action::Password(args, secret, keep)),
                _ => None,
            },
        }
    }

    fn dialog_key(&mut self, k: Key) -> Option<Action> {
        match self.dialog.as_mut()? {
            Dialog::Password(d, _) => {
                let symbol = match k {
                    // Latin-1 keysyms equal their code points.
                    Key::Char(c) => u32::from(c),
                    Key::Backspace => 0xff08,
                    Key::Enter => 0xff0d,
                    Key::Escape => 0xff1b,
                    _ => return None,
                };
                let keep = d.remember();
                let outcome = d.key(symbol, false);
                return self.answered(outcome, keep);
            }
            Dialog::Message(_) => {
                if matches!(k, Key::Enter | Key::Escape) {
                    self.dialog = None;
                }
            }
            Dialog::Menu(tasks, sel, target) => match k {
                Key::Up => *sel = sel.saturating_sub(1),
                Key::Down | Key::Tab => *sel = (*sel + 1) % tasks.len(),
                Key::Escape => self.dialog = None,
                Key::Enter => {
                    let (task, target) = (tasks[*sel], target.clone());
                    self.dialog = None;
                    let disk_args = |how: &str| {
                        let (name, sectors) = target.part.clone().unwrap_or_default();
                        vec!["scan".into(), name, sectors.to_string(), how.into()]
                    };
                    match task {
                        Task::Check => return Some(Action::Run(disk_args("check"))),
                        Task::Report => return Some(run(["report"])),
                        Task::Apps => return Some(run(["apps-check"])),
                        Task::Repair => {
                            self.dialog = Some(confirm(task, &target, disk_args("repair")));
                            return None;
                        }
                        Task::Schedule => return Some(run(["schedule"])),
                        _ => {}
                    }
                    self.dialog = Some(match (task, &target.part) {
                        (Task::Delete, Some((name, sectors))) => {
                            let args = vec!["delete".into(), name.clone(), sectors.to_string()];
                            confirm(task, &target, args)
                        }
                        _ => Dialog::Setup(Setup::new(task, target)),
                    });
                }
                _ => {}
            },
            Dialog::Setup(s) => match k {
                Key::Escape => self.dialog = None,
                Key::Tab | Key::Down => s.field = (s.field + 1) % s.fields(),
                Key::Up => s.field = (s.field + s.fields() - 1) % s.fields(),
                Key::Left if s.field == 0 => s.fs = (s.fs + 2) % 3,
                Key::Right if s.field == 0 => s.fs = (s.fs + 1) % 3,
                Key::Char(c) if s.field == 1 && label_char(c) && s.label.len() < LABEL_MAX => s.label.push(c),
                Key::Char(c) if s.field == 2 && c.is_ascii_digit() && s.size.len() < 8 => s.size.push(c),
                Key::Backspace if s.field == 1 => {
                    s.label.pop();
                }
                Key::Backspace if s.field == 2 => {
                    s.size.pop();
                }
                Key::Enter => {
                    self.dialog = Some(match s.request() {
                        Ok(args) => confirm(s.task, &s.on, args),
                        Err(e) => Dialog::Message(e),
                    });
                }
                _ => {}
            },
            Dialog::Confirm(_, args, yes) => match k {
                Key::Escape => self.dialog = None,
                Key::Tab | Key::Left | Key::Right => *yes = !*yes,
                // Enter alone cancels: erasing takes a deliberate step.
                Key::Enter => {
                    let run = yes.then(|| Action::Run(std::mem::take(args)));
                    self.dialog = None;
                    return run;
                }
                _ => {}
            },
        }
        None
    }

    pub fn key(&mut self, k: Key) -> Option<Action> {
        if self.dialog.is_some() {
            return self.dialog_key(k);
        }
        let n = self.rows.len();
        let [mount, open, _] = self.actions();
        match k {
            Key::Up => self.select(self.sel.saturating_sub(1)),
            Key::Down => self.select((self.sel + 1).min(n.saturating_sub(1))),
            Key::Home => self.select(0),
            Key::End => self.select(n.saturating_sub(1)),
            Key::Enter => return mount.or(open),
            // The underlined first letter of a button.
            Key::Char(c) => {
                let i = labels()
                    .iter()
                    .position(|l| l.starts_with(c.to_ascii_uppercase()))?;
                return self.activate(i);
            }
            Key::Refresh => return Some(Action::Refresh),
            Key::Escape => return Some(Action::Quit),
            _ => {}
        }
        None
    }

    fn status(&self) -> String {
        if let Some(s) = self.busy {
            return s.to_string();
        }
        let Some((d, _)) = self.selected() else {
            return tr("Tidak ada disk", "No disks").to_string();
        };
        if d.bus == Bus::Usb && !d.removable() {
            return tr(
                "USB ini dipakai sistem dan tidak bisa diubah.",
                "The system uses this drive.",
            )
            .into();
        }
        if d.bus == Bus::Sd && d.unused >= 64 << 20 {
            return format!(
                "{} {}, {} {}",
                tr("Kartu", "Card"),
                human(d.size),
                human(d.unused),
                tr("belum dipartisi", "not partitioned")
            );
        }
        if self.disks.iter().any(Disk::removable) {
            tr(
                "Klik Lepas sebelum mencabut USB.",
                "Click Remove before pulling out a drive.",
            )
            .to_string()
        } else {
            tr(
                "Colokkan USB, nanti muncul di sini.",
                "Plug in a USB drive and it shows up here.",
            )
            .to_string()
        }
    }

    pub fn draw(&self, c: &mut Canvas, f: &mut Fonts) {
        c.fill(Rect::new(0, 0, c.w, c.h), FACE);
        c.field(LIST, LIGHT);
        let scroll = self.rows.len() > ROWS;
        let width = LIST.w - 4 - if scroll { BAR } else { 0 };
        for (i, &(d, v)) in self.rows.iter().enumerate().skip(self.top).take(ROWS) {
            let d = &self.disks[d];
            let v = v.map(|v| &d.volumes[v]);
            let r = Rect::new(LIST.x + 2, LIST.y + 2 + (i - self.top) as i32 * ROW, width, ROW);
            let hot = i == self.sel;
            if hot {
                c.fill(r, HILITE);
                c.focus(r, 0xffff80);
            }
            drive(c, r.x + 4, r.y + 5, d.bus);
            let row = v.map_or_else(|| free_row(d), |v| describe(d, v));
            let title = f.fit(&row.title, true, r.w - 48);
            f.text(c, r.x + 42, r.y + 4, &title, true, if hot { LIGHT } else { DARK });
            let space = v.and_then(|v| v.space);
            let meter = if space.is_some() { 110 } else { 0 };
            let detail = f.fit(&row.detail, false, r.w - 52 - meter);
            f.text(
                c,
                r.x + 42,
                r.y + 22,
                &detail,
                false,
                if hot { LIGHT } else { DIM },
            );
            if let Some((total, free)) = space {
                let m = Rect::new(r.x + r.w - 108, r.y + 23, 102, 12);
                c.field(m, LIGHT);
                let used = total.saturating_sub(free);
                let fill = (used as u128 * (m.w - 4) as u128 / total.max(1) as u128) as i32;
                // Berry red when nearly full.
                let color = if used * 10 >= total * 9 {
                    BERRY
                } else if hot {
                    SHADOW
                } else {
                    HILITE
                };
                c.fill(Rect::new(m.x + 2, m.y + 2, fill, m.h - 4), color);
            }
        }
        if scroll {
            let x = LIST.x + LIST.w - 2 - BAR;
            let track = LIST.h - 4;
            c.fill(Rect::new(x, LIST.y + 2, BAR, track), 0xe0e0e0);
            let n = self.rows.len() as i32;
            let thumb = Rect::new(
                x,
                LIST.y + 2 + track * self.top as i32 / n,
                BAR,
                track * ROWS as i32 / n,
            );
            c.fill(thumb, FACE);
            c.raised(thumb);
        }
        for (i, label) in labels().iter().enumerate() {
            let on = self.enabled(i);
            push_button(c, f, button(i), label, on, self.held == Some(i));
            if on {
                underline(c, f, button(i), label, self.held == Some(i));
            }
        }
        let status = Rect::new(2, H - 22, W - 4, 20);
        c.sunken(status);
        let s = f.fit(&self.status(), false, status.w - 12);
        f.text(c, status.x + 6, status.y + 3, &s, false, DARK);
    }

    /// Put the open dialog on top.
    pub fn draw_dialog(&mut self, c: &mut Canvas, f: &mut Fonts) {
        if let Some(d) = &mut self.dialog {
            draw_dialog(c, f, d);
        }
    }
}

fn labels() -> [&'static str; 5] {
    [
        tr("Pasang", "Mount"),
        tr("Buka", "Open"),
        tr("Lepas", "Remove"),
        tr("Atur...", "Edit..."),
        "ScanDisk",
    ]
}

/// The row for the room left on a disk.
fn free_row(d: &Disk) -> Row {
    let model = if d.model.is_empty() {
        String::new()
    } else {
        format!(" {}", d.model)
    };
    let title = format!("USB{model} - {}", tr("ruang kosong", "free space"));
    let room = d.gap.map_or(d.size, |g| g.1 * 512);
    Row {
        title,
        detail: format!("{}, {}", tr("Belum dipartisi", "Not partitioned"), human(room)),
    }
}

fn push_button(c: &mut Canvas, f: &mut Fonts, r: Rect, label: &str, on: bool, held: bool) {
    c.fill(r, FACE);
    if held {
        c.pressed(r);
    } else {
        c.raised(r);
    }
    let d = held as i32;
    let (x, y) = (
        r.x + (r.w - f.width(label, false)) / 2 + d,
        r.y + (r.h - LINE_H) / 2 + d,
    );
    if !on {
        f.text(c, x + 1, y + 1, label, false, LIGHT);
    }
    f.text(c, x, y, label, false, if on { DARK } else { SHADOW });
}

/// Mark the first letter of a label: the key that presses the button.
fn underline(c: &mut Canvas, f: &mut Fonts, r: Rect, label: &str, held: bool) {
    let d = held as i32;
    let (x, y) = (
        r.x + (r.w - f.width(label, false)) / 2 + d,
        r.y + (r.h - LINE_H) / 2 + d,
    );
    if let Some(first) = label.get(..1) {
        let under = f.width(first, false);
        c.fill(Rect::new(x, y + 13, under, 1), DARK);
    }
}

fn dialog_buttons(b: Rect, two: bool) -> (Rect, Option<Rect>) {
    let y = b.y + b.h - 34;
    let x = b.x + b.w / 2;
    if two {
        (Rect::new(x - 82, y, 76, 24), Some(Rect::new(x + 6, y, 76, 24)))
    } else {
        (Rect::new(x - 38, y, 76, 24), None)
    }
}

/// Break text into lines that fit, such as error messages of other programs.
fn wrap(f: &mut Fonts, text: &str, max: i32) -> Vec<String> {
    let mut out = Vec::new();
    for l in text.lines() {
        let mut cur = String::new();
        for w in l.split(' ') {
            let longer = if cur.is_empty() {
                w.to_string()
            } else {
                format!("{cur} {w}")
            };
            if cur.is_empty() || f.width(&longer, false) <= max {
                cur = longer;
            } else {
                out.push(std::mem::replace(&mut cur, w.to_string()));
            }
        }
        out.push(f.fit(&cur, false, max));
    }
    out.truncate(10);
    out
}

fn frame(c: &mut Canvas, b: Rect) {
    c.fill(b, FACE);
    c.raised(b);
}

fn focus_button(c: &mut Canvas, r: Rect) {
    c.focus(Rect::new(r.x + 3, r.y + 3, r.w - 6, r.h - 6), DARK);
}

fn lines(c: &mut Canvas, f: &mut Fonts, b: Rect, lines: &[String]) {
    for (i, l) in lines.iter().enumerate() {
        f.text(c, b.x + 14, b.y + 12 + i as i32 * 15, l, false, DARK);
    }
}

fn draw_dialog(c: &mut Canvas, f: &mut Fonts, d: &mut Dialog) {
    match d {
        Dialog::Message(text) => {
            let text = wrap(f, text, W - 90);
            let b = dialog_box(58 + text.len() as i32 * 15);
            frame(c, b);
            lines(c, f, b, &text);
            push_button(c, f, dialog_buttons(b, false).0, "OK", true, false);
        }
        Dialog::Password(d, _) => {
            let ((x, y), (w, h)) = (password_at(d), d.size());
            frame(c, Rect::new(x - 2, y - 2, w + 4, h + 4));
            for (j, row) in d.render().chunks(w as usize).enumerate() {
                for (i, &p) in row.iter().enumerate() {
                    c.set(x + i as i32, y + j as i32, p);
                }
            }
        }
        Dialog::Menu(tasks, sel, _) => {
            let b = dialog_box(menu_height(tasks.len()));
            frame(c, b);
            f.text(
                c,
                b.x + 14,
                b.y + 12,
                if matches!(tasks.last(), Some(Task::Apps)) {
                    "ScanDisk"
                } else {
                    tr("Atur disk", "Edit the disk")
                },
                true,
                DARK,
            );
            for (i, t) in tasks.iter().enumerate() {
                let r = menu_item(b, i);
                push_button(c, f, r, t.name(), true, false);
                if i == *sel {
                    focus_button(c, r);
                }
            }
            push_button(
                c,
                f,
                dialog_buttons(b, false).0,
                tr("Batal", "Cancel"),
                true,
                false,
            );
        }
        Dialog::Setup(s) => {
            let b = dialog_box(SETUP_H);
            frame(c, b);
            f.text(c, b.x + 14, b.y + 10, s.task.name(), true, DARK);
            f.text(
                c,
                b.x + 14,
                b.y + 36,
                tr("Sistem berkas", "File system"),
                false,
                DARK,
            );
            for (i, fs) in FsType::ALL.iter().enumerate() {
                let r = radio(b, i);
                push_button(c, f, r, fs.name(), true, i == s.fs);
                if i == s.fs && s.field == 0 {
                    focus_button(c, r);
                }
            }
            let texts = [
                (tr("Nama", "Name"), &s.label),
                (tr("Ukuran (MB)", "Size (MB)"), &s.size),
            ];
            for (row, (name, value)) in (1..s.fields()).zip(texts) {
                let e = field(b, row);
                f.text(c, b.x + 14, e.y + 4, name, false, DARK);
                c.field(e, LIGHT);
                f.text(c, e.x + 5, e.y + 4, value, false, DARK);
                if s.field == row {
                    let x = e.x + 5 + f.width(value, false);
                    c.fill(Rect::new(x, e.y + 4, 1, LINE_H), DARK);
                }
            }
            let (ok, cancel) = dialog_buttons(b, true);
            push_button(c, f, ok, tr("Lanjut", "Next"), true, false);
            if let Some(r) = cancel {
                push_button(c, f, r, tr("Batal", "Cancel"), true, false);
            }
        }
        Dialog::Confirm(text, _, yes) => {
            let b = dialog_box(CONFIRM_H);
            frame(c, b);
            let text = wrap(f, text, W - 90);
            lines(c, f, b, &text);
            let (ok, cancel) = dialog_buttons(b, true);
            let no = cancel.unwrap_or(ok);
            push_button(c, f, ok, tr("Ya, lanjut", "Yes, go on"), true, false);
            push_button(c, f, no, tr("Batal", "Cancel"), true, false);
            focus_button(c, if *yes { ok } else { no });
        }
    }
}

/// A 32x32 picture of the drive.
fn drive(c: &mut Canvas, x: i32, y: i32, bus: Bus) {
    let mut b = |px: i32, py: i32, w: i32, h: i32, col: u32| c.fill(Rect::new(x + px, y + py, w, h), col);
    match bus {
        Bus::Sd => {
            const INK: u32 = 0x3a1020;
            b(7, 1, 16, 30, INK);
            b(23, 7, 3, 24, INK);
            b(8, 2, 14, 28, 0x5a1030);
            b(22, 8, 3, 22, 0x5a1030);
            for i in 0..4 {
                b(10 + 3 * i, 3, 2, 6, 0xe0c8a8);
            }
            b(10, 15, 13, 11, 0xfff3dc);
            b(12, 18, 9, 2, BERRY);
        }
        _ => {
            const PIXELS: &[u8] = include_bytes!("../assets/disk-32.argb");
            for (i, p) in PIXELS.as_chunks::<4>().0.iter().enumerate() {
                // Only the solid pixels: no blending needed on a Pi 1.
                if p[3] >= 128 {
                    let col = u32::from_le_bytes([p[0], p[1], p[2], 0]);
                    b(i as i32 % 32, i as i32 / 32, 1, 1, col);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::{scan, tests::fake_sys};

    fn disks(info: &str) -> Vec<Disk> {
        let sys = fake_sys(&format!("view{}-{:?}", info.len(), std::thread::current().id()));
        let d = scan(&sys, info, "");
        std::fs::remove_dir_all(sys).unwrap();
        d
    }

    const ROOT: &str = "20 1 179:2 / / rw - ext4 /dev/root rw\n";

    #[test]
    fn keys_follow_the_selected_drive() {
        let mut v = View::new(disks(ROOT));
        // The USB stick is selected at the start.
        assert_eq!(v.key(Key::Enter), Some(run(["mount", "sda1"])));
        assert_eq!(v.key(Key::Char('l')), Some(run(["eject", "sda"])));
        // The system card cannot be mounted, removed or changed, only opened where mounted.
        v.key(Key::Home);
        v.key(Key::Down);
        for c in ['l', 'p', 'a'] {
            assert_eq!(v.key(Key::Char(c)), None);
        }
        assert!(v.dialog.is_none());
        assert_eq!(v.key(Key::Enter), Some(Action::Open("/".into())));
        v.update(disks(&format!(
            "{ROOT}30 20 8:1 / /media/FOTO rw - vfat /dev/sda1 rw\n"
        )));
        v.key(Key::End);
        assert_eq!(v.key(Key::Enter), Some(Action::Open("/media/FOTO".into())));
        assert_eq!(v.key(Key::Char('p')), None);
        v.busy = Some("...");
        assert_eq!(v.key(Key::Char('l')), None);
        assert_eq!(v.key(Key::Char('a')), None);
        assert!(v.dialog.is_none());
    }

    #[test]
    fn erasing_takes_a_deliberate_step() {
        let mut v = View::new(disks(ROOT));
        // Format: menu, settings, confirm. Enter alone cancels.
        for k in [Key::Char('a'), Key::Enter, Key::Enter] {
            assert_eq!(v.key(k), None);
        }
        assert!(matches!(v.dialog, Some(Dialog::Confirm(..))));
        assert_eq!(v.key(Key::Enter), None);
        assert!(v.dialog.is_none());
        // FAT32 and the name DAT.
        for k in [
            Key::Char('a'),
            Key::Enter,
            Key::Right,
            Key::Tab,
            Key::Backspace,
            Key::Enter,
            Key::Tab,
        ] {
            assert_eq!(v.key(k), None);
        }
        let format = run(["format", "sda1", "15631360", "fat32", "DAT"]);
        assert_eq!(v.key(Key::Enter), Some(format));
        // Delete needs no settings.
        for k in [Key::Char('a'), Key::Down, Key::Enter, Key::Tab] {
            assert_eq!(v.key(k), None);
        }
        assert_eq!(v.key(Key::Enter), Some(run(["delete", "sda1", "15631360"])));
    }

    #[test]
    fn a_new_partition_fits_the_free_space() {
        let mut d = disks(ROOT);
        d[1].gap = Some((2048, 1000 * 2048));
        let mut v = View::new(d);
        // The free row comes last and offers a new partition first.
        v.key(Key::End);
        for k in [Key::Char('a'), Key::Enter, Key::Up, Key::Char('9'), Key::Enter] {
            v.key(k);
        }
        assert!(
            matches!(v.dialog, Some(Dialog::Message(_))),
            "10009 MB does not fit"
        );
        v.key(Key::Enter);
        for k in [Key::Char('a'), Key::Enter, Key::Enter, Key::Tab] {
            v.key(k);
        }
        let new = run(["create", "sda", "15633408", "2048", "2048000", "exfat", "DATA"]);
        assert_eq!(v.key(Key::Enter), Some(new));
    }
}
