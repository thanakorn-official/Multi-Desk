//! The screens of a PC, and where a pointer ends up that is moved over them.

use crate::wire::{Edge, Side};

pub type Point = (i32, i32);

/// `right` and `bottom` are just outside.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Screen {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// How far from the edge the pointer comes in, so that a trembling hand does not send it back.
const INSET: i32 = 2;

impl Screen {
    fn has(&self, (x, y): Point) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    fn nearest(&self, (x, y): Point) -> Point {
        (
            x.min(self.right - 1).max(self.left),
            y.min(self.bottom - 1).max(self.top),
        )
    }

    fn distance(&self, point: Point) -> i64 {
        let (x, y) = self.nearest(point);
        i64::from(x.abs_diff(point.0)) + i64::from(y.abs_diff(point.1))
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Screens(pub Vec<Screen>);

impl Screens {
    /// Around all of them.
    pub fn bounds(&self) -> Option<Screen> {
        self.0.iter().copied().reduce(|a, b| Screen {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        })
    }

    /// Where a pointer at `from` stops on its way to `to`, and the edge it was pushed against if there is
    /// no screen behind it.
    pub fn go(&self, from: Point, to: Point) -> (Point, Option<Edge>) {
        if self.0.iter().any(|screen| screen.has(to)) {
            return (to, None);
        }
        let nearest = self.0.iter().min_by_key(|screen| screen.distance(from));
        let (Some(screen), Some(bounds)) = (nearest, self.bounds()) else {
            return (from, None);
        };
        let (x, y) = screen.nearest(to);
        let (over_x, over_y) = (to.0 - x, to.1 - y);
        let is_free = |point| !self.0.iter().any(|screen| screen.has(point));
        let sideways = (over_x != 0 && is_free((x + over_x.signum(), y))).then(|| Edge {
            side: if over_x < 0 { Side::Left } else { Side::Right },
            at: share(y, bounds.top, bounds.bottom),
        });
        let upright = (over_y != 0 && is_free((x, y + over_y.signum()))).then(|| Edge {
            side: if over_y < 0 { Side::Top } else { Side::Bottom },
            at: share(x, bounds.left, bounds.right),
        });
        let edge = if over_x.abs() >= over_y.abs() {
            sideways.or(upright)
        } else {
            upright.or(sideways)
        };
        ((x, y), edge)
    }

    /// Where a pointer comes in over `edge`.
    pub fn enter(&self, edge: Edge) -> Option<Point> {
        let bounds = self.bounds()?;
        let (x, y) = match edge.side {
            Side::Left | Side::Right => (0, place(edge.at, bounds.top, bounds.bottom)),
            Side::Top | Side::Bottom => (place(edge.at, bounds.left, bounds.right), 0),
        };
        // The outermost screen at that height, or the nearest one if there is none.
        let screen = self.0.iter().min_by_key(|screen| match edge.side {
            Side::Left => (away(y, screen.top, screen.bottom), screen.left),
            Side::Right => (away(y, screen.top, screen.bottom), -screen.right),
            Side::Top => (away(x, screen.left, screen.right), screen.top),
            Side::Bottom => (away(x, screen.left, screen.right), -screen.bottom),
        })?;
        Some(screen.nearest(match edge.side {
            Side::Left => (screen.left + INSET, y),
            Side::Right => (screen.right - 1 - INSET, y),
            Side::Top => (x, screen.top + INSET),
            Side::Bottom => (x, screen.bottom - 1 - INSET),
        }))
    }
}

fn away(at: i32, start: i32, end: i32) -> u32 {
    at.abs_diff(at.min(end - 1).max(start))
}

/// How far `at` is between `start` and `end`, of 65535.
fn share(at: i32, start: i32, end: i32) -> u16 {
    let length = i64::from(end - 1 - start).max(1);
    (i64::from(at - start) * 65_535 / length).clamp(0, 65_535) as u16
}

fn place(share: u16, start: i32, end: i32) -> i32 {
    let length = i64::from(end - 1 - start);
    start + ((i64::from(share) * length + 32_767) / 65_535) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(left: i32, top: i32, width: i32, height: i32) -> Screen {
        Screen {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    #[test]
    fn a_pointer_stops_at_the_outer_edges_only() {
        // A small one to the right of a large one.
        let screens = Screens(vec![screen(0, 0, 1920, 1080), screen(1920, 0, 1280, 720)]);
        assert_eq!(screens.go((5, 5), (100, 100)), ((100, 100), None));
        assert_eq!(screens.go((1919, 5), (1925, 5)), ((1925, 5), None));
        let (at, edge) = screens.go((3, 500), (-4, 510));
        assert_eq!((at, edge.unwrap().side), ((0, 510), Side::Left));
        let (at, edge) = screens.go((3199, 100), (3210, 101));
        assert_eq!((at, edge.unwrap().side), ((3199, 101), Side::Right));
        // Below the small one there is nothing, and beside it is an edge of the large one.
        let (at, edge) = screens.go((1919, 900), (1930, 900));
        assert_eq!((at, edge.unwrap().side), ((1919, 900), Side::Right));
        assert_eq!(screens.go((9, 9), (9, -3)).1.unwrap().side, Side::Top);
        assert_eq!(Screens::default().go((1, 2), (3, 4)), ((1, 2), None));
    }

    #[test]
    fn it_comes_in_as_high_as_it_left() {
        let ours = Screens(vec![screen(0, 0, 1920, 1080)]);
        let theirs = Screens(vec![screen(-2560, 0, 2560, 1440), screen(0, 0, 1000, 500)]);
        let edge = ours.go((1919, 539), (1925, 539)).1.unwrap();
        let side = edge.side.opposite();
        assert_eq!(theirs.enter(Edge { side, ..edge }), Some((-2558, 719)));
        // On the right side at that height, the large one is the outermost.
        assert_eq!(theirs.enter(edge), Some((-3, 719)));
        for side in Side::ALL {
            for at in [0, 1, 30_000, 65_535] {
                let edge = Edge { side, at };
                let point = theirs.enter(edge).unwrap();
                assert!(theirs.0.iter().any(|screen| screen.has(point)), "{edge:?}");
            }
        }
        assert_eq!(Screens::default().enter(edge), None);
    }
}
