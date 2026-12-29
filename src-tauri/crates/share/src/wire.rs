//! What the PCs say to each other. All of it goes through `link`, which encrypts it.

/// A PC, for as long as this program is installed on it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct Id(pub [u8; 16]);

impl Id {
    /// `None` if Windows has no random numbers to give.
    pub fn random() -> Option<Id> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).ok()?;
        Some(Id(bytes))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    pub const ALL: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

    pub fn opposite(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
        }
    }
}

/// A place on the edge of a desktop. `at` is how far along it, of 65535, from the top or the left.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Edge {
    pub side: Side,
    pub at: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Key {
    /// Windows' name for it, which some keys have instead of a place.
    pub vk: u16,
    /// Its place on the keyboard: the other PC may have another language.
    pub scan: u16,
    pub extended: bool,
}

/// Where a PC stands: its name, column and row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cell {
    pub id: Id,
    pub name: String,
    pub place: (i8, i8),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Message {
    /// Nothing, so that silence means that the other one is gone.
    Alive,
    /// Comes first. `run` is another one each time Cast begins.
    Hello {
        id: Id,
        run: u64,
        name: String,
    },
    /// Where the PCs stand. Of two, the one with the higher `(rev, by)` counts.
    Layout {
        rev: u64,
        by: Id,
        cells: Vec<Cell>,
    },
    /// The pointer comes in here, and what follows is for the receiver.
    Enter(Edge),
    /// The pointer went elsewhere.
    Leave,
    /// From the receiver: its pointer was pushed over this edge.
    Over(Edge),
    Move {
        dx: i16,
        dy: i16,
    },
    /// 0 left, 1 right, 2 middle, 3 and 4 the ones at the side.
    Button {
        button: u8,
        down: bool,
    },
    Wheel {
        sideways: bool,
        delta: i16,
    },
    Press {
        key: Key,
        down: bool,
    },
    /// A piece of a text that was copied.
    Copied {
        text: String,
        last: bool,
    },
    /// From the receiver: a program in front there was opened as administrator, so Windows keeps its pointer where
    /// it is. The mouse and keyboard go back.
    Kept,
}

/// What fits in one message, and the most names and places that are taken in.
pub const PIECE: usize = 60_000;
const MOST_CELLS: usize = 32;
const LONGEST_NAME: usize = 64;

/// `text` cut to at most `most` bytes, between two letters.
pub fn cut(text: &str, most: usize) -> &str {
    let mut end = text.len().min(most);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16);
        let name = |out: &mut Vec<u8>, name: &str| {
            let name = cut(name, LONGEST_NAME);
            out.push(name.len() as u8);
            out.extend(name.as_bytes());
        };
        match self {
            Message::Alive => out.push(0),
            Message::Hello { id, run, name: n } => {
                out.push(1);
                out.extend(id.0);
                out.extend(run.to_be_bytes());
                name(&mut out, n);
            }
            Message::Layout { rev, by, cells } => {
                out.push(2);
                out.extend(rev.to_be_bytes());
                out.extend(by.0);
                for cell in cells.iter().take(MOST_CELLS) {
                    out.extend(cell.id.0);
                    out.extend([cell.place.0 as u8, cell.place.1 as u8]);
                    name(&mut out, &cell.name);
                }
            }
            Message::Enter(edge) => {
                out.extend([3, edge.side as u8]);
                out.extend(edge.at.to_be_bytes());
            }
            Message::Leave => out.push(4),
            Message::Over(edge) => {
                out.extend([5, edge.side as u8]);
                out.extend(edge.at.to_be_bytes());
            }
            Message::Move { dx, dy } => {
                out.push(6);
                out.extend(dx.to_be_bytes());
                out.extend(dy.to_be_bytes());
            }
            Message::Button { button, down } => out.extend([7, *button, u8::from(*down)]),
            Message::Wheel { sideways, delta } => {
                out.extend([8, u8::from(*sideways)]);
                out.extend(delta.to_be_bytes());
            }
            Message::Press { key, down } => {
                out.push(9);
                out.extend(key.vk.to_be_bytes());
                out.extend(key.scan.to_be_bytes());
                out.extend([u8::from(key.extended), u8::from(*down)]);
            }
            Message::Copied { text, last } => {
                out.extend([10, u8::from(*last)]);
                out.extend(cut(text, PIECE).as_bytes());
            }
            // Those between are Cast's.
            Message::Kept => out.push(20),
        }
        out
    }

    /// `None` for what a newer version may say, and for nonsense.
    pub fn decode(bytes: &[u8]) -> Option<Message> {
        let mut rest = Rest(bytes);
        let message = match rest.byte()? {
            0 => Message::Alive,
            1 => Message::Hello {
                id: rest.id()?,
                run: rest.long()?,
                name: rest.name()?,
            },
            2 => {
                let (rev, by) = (rest.long()?, rest.id()?);
                let mut cells = Vec::new();
                while !rest.0.is_empty() && cells.len() < MOST_CELLS {
                    let id = rest.id()?;
                    let place = (rest.byte()? as i8, rest.byte()? as i8);
                    let name = rest.name()?;
                    cells.push(Cell { id, name, place });
                }
                Message::Layout { rev, by, cells }
            }
            3 => Message::Enter(rest.edge()?),
            4 => Message::Leave,
            5 => Message::Over(rest.edge()?),
            6 => Message::Move {
                dx: rest.short()? as i16,
                dy: rest.short()? as i16,
            },
            7 => Message::Button {
                button: rest.byte().filter(|button| *button < 5)?,
                down: rest.flag()?,
            },
            8 => Message::Wheel {
                sideways: rest.flag()?,
                delta: rest.short()? as i16,
            },
            9 => Message::Press {
                key: Key {
                    vk: rest.short()?,
                    scan: rest.short()?,
                    extended: rest.flag()?,
                },
                down: rest.flag()?,
            },
            10 => {
                let last = rest.flag()?;
                let text = std::str::from_utf8(std::mem::take(&mut rest.0)).ok()?;
                Message::Copied {
                    text: text.into(),
                    last,
                }
            }
            20 => Message::Kept,
            _ => return None,
        };
        rest.0.is_empty().then_some(message)
    }
}

