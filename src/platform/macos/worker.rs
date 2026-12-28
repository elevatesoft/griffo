use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::mpsc::{self, Sender},
    thread,
};

use crate::document::flow::{FlowDoc, Format};
use crate::document::{FixedPdf, Glyph, OpenError, Page, Raster, Theme};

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
}

pub(super) enum Response {
    FlowPreview(PathBuf, FlowDoc),
    Opened(PathBuf, Result<Opened, OpenError>),
    Rendered(RenderKey, Result<Raster, OpenError>),
    Text(usize, Vec<Glyph>),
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
                        let opened = if let Some(format) = Format::for_path(&path) {
                            let mut preview = |flow| {
                                send(Response::FlowPreview(path.clone(), flow));
                            };
                            guarded(|| FlowDoc::open(&path, format, Some(&mut preview))).map(
                                |flow| {
                                    document = None;
                                    Opened::Flow(flow)
                                },
                            )
                        } else {
                            guarded(|| FixedPdf::open(&path, password.as_deref())).map(|pdf| {
                                let pages = pdf.pages().to_vec();
                                document = Some(pdf);
                                Opened::Pdf(pages)
                            })
                        };
                        Response::Opened(path, opened)
                    }
                    Request::Render(key) => Response::Rendered(
                        key,
                        guarded(|| {
                            document
                                .as_ref()
                                .ok_or(OpenError::Damaged)?
                                .render(key.page, key.width, key.theme)
                        }),
                    ),
                    Request::Text(page) => Response::Text(
                        page,
                        guarded(|| Ok(document.as_ref().ok_or(OpenError::Damaged)?.glyphs(page)))
                            .unwrap_or_default(),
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
