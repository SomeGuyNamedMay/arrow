//! Panels plugins open: their contents, who owns them, which has the keys.
//!
//! A plugin describes a panel (WIT `panels` interface): where it goes, and
//! what it shows ([`Content`]): widgets, a buffer, or one of the host's menus.
//! The panels live here on [`Core`], since plugins change them during their
//! calls, and the window draws them ([`crate::components::panel`]). What the
//! user does in a panel comes back as a [`UiEvent`], which the session
//! delivers to the owning plugin only, the same way programs' output is.
//!
//! Menus and tree menus are panels too. `open-menu` and `open-tree-menu` are
//! shorthands for a focused bottom panel holding one, in the one "menu slot"
//! ([`Panels::open_slot`]), so a new menu replaces the last. Their content is
//! the host's own [`Menu`] and [`TreeMenu`], which filter, move and choose
//! without a plugin call per key; the session gives them the keys when their
//! panel has focus ([`Panels::menu_key`]).
//!
//! [`Core`]: super::Core

use super::{BufferId, Event, types};
use crate::components::list::{Item as ListItem, Kind as ListKind, List, ListKey};
use crate::components::keys::KeyPress;
use crate::components::menu::{self, Menu, MenuItem, MenuSpec};
use crate::components::tree_menu::{self, TreeMenu, TreeNode, TreeSpec};

pub type PanelId = u32;

/// Most panels one plugin may have open, and most widgets in one panel. A
/// plugin that sends more gets the first ones.
const MAX_PANELS_PER_PLUGIN: usize = 8;
const MAX_WIDGETS: usize = 10_000;

#[derive(Clone)]
pub struct Panel {
    pub id: PanelId,
    /// Index of the plugin that opened it.
    pub owner: usize,
    pub spec: types::PanelSpec,
    pub content: Content,
    /// Bumped whenever the content changes, so the window knows which typed
    /// input text is newer than the plugin's.
    pub revision: u64,
    /// Whether it's the menu slot, which `open-menu` and `open-tree-menu`
    /// reuse.
    slot: bool,
}

impl Panel {
    /// The buffer the panel shows, if it shows one.
    pub fn buffer(&self) -> Option<BufferId> {
        match self.content {
            Content::Buffer(id) => Some(id),
            _ => None,
        }
    }
}

/// What a panel shows.
#[derive(Clone)]
pub enum Content {
    /// Widgets a plugin described.
    Widgets(Vec<types::Widget>),
    /// A buffer's text.
    Buffer(BufferId),
    /// A menu, run by the host.
    Menu(Menu),
    /// A tree menu, run by the host.
    Tree(TreeMenu),
    /// A list driven by keys, run by the host.
    List(List),
}

impl Content {
    /// From the WIT description, kept to a size the window can draw.
    pub fn from_wit(content: types::PanelContent) -> Self {
        match content {
            types::PanelContent::Widgets(mut widgets) => {
                widgets.truncate(MAX_WIDGETS);
                Self::Widgets(widgets)
            }
            types::PanelContent::Buffer(id) => Self::Buffer(id),
            types::PanelContent::Menu(spec) => Self::menu(spec),
            types::PanelContent::Tree(spec) => Self::tree(spec),
            types::PanelContent::List(spec) => Self::list(spec),
        }
    }

    pub fn list(spec: types::ListView) -> Self {
        let items = spec
            .items
            .into_iter()
            .take(MAX_WIDGETS)
            .map(|item| ListItem {
                label: item.label,
                value: item.value,
                annotation: item.annotation,
                role: item.role,
                kind: match item.kind {
                    types::ListItemKind::Item => ListKind::Item,
                    types::ListItemKind::Header => ListKind::Header,
                    types::ListItemKind::Text => ListKind::Text,
                },
            })
            .collect();
        let actions = spec.actions.into_iter().map(|a| (a.key, a.command, a.description)).collect();
        Self::List(List::new(items, actions))
    }

