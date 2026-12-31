use std::{
    cell::RefCell,
    sync::{Arc, Mutex},
};

use windows::{
    Win32::{
        Foundation::{E_NOTIMPL, E_OUTOFMEMORY, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        System::{
            Com::SAFEARRAY,
            Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement},
            Variant::{VARIANT, VT_I4},
        },
        UI::{
            Accessibility::*,
            WindowsAndMessaging::{GetWindowRect, PostMessageW},
        },
    },
    core::{HRESULT, IUnknown, Interface, Result},
};
use windows_core::implement;

use super::{Grid, Sheet, State, find, menu, opening, settings, sidebar};

pub(super) const FOCUS: u32 = super::WM_APP + 3;
pub(super) const INVOKE: u32 = super::WM_APP + 4;

const ROOT: i32 = 0;
pub(super) const FILE: i32 = 1;
pub(super) const SIDEBAR: i32 = 2;
pub(super) const THEME: i32 = 3;
pub(super) const FIND: i32 = 4;
pub(super) const OPEN: i32 = 5;
pub(super) const EXPLAIN: i32 = 6;
pub(super) const DOCUMENT: i32 = 7;
pub(super) const MINIMIZE: i32 = 8;
pub(super) const MAXIMIZE: i32 = 9;
pub(super) const CLOSE: i32 = 10;
pub(super) const PAGES: i32 = 11;
pub(super) const CONTENTS: i32 = 12;
pub(super) const UNDO: i32 = 13;
pub(super) const MENU_BASE: i32 = 20;
pub(super) const ZOOM_BASE: i32 = 30;
const PAGE_BASE: i32 = 100;
const DELETE_BASE: i32 = 500_000;
const OUTLINE_BASE: i32 = 1_000_000;
const PANEL_BASE: i32 = 2_000_000;

pub(super) fn sidebar_hit(id: i32, state: &State) -> Option<sidebar::Hit> {
    match id {
        PAGES => Some(sidebar::Hit::Tab(sidebar::Tab::Pages)),
        CONTENTS if state.sidebar.has_outline() => Some(sidebar::Hit::Tab(sidebar::Tab::Contents)),
        UNDO if state.sidebar.footer.goal > 0.0 => Some(sidebar::Hit::Undo),
        PAGE_BASE..DELETE_BASE if state.sidebar.tab == Some(sidebar::Tab::Pages) => {
            let slot = (id - PAGE_BASE) as usize;
            (slot < state.pdf_count()).then_some(sidebar::Hit::Page(slot))
        }
        OUTLINE_BASE..PANEL_BASE if state.sidebar.tab == Some(sidebar::Tab::Contents) => state
            .sidebar
            .rows
            .iter()
            .position(|row| row.entry == (id - OUTLINE_BASE) as usize && row.slot.is_some())
            .map(sidebar::Hit::Outline),
        _ => None,
    }
}

pub(super) fn delete_slot(id: i32) -> Option<usize> {
    (DELETE_BASE..OUTLINE_BASE)
        .contains(&id)
        .then_some((id - DELETE_BASE) as usize)
}

struct Node {
    id: i32,
    name: String,
    kind: UIA_CONTROLTYPE_ID,
    bounds: UiaRect,
    focusable: bool,
    invoke: bool,
    enabled: bool,
}

#[derive(Default)]
struct Snapshot {
    nodes: Vec<Node>,
    focus: i32,
}

type Tree = Arc<Mutex<Snapshot>>;

#[derive(Default)]
pub(super) struct Access {
    pub focus: i32,
    tree: Option<Tree>,
}

impl Access {
    pub fn refresh(&self, hwnd: HWND, state: &State, focus: i32) -> Option<Provider> {
        let tree = self.tree.as_ref()?;
        let mut snapshot = snapshot(hwnd, state);
        snapshot.focus = if state.active && snapshot.nodes.iter().any(|node| node.id == focus) {
            focus
        } else {
            ROOT
        };
        let mut current = tree.lock().ok()?;
        let changed = snapshot.focus != current.focus;
        let focus = snapshot.focus;
        *current = snapshot;
        changed.then(|| Provider {
            hwnd: hwnd.0 as usize,
            tree: tree.clone(),
            id: focus,
        })
    }

