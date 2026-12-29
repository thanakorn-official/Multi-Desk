//! One PC among the others: does what `steer` decides, over the network and on the desktop.

use std::collections::HashMap;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use crate::key;
use crate::layout::Layout;
use crate::mesh::{Event, Linked, Mesh, Options};
use crate::steer::{Act, Kept, LONGEST_TEXT, Steer};
use crate::wire::{Edge, Id, Key, Message, PIECE, cut};

/// The pointer and the keys of this PC.
pub trait Desk: Send + 'static {
    fn hide(&mut self);
    fn show(&mut self, edge: Option<Edge>);
    fn welcome(&mut self, edge: Edge);
    fn farewell(&mut self);
    /// The edge that the pointer was pushed against, if it was.
    fn step(&mut self, dx: i32, dy: i32) -> Option<Edge>;
    /// Whether Windows left the pointer where it was, because of the program in front.
    fn keeps_pointer(&mut self) -> bool;
    /// Whether that program gets nothing that is pressed.
    fn keeps_keys(&mut self) -> bool;
    fn button(&mut self, button: u8, down: bool);
    fn wheel(&mut self, sideways: bool, delta: i16);
    fn press(&mut self, key: Key, down: bool);
}

/// What was copied. Each text has a number, so that none is sent twice.
pub trait Clipboard: Send + 'static {
    fn copied(&mut self) -> Option<(u32, String)>;
    fn take(&mut self, text: &str) -> Option<u32>;
}

enum Job {
    Do(Act),
    End,
}

/// Tells the PC what its user does.
#[derive(Clone)]
pub struct Handle {
    steer: Arc<Mutex<Steer>>,
    jobs: Sender<Job>,
}

impl Handle {
    /// What follows from it is done on another thread, in the order in which it happened.
    pub fn with<T>(&self, change: impl FnOnce(&mut Steer) -> T) -> T {
        let mut steer = self.steer.lock().unwrap_or_else(PoisonError::into_inner);
        let result = change(&mut steer);
        for act in steer.acts() {
            _ = self.jobs.send(Job::Do(act));
        }
        result
    }

    fn on(&self, event: Event) {
        self.with(|steer| match event {
            Event::Joined(id, name) => steer.joined(id, name),
            Event::Said(id, message) => steer.said(id, message),
            Event::Left(id) => steer.left(id),
        });
    }
}

pub struct Setup {
    pub me: Id,
    pub name: String,
    pub key: key::Key,
    pub layout: Layout,
    pub shares_text: bool,
    pub options: Options,
}

pub struct Node {
    handle: Handle,
    mesh: Arc<Mesh>,
    threads: Vec<JoinHandle<()>>,
}

/// For the window.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct View {
    pub me: Id,
    pub layout: Layout,
    pub linked: Vec<Linked>,
    /// Where the mouse and keyboard of this PC are, if they are on another.
    pub there: Option<Id>,
    /// Whose mouse and keyboard are on this one.
    pub guest: Option<Id>,
    pub kept: Option<Kept>,
}

impl Node {
    /// `on_change` is called on another thread when `view` gives something new.
    pub fn start(
        setup: Setup,
        desk: impl Desk,
        clipboard: impl Clipboard,
        on_change: impl Fn() + Send + 'static,
    ) -> io::Result<Node> {
        let steer = Steer::new(
            setup.me,
            setup.name.clone(),
            setup.layout,
            setup.shares_text,
        );
        let (jobs, to_do) = mpsc::channel();
        let handle = Handle {
            steer: Arc::new(Mutex::new(steer)),
            jobs,
        };
        let heard = handle.clone();
        let on = move |event| heard.on(event);
        let mesh = Mesh::start(setup.me, setup.name, setup.key, setup.options, on)?;
        let mesh = Arc::new(mesh);
        let (texts, to_copy) = mpsc::channel();
        let (sending, sender) = (mesh.clone(), handle.clone());
        let work = move || work(&to_do, &sending, &sender, desk, &texts, &on_change);
        let sending = mesh.clone();
        let threads = vec![
            thread::spawn(work),
            // Another program may keep the clipboard to itself for a while.
            thread::spawn(move || copy(&to_copy, &sending, clipboard)),
        ];
        Ok(Node {
            handle,
            mesh,
            threads,
        })
    }

    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    pub fn port(&self) -> u16 {
        self.mesh.port()
    }

    pub fn view(&self) -> View {
        let linked = self.mesh.linked();
        self.handle.with(|steer| View {
            me: steer.me,
            layout: steer.layout.clone(),
            linked,
            there: steer.there(),
            guest: steer.guest(),
            kept: steer.kept(),
        })
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.handle.with(Steer::lost);
        _ = self.handle.jobs.send(Job::End);
        for thread in self.threads.drain(..) {
            _ = thread.join();
        }
    }
}

