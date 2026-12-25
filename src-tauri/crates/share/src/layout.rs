//! Where the PCs stand beside each other. All of them share one, and the last change counts.

use crate::wire::{Cell, Id, Message, Side};

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Layout {
    pub rev: u64,
    pub by: Id,
    pub cells: Vec<Cell>,
}

impl Layout {
    pub fn message(&self) -> Message {
        Message::Layout {
            rev: self.rev,
            by: self.by,
            cells: self.cells.clone(),
        }
    }

    pub fn is_newer_than(&self, other: &Layout) -> bool {
        (self.rev, self.by) > (other.rev, other.by)
    }

    fn place(&self, id: Id) -> Option<(i8, i8)> {
        let cell = self.cells.iter().find(|cell| cell.id == id)?;
        Some(cell.place)
    }

    /// The nearest PC in a straight line from `from`. Those that are not there are passed over.
    pub fn next(&self, from: Id, side: Side, is_there: impl Fn(Id) -> bool) -> Option<Id> {
        let (x, y) = self.place(from)?;
        let distance = |cell: &Cell| {
            let (to_right, down) = (
                i16::from(cell.place.0) - i16::from(x),
                i16::from(cell.place.1) - i16::from(y),
            );
            let (along, across) = match side {
                Side::Left => (-to_right, down),
                Side::Right => (to_right, down),
                Side::Top => (-down, to_right),
                Side::Bottom => (down, to_right),
            };
            (across == 0 && along > 0).then_some(along)
        };
        let there = self.cells.iter().filter(|cell| is_there(cell.id));
        let near = there.filter_map(|cell| Some((distance(cell)?, cell.id)));
        near.min().map(|(_, id)| id)
    }

    /// Those that no way leads to from `me`, because they stand askew.
    pub fn out_of_reach(&self, me: Id) -> Vec<&Cell> {
        let mut reached = vec![me];
        let mut looked = 0;
        while let Some(from) = reached.get(looked).copied() {
            looked += 1;
            for side in Side::ALL {
                if let Some(id) = self.next(from, side, |_| true)
                    && !reached.contains(&id)
                {
                    reached.push(id);
                }
            }
        }
        let cells = self.cells.iter();
        cells.filter(|cell| !reached.contains(&cell.id)).collect()
    }

    /// Makes room for those that have no place yet, to the right of all others, and takes over new names.
    /// Returns whether anything changed.
    pub fn include(&mut self, me: Id, pcs: &[(Id, String)]) -> bool {
        let mut changed = false;
        for (id, name) in pcs {
            if let Some(cell) = self.cells.iter_mut().find(|cell| cell.id == *id) {
                // Each PC knows its own name best.
                if cell.name != *name && *id == me {
                    cell.name.clone_from(name);
                    changed = true;
                }
                continue;
            }
            let right = self.cells.iter().map(|cell| cell.place.0).max();
            let place = (right.map_or(0, |right| right.saturating_add(1)), 0);
            self.cells.push(Cell {
                id: *id,
                name: name.clone(),
                place,
            });
            changed = true;
        }
        if changed {
            self.changed_by(me);
        }
        changed
    }

    /// Whoever stood there takes the place that becomes free.
    pub fn put(&mut self, me: Id, id: Id, place: (i8, i8)) {
        let Some(old) = self.place(id) else { return };
        for cell in &mut self.cells {
            if cell.id == id {
                cell.place = place;
            } else if cell.place == place {
                cell.place = old;
            }
        }
        self.changed_by(me);
    }

    pub fn remove(&mut self, me: Id, id: Id) {
        self.cells.retain(|cell| cell.id != id);
        self.changed_by(me);
    }

    fn changed_by(&mut self, me: Id) {
        self.rev = self.rev.saturating_add(1);
        self.by = me;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Id = Id([1; 16]);
    const B: Id = Id([2; 16]);
    const C: Id = Id([3; 16]);

    fn named(ids: &[Id]) -> Vec<(Id, String)> {
        ids.iter().map(|id| (*id, format!("{}", id.0[0]))).collect()
    }

    #[test]
    fn new_pcs_stand_to_the_right() {
        let mut layout = Layout::default();
        assert!(layout.include(A, &named(&[A, B, C])));
        assert!(!layout.include(A, &named(&[C, A])));
        assert_eq!(layout.rev, 1);
        let all = |_| true;
        assert_eq!(layout.next(A, Side::Right, all), Some(B));
        assert_eq!(layout.next(B, Side::Right, all), Some(C));
        assert_eq!(layout.next(C, Side::Left, all), Some(B));
        assert_eq!(layout.next(A, Side::Left, all), None);
        assert_eq!(layout.next(A, Side::Bottom, all), None);
        // One that is off is passed over.
        assert_eq!(layout.next(A, Side::Right, |id| id != B), Some(C));
    }

    #[test]
    fn a_pc_can_be_put_anywhere_and_swaps() {
        let mut layout = Layout::default();
        layout.include(A, &named(&[A, B]));
        layout.put(A, B, (0, -1));
        let all = |_| true;
        assert_eq!(layout.next(A, Side::Top, all), Some(B));
        assert_eq!(layout.next(B, Side::Bottom, all), Some(A));
        assert_eq!(layout.next(A, Side::Right, all), None);
        layout.put(B, B, (0, 0));
        assert_eq!(layout.next(B, Side::Top, all), Some(A));
        assert!(layout.out_of_reach(A).is_empty());
        layout.put(A, B, (1, 1));
        assert_eq!(layout.out_of_reach(A)[0].id, B);
        layout.remove(A, B);
        assert_eq!(layout.cells.len(), 1);
    }

    #[test]
    fn the_last_change_counts() {
        let mut ours = Layout::default();
        ours.include(A, &named(&[A, B]));
        let mut theirs = ours.clone();
        assert!(!theirs.is_newer_than(&ours));
        theirs.put(B, A, (3, 0));
        assert!(theirs.is_newer_than(&ours) && !ours.is_newer_than(&theirs));
        // Two at the same time: every PC picks the same one.
        ours.put(A, A, (5, 0));
        assert!(theirs.is_newer_than(&ours) != ours.is_newer_than(&theirs));
    }
}
