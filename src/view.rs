//! The window: a list of drives, three buttons, a status line and a dialog. Knows nothing about X.

use crate::disk::{human, Bus, Disk, Volume};
use crate::draw::*;
use crate::tr;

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
    Mount(String),
    Eject(String),
    Open(String),
    Password([String; 2], String),
    Refresh,
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Backspace,
    Up,
    Down,
    Home,
    End,
    Enter,
    Escape,
    Refresh,
}

pub struct Dialog {
    text: String,
    /// The request to repeat with a password, and what was typed so far.
    ask: Option<([String; 2], String)>,
}

impl Dialog {
    pub fn message(text: &str) -> Self {
        Dialog {
            text: text.into(),
            ask: None,
        }
    }
    pub fn password(args: [String; 2]) -> Self {
        let text = tr(
            "Perlu hak administrator.\nMasukkan kata sandi Anda (sudo):",
            "This needs administrator rights.\nEnter your password (sudo):",
        );
        Dialog {
            text: text.into(),
            ask: Some((args, String::new())),
        }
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
    /// Disk and volume number of every row.
    rows: Vec<(usize, usize)>,
    sel: usize,
    top: usize,
    pub busy: Option<&'static str>,
    pub dialog: Option<Dialog>,
    held: Option<usize>,
    last: (u32, usize),
}

/// Where the three buttons are.
fn button(i: usize) -> Rect {
    Rect::new(6 + 104 * i as i32, BUTTON_Y, 98, 26)
}

fn dialog_box(lines: usize, ask: bool) -> Rect {
    let h = 58 + lines as i32 * 15 + if ask { 30 } else { 0 };
    Rect::new(30, (H - h) / 2, W - 60, h)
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
        if let Some(i) = v.rows.iter().position(|r| v.disks[r.0].removable()) {
            v.select(i);
        }
        v
    }

    /// Take a fresh scan, keeping the selected volume.
    pub fn update(&mut self, disks: Vec<Disk>) {
        let name = self.selected().map(|(_, v)| v.name.clone());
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
            .flat_map(|(i, d)| (0..d.volumes.len()).map(move |j| (i, j)))
            .collect();
        // Jump to a drive that was just plugged in.
        let at = new_usb
            .filter(|_| !first)
            .and_then(|n| self.rows.iter().position(|r| self.disks[r.0].name == n))
            .or_else(|| {
                self.rows
                    .iter()
                    .position(|r| Some(&self.disks[r.0].volumes[r.1].name) == name.as_ref())
            });
        self.select(at.unwrap_or(self.sel.min(self.rows.len().saturating_sub(1))));
    }

    fn select(&mut self, i: usize) {
        self.sel = i;
        self.top = self.top.clamp((i + 1).saturating_sub(ROWS), i);
        self.top = self.top.min(self.rows.len().saturating_sub(ROWS));
    }

    fn selected(&self) -> Option<(&Disk, &Volume)> {
        let &(d, v) = self.rows.get(self.sel)?;
        Some((&self.disks[d], &self.disks[d].volumes[v]))
    }

    /// What each button does now; `None` greys it out.
    fn actions(&self) -> [Option<Action>; 3] {
        let Some((d, v)) = self.selected().filter(|_| self.busy.is_none()) else {
            return [None, None, None];
        };
        let usb = d.removable();
        [
            (usb && v.mounts.is_empty() && d.bus != Bus::Gone).then(|| Action::Mount(v.name.clone())),
            v.mounts
                .first()
                .filter(|_| d.bus != Bus::Gone)
                .map(|m| Action::Open(m.clone())),
            usb.then(|| Action::Eject(d.name.clone())),
        ]
    }