    pub fn close(&self) {
        if let Some(tree) = &self.tree
            && let Ok(mut tree) = tree.lock()
        {
            tree.nodes.clear();
        }
    }
}

pub(super) fn answer(
    hwnd: HWND,
    wp: WPARAM,
    lp: LPARAM,
    state: &RefCell<State>,
) -> Option<LRESULT> {
    if lp.0 as i32 != UiaRootObjectId {
        return None;
    }
    let tree = {
        let mut state = state.try_borrow_mut().ok()?;
        state.access.tree.get_or_insert_with(Tree::default).clone()
    };
    {
        let state = state.try_borrow().ok()?;
        state.access.refresh(hwnd, &state, focused(hwnd, &state));
    }
    let provider: IRawElementProviderSimple = Provider {
        hwnd: hwnd.0 as usize,
        tree,
        id: ROOT,
    }
    .into();
    Some(unsafe { UiaReturnRawElementProvider(hwnd, wp, lp, &provider) })
}

fn focused(hwnd: HWND, state: &State) -> i32 {
    if let Sheet::Panel(panel) = &state.sheet {
        panel
            .focus
            .and_then(|control| {
                panel_nodes(state, Grid::read(hwnd))
                    .into_iter()
                    .find(|node| node.control == control)
                    .map(|node| node.id)
            })
            .unwrap_or(ROOT)
    } else if let Some(menu) = &state.menu {
        menu.selected.map_or(ROOT, |row| MENU_BASE + row as i32)
    } else if state.find.as_ref().is_some_and(|bar| bar.focused) {
        FIND
    } else {
        state.access.focus
    }
}

pub(super) fn refresh(hwnd: HWND, state: &RefCell<State>) {
    let notification = state
        .try_borrow()
        .ok()
        .and_then(|state| state.access.refresh(hwnd, &state, focused(hwnd, &state)));
    if let Some(provider) = notification {
        let provider: IRawElementProviderSimple = provider.into();
        unsafe {
            let _ = UiaRaiseAutomationEvent(&provider, UIA_AutomationFocusChangedEventId);
        }
    }
}

