mod about;
mod canvas;
mod control;
mod font_list;
mod layout;
mod motion;
mod paper;
mod prefs;
mod reveal;
mod settings;
mod sidebar;
mod typeface;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashSet},
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::mpsc::Sender,
    time::{Duration, Instant, SystemTime},
};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertThirdButtonReturn, NSApplication,
    NSApplicationActivationPolicy, NSApplicationDelegate, NSApplicationDelegateReply,
    NSApplicationTerminateReply, NSBackingStoreType, NSBeep, NSColor, NSControl,
    NSControlTextEditingDelegate, NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSEvent,
    NSEventModifierFlags, NSMenu, NSMenuItem, NSMenuItemValidation, NSModalResponseOK, NSOpenPanel,
    NSOpenSavePanelDelegate, NSPasteboardTypeFileURL, NSSavePanel, NSScreen, NSScrollView,
    NSSecureTextField, NSTextAlignment, NSTextField, NSTextFieldDelegate, NSTextView,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSNotification, NSPoint, NSRect, NSSize, NSString, NSURL,
    NSUserDefaults, ns_string,
};

use crate::{
    arguments,
    colors::Appearance,
    document::flow::{Block, FlowDoc, Format},
    document::{OpenError, Page, SaveError, Theme},
    reader::{
        margins::Mode as MarginMode,
        save::{Finished, SLOW_SAVE, Saves, reason, refusal},
        worker::{self, Background, Opened as OpenedDocument, Queue, Request, Response},
    },
    view::flow::FlowView,
};
use canvas::Canvas;
use control::{Field, cancel_later, later};
use layout::{fit, pixel_bounds, rect};
use motion::Spring;
use paper::{Message, Notice, SIDEBAR, STRIP, Sheet, TitleStrip, theme};
use reveal::{Outgoing, REVEAL};
use sidebar::Sidebar;

const FLOW_APPEND_BLOCKS: usize = 192;
const CODE_APPEND_BLOCKS: usize = 48;
const FLOW_APPEND_DELAY: Duration = Duration::from_millis(12);

thread_local! {
    static DELEGATE: RefCell<Option<Retained<App>>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct Reader {
    window: Option<Retained<NSWindow>>,
    scroll: Option<Retained<NSScrollView>>,
    canvas: Option<Retained<Canvas>>,
    root: Option<Retained<NSView>>,
    strip: Option<Retained<TitleStrip>>,
    sidebar: Option<Retained<Sidebar>>,
    opened: Option<Opened>,
    room: Opened,
    slide: Spring,
    shifted: Opened,
    outgoing: Option<Reveal>,
    flow: Option<FlowView>,
    flow_tail: Option<std::vec::IntoIter<Block>>,
    flow_tail_scheduled: bool,
    headings_shown: usize,
    flow_preview: bool,
    queue: Queue,
    saves: Saves<Leave>,
    slow_save: Option<Retained<NSAlert>>,
    path: Option<PathBuf>,
    problem: Option<Problem>,
    token: u64,
    document: u64,
    editable: Option<Result<(), SaveError>>,
    restore: Option<Restore>,
    margin_fraction: Option<f64>,
    defer_pdf_show: bool,
    discarded: bool,
}

const PAGE_DELETION: bool = true;
const MANY: usize = 10;
const STEP: f64 = 22.0;

enum Leave {
    Close,
    Quit,
    Open(PathBuf),
}

struct Reveal {
    view: Retained<Outgoing>,
    from: Appearance,
    stage: Stage,
}

#[derive(Clone, Copy)]
enum Stage {
    Waiting,
    Opening(Instant),
    Closing(Instant),
    Settling,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Opened {
    moved: f64,
    grown: f64,
}

impl Opened {
    fn part(self, slide: f64) -> (Self, f64) {
        let part = slide.clamp(0.0, SIDEBAR) / SIDEBAR;
        let moved = (self.moved * part).round();
        let shown = Self {
            moved,
            grown: moved + ((self.grown - self.moved) * part).round(),
        };
        (shown, moved + ((SIDEBAR - self.moved) * part).round())
    }
}

struct Restore {
    slot: usize,
    fraction: f64,
    opened: Option<Opened>,
    frame: NSRect,
    zoom: f64,
}

type Stamp = Option<(SystemTime, u64)>;

struct Problem {
    path: PathBuf,
    app: bool,
    failed: Stamp,
    latest: Stamp,
}

struct Parts {
    canvas: Option<Retained<Canvas>>,
    flow: Option<FlowView>,
    strip: Option<Retained<TitleStrip>>,
    sidebar: Option<Retained<Sidebar>>,
}

#[derive(Default)]
struct AppState {
    launch: RefCell<Vec<PathBuf>>,
    documents: RefCell<Vec<Retained<Document>>>,
    opened: Cell<u64>,
    settings: RefCell<Option<(Retained<NSWindow>, Retained<settings::Settings>)>>,
    about: RefCell<Option<Retained<about::About>>>,
}

struct DocumentState {
    id: u64,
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
            let paths = self.ivars().launch.take();
            if !paths.is_empty() {
                NSApplication::sharedApplication(self.mtm()).activate();
                self.open(paths, None);
            }
            if self.current().is_none() {
                self.add().ensure_empty();
            }
        }

        #[allow(non_snake_case)]
        #[unsafe(method(application:openFiles:))]
        fn application_openFiles(&self, sender: &NSApplication, filenames: &NSArray<NSString>) {
            let paths = filenames.to_vec().iter().map(|path| PathBuf::from(path.to_string())).collect();
            sender.replyToOpenOrPrint(if self.open(paths, None) {
                NSApplicationDelegateReply::Success
            } else {
                NSApplicationDelegateReply::Cancel
            });
        }

        #[allow(non_snake_case)]
        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn applicationShouldTerminateAfterLastWindowClosed(&self, _: &NSApplication) -> bool {
            self.documents().iter().all(|document| document.window().is_some())
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _: &NSApplication) -> NSApplicationTerminateReply {
            if self.may_quit() {
                NSApplicationTerminateReply::TerminateNow
            } else {
                NSApplicationTerminateReply::TerminateCancel
            }
        }
    }

    unsafe impl NSOpenSavePanelDelegate for App {
        #[unsafe(method(panel:shouldEnableURL:))]
        fn panel_enables(&self, _: &AnyObject, url: &NSURL) -> bool {
            opens(url)
        }
    }

    unsafe impl NSMenuItemValidation for App {
        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            item.action().is_none_or(|action| {
                [sel!(openDocument:), sel!(showSettings:), sel!(showAbout:)].contains(&action)
                    || self.current().is_some_and(|document| document.validate(item, action))
            })
        }
    }

    impl App {
        #[unsafe(method(openDocument:))]
        fn open_document(&self, _: Option<&NSObject>) {
            self.open(choose_files(self), None);
        }

        #[unsafe(method(showSettings:))]
        fn show_settings(&self, _: Option<&AnyObject>) { self.show_panel(false); }

        #[unsafe(method(showAbout:))]
        fn show_about(&self, _: Option<&AnyObject>) { self.show_panel(true); }

        #[unsafe(method(motionFrame:))]
        fn motion_frame(&self, link: &AnyObject) { motion::frame(link); }

        #[unsafe(method(checkMotion:))]
        fn check_motion(&self, _: Option<&AnyObject>) { motion::check(); }

        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, _: Option<&NSObject>) { self.with_current(|d| d.zoom(Some(1.25))); }

        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, _: Option<&NSObject>) { self.with_current(|d| d.zoom(Some(0.8))); }

        #[unsafe(method(resetZoom:))]
        fn reset_zoom(&self, _: Option<&NSObject>) { self.with_current(|d| d.zoom(None)); }

        #[unsafe(method(toggleSidebar:))]
        fn toggle_sidebar(&self, _: Option<&AnyObject>) { self.with_current(Document::turn_sidebar); }

        #[unsafe(method(beginFind:))]
        fn begin_find(&self, _: Option<&AnyObject>) { self.with_current(Document::show_find); }

        #[unsafe(method(findNext:))]
        fn find_next(&self, _: Option<&AnyObject>) { self.with_current(|d| d.step_find(true)); }

        #[unsafe(method(findPrevious:))]
        fn find_previous(&self, _: Option<&AnyObject>) { self.with_current(|d| d.step_find(false)); }

        #[unsafe(method(undoDeletion:))]
        fn undo_deletion(&self, _: Option<&AnyObject>) { self.with_current(Document::undo); }

        #[unsafe(method(saveDocument:))]
        fn save_document(&self, _: Option<&AnyObject>) { self.with_current(Document::save); }

        #[unsafe(method(saveDocumentAs:))]
        fn save_document_as(&self, _: Option<&AnyObject>) { self.with_current(Document::save_as); }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoDocument"]
    #[ivars = DocumentState]
    struct Document;

    unsafe impl NSObjectProtocol for Document {}

    unsafe impl NSWindowDelegate for Document {
        #[allow(non_snake_case)]
        #[unsafe(method(windowDidResize:))]
        fn windowDidResize(&self, _: &NSNotification) { self.arrange(); }

        #[allow(non_snake_case)]
        #[unsafe(method(windowDidChangeBackingProperties:))]
        fn windowDidChangeBackingProperties(&self, _: &NSNotification) { self.arrange(); }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn window_did_exit_full_screen(&self, _: &NSNotification) {
            let narrowed = self.ivars().reader.borrow().margin_fraction.is_some_and(|f| f != 1.0);
            if narrowed || self.parts().canvas.is_some_and(|canvas| canvas.margin_width_fraction() != 1.0) {
                self.layout_page_margins();
            }
        }

        #[unsafe(method(windowShouldClose:))]
        fn should_close(&self, _: &NSWindow) -> bool { self.may_leave(Leave::Close) }

        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _: &NSNotification) { with_app(|app| app.remove(self)); }

        #[unsafe(method(windowDidBecomeMain:))]
        fn became_main(&self, _: &NSNotification) { with_app(|app| app.raise(self)); }
    }

    unsafe impl NSDraggingDestination for Document {
        #[allow(non_snake_case)]
        #[unsafe(method(draggingEntered:))]
        fn draggingEntered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if dropped_files(sender).is_empty() { NSDragOperation::None } else { NSDragOperation::Copy }
        }

        #[allow(non_snake_case)]
        #[unsafe(method(performDragOperation:))]
        fn performDragOperation(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let paths = dropped_files(sender);
            let accepted = !paths.is_empty();
            with_app(|app| { app.open(paths, Some(self)); });
            accepted
        }
    }

    unsafe impl NSControlTextEditingDelegate for Document {
        #[unsafe(method(controlTextDidChange:))]
        fn find_changed(&self, notification: &NSNotification) {
            let field = notification
                .object()
                .and_then(|object| object.downcast::<NSTextField>().ok());
            if let Some(field) = field { self.find(field.stringValue().to_string()); }
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn find_editing_ended(&self, notification: &NSNotification) {
            let field = notification
                .object()
                .and_then(|object| object.downcast::<NSTextField>().ok());
            if field.is_some_and(|field| field.stringValue().length() == 0
                && field.window().is_some_and(|window| window.isKeyWindow()))
            {
                later(self, sel!(dismissEmptyFind:), 0.0);
            }
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn find_command(&self, _: &NSControl, _: &NSTextView, command: Sel) -> bool {
            if command == sel!(insertNewline:) {
                let back = NSApplication::sharedApplication(self.mtm())
                    .currentEvent()
                    .is_some_and(|event| event.modifierFlags().contains(NSEventModifierFlags::Shift));
                self.step_find(!back);
                true
            } else if command == sel!(cancelOperation:) {
                self.end_find(true);
                true
            } else {
                false
            }
        }
    }

    unsafe impl NSTextFieldDelegate for Document {}

    impl Document {
        #[unsafe(method(dismissEmptyFind:))]
        fn dismiss_empty_find(&self, _: Option<&AnyObject>) {
            let field = self.parts().strip.and_then(|strip| strip.ivars().field.borrow().clone());
            if field.is_some_and(|field| field.currentEditor().is_none()
                && field.stringValue().length() == 0
                && field.window().is_some_and(|window| window.isKeyWindow()))
            {
                self.end_find(false);
            }
        }

        #[unsafe(method(openDocument:))]
        fn open_document(&self, _: Option<&NSObject>) {
            with_app(|app| { app.open(choose_files(app), Some(self)); });
        }

        #[unsafe(method(revealDocument:))]
        fn reveal_document(&self, _: Option<&NSObject>) {
            let problem = {
                let s = self.ivars().reader.borrow();
                s.problem.as_ref().map(|problem| (problem.path.clone(), problem.app))
            };
            if let Some((path, app)) = problem {
                let url = file_url(&path);
                let workspace = NSWorkspace::sharedWorkspace();
                if !app || !workspace.openURL(&url) {
                    workspace.activateFileViewerSelectingURLs(&NSArray::from_slice(&[&*url]));
                }
            }
        }

        #[unsafe(method(toggleSidebar:))]
        fn toggle_sidebar(&self, _: Option<&AnyObject>) {
            self.turn_sidebar();
        }

        #[unsafe(method(advanceMotion:))]
        fn advance_motion(&self, seconds: f64) -> bool { self.slide(seconds) }

        #[unsafe(method(toggleTheme:))]
        fn toggle_theme(&self, _: Option<&AnyObject>) { self.switch_theme(); }

        #[unsafe(method(openReveal:))]
        fn open_reveal(&self, _: Option<&AnyObject>) { self.page_ready(); }

        #[unsafe(method(endReveal:))]
        fn end_reveal(&self, _: Option<&AnyObject>) { self.finish_reveal(); }

        #[unsafe(method(undoDeletion:))]
        fn undo_deletion(&self, _: Option<&AnyObject>) {
            self.undo();
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, _: &NSEvent) {
            if let Some(strip) = self.parts().strip { strip.show(true); }
            cancel_later(self, sel!(hideTitle:));
            later(self, sel!(hideTitle:), 1.5);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _: &NSEvent) {}

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _: &NSEvent) { self.fade_title(); }

        #[unsafe(method(hideTitle:))]
        fn hide_title(&self, _: Option<&AnyObject>) { self.fade_title(); }

        #[unsafe(method(offerToClose:))]
        fn offer_to_close_later(&self, _: Option<&AnyObject>) { self.offer_to_close(); }

        #[unsafe(method(keepWaiting:))]
        fn keep_waiting(&self, _: Option<&AnyObject>) { self.end_offer_to_close(); }

        #[unsafe(method(closeAnyway:))]
        fn close_anyway(&self, _: Option<&AnyObject>) { self.leave_slow_save(); }

        #[unsafe(method(checkProblem:))]
        fn check_problem(&self, _: Option<&AnyObject>) { self.recheck_problem(); }
    }
);

