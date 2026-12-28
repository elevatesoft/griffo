mod canvas;
mod layout;
mod paper;
mod worker;

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::mpsc::Sender,
    time::Duration,
};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::{Retained, autoreleasepool},
    runtime::{NSObject, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy,
    NSApplicationDelegate, NSApplicationDelegateReply, NSAutoresizingMaskOptions,
    NSBackingStoreType, NSColor, NSEventModifierFlags, NSMenu, NSMenuItem, NSModalResponseOK,
    NSOpenPanel, NSScreen, NSScrollView, NSScrollerStyle, NSSecureTextField, NSView, NSWindow,
    NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility, NSWorkspace,
};
use objc2_foundation::{NSArray, NSNotification, NSSize, NSString, NSURL, ns_string};

use crate::document::{OpenError, Page};
use crate::{
    document::flow::{Block, FlowDoc},
    view::flow::FlowView,
};
use canvas::Canvas;
use layout::{fit, rect};
use paper::{Notice, STRIP, TitleStrip};
use worker::{Opened, Request, Response};

const FLOW_APPEND_BLOCKS: usize = 192;
const FLOW_APPEND_DELAY: Duration = Duration::from_millis(12);

thread_local! {
    static DELEGATE: RefCell<Option<Retained<App>>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct Reader {
    window: Option<Retained<NSWindow>>,
    scroll: Option<Retained<NSScrollView>>,
    canvas: Option<Retained<Canvas>>,
    flow: Option<FlowView>,
    flow_tail: Option<std::vec::IntoIter<Block>>,
    flow_tail_scheduled: bool,
    pending: Option<(PathBuf, Option<String>)>,
    opening: Option<PathBuf>,
    flow_preview: bool,
    working: bool,
    problem_path: Option<PathBuf>,
}

struct AppState {
    reader: RefCell<Reader>,
    worker: Sender<Request>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoAppDelegate"]
    #[ivars = AppState]
    struct App;

    unsafe impl NSObjectProtocol for App {}

    unsafe impl NSApplicationDelegate for App {
        #[allow(non_snake_case)]
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn applicationDidFinishLaunching(&self, _: &NSNotification) {
            let show_empty = {
                let s = self.ivars().reader.borrow();
                s.window.is_none() && !s.working && s.pending.is_none()
            };
            if show_empty { self.show(None, Vec::new(), None, None); }
        }

        #[allow(non_snake_case)]
        #[unsafe(method(application:openFiles:))]
        fn application_openFiles(&self, sender: &NSApplication, filenames: &NSArray<NSString>) {
            if let Some(path) = filenames.firstObject() {
                self.queue_open(PathBuf::from(path.to_string()), None);
                sender.replyToOpenOrPrint(NSApplicationDelegateReply::Success);
            } else {
                sender.replyToOpenOrPrint(NSApplicationDelegateReply::Failure);
            }
        }

        #[allow(non_snake_case)]
        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn applicationShouldTerminateAfterLastWindowClosed(&self, _: &NSApplication) -> bool { true }
    }

    unsafe impl NSWindowDelegate for App {
        #[allow(non_snake_case)]
        #[unsafe(method(windowDidResize:))]
        fn windowDidResize(&self, _: &NSNotification) {
            let (scroll, canvas, flow) = {
                let s = self.ivars().reader.borrow();
                (s.scroll.clone(), s.canvas.clone(), s.flow.clone())
            };
            if let Some(scroll) = scroll {
                if let Some(canvas) = canvas { canvas.resize(scroll.bounds().size); }
                if let Some(flow) = flow { flow.resize(scroll.contentSize()); }
            }
        }
    }

    impl App {
        #[unsafe(method(openDocument:))]
        fn open_document(&self, _: Option<&NSObject>) {
            let panel = NSOpenPanel::openPanel(self.mtm());
            panel.setCanChooseFiles(true);
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(false);
            #[allow(deprecated)]
            panel.setAllowedFileTypes(Some(&NSArray::from_slice(&[
                ns_string!("pdf"), ns_string!("docx"), ns_string!("rtf"), ns_string!("txt"),
                ns_string!("md"), ns_string!("markdown"),
            ])));
            if panel.runModal() == NSModalResponseOK
                && let Some(path) = panel.URL().and_then(|url| url.path())
            {
                self.queue_open(PathBuf::from(path.to_string()), None);
            }
        }

        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, _: Option<&NSObject>) { self.zoom(Some(1.25)); }

        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, _: Option<&NSObject>) { self.zoom(Some(0.8)); }

        #[unsafe(method(resetZoom:))]
        fn reset_zoom(&self, _: Option<&NSObject>) { self.zoom(None); }

        #[unsafe(method(revealDocument:))]
        fn reveal_document(&self, _: Option<&NSObject>) {
            if let Some(path) = self.ivars().reader.borrow().problem_path.clone() {
                let url = file_url(&path);
                let workspace = NSWorkspace::sharedWorkspace();
                if !is_keynote(&path) || !workspace.openURL(&url) {
                    workspace.activateFileViewerSelectingURLs(&NSArray::from_slice(&[&*url]));
                }
            }
        }
    }
);