fn snapshot(hwnd: HWND, state: &State) -> Snapshot {
    let grid = Grid::read(hwnd);
    let width = grid.dip(grid.width);
    let height = grid.dip(grid.height);
    let mut origin = POINT::default();
    let mut frame = RECT::default();
    unsafe {
        let _ = ClientToScreen(hwnd, &mut origin);
        let _ = GetWindowRect(hwnd, &mut frame);
    }
    let mut nodes = vec![Node {
        id: ROOT,
        name: if state.owner.is_some() {
            "Griffo Settings".into()
        } else {
            "Griffo".into()
        },
        kind: UIA_WindowControlTypeId,
        bounds: UiaRect {
            left: f64::from(frame.left),
            top: f64::from(frame.top),
            width: f64::from(frame.right - frame.left),
            height: f64::from(frame.bottom - frame.top),
        },
        focusable: true,
        invoke: false,
        enabled: true,
    }];
    let mut add =
        |id, name: &str, kind, (x, y, right, bottom): (f32, f32, f32, f32), focusable, invoke| {
            if right > x && bottom > y {
                nodes.push(Node {
                    id,
                    name: name.into(),
                    kind,
                    bounds: UiaRect {
                        left: f64::from(origin.x + grid.px(x)),
                        top: f64::from(origin.y + grid.px(y)),
                        width: f64::from(grid.px(right) - grid.px(x)),
                        height: f64::from(grid.px(bottom) - grid.px(y)),
                    },
                    focusable,
                    invoke,
                    enabled: focusable || kind != UIA_MenuItemControlTypeId,
                });
            }
        };
    let button = UIA_ButtonControlTypeId;
    if state.owner.is_none() {
        let document = matches!(&state.sheet, Sheet::Pdf(_) | Sheet::Flow(..));
        let center = state.center();
        let title_left = state.title_left(grid);
        let field = find::field(grid, state.sidebar.width(grid));
        if state.sheet.has_sidebar() {
            add(
                SIDEBAR,
                "Toggle sidebar",
                button,
                (16.0, 4.0, 40.0, 28.0),
                true,
                true,
            );
        }
        add(
            THEME,
            "Switch appearance",
            button,
            (center - 12.0, 4.0, center + 12.0, 28.0),
            true,
            true,
        );
        if state.find.is_some() {
            add(
                FIND,
                "Find",
                UIA_EditControlTypeId,
                (field.0, 6.0, field.1, 26.0),
                true,
                false,
            );
        } else {
            let label = if state.name.is_empty() {
                "File menu".into()
            } else {
                let edited = if state.unsaved() { ", edited" } else { "" };
                format!("{}{edited}, file menu", state.name)
            };
            add(
                FILE,
                &label,
                button,
                (
                    title_left,
                    4.0,
                    super::paint::title_right(grid, document),
                    28.0,
                ),
                true,
                true,
            );
        }
        match &state.sheet {
            Sheet::Empty => add(
                OPEN,
                "Open a document",
                UIA_HyperlinkControlTypeId,
                (56.0, 88.0, 169.0, 108.0),
                true,
                true,
            ),
            Sheet::Unreadable(failure) => {
                add(
                    DOCUMENT,
                    &failure.detail,
                    UIA_TextControlTypeId,
                    (56.0, 108.0, width - 56.0, 148.0),
                    false,
                    false,
                );
                if let Some(action) = &failure.action {
                    add(
                        EXPLAIN,
                        &action.label(),
                        UIA_HyperlinkControlTypeId,
                        (56.0, 140.0, width - 56.0, 180.0),
                        true,
                        true,
                    );
                }
            }
            Sheet::Pdf(_) | Sheet::Flow(..) => {
                let sidebar = state.sidebar.width(grid);
                if sidebar >= 144.0 && matches!(&state.sheet, Sheet::Pdf(_)) {
                    add(
                        PAGES,
                        "Pages",
                        UIA_TabItemControlTypeId,
                        (20.0, 40.0, 64.0, 64.0),
                        true,
                        true,
                    );
                    if state.sidebar.has_outline() {
                        add(
                            CONTENTS,
                            "Contents",
                            UIA_TabItemControlTypeId,
                            (74.0, 40.0, 139.0, 64.0),
                            true,
                            true,
                        );
                    }
                }
                let footer = state.sidebar.footer_height();
                if footer >= 64.0 {
                    let top = height - footer;
                    add(
                        UNDO,
                        &format!("Undo, {}", deleted_label(state.sidebar.deleted)),
                        button,
                        (12.0, top + 30.0, 64.0_f32.min(sidebar), top + 58.0),
                        true,
                        true,
                    );
                }
                let list_bottom = height - footer;
                match (&state.sheet, state.sidebar.tab) {
                    (Sheet::Pdf(pdf), Some(sidebar::Tab::Pages)) => {
                        for slot in state.sidebar.visible(grid, pdf.layout.len()) {
                            let (l, t, r, b) =
                                state
                                    .sidebar
                                    .thumb_bounds(grid, slot, pdf.layout.page(slot));
                            let name = if state.sidebar.pages.current == slot {
                                format!("Page {}, current page", slot + 1)
                            } else {
                                format!("Page {}", slot + 1)
                            };
                            add(
                                PAGE_BASE + slot as i32,
                                &name,
                                UIA_ListItemControlTypeId,
                                (l.max(0.0), t.max(64.0), r.min(sidebar), b.min(list_bottom)),
                                true,
                                true,
                            );
                            if let Some(label) = state.sidebar.delete_label(slot, pdf.layout.len())
                            {
                                let (x, y) = state.icon_center(grid, slot, pdf.layout.page(slot));
                                add(
                                    DELETE_BASE + slot as i32,
                                    &format!("{label}, page {}", slot + 1),
                                    button,
                                    (
                                        x - 12.0,
                                        (y - 12.0).max(64.0),
                                        (x + 12.0).min(sidebar),
                                        (y + 12.0).min(list_bottom),
                                    ),
                                    false,
                                    true,
                                );
                            }
                        }
                    }
                    (_, Some(sidebar::Tab::Contents)) => {
                        let top =
                            sidebar::Sidebar::contents_top(matches!(&state.sheet, Sheet::Pdf(_)));
                        for row in &state.sidebar.rows {
                            let y = top + row.y - state.sidebar.outline_scroll;
                            if y + row.height <= top || y >= list_bottom {
                                continue;
                            }
                            let name = row.number.as_ref().map_or_else(
                                || row.label.clone(),
                                |n| format!("{n} {}", row.label),
                            );
                            add(
                                OUTLINE_BASE + row.entry as i32,
                                &name,
                                UIA_TreeItemControlTypeId,
                                (
                                    row.x,
                                    y.max(top),
                                    sidebar,
                                    (y + row.height).min(list_bottom),
                                ),
                                row.slot.is_some(),
                                row.slot.is_some(),
                            );
                        }
                    }
                    _ => {}
                }
                add(
                    DOCUMENT,
                    &state.name,
                    UIA_DocumentControlTypeId,
                    (sidebar, 32.0, width, height),
                    true,
                    false,
                );
            }
            _ => {}
        }
        add(
            MINIMIZE,
            "Minimize",
            button,
            (width - 138.0, 0.0, width - 92.0, 32.0),
            true,
            true,
        );
        let restore = unsafe { super::IsZoomed(hwnd).as_bool() };
        add(
            MAXIMIZE,
            if restore { "Restore" } else { "Maximize" },
            button,
            (width - 92.0, 0.0, width - 46.0, 32.0),
            true,
            true,
        );
        if let Some(menu) = &state.menu {
            let (x, y) = menu.origin(grid, title_left);
            let left = x + menu::INSET;
            let commands = state.commands();
            for (index, (label, shortcut, top)) in menu.rows().into_iter().enumerate() {
                let on = menu.on(index, &commands);
                let name = if index == menu::ZOOM
                    && let Sheet::Pdf(pdf) = &state.sheet
                {
                    format!("{label}, {:.0}%", pdf.zoom() * 100.0)
                } else if shortcut.is_empty() {
                    label.into()
                } else {
                    format!("{label} {shortcut}")
                };
                let right = x + menu.size().0 - menu::INSET;
                add(
                    MENU_BASE + index as i32,
                    &name,
                    UIA_MenuItemControlTypeId,
                    (left, y + top, right, y + top + menu::ROW),
                    on,
                    on && index != menu::ZOOM,
                );
                if index == menu::ZOOM {
                    for (index, (label, _, start, end)) in menu::ZOOMS.into_iter().enumerate() {
                        add(
                            ZOOM_BASE + index as i32,
                            label,
                            button,
                            (left + start, y + top, left + end, y + top + menu::ROW),
                            on,
                            on,
                        );
                    }
                }
            }
        }
    } else {
        for node in panel_nodes(state, grid) {
            add(node.id, &node.name, node.kind, node.rect, true, true);
        }
    }
    add(
        CLOSE,
        "Close",
        button,
        (width - 46.0, 0.0, width, 32.0),
        true,
        true,
    );
    Snapshot { nodes, focus: ROOT }
}