pub(crate) fn run() {
    let paths = arguments::files(std::env::args_os().skip(1));
    autoreleasepool(|_| {
        let mtm = MainThreadMarker::new().unwrap();
        let defaults = NSDictionary::from_slices(
            &[ns_string!("NSTreatUnknownArgumentsAsOpen")],
            &[ns_string!("NO") as &AnyObject],
        );
        unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&defaults) };
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        let delegate: Retained<App> = unsafe {
            objc2::msg_send![
                super(mtm.alloc::<App>().set_ivars(AppState::default())),
                init
            ]
        };
        DELEGATE.with_borrow_mut(|slot| *slot = Some(delegate.clone()));
        app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        prefs::apply_appearance(mtm);
        menus(&app, &delegate);
        delegate.ivars().launch.replace(paths);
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

fn with_document(id: u64, f: impl FnOnce(&Document)) {
    with_app(|app| {
        let document = app
            .documents()
            .into_iter()
            .find(|document| document.ivars().id == id);
        if let Some(document) = document {
            f(&document);
        }
    });
}

fn with_owner(view: &NSView, f: impl FnOnce(&Document)) {
    let Some(window) = view.window() else {
        return;
    };
    with_app(|app| {
        let document = app
            .documents()
            .into_iter()
            .find(|document| document.window().as_ref() == Some(&window));
        if let Some(document) = document {
            f(&document);
        }
    });
}

fn each_document(f: impl Fn(&Document)) {
    with_app(|app| {
        for document in app.documents() {
            f(&document);
        }
    });
}

fn choose_files(app: &App) -> Vec<PathBuf> {
    let panel = NSOpenPanel::openPanel(app.mtm());
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(true);
    unsafe { panel.setDelegate(Some(ProtocolObject::from_ref(app))) };
    let result = panel.runModal();
    unsafe { panel.setDelegate(None) };
    if result != NSModalResponseOK {
        return Vec::new();
    }
    panel
        .URLs()
        .to_vec()
        .iter()
        .filter_map(|url| url.path())
        .map(|path| PathBuf::from(path.to_string()))
        .collect()
}

fn pump(view: &NSView) {
    with_owner(view, Document::pump);
}
fn scrolled(view: &NSView) {
    with_owner(view, Document::follow);
}
fn choose_content(view: &NSView, row: usize) {
    with_owner(view, |document| {
        if let Some(sidebar) = document.parts().sidebar {
            sidebar.choose_content(row);
        }
    });
}
fn go_to(view: &NSView, slot: usize) {
    with_owner(view, |document| {
        let parts = document.parts();
        if let Some(flow) = parts.flow {
            flow.reveal(slot);
        } else if let Some(canvas) = parts.canvas {
            canvas.go_to(slot, 0.0);
        }
    });
}
fn delete_pages(view: &NSView, slots: &BTreeSet<usize>) {
    with_owner(view, |document| document.delete_pages(slots));
}
fn delete_from(view: &NSView, slot: usize) {
    with_owner(view, |document| {
        if let Some(sidebar) = document.parts().sidebar {
            sidebar.ivars().pages.delete_from(slot);
        }
    });
}
fn set_appearance(appearance: Appearance) {
    prefs::update(|prefs| prefs.appearance = appearance);
    with_app(|app| prefs::apply_appearance(app.mtm()));
}
fn set_page_margins(mode: MarginMode) {
    prefs::set_margin_mode(mode);
    each_document(|document| {
        if let Some(canvas) = document.parts().canvas
            && canvas.margin_mode(mode)
        {
            document.layout_page_margins();
            document.pump();
        }
    });
}
fn pdf_margins_changed(view: &NSView) {
    with_owner(view, |document| {
        document.layout_page_margins();
        document.pump();
    });
}
fn set_reduce_motion(reduce: bool) {
    prefs::update(|prefs| prefs.reduce_motion = reduce);
    with_app(|app| {
        if let Some((window, _)) = &*app.ivars().settings.borrow() {
            calm(window);
        }
    });
    each_document(|document| {
        if let Some(window) = document.window() {
            calm(&window);
        }
        if reduce {
            document.finish_reveal();
        }
    });
    if reduce {
        motion::settle();
    }
}
fn calm(window: &NSWindow) {
    window.setAnimationBehavior(if prefs::reduce_motion() {
        NSWindowAnimationBehavior::None
    } else {
        NSWindowAnimationBehavior::Default
    });
}
fn prefs_changed() {
    each_document(|document| {
        if let Some(flow) = document.parts().flow {
            flow.set_prefs(prefs::get());
        }
        let root = document.ivars().reader.borrow().root.clone();
        if let Some(root) = root {
            redraw(&root);
        }
    });
}
fn font_changed() {
    each_document(|document| {
        let root = document.ivars().reader.borrow().root.clone();
        if let Some(root) = root {
            refit(&root);
            redraw(&root);
        }
    });
}
fn refit(view: &NSView) {
    if let Some(control) = view.downcast_ref::<control::Control>() {
        control.refit();
    } else if let Some(field) = view.downcast_ref::<Field>() {
        field.refit();
    }
    let children = view.subviews();
    for index in 0..children.count() {
        refit(&children.objectAtIndex(index));
    }
    if let Some(sidebar) = view.downcast_ref::<Sidebar>() {
        sidebar.refit();
    }
}
fn with_settings(use_settings: impl FnOnce(&settings::Settings)) {
    with_app(|app| {
        let settings = app.ivars().settings.borrow().clone();
        if let Some((_, view)) = settings {
            use_settings(&view);
        }
    });
}
fn with_about(use_about: impl FnOnce(&about::About)) {
    with_app(|app| {
        let about = app.ivars().about.borrow().clone();
        if let Some(about) = about {
            use_about(&about);
        }
    });
}
fn show_panel(about: bool) {
    with_app(|app| app.show_panel(about));
}
fn redraw(view: &NSView) {
    view.setNeedsDisplay(true);
    let children = view.subviews();
    for index in 0..children.count() {
        redraw(&children.objectAtIndex(index));
    }
}
fn schedule_flow_tail(id: u64) {
    let queue = dispatch2::DispatchQueue::main();
    let append = move || with_document(id, Document::append_flow_tail);
    if let Ok(when) = FLOW_APPEND_DELAY.try_into()
        && queue.after(when, append).is_ok()
    {
        return;
    }
    queue.exec_async(append);
}

impl App {
    fn documents(&self) -> Vec<Retained<Document>> {
        self.ivars().documents.borrow().clone()
    }

    fn current(&self) -> Option<Retained<Document>> {
        let documents = self.documents();
        documents
            .iter()
            .rfind(|document| {
                document
                    .window()
                    .is_some_and(|window| window.isVisible() || window.isMiniaturized())
            })
            .or(documents.last())
            .cloned()
    }

    fn with_current(&self, f: impl FnOnce(&Document)) {
        if let Some(document) = self.current() {
            f(&document);
        }
    }

    fn add(&self) -> Retained<Document> {
        let id = self.ivars().opened.get();
        self.ivars().opened.set(id + 1);
        let worker = worker::start(move |response| {
            dispatch2::DispatchQueue::main()
                .exec_async(move || with_document(id, |document| document.receive(response)));
        });
        let document: Retained<Document> = unsafe {
            objc2::msg_send![
                super(self.mtm().alloc::<Document>().set_ivars(DocumentState {
                    id,
                    reader: RefCell::default(),
                    worker,
                })),
                init
            ]
        };
        self.ivars().documents.borrow_mut().push(document.clone());
        document
    }

    fn remove(&self, document: &Document) {
        document.stop();
        let removed = {
            let mut documents = self.ivars().documents.borrow_mut();
            documents
                .iter()
                .position(|known| std::ptr::eq(&**known, document))
                .map(|index| documents.remove(index))
        };
        if let Some(removed) = removed {
            let _ = Retained::autorelease_ptr(removed);
        }
    }

    fn raise(&self, document: &Document) {
        let mut documents = self.ivars().documents.borrow_mut();
        if let Some(index) = documents
            .iter()
            .position(|known| std::ptr::eq(&**known, document))
        {
            let raised = documents.remove(index);
            documents.push(raised);
        }
    }

    fn open(&self, paths: Vec<PathBuf>, into: Option<&Document>) -> bool {
        let mut paths = distinct(paths);
        if paths.is_empty() || (paths.len() > MANY && !self.confirm(paths.len())) {
            return false;
        }
        let first = paths.remove(0);
        if let Some(document) = into {
            document.request_open(first);
        } else {
            self.current()
                .unwrap_or_else(|| self.add())
                .request_open(first);
        }
        for path in paths {
            self.add().queue_open(path, None);
        }
        true
    }

    fn confirm(&self, count: usize) -> bool {
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(&NSString::from_str(&format!("Open {count} files?")));
        alert.setInformativeText(ns_string!("Each file opens in its own window."));
        alert.addButtonWithTitle(ns_string!("Open"));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        alert.runModal() == NSAlertFirstButtonReturn
    }

    fn may_quit(&self) -> bool {
        for document in self.documents().iter().rev() {
            if !document.may_leave(Leave::Quit) {
                if !document.leaving() {
                    self.keep_open();
                }
                return false;
            }
        }
        true
    }

    fn keep_open(&self) {
        for document in self.documents() {
            document.ivars().reader.borrow_mut().discarded = false;
        }
    }

    fn show_panel(&self, about: bool) {
        let mtm = self.mtm();
        let existing = self.ivars().settings.borrow().clone();
        let (window, settings) = existing.unwrap_or_else(|| {
            let made = settings::window(mtm);
            *self.ivars().settings.borrow_mut() = Some(made.clone());
            made
        });
        let shown = window.contentView();
        let show = |view: &NSView| {
            if shown.as_deref() != Some(view) {
                window.setContentView(Some(view));
                window.setInitialFirstResponder(Some(view));
            }
        };
        if about {
            settings.leave();
            let about = self
                .ivars()
                .about
                .borrow_mut()
                .get_or_insert_with(|| about::About::new(mtm))
                .clone();
            show(&about);
            about.arrive();
        } else if shown.as_deref() != Some(&**settings) {
            show(&settings);
            window.setTitle(ns_string!("Settings"));
            window.recalculateKeyViewLoop();
            settings.arrive();
        }
        calm(&window);
        window.makeKeyAndOrderFront(None);
    }
}

impl Document {
    fn window(&self) -> Option<Retained<NSWindow>> {
        self.ivars().reader.borrow().window.clone()
    }

    fn stop(&self) {
        unsafe {
            let _: () = objc2::msg_send![
                objc2::class!(NSObject),
                cancelPreviousPerformRequestsWithTarget: self
            ];
        }
    }

    fn leaving(&self) -> bool {
        self.ivars().reader.borrow().saves.after_save.is_some()
    }

    fn validate(&self, item: &NSMenuItem, action: Sel) -> bool {
        let s = self.ivars().reader.borrow();
        if action == sel!(undoDeletion:) || action == sel!(saveDocument:) {
            s.saves.edits.edited()
        } else if action == sel!(toggleSidebar:) {
            let title = if s.opened.is_some() {
                "Hide Sidebar"
            } else {
                "Show Sidebar"
            };
            item.setTitle(&NSString::from_str(title));
            s.sidebar.is_some()
        } else if [sel!(beginFind:), sel!(findNext:), sel!(findPrevious:)].contains(&action) {
            s.sidebar.is_some() || s.flow.is_some()
        } else {
            s.flow.is_none() && s.sidebar.is_some()
        }
    }

    fn turn_sidebar(&self) {
        let open = self.ivars().reader.borrow().opened.is_none();
        self.set_sidebar(open, true);
    }

    fn undo(&self) {
        let pages = {
            let mut s = self.ivars().reader.borrow_mut();
            if s.saves.busy() {
                None
            } else {
                s.saves.edits.undo()
            }
        };
        if let Some(pages) = pages {
            self.set_pages(pages, 0);
        }
    }

    fn layout_page_margins(&self) {
        let (canvas, window, scroll, inset) = {
            let s = self.ivars().reader.borrow();
            let (_, inset) = s.room.part(s.slide.at);
            (s.canvas.clone(), s.window.clone(), s.scroll.clone(), inset)
        };
        let (Some(canvas), Some(window), Some(scroll)) = (canvas, window, scroll) else {
            return;
        };
        let fraction = canvas.margin_width_fraction();
        let previous = if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            None
        } else {
            self.ivars()
                .reader
                .borrow_mut()
                .margin_fraction
                .as_mut()
                .map(|applied| std::mem::replace(applied, fraction))
        };
        if let Some(previous) = previous.filter(|&previous| previous != fraction) {
            let frame = window.frame();
            let visible = window
                .screen()
                .map_or(frame, |screen| screen.visibleFrame());
            let width = (inset + (frame.size.width - inset) * fraction / previous)
                .round()
                .max(window.contentMinSize().width)
                .min(visible.size.width);
            let shift = ((frame.size.width - width) / 2.0).trunc();
            let x = (frame.origin.x + shift).clamp(
                visible.origin.x,
                visible.origin.x + visible.size.width - width,
            );
            window.setFrame_display(rect(x, frame.origin.y, width, frame.size.height), false);
            self.arrange();
        }
        canvas.layout_margins(scroll.bounds().size);
        self.follow();
    }

    fn parts(&self) -> Parts {
        let s = self.ivars().reader.borrow();
        Parts {
            canvas: s.canvas.clone(),
            flow: s.flow.clone(),
            strip: s.strip.clone(),
            sidebar: s.sidebar.clone(),
        }
    }

    fn fade_title(&self) {
        if let Some(strip) = self.parts().strip {
            strip.show(false);
        }
    }

    fn arrange(&self) {
        let (root, scroll, inset) = {
            let s = self.ivars().reader.borrow();
            let (_, inset) = s.room.part(s.slide.at);
            (s.root.clone(), s.scroll.clone(), inset)
        };
        let (Some(root), Some(scroll)) = (root, scroll) else {
            return;
        };
        let parts = self.parts();
        let bounds = pixel_bounds(&root);
        let origin = bounds.origin;
        let size = bounds.size;
        let body = (size.height - STRIP).max(0.0);
        let before = scroll.frame().size;
        scroll.setFrame(rect(
            origin.x + inset,
            origin.y,
            (size.width - inset).max(1.0),
            body,
        ));
        if let Some(strip) = parts.strip {
            strip.setFrame(rect(origin.x, origin.y + body, size.width, STRIP));
            strip.set_inset(inset);
        }
        if let Some(sidebar) = parts.sidebar {
            let taller = sidebar.frame().size.height != body;
            sidebar.setHidden(inset == 0.0);
            sidebar.setFrame(rect(origin.x + inset - SIDEBAR, origin.y, SIDEBAR, body));
            if taller {
                sidebar.arrange();
            }
        }
        if let Some(canvas) = parts.canvas
            && scroll.frame().size != before
        {
            canvas.resize(scroll.bounds().size);
        }
        if let Some(flow) = parts.flow
            && scroll.frame().size != before
        {
            flow.resize(scroll.contentSize());
        }
        self.follow();
    }

    fn set_sidebar(&self, open: bool, animated: bool) {
        self.finish_reveal();
        let (window, sidebar, was_open, closed) = {
            let s = self.ivars().reader.borrow();
            let closed = s.slide.at == 0.0;
            (
                s.window.clone(),
                s.sidebar.clone(),
                s.opened.is_some(),
                closed,
            )
        };
        let (Some(window), Some(sidebar)) = (window, sidebar) else {
            return;
        };
        if was_open == open {
            return;
        }
        let frame = window.frame();
        let visible = window
            .screen()
            .map_or(frame, |screen| screen.visibleFrame());
        let full = window.styleMask().contains(NSWindowStyleMask::FullScreen);
        {
            let mut s = self.ivars().reader.borrow_mut();
            if open && closed {
                s.room = if full {
                    Opened::default()
                } else {
                    room_for_sidebar(frame, visible)
                };
            }
            s.opened = open.then_some(s.room);
            s.slide.goal = if open { SIDEBAR } else { 0.0 };
        }
        let minimum = if open { SIDEBAR + 220.0 } else { 220.0 };
        window.setContentMinSize(NSSize::new(minimum, 96.0));
        if open && closed {
            sidebar.setHidden(false);
            sidebar.setFrameOrigin(NSPoint::new(0.0, 0.0));
            sidebar.opened();
            self.arrange();
        }
        if animated {
            motion::start(self);
        } else {
            self.slide(f64::INFINITY);
        }
        self.pump();
    }

    fn slide(&self, seconds: f64) -> bool {
        let (window, moving, by) = {
            let mut s = self.ivars().reader.borrow_mut();
            let moving = s.slide.advance(seconds);
            let (shifted, _) = s.room.part(s.slide.at);
            let before = std::mem::replace(&mut s.shifted, shifted);
            let by = Opened {
                moved: shifted.moved - before.moved,
                grown: shifted.grown - before.grown,
            };
            (s.window.clone(), moving, by)
        };
        if let Some(window) = window
            && by != Opened::default()
            && !window.styleMask().contains(NSWindowStyleMask::FullScreen)
        {
            window.setFrame_display(widened(window.frame(), by.moved, by.grown), false);
        }
        self.arrange();
        if !moving {
            self.pump();
        }
        moving
    }

    fn follow(&self) {
        let parts = self.parts();
        if let Some(flow) = parts.flow {
            if let Some(strip) = parts.strip {
                strip.set_status(flow.find_status());
            }
            let count = flow.heading_count();
            if let Some(sidebar) = parts.sidebar {
                let changed = {
                    let mut s = self.ivars().reader.borrow_mut();
                    if s.opened.is_none() {
                        return;
                    }
                    std::mem::replace(&mut s.headings_shown, count) != count
                };
                let current = flow.current_heading();
                if changed {
                    let docx = self
                        .ivars()
                        .reader
                        .borrow()
                        .path
                        .as_deref()
                        .and_then(Format::for_path)
                        .is_some_and(|format| matches!(format, Format::Docx | Format::Code(_)));
                    sidebar.set_headings(flow.outline(), current, docx);
                } else {
                    sidebar.set_heading(current);
                }
            }
            return;
        }
        let (Some(canvas), Some(strip), Some(sidebar)) = (parts.canvas, parts.strip, parts.sidebar)
        else {
            return;
        };
        let current = canvas.current();
        let status = canvas
            .find_status()
            .unwrap_or_else(|| format!("{} of {}", current + 1, canvas.page_indices().len()));
        strip.set_status(status);
        sidebar.set_current(current);
    }

    fn enable_flow_sidebar(&self, flow: &FlowView) {
        let parts = self.parts();
        if parts.sidebar.is_some() || flow.heading_count() == 0 {
            return;
        }
        let (root, strip) = (self.ivars().reader.borrow().root.clone(), parts.strip);
        if let (Some(root), Some(strip)) = (root, strip) {
            let height = (root.bounds().size.height - STRIP).max(0.0);
            let sidebar = Sidebar::new(self.mtm(), self, Vec::new(), height, true);
            sidebar.setHidden(true);
            root.addSubview(&sidebar);
            self.ivars().reader.borrow_mut().sidebar = Some(sidebar);
            strip.enable_sidebar(self);
        }
    }

    fn delete_pages(&self, selected: &BTreeSet<usize>) {
        if !PAGE_DELETION {
            return;
        }
        let parts = self.parts();
        let Some(canvas) = parts.canvas else {
            return;
        };
        let pages = canvas.pages();
        if selected.is_empty() || self.ivars().reader.borrow().saves.busy() {
            return;
        }
        if canvas.has_unreadable() {
            self.alert(
                "Pages can’t be deleted from this file",
                "Part of it can’t be read, and saving could lose that part.",
            );
            return;
        }
        let refused = match &self.ivars().reader.borrow().editable {
            Some(result) => result.as_ref().err().map(reason),
            None => {
                NSBeep();
                return;
            }
        };
        if let Some(refused) = refused {
            self.alert("Pages can’t be deleted from this file", &refused);
            return;
        }
        let kept = self
            .ivars()
            .reader
            .borrow_mut()
            .saves
            .edits
            .delete(pages, selected);
        let Some(kept) = kept else {
            NSBeep();
            return;
        };
        self.set_pages(kept, selected.len());
    }

    fn set_pages(&self, pages: Vec<Page>, deleted: usize) {
        let parts = self.parts();
        let (Some(canvas), Some(strip), Some(sidebar)) = (parts.canvas, parts.strip, parts.sidebar)
        else {
            return;
        };
        let (window, path, edited) = {
            let s = self.ivars().reader.borrow();
            (s.window.clone(), s.path.clone(), s.saves.edits.edited())
        };
        self.ivars().reader.borrow_mut().discarded = false;
        canvas.set_pages(pages.clone());
        sidebar.set_pages(pages);
        sidebar.set_footer(deleted);
        strip.set_title(&path.as_deref().map(file_name).unwrap_or_default(), edited);
        if let Some(window) = window {
            window.setDocumentEdited(edited);
        }
        if let Some(query) = canvas.query() {
            self.find(query);
        }
        self.follow();
        self.pump();
    }

    fn save(&self) {
        let mut s = self.ivars().reader.borrow_mut();
        if !s.saves.edits.edited() || s.saves.busy() {
            return;
        }
        let (Some(path), Some(canvas)) = (s.path.clone(), s.canvas.clone()) else {
            return;
        };
        s.saves.queue(path, false, canvas.page_indices());
        drop(s);
        self.show_saving(true);
        self.pump();
    }

    fn show_saving(&self, saving: bool) {
        if let Some(strip) = self.parts().strip {
            strip.set_saving(saving);
        }
    }

    fn save_as(&self) {
        let (path, canvas) = {
            let s = self.ivars().reader.borrow();
            (s.path.clone(), s.canvas.clone().filter(|_| !s.saves.busy()))
        };
        let (Some(path), Some(canvas)) = (path, canvas) else {
            return;
        };
        let panel = NSSavePanel::savePanel(self.mtm());
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        panel.setNameFieldStringValue(&NSString::from_str(&format!("{stem} copy.pdf")));
        if let Some(folder) = path.parent() {
            panel.setDirectoryURL(Some(&file_url(folder)));
        }
        if panel.runModal() != NSModalResponseOK {
            return;
        }
        let Some(target) = panel.URL().and_then(|url| url.path()) else {
            return;
        };
        let target = PathBuf::from(target.to_string());
        if same_file(&target, &path) {
            self.save();
            return;
        }
        let staged = target.exists().then(|| {
            target.with_file_name(format!(
                ".{}.{}-{}.griffo",
                file_name(&target),
                std::process::id(),
                self.ivars().id
            ))
        });
        let written = staged.clone().unwrap_or_else(|| target.clone());
        let edited = {
            let mut s = self.ivars().reader.borrow_mut();
            s.saves.replacing = staged.map(|staged| (staged, target.clone()));
            if s.saves.edits.edited() {
                s.saves.queue(written.clone(), true, canvas.page_indices());
            } else {
                s.saves.begin_unedited_copy(target);
            }
            s.saves.edits.edited()
        };
        if edited {
            self.show_saving(true);
            self.pump();
        } else {
            let copied = std::fs::copy(&path, &written);
            self.saved(copied.map(|_| ()).map_err(SaveError::Io));
        }
    }

    fn saved(&self, result: Result<(), SaveError>) {
        self.end_offer_to_close();
        let Finished {
            path,
            leave,
            replacing,
        } = self.ivars().reader.borrow_mut().saves.finish();
        let (path, result) = match replacing {
            Some((staged, target)) => {
                let result =
                    result.and_then(|()| std::fs::rename(&staged, &target).map_err(SaveError::Io));
                if result.is_err() {
                    let _ = std::fs::remove_file(&staged);
                }
                (Some(target), result)
            }
            None => (path, result),
        };
        if let Err(error) = result {
            self.show_saving(false);
            let window = self.ivars().reader.borrow().window.clone();
            if let Some(window) = window.filter(|window| !window.isVisible()) {
                window.makeKeyAndOrderFront(None);
            }
            with_app(App::keep_open);
            self.alert("The PDF wasn’t saved", &refusal(&error));
            return;
        }
        let place = self.parts().canvas.map(|canvas| canvas.place());
        let window = {
            let mut s = self.ivars().reader.borrow_mut();
            s.saves.edits.clear();
            s.window.clone()
        };
        if matches!(leave, Some(Leave::Quit)) {
            let app = NSApplication::sharedApplication(self.mtm());
            later(&app, sel!(terminate:), 0.0);
        }
        match (leave, path) {
            (Some(Leave::Close), _) => {
                if let Some(window) = window {
                    window.close();
                }
            }
            (Some(Leave::Open(path)), _) => self.queue_open(path, None),
            (None | Some(Leave::Quit), Some(path)) => {
                if self.ivars().reader.borrow().slide.moving() {
                    self.slide(f64::INFINITY);
                }
                let mut s = self.ivars().reader.borrow_mut();
                let zoom = s
                    .scroll
                    .as_ref()
                    .map_or(1.0, |scroll| scroll.magnification());
                s.restore = place.zip(window).map(|((slot, fraction), window)| Restore {
                    slot,
                    fraction,
                    opened: s.opened,
                    frame: window.frame(),
                    zoom,
                });
                drop(s);
                self.queue_open(path, None);
            }
            (None | Some(Leave::Quit), None) => {}
        }
    }

    fn may_leave(&self, leave: Leave) -> bool {
        let (count, path, busy) = {
            let s = self.ivars().reader.borrow();
            let now = s
                .canvas
                .as_ref()
                .map_or(0, |canvas| canvas.page_indices().len());
            (s.saves.edits.deleted(now), s.path.clone(), s.saves.busy())
        };
        if busy {
            self.ivars().reader.borrow_mut().saves.after_save = Some(leave);
            self.offer_to_close();
            return false;
        }
        let quitting = matches!(leave, Leave::Quit);
        if count == 0 || (quitting && self.ivars().reader.borrow().discarded) {
            return true;
        }
        if let Some(window) = self.window().filter(|window| !window.isMainWindow()) {
            window.makeKeyAndOrderFront(None);
        }
        let alert = NSAlert::new(self.mtm());
        let name = path.as_deref().map(file_name).unwrap_or_default();
        alert.setMessageText(&NSString::from_str(&format!("Save the changes to {name}?")));
        let pages = if count == 1 {
            "1 page was".into()
        } else {
            format!("{count} pages were")
        };
        alert.setInformativeText(&NSString::from_str(&format!(
            "{pages} deleted. The change is lost if you don’t save it."
        )));
        for title in ["Save", "Cancel", "Don’t Save"] {
            alert.addButtonWithTitle(&NSString::from_str(title));
        }
        let answer = alert.runModal();
        if answer == NSAlertThirdButtonReturn {
            let mut s = self.ivars().reader.borrow_mut();
            if quitting {
                s.discarded = true;
            } else {
                s.saves.edits.clear();
            }
            return true;
        }
        if answer == NSAlertFirstButtonReturn {
            self.ivars().reader.borrow_mut().saves.after_save = Some(leave);
            self.save();
            self.offer_to_close();
        }
        false
    }

    fn offer_to_close(&self) {
        cancel_later(self, sel!(offerToClose:));
        let (wait, window, name) = {
            let s = self.ivars().reader.borrow();
            if s.slow_save.is_some()
                || !matches!(s.saves.after_save, Some(Leave::Close | Leave::Quit))
            {
                return;
            }
            let (Some(wait), Some(window)) = (s.saves.close_wait(Instant::now()), s.window.clone())
            else {
                return;
            };
            let name = s.path.as_deref().map(file_name).unwrap_or_default();
            (wait, window, name)
        };
        if !wait.is_zero() {
            later(self, sel!(offerToClose:), wait.as_secs_f64());
            return;
        }
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(&NSString::from_str(&format!(
            "Griffo is still saving {name}"
        )));
        alert.setInformativeText(&NSString::from_str(SLOW_SAVE));
        for (title, action) in [
            ("Keep Waiting", sel!(keepWaiting:)),
            ("Close Anyway", sel!(closeAnyway:)),
        ] {
            let button = alert.addButtonWithTitle(&NSString::from_str(title));
            unsafe {
                button.setTarget(Some(self));
                button.setAction(Some(action));
            }
        }
        alert.layout();
        window.makeKeyAndOrderFront(None);
        let none = std::ptr::null::<AnyObject>();
        unsafe {
            let _: () =
                objc2::msg_send![&*window, beginSheet: &*alert.window(), completionHandler: none];
        }
        self.ivars().reader.borrow_mut().slow_save = Some(alert);
    }

    fn end_offer_to_close(&self) {
        cancel_later(self, sel!(offerToClose:));
        let (alert, window) = {
            let mut s = self.ivars().reader.borrow_mut();
            (s.slow_save.take(), s.window.clone())
        };
        if let (Some(alert), Some(window)) = (alert, window) {
            window.endSheet(&alert.window());
            alert.window().orderOut(None);
        }
    }

    fn leave_slow_save(&self) {
        self.end_offer_to_close();
        let (window, quitting, abandoned) = {
            let mut s = self.ivars().reader.borrow_mut();
            let quitting = matches!(s.saves.after_save, Some(Leave::Quit));
            (s.window.clone(), quitting, s.saves.abandon())
        };
        if abandoned && quitting {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        } else if let Some(window) = window {
            if abandoned {
                window.close();
            } else {
                window.orderOut(None);
            }
        }
    }

    fn show_find(&self) {
        let parts = self.parts();
        let Some(strip) = parts
            .strip
            .filter(|_| parts.sidebar.is_some() || parts.flow.is_some())
        else {
            return;
        };
        cancel_later(self, sel!(dismissEmptyFind:));
        let existing = strip.ivars().field.borrow().clone();
        if let Some(field) = existing {
            unsafe { field.selectText(None) };
            return;
        }
        let field = Field::new(self.mtm(), "Find", rect(0.0, 0.0, 10.0, 17.0));
        field.setAlignment(NSTextAlignment::Center);
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(self))) };
        strip.set_field(Some(field.clone()));
        if let Some(window) = strip.window() {
            window.makeFirstResponder(Some(&field));
        }
        self.find(String::new());
    }

    fn find(&self, query: String) {
        let parts = self.parts();
        if let Some(flow) = parts.flow {
            flow.start_find(Some(&query));
            self.follow();
            return;
        }
        let token = {
            let mut s = self.ivars().reader.borrow_mut();
            s.token += 1;
            s.token
        };
        if let Some(canvas) = parts.canvas {
            canvas.start_find(token, Some(query));
        }
        self.follow();
        self.pump();
    }

    fn step_find(&self, forward: bool) {
        let parts = self.parts();
        if let Some(flow) = parts.flow {
            if parts
                .strip
                .is_some_and(|strip| strip.ivars().field.borrow().is_some())
            {
                flow.step_find(forward);
                self.follow();
            } else {
                self.show_find();
            }
        } else if let Some(canvas) = parts.canvas {
            if canvas.query().is_none() {
                self.show_find();
            } else {
                canvas.step_find(forward);
                self.follow();
            }
        }
    }

    fn end_find(&self, restore_focus: bool) {
        cancel_later(self, sel!(dismissEmptyFind:));
        let parts = self.parts();
        if let Some(strip) = parts.strip {
            let field = strip.ivars().field.borrow().clone();
            let Some(field) = field else { return };
            unsafe { field.setDelegate(None) };
            strip.set_field(None);
            if let Some(flow) = parts.flow {
                flow.start_find(None);
                if restore_focus && let Some(window) = flow.text().window() {
                    window.makeFirstResponder(Some(flow.text()));
                }
            } else if let Some(canvas) = parts.canvas {
                canvas.start_find(0, None);
                if restore_focus && let Some(window) = canvas.window() {
                    window.makeFirstResponder(Some(&canvas));
                }
            }
            self.follow();
        }
    }

    fn switch_theme(&self) {
        if self.turn_back() {
            return;
        }
        let Some(root) = self.ivars().reader.borrow().root.clone() else {
            return;
        };
        let next = match theme(&root) {
            Theme::Light => Appearance::Dark,
            Theme::Dark => Appearance::Light,
        };
        each_document(Document::finish_reveal);
        let from = prefs::get().appearance;
        let outgoing = Outgoing::cover(self.mtm(), &root);
        self.apply_theme(next);
        if let Some(view) = outgoing {
            self.ivars().reader.borrow_mut().outgoing = Some(Reveal {
                view,
                from,
                stage: Stage::Waiting,
            });
            let drawn = self.drawn();
            if drawn && prefs::reduce_motion() {
                self.finish_reveal();
            } else {
                later(self, sel!(openReveal:), if drawn { 0.0 } else { 0.15 });
            }
        }
        self.pump();
    }

    fn apply_theme(&self, appearance: Appearance) {
        set_appearance(appearance);
        with_settings(settings::Settings::refresh);
    }

    fn drawn(&self) -> bool {
        self.parts().canvas.is_none_or(|canvas| canvas.ready())
    }

    fn turn_back(&self) -> bool {
        let stage = {
            let s = self.ivars().reader.borrow();
            s.outgoing.as_ref().map(|reveal| reveal.stage)
        };
        let (opening, elapsed) = match stage {
            None => return false,
            Some(Stage::Waiting | Stage::Settling) => {
                self.finish_reveal();
                return false;
            }
            Some(Stage::Opening(since)) => (false, since.elapsed()),
            Some(Stage::Closing(since)) => (true, since.elapsed()),
        };
        let elapsed = REVEAL - elapsed.as_secs_f64().min(REVEAL);
        self.run_reveal(opening, elapsed);
        if let (Some(strip), Some(root)) = (
            self.parts().strip,
            self.ivars().reader.borrow().root.clone(),
        ) {
            strip.turn_switch((theme(&root) == Theme::Dark) == opening);
        }
        true
    }

    fn run_reveal(&self, opening: bool, elapsed: f64) {
        let Some(strip) = self.parts().strip else {
            return;
        };
        let now = Instant::now();
        let since = now
            .checked_sub(Duration::from_secs_f64(elapsed))
            .unwrap_or(now);
        let view = {
            let mut s = self.ivars().reader.borrow_mut();
            let Some(reveal) = &mut s.outgoing else {
                return;
            };
            reveal.stage = if opening {
                Stage::Opening(since)
            } else {
                Stage::Closing(since)
            };
            reveal.view.clone()
        };
        let centre = view.convertPoint_fromView(strip.switch_centre(), Some(&strip));
        view.run(centre, opening, elapsed);
        cancel_later(self, sel!(openReveal:));
        cancel_later(self, sel!(endReveal:));
        later(self, sel!(endReveal:), REVEAL - elapsed);
    }

    fn page_ready(&self) {
        let stage = {
            let s = self.ivars().reader.borrow();
            s.outgoing.as_ref().map(|reveal| reveal.stage)
        };
        match stage {
            Some(Stage::Waiting) if !prefs::reduce_motion() => self.run_reveal(true, 0.0),
            Some(Stage::Waiting | Stage::Settling) => self.finish_reveal(),
            _ => {}
        }
    }

    fn finish_reveal(&self) {
        let Some(reveal) = self.ivars().reader.borrow_mut().outgoing.take() else {
            return;
        };
        cancel_later(self, sel!(openReveal:));
        cancel_later(self, sel!(endReveal:));
        if matches!(reveal.stage, Stage::Closing(_)) {
            self.apply_theme(reveal.from);
            if !self.drawn() {
                self.ivars().reader.borrow_mut().outgoing = Some(Reveal {
                    stage: Stage::Settling,
                    ..reveal
                });
                later(self, sel!(endReveal:), 0.15);
                self.pump();
                return;
            }
        }
        reveal.view.removeFromSuperview();
    }

    fn reveal_ready_pdf(&self, canvas: &Canvas) {
        if !canvas.ready() {
            return;
        }
        let first_window = {
            let mut s = self.ivars().reader.borrow_mut();
            if std::mem::take(&mut s.defer_pdf_show) {
                s.window.clone()
            } else {
                None
            }
        };
        if let Some(window) = first_window {
            window.makeKeyAndOrderFront(None);
        }
        self.page_ready();
    }

    fn recheck_problem(&self) {
        let reopen = {
            let mut s = self.ivars().reader.borrow_mut();
            let Some(problem) = &mut s.problem else {
                return;
            };
            let now = stamp(&problem.path);
            let settled = now.is_some() && now == problem.latest && now != problem.failed;
            problem.latest = now;
            settled.then(|| problem.path.clone())
        };
        if let Some(path) = reopen {
            self.queue_open(path, None);
        } else {
            later(self, sel!(checkProblem:), 1.0);
        }
    }

    fn request_open(&self, path: PathBuf) {
        if self.may_leave(Leave::Open(path.clone())) {
            self.queue_open(path, None);
        }
    }

    fn queue_open(&self, path: PathBuf, password: Option<String>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        let mut s = self.ivars().reader.borrow_mut();
        if !s.queue.queue_open(path, password) {
            return;
        }
        s.flow_tail = None;
        drop(s);
        self.pump();
    }

    fn pump(&self) {
        let mut s = self.ivars().reader.borrow_mut();
        if s.queue.working {
            return;
        }
        let document = s.document;
        let request = s
            .queue
            .take_open()
            .or_else(|| s.saves.begin(document))
            .or_else(|| self.background(&mut s));
        if let Some(request) = request {
            s.queue.working = self.ivars().worker.send(request).is_ok();
        }
    }

    fn background(&self, s: &mut Reader) -> Option<Request> {
        let Some(canvas) = s.canvas.clone() else {
            s.queue.thumbnail = false;
            return None;
        };
        let document = s.document;
        s.queue.background(document, |stage| match stage {
            Background::RequiredMargins if !canvas.margins_ready() => {
                canvas.margin_request(document)
            }
            Background::Canvas if !s.slide.moving() => canvas.next(),
            Background::Thumbnail if s.opened.is_some() => s
                .sidebar
                .as_ref()
                .and_then(|sidebar| sidebar.ivars().pages.next())
                .map(Request::Render),
            Background::Margins => canvas.margin_request(document),
            Background::Find => canvas.find_request(),
            _ => None,
        })
    }

    fn receive(&self, response: Response) {
        match response {
            Response::FlowPreview(path, flow) => {
                if !self.ivars().reader.borrow().queue.pending() {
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
                    s.queue.opened();
                    let preview = std::mem::take(&mut s.flow_preview) && s.flow.is_some();
                    (preview, s.queue.pending())
                };
                if !newer {
                    match opened {
                        OpenedDocument::Pdf(pages) => self.show(Some(&path), pages, None, None),
                        OpenedDocument::Flow(flow) => {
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
                    s.queue.opened();
                    s.flow_preview = false;
                    s.queue.pending()
                };
                if !newer && matches!(error, OpenError::Password | OpenError::WrongPassword) {
                    self.ensure_empty();
                    let password = self.password(&path, &error);
                    let newer = self.ivars().reader.borrow().queue.pending();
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
                let parts = self.parts();
                let thumbnail = self.ivars().reader.borrow().queue.thumbnail;
                if let (Some(canvas), Some(sidebar)) = (parts.canvas, parts.sidebar) {
                    let pages = &sidebar.ivars().pages;
                    let drawn = match result {
                        Ok(raster) if thumbnail => {
                            pages.bitmap(key, raster);
                            true
                        }
                        Ok(raster) => canvas.bitmap(key, raster),
                        Err(_) => false,
                    };
                    if !drawn {
                        canvas.mark_unreadable(key.page);
                        pages.mark_unreadable(key.page);
                    }
                    self.reveal_ready_pdf(&canvas);
                }
            }
            Response::Text(page, glyphs) => {
                if let Some(canvas) = &self.ivars().reader.borrow().canvas {
                    canvas.text(page, glyphs);
                }
            }
            Response::Outline(document, _)
            | Response::MeasuredMargins(document, _, _)
            | Response::Editability(document, _)
            | Response::SavedCopy(document, _)
            | Response::SavedInPlace(document, _)
                if document != self.ivars().reader.borrow().document => {}
            Response::MeasuredMargins(_, page, bounds) => {
                if let Some(canvas) = self.parts().canvas {
                    if canvas.received_margins(page, bounds) {
                        self.layout_page_margins();
                    }
                    self.reveal_ready_pdf(&canvas);
                }
            }
            Response::Outline(_, entries) => {
                let parts = self.parts();
                if let (Some(canvas), Some(sidebar)) = (parts.canvas, parts.sidebar) {
                    sidebar.set_outline(entries, canvas.pages());
                }
            }
            Response::SearchPage(token, page, hits) => {
                if let Some(canvas) = self.parts().canvas {
                    canvas.found(token, page, hits);
                }
                self.follow();
            }
            Response::Editability(_, result) => {
                if let Some(sidebar) = self.parts().sidebar {
                    sidebar.ivars().pages.set_editable(result.is_ok());
                }
                self.ivars().reader.borrow_mut().editable = Some(result);
            }
            Response::SavedCopy(_, result) | Response::SavedInPlace(_, result) => {
                self.saved(result);
            }
        }
        self.ivars().reader.borrow_mut().queue.working = false;
        self.pump();
    }

    fn queue_flow_tail(&self, blocks: Vec<Block>) {
        if blocks.is_empty() {
            return;
        }
        let mut reader = self.ivars().reader.borrow_mut();
        reader.flow_tail = Some(blocks.into_iter());
        if !std::mem::replace(&mut reader.flow_tail_scheduled, true) {
            schedule_flow_tail(self.ivars().id);
        }
    }

    fn append_flow_tail(&self) {
        let (flow, blocks, more) = {
            let mut reader = self.ivars().reader.borrow_mut();
            reader.flow_tail_scheduled = false;
            let Some(mut tail) = reader.flow_tail.take() else {
                return;
            };
            let count = if reader.flow.as_ref().is_some_and(FlowView::is_code) {
                CODE_APPEND_BLOCKS
            } else {
                FLOW_APPEND_BLOCKS
            };
            let blocks = tail.by_ref().take(count).collect();
            let more = tail.len() > 0;
            reader.flow_tail = more.then_some(tail);
            reader.flow_tail_scheduled = more;
            (reader.flow.clone(), blocks, more)
        };
        if let Some(flow) = flow {
            flow.append(FlowDoc {
                blocks,
                ..FlowDoc::default()
            });
            self.enable_flow_sidebar(&flow);
            self.follow();
        }
        if more {
            schedule_flow_tail(self.ivars().id);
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
        let restore = self.ivars().reader.borrow_mut().restore.take();
        let restore = restore.filter(|_| !pages.is_empty());
        let existing = self.ivars().reader.borrow().window.clone();
        let first_window = existing.is_none();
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
                            880.0_f64.min(available.size.height * 0.94 - STRIP),
                        ),
                    )
                },
            )
        };
        let size = fullscreen_size
            .or(restore.as_ref().map(|restore| restore.frame.size))
            .unwrap_or(NSSize::new(body.width, body.height + STRIP));
        let body = NSSize::new(size.width, size.height - STRIP);
        let frame = rect(
            available.origin.x + (available.size.width - size.width) / 2.0,
            available.origin.y + (available.size.height - size.height) / 2.0,
            size.width,
            size.height,
        );
        let frame = restore.as_ref().map_or(frame, |restore| restore.frame);
        let mut frame = frame;
        if first_window {
            with_app(|app| {
                let last = app.current().and_then(|document| document.window());
                if let Some(last) =
                    last.filter(|last| !last.styleMask().contains(NSWindowStyleMask::FullScreen))
                {
                    frame = offset(frame, last.frame(), available);
                }
                app.raise(self);
            });
        }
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
            window.setAutorecalculatesKeyViewLoop(true);
            window.setContentMinSize(NSSize::new(220.0, 96.0));
            window.setDelegate(Some(ProtocolObject::from_ref(self)));
            window.registerForDraggedTypes(&NSArray::from_slice(&[unsafe {
                NSPasteboardTypeFileURL
            }]));
            window
        });
        let root = NSView::initWithFrame(mtm.alloc(), rect(0.0, 0.0, size.width, size.height));
        let scroll = control::scroll_view(mtm, rect(0.0, 0.0, body.width, body.height));
        let fixed = !pages.is_empty();
        let reading = fixed || flow.is_some();
        scroll.setHasVerticalScroller(reading);
        scroll.setHasHorizontalScroller(fixed);
        scroll.setBackgroundColor(&NSColor::windowBackgroundColor());
        scroll.setAllowsMagnification(fixed);
        scroll.setMinMagnification(0.5);
        scroll.setMaxMagnification(4.0);
        let sidebar = fixed.then(|| Sidebar::new(mtm, self, pages.clone(), body.height, false));
        if let Some(sidebar) = &sidebar {
            sidebar.setHidden(true);
            root.addSubview(sidebar);
        }
        let flow = flow.map(|doc| FlowView::new(mtm, &scroll, doc, prefs::get()));
        let canvas = flow.is_none().then(|| {
            let canvas = Canvas::new(mtm, body, pages);
            scroll.setDocumentView(Some(&canvas));
            canvas
        });
        let defer_pdf_show =
            first_window && canvas.as_ref().is_some_and(|canvas| canvas.trims_margins());
        root.addSubview(&scroll);
        let strip = TitleStrip::new(mtm, rect(0.0, body.height, size.width, STRIP), self, fixed);
        strip.setClipsToBounds(true);
        root.addSubview(&strip);
        let events = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                objc2::AnyThread::alloc(),
                rect(0.0, 0.0, 0.0, 0.0),
                NSTrackingAreaOptions::MouseMoved
                    | NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveInKeyWindow
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(self),
                None,
            )
        };
        root.addTrackingArea(&events);
        let problem = error.zip(path).map(|(error, path)| explain(path, error));
        let app = problem
            .as_ref()
            .is_some_and(|message| message.action != FINDER);
        if let Some(canvas) = canvas.as_ref().filter(|_| !reading) {
            canvas.set_notice(Notice::new(canvas, self, problem));
        }
        if let Some(path) = path.filter(|_| reading) {
            strip.set_title(&file_name(path), false);
        }
        cancel_later(self, sel!(checkProblem:));
        cancel_later(self, sel!(openReveal:));
        cancel_later(self, sel!(endReveal:));
        {
            let mut s = self.ivars().reader.borrow_mut();
            s.window = Some(window.clone());
            s.root = Some(root.clone());
            s.scroll = Some(scroll.clone());
            s.canvas = canvas.clone();
            s.flow = flow.clone();
            s.headings_shown = 0;
            s.strip = Some(strip);
            s.sidebar = sidebar;
            s.opened = None;
            s.slide = Spring::default();
            s.shifted = Opened::default();
            s.outgoing = None;
            s.path = path.map(Path::to_owned);
            s.problem = error.and(path).map(|path| Problem {
                path: path.to_owned(),
                app,
                failed: stamp(path),
                latest: stamp(path),
            });
            s.queue.outline_wanted = fixed;
            s.margin_fraction = fixed.then_some(1.0);
            s.defer_pdf_show = defer_pdf_show;
            s.queue.check_wanted = fixed;
            s.editable = None;
            s.document += 1;
            s.saves.edits.clear();
        }
        if error.is_some() {
            later(self, sel!(checkProblem:), 1.0);
        }
        window.setDocumentEdited(false);
        window.setContentMinSize(NSSize::new(220.0, 96.0));
        window.setTitle(&NSString::from_str(
            &path.map_or_else(|| "Griffo".into(), file_name),
        ));
        window.setRepresentedURL(path.map(file_url).as_deref());
        window.setContentView(Some(&root));
        if fullscreen_size.is_none() {
            window.setFrame_display(frame, false);
        }
        self.arrange();
        if let Some(canvas) = &canvas {
            canvas.resize(scroll.bounds().size);
            canvas.watch_clip(&scroll.contentView());
            if fixed {
                canvas.watch_margin_scroll(&scroll);
            }
        }
        if let Some(flow) = &flow {
            flow.resize(scroll.contentSize());
            self.enable_flow_sidebar(flow);
            flow.watch_scroll(scrolled);
        }
        calm(&window);
        if !defer_pdf_show {
            window.makeKeyAndOrderFront(None);
        }
        if let Some(canvas) = canvas {
            window.makeFirstResponder(Some(&canvas));
            if let Some(restore) = restore {
                if let Some(opened) = restore.opened {
                    {
                        let mut s = self.ivars().reader.borrow_mut();
                        s.opened = Some(opened);
                        s.room = opened;
                        s.shifted = opened;
                        s.slide = Spring::resting(SIDEBAR);
                    }
                    window.setContentMinSize(NSSize::new(SIDEBAR + 220.0, 96.0));
                    self.arrange();
                    if let Some(sidebar) = self.parts().sidebar {
                        sidebar.opened();
                    }
                }
                scroll.setMagnification(restore.zoom);
                canvas.go_to(restore.slot, restore.fraction);
            }
        }
        if let Some(flow) = flow {
            window.makeFirstResponder(Some(flow.text()));
        }
        self.follow();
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