pub(crate) fn run() {
    let path = std::env::args_os()
        .skip(1)
        .find(|arg| !arg.to_string_lossy().starts_with("-psn_"))
        .map(PathBuf::from);
    autoreleasepool(|_| {
        let mtm = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        let delegate: Retained<App> = unsafe {
            objc2::msg_send![
                super(mtm.alloc::<App>().set_ivars(AppState {
                    reader: RefCell::default(),
                    worker: worker::start(),
                })),
                init
            ]
        };
        DELEGATE.with_borrow_mut(|slot| *slot = Some(delegate.clone()));
        app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        menus(&app, &delegate);
        if let Some(path) = path {
            app.activate();
            delegate.queue_open(path, None);
        }
        app.run();
        app.setDelegate(None);
        DELEGATE.with_borrow_mut(|slot| *slot = None);
    });
}

fn with_app(f: impl FnOnce(&App)) {
    DELEGATE.with_borrow(|slot| {
        if let Some(app) = slot {
            f(app);
        }
    });
}

fn pump() {
    with_app(App::pump);
}
fn open(path: PathBuf) {
    with_app(|app| app.queue_open(path, None));
}
fn receive(response: Response) {
    with_app(|app| app.receive(response));
}

fn schedule_flow_tail() {
    let queue = dispatch2::DispatchQueue::main();
    if let Ok(when) = FLOW_APPEND_DELAY.try_into()
        && queue
            .after(when, || with_app(App::append_flow_tail))
            .is_ok()
    {
        return;
    }
    queue.exec_async(|| with_app(App::append_flow_tail));
}

impl App {
    fn queue_open(&self, path: PathBuf, password: Option<String>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        let mut s = self.ivars().reader.borrow_mut();
        if password.is_none()
            && (s.opening.as_ref() == Some(&path)
                || s.pending
                    .as_ref()
                    .is_some_and(|(pending, _)| *pending == path))
        {
            return;
        }
        s.flow_tail = None;
        s.pending = Some((path, password));
        drop(s);
        self.pump();
    }

    fn pump(&self) {
        let mut s = self.ivars().reader.borrow_mut();
        if s.working {
            return;
        }
        let request = if let Some((path, password)) = s.pending.take() {
            s.opening = Some(path.clone());
            Some(Request::Open(path, password))
        } else {
            s.canvas.as_ref().and_then(|canvas| canvas.next())
        };
        if let Some(request) = request {
            s.working = self.ivars().worker.send(request).is_ok();
        }
    }

