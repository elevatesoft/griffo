use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct PagesSelection {
    pub current: usize,
    pub selected: BTreeSet<usize>,
    anchor: usize,
}

impl PagesSelection {
    pub fn set_count(&mut self, count: usize) {
        self.current = self.current.min(count.saturating_sub(1));
        self.selected.clear();
    }

    pub fn select(&mut self, slot: usize, extend: bool) {
        if extend && !self.selected.is_empty() {
            self.selected = (self.anchor.min(slot)..=self.anchor.max(slot)).collect();
        } else {
            self.selected = BTreeSet::from([slot]);
            self.anchor = slot;
        }
    }

    pub fn toggle(&mut self, slot: usize) {
        if !self.selected.remove(&slot) {
            self.selected.insert(slot);
        }
        self.anchor = slot;
    }

    pub fn targets(&self, slot: usize) -> BTreeSet<usize> {
        if self.selected.contains(&slot) {
            self.selected.clone()
        } else {
            BTreeSet::from([slot])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_keep_the_anchor_and_delete_only_the_applicable_selection() {
        let mut state = PagesSelection::default();
        state.select(5, false);
        state.select(3, true);
        assert_eq!(state.targets(4), BTreeSet::from([3, 4, 5]));
        assert_eq!(state.targets(2), BTreeSet::from([2]));
        state.toggle(4);
        state.select(2, true);
        assert_eq!(state.targets(3), BTreeSet::from([2, 3, 4]));
        state.current = 5;
        state.set_count(3);
        assert!(state.selected.is_empty());
        assert_eq!(state.current, 2);
    }
}