pub(super) fn deleted_label(count: usize) -> String {
    if count == 1 {
        "1 page deleted".into()
    } else {
        format!("{count} pages deleted")
    }
}

struct PanelNode {
    id: i32,
    control: settings::Control,
    name: String,
    kind: UIA_CONTROLTYPE_ID,
    rect: (f32, f32, f32, f32),
}

fn panel_nodes(state: &State, grid: Grid) -> Vec<PanelNode> {
    use crate::colors::Choice;
    use settings::{ColorRow, Control, Page};
    let Sheet::Panel(panel) = &state.sheet else {
        return Vec::new();
    };
    let mut nodes = Vec::new();
    let mut add = |index, control, name: String, kind, rect| {
        nodes.push(PanelNode {
            id: PANEL_BASE + index,
            control,
            name,
            kind,
            rect,
        });
    };
    let button = UIA_ButtonControlTypeId;
    let link = UIA_HyperlinkControlTypeId;
    let height = grid.dip(grid.height);
    add(
        0,
        Control::Corner,
        panel.corner().into(),
        link,
        (324.0, 6.0, 444.0, 26.0),
    );
    match panel.page {
        Page::Settings => {
            for (index, word) in state.painter.choice_words(panel).into_iter().enumerate() {
                let category = match word.control {
                    Control::Appearance(_) => "Appearance",
                    Control::Motion(_) => "Reduce motion",
                    _ => "PDF margins",
                };
                let selected = if word.selected { ", selected" } else { "" };
                add(
                    1 + index as i32,
                    word.control,
                    format!("{category}: {}{selected}", word.label),
                    button,
                    (word.left, word.top, word.right, word.top + 20.0),
                );
            }
            for (index, row) in [ColorRow::Accent, ColorRow::Select].into_iter().enumerate() {
                let category = if row == ColorRow::Accent {
                    "Accent"
                } else {
                    "Selection"
                };
                let y = panel.color_top(row);
                let base = 20 + index as i32 * 10;
                for preset in 0..6 {
                    let x = 160.0 + 32.0 * preset as f32;
                    let (light, dark) = row.presets()[preset];
                    let selected =
                        if row.pick(&panel.values.colors).choice == Choice::Preset(preset) {
                            ", selected"
                        } else {
                            ""
                        };
                    add(
                        base + preset as i32,
                        Control::Color(row, Choice::Preset(preset)),
                        format!(
                            "{category} preset {}, {}{selected}",
                            preset + 1,
                            if state.theme == super::Theme::Light {
                                light
                            } else {
                                dark
                            }
                        ),
                        button,
                        (x - 12.0, y, x + 12.0, y + 24.0),
                    );
                }
                add(
                    base + 6,
                    Control::Color(row, Choice::Custom),
                    format!("{category} custom color"),
                    button,
                    (352.0, y, 376.0, y + 24.0),
                );
                add(
                    base + 7,
                    Control::Hex(row),
                    format!("{category} hex color"),
                    UIA_EditControlTypeId,
                    (392.0, y, 468.0, y + 24.0),
                );
            }
            let y = panel.font_top();
            add(
                40,
                Control::FontField,
                "Font family".into(),
                button,
                (152.0, y, 468.0, y + 24.0),
            );
            if let Some(menu) = &panel.font_menu {
                for (index, name) in menu.visible.iter().enumerate() {
                    let top = settings::FONT_TOP + index as f32 * settings::FONT_ROW - menu.scroll;
                    let bottom = top + settings::FONT_ROW;
                    if bottom > settings::FONT_TOP && top < height - 8.0 {
                        add(
                            1_000 + index as i32,
                            Control::FontItem(index),
                            name.clone(),
                            UIA_ListItemControlTypeId,
                            (
                                144.0,
                                top.max(settings::FONT_TOP),
                                476.0,
                                bottom.min(height - 8.0),
                            ),
                        );
                    }
                }
            }
        }
        Page::About => {
            add(
                100,
                Control::GitHub,
                "View on GitHub".into(),
                link,
                (152.0, 178.0, 264.0, 198.0),
            );
            add(
                101,
                Control::Problems,
                "Report a problem".into(),
                link,
                (152.0, 218.0, 274.0, 238.0),
            );
            add(
                102,
                Control::Notices,
                "Open source licenses".into(),
                link,
                (152.0, 258.0, 360.0, 278.0),
            );
        }
        Page::Licenses => {
            for (index, notice) in panel.notices.iter().enumerate() {
                let top = panel.row_top(index);
                if top + 28.0 > 32.0 && top < height {
                    add(
                        20_000 + index as i32,
                        Control::Notice(index),
                        format!("{}, {}", notice.name, notice.license),
                        button,
                        (16.0, top.max(32.0), 476.0, (top + 28.0).min(height)),
                    );
                }
            }
        }
    }
    nodes
}