enum Text {
    Share(Id),
    Take(Id, String),
}

fn work(
    jobs: &Receiver<Job>,
    mesh: &Mesh,
    handle: &Handle,
    mut desk: impl Desk,
    texts: &Sender<Text>,
    on_change: &dyn Fn(),
) {
    while let Ok(Job::Do(act)) = jobs.recv() {
        match act {
            // If it is gone, that is said as well.
            Act::Send(to, message) => _ = mesh.send(to, message),
            Act::Hide => desk.hide(),
            Act::Show(edge) => desk.show(edge),
            Act::Welcome(edge) => desk.welcome(edge),
            Act::Farewell => desk.farewell(),
            Act::Step(dx, dy) => {
                if let Some(edge) = desk.step(dx.into(), dy.into()) {
                    handle.with(|steer| steer.pushed_by_guest(edge));
                } else if desk.keeps_pointer() {
                    handle.with(Steer::kept_from_guest);
                }
            }
            Act::Button(button, down) => {
                desk.button(button, down);
                hears(&mut desk, handle, down);
            }
            Act::Wheel(sideways, delta) => desk.wheel(sideways, delta),
            Act::Press(key, down) => {
                desk.press(key, down);
                hears(&mut desk, handle, down);
            }
            Act::ShareText(to) => _ = texts.send(Text::Share(to)),
            Act::TakeText(from, text) => _ = texts.send(Text::Take(from, text)),
            Act::Changed => on_change(),
        }
    }
}

/// Without this, somebody would type and nothing would tell them why nothing comes.
fn hears(desk: &mut impl Desk, handle: &Handle, down: bool) {
    if down && desk.keeps_keys() {
        handle.with(Steer::unheard);
    }
}

