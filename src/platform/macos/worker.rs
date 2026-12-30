use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::mpsc::{self, Sender},
    thread,
};

use crate::document::flow::{FlowDoc, Format};
use crate::document::{
    FixedPdf, Glyph, OpenError, OutlineEntry, Page, PageContentBounds, Raster, SaveError,
    SearchHit, Theme,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RenderKey {
    pub page: usize,
    pub width: u32,
    pub theme: Theme,
}

pub(super) enum Request {
    Open(PathBuf, Option<String>),
    Render(RenderKey),
    Text(usize),
    Outline(u64),
    MeasureMargins(u64, usize),
    SearchPage(u64, usize, String),
    CheckEditability(u64),
    SaveCopy(u64, PathBuf, Vec<usize>),
    SaveInPlace(u64, Vec<usize>),
}

pub(super) enum Response {
    FlowPreview(PathBuf, FlowDoc),
    Opened(PathBuf, Result<Opened, OpenError>),
    Rendered(RenderKey, Result<Raster, OpenError>),
    Text(usize, Vec<Glyph>),
    Outline(u64, Vec<OutlineEntry>),
    MeasuredMargins(u64, usize, Option<PageContentBounds>),
    SearchPage(u64, usize, Vec<SearchHit>),
    Editability(u64, Result<(), SaveError>),
    SavedCopy(u64, Result<(), SaveError>),
    SavedInPlace(u64, Result<(), SaveError>),
}

pub(super) enum Opened {
    Pdf(Vec<Page>),
    Flow(FlowDoc),
}

pub(super) fn start() -> Sender<Request> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("griffo-reader".into())
        .spawn(move || {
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
                    Request::SaveCopy(token, path, keep) => Response::SavedCopy(
                        token,
                        save(document.as_ref(), damaged, |pdf| {
                            pdf.save_copy(&path, &keep)
                        }),
                    ),
                    Request::SaveInPlace(token, keep) => Response::SavedInPlace(
                        token,
                        save(document.as_ref(), damaged, |pdf| pdf.save_in_place(&keep)),
                    ),
                };
                send(response);
            }
        })
        .expect("could not start reader worker");
    tx
}

fn send(response: Response) {
    dispatch2::DispatchQueue::main().exec_async(move || super::receive(response));
}

fn guarded<T>(work: impl FnOnce() -> Result<T, OpenError>) -> Result<T, OpenError> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or(Err(OpenError::Damaged))
}

fn save(
    pdf: Option<&FixedPdf>,
    damaged: bool,
    write: impl FnOnce(&FixedPdf) -> Result<(), SaveError>,
) -> Result<(), SaveError> {
    if damaged {
        return Err(SaveError::Damaged);
    }
    let pdf = pdf.ok_or(SaveError::Damaged)?;
    catch_unwind(AssertUnwindSafe(|| write(pdf))).unwrap_or(Err(SaveError::Damaged))
}
