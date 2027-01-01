use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::mpsc::{self, Sender},
    thread,
};

#[cfg(not(any(target_os = "macos", windows)))]
use crate::document::VerifiedCopy;
use crate::document::flow::{FlowDoc, Format};
use crate::document::{
    FixedPdf, Glyph, OpenError, OutlineEntry, Page, PageContentBounds, Raster, SaveError, SaveGate,
    SearchHit, Theme,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RenderKey {
    pub page: usize,
    pub width: u32,
    pub theme: Theme,
}

pub(crate) enum Request {
    Open(PathBuf, Option<String>),
    Render(RenderKey),
    Text(usize),
    Outline(u64),
    MeasureMargins(u64, usize),
    SearchPage(u64, usize, String),
    CheckEditability(u64),
    #[cfg(not(any(target_os = "macos", windows)))]
    PrepareCopy(u64, Vec<usize>),
    SaveCopy(u64, PathBuf, Vec<usize>),
    SaveInPlace(u64, Vec<usize>, SaveGate),
}

pub(crate) enum Response {
    FlowPreview(PathBuf, FlowDoc),
    Opened(PathBuf, Result<Opened, OpenError>),
    Rendered(RenderKey, Result<Raster, OpenError>),
    Text(usize, Vec<Glyph>),
    Outline(u64, Vec<OutlineEntry>),
    MeasuredMargins(u64, usize, Option<PageContentBounds>),
    SearchPage(u64, usize, Vec<SearchHit>),
    Editability(u64, Result<(), SaveError>),
    #[cfg(not(any(target_os = "macos", windows)))]
    PreparedCopy(u64, Result<VerifiedCopy, SaveError>),
    SavedCopy(u64, Result<(), SaveError>),
    SavedInPlace(u64, Result<(), SaveError>),
}

pub(crate) enum Opened {
    Pdf(Vec<Page>),
    Flow(FlowDoc),
}

#[derive(Default)]
pub(crate) struct Queue {
    pending: Option<(PathBuf, Option<String>)>,
    opening: Option<PathBuf>,
    pub working: bool,
    pub thumbnail: bool,
    pub check_wanted: bool,
    pub outline_wanted: bool,
}

pub(crate) enum Background {
    RequiredMargins,
    Canvas,
    Thumbnail,
    Margins,
    Find,
}

impl Queue {
    pub fn queue_open(&mut self, path: PathBuf, password: Option<String>) -> bool {
        if password.is_none()
            && (self.opening.as_ref() == Some(&path)
                || self
                    .pending
                    .as_ref()
                    .is_some_and(|(pending, _)| *pending == path))
        {
            return false;
        }
        self.pending = Some((path, password));
        true
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn take_open(&mut self) -> Option<Request> {
        let (path, password) = self.pending.take()?;
        self.opening = Some(path.clone());
        Some(Request::Open(path, password))
    }

    pub fn opened(&mut self) {
        self.opening = None;
    }

    pub fn background(
        &mut self,
        document: u64,
        mut propose: impl FnMut(Background) -> Option<Request>,
    ) -> Option<Request> {
        self.thumbnail = false;
        if let Some(request) =
            propose(Background::RequiredMargins).or_else(|| propose(Background::Canvas))
        {
            return Some(request);
        }
        if std::mem::take(&mut self.check_wanted) {
            return Some(Request::CheckEditability(document));
        }
        if let Some(request) = propose(Background::Thumbnail) {
            self.thumbnail = true;
            return Some(request);
        }
        if std::mem::take(&mut self.outline_wanted) {
            return Some(Request::Outline(document));
        }
        propose(Background::Margins).or_else(|| propose(Background::Find))
    }
}

pub(crate) fn start(send: impl FnMut(Response) + Send + 'static) -> Sender<Request> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("griffo-reader".into())
        .spawn(move || {
            let mut send = send;
            let mut document = None::<FixedPdf>;
            let mut damaged = false;
            while let Ok(request) = rx.recv() {
                let response = match request {
                    Request::Open(path, password) => {
                        document = None;
                        damaged = false;
                        let opened = if let Some(format) = Format::for_path(&path) {
                            let mut preview = |flow| {
                                send(Response::FlowPreview(path.clone(), flow));
                            };
                            guarded(|| FlowDoc::open(&path, format, Some(&mut preview)))
                                .map(Opened::Flow)
                        } else {
                            guarded(|| FixedPdf::open(&path, password.as_deref())).map(|pdf| {
                                let pages = pdf.pages().to_vec();
                                document = Some(pdf);
                                Opened::Pdf(pages)
                            })
                        };
                        Response::Opened(path, opened)
                    }
                    Request::Render(key) => {
                        let rendered = guarded(|| {
                            document
                                .as_ref()
                                .ok_or(OpenError::Damaged)?
                                .render(key.page, key.width, key.theme)
                        });
                        damaged |= rendered
                            .as_ref()
                            .is_err_and(|e| matches!(e, OpenError::Damaged));
                        Response::Rendered(key, rendered)
                    }
                    Request::Text(page) => Response::Text(
                        page,
                        guarded(|| Ok(document.as_ref().ok_or(OpenError::Damaged)?.glyphs(page)))
                            .unwrap_or_default(),
                    ),
                    Request::Outline(token) => Response::Outline(
                        token,
                        guarded(|| {
                            let entries = document.as_ref().ok_or(OpenError::Damaged)?.outline();
                            Ok(entries.to_vec())
                        })
                        .unwrap_or_default(),
                    ),
                    Request::MeasureMargins(token, page) => Response::MeasuredMargins(
                        token,
                        page,
                        guarded(|| Ok(document.as_ref().and_then(|pdf| pdf.content_bounds(page))))
                            .unwrap_or_default(),
                    ),
                    Request::SearchPage(token, page, query) => Response::SearchPage(
                        token,
                        page,
                        guarded(|| {
                            Ok(document
                                .as_ref()
                                .ok_or(OpenError::Damaged)?
                                .search_page(page, &query))
                        })
                        .unwrap_or_default(),
                    ),
                    Request::CheckEditability(token) => Response::Editability(
                        token,
                        save(document.as_ref(), damaged, FixedPdf::check_editability),
                    ),
                    #[cfg(not(any(target_os = "macos", windows)))]
                    Request::PrepareCopy(token, keep) => Response::PreparedCopy(
                        token,
                        save(document.as_ref(), damaged, |pdf| pdf.verified_copy(&keep)),
                    ),
                    Request::SaveCopy(token, path, keep) => Response::SavedCopy(
                        token,
                        save(document.as_ref(), damaged, |pdf| {
                            pdf.save_copy(&path, &keep)
                        }),
                    ),
                    Request::SaveInPlace(token, keep, gate) => Response::SavedInPlace(
                        token,
                        save(document.as_ref(), damaged, |pdf| {
                            pdf.replace_original(&keep, &gate)
                        }),
                    ),
                };
                send(response);
            }
        })
        .expect("could not start reader worker");
    tx
}

fn guarded<T>(work: impl FnOnce() -> Result<T, OpenError>) -> Result<T, OpenError> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or(Err(OpenError::Damaged))
}

fn save<T>(
    pdf: Option<&FixedPdf>,
    damaged: bool,
    write: impl FnOnce(&FixedPdf) -> Result<T, SaveError>,
) -> Result<T, SaveError> {
    if damaged {
        return Err(SaveError::Damaged);
    }
    let pdf = pdf.ok_or(SaveError::Damaged)?;
    catch_unwind(AssertUnwindSafe(|| write(pdf))).unwrap_or(Err(SaveError::Damaged))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prioritizes_visible_work_without_consuming_later_requests() {
        let mut queue = Queue {
            check_wanted: true,
            outline_wanted: true,
            ..Default::default()
        };
        let key = RenderKey {
            page: 7,
            width: 100,
            theme: Theme::Light,
        };
        let mut margins = true;
        let mut text = true;
        let mut thumb = true;
        let mut propose = |stage| match stage {
            Background::RequiredMargins if std::mem::take(&mut margins) => {
                Some(Request::MeasureMargins(3, 7))
            }
            Background::Canvas if std::mem::take(&mut text) => Some(Request::Text(7)),
            Background::Thumbnail if std::mem::take(&mut thumb) => Some(Request::Render(key)),
            Background::Find => Some(Request::SearchPage(4, 7, "query".into())),
            _ => None,
        };
        assert!(matches!(
            queue.background(3, &mut propose),
            Some(Request::MeasureMargins(3, 7))
        ));
        assert!(matches!(
            queue.background(3, &mut propose),
            Some(Request::Text(7))
        ));
        assert!(matches!(
            queue.background(3, &mut propose),
            Some(Request::CheckEditability(3))
        ));
        assert!(matches!(queue.background(3, &mut propose), Some(Request::Render(k)) if k == key));
        assert!(queue.thumbnail);
        assert!(matches!(
            queue.background(3, &mut propose),
            Some(Request::Outline(3))
        ));
        assert!(!queue.thumbnail);
        assert!(matches!(
            queue.background(3, &mut propose),
            Some(Request::SearchPage(4, 7, _))
        ));
    }

    #[test]
    fn newer_opens_replace_pending_paths_but_password_retries_are_not_deduplicated() {
        let mut queue = Queue::default();
        let first = PathBuf::from("first.pdf");
        let second = PathBuf::from("second.pdf");
        assert!(queue.queue_open(first.clone(), None));
        assert!(!queue.queue_open(first, None));
        assert!(queue.queue_open(second.clone(), None));
        assert!(matches!(queue.take_open(), Some(Request::Open(path, None)) if path == second));
        assert!(!queue.queue_open(second.clone(), None));
        assert!(queue.queue_open(second.clone(), Some("retry".into())));
        assert!(
            matches!(queue.take_open(), Some(Request::Open(path, Some(password))) if path == second && password == "retry")
        );
        queue.opened();
        assert!(queue.queue_open(second, None));
    }
}
