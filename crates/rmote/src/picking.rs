//! Which rows of a list of files are picked. Both panels of files go by it.

use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct Picking {
    pub rows: BTreeSet<usize>,
    /// Where the arrows go on from.
    pub cursor: usize,
    /// Where a range began.
    anchor: usize,
    /// The row that leads up is chosen. It is no file, so nothing else is picked then.
    is_above: bool,
}

impl Picking {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn has(&self, row: usize) -> bool {
        self.rows.contains(&row)
    }

    /// The only one.
    pub fn single(&self) -> Option<usize> {
        let mut rows = self.rows.iter().copied();
        let first = rows.next();
        first.filter(|_| rows.next().is_none())
    }

    pub fn is_above(&self) -> bool {
        self.is_above && self.rows.is_empty()
    }

    /// With the mouse. `adds` changes one row, and lets the others be.
    pub fn pick(&mut self, row: usize, is_range: bool, adds: bool) {
        if is_range {
            self.pick_range(row);
            return;
        }
        self.is_above = false;
        if !adds {
            self.rows.clear();
        }
        if !self.rows.remove(&row) {
            self.rows.insert(row);
        }
        self.cursor = row;
        self.anchor = row;
    }

    fn pick_range(&mut self, to: usize) {
        self.is_above = false;
        self.cursor = to;
        self.rows = (self.anchor.min(to)..=self.anchor.max(to)).collect();
    }

    pub fn pick_all(&mut self, count: usize) {
        self.rows = (0..count).collect();
    }

    /// With the keys. The first one only says where they are. Tells which row has to be in sight.
    pub fn walk(
        &mut self,
        by: isize,
        is_range: bool,
        count: usize,
        has_above: bool,
    ) -> Option<usize> {
        let is_first = self.cursor == 0 && self.has(0);
        if by == -1 && !is_range && (is_first || count == 0) {
            if has_above {
                self.stand_above();
            }
            return None;
        }
        let last = count.checked_sub(1)?;
        let to = if self.is_empty() && matches!(by, 1 | -1) {
            self.cursor
        } else {
            self.cursor.saturating_add_signed(by)
        };
        let to = to.min(last);
        self.pick(to, is_range, false);
        Some(to)
    }

    pub fn stand_above(&mut self) {
        *self = Self {
            is_above: true,
            ..Self::default()
        };
    }

    /// The list was read again, and they may be somewhere else in it now.
    pub fn arrive(&mut self, rows: BTreeSet<usize>, cursor: Option<usize>, is_same: bool) {
        self.cursor = cursor.or(rows.first().copied()).unwrap_or_default();
        self.anchor = self.cursor;
        self.is_above &= is_same && rows.is_empty();
        self.rows = rows;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(picking: &Picking) -> Vec<usize> {
        picking.rows.iter().copied().collect()
    }

    #[test]
    fn arrows_go_from_row_to_row() {
        let mut picking = Picking::default();
        assert_eq!(picking.walk(1, false, 3, true), Some(0));
        assert_eq!(picking.walk(1, false, 3, true), Some(1));
        assert_eq!(picking.walk(9, true, 3, true), Some(2));
        assert_eq!(rows(&picking), [1, 2]);
        assert_eq!(picking.walk(isize::MIN, false, 3, true), Some(0));
        // Above the first one is the way up, if there is one.
        assert_eq!(picking.walk(-1, false, 3, false), None);
        assert_eq!(rows(&picking), [0]);
        assert_eq!(picking.walk(-1, false, 3, true), None);
        assert!(picking.is_above() && picking.is_empty());
        assert_eq!(picking.walk(1, false, 3, true), Some(0));
        assert!(!picking.is_above());
    }

    #[test]
    fn an_empty_list_has_only_the_way_up() {
        let mut picking = Picking::default();
        assert_eq!(picking.walk(1, false, 0, true), None);
        assert!(!picking.is_above());
        picking.walk(-1, false, 0, true);
        assert!(picking.is_above());
    }

    #[test]
    fn the_mouse_adds_and_takes_away() {
        let mut picking = Picking::default();
        picking.pick(1, false, false);
        picking.pick(4, false, true);
        assert_eq!((rows(&picking), picking.single()), (vec![1, 4], None));
        picking.pick(1, false, true);
        assert_eq!(picking.single(), Some(4));
        picking.pick(3, true, false);
        assert_eq!(rows(&picking), [1, 2, 3]);
        picking.pick(2, false, false);
        assert_eq!(rows(&picking), [2]);
    }
}
