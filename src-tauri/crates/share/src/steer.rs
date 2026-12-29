//! Decides which PC the mouse and keyboard act on. Knows nothing of Windows or the network: it is told what
//! happens, and says what is to be done.

use std::collections::HashMap;

use crate::layout::Layout;
use crate::wire::{Edge, Id, Key, Message, Side};

/// To be done in this order.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Act {
    Send(Id, Message),
    /// Hide the pointer: it is on another PC.
    Hide,
    /// Show it again, where it comes in over the edge.
    Show(Option<Edge>),
    /// It comes from another PC.
    Welcome(Edge),
    /// Nobody controls this PC any more.
    Farewell,
    /// What another PC does here.
    Step(i16, i16),
    Button(u8, bool),
    Wheel(bool, i16),
    Press(Key, bool),
    /// Send what was copied here.
    ShareText(Id),
    /// It was copied on that one.
    TakeText(Id, String),
    /// Who is connected, where they stand or where the pointer is changed.
    Changed,
}

/// Text that is longer is not taken in.
pub const LONGEST_TEXT: usize = 1 << 20;
const ESCAPE: u16 = 0x1b;
const CONTROL: [u16; 3] = [0x11, 0xa2, 0xa3];
const ALT: [u16; 3] = [0x12, 0xa4, 0xa5];

/// Shift changes the name of some keys while they are held, but not their place.
fn is_same(a: &Key, b: &Key) -> bool {
    let has_place = a.scan != 0 || b.scan != 0;
    if has_place {
        (a.scan, a.extended) == (b.scan, b.extended)
    } else {
        a.vk == b.vk
    }
}

#[derive(Default)]
struct Keys(Vec<Key>);

impl Keys {
    fn has(&self, key: &Key) -> bool {
        self.0.iter().any(|held| is_same(held, key))
    }

    fn add(&mut self, key: Key) {
        if !self.has(&key) {
            self.0.push(key);
        }
    }

    /// Whether it was there.
    fn remove(&mut self, key: &Key) -> bool {
        let before = self.0.len();
        self.0.retain(|held| !is_same(held, key));
        self.0.len() < before
    }

    fn has_one_of(&self, names: &[u16]) -> bool {
        self.0.iter().any(|key| names.contains(&key.vk))
    }
}

/// Windows keeps the mouse and keyboard of one PC from the program in front on another: on `id` if `there`, and
/// otherwise those of `id` here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Kept {
    pub there: bool,
    pub id: Id,
}

pub struct Steer {
    pub me: Id,
    pub layout: Layout,
    pub shares_text: bool,
    names: HashMap<Id, String>,
    /// The PC that the mouse and keyboard of this one act on, if it is another.
    there: Option<Id>,
    /// Where the pointer left this one.
    out: Option<Edge>,
    /// The PC whose mouse and keyboard act on this one.
    guest: Option<Id>,
    /// The last time that this happened, until the user has read it.
    kept: Option<Kept>,
    /// Pressed while they acted on this PC, so this one has to see them released.
    keys_here: Keys,
    buttons_here: u8,
    keys_there: Keys,
    buttons_there: u8,
    /// Still held, though the PC that saw them pressed was told that they were released.
    old_keys: Keys,
    old_buttons: u8,
    guest_keys: Keys,
    guest_buttons: u8,
    /// What has arrived of a longer text.
    texts: HashMap<Id, String>,
    acts: Vec<Act>,
}

impl Steer {
    pub fn new(me: Id, name: String, mut layout: Layout, shares_text: bool) -> Steer {
        layout.include(me, &[(me, name.clone())]);
        Steer {
            me,
            layout,
            shares_text,
            names: HashMap::from([(me, name)]),
            there: None,
            out: None,
            guest: None,
            kept: None,
            keys_here: Keys::default(),
            buttons_here: 0,
            keys_there: Keys::default(),
            buttons_there: 0,
            old_keys: Keys::default(),
            old_buttons: 0,
            guest_keys: Keys::default(),
            guest_buttons: 0,
            texts: HashMap::new(),
            acts: Vec::new(),
        }
    }

    pub fn acts(&mut self) -> Vec<Act> {
        std::mem::take(&mut self.acts)
    }

    pub fn there(&self) -> Option<Id> {
        self.there
    }

    pub fn guest(&self) -> Option<Id> {
        self.guest
    }

    fn send(&mut self, to: Id, message: Message) {
        self.acts.push(Act::Send(to, message));
    }