    pub fn press(&mut self, x: i32, y: i32, mouse: u8, time: u32) -> Option<Action> {
        if let Some(d) = &self.dialog {
            let b = dialog_box(d.text.lines().count(), d.ask.is_some());
            let (ok, cancel) = dialog_buttons(b, d.ask.is_some());
            if mouse == 1 && ok.contains(x, y) {
                return self.key(Key::Enter);
            }
            if mouse == 1 && cancel.is_some_and(|c| c.contains(x, y)) {
                return self.key(Key::Escape);
            }
            return None;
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
        self.held = (0..3).find(|&i| button(i).contains(x, y) && self.actions()[i].is_some());
        None
    }

    pub fn release(&mut self, x: i32, y: i32) -> Option<Action> {
        let i = self.held.take()?;
        button(i)
            .contains(x, y)
            .then(|| self.actions()[i].take())
            .flatten()
    }

    pub fn key(&mut self, k: Key) -> Option<Action> {
        if let Some(d) = &mut self.dialog {
            match (k, &mut d.ask) {
                (Key::Escape, _) | (Key::Enter, None) => self.dialog = None,
                (Key::Enter, Some(_)) => {
                    let (args, password) = self.dialog.take()?.ask?;
                    return Some(Action::Password(args, password));
                }
                (Key::Char(c), Some((_, p))) if p.len() < 128 => p.push(c),
                (Key::Backspace, Some((_, p))) => {
                    p.pop();
                }
                _ => {}
            }
            return None;
        }
        let n = self.rows.len();
        let [mount, open, eject] = self.actions();
        match k {
            Key::Up => self.select(self.sel.saturating_sub(1)),
            Key::Down => self.select((self.sel + 1).min(n.saturating_sub(1))),
            Key::Home => self.select(0),
            Key::End => self.select(n.saturating_sub(1)),
            Key::Enter => return mount.or(open),
            Key::Char('p' | 'P') => return mount,
            Key::Char('b' | 'B') => return open,
            Key::Char('l' | 'L') => return eject,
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
            let (d, v) = (&self.disks[d], &self.disks[d].volumes[v]);
            let r = Rect::new(LIST.x + 2, LIST.y + 2 + (i - self.top) as i32 * ROW, width, ROW);
            let hot = i == self.sel;
            if hot {
                c.fill(r, HILITE);
                c.focus(r, 0xffff80);
            }
            drive(c, r.x + 4, r.y + 5, d.bus);
            let row = describe(d, v);
            let title = f.fit(&row.title, true, r.w - 48);
            f.text(c, r.x + 42, r.y + 4, &title, true, if hot { LIGHT } else { DARK });
            let meter = if v.space.is_some() { 110 } else { 0 };
            let detail = f.fit(&row.detail, false, r.w - 52 - meter);
            f.text(
                c,
                r.x + 42,
                r.y + 22,
                &detail,
                false,
                if hot { LIGHT } else { DIM },
            );
            if let Some((total, free)) = v.space {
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
        let labels = [tr("Pasang", "Mount"), tr("Buka", "Open"), tr("Lepas", "Remove")];
        for (i, (label, on)) in labels.iter().zip(self.actions()).enumerate() {
            push_button(c, f, button(i), label, on.is_some(), self.held == Some(i));
            if on.is_some() {
                underline(c, f, button(i), label, self.held == Some(i));
            }
        }
        let status = Rect::new(2, H - 22, W - 4, 20);
        c.sunken(status);
        let s = f.fit(&self.status(), false, status.w - 12);
        f.text(c, status.x + 6, status.y + 3, &s, false, DARK);
        if let Some(d) = &self.dialog {
            draw_dialog(c, f, d);
        }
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

fn draw_dialog(c: &mut Canvas, f: &mut Fonts, d: &Dialog) {
    let lines = wrap(f, &d.text, W - 90);
    let b = dialog_box(lines.len(), d.ask.is_some());
    c.fill(b, FACE);
    c.raised(b);
    for (i, l) in lines.iter().enumerate() {
        f.text(c, b.x + 14, b.y + 14 + i as i32 * 15, l, false, DARK);
    }
    if let Some((_, password)) = &d.ask {
        let e = Rect::new(b.x + 14, b.y + 18 + lines.len() as i32 * 15, b.w - 28, 22);
        c.field(e, LIGHT);
        let stars = f.fit(&"*".repeat(password.chars().count()), false, e.w - 12);
        f.text(c, e.x + 5, e.y + 4, &stars, false, DARK);
        let caret = e.x + 5 + f.width(&stars, false);
        c.fill(Rect::new(caret, e.y + 4, 1, LINE_H), DARK);
    }
    let (ok, cancel) = dialog_buttons(b, d.ask.is_some());
    push_button(c, f, ok, "OK", true, false);
    if let Some(r) = cancel {
        push_button(c, f, r, tr("Batal", "Cancel"), true, false);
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
        let sys = fake_sys(&format!("view{}", info.len()));
        let d = scan(&sys, info, "");
        std::fs::remove_dir_all(sys).unwrap();
        d
    }

    #[test]
    fn keys_follow_the_selected_drive() {
        let root = "20 1 179:2 / / rw - ext4 /dev/root rw\n";
        let mut v = View::new(disks(root));
        // The USB stick is selected at the start.
        assert_eq!(v.key(Key::Enter), Some(Action::Mount("sda1".into())));
        assert_eq!(v.key(Key::Char('l')), Some(Action::Eject("sda".into())));
        // The system card cannot be mounted or removed, only opened where mounted.
        v.key(Key::Home);
        v.key(Key::Down);
        assert_eq!(v.key(Key::Char('l')), None);
        assert_eq!(v.key(Key::Char('p')), None);
        assert_eq!(v.key(Key::Enter), Some(Action::Open("/".into())));
        v.update(disks(&format!(
            "{root}30 20 8:1 / /media/FOTO rw - vfat /dev/sda1 rw\n"
        )));
        v.key(Key::End);
        assert_eq!(v.key(Key::Enter), Some(Action::Open("/media/FOTO".into())));
        assert_eq!(v.key(Key::Char('p')), None);
        v.busy = Some("...");
        assert_eq!(v.key(Key::Char('l')), None);
    }

    #[test]
    fn a_password_is_typed_and_sent() {
        let mut v = View::new(Vec::new());
        v.dialog = Some(Dialog::password(["eject".into(), "sda".into()]));
        for k in [Key::Char('a'), Key::Char('x'), Key::Backspace, Key::Char('b')] {
            assert_eq!(v.key(k), None);
        }
        let sent = Action::Password(["eject".into(), "sda".into()], "ab".into());
        assert_eq!(v.key(Key::Enter), Some(sent));
        assert!(v.dialog.is_none());
    }
}
