use std::path::PathBuf;

use crate::{document::SaveError, edits::Edits};

use super::worker::Request;

struct Queued {
    path: PathBuf,
    copy: bool,
    keep: Vec<usize>,
}

type Replacement = (PathBuf, PathBuf);

pub(crate) struct Finished<L> {
    pub path: Option<PathBuf>,
    pub leave: Option<L>,
    pub replacing: Option<Replacement>,
}

pub(crate) struct Saves<L> {
    pub edits: Edits,
    pub after_save: Option<L>,
    pub replacing: Option<Replacement>,
    queued: Option<Queued>,
    saving: Option<PathBuf>,
}

impl<L> Default for Saves<L> {
    fn default() -> Self {
        Self {
            edits: Edits::default(),
            after_save: None,
            replacing: None,
            queued: None,
            saving: None,
        }
    }
}

impl<L> Saves<L> {
    pub fn busy(&self) -> bool {
        self.queued.is_some() || self.saving.is_some()
    }

    pub fn queue(&mut self, path: PathBuf, copy: bool, keep: Vec<usize>) {
        self.queued = Some(Queued { path, copy, keep });
    }

    pub fn begin(&mut self, document: u64) -> Option<Request> {
        let Queued { path, copy, keep } = self.queued.take()?;
        self.saving = Some(path.clone());
        Some(if copy {
            Request::SaveCopy(document, path, keep)
        } else {
            Request::SaveInPlace(document, keep)
        })
    }

    pub fn begin_unedited_copy(&mut self, path: PathBuf) {
        self.saving = Some(path);
    }

    pub fn finish(&mut self) -> Finished<L> {
        Finished {
            path: self.saving.take(),
            leave: self.after_save.take(),
            replacing: self.replacing.take(),
        }
    }
}

pub(crate) fn reason(error: &SaveError) -> String {
    match error {
        SaveError::OnePage => "This PDF has only one page.",
        SaveError::Signed => "This PDF is signed, and deleting pages would break the signature.",
        SaveError::Encrypted => "This PDF is locked with a password, so Griffo can’t delete its pages.",
        SaveError::Xfa => "This PDF is an interactive form that Griffo can’t delete pages from.",
        SaveError::PageReferences => {
            "Something on a page you kept still depends on a page you deleted."
        }
        SaveError::TooLarge => "Deleting these pages would make the file larger.",
        SaveError::Fidelity => "Saving would have changed something on the pages you kept.",
        SaveError::Damaged => "Griffo couldn’t make a copy that opens correctly.",
        SaveError::SourceChanged => {
            "Another app changed this file after Griffo opened it. Open it again, then delete the pages."
        }
        SaveError::Exists => "A file with that name already exists.",
        SaveError::InvalidPages | SaveError::Unsupported => {
            "This PDF is built in a way Griffo can’t edit safely."
        }
        SaveError::Io(error) => return format!("The file couldn’t be written: {error}."),
    }
    .into()
}

pub(crate) fn refusal(error: &SaveError) -> String {
    let reason = reason(error);
    match error {
        SaveError::SourceChanged | SaveError::Exists | SaveError::Io(_) => reason,
        _ => format!("{reason} The file has not been changed."),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::document::Page;

    use super::*;

    #[test]
    fn taking_a_save_completion_does_not_commit_undo_history() {
        let mut saves = Saves::default();
        let page = Page {
            index: 0,
            width: 200.0,
            height: 300.0,
        };
        let other = Page { index: 1, ..page };
        saves.edits.delete(vec![page, other], &BTreeSet::from([0]));
        saves.queue("copy.pdf".into(), true, vec![1]);
        saves.after_save = Some("close");
        assert!(saves.busy());
        assert!(matches!(saves.begin(3), Some(Request::SaveCopy(3, _, keep)) if keep == [1]));
        assert!(saves.busy());
        let finished = saves.finish();
        assert_eq!(finished.path, Some("copy.pdf".into()));
        assert_eq!(finished.leave, Some("close"));
        assert!(finished.replacing.is_none());
        assert!(!saves.busy());
        assert!(saves.edits.edited());
        assert_eq!(saves.edits.undo(), Some(vec![page, other]));
    }
}