    // ---- What the user does on this PC. Each returns whether Windows is not to see it. ----

    /// `pushed` is the edge of the desktop that the pointer was moved against.
    pub fn moved(&mut self, dx: i32, dy: i32, pushed: Option<Edge>) -> bool {
        if let Some(there) = self.there {
            let short = |d: i32| d.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
            let (dx, dy) = (short(dx), short(dy));
            if (dx, dy) != (0, 0) {
                self.send(there, Message::Move { dx, dy });
            }
            return true;
        }
        // While something is dragged, the pointer stays.
        let Some(edge) = pushed.filter(|_| self.buttons_here == 0) else {
            return false;
        };
        let Some(to) = self.beside(self.me, edge.side) else {
            return false;
        };
        self.dismiss(to);
        self.out = Some(edge);
        self.acts.push(Act::Hide);
        self.go(to, edge);
        true
    }

    pub fn button(&mut self, button: u8, down: bool) -> bool {
        let bit = 1 << button;
        if !down {
            if self.old_buttons & bit != 0 {
                self.old_buttons &= !bit;
                return true;
            }
            if self.buttons_there & bit == 0 {
                self.buttons_here &= !bit;
                return false;
            }
        }
        let Some(there) = self.there else {
            self.old_buttons &= !bit;
            self.buttons_here |= bit;
            return false;
        };
        if down {
            self.buttons_there |= bit;
        } else {
            self.buttons_there &= !bit;
        }
        self.send(there, Message::Button { button, down });
        true
    }

    pub fn wheel(&mut self, sideways: bool, delta: i16) -> bool {
        let Some(there) = self.there else {
            return false;
        };
        self.send(there, Message::Wheel { sideways, delta });
        true
    }

    pub fn key(&mut self, key: Key, down: bool) -> bool {
        if !down {
            if self.old_keys.remove(&key) {
                return true;
            }
            if !self.keys_there.remove(&key) {
                self.keys_here.remove(&key);
                return false;
            }
        } else if self.old_keys.has(&key) {
            // Windows repeats keys that are held.
            return true;
        }
        let Some(there) = self.there else {
            self.keys_here.add(key);
            return false;
        };
        if down {
            if self.keys_here.has(&key) {
                return true;
            }
            self.keys_there.add(key);
            let holds = |names: &[u16]| {
                self.keys_here.has_one_of(names) || self.keys_there.has_one_of(names)
            };
            if key.vk == ESCAPE && holds(&CONTROL) && holds(&ALT) {
                self.come_back(None);
                return true;
            }
        }
        self.send(there, Message::Press { key, down });
        true
    }

    /// Windows shows something that no program may touch, such as the lock screen. What is released
    /// there goes unnoticed.
    pub fn lost(&mut self) {
        self.come_back(None);
        if let Some(guest) = self.guest {
            self.send(guest, Message::Leave);
            self.end_visit();
        }
        self.keys_here = Keys::default();
        self.old_keys = Keys::default();
        (self.buttons_here, self.old_buttons) = (0, 0);
    }

    /// The pointer moves on this PC while it is meant to be on another: a program in front that was opened as
    /// administrator gets it, and nothing of it is seen here.
    pub fn taken_here(&mut self) {
        self.come_back(None);
    }

    pub fn kept(&self) -> Option<Kept> {
        self.kept
    }

    /// The user has read it.
    pub fn read_kept(&mut self) {
        self.kept = None;
        self.acts.push(Act::Changed);
    }

    // ---- What the other PCs do ----

    pub fn joined(&mut self, id: Id, name: String) {
        self.names.insert(id, name);
        if !self.arrange() {
            let layout = self.layout.message();
            self.send(id, layout);
        }
        self.acts.push(Act::Changed);
    }

    pub fn left(&mut self, id: Id) {
        self.names.remove(&id);
        self.texts.remove(&id);
        if self.there == Some(id) {
            self.come_back(None);
        }
        if self.guest == Some(id) {
            self.end_visit();
        }
        self.acts.push(Act::Changed);
    }

    /// The pointer was pushed against an edge by the guest.
    pub fn pushed_by_guest(&mut self, edge: Edge) {
        if let Some(guest) = self.guest {
            self.send(guest, Message::Over(edge));
        }
    }

