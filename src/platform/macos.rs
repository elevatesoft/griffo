mod canvas;
mod layout;
mod worker;

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::mpsc::Sender,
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
    NSOpenPanel, NSScreen, NSScrollView, NSScrollerStyle, NSSecureTextField, NSWindow,
    NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSArray, NSNotification, NSSize, NSString, NSURL, ns_string};

use crate::document::{OpenError, Page};
use canvas::Canvas;
use layout::{fit, rect};
use worker::{Request, Response};

thread_local! {
    static DELEGATE: RefCell<Option<Retained<App>>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct Reader {
    window: Option<Retained<NSWindow>>,
    scroll: Option<Retained<NSScrollView>>,
    canvas: Option<Retained<Canvas>>,
    pending: Option<(PathBuf, Option<String>)>,
    working: bool,
    modal: bool,
    finder_reply: bool,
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
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn applicationDidFinishLaunching(&self, _: &NSNotification) {
            let app = NSApplication::sharedApplication(self.mtm());
            app.activate();
            let show_empty = {
                let s = self.ivars().reader.borrow();
                s.window.is_none() && !s.working && s.pending.is_none()
            };
            if show_empty { self.show(None, Vec::new()); }
        }

        #[unsafe(method(application:openFiles:))]
        fn application_openFiles(&self, sender: &NSApplication, filenames: &NSArray<NSString>) {
            if let Some(path) = filenames.firstObject() {
                self.ivars().reader.borrow_mut().finder_reply = true;
                self.queue_open(PathBuf::from(path.to_string()), None);
            } else {
                sender.replyToOpenOrPrint(NSApplicationDelegateReply::Failure);
            }
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn applicationShouldTerminateAfterLastWindowClosed(&self, _: &NSApplication) -> bool { true }
    }

    unsafe impl NSWindowDelegate for App {
        #[unsafe(method(windowDidResize:))]
        fn windowDidResize(&self, _: &NSNotification) {
            let (scroll, canvas) = {
                let s = self.ivars().reader.borrow();
                (s.scroll.clone(), s.canvas.clone())
            };
            if let (Some(scroll), Some(canvas)) = (scroll, canvas) {
                canvas.resize(scroll.bounds().size);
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
            panel.setAllowedFileTypes(Some(&NSArray::from_slice(&[ns_string!("pdf")])));
            if panel.runModal() == NSModalResponseOK {
                if let Some(path) = panel.URL().and_then(|url| url.path()) {
                    self.queue_open(PathBuf::from(path.to_string()), None);
                }
            }
        }

        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, _: Option<&NSObject>) { self.zoom(Some(1.25)); }

        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, _: Option<&NSObject>) { self.zoom(Some(0.8)); }

        #[unsafe(method(resetZoom:))]
        fn reset_zoom(&self, _: Option<&NSObject>) { self.zoom(None); }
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

impl App {
    fn queue_open(&self, path: PathBuf, password: Option<String>) {
        self.ivars().reader.borrow_mut().pending = Some((path, password));
        self.pump();
    }

    fn pump(&self) {
        let mut s = self.ivars().reader.borrow_mut();
        if s.working || s.modal {
            return;
        }
        let request = if let Some((path, password)) = s.pending.take() {
            Some(Request::Open(path, password))
        } else {
            s.canvas.as_ref().and_then(|canvas| canvas.next())
        };
        if let Some(request) = request {
            s.working = self.ivars().worker.send(request).is_ok();
        }
    }

    fn receive(&self, response: Response) {
        self.ivars().reader.borrow_mut().working = false;
        match response {
            Response::Opened(path, Ok(pages)) => {
                self.show(Some(&path), pages);
                self.reply_to_finder(NSApplicationDelegateReply::Success);
            }
            Response::Opened(path, Err(error)) => {
                self.ensure_empty();
                self.ivars().reader.borrow_mut().modal = true;
                if matches!(error, OpenError::Password | OpenError::WrongPassword) {
                    if let Some(password) = self.password(&path, &error) {
                        self.queue_open(path, Some(password));
                    } else {
                        self.reply_to_finder(NSApplicationDelegateReply::Cancel);
                    }
                } else {
                    self.alert("Couldn’t open PDF", &error.to_string());
                    self.reply_to_finder(NSApplicationDelegateReply::Failure);
                }
                self.ivars().reader.borrow_mut().modal = false;
            }
            Response::Rendered(key, result) => {
                let canvas = self.ivars().reader.borrow().canvas.clone();
                if let Some(canvas) = canvas {
                    let failure = match result {
                        Ok(raster) => (!canvas.bitmap(key, raster)).then_some(OpenError::Damaged),
                        Err(error) => Some(error),
                    };
                    if let Some(error) = failure {
                        if canvas.render_failed(key) {
                            self.ivars().reader.borrow_mut().modal = true;
                            self.alert("Couldn’t draw this page", &error.to_string());
                            self.ivars().reader.borrow_mut().modal = false;
                        }
                    }
                }
            }
            Response::Text(page, glyphs) => {
                if let Some(canvas) = &self.ivars().reader.borrow().canvas {
                    canvas.text(page, glyphs);
                }
            }
        }
        self.pump();
    }

    fn reply_to_finder(&self, reply: NSApplicationDelegateReply) {
        if std::mem::take(&mut self.ivars().reader.borrow_mut().finder_reply) {
            NSApplication::sharedApplication(self.mtm()).replyToOpenOrPrint(reply);
        }
    }

    fn ensure_empty(&self) {
        if self.ivars().reader.borrow().window.is_none() {
            self.show(None, Vec::new());
        }
    }

    fn show(&self, path: Option<&Path>, pages: Vec<Page>) {
        let mtm = self.mtm();
        let existing = self.ivars().reader.borrow().window.clone();
        let screen = existing
            .as_ref()
            .and_then(|window| window.screen())
            .or_else(|| NSScreen::mainScreen(mtm));
        let available = screen.map_or(rect(0., 0., 900., 650.), |screen| screen.visibleFrame());
        let size = pages.first().copied().map_or(
            NSSize::new(
                440.0_f64.min(available.size.width),
                330.0_f64.min(available.size.height),
            ),
            |page| {
                fit(
                    page,
                    NSSize::new(available.size.width * 0.94, available.size.height * 0.94),
                )
            },
        );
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
            window.setDelegate(Some(ProtocolObject::from_ref(self)));
            window
        });
        let scroll =
            NSScrollView::initWithFrame(mtm.alloc(), rect(0.0, 0.0, size.width, size.height));
        scroll.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        scroll.setScrollerStyle(NSScrollerStyle::Overlay);
        scroll.setHasVerticalScroller(true);
        scroll.setHasHorizontalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setBackgroundColor(&NSColor::windowBackgroundColor());
        scroll.setAllowsMagnification(path.is_some());
        scroll.setMinMagnification(0.5);
        scroll.setMaxMagnification(4.0);
        let canvas = Canvas::new(mtm, size, pages);
        scroll.setDocumentView(Some(&canvas));
        {
            let mut s = self.ivars().reader.borrow_mut();
            s.window = Some(window.clone());
            s.scroll = Some(scroll.clone());
            s.canvas = Some(canvas.clone());
        }
        window.setTitle(&path.map_or_else(
            || NSString::from_str("Griffo"),
            |p| NSString::from_str(&p.file_name().unwrap_or(p.as_os_str()).to_string_lossy()),
        ));
        window.setRepresentedURL(
            path.map(|p| NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy())))
                .as_deref(),
        );
        window.setContentView(Some(&scroll));
        window.setFrame_display(frame, false);
        window.makeKeyAndOrderFront(None);
        window.makeFirstResponder(Some(&canvas));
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
    add(&edit, "Copy", sel!(copy:), "c", false);
    let view = add_menu("View");
    add(&view, "Zoom In", sel!(zoomIn:), "+", true);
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