    pub fn menu(spec: types::Menu) -> Self {
        let mut menu = Menu::new();
        menu.open(MenuSpec {
            prompt: spec.prompt,
            input: spec.input,
            items: spec
                .items
                .into_iter()
                .map(|item| MenuItem {
                    label: item.label,
                    value: item.value,
                    annotation: item.annotation,
                    detail: item.detail,
                })
                .collect(),
            on_select: spec.on_select,
        });
        Self::Menu(menu)
    }

    pub fn tree(spec: types::TreeMenu) -> Self {
        let mut tree = TreeMenu::new();
        tree.open(TreeSpec {
            title: spec.title,
            nodes: spec.nodes.into_iter().map(tree_node).collect(),
            on_select: spec.on_select,
            on_expand: spec.on_expand,
        });
        Self::Tree(tree)
    }
}

pub fn tree_node(node: types::TreeNode) -> TreeNode {
    TreeNode {
        label: node.label,
        value: node.value,
        annotation: node.annotation,
        detail: node.detail,
        parent: node.parent,
        branch: node.branch,
    }
}

/// What a key did in a focused menu or tree menu.
pub enum MenuKey {
    /// It wasn't a menu: the key is for the panel's other handling.
    NotAMenu,
    /// The menu took it (moving, filtering, or closing).
    Handled,
    /// An item was chosen: run this command with this value.
    Chosen(String, String),
}

/// Scrolling the window should do to a panel, asked for by keys.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scroll {
    Lines(f32),
    Top,
    Bottom,
}

/// What the user did in a panel. The window's own copy of the WIT type, since
/// iced buttons need messages it can clone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiEvent {
    pub panel: PanelId,
    pub widget: String,
    pub action: UiAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiAction {
    Clicked,
    LinkClicked(String),
    InputChanged(String),
    Submitted(String),
    Closed,
}

impl UiEvent {
    pub fn to_event(&self) -> Event {
        Event::Ui(types::UiEvent {
            panel: self.panel,
            widget: self.widget.clone(),
            action: match &self.action {
                UiAction::Clicked => types::UiAction::Clicked,
                UiAction::LinkClicked(link) => types::UiAction::LinkClicked(link.clone()),
                UiAction::InputChanged(text) => types::UiAction::InputChanged(text.clone()),
                UiAction::Submitted(text) => types::UiAction::Submitted(text.clone()),
                UiAction::Closed => types::UiAction::Closed,
            },
        })
    }
}

#[derive(Clone, Default)]
pub struct Panels {
    /// In the order they were opened, which is the order they're drawn in
    /// along each edge, and the order Ctrl-w visits them.
    open: Vec<Panel>,
    last_id: PanelId,
    /// The panel with the keys, if not the editor.
    focused: Option<PanelId>,
    /// Scrolling asked for since the window last looked.
    scrolls: Vec<(PanelId, Scroll)>,
    /// Inputs to put the cursor in, asked for since the window last looked.
    input_focus: Vec<(PanelId, String)>,
}

impl Panels {
    pub fn open(&mut self, owner: usize, mut spec: types::PanelSpec, content: Content) -> Result<PanelId, String> {
        if self.open.iter().filter(|p| p.owner == owner).count() >= MAX_PANELS_PER_PLUGIN {
            return Err(format!("a plugin can have at most {MAX_PANELS_PER_PLUGIN} panels open"));
        }
        spec.size = spec.size.clamp(10, 90);
        self.last_id = self.last_id.wrapping_add(1);
        self.open.push(Panel {
            id: self.last_id,
            owner,
            spec,
            content,
            revision: 0,
            slot: false,
        });
        Ok(self.last_id)
    }

    /// Show a menu or tree menu in the menu slot, a bottom panel, and give it
    /// the keys: what `open-menu` and `open-tree-menu` do. A menu already in
    /// the slot is replaced, whoever opened it, so there's only ever one.
    pub fn open_slot(&mut self, owner: usize, title: String, content: Content) -> PanelId {
        let id = match self.open.iter_mut().find(|p| p.slot) {
            Some(panel) => {
                panel.owner = owner;
                panel.spec.title = title;
                panel.content = content;
                panel.revision += 1;
                panel.id
            }
            None => {
                self.last_id = self.last_id.wrapping_add(1);
                let spec = types::PanelSpec {
                    title,
                    placement: types::Placement::Bottom,
                    size: 40,
                    mode: None,
                };
                self.open.push(Panel {
                    id: self.last_id,
                    owner,
                    spec,
                    content,
                    revision: 0,
                    slot: true,
                });
                self.last_id
            }
        };
        self.focused = Some(id);
        id
    }