struct Rest<'a>(&'a [u8]);

impl Rest<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (taken, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take().map(|[byte]| byte)
    }

    fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn short(&mut self) -> Option<u16> {
        self.take().map(u16::from_be_bytes)
    }

    fn long(&mut self) -> Option<u64> {
        self.take().map(u64::from_be_bytes)
    }

    fn id(&mut self) -> Option<Id> {
        self.take().map(Id)
    }

    fn edge(&mut self) -> Option<Edge> {
        let side = *Side::ALL.get(usize::from(self.byte()?))?;
        let at = self.short()?;
        Some(Edge { side, at })
    }

    fn name(&mut self) -> Option<String> {
        let length = usize::from(self.byte()?);
        if length > LONGEST_NAME || length > self.0.len() {
            return None;
        }
        let (name, rest) = self.0.split_at(length);
        self.0 = rest;
        // It is shown in the window.
        let name = std::str::from_utf8(name).ok()?;
        Some(name.chars().filter(|c| !c.is_control()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_arrives_as_it_was_said() {
        let edge = Edge {
            side: Side::Bottom,
            at: 40_000,
        };
        let key = Key {
            vk: 0x41,
            scan: 0x1e,
            extended: true,
        };
        let cell = |n: u8| Cell {
            id: Id([n; 16]),
            name: format!("คอม {n}"),
            place: (-(n as i8), 2),
        };
        for message in [
            Message::Alive,
            Message::Hello {
                id: Id([7; 16]),
                run: 1 << 40,
                name: "โต๊ะ".into(),
            },
            Message::Layout {
                rev: 9,
                by: Id([1; 16]),
                cells: vec![cell(1), cell(2)],
            },
            Message::Enter(edge),
            Message::Leave,
            Message::Over(edge),
            Message::Move { dx: -300, dy: 7 },
            Message::Button {
                button: 4,
                down: true,
            },
            Message::Wheel {
                sideways: true,
                delta: -120,
            },
            Message::Press { key, down: false },
            Message::Copied {
                text: "ข้อความ".into(),
                last: true,
            },
            Message::Kept,
        ] {
            assert_eq!(Message::decode(&message.encode()), Some(message));
        }
    }

    #[test]
    fn nonsense_is_not_believed() {
        for bytes in [
            &[][..],
            &[99],
            &[0, 0],
            &[3, 4, 0, 0],
            &[7, 5, 1],
            &[7, 0, 2],
            &[1, 1, 2, 3],
            &[10, 1, 0xff],
        ] {
            assert_eq!(Message::decode(bytes), None, "{bytes:?}");
        }
        let long = Message::Hello {
            id: Id::default(),
            run: 0,
            name: "ก".repeat(500),
        };
        let Some(Message::Hello { name, .. }) = Message::decode(&long.encode()) else {
            panic!("a long name is cut");
        };
        assert_eq!(name, "ก".repeat(21));
    }
}
