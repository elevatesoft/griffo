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

    pub fn receive(&mut self, token: u64, page: usize, hits: Vec<SearchHit>) -> bool {
        if self.token != token {
            return false;
        }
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

    pub fn status(&self, pages: &[usize]) -> String {
        let (position, total) = self.position(pages);
        if self.query.trim().is_empty() {
            String::new()
        } else if !self.done() {
            "Searching".into()
        } else {
            match_status(position, total)
        }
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

fn match_status(position: usize, total: usize) -> String {
    if total == 0 {
        "Not found".into()
    } else {
        format!("{position} of {total}")
    }
}

pub(crate) struct FlowFind<Q, R> {
    pub query: Q,
    pub hits: Vec<R>,
    pub current: usize,
}

impl<Q, R: Copy> FlowFind<Q, R> {
    pub fn new(query: Q) -> Self {
        Self {
            query,
            hits: Vec::new(),
            current: 0,
        }
    }

    pub fn extend(
        &mut self,
        end: impl Fn(R) -> usize,
        mut next: impl FnMut(&Q, usize) -> Option<R>,
    ) {
        let mut offset = self.hits.last().copied().map_or(0, &end);
        while let Some(hit) = next(&self.query, offset) {
            let next = end(hit);
            if next <= offset {
                break;
            }
            self.hits.push(hit);
            offset = next;
        }
    }

    pub fn start_at(&mut self, offset: usize, end: impl Fn(R) -> usize) {
        if !self.hits.is_empty() {
            self.current = self.hits.partition_point(|hit| end(*hit) <= offset) % self.hits.len();
        }
    }

    pub fn step(&mut self, forward: bool) -> Option<R> {
        let count = self.hits.len();
        if count == 0 {
            return None;
        }
        self.current = if forward {
            (self.current + 1) % count
        } else {
            (self.current + count - 1) % count
        };
        self.hits.get(self.current).copied()
    }

    pub fn status(&self) -> String {
        match_status(self.current + 1, self.hits.len())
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
        assert!(!find.receive(2, 7, hits(1)));
        assert_eq!(find.next_page(), Some(7));
        assert!(!find.receive(1, 7, hits(0)));
        assert_eq!(find.next_page(), Some(9));
        assert!(find.receive(1, 9, hits(2)));
        assert!(!find.done());
        assert!(!find.receive(1, 4, hits(3)));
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

    #[test]
    fn flow_find_keeps_native_offsets_and_resumes_after_the_last_match() {
        let mut find = FlowFind::new("word");
        let mut extend = |hits: &[(usize, usize)]| {
            find.extend(
                |(_, end)| end,
                |query, from| {
                    assert_eq!(*query, "word");
                    hits.iter().copied().find(|&(start, _)| start >= from)
                },
            )
        };
        extend(&[(3, 7)]);
        extend(&[(3, 7), (8, 12)]);
        assert_eq!(find.hits, [(3, 7), (8, 12)]);
        find.start_at(7, |(_, end)| end);
        assert_eq!(find.status(), "2 of 2");
        assert_eq!(find.step(true), Some((3, 7)));
        assert_eq!(find.step(false), Some((8, 12)));
    }
}