    /// Replace a panel's content. Only its owner can.
    pub fn set_content(&mut self, owner: usize, id: PanelId, content: Content) -> bool {
        let Some(panel) = self.open.iter_mut().find(|p| p.id == id && p.owner == owner) else {
            return false;
        };
        let mut content = content;
        // A list redrawn keeps the user's place.
        if let (Content::List(new), Content::List(old)) = (&mut content, &panel.content) {
            new.keep_place(old);
        }
        panel.content = content;
        panel.revision += 1;
        true
    }

    /// Give a key to the menu or tree menu in panel `id`. A menu that closes
    /// (an item chosen, or Escape) takes its panel with it.
    pub fn menu_key(&mut self, id: PanelId, press: KeyPress) -> MenuKey {
        let Some(panel) = self.open.iter_mut().find(|p| p.id == id) else {
            return MenuKey::NotAMenu;
        };
        let (chosen, still_open) = match &mut panel.content {
            Content::Menu(menu) => {
                let chosen = match menu.handle_key(press) {
                    Some(menu::Event::Selected { command, value }) => Some((command, value)),
                    _ => None,
                };
                (chosen, menu.is_open())
            }
            Content::Tree(tree) => {
                let chosen = match tree.handle_key(press) {
                    Some(tree_menu::Event::Selected { command, value }) => Some((command, value)),
                    _ => None,
                };
                (chosen, tree.is_open())
            }
            Content::List(list) => match list.handle_key(press) {
                ListKey::Run(command, value) => (Some((command, value)), true),
                ListKey::Moved => (None, true),
                ListKey::Unhandled => return MenuKey::NotAMenu,
            },
            _ => return MenuKey::NotAMenu,
        };
        if !still_open {
            self.remove(id);
        }
        match chosen {
            Some((command, value)) => MenuKey::Chosen(command, value),
            None => MenuKey::Handled,
        }
    }

    /// Add children to `owner`'s tree menus (in answer to an expand request).
    pub fn add_tree_nodes(&mut self, owner: usize, parent: Option<String>, nodes: Vec<TreeNode>) {
        for panel in self.open.iter_mut().filter(|p| p.owner == owner) {
            if let Content::Tree(tree) = &mut panel.content {
                tree.add_nodes(parent.clone(), nodes.clone());
            }
        }
    }

    /// A branch some tree menu needs the children of, as the command to ask
    /// for them and the branch's value.
    pub fn take_expand_request(&mut self) -> Option<(String, String)> {
        self.open.iter_mut().find_map(|panel| match &mut panel.content {
            Content::Tree(tree) => tree.take_expand_request(),
            _ => None,
        })
    }

    /// The open menu, if there is one (for tests).
    #[cfg(test)]
    pub fn menu(&self) -> Option<&Menu> {
        self.open.iter().find_map(|p| match &p.content {
            Content::Menu(menu) if menu.is_open() => Some(menu),
            _ => None,
        })
    }

    /// The open tree menu, if there is one (for tests).
    #[cfg(test)]
    pub fn tree(&self) -> Option<&TreeMenu> {
        self.open.iter().find_map(|p| match &p.content {
            Content::Tree(tree) if tree.is_open() => Some(tree),
            _ => None,
        })
    }

    /// Give a panel of `owner`'s the keys, or with `None`, the editor.
    pub fn focus(&mut self, owner: usize, id: Option<PanelId>) {
        match id {
            None => self.focused = None,
            Some(id) if self.open.iter().any(|p| p.id == id && p.owner == owner) => {
                self.focused = Some(id);
            }
            Some(_) => {}
        }
    }

    /// Give a panel the keys, or with `None` the editor, whoever owns it: the
    /// user clicked it. A panel that has closed meanwhile is ignored.
    pub fn set_focus(&mut self, id: Option<PanelId>) {
        if id.is_none_or(|id| self.get(id).is_some()) {
            self.focused = id;
        }
    }