    /// The pointer does not follow the guest. It gets it back instead of being stuck here.
    pub fn kept_from_guest(&mut self) {
        if let Some(guest) = self.guest {
            self.unheard();
            self.send(guest, Message::Kept);
            // For programs that do not know the other one.
            self.send(guest, Message::Leave);
            self.end_visit();
        }
    }

    /// What the guest types or clicks does not arrive. Its keys must not go elsewhere in the middle of a word.
    pub fn unheard(&mut self) {
        if let Some(id) = self.guest {
            self.say_kept(Kept { there: false, id });
        }
    }

    fn say_kept(&mut self, kept: Kept) {
        if self.kept != Some(kept) {
            self.kept = Some(kept);
            self.acts.push(Act::Changed);
        }
    }

    pub fn said(&mut self, from: Id, message: Message) {
        let is_guest = self.guest == Some(from);
        match message {
            Message::Alive | Message::Hello { .. } => {}
            Message::Layout { rev, by, cells } => {
                let theirs = Layout { rev, by, cells };
                if theirs.is_newer_than(&self.layout) {
                    self.layout = theirs;
                    self.arrange();
                    self.acts.push(Act::Changed);
                } else if self.layout.is_newer_than(&theirs) {
                    let layout = self.layout.message();
                    self.send(from, layout);
                }
            }
            Message::Enter(edge) => {
                if self.there == Some(from) {
                    // Both at the same time.
                    self.forget_there();
                    self.acts.push(Act::Show(None));
                } else {
                    self.come_back(None);
                }
                self.dismiss(from);
                self.guest = Some(from);
                self.acts.push(Act::Welcome(edge));
                self.acts.push(Act::Changed);
            }
            Message::Leave => {
                if self.there == Some(from) {
                    self.forget_there();
                    self.acts.push(Act::Show(None));
                    self.acts.push(Act::Changed);
                }
                if is_guest {
                    self.end_visit();
                    self.share_text(from);
                }
            }
            Message::Kept => {
                if self.there == Some(from) {
                    self.come_back(self.out);
                    let (there, id) = (true, from);
                    self.say_kept(Kept { there, id });
                }
            }
            Message::Over(edge) => {
                if self.there != Some(from) || self.buttons_there != 0 {
                    return;
                }
                match self.beside(from, edge.side) {
                    Some(to) if to == self.me => {
                        let side = edge.side.opposite();
                        self.come_back(Some(Edge { side, ..edge }));
                    }
                    Some(to) => {
                        self.forget_there();
                        self.send(from, Message::Leave);
                        self.go(to, edge);
                    }
                    None => {}
                }
            }
            Message::Move { dx, dy } if is_guest => self.acts.push(Act::Step(dx, dy)),
            Message::Button { button, down } if is_guest => {
                let bit = 1 << button;
                if down {
                    self.guest_buttons |= bit;
                } else {
                    self.guest_buttons &= !bit;
                }
                self.acts.push(Act::Button(button, down));
            }
            Message::Wheel { sideways, delta } if is_guest => {
                self.acts.push(Act::Wheel(sideways, delta));
            }
            Message::Press { key, down } if is_guest => {
                if down {
                    self.guest_keys.add(key);
                } else {
                    self.guest_keys.remove(&key);
                }
                self.acts.push(Act::Press(key, down));
            }
            // What a PC had on its way when the pointer went elsewhere.
            Message::Move { .. }
            | Message::Button { .. }
            | Message::Wheel { .. }
            | Message::Press { .. } => {}
            Message::Copied { text, last } => self.copied(from, &text, last),
        }
    }

    fn copied(&mut self, from: Id, piece: &str, last: bool) {
        let text = self.texts.entry(from).or_default();
        if text.len() <= LONGEST_TEXT {
            text.push_str(piece);
        }
        if !last {
            return;
        }
        let text = self.texts.remove(&from).unwrap_or_default();
        if !self.shares_text || text.is_empty() || text.len() > LONGEST_TEXT {
            return;
        }
        self.acts.push(Act::TakeText(from, text));
        // The pointer went on from there to a third one.
        if let Some(there) = self.there.filter(|there| *there != from) {
            self.share_text(there);
        }
    }

    // ---- What the user does in the window ----

    pub fn put(&mut self, id: Id, place: (i8, i8)) {
        self.layout.put(self.me, id, place);
        self.tell_layout();
    }

    /// One that is connected has its place.
    pub fn forget(&mut self, id: Id) {
        if !self.names.contains_key(&id) {
            self.layout.remove(self.me, id);
            self.tell_layout();
        }
    }

