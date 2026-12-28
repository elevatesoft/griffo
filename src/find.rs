use std::collections::{BTreeMap, VecDeque};

use crate::document::SearchHit;

pub(crate) struct Find {
    pub token: u64,
    pub query: String,
    pub current: Option<(usize, usize)>,
    hits: BTreeMap<usize, Vec<SearchHit>>,
    queue: VecDeque<usize>,
}

impl Find {
    pub fn new(token: u64, query: String, pages: &[usize], from: usize) -> Self {
        let from = from.min(pages.len());
        let queue = if query.trim().is_empty() {
            VecDeque::new()
        } else {
            pages[from..]
                .iter()
                .chain(&pages[..from])
                .copied()
                .collect()
        };
        Self {
            token,
            query,
            current: None,
            hits: BTreeMap::new(),
            queue,
        }
    }

    pub fn next_page(&self) -> Option<usize> {
        self.queue.front().copied()
    }

    pub fn done(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn receive(&mut self, page: usize, hits: Vec<SearchHit>) -> bool {
        self.queue.retain(|&queued| queued != page);
        if hits.is_empty() {
            return false;
        }
        self.hits.insert(page, hits);
        if self.current.is_none() {
            self.current = Some((page, 0));
            return true;
        }
        false
    }

    pub fn on_page(&self, page: usize) -> &[SearchHit] {
        self.hits.get(&page).map_or(&[], Vec::as_slice)
    }

    pub fn current_hit(&self) -> Option<&SearchHit> {
        let (page, index) = self.current?;
        self.on_page(page).get(index)
    }

    pub fn position(&self, pages: &[usize]) -> (usize, usize) {
        let mut total = 0;
        let mut position = 0;
        for &page in pages {
            if let Some((current, index)) = self.current
                && current == page
            {
                position = total + index + 1;
            }
            total += self.on_page(page).len();
        }
        (position, total)
    }

    pub fn step(&mut self, forward: bool, pages: &[usize]) {
        let order = pages
            .iter()
            .flat_map(|&page| (0..self.on_page(page).len()).map(move |index| (page, index)))
            .collect::<Vec<_>>();
        if order.is_empty() {
            return;
        }
        let at = order.iter().position(|&hit| Some(hit) == self.current);
        let next = match (at, forward) {
            (Some(at), true) => (at + 1) % order.len(),
            (Some(at), false) => (at + order.len() - 1) % order.len(),
            (None, _) => 0,
        };
        self.current = Some(order[next]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(count: usize) -> Vec<SearchHit> {
        (0..count)
            .map(|_| SearchHit { rects: Vec::new() })
            .collect()
    }

    #[test]
    fn searches_from_the_visible_page_and_counts_in_document_order() {
        let pages = [4, 7, 9];
        let mut find = Find::new(1, "type".into(), &pages, 1);
        assert_eq!(find.next_page(), Some(7));
        assert!(!find.receive(7, hits(0)));
        assert_eq!(find.next_page(), Some(9));
        assert!(find.receive(9, hits(2)));
        assert!(!find.done());
        assert!(!find.receive(4, hits(3)));
        assert!(find.done());
        assert_eq!(find.position(&pages), (4, 5));
        find.step(false, &pages);
        assert_eq!(
            (find.current, find.position(&pages)),
            (Some((4, 2)), (3, 5))
        );
        find.step(true, &pages);
        find.step(true, &pages);
        find.step(true, &pages);
        assert_eq!(find.position(&pages), (1, 5));
    }

    #[test]
    fn a_blank_query_searches_nothing() {
        assert!(Find::new(1, "  ".into(), &[0, 1], 0).done());
    }
}