fn copy(texts: &Receiver<Text>, mesh: &Mesh, mut clipboard: impl Clipboard) {
    // What each PC has already.
    let mut known: HashMap<Id, u32> = HashMap::new();
    while let Ok(text) = texts.recv() {
        match text {
            Text::Share(to) => {
                let Some((number, text)) = clipboard.copied() else {
                    continue;
                };
                if text.is_empty() || text.len() > LONGEST_TEXT || known.get(&to) == Some(&number) {
                    continue;
                }
                known.insert(to, number);
                let mut rest = text.as_str();
                while !rest.is_empty() {
                    let piece = cut(rest, PIECE);
                    rest = &rest[piece.len()..];
                    let message = Message::Copied {
                        text: piece.into(),
                        last: rest.is_empty(),
                    };
                    mesh.send(to, message);
                }
            }
            Text::Take(from, text) => {
                if let Some(number) = clipboard.take(&text) {
                    known.insert(from, number);
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::net::Ipv4Addr;
    use std::time::Duration;

    use super::*;
    use crate::screens::{Point, Screen, Screens};
    use crate::wire::Side;

    #[derive(Debug, PartialEq)]
    pub enum Did {
        Hide,
        Show(Option<Point>),
        Welcome(Point),
        Farewell,
        At(Point),
        Button(u8, bool),
        Press(u16, bool),
        Took(String),
    }

    /// A PC with one screen of 1000 × 500.
    struct Fake {
        did: Sender<Did>,
        screens: Screens,
        at: Point,
    }

    impl Fake {
        fn tell(&self, did: Did) {
            _ = self.did.send(did);
        }
    }

    impl Desk for Fake {
        fn hide(&mut self) {
            self.tell(Did::Hide);
        }
        fn show(&mut self, edge: Option<Edge>) {
            let at = edge.and_then(|edge| self.screens.enter(edge));
            self.tell(Did::Show(at));
        }
        fn welcome(&mut self, edge: Edge) {
            self.at = self.screens.enter(edge).unwrap();
            self.tell(Did::Welcome(self.at));
        }
        fn farewell(&mut self) {
            self.tell(Did::Farewell);
        }
        fn step(&mut self, dx: i32, dy: i32) -> Option<Edge> {
            let (at, edge) = self.screens.go(self.at, (self.at.0 + dx, self.at.1 + dy));
            self.at = at;
            self.tell(Did::At(at));
            edge
        }
        /// As if a program opened as administrator were in front once the pointer is that far down.
        fn keeps_pointer(&mut self) -> bool {
            self.at.1 > 400
        }
        fn keeps_keys(&mut self) -> bool {
            self.keeps_pointer()
        }
        fn button(&mut self, button: u8, down: bool) {
            self.tell(Did::Button(button, down));
        }
        fn wheel(&mut self, _: bool, _: i16) {}
        fn press(&mut self, key: Key, down: bool) {
            self.tell(Did::Press(key.vk, down));
        }
    }

    pub struct Copied(pub Option<(u32, String)>, pub Option<Sender<Did>>);

    impl Clipboard for Copied {
        fn copied(&mut self) -> Option<(u32, String)> {
            self.0.clone()
        }
        fn take(&mut self, text: &str) -> Option<u32> {
            let number = self.0.as_ref().map_or(1, |(number, _)| number + 1);
            self.0 = Some((number, text.into()));
            if let Some(did) = &self.1 {
                _ = did.send(Did::Took(text.into()));
            }
            Some(number)
        }
    }

    pub fn setup(id: u8, key: &key::Key, call: Option<u16>) -> Setup {
        Setup {
            me: Id([id; 16]),
            name: format!("pc {id}"),
            key: key.clone(),
            layout: Layout::default(),
            shares_text: true,
            options: Options {
                at: Ipv4Addr::LOCALHOST,
                port: 0,
                calls: false,
                addresses: call
                    .iter()
                    .map(|port| format!("127.0.0.1:{port}"))
                    .collect(),
            },
        }
    }

    pub fn fake(setup: Setup, copied: Option<(u32, String)>) -> (Node, Receiver<Did>) {
        let (did, seen) = mpsc::channel();
        let screen = Screen {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 500,
        };
        let desk = Fake {
            did: did.clone(),
            screens: Screens(vec![screen]),
            at: (0, 0),
        };
        let clipboard = Copied(copied, Some(did));
        (Node::start(setup, desk, clipboard, || {}).unwrap(), seen)
    }

    pub fn wait_until(what: &str, is_so: impl Fn() -> bool) {
        for _ in 0..1000 {
            if is_so() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("{what}");
    }

    fn next(seen: &Receiver<Did>) -> Did {
        seen.recv_timeout(Duration::from_secs(5))
            .expect("it does something")
    }

    #[test]
    fn one_mouse_and_keyboard_for_two_pcs() {
        let key = key::Key::random().unwrap();
        let text = "ก".repeat(50_000);
        let (a, seen_by_a) = fake(setup(1, &key, None), Some((7, text.clone())));
        let (b, seen_by_b) = fake(setup(2, &key, Some(a.port())), None);
        let agree = || {
            let (a, b) = (a.view(), b.view());
            a.linked.len() == 1 && b.linked.len() == 1 && a.layout == b.layout
        };
        wait_until("they agree", || agree() && a.view().layout.cells.len() == 2);
        // The other one may have come first.
        let view = a.view();
        let is_right = view.layout.next(view.me, Side::Right, |_| true).is_some();
        let (side, back, comes_in, returns) = if is_right {
            (Side::Right, -5, (2, 250), (997, 250))
        } else {
            (Side::Left, 5, (997, 250), (2, 250))
        };

        let half = Edge { side, at: 32_800 };
        assert!(a.handle().with(|steer| steer.moved(3, 0, Some(half))));
        assert_eq!(next(&seen_by_a), Did::Hide);
        assert_eq!(next(&seen_by_b), Did::Welcome(comes_in));
        assert_eq!(next(&seen_by_b), Did::Took(text));
        assert_eq!(
            (a.view().there, b.view().guest),
            (Some(b.view().me), Some(view.me))
        );

        let x = Key {
            vk: 0x58,
            scan: 0x2d,
            extended: false,
        };
        assert!(
            a.handle()
                .with(|steer| steer.key(x, true) && steer.button(0, true))
        );
        assert_eq!(next(&seen_by_b), Did::Press(0x58, true));
        assert_eq!(next(&seen_by_b), Did::Button(0, true));
        assert!(a.handle().with(|steer| steer.button(0, false)));
        assert_eq!(next(&seen_by_b), Did::Button(0, false));

        a.handle().with(|steer| steer.moved(back, 0, None));
        next(&seen_by_b);
        assert_eq!(next(&seen_by_a), Did::Show(Some(returns)));
        assert_eq!(next(&seen_by_b), Did::Press(0x58, false));
        assert_eq!(next(&seen_by_b), Did::Farewell);
        // B copied nothing since, so nothing comes back.
        assert!(seen_by_a.recv_timeout(Duration::from_millis(300)).is_err());

        // A program there that Windows protects is in front.
        a.handle().with(|steer| steer.moved(3, 0, Some(half)));
        a.handle().with(|steer| steer.moved(0, 200, None));
        assert_eq!(next(&seen_by_a), Did::Hide);
        assert_eq!(next(&seen_by_a), Did::Show(Some(returns)));
        let seen = [(); 3].map(|()| next(&seen_by_b));
        assert_eq!(seen[2], Did::Farewell);
        assert_eq!((a.view().there, b.view().guest), (None, None));

        // The other PC is switched off while the pointer is on it.
        a.handle().with(|steer| steer.moved(3, 0, Some(half)));
        assert_eq!(next(&seen_by_a), Did::Hide);
        drop(b);
        assert_eq!(next(&seen_by_a), Did::Show(None));
        wait_until("it is gone", || a.view().linked.is_empty());
    }
}