    fn receive(&self, response: Response) {
        match response {
            Response::FlowPreview(path, flow) => {
                if self.ivars().reader.borrow().pending.is_none() {
                    self.show(Some(&path), Vec::new(), Some(flow), None);
                    let window = {
                        let mut reader = self.ivars().reader.borrow_mut();
                        reader.flow_preview = true;
                        reader.window.clone()
                    };
                    if let Some(window) = window {
                        window.displayIfNeeded();
                    }
                }
                return;
            }
            Response::Opened(path, Ok(opened)) => {
                let (preview, newer) = {
                    let mut s = self.ivars().reader.borrow_mut();
                    s.opening = None;
                    let preview = std::mem::take(&mut s.flow_preview) && s.flow.is_some();
                    (preview, s.pending.is_some())
                };
                if !newer {
                    match opened {
                        Opened::Pdf(pages) => self.show(Some(&path), pages, None, None),
                        Opened::Flow(flow) => {
                            if preview {
                                self.queue_flow_tail(flow.blocks);
                            } else {
                                self.show(Some(&path), Vec::new(), Some(flow), None);
                            }
                        }
                    }
                }
            }
            Response::Opened(path, Err(error)) => {
                let newer = {
                    let mut s = self.ivars().reader.borrow_mut();
                    s.opening = None;
                    s.flow_preview = false;
                    s.pending.is_some()
                };
                if !newer && matches!(error, OpenError::Password | OpenError::WrongPassword) {
                    self.ensure_empty();
                    let password = self.password(&path, &error);
                    let newer = self.ivars().reader.borrow().pending.is_some();
                    if let Some(password) = password
                        && !newer
                    {
                        self.queue_open(path, Some(password));
                    }
                } else if !newer {
                    self.show(Some(&path), Vec::new(), None, Some(&error));
                }
            }
            Response::Rendered(key, result) => {
                let canvas = self.ivars().reader.borrow().canvas.clone();
                if let Some(canvas) = canvas {
                    let failure = match result {
                        Ok(raster) => (!canvas.bitmap(key, raster)).then_some(OpenError::Damaged),
                        Err(error) => Some(error),
                    };
                    if let Some(error) = failure
                        && canvas.render_failed(key)
                    {
                        self.alert("Couldn’t draw this page", &error.to_string());
                    }
                }
            }
            Response::Text(page, glyphs) => {
                if let Some(canvas) = &self.ivars().reader.borrow().canvas {
                    canvas.text(page, glyphs);
                }
            }
            Response::Outline(..)
            | Response::SearchPage(..)
            | Response::Editability(..)
            | Response::SavedCopy(..)
            | Response::SavedInPlace(..) => {}
        }
        self.ivars().reader.borrow_mut().working = false;
        self.pump();
    }

    fn queue_flow_tail(&self, blocks: Vec<Block>) {
        if blocks.is_empty() {
            return;
        }
        let mut reader = self.ivars().reader.borrow_mut();
        reader.flow_tail = Some(blocks.into_iter());
        if !std::mem::replace(&mut reader.flow_tail_scheduled, true) {
            schedule_flow_tail();
        }
    }

    fn append_flow_tail(&self) {
        let (flow, blocks, more) = {
            let mut reader = self.ivars().reader.borrow_mut();
            reader.flow_tail_scheduled = false;
            let Some(mut tail) = reader.flow_tail.take() else {
                return;
            };
            let blocks = tail.by_ref().take(FLOW_APPEND_BLOCKS).collect();
            let more = tail.len() > 0;
            reader.flow_tail = more.then_some(tail);
            reader.flow_tail_scheduled = more;
            (reader.flow.clone(), blocks, more)
        };
        if let Some(flow) = flow {
            flow.append(FlowDoc {
                blocks,
                width: None,
            });
        }
        if more {
            schedule_flow_tail();
        }
    }

    fn ensure_empty(&self) {
        if self.ivars().reader.borrow().window.is_none() {
            self.show(None, Vec::new(), None, None);
        }
    }

