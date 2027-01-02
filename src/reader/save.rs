#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
use std::time::Duration;
use std::{path::PathBuf, time::Instant};

use crate::{
    document::{SaveError, SaveGate},
    edits::Edits,
};

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
const CLOSE_WAIT: Duration = Duration::from_secs(10);

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
pub(crate) const SLOW_SAVE: &str = "This is taking longer than usual. If you close now, the save may not finish. The original file won’t be damaged.";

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
    started: Option<Instant>,
    gate: SaveGate,
}

impl<L> Default for Saves<L> {
    fn default() -> Self {
        Self {
            edits: Edits::default(),
            after_save: None,
            replacing: None,
            queued: None,
            saving: None,
            started: None,
            gate: SaveGate::default(),
        }
    }
}

impl<L> Saves<L> {
    pub fn busy(&self) -> bool {
        self.queued.is_some() || self.saving.is_some()
    }

    pub fn queue(&mut self, path: PathBuf, copy: bool, keep: Vec<usize>) {
        self.queued = Some(Queued { path, copy, keep });
        self.started = Some(Instant::now());
        self.gate = SaveGate::default();
    }

    pub fn begin(&mut self, document: u64) -> Option<Request> {
        let Queued { path, copy, keep } = self.queued.take()?;
        self.saving = Some(path.clone());
        Some(if copy {
            Request::SaveCopy(document, path, keep)
        } else {
            Request::SaveInPlace(document, keep, self.gate.clone())
        })
    }

    pub fn begin_unedited_copy(&mut self, path: PathBuf) {
        self.saving = Some(path);
    }

    pub fn finish(&mut self) -> Finished<L> {
        self.started = None;
        Finished {
            path: self.saving.take(),
            leave: self.after_save.take(),
            replacing: self.replacing.take(),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
impl<L> Saves<L> {
    pub fn close_wait(&self, now: Instant) -> Option<Duration> {
        self.started
            .filter(|_| self.busy())
            .map(|started| CLOSE_WAIT.saturating_sub(now.saturating_duration_since(started)))
    }

    pub fn abandon(&mut self) -> bool {
        if !self.gate.abandon() {
            self.started = None;
            return false;
        }
        *self = Self::default();
        true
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

    fn stuck() -> (Saves<&'static str>, SaveGate) {
        let mut saves = Saves::default();
        saves.queue("original.pdf".into(), false, vec![1]);
        saves.after_save = Some("close");
        let Some(Request::SaveInPlace(3, _, gate)) = saves.begin(3) else {
            panic!("the save did not start");
        };
        (saves, gate)
    }

    #[test]
    fn closing_is_offered_only_after_the_wait() {
        assert!(Saves::<()>::default().close_wait(Instant::now()).is_none());
        let (mut saves, _) = stuck();
        let started = saves.started.unwrap();
        let after = |seconds| started + Duration::from_secs(seconds);
        assert_eq!(saves.close_wait(started), Some(CLOSE_WAIT));
        assert_eq!(saves.close_wait(after(9)), Some(Duration::from_secs(1)));
        assert_eq!(saves.close_wait(after(10)), Some(Duration::ZERO));
        assert_eq!(saves.close_wait(after(600)), Some(Duration::ZERO));
        saves.finish();
        assert!(saves.close_wait(after(600)).is_none());
    }

    #[test]
    fn an_abandoned_save_never_replaces_the_original() {
        let (mut saves, gate) = stuck();
        assert!(saves.abandon());
        assert!(!saves.busy());
        assert!(!saves.edits.edited());
        assert!(matches!(gate.replace(), Err(SaveError::Io(_))));
    }

    #[test]
    fn a_replacement_that_started_is_never_abandoned() {
        let (mut saves, gate) = stuck();
        gate.replace().unwrap();
        assert!(!saves.abandon());
        assert!(saves.busy());
        assert!(saves.close_wait(Instant::now()).is_none());
        assert_eq!(saves.finish().leave, Some("close"));
    }

    #[test]
    fn a_save_that_has_not_started_can_be_abandoned() {
        let mut saves = Saves::<()>::default();
        saves.queue("original.pdf".into(), false, vec![1]);
        assert!(saves.abandon());
        assert!(saves.begin(3).is_none());
    }
}