pub(super) fn panel_control(hwnd: HWND, state: &State, id: i32) -> Option<settings::Control> {
    if id < PANEL_BASE {
        return None;
    }
    panel_nodes(state, Grid::read(hwnd))
        .into_iter()
        .find(|node| node.id == id)
        .map(|node| node.control)
}

pub(super) fn tab(hwnd: HWND, state: &State, backwards: bool) -> i32 {
    let snapshot = snapshot(hwnd, state);
    let ids: Vec<_> = snapshot
        .nodes
        .iter()
        .filter(|node| node.id != ROOT && node.focusable)
        .map(|node| node.id)
        .collect();
    let focus = if state.find.as_ref().is_some_and(|bar| bar.focused) {
        FIND
    } else {
        state.access.focus
    };
    let current = ids.iter().position(|id| *id == focus);
    if backwards {
        ids[current.unwrap_or(0).checked_sub(1).unwrap_or(ids.len() - 1)]
    } else {
        ids[current.map_or(0, |at| (at + 1) % ids.len())]
    }
}

pub(super) fn focus_rect(hwnd: HWND, state: &State, grid: Grid) -> Option<[f32; 4]> {
    let id = state.access.focus;
    if [ROOT, DOCUMENT, FIND].contains(&id) || !state.active || state.menu.is_some() {
        return None;
    }
    let snapshot = snapshot(hwnd, state);
    let rect = snapshot.nodes.iter().find(|node| node.id == id)?.bounds;
    let mut origin = POINT::default();
    unsafe {
        let _ = ClientToScreen(hwnd, &mut origin);
    }
    let left = grid.dip(rect.left as i32 - origin.x);
    let top = grid.dip(rect.top as i32 - origin.y);
    Some([
        left,
        top,
        left + grid.dip(rect.width as i32),
        top + grid.dip(rect.height as i32),
    ])
}

