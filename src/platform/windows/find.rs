use std::ops::Range;

use windows::{
    Win32::{
        Foundation::LPARAM,
        Globalization::{FIND_FROMSTART, FindNLSStringEx, NORM_IGNORECASE},
    },
    core::w,
};

use crate::find::{Find, FlowFind};

use super::{Grid, flow::FlowLayout};

const MAX_QUERY: usize = 2048;

pub(super) fn field(grid: Grid, sidebar: f32) -> (f32, f32) {
    let left = (sidebar + 20.0).max(84.0);
    (left, (grid.dip(grid.width) - 302.0).max(left + 8.0))
}

#[derive(Clone, Copy)]
pub(super) struct FlowHit {
    pub paragraph: usize,
    pub start: usize,
    pub end: usize,
    pub offset_end: usize,
}

#[derive(Default)]
pub(super) struct Bar {
    pub query: Vec<u16>,
    pub composing: Vec<u16>,
    pub caret: usize,
    pub anchor: usize,
    pub focused: bool,
    pub pdf: Option<Find>,
    pub pages: Vec<usize>,
    pub flow: Option<FlowFind<Vec<u16>, FlowHit>>,
    pub status: String,
}

pub(super) fn blur(slot: &mut Option<Bar>) -> bool {
    let Some(bar) = slot else { return false };
    bar.composing.clear();
    if std::mem::take(&mut bar.focused) && bar.query.is_empty() {
        *slot = None;
        true
    } else {
        false
    }
}

impl Bar {
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.query.len();
    }

    pub fn set_caret(&mut self, caret: usize, extend: bool) {
        self.caret = caret.min(self.query.len());
        if !extend {
            self.anchor = self.caret;
        }
    }

    pub fn move_caret(&mut self, right: bool, extend: bool) {
        let range = self.selection();
        let position = if !extend && !range.is_empty() {
            if right { range.end } else { range.start }
        } else {
            self.adjacent(right)
        };
        self.set_caret(position, extend);
    }

    pub fn replace(&mut self, value: impl IntoIterator<Item = u16>) {
        let range = self.selection();
        let limit = MAX_QUERY - self.query.len() + range.len();
        let value = value
            .into_iter()
            .filter(|unit| *unit >= 32 && *unit != 127)
            .take(limit)
            .collect::<Vec<_>>();
        let caret = range.start + value.len();
        self.query.splice(range, value);
        self.set_caret(caret, false);
    }

    pub fn delete(&mut self, forward: bool) {
        if self.selection().is_empty() {
            self.anchor = self.adjacent(forward);
        }
        self.replace([]);
    }

    fn adjacent(&self, right: bool) -> usize {
        let low_surrogate = |index| {
            self.query
                .get(index)
                .is_some_and(|unit| (0xDC00..=0xDFFF).contains(unit))
        };
        if right {
            let next = self.caret.saturating_add(1).min(self.query.len());
            next + usize::from(low_surrogate(next))
        } else {
            let previous = self.caret.saturating_sub(1);
            previous.saturating_sub(usize::from(low_surrogate(previous)))
        }
    }

    pub fn search_flow(&mut self, flow: &FlowLayout, from: usize) {
        if String::from_utf16_lossy(&self.query).trim().is_empty() {
            self.flow = None;
            self.status.clear();
            return;
        }
        let mut offset = 0;
        let starts: Vec<_> = flow
            .paragraphs
            .iter()
            .map(|paragraph| {
                let start = offset;
                offset += paragraph.text.len() + 1;
                start
            })
            .collect();
        let mut found = FlowFind::new(self.query.clone());
        found.extend(
            |hit: FlowHit| hit.offset_end,
            |query, from| {
                let first = starts
                    .partition_point(|&start| start <= from)
                    .saturating_sub(1);
                flow.paragraphs[first..]
                    .iter()
                    .enumerate()
                    .find_map(|(index, paragraph)| {
                        let index = first + index;
                        let offset = from.saturating_sub(starts[index]);
                        let tail = paragraph.text.get(offset..)?;
                        if tail.is_empty() {
                            return None;
                        }
                        let mut length = 0;
                        let relative = unsafe {
                            FindNLSStringEx(
                                w!(""),
                                FIND_FROMSTART | NORM_IGNORECASE.0,
                                tail,
                                query,
                                Some(&mut length),
                                None,
                                None,
                                LPARAM(0),
                            )
                        };
                        let start = offset + usize::try_from(relative).ok()?;
                        let length = usize::try_from(length).ok().filter(|&len| len != 0)?;
                        let end = start + length;
                        Some(FlowHit {
                            paragraph: index,
                            start,
                            end,
                            offset_end: starts[index] + end,
                        })
                    })
            },
        );
        found.start_at(starts.get(from).copied().unwrap_or(0), |hit| hit.offset_end);
        self.status = found.status();
        self.flow = Some(found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurring_closes_an_emptied_find_field_but_preserves_a_query() {
        let mut find = Some(Bar {
            focused: true,
            ..Bar::default()
        });
        find.as_mut().unwrap().replace("needle".encode_utf16());
        assert!(!blur(&mut find));
        let bar = find.as_mut().unwrap();
        assert!(!bar.focused);
        assert_eq!(String::from_utf16(&bar.query).unwrap(), "needle");
        bar.focused = true;
        bar.select_all();
        bar.delete(false);
        assert!(blur(&mut find));
        assert!(find.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::Bar;

    #[test]
    fn query_movement_and_deletion_keep_surrogate_pairs_together() {
        let mut bar = Bar::default();
        bar.replace("a😀b".encode_utf16());
        bar.move_caret(false, false);
        assert_eq!(bar.caret, 3);
        bar.delete(false);
        assert_eq!(String::from_utf16(&bar.query).unwrap(), "ab");
        bar.select_all();
        bar.replace("one\ntwo".encode_utf16());
        assert_eq!(String::from_utf16(&bar.query).unwrap(), "onetwo");
    }
}