    fn show(
        &self,
        path: Option<&Path>,
        pages: Vec<Page>,
        flow: Option<FlowDoc>,
        error: Option<&OpenError>,
    ) {
        let mtm = self.mtm();
        let existing = self.ivars().reader.borrow().window.clone();
        let fullscreen_size = existing
            .as_ref()
            .filter(|window| window.styleMask().contains(NSWindowStyleMask::FullScreen))
            .and_then(|window| window.contentView())
            .map(|root| root.bounds().size);
        let screen = existing
            .as_ref()
            .and_then(|window| window.screen())
            .or_else(|| NSScreen::mainScreen(mtm));
        let available = screen.map_or(rect(0., 0., 900., 650.), |screen| screen.visibleFrame());
        let body = if let Some(doc) = &flow {
            NSSize::new(
                FlowView::preferred_width(doc).min(available.size.width * 0.94),
                880.0_f64.min(available.size.height * 0.94 - STRIP),
            )
        } else {
            pages.first().copied().map_or(
                NSSize::new(
                    480.0_f64.min(available.size.width),
                    621.0_f64.min(available.size.height - STRIP),
                ),
                |page| {
                    fit(
                        page,
                        NSSize::new(
                            available.size.width * 0.94,
                            available.size.height * 0.94 - STRIP,
                        ),
                    )
                },
            )
        };
        let size = fullscreen_size.unwrap_or(NSSize::new(body.width, body.height + STRIP));
        let body = NSSize::new(size.width, size.height - STRIP);
        let frame = rect(
            available.origin.x + (available.size.width - size.width) / 2.0,
            available.origin.y + (available.size.height - size.height) / 2.0,
            size.width,
            size.height,
        );
        let window = existing.unwrap_or_else(|| {
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    mtm.alloc(),
                    frame,
                    NSWindowStyleMask::Titled
                        | NSWindowStyleMask::Closable
                        | NSWindowStyleMask::Miniaturizable
                        | NSWindowStyleMask::Resizable
                        | NSWindowStyleMask::FullSizeContentView,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            unsafe {
                window.setReleasedWhenClosed(false);
            }
            window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
            window.setTitlebarAppearsTransparent(true);
            window.setContentMinSize(NSSize::new(220.0, 96.0));
            window.setDelegate(Some(ProtocolObject::from_ref(self)));
            window
        });
        let root = NSView::initWithFrame(mtm.alloc(), rect(0.0, 0.0, size.width, size.height));
        let scroll =
            NSScrollView::initWithFrame(mtm.alloc(), rect(0.0, 0.0, body.width, body.height));
        scroll.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        scroll.setScrollerStyle(NSScrollerStyle::Overlay);
        let fixed = !pages.is_empty();
        let reading = fixed || flow.is_some();
        scroll.setHasVerticalScroller(reading);
        scroll.setHasHorizontalScroller(fixed);
        scroll.setAutohidesScrollers(true);
        scroll.setBackgroundColor(&NSColor::windowBackgroundColor());
        scroll.setAllowsMagnification(fixed);
        scroll.setMinMagnification(0.5);
        scroll.setMaxMagnification(4.0);
        let flow = flow.map(|doc| FlowView::new(mtm, &scroll, doc, open));
        let canvas = flow.is_none().then(|| {
            let canvas = Canvas::new(mtm, body, pages);
            scroll.setDocumentView(Some(&canvas));
            canvas
        });
        root.addSubview(&scroll);
        let strip = TitleStrip::new(mtm, rect(0.0, body.height, size.width, STRIP));
        strip.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        strip.setClipsToBounds(true);
        root.addSubview(&strip);
        if let Some(canvas) = canvas.as_ref().filter(|_| !reading) {
            let name = path.map(file_name);
            let keynote = path.is_some_and(is_keynote);
            let detail = error.map(|error| {
                if keynote {
                    "Griffo can’t open Keynote files.".into()
                } else {
                    error.to_string()
                }
            });
            let notice = Notice::new(
                canvas,
                self,
                name.as_deref()
                    .zip(detail.as_deref())
                    .map(|(n, d)| (n, d, keynote)),
            );
            canvas.set_notice(notice);
        }
        {
            let mut s = self.ivars().reader.borrow_mut();
            s.window = Some(window.clone());
            s.scroll = Some(scroll.clone());
            s.canvas = canvas.clone();
            s.flow = flow.clone();
            s.problem_path = error.and(path).map(Path::to_owned);
        }
        window.setTitle(&NSString::from_str(
            &path.map_or_else(|| "Griffo".into(), file_name),
        ));
        window.setRepresentedURL(path.map(file_url).as_deref());
        window.setContentView(Some(&root));
        if fullscreen_size.is_none() {
            window.setFrame_display(frame, false);
        }
        if let Some(canvas) = &canvas {
            canvas.resize(scroll.bounds().size);
            canvas.watch_clip(&scroll.contentView());
        }
        if let Some(flow) = &flow {
            flow.resize(scroll.contentSize());
        }
        window.makeKeyAndOrderFront(None);
        if let Some(canvas) = canvas {
            window.makeFirstResponder(Some(&canvas));
        }
        if let Some(flow) = flow {
            window.makeFirstResponder(Some(flow.text()));
        }
    }

    fn zoom(&self, factor: Option<f64>) {
        let (scroll, canvas) = {
            let s = self.ivars().reader.borrow();
            (s.scroll.clone(), s.canvas.clone())
        };
        if let (Some(scroll), Some(canvas)) = (scroll, canvas) {
            if !scroll.allowsMagnification() {
                return;
            }
            let zoom = factor
                .map_or(1.0, |factor| scroll.magnification() * factor)
                .clamp(0.5, 4.0);
            scroll.setMagnification(zoom);
            canvas.setNeedsDisplay(true);
        }
    }