    // ---- Helpers ----

    /// Gives those without a place one. Returns whether everyone was told of a new layout.
    fn arrange(&mut self) -> bool {
        let mut pcs: Vec<_> = self.names.clone().into_iter().collect();
        pcs.sort();
        let changed = self.layout.include(self.me, &pcs);
        if changed {
            self.tell_layout();
        }
        changed
    }

    fn tell_layout(&mut self) {
        let mut others: Vec<_> = self.names.keys().copied().collect();
        others.retain(|id| *id != self.me);
        others.sort();
        for id in others {
            let layout = self.layout.message();
            self.send(id, layout);
        }
        self.acts.push(Act::Changed);
    }

    fn beside(&self, id: Id, side: Side) -> Option<Id> {
        self.layout
            .next(id, side, |id| self.names.contains_key(&id))
    }

    /// `edge` is the one that the pointer left the other PC over.
    fn go(&mut self, to: Id, edge: Edge) {
        self.there = Some(to);
        let side = edge.side.opposite();
        self.send(to, Message::Enter(Edge { side, ..edge }));
        self.share_text(to);
        self.acts.push(Act::Changed);
    }

    fn come_back(&mut self, edge: Option<Edge>) {
        if let Some(there) = self.there {
            self.forget_there();
            self.send(there, Message::Leave);
            self.acts.push(Act::Show(edge));
            self.acts.push(Act::Changed);
        }
    }

    /// The other PC releases what is held as soon as the pointer leaves it.
    fn forget_there(&mut self) {
        self.there = None;
        self.old_keys.0.append(&mut self.keys_there.0);
        self.old_buttons |= std::mem::take(&mut self.buttons_there);
    }

    /// Ends the visit of the guest, unless it is `next`, which knows already.
    fn dismiss(&mut self, next: Id) {
        if let Some(guest) = self.guest {
            if guest != next {
                self.send(guest, Message::Leave);
            }
            self.end_visit();
        }
    }

    fn end_visit(&mut self) {
        for key in std::mem::take(&mut self.guest_keys.0) {
            self.acts.push(Act::Press(key, false));
        }
        for button in 0..5 {
            if self.guest_buttons & (1 << button) != 0 {
                self.acts.push(Act::Button(button, false));
            }
        }
        self.guest_buttons = 0;
        self.guest = None;
        self.acts.push(Act::Farewell);
        self.acts.push(Act::Changed);
    }