    /// Move the keys on: editor, first panel, next panel, …, editor.
    pub fn cycle_focus(&mut self) {
        let next = match self.focused {
            None => 0,
            Some(id) => self.open.iter().position(|p| p.id == id).map_or(0, |i| i + 1),
        };
        self.focused = self.open.get(next).map(|p| p.id);
    }

    pub fn unfocus(&mut self) {
        self.focused = None;
    }

    pub fn focused(&self) -> Option<&Panel> {
        self.focused.and_then(|id| self.get(id))
    }

    pub fn focused_id(&self) -> Option<PanelId> {
        self.focused
    }

    /// Close one of `owner`'s panels.
    pub fn close(&mut self, owner: usize, id: PanelId) {
        if self.owner(id) == Some(owner) {
            self.remove(id);
        }
    }

    /// Close a panel whatever its owner (the user closed it).
    pub fn remove(&mut self, id: PanelId) {
        self.open.retain(|p| p.id != id);
        if self.focused == Some(id) {
            self.focused = None;
        }
    }

    /// Close every panel a plugin opened, e.g. when it has been disabled.
    pub fn close_all_of(&mut self, owner: usize) {
        let ids: Vec<PanelId> = self.open.iter().filter(|p| p.owner == owner).map(|p| p.id).collect();
        for id in ids {
            self.remove(id);
        }
    }

    pub fn owner(&self, id: PanelId) -> Option<usize> {
        self.get(id).map(|p| p.owner)
    }

    pub fn get(&self, id: PanelId) -> Option<&Panel> {
        self.open.iter().find(|p| p.id == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Panel> {
        self.open.iter()
    }

    pub fn scroll(&mut self, id: PanelId, scroll: Scroll) {
        self.scrolls.push((id, scroll));
    }

    pub fn take_scrolls(&mut self) -> Vec<(PanelId, Scroll)> {
        std::mem::take(&mut self.scrolls)
    }

    /// Give `owner`'s panel the keys, and ask the window to put the cursor
    /// in its input `widget`. False if it isn't `owner`'s open panel.
    pub fn focus_input(&mut self, owner: usize, id: PanelId, widget: String) -> bool {
        if !self.open.iter().any(|p| p.id == id && p.owner == owner) {
            return false;
        }
        self.focused = Some(id);
        self.input_focus.push((id, widget));
        true
    }

    pub fn take_input_focus(&mut self) -> Vec<(PanelId, String)> {
        std::mem::take(&mut self.input_focus)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> types::PanelSpec {
        types::PanelSpec {
            title: "t".into(),
            placement: types::Placement::Right,
            size: 95,
            mode: None,
        }
    }

    fn empty() -> Content {
        Content::Widgets(Vec::new())
    }

    #[test]
    fn panels_belong_to_their_plugin_and_focus_cycles() {
        let mut panels = Panels::default();
        let a = panels.open(1, spec(), empty()).unwrap();
        let b = panels.open(2, spec(), empty()).unwrap();
        assert_eq!(panels.get(a).unwrap().spec.size, 90, "sizes are clamped");

        assert!(!panels.set_content(2, a, empty()), "only the owner can change it");
        assert!(panels.set_content(1, a, empty()));
        assert_eq!(panels.get(a).unwrap().revision, 1);

        // editor → a → b → editor
        panels.cycle_focus();
        assert_eq!(panels.focused_id(), Some(a));
        panels.cycle_focus();
        assert_eq!(panels.focused_id(), Some(b));
        panels.cycle_focus();
        assert_eq!(panels.focused_id(), None);

        panels.focus(1, Some(b));
        assert_eq!(panels.focused_id(), None, "a plugin can only focus its own panels");
        panels.focus(2, Some(b));
        panels.close(1, b);
        assert!(panels.get(b).is_some(), "nor close others'");
        panels.close_all_of(2);
        assert!(panels.get(b).is_none());
        assert_eq!(panels.focused_id(), None, "closing the focused panel gives the keys back");
    }
}
