//! How the panes of a tab lie beside and below each other. All sizes are parts of the whole.

use serde::{Deserialize, Serialize};

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests;

/// So many terminals fit into a tab.
pub const MOST: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Between two neighbours.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    /// Through which parts one comes to the split it belongs to.
    pub path: Vec<usize>,
    /// The part before it.
    pub after: usize,
    /// It stands upright.
    pub is_beside: bool,
    /// Without a thickness.
    pub rect: Rect,
    /// The place of its split.
    pub whole: Rect,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tree {
    Pane(u64),
    Split {
        is_beside: bool,
        parts: Vec<(f32, Tree)>,
    },
}

const WHOLE: Rect = Rect {
    x: 0.,
    y: 0.,
    width: 1.,
    height: 1.,
};

impl Tree {
    /// The same with other names for the panes.
    #[must_use]
    pub fn renamed(&self, name: &impl Fn(u64) -> u64) -> Self {
        match self {
            Self::Pane(id) => Self::Pane(name(*id)),
            Self::Split { is_beside, parts } => {
                let parts = parts.iter();
                let parts = parts.map(|(share, part)| (*share, part.renamed(name)));
                Self::Split {
                    is_beside: *is_beside,
                    parts: parts.collect(),
                }
            }
        }
    }

    /// In the order in which one reads.
    pub fn ids(&self) -> Vec<u64> {
        self.places().into_iter().map(|(id, _)| id).collect()
    }

    /// The pane `at` gives one half of its place to a new one, to its right or below it.
    pub fn split(&mut self, at: u64, new: u64, is_beside: bool) {
        match self {
            Self::Pane(id) if *id == at => {
                let parts = vec![(0.5, Self::Pane(at)), (0.5, Self::Pane(new))];
                *self = Self::Split { is_beside, parts };
            }
            Self::Pane(_) => {}
            Self::Split {
                is_beside: lies_beside,
                parts,
            } => {
                let is_here = |(_, part): &(f32, Self)| *part == Self::Pane(at);
                let here = parts.iter().position(is_here);
                if let Some(here) = here.filter(|_| *lies_beside == is_beside) {
                    let half = parts[here].0 / 2.;
                    parts[here].0 = half;
                    parts.insert(here + 1, (half, Self::Pane(new)));
                } else {
                    for (_, part) in parts {
                        part.split(at, new, is_beside);
                    }
                }
            }
        }
    }

    /// Whether it was there and is gone. The last one stays.
    pub fn remove(&mut self, id: u64) -> bool {
        let Self::Split { is_beside, parts } = self else {
            return false;
        };
        let before = parts.len();
        parts.retain(|(_, part)| *part != Self::Pane(id));
        let is_gone = parts.len() < before || parts.iter_mut().any(|(_, part)| part.remove(id));
        // One without panes would be a hole.
        parts.retain(|(_, part)| !matches!(part, Self::Split { parts, .. } if parts.is_empty()));
        // What lies the same way becomes a part of this one.
        let lies_beside = *is_beside;
        let mut flat = Vec::with_capacity(parts.len());
        for (share, part) in parts.drain(..) {
            match part {
                Self::Split { is_beside, parts } if is_beside == lies_beside => {
                    let inner = parts.into_iter();
                    flat.extend(inner.map(|(own, part)| (own * share, part)));
                }
                other => flat.push((share, other)),
            }
        }
        let all: f32 = flat.iter().map(|(share, _)| share).sum();
        for (share, _) in &mut flat {
            *share /= all;
        }
        if flat.len() == 1
            && let Some((_, only)) = flat.pop()
        {
            *self = only;
        } else {
            *parts = flat;
        }
        is_gone
    }

    pub fn places(&self) -> Vec<(u64, Rect)> {
        let mut places = Vec::new();
        self.walk(WHOLE, &mut Vec::new(), &mut places, &mut Vec::new());
        places
    }

    pub fn edges(&self) -> Vec<Edge> {
        let mut edges = Vec::new();
        self.walk(WHOLE, &mut Vec::new(), &mut Vec::new(), &mut edges);
        edges
    }

