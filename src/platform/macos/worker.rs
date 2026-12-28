use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::mpsc::{self, Sender},
    thread,
};

use crate::document::flow::{FlowDoc, Format};
use crate::document::{FixedPdf, Glyph, OpenError, OutlineEntry, Page, Raster, SearchHit, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RenderKey {
    pub page: usize,
    pub width: u32,
    pub theme: Theme,
}

#[allow(dead_code)]
pub(super) struct Save {
    pub path: PathBuf,
    pub copy: bool,
    pub keep: Vec<usize>,
}

pub(super) enum Request {
    Open(PathBuf, Option<String>),
    Render(RenderKey),
    FirstPage(RenderKey, mpsc::SyncSender<Response>),
    Text(usize),
    Outline(u64),
    SearchPage(u64, usize, String),
    #[allow(dead_code)]
    Save(u64, Save),
}

pub(super) enum Response {
    FlowPreview(PathBuf, FlowDoc),
    Opened(PathBuf, Result<Opened, OpenError>),
    Rendered(RenderKey, Result<Raster, OpenError>),
    Text(usize, Vec<Glyph>),
    Outline(u64, Vec<OutlineEntry>),
    SearchPage(u64, usize, Vec<SearchHit>),
    Saved(u64, Result<(), String>),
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
            while let Ok(request) = rx.recv() {
                let response = match request {
                    Request::Open(path, password) => {
                        document = None;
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
                    Request::Render(key) | Request::FirstPage(key, _) => {
                        let rendered = guarded(|| {
                            document
                                .as_ref()
                                .ok_or(OpenError::Damaged)?
                                .render(key.page, key.width, key.theme)
                        });
                        let response = Response::Rendered(key, rendered);
                        if let Request::FirstPage(_, first) = request {
                            match first.send(response) {
                                Ok(()) => continue,
                                Err(late) => late.0,
                            }
                        } else {
                            response
                        }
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
                    Request::Save(token, _) => {
                        Response::Saved(token, Err("Griffo can’t save PDFs yet.".into()))
                    }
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