    fn alert(&self, title: &str, message: &str) {
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(message));
        alert.runModal();
    }

    fn password(&self, path: &Path, error: &OpenError) -> Option<String> {
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(ns_string!("Unlock PDF"));
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        alert.setInformativeText(&NSString::from_str(&format!("{name}\n{error}")));
        let field = NSSecureTextField::initWithFrame(self.mtm().alloc(), rect(0., 0., 280., 24.));
        field.setPlaceholderString(Some(ns_string!("Password")));
        alert.setAccessoryView(Some(&field));
        alert.addButtonWithTitle(ns_string!("Open"));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        alert.window().setInitialFirstResponder(Some(&field));
        (alert.runModal() == NSAlertFirstButtonReturn).then(|| field.stringValue().to_string())
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn is_keynote(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("key"))
}

fn menus(app: &NSApplication, delegate: &App) {
    let mtm = delegate.mtm();
    let bar = NSMenu::new(mtm);
    let add_menu = |title: &str| {
        let title = NSString::from_str(title);
        let menu = NSMenu::initWithTitle(mtm.alloc(), &title);
        let item = NSMenuItem::new(mtm);
        item.setSubmenu(Some(&menu));
        bar.addItem(&item);
        menu
    };
    let add = |menu: &NSMenu, title: &str, action: Sel, key: &str, target: bool| {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        };
        if target {
            unsafe {
                item.setTarget(Some(delegate));
            }
        }
        menu.addItem(&item);
        item
    };
    let separator = |menu: &NSMenu| menu.addItem(&NSMenuItem::separatorItem(mtm));
    let griffo = add_menu("Griffo");
    add(
        &griffo,
        "About Griffo",
        sel!(orderFrontStandardAboutPanel:),
        "",
        false,
    );
    separator(&griffo);
    let services = add_menu_item(&griffo, mtm, "Services");
    app.setServicesMenu(Some(&services));
    separator(&griffo);
    add(&griffo, "Hide Griffo", sel!(hide:), "h", false);
    add(
        &griffo,
        "Hide Others",
        sel!(hideOtherApplications:),
        "h",
        false,
    )
    .setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    add(&griffo, "Show All", sel!(unhideAllApplications:), "", false);
    separator(&griffo);
    add(&griffo, "Quit Griffo", sel!(terminate:), "q", false);
    let file = add_menu("File");
    add(&file, "Open…", sel!(openDocument:), "o", true);
    add(&file, "Close", sel!(performClose:), "w", false);
    let edit = add_menu("Edit");
    add(&edit, "Cut", sel!(cut:), "x", false);
    add(&edit, "Copy", sel!(copy:), "c", false);
    add(&edit, "Paste", sel!(paste:), "v", false);
    add(&edit, "Select All", sel!(selectAll:), "a", false);
    let view = add_menu("View");
    add(&view, "Zoom In", sel!(zoomIn:), "+", true);
    let equals = add(&view, "Zoom In", sel!(zoomIn:), "=", true);
    equals.setHidden(true);
    equals.setAllowsKeyEquivalentWhenHidden(true);
    add(&view, "Zoom Out", sel!(zoomOut:), "-", true);
    add(&view, "Fit Width", sel!(resetZoom:), "0", true);
    let windows = add_menu("Window");
    add(&windows, "Minimize", sel!(performMiniaturize:), "m", false);
    add(&windows, "Zoom", sel!(performZoom:), "", false);
    separator(&windows);
    add(
        &windows,
        "Bring All to Front",
        sel!(arrangeInFront:),
        "",
        false,
    );
    app.setWindowsMenu(Some(&windows));
    app.setHelpMenu(Some(&add_menu("Help")));
    app.setMainMenu(Some(&bar));
}

fn add_menu_item(parent: &NSMenu, mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
    let title = NSString::from_str(title);
    let menu = NSMenu::initWithTitle(mtm.alloc(), &title);
    let item = NSMenuItem::new(mtm);
    item.setTitle(&title);
    item.setSubmenu(Some(&menu));
    parent.addItem(&item);
    menu
}
