//! Keeps this PC connected to the others. Starting and ending take a moment and must not overlap, so one
//! thread does both and everything else asks it.

use crate::settings::Pcs;
use multi_desk_share::desk::Share;
use multi_desk_share::key::Key;
use multi_desk_share::layout::Layout;
use multi_desk_share::mesh::{Options, PORT};
use multi_desk_share::node::{Setup, View};
use multi_desk_share::secret::{self, hex, unhex};
use multi_desk_share::steer::Steer;
use multi_desk_share::wire::Id;
use noah_kit::files;
use serde::Serialize;
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Another program may give the port back, such as Cast 0.6.0 when it is updated.
const AGAIN: Duration = Duration::from_secs(5);
/// More are hardly ever beside each other, and the picture has to fit.
const FARTHEST: i8 = 20;

/// What went wrong, as the window words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Problem {
    Disk,
    /// What was typed is no key.
    WrongKey,
    /// The key cannot be read: it was sealed on another PC or by another user.
    LostKey,
    /// Windows gave no random numbers, or did not seal the key.
    NoKey,
    WrongAddress,
    /// Another program listens where this one wants to.
    Port,
    Start,
}

pub type Answer<T = ()> = Result<T, Problem>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pc {
    pub id: String,
    pub name: String,
    pub x: i8,
    pub y: i8,
    pub me: bool,
    pub linked: bool,
    /// The pointer cannot get there, because it stands askew.
    pub apart: bool,
    /// The mouse and keyboard of this PC act on it. Without one, they act on this PC.
    pub there: bool,
    /// Its mouse and keyboard act on this PC.
    pub guest: bool,
}

/// Windows kept the mouse and keyboard of one PC from the program in front on another: on that PC if `there`, and
/// otherwise those of that PC here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Kept {
    there: bool,
    name: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub on: bool,
    has_key: bool,
    starting: bool,
    pub problem: Option<Problem>,
    pub pcs: Vec<Pc>,
    pub kept: Option<Kept>,
    addresses: Vec<String>,
    shares_text: bool,
}

pub enum Order {
    /// The settings changed.
    Restart,
    /// The PCs have something new to say.
    Look,
    ShareText(bool),
    Put(Id, (i8, i8)),
    Forget(Id),
    ReadKept,
    /// Answers when nothing holds on to the mouse and keyboard any more.
    End(Sender<()>),
}

#[derive(Default)]
struct State {
    starting: bool,
    problem: Option<Problem>,
    view: Option<View>,
}

