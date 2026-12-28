use std::collections::BTreeSet;

use crate::document::Page;

#[derive(Default)]
pub(crate) struct Edits {
    history: Vec<Vec<Page>>,
}

impl Edits {
    pub fn delete(&mut self, pages: Vec<Page>, selected: &BTreeSet<usize>) -> Option<Vec<Page>> {
        let kept = pages
            .iter()
            .enumerate()
            .filter(|(slot, _)| !selected.contains(slot))
            .map(|(_, page)| *page)
            .collect::<Vec<_>>();
        if kept.is_empty() || kept.len() == pages.len() {
            return None;
        }
        self.history.push(pages);
        Some(kept)
    }

    pub fn undo(&mut self) -> Option<Vec<Page>> {
        self.history.pop()
    }

    pub fn edited(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn deleted(&self, now: usize) -> usize {
        self.history.first().map_or(0, |pages| pages.len() - now)
    }

    pub fn clear(&mut self) {
        self.history.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(indices: &[usize]) -> Vec<Page> {
        indices
            .iter()
            .map(|&index| Page {
                index,
                width: 612.0,
                height: 792.0,
            })
            .collect()
    }

    #[test]
    fn undo_restores_each_deletion_in_turn() {
        let mut edits = Edits::default();
        let all = pages(&[0, 1, 2, 3, 4]);
        let first = edits.delete(all.clone(), &BTreeSet::from([1, 2])).unwrap();
        assert_eq!(first, pages(&[0, 3, 4]));
        let second = edits.delete(first.clone(), &BTreeSet::from([1])).unwrap();
        assert_eq!(second, pages(&[0, 4]));
        assert_eq!(edits.deleted(second.len()), 3);
        assert_eq!(edits.undo(), Some(first));
        assert!(edits.edited());
        assert_eq!(edits.undo(), Some(all));
        assert!(!edits.edited());
        assert_eq!(edits.undo(), None);
    }

    #[test]
    fn a_document_keeps_at_least_one_page() {
        let mut edits = Edits::default();
        assert_eq!(edits.delete(pages(&[0, 1]), &BTreeSet::from([0, 1])), None);
        assert_eq!(edits.delete(pages(&[0, 1]), &BTreeSet::new()), None);
        assert!(!edits.edited());
    }
}