pub(super) fn reveal(
    hwnd: HWND,
    path: Option<std::path::PathBuf>,
    action: Option<opening::Action>,
) {
    if let (Some(path), Some(action)) = (path, action) {
        action.run(hwnd, &path);
    }
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot,
    IInvokeProvider
)]
pub(super) struct Provider {
    hwnd: usize,
    tree: Tree,
    id: i32,
}

impl Provider {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    fn with<R>(&self, f: impl FnOnce(&Snapshot, usize) -> Result<R>) -> Result<R> {
        let unavailable = || HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32);
        let tree = self.tree.lock().map_err(|_| unavailable())?;
        let index = tree
            .nodes
            .iter()
            .position(|node| node.id == self.id)
            .ok_or_else(unavailable)?;
        f(&tree, index)
    }

    fn node(&self, id: i32) -> Self {
        Self {
            id,
            hwnd: self.hwnd,
            tree: self.tree.clone(),
        }
    }

    fn message(&self, event: u32) -> Result<()> {
        self.with(|_, _| Ok(()))?;
        unsafe {
            PostMessageW(
                Some(self.hwnd()),
                event,
                WPARAM(self.id as usize),
                LPARAM(0),
            )
        }
    }
}

impl IRawElementProviderSimple_Impl for Provider_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, id: UIA_PATTERN_ID) -> Result<IUnknown> {
        self.with(|tree, index| {
            if id == UIA_InvokePatternId && tree.nodes[index].invoke {
                let provider: IInvokeProvider = self.node(self.id).into();
                provider.cast()
            } else {
                Err(E_NOTIMPL.into())
            }
        })
    }

    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        self.with(|tree, index| {
            let node = &tree.nodes[index];
            Ok(match id {
                UIA_NamePropertyId => node.name.as_str().into(),
                UIA_ControlTypePropertyId => node.kind.0.into(),
                UIA_IsKeyboardFocusablePropertyId => node.focusable.into(),
                UIA_HasKeyboardFocusPropertyId => (tree.focus == node.id).into(),
                UIA_IsEnabledPropertyId => node.enabled.into(),
                UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => true.into(),
                _ => VARIANT::default(),
            })
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        if self.id == ROOT {
            unsafe { UiaHostProviderFromHwnd(self.hwnd()) }
        } else {
            Err(E_NOTIMPL.into())
        }
    }
}