fn dropped_files(sender: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
    let items = sender.draggingPasteboard().pasteboardItems();
    items
        .map(|items| items.to_vec())
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            let value = item.stringForType(unsafe { NSPasteboardTypeFileURL })?;
            NSURL::URLWithString(&value)
                .filter(|url| url.isFileURL())?
                .path()
                .map(|path| PathBuf::from(path.to_string()))
        })
        .collect()
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

const FINDER: &str = "Show in Finder";

fn stamp(path: &Path) -> Stamp {
    let meta = path.metadata().ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn explain(path: &Path, error: &OpenError) -> Message {
    let (detail, sheet) = error_detail(path, error);
    let app = (sheet == Sheet::Folded).then(|| other_app(path)).flatten();
    Message {
        name: file_name(path),
        detail,
        action: app.map_or_else(|| FINDER.into(), |app| format!("Open in {app}")),
        sheet,
    }
}

fn error_detail(path: &Path, error: &OpenError) -> (String, Sheet) {
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase());
    let pdf = extension.as_deref() == Some("pdf");
    let kind = match Format::for_path(path) {
        Some(Format::Docx) => "DOCX file",
        Some(Format::Rtf) => "RTF file",
        Some(Format::Markdown) => "Markdown file",
        Some(Format::Text | Format::Code(_)) => "text file",
        Some(Format::Html) => "HTML file",
        Some(Format::Epub) => "EPUB book",
        Some(Format::Odt) => "ODT file",
        None if pdf => "PDF",
        None => "file",
    };
    match error {
        OpenError::Damaged if pdf && ends_early(path) => (
            "This PDF can’t be read. The end of the file is missing, which usually means a download stopped early.".into(),
            Sheet::Torn,
        ),
        OpenError::Damaged => (format!("This {kind} can’t be read. The file is damaged."), Sheet::Torn),
        OpenError::Unsupported if pdf => {
            ("This PDF uses features Griffo can’t open.".into(), Sheet::Folded)
        }
        OpenError::Unsupported => (
            match extension.as_deref() {
                Some("key") => "Griffo can’t open Keynote files.".into(),
                Some(extension) => format!("Griffo can’t open .{extension} files."),
                None => "Griffo can’t open this kind of file.".into(),
            },
            Sheet::Folded,
        ),
        OpenError::Protected => (error.to_string(), Sheet::Folded),
        OpenError::TooLarge => {
            (format!("This {kind} is larger than Griffo can open."), Sheet::Folded)
        }
        OpenError::Io(error) if error.kind() == ErrorKind::NotFound => {
            ("This file is no longer here.".into(), Sheet::Blank)
        }
        error => (error.to_string(), Sheet::Blank),
    }
}