    fn share_text(&mut self, to: Id) {
        if self.shares_text {
            self.acts.push(Act::ShareText(to));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Id = Id([1; 16]);
    const B: Id = Id([2; 16]);
    const C: Id = Id([3; 16]);
    const X: Key = key(0x58, 0x2d);
    const RIGHT: Edge = edge(Side::Right);
    const LEFT: Edge = edge(Side::Left);

    const fn key(vk: u16, scan: u16) -> Key {
        Key {
            vk,
            scan,
            extended: false,
        }
    }

    const fn edge(side: Side) -> Edge {
        Edge { side, at: 500 }
    }

    /// A, with B and C to the right of it.
    fn steer() -> Steer {
        let mut steer = Steer::new(A, "a".into(), Layout::default(), true);
        steer.joined(B, "b".into());
        steer.joined(C, "c".into());
        steer.acts();
        steer
    }

    fn there() -> Steer {
        let mut steer = steer();
        assert!(steer.moved(5, 0, Some(RIGHT)));
        assert_eq!(steer.there(), Some(B));
        steer.acts();
        steer
    }

    /// Without those that only tell the window.
    fn acts(steer: &mut Steer) -> Vec<Act> {
        let acts = steer.acts().into_iter();
        acts.filter(|act| *act != Act::Changed).collect()
    }

    fn press(key: Key, down: bool) -> Act {
        Act::Send(B, Message::Press { key, down })
    }

    #[test]
    fn the_pointer_goes_over_and_comes_back() {
        let mut steer = steer();
        assert!(!steer.moved(5, 0, None));
        assert!(!steer.moved(-5, 0, Some(LEFT)));
        assert!(!steer.key(X, true) && !steer.key(X, false) && !steer.wheel(false, 120));
        assert_eq!(acts(&mut steer), []);

        assert!(steer.moved(5, 0, Some(RIGHT)));
        let enter = Act::Send(B, Message::Enter(LEFT));
        assert_eq!(acts(&mut steer), [Act::Hide, enter, Act::ShareText(B)]);
        assert!(steer.moved(5, -1, None) && steer.key(X, true));
        let step = Act::Send(B, Message::Move { dx: 5, dy: -1 });
        assert_eq!(acts(&mut steer), [step, press(X, true)]);

        steer.said(B, Message::Over(edge(Side::Top)));
        steer.said(C, Message::Over(LEFT));
        assert_eq!(acts(&mut steer), []);
        steer.said(B, Message::Over(LEFT));
        let back = [Act::Send(B, Message::Leave), Act::Show(Some(RIGHT))];
        assert_eq!(acts(&mut steer), back);
        assert_eq!(steer.there(), None);
        // B was told that X is released, and this PC never saw it pressed.
        assert!(steer.key(X, true) && steer.key(X, false));
        assert!(!steer.key(X, true));
    }

    #[test]
    fn it_goes_on_to_a_third_one() {
        let mut steer = there();
        steer.said(B, Message::Over(RIGHT));
        assert_eq!(steer.there(), Some(C));
        let enter = Act::Send(C, Message::Enter(LEFT));
        let leave = Act::Send(B, Message::Leave);
        assert_eq!(acts(&mut steer), [leave, enter, Act::ShareText(C)]);
        // What was copied on B goes along.
        let text = |text: &str, last| Message::Copied {
            text: text.into(),
            last,
        };
        steer.said(B, text("one ", false));
        steer.said(B, text("two", true));
        let take = Act::TakeText(B, "one two".into());
        assert_eq!(acts(&mut steer), [take, Act::ShareText(C)]);
        steer.shares_text = false;
        steer.said(B, text("three", true));
        assert_eq!(acts(&mut steer), []);
    }

    #[test]
    fn nothing_that_is_held_gets_stuck() {
        // Pressed here, released there.
        let mut held = steer();
        assert!(!held.key(X, true));
        held.moved(5, 0, Some(RIGHT));
        held.acts();
        assert!(held.key(X, true), "it is not repeated on the other PC");
        assert!(!held.key(X, false));
        assert_eq!(acts(&mut held), []);
        assert!(held.key(X, true));
        assert_eq!(acts(&mut held), [press(X, true)]);

        // While something is dragged, the pointer stays where it is.
        let mut steer = steer();
        assert!(!steer.button(0, true) && !steer.moved(5, 0, Some(RIGHT)));
        assert!(!steer.button(0, false) && steer.moved(5, 0, Some(RIGHT)));
        assert!(steer.button(0, true));
        steer.acts();
        steer.said(B, Message::Over(LEFT));
        assert_eq!(acts(&mut steer), []);
        steer.left(B);
        assert_eq!(steer.there(), None);
        assert!(steer.button(0, false), "this PC never saw it pressed");
        assert!(!steer.button(0, true) && !steer.button(0, false));
    }

    #[test]
    fn a_guest_leaves_nothing_behind() {
        let mut steer = steer();
        let click = Message::Button {
            button: 1,
            down: true,
        };
        steer.said(B, click.clone());
        assert_eq!(acts(&mut steer), [], "it is no guest yet");
        steer.said(B, Message::Enter(LEFT));
        steer.said(B, click);
        steer.said(B, Message::Press { key: X, down: true });
        steer.said(B, Message::Move { dx: 1, dy: 2 });
        let done = [
            Act::Welcome(LEFT),
            Act::Button(1, true),
            Act::Press(X, true),
            Act::Step(1, 2),
        ];
        assert_eq!(acts(&mut steer), done);
        steer.pushed_by_guest(LEFT);
        assert_eq!(acts(&mut steer), [Act::Send(B, Message::Over(LEFT))]);

        let released = [Act::Press(X, false), Act::Button(1, false), Act::Farewell];
        steer.left(B);
        assert_eq!(acts(&mut steer), released);
        assert_eq!(steer.guest(), None);
    }

    #[test]
    fn the_last_one_to_come_in_is_the_guest() {
        let mut steer = there();
        steer.said(C, Message::Enter(LEFT));
        assert_eq!((steer.there(), steer.guest()), (None, Some(C)));
        let leave = Act::Send(B, Message::Leave);
        let done = [leave.clone(), Act::Show(None), Act::Welcome(LEFT)];
        assert_eq!(acts(&mut steer), done);
        steer.said(B, Message::Enter(LEFT));
        assert_eq!(steer.guest(), Some(B));
        steer.acts();
        // The user of this PC takes its own mouse and goes over.
        assert!(steer.moved(5, 0, Some(RIGHT)));
        assert_eq!((steer.there(), steer.guest()), (Some(B), None));
        assert!(!acts(&mut steer).contains(&leave));
    }

    #[test]
    fn there_is_always_a_way_back() {
        let (control, alt) = (key(0xa2, 0x1d), key(0xa4, 0x38));
        let escape = key(ESCAPE, 1);
        let mut steer = there();
        assert!(steer.key(escape, true) && steer.key(escape, false));
        assert_eq!(steer.there(), Some(B));
        assert!(steer.key(control, true) && steer.key(alt, true) && steer.key(escape, true));
        assert_eq!(steer.there(), None);
        // None of them reaches this PC.
        assert!(steer.key(escape, false) && steer.key(alt, false) && steer.key(control, false));
        assert!(!steer.key(escape, true));

        for end in [
            (|steer| steer.left(B)) as fn(&mut Steer),
            |steer| steer.said(B, Message::Leave),
            Steer::lost,
        ] {
            let mut steer = there();
            end(&mut steer);
            assert_eq!(steer.there(), None);
            assert!(acts(&mut steer).contains(&Act::Show(None)));
        }
    }

    #[test]
    fn a_pointer_that_windows_keeps_goes_back() {
        let kept = |there, id| Some(Kept { there, id });
        let mut steer = there();
        steer.said(C, Message::Kept);
        assert_eq!((acts(&mut steer), steer.kept()), (vec![], None));
        steer.key(X, true);
        steer.acts();
        steer.said(B, Message::Kept);
        let leave = Act::Send(B, Message::Leave);
        let back = [leave.clone(), Act::Show(Some(RIGHT))];
        assert_eq!(
            (acts(&mut steer), steer.kept()),
            (back.into(), kept(true, B))
        );
        steer.said(B, Message::Leave);
        assert_eq!((acts(&mut steer), steer.there()), (vec![], None));
        assert!(steer.key(X, false), "this PC never saw it pressed");
        steer.read_kept();
        assert_eq!(steer.kept(), None);

        let mut steer = self::steer();
        steer.unheard();
        steer.kept_from_guest();
        assert_eq!((acts(&mut steer), steer.kept()), (vec![], None));
        steer.said(B, Message::Enter(LEFT));
        steer.acts();
        steer.unheard();
        assert_eq!((steer.kept(), steer.guest()), (kept(false, B), Some(B)));
        steer.kept_from_guest();
        let ended = [Act::Send(B, Message::Kept), leave, Act::Farewell];
        assert_eq!((acts(&mut steer), steer.guest()), (ended.into(), None));
    }

    #[test]
    fn all_agree_on_where_they_stand() {
        let mut pcs =
            [A, B, C].map(|id| Steer::new(id, format!("{}", id.0[0]), Layout::default(), false));
        // B has been used before, and its order counts.
        pcs[1].joined(C, "3".into());
        pcs[1].put(C, (0, 1));
        pcs[1].left(C);
        pcs.iter_mut().for_each(|pc| drop(pc.acts()));
        for (a, b) in [(0, 1), (1, 2), (0, 2)] {
            let (ids, names) = (
                [pcs[a].me, pcs[b].me],
                [a + 1, b + 1].map(|n| n.to_string()),
            );
            pcs[a].joined(ids[1], names[1].clone());
            pcs[b].joined(ids[0], names[0].clone());
        }
        for _ in 0..20 {
            for from in 0..3 {
                let id = pcs[from].me;
                for act in pcs[from].acts() {
                    if let Act::Send(to, message) = act {
                        let to = pcs.iter_mut().find(|pc| pc.me == to);
                        to.unwrap().said(id, message);
                    }
                }
            }
        }
        assert!(pcs.iter_mut().all(|pc| pc.acts().is_empty()), "it ends");
        assert_eq!(pcs[0].layout, pcs[1].layout);
        assert_eq!(pcs[1].layout, pcs[2].layout);
        assert_eq!(pcs[0].layout.cells.len(), 3);
        assert_eq!(pcs[0].layout.next(B, Side::Bottom, |_| true), Some(C));
        pcs[0].forget(B);
        assert_eq!(pcs[0].layout.cells.len(), 3, "it is connected");
        pcs[0].left(B);
        pcs[0].forget(B);
        assert_eq!(pcs[0].layout.cells.len(), 2);
    }
}
