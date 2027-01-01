use crate::document::OutlineEntry;

pub(crate) struct Row {
    pub entry: usize,
    pub slot: Option<usize>,
    pub level: usize,
    pub number: Option<String>,
    pub title: String,
    pub part: bool,
}

pub(crate) struct Outline {
    entries: Vec<OutlineEntry>,
    parents: Vec<Option<usize>>,
    chapter_depth: usize,
    names: bool,
}

impl Outline {
    pub fn new(entries: Vec<OutlineEntry>) -> Self {
        Self::build(entries, false)
    }

    #[cfg(target_os = "linux")]
    pub fn names(entries: Vec<OutlineEntry>) -> Self {
        Self::build(entries, true)
    }

    fn build(entries: Vec<OutlineEntry>, names: bool) -> Self {
        let mut open: Vec<usize> = Vec::new();
        let mut parents = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            while open
                .last()
                .is_some_and(|&last| entries[last].depth >= entry.depth)
            {
                open.pop();
            }
            parents.push(open.last().copied());
            open.push(index);
        }
        let parts = entries
            .iter()
            .enumerate()
            .filter(|(index, entry)| {
                entry.depth == 1
                    && parents[*index].is_some_and(|parent| {
                        let title = &entries[parent].title;
                        is_part(title)
                            || is_roman(title)
                                && entries.get(index + 1).is_some_and(|next| next.depth == 2)
                    })
            })
            .count();
        let chapter_depth = usize::from(!names && parts > 0);
        Self {
            entries,
            parents,
            chapter_depth,
            names,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn at_page(&self, slot: usize, slot_of: impl Fn(usize) -> Option<usize>) -> Option<usize> {
        let mut before = None::<(usize, usize)>;
        for (index, entry) in self.entries.iter().enumerate() {
            match entry.page.and_then(&slot_of) {
                Some(at) if at == slot => return Some(index),
                Some(at) if at < slot && before.is_none_or(|(last, _)| last <= at) => {
                    before = Some((at, index));
                }
                _ => {}
            }
        }
        before.map(|(_, index)| index)
    }

    pub fn rows(
        &self,
        current: Option<usize>,
        slot_of: impl Fn(usize) -> Option<usize>,
    ) -> Vec<Row> {
        let mut open = Vec::new();
        let mut at = current;
        while let Some(index) = at {
            open.push(index);
            at = self.parents[index];
        }
        self.entries
            .iter()
            .enumerate()
            .filter(|(index, entry)| {
                entry.depth <= self.chapter_depth
                    || self.parents[*index].is_some_and(|parent| open.contains(&parent))
            })
            .filter_map(|(index, entry)| {
                let slot = entry.page.and_then(&slot_of);
                if entry.page.is_some() && slot.is_none() {
                    return None;
                }
                let (number, title) = if self.names {
                    (None, entry.title.clone())
                } else {
                    split_number(&entry.title)
                };
                Some(Row {
                    entry: index,
                    slot,
                    level: entry.depth.saturating_sub(self.chapter_depth),
                    number,
                    title,
                    part: self.chapter_depth == 1
                        && entry.depth == 0
                        && (is_part(&entry.title) || is_roman(&entry.title)),
                })
            })
            .collect()
    }
}

fn is_part(title: &str) -> bool {
    title.trim_start().to_lowercase().starts_with("part ")
}

fn is_roman(title: &str) -> bool {
    title.split_whitespace().next().is_some_and(|word| {
        word.trim_end_matches('.')
            .bytes()
            .all(|b| b"IVX".contains(&b))
    })
}

fn split_number(title: &str) -> (Option<String>, String) {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((number, rest)) = title.split_once(' ') {
        let digits = number.trim_end_matches('.');
        if number.len() <= 8
            && !digits.is_empty()
            && digits.split('.').all(|part| {
                !part.is_empty() && part.len() <= 3 && part.bytes().all(|b| b.is_ascii_digit())
            })
        {
            return (Some(digits.to_owned()), rest.to_owned());
        }
    }
    (None, title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline() -> Outline {
        Outline::new(
            [
                ("Preface", 1, 0),
                ("Part I Foundations", 5, 0),
                ("1 Type theory", 6, 1),
                ("1.1 Type theory versus set theory", 6, 2),
                ("1.2 Function types", 9, 2),
                ("2 Homotopy type theory", 20, 1),
                ("2.1 Types are higher groupoids", 22, 2),
            ]
            .map(|(title, page, depth)| OutlineEntry {
                title: title.into(),
                page: Some(page),
                depth,
            })
            .into(),
        )
    }

    #[test]
    fn sections_open_only_under_the_current_chapter() {
        let outline = outline();
        let titles = |slot| {
            let current = outline.at_page(slot, Some);
            outline
                .rows(current, Some)
                .into_iter()
                .map(|row| row.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(outline.at_page(6, Some), Some(2));
        assert_eq!(outline.at_page(8, Some), Some(2 + 1));
        assert_eq!(
            titles(8),
            [
                "Preface",
                "Part I Foundations",
                "Type theory",
                "Type theory versus set theory",
                "Function types",
                "Homotopy type theory"
            ]
        );
        assert_eq!(titles(1).len(), 4);
        assert_eq!(titles(23).last().unwrap(), "Types are higher groupoids");
    }

    #[test]
    fn following_uses_document_position_not_contents_order() {
        let outline = Outline::new(
            [("Chapter two", 20), ("Chapter one", 10)]
                .map(|(title, at)| OutlineEntry {
                    title: title.into(),
                    page: Some(at),
                    depth: 0,
                })
                .into(),
        );
        assert_eq!(outline.at_page(9, Some), None);
        assert_eq!(outline.at_page(15, Some), Some(1));
        assert_eq!(outline.at_page(25, Some), Some(0));
        assert_eq!(outline.rows(Some(1), Some)[0].title, "Chapter two");
    }

    #[test]
    fn roman_parts_count_only_above_chapters_with_sections() {
        let depth = |titles: &[(&str, usize)]| {
            Outline::new(
                titles
                    .iter()
                    .map(|&(title, depth)| OutlineEntry {
                        title: title.into(),
                        page: Some(0),
                        depth,
                    })
                    .collect(),
            )
            .chapter_depth
        };
        assert_eq!(
            depth(&[("I Foundations", 0), ("1 Types", 1), ("1.1 Sets", 2)]),
            1
        );
        assert_eq!(
            depth(&[("I Introduction", 0), ("A Scope", 1), ("B Terms", 1)]),
            0
        );
    }

    #[test]
    fn deleted_destinations_are_hidden() {
        let outline = outline();
        let slot_of = |page| (page != 20).then_some(page);
        assert!(
            outline
                .rows(None, slot_of)
                .iter()
                .all(|row| row.title != "Homotopy type theory")
        );
    }

    #[test]
    fn numbers_are_split_from_titles() {
        assert_eq!(
            split_number("1.10  Pattern matching"),
            (Some("1.10".into()), "Pattern matching".into())
        );
        assert_eq!(
            split_number("2026 in review"),
            (None, "2026 in review".into())
        );
        assert_eq!(split_number("Notes"), (None, "Notes".into()));
    }
}