    fn walk(
        &self,
        whole: Rect,
        path: &mut Vec<usize>,
        places: &mut Vec<(u64, Rect)>,
        edges: &mut Vec<Edge>,
    ) {
        let (is_beside, parts) = match self {
            Self::Pane(id) => {
                places.push((*id, whole));
                return;
            }
            Self::Split { is_beside, parts } => (*is_beside, parts),
        };
        let mut rect = whole;
        for (ix, (share, part)) in parts.iter().enumerate() {
            if is_beside {
                rect.width = whole.width * share;
            } else {
                rect.height = whole.height * share;
            }
            path.push(ix);
            part.walk(rect, path, places, edges);
            path.pop();
            let mut edge = rect;
            if is_beside {
                rect.x += rect.width;
                (edge.x, edge.width) = (rect.x, 0.);
            } else {
                rect.y += rect.height;
                (edge.y, edge.height) = (rect.y, 0.);
            }
            if ix + 1 < parts.len() {
                edges.push(Edge {
                    path: path.clone(),
                    after: ix,
                    is_beside,
                    rect: edge,
                    whole,
                });
            }
        }
    }

    fn parts_of(&mut self, edge: &Edge) -> Option<&mut Vec<(f32, Self)>> {
        let mut here = self;
        for ix in &edge.path {
            let Self::Split { parts, .. } = here else {
                return None;
            };
            here = &mut parts.get_mut(*ix)?.1;
        }
        match here {
            Self::Split { is_beside, parts } if *is_beside == edge.is_beside => Some(parts),
            _ => None,
        }
    }

    /// To where the mouse is in the whole tab. Both neighbours keep at least `least` of it.
    pub fn move_edge(&mut self, edge: &Edge, to: f32, least: f32) {
        let (from, length) = if edge.is_beside {
            (edge.whole.x, edge.whole.width)
        } else {
            (edge.whole.y, edge.whole.height)
        };
        let (to, least) = ((to - from) / length, least / length);
        let Some(parts) = self.parts_of(edge) else {
            return;
        };
        let before: f32 = parts.iter().take(edge.after).map(|(share, _)| share).sum();
        let Some([one, other]) = parts.get_mut(edge.after..edge.after + 2) else {
            return;
        };
        let both = one.0 + other.0;
        if to.is_finite() && least * 2. <= both {
            one.0 = (to - before).clamp(least, both - least);
            other.0 = both - one.0;
        }
    }

    pub fn even_out(&mut self, edge: &Edge) {
        if let Some(parts) = self.parts_of(edge) {
            let share = 1. / parts.len() as f32;
            for part in parts {
                part.0 = share;
            }
        }
    }

    /// The one that touches it on this side, where its middle is.
    pub fn next_to(&self, id: u64, way: Way) -> Option<u64> {
        const NEAR: f32 = 0.001;
        let places = self.places();
        let (_, from) = places.iter().find(|(one, _)| *one == id)?;
        let is_beside = matches!(way, Way::Left | Way::Right);
        let touches = |to: &Rect| {
            let gap = match way {
                Way::Left => to.x + to.width - from.x,
                Way::Right => from.x + from.width - to.x,
                Way::Up => to.y + to.height - from.y,
                Way::Down => from.y + from.height - to.y,
            };
            gap.abs() < NEAR
        };
        let distance = |to: &Rect| {
            let (middle, start, length) = if is_beside {
                (from.y + from.height / 2., to.y, to.height)
            } else {
                (from.x + from.width / 2., to.x, to.width)
            };
            (start - middle).max(middle - start - length).max(0.)
        };
        let near = places.iter().filter(|(one, to)| *one != id && touches(to));
        let nearest = near.min_by(|(_, one), (_, other)| distance(one).total_cmp(&distance(other)));
        nearest.map(|(id, _)| *id)
    }

    /// Whether it was written by RMote: every one of `count` panes once, and all sizes possible.
    pub fn is_sound(&self, count: usize) -> bool {
        let mut ids = self.ids();
        ids.sort_unstable();
        count <= MOST && ids.iter().copied().eq(0..count as u64) && self.has_sizes()
    }

    fn has_sizes(&self) -> bool {
        let Self::Split { parts, .. } = self else {
            return true;
        };
        let all: f32 = parts.iter().map(|(share, _)| share).sum();
        parts.len() > 1
            && (all - 1.).abs() < 0.01
            && parts
                .iter()
                .all(|(share, part)| *share > 0. && part.has_sizes())
    }
}