/// What the window asks for.
pub struct Desk {
    file: PathBuf,
    saved: Mutex<Pcs>,
    state: Mutex<State>,
    orders: Sender<Order>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Desk {
    /// The receiver is for `work`.
    pub fn new(file: PathBuf, saved: Pcs) -> (Self, Receiver<Order>) {
        let (orders, to_do) = channel();
        let desk = Self {
            file,
            saved: Mutex::new(saved),
            state: Mutex::default(),
            orders,
        };
        (desk, to_do)
    }

    pub fn order(&self, order: Order) {
        // It ends only with the program.
        let _ = self.orders.send(order);
    }

    pub fn shown(&self) -> Shown {
        let saved = lock(&self.saved);
        let state = lock(&self.state);
        Shown {
            on: saved.on,
            has_key: saved.key.is_some(),
            starting: state.starting,
            problem: state.problem,
            pcs: state.view.as_ref().map(pcs).unwrap_or_default(),
            kept: state.view.as_ref().and_then(kept),
            addresses: saved.addresses.clone(),
            shares_text: saved.shares_text,
        }
    }

    /// Nothing changes unless it could be saved.
    fn change(&self, change: impl FnOnce(&mut Pcs)) -> Answer {
        let mut saved = lock(&self.saved);
        let mut new = saved.clone();
        change(&mut new);
        if new != *saved {
            files::save(&self.file, &new).map_err(|_| Problem::Disk)?;
            *saved = new;
        }
        Ok(())
    }

    fn change_and_restart(&self, change: impl FnOnce(&mut Pcs)) -> Answer {
        self.change(change)?;
        self.order(Order::Restart);
        Ok(())
    }

    pub fn set_on(&self, on: bool) -> Answer {
        self.change_and_restart(|pcs| pcs.on = on)
    }

    pub fn set_shares_text(&self, on: bool) -> Answer {
        self.change(|pcs| pcs.shares_text = on)?;
        self.order(Order::ShareText(on));
        Ok(())
    }

    pub fn make_key(&self) -> Answer {
        self.take_key(&Key::random().ok_or(Problem::NoKey)?)
    }

    pub fn use_key(&self, typed: &str) -> Answer {
        self.take_key(&Key::parse(typed).ok_or(Problem::WrongKey)?)
    }

    fn take_key(&self, key: &Key) -> Answer {
        let sealed = secret::seal(key).ok_or(Problem::NoKey)?;
        self.change_and_restart(|pcs| {
            pcs.on = true;
            pcs.key = Some(sealed);
            // The PCs with another key stand elsewhere.
            pcs.set_layout(&Layout::default());
        })
    }

    pub fn key(&self) -> Answer<String> {
        let sealed = lock(&self.saved).key.clone();
        let key = sealed.and_then(|sealed| secret::unseal(&sealed));
        Ok(key.ok_or(Problem::LostKey)?.text())
    }

    pub fn add_address(&self, typed: &str) -> Answer {
        let address = usable_address(typed).ok_or(Problem::WrongAddress)?;
        self.change_and_restart(|pcs| {
            if !pcs.addresses.contains(&address) {
                pcs.addresses.push(address);
            }
        })
    }

    pub fn remove_address(&self, address: &str) -> Answer {
        self.change_and_restart(|pcs| pcs.addresses.retain(|known| known != address))
    }

    pub fn put(&self, id: &str, x: i8, y: i8) {
        if let Some(id) = read_id(id) {
            let within = |at: i8| at.clamp(-FARTHEST, FARTHEST);
            self.order(Order::Put(id, (within(x), within(y))));
        }
    }

    pub fn forget(&self, id: &str) {
        if let Some(id) = read_id(id) {
            self.order(Order::Forget(id));
        }
    }

    /// Waits until the pointer is free, but not for ever.
    pub fn end(&self) {
        let (done, ended) = channel();
        self.order(Order::End(done));
        let _ = ended.recv_timeout(Duration::from_secs(3));
    }

    /// Runs until `end`. `changed` is called whenever `shown` gives something new.
    pub fn work(&self, to_do: &Receiver<Order>, changed: impl Fn()) {
        let mut share: Option<Share> = None;
        let mut again = false;
        loop {
            let order = if again {
                match to_do.recv_timeout(AGAIN) {
                    Err(RecvTimeoutError::Timeout) => Order::Restart,
                    Ok(order) => order,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                let Ok(order) = to_do.recv() else { return };
                order
            };
            let steer = share.as_ref().map(|share| share.node().handle());
            match order {
                Order::Restart => {
                    // Two at once would want the same port.
                    drop(share.take());
                    let was_port = lock(&self.state).problem == Some(Problem::Port);
                    *lock(&self.state) = State {
                        starting: true,
                        // It stays while this is tried again and again.
                        problem: was_port.then_some(Problem::Port),
                        view: None,
                    };
                    if !was_port {
                        changed();
                    }
                    let started = self.start();
                    let problem = started.as_ref().err().copied();
                    share = started.ok().flatten();
                    again = problem == Some(Problem::Port);
                    let mut state = lock(&self.state);
                    state.starting = false;
                    state.problem = problem;
                }
                Order::Look => {}
                Order::ShareText(on) => {
                    if let Some(steer) = steer {
                        steer.with(|steer| steer.shares_text = on);
                    }
                }
                Order::Put(id, place) => {
                    if let Some(steer) = steer {
                        steer.with(|steer| steer.put(id, place));
                    }
                }
                Order::Forget(id) => {
                    if let Some(steer) = steer {
                        steer.with(|steer| steer.forget(id));
                    }
                }
                Order::ReadKept => {
                    if let Some(steer) = steer {
                        steer.with(Steer::read_kept);
                    }
                }
                Order::End(done) => {
                    drop(share);
                    let _ = done.send(());
                    return;
                }
            }
            if let Some(share) = &share {
                let view = share.node().view();
                // If the disk is full, it counts until the program ends.
                let _ = self.change(|pcs| pcs.set_layout(&view.layout));
                lock(&self.state).view = Some(view);
            }
            changed();
        }
    }

    /// `None` if it is switched off or there is no key yet.
    fn start(&self) -> Answer<Option<Share>> {
        let saved = lock(&self.saved).clone();
        let Some(sealed) = saved.key.as_ref().filter(|_| saved.on) else {
            return Ok(None);
        };
        let Some(key) = secret::unseal(sealed) else {
            // If the settings came from another PC, that one has this id.
            self.change(|pcs| {
                pcs.set_id(None);
                pcs.key = None;
            })?;
            return Err(Problem::LostKey);
        };
        let me = match saved.id() {
            Some(id) => id,
            None => {
                let id = Id::random().ok_or(Problem::Start)?;
                self.change(|pcs| pcs.set_id(Some(id)))?;
                id
            }
        };
        let setup = Setup {
            me,
            name: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into()),
            key,
            layout: saved.layout(),
            shares_text: saved.shares_text,
            options: Options {
                at: Ipv4Addr::UNSPECIFIED,
                port: PORT,
                calls: true,
                addresses: saved.addresses,
            },
        };
        let orders = self.orders.clone();
        let look = move || {
            let _ = orders.send(Order::Look);
        };
        let started = Share::start(setup, look);
        started.map(Some).map_err(|error| match error.kind() {
            ErrorKind::AddrInUse | ErrorKind::PermissionDenied => Problem::Port,
            _ => Problem::Start,
        })
    }
}

fn read_id(text: &str) -> Option<Id> {
    Some(Id(unhex(text)?.try_into().ok()?))
}

fn pcs(view: &View) -> Vec<Pc> {
    let apart = view.layout.out_of_reach(view.me);
    let cells = view.layout.cells.iter().map(|cell| Pc {
        id: hex(&cell.id.0),
        name: cell.name.clone(),
        x: cell.place.0,
        y: cell.place.1,
        me: cell.id == view.me,
        linked: cell.id == view.me || view.linked.iter().any(|pc| pc.id == cell.id),
        apart: apart.iter().any(|other| other.id == cell.id),
        there: view.there == Some(cell.id),
        guest: view.guest == Some(cell.id),
    });
    cells.collect()
}

fn kept(view: &View) -> Option<Kept> {
    let kept = view.kept?;
    let pc = view.layout.cells.iter().find(|cell| cell.id == kept.id)?;
    Some(Kept {
        there: kept.there,
        name: pc.name.clone(),
    })
}

/// Nothing that cannot be an address.
fn usable_address(typed: &str) -> Option<String> {
    let address = typed.trim();
    let is_usable = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':');
    (!address.is_empty() && address.len() <= 253 && address.chars().all(is_usable))
        .then(|| address.into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::Path;

    /// A folder of its own, removed afterwards.
    struct Folder(PathBuf);

    impl Folder {
        fn new(test: &str) -> Self {
            let name = format!("multi-desk-{test}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            Self(folder)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn desk(folder: &Path) -> (Desk, Receiver<Order>) {
        let file = folder.join("pcs.json");
        let saved = files::load(&file);
        Desk::new(file, saved)
    }

    pub fn pc(name: &str) -> Pc {
        Pc {
            id: name.into(),
            name: name.into(),
            x: 0,
            y: 0,
            me: false,
            linked: true,
            apart: false,
            there: false,
            guest: false,
        }
    }

    #[test]
    fn a_key_is_kept_sealed_and_starts_the_connection() {
        let folder = Folder::new("key");
        let (first, orders) = desk(&folder.0);
        assert!(!first.shown().has_key);
        assert_eq!(first.key(), Err(Problem::LostKey));
        assert_eq!(first.use_key("ABC"), Err(Problem::WrongKey));
        assert!(orders.try_recv().is_err());
        first.make_key().unwrap();
        assert!(matches!(orders.try_recv(), Ok(Order::Restart)));
        let key = first.key().unwrap();
        assert!(first.shown().on && first.shown().has_key);
        let file = std::fs::read_to_string(folder.0.join("pcs.json")).unwrap();
        assert!(!file.contains(&key[..5]) && !format!("{:?}", first.shown()).contains(&key[..5]));

        let (again, _orders) = desk(&folder.0);
        assert_eq!(again.key().unwrap(), key);
        let other = Folder::new("other");
        let (other, _orders) = desk(&other.0);
        other.use_key(&key.to_lowercase()).unwrap();
        assert_eq!(other.key().unwrap(), key);
    }

    #[test]
    fn a_key_of_another_pc_is_forgotten_with_its_id() {
        let folder = Folder::new("lost");
        let file = folder.0.join("pcs.json");
        let mut saved = Pcs {
            on: true,
            key: Some("00ff".into()),
            ..Pcs::default()
        };
        saved.set_id(Some(Id([1; 16])));
        let (desk, _orders) = Desk::new(file, saved);
        assert!(matches!(desk.start(), Err(Problem::LostKey)));
        assert!(!desk.shown().has_key);
        assert_eq!(lock(&desk.saved).id(), None);
    }

    #[test]
    fn switched_off_it_does_not_touch_the_mouse() {
        let folder = Folder::new("off");
        let (desk, orders) = desk(&folder.0);
        desk.make_key().unwrap();
        desk.set_on(false).unwrap();
        assert!(matches!(desk.start(), Ok(None)));
        std::thread::scope(|scope| {
            let desk = &desk;
            scope.spawn(move || desk.work(&orders, || ()));
            desk.end();
        });
        let shown = desk.shown();
        assert!(!shown.on && !shown.starting && shown.problem.is_none() && shown.pcs.is_empty());
    }

    #[test]
    fn only_addresses_are_taken() {
        let folder = Folder::new("address");
        let (desk, _orders) = desk(&folder.0);
        for wrong in ["", "  ", "a b", "a\nb", "http://x"] {
            assert_eq!(desk.add_address(wrong), Err(Problem::WrongAddress));
        }
        for address in [" laptop.local ", "100.64.0.9:4000", "laptop.local"] {
            desk.add_address(address).unwrap();
        }
        assert_eq!(desk.shown().addresses, ["laptop.local", "100.64.0.9:4000"]);
        desk.remove_address("laptop.local").unwrap();
        assert_eq!(desk.shown().addresses, ["100.64.0.9:4000"]);
    }

    #[test]
    fn says_who_is_connected_and_who_stands_apart() {
        let (me, other, off) = (Id([1; 16]), Id([2; 16]), Id([3; 16]));
        let mut layout = Layout::default();
        let named = [(me, "a".into()), (other, "b".into()), (off, "c".into())];
        layout.include(me, &named);
        layout.put(me, off, (1, 1));
        layout.put(me, other, (0, -1));
        let view = View {
            me,
            layout,
            linked: vec![multi_desk_share::mesh::Linked {
                id: other,
                name: "b".into(),
                address: Ipv4Addr::LOCALHOST.into(),
            }],
            there: Some(other),
            guest: None,
            kept: None,
        };
        let pcs = pcs(&view);
        let of = |name: &str| pcs.iter().find(|pc| pc.name == name).unwrap();
        assert!(of("a").me && of("a").linked && !of("a").there);
        assert!(of("b").there && of("b").linked && !of("b").apart);
        assert!(!of("c").linked && of("c").apart);
        assert_eq!(read_id(&of("c").id), Some(off));
        assert_eq!(read_id("zz"), None);
    }
}