fn opens(url: &NSURL) -> bool {
    let Some(path) = url.path() else {
        return false;
    };
    if url.hasDirectoryPath() && !NSWorkspace::sharedWorkspace().isFilePackageAtPath(&path) {
        return true;
    }
    let path = PathBuf::from(path.to_string());
    Format::for_path(&path).is_some()
        || path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn ends_early(path: &Path) -> bool {
    let read = || {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut head = Vec::new();
        (&mut file).take(1024).read_to_end(&mut head)?;
        if !head.windows(5).any(|bytes| bytes == b"%PDF-") {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(length.saturating_sub(2048)))?;
        let mut tail = Vec::new();
        file.take(2048).read_to_end(&mut tail)?;
        std::io::Result::Ok(!tail.windows(5).any(|bytes| bytes == b"%%EOF"))
    };
    read().unwrap_or(false)
}

fn other_app(path: &Path) -> Option<String> {
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&file_url(path))?;
    let app = PathBuf::from(app.path()?.to_string());
    let own = std::env::current_exe().is_ok_and(|own| own.starts_with(&app));
    (!own).then(|| {
        app.file_stem()
            .map(|name| name.to_string_lossy().into_owned())
    })?
}

fn distinct(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.canonicalize().unwrap_or_else(|_| path.clone())))
        .collect()
}