impl IRawElementProviderFragment_Impl for Provider_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        self.with(|tree, index| {
            let target = match direction {
                NavigateDirection_Parent if self.id != ROOT => tree.nodes.first(),
                NavigateDirection_FirstChild if self.id == ROOT => tree.nodes.get(1),
                NavigateDirection_LastChild if self.id == ROOT && tree.nodes.len() > 1 => {
                    tree.nodes.last()
                }
                NavigateDirection_PreviousSibling if index > 1 => tree.nodes.get(index - 1),
                NavigateDirection_NextSibling if index > 0 => tree.nodes.get(index + 1),
                _ => None,
            };
            target
                .map(|node| self.node(node.id).into())
                .ok_or_else(|| E_NOTIMPL.into())
        })
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        if self.id == ROOT {
            return Ok(std::ptr::null_mut());
        }
        unsafe {
            let array = SafeArrayCreateVector(VT_I4, 0, 2);
            if array.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            for (index, value) in [UiaAppendRuntimeId as i32, self.id].into_iter().enumerate() {
                if let Err(error) =
                    SafeArrayPutElement(array, &(index as i32), std::ptr::from_ref(&value).cast())
                {
                    let _ = SafeArrayDestroy(array);
                    return Err(error);
                }
            }
            Ok(array)
        }
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        self.with(|tree, index| Ok(tree.nodes[index].bounds))
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        self.message(FOCUS)
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(self.node(ROOT).into())
    }
}

impl IRawElementProviderFragmentRoot_Impl for Provider_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        self.with(|tree, _| {
            let node = tree.nodes.iter().rev().find(|node| {
                let r = node.bounds;
                (r.left..r.left + r.width).contains(&x) && (r.top..r.top + r.height).contains(&y)
            });
            node.map(|node| self.node(node.id).into())
                .ok_or_else(|| E_NOTIMPL.into())
        })
    }

    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        self.with(|tree, _| Ok(self.node(tree.focus).into()))
    }
}

impl IInvokeProvider_Impl for Provider_Impl {
    fn Invoke(&self) -> Result<()> {
        self.message(INVOKE)
    }
}

#[cfg(test)]
pub(super) fn assert_provider(hwnd: HWND, state: &RefCell<State>) {
    use windows::Win32::System::Variant::{VT_BSTR, VT_I4};
    let tree = Arc::new(Mutex::new(snapshot(hwnd, &state.borrow())));
    let root: IRawElementProviderFragment = Provider {
        hwnd: hwnd.0 as usize,
        tree,
        id: ROOT,
    }
    .into();
    let first = unsafe { root.Navigate(NavigateDirection_FirstChild).unwrap() };
    let control: IRawElementProviderSimple = first.cast().unwrap();
    assert_eq!(
        unsafe { control.GetPropertyValue(UIA_NamePropertyId).unwrap() }.vt(),
        VT_BSTR
    );
    assert_eq!(
        unsafe { control.GetPropertyValue(UIA_ControlTypePropertyId).unwrap() }.vt(),
        VT_I4
    );
    let bounds = unsafe { first.BoundingRectangle().unwrap() };
    assert!(bounds.width > 0.0 && bounds.height > 0.0);
    let action = unsafe { control.GetPatternProvider(UIA_InvokePatternId).unwrap() };
    assert!(action.cast::<IInvokeProvider>().is_ok());
    assert!(unsafe { first.Navigate(NavigateDirection_Parent) }.is_ok());
}