fn offset(frame: NSRect, last: NSRect, visible: NSRect) -> NSRect {
    let (width, height) = (frame.size.width, frame.size.height);
    let mut x = last.origin.x + STEP;
    if x + width > visible.origin.x + visible.size.width {
        x = visible.origin.x;
    }
    let mut y = last.origin.y + last.size.height - STEP - height;
    if y < visible.origin.y {
        y = visible.origin.y + visible.size.height - height;
    }
    rect(x, y, width, height)
}

fn widened(frame: NSRect, moved: f64, grown: f64) -> NSRect {
    rect(
        frame.origin.x - moved,
        frame.origin.y,
        frame.size.width + grown,
        frame.size.height,
    )
}

fn room_for_sidebar(frame: NSRect, visible: NSRect) -> Opened {
    let left = (frame.origin.x - visible.origin.x).max(0.0);
    let right =
        (visible.origin.x + visible.size.width - frame.origin.x - frame.size.width).max(0.0);
    let moved = SIDEBAR.min(left);
    Opened {
        moved,
        grown: moved + (SIDEBAR - moved).min(right),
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
    add(&griffo, "About Griffo", sel!(showAbout:), "", true);
    separator(&griffo);
    add(&griffo, "Settings…", sel!(showSettings:), ",", true);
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
    if PAGE_DELETION {
        add(&file, "Save", sel!(saveDocument:), "s", true);
        add(&file, "Save As…", sel!(saveDocumentAs:), "S", true);
    }
    let edit = add_menu("Edit");
    if PAGE_DELETION {
        add(&edit, "Undo Delete Pages", sel!(undoDeletion:), "z", true);
        separator(&edit);
    }
    add(&edit, "Cut", sel!(cut:), "x", false);
    add(&edit, "Copy", sel!(copy:), "c", false);
    add(&edit, "Paste", sel!(paste:), "v", false);
    add(&edit, "Select All", sel!(selectAll:), "a", false);
    separator(&edit);
    add(&edit, "Find…", sel!(beginFind:), "f", true);
    add(&edit, "Find Next", sel!(findNext:), "g", true);
    add(&edit, "Find Previous", sel!(findPrevious:), "G", true);
    let view = add_menu("View");
    add(&view, "Show Sidebar", sel!(toggleSidebar:), "s", true)
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    separator(&view);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_stays_put_when_there_is_room_on_the_left() {
        let screen = rect(0., 0., 1600., 1000.);
        let open = room_for_sidebar(rect(400., 50., 680., 912.), screen);
        assert_eq!((open.moved, open.grown), (240., 240.));
        let open = room_for_sidebar(rect(100., 50., 680., 912.), screen);
        assert_eq!((open.moved, open.grown), (100., 240.));
        let open = room_for_sidebar(rect(100., 50., 1450., 912.), screen);
        assert_eq!((open.moved, open.grown), (100., 150.));
        let open = room_for_sidebar(screen, screen);
        assert_eq!((open.moved, open.grown), (0., 0.));
        let room = room_for_sidebar(rect(60., 50., 680., 912.), rect(0., 0., 1600., 1000.));
        let mut right = 0.0;
        for step in 0..=2400 {
            let (shown, inset) = room.part(f64::from(step) / 10.0);
            assert_eq!(shown.grown, inset);
            assert!(shown.grown - shown.moved >= right);
            right = shown.grown - shown.moved;
        }
        assert_eq!(room.part(SIDEBAR), (room, SIDEBAR));
        let frame = rect(100., 50., 680., 912.);
        assert_eq!(widened(widened(frame, 100., 240.), -100., -240.), frame);
    }

    #[test]
    fn new_windows_step_away_from_the_last_one_and_stay_on_screen() {
        let screen = rect(0., 0., 1600., 1000.);
        let first = rect(460., 44., 680., 912.);
        let mut last = first;
        let mut corners = vec![(460., 44.)];
        for _ in 0..40 {
            last = offset(first, last, screen);
            assert_eq!(last.size, first.size);
            assert!(last.origin.x >= 0. && last.origin.x + 680. <= 1600.);
            assert!(last.origin.y >= 0. && last.origin.y + 912. <= 1000.);
            assert!(!corners.contains(&(last.origin.x, last.origin.y)));
            corners.push((last.origin.x, last.origin.y));
        }
    }

    #[test]
    fn a_file_listed_twice_opens_once() {
        let folder = std::env::temp_dir();
        let missing = PathBuf::from("/missing/a.pdf");
        let paths = vec![
            folder.clone(),
            missing.clone(),
            folder.join("."),
            missing.clone(),
        ];
        assert_eq!(distinct(paths), [folder, missing]);
    }

    #[test]
    fn open_errors_name_the_file_format() {
        for (name, kind) in [
            ("sample.PDF", "PDF"),
            ("sample.DOCX", "DOCX file"),
            ("sample.rtf", "RTF file"),
            ("sample.md", "Markdown file"),
            ("sample.MARKDOWN", "Markdown file"),
            ("sample.htm", "HTML file"),
            ("sample.epub", "EPUB book"),
            ("sample.odt", "ODT file"),
            ("sample.txt", "text file"),
            ("sample.rs", "text file"),
            ("Makefile", "text file"),
            ("sample", "file"),
        ] {
            let path = std::path::Path::new(name);
            let (damaged, sheet) = super::error_detail(path, &super::OpenError::Damaged);
            assert_eq!(
                damaged,
                format!("This {kind} can’t be read. The file is damaged.")
            );
            assert!(matches!(sheet, super::Sheet::Torn));
            let (large, sheet) = super::error_detail(path, &super::OpenError::TooLarge);
            assert_eq!(
                large,
                format!("This {kind} is larger than Griffo can open.")
            );
            assert!(matches!(sheet, super::Sheet::Folded));
        }
    }

    #[test]
    fn open_panel_can_select_all_document_formats() {
        for file in [
            "document.pdf",
            "document.docx",
            "document.rtf",
            "document.txt",
            "document.markdown",
            "document.xhtml",
            "book.epub",
            "document.odt",
            "main.rs",
            "Makefile",
            "CMakeLists.txt",
        ] {
            let path = Path::new("/griffo-picker-test").join(file);
            assert!(opens(&file_url(&path)), "{file}");
        }
        assert!(!opens(&file_url(Path::new("/griffo-picker-test/file.exe"))));
    }

    #[test]
    fn only_a_real_pdf_is_described_as_cut_short() {
        for (text, detail) in [
            (
                "<html>Sign in to download</html>",
                "This PDF can’t be read. The file is damaged.",
            ),
            (
                "%PDF-1.7\n1 0 obj",
                "This PDF can’t be read. The end of the file is missing, which usually means a download stopped early.",
            ),
        ] {
            let path = std::env::temp_dir().join(format!("griffo-cut-{}.pdf", std::process::id()));
            std::fs::write(&path, text).unwrap();
            let (shown, _) = error_detail(&path, &OpenError::Damaged);
            std::fs::remove_file(path).unwrap();
            assert_eq!(shown, detail);
        }
    }
}
