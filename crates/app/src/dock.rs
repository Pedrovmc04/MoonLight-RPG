//! Destinos da mesa e divisões do centro. O desenho fica em `room.rs`.

use moonlight_core::{docs::DocId, sheet::SheetId};
use serde::{Deserialize, Serialize};

pub const MAX_PANES: usize = 4;
const MAX_TABS: usize = 60;

/// Guardada entre sessões. Só números sorteados: nenhum título vai para o disco.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tab {
    Scene,
    Party,
    Players,
    Settings,
    Doc(DocId),
    /// Identificadores da sessão. Nenhum caminho local vai para as preferências.
    Image(u32),
    Pdf(u32),
    Sheet(SheetId),
    Files,
    Chat,
    Combat,
    Encounters,
    Library,
    Tokens,
    Spells,
    /// Posição na biblioteca que vem com o programa.
    Monster(u16),
    Spell(u16),
    /// Tabelas, macros e baralhos.
    Desk,
    Sound,
    /// Modelos de ficha.
    Models,
}

impl Tab {
    pub fn sidebar(self) -> Option<Side> {
        match self {
            Self::Files | Self::Combat => Some(Side::Left),
            Self::Chat
            | Self::Encounters
            | Self::Library
            | Self::Tokens
            | Self::Spells
            | Self::Monster(_)
            | Self::Spell(_) => Some(Side::Right),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub id: u32,
    pub tabs: Vec<Tab>,
    pub active: usize,
}

impl Pane {
    pub fn shown(&self) -> Option<Tab> {
        self.tabs.get(self.active).copied()
    }

    fn insert(&mut self, tab: Tab, at: usize) {
        // A Cena principal fica sempre na ponta.
        let first = usize::from(self.tabs.first() == Some(&Tab::Scene));
        let at = at.clamp(first.min(self.tabs.len()), self.tabs.len());
        self.tabs.insert(at, tab);
        self.active = at;
    }

    fn remove(&mut self, tab: Tab) {
        if let Some(at) = self.tabs.iter().position(|t| *t == tab) {
            self.tabs.remove(at);
            if self.active > at || self.active >= self.tabs.len() {
                self.active = self.active.saturating_sub(1);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Pane(Pane),
    Split {
        /// Lado a lado; senão, um em cima do outro.
        beside: bool,
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

impl Node {
    fn panes<'a>(&'a self, out: &mut Vec<&'a Pane>) {
        match self {
            Self::Pane(pane) => out.push(pane),
            Self::Split { first, second, .. } => {
                first.panes(out);
                second.panes(out);
            }
        }
    }

    fn panes_mut<'a>(&'a mut self, out: &mut Vec<&'a mut Pane>) {
        match self {
            Self::Pane(pane) => out.push(pane),
            Self::Split { first, second, .. } => {
                first.panes_mut(out);
                second.panes_mut(out);
            }
        }
    }

    /// Tira divisões vazias; a vizinha ocupa o lugar.
    fn pruned(self) -> Option<Self> {
        match self {
            Self::Pane(pane) => (!pane.tabs.is_empty()).then_some(Self::Pane(pane)),
            Self::Split {
                beside,
                ratio,
                first,
                second,
            } => match (first.pruned(), second.pruned()) {
                (Some(first), Some(second)) => Some(Self::Split {
                    beside,
                    ratio,
                    first: first.into(),
                    second: second.into(),
                }),
                (one, other) => one.or(other),
            },
        }
    }

    fn split(&mut self, target: u32, side: Side, new: Pane) {
        match self {
            Self::Pane(pane) if pane.id == target => {
                let old = Self::Pane(pane.clone());
                let new = Self::Pane(new);
                let (first, second) = if matches!(side, Side::Left | Side::Top) {
                    (new, old)
                } else {
                    (old, new)
                };
                *self = Self::Split {
                    beside: matches!(side, Side::Left | Side::Right),
                    ratio: 0.5,
                    first: first.into(),
                    second: second.into(),
                };
            }
            Self::Pane(_) => {}
            Self::Split { first, second, .. } => {
                first.split(target, side, new.clone());
                second.split(target, side, new);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dock {
    pub root: Node,
    /// Divisão em uso: é nela que as abas novas abrem.
    pub focused: u32,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            root: Node::Pane(Pane {
                id: 0,
                tabs: vec![Tab::Scene],
                active: 0,
            }),
            focused: 0,
        }
    }
}

impl Dock {
    pub fn panes(&self) -> Vec<&Pane> {
        let mut out = Vec::new();
        self.root.panes(&mut out);
        out
    }

    fn panes_mut(&mut self) -> Vec<&mut Pane> {
        let mut out = Vec::new();
        self.root.panes_mut(&mut out);
        out
    }

    fn pane_mut(&mut self, id: u32) -> Option<&mut Pane> {
        self.panes_mut().into_iter().find(|p| p.id == id)
    }

    pub fn contains(&self, tab: Tab) -> bool {
        self.panes().iter().any(|p| p.tabs.contains(&tab))
    }

    /// Alguma divisão mostra esta aba agora.
    pub fn shows(&self, tab: Tab) -> bool {
        self.panes().iter().any(|p| p.shown() == Some(tab))
    }

    /// Vai para a aba. Se já está aberta em algum lugar, não abre outra.
    pub fn open(&mut self, tab: Tab) {
        if tab.sidebar().is_some() {
            return;
        }
        if !self.contains(tab) {
            let at = self.add(tab);
            self.focused = at;
        }
        for pane in self.panes_mut() {
            if let Some(at) = pane.tabs.iter().position(|t| *t == tab) {
                pane.active = at;
                let id = pane.id;
                self.focused = id;
                return;
            }
        }
    }

    /// Abre atrás das outras, sem tirar ninguém do que está fazendo.
    pub fn open_behind(&mut self, tab: Tab) {
        if tab.sidebar().is_none() && !self.contains(tab) {
            self.add(tab);
        }
    }

    fn add(&mut self, tab: Tab) -> u32 {
        let focused = self.focused;
        let mut panes = self.panes_mut();
        let at = panes.iter().position(|p| p.id == focused).unwrap_or(0);
        panes[at].tabs.push(tab);
        panes[at].id
    }

    pub fn close(&mut self, tab: Tab) {
        if tab != Tab::Scene {
            self.keep(|t| t != tab);
        }
    }

    /// Fecha as abas que não passam no teste. A Cena principal sempre fica.
    pub fn keep(&mut self, test: impl Fn(Tab) -> bool) {
        for pane in self.panes_mut() {
            for tab in pane.tabs.clone() {
                if tab != Tab::Scene && !test(tab) {
                    pane.remove(tab);
                }
            }
        }
        self.tidy();
    }

    fn tidy(&mut self) {
        let root = std::mem::replace(&mut self.root, Self::default().root);
        if let Some(root) = root.pruned() {
            self.root = root;
        }
        let ids: Vec<_> = self.panes().iter().map(|p| p.id).collect();
        if !ids.contains(&self.focused) {
            self.focused = ids[0];
        }
    }

    pub fn select(&mut self, pane: u32, at: usize) {
        if let Some(pane) = self.pane_mut(pane)
            && at < pane.tabs.len()
        {
            pane.active = at;
        }
        self.focused = pane;
    }

    /// Leva a aba para antes da posição `at` de outra divisão, ou da mesma.
    pub fn move_to(&mut self, tab: Tab, pane: u32, mut at: usize) {
        if tab == Tab::Scene || tab.sidebar().is_some() || self.pane_mut(pane).is_none() {
            return;
        }
        for p in self.panes_mut() {
            if let Some(old) = p.tabs.iter().position(|t| *t == tab) {
                if p.id == pane && old < at {
                    at -= 1;
                }
                p.remove(tab);
            }
        }
        if let Some(pane) = self.pane_mut(pane) {
            pane.insert(tab, at);
        }
        self.focused = pane;
        self.tidy();
    }

    pub fn can_split(&self, tab: Tab, target: u32) -> bool {
        let panes = self.panes();
        // Dividir uma divisão com a única aba dela não muda nada.
        let alone = panes.iter().any(|p| p.id == target && p.tabs == [tab]);
        let frees = panes.iter().any(|p| p.tabs == [tab]);
        tab != Tab::Scene
            && tab.sidebar().is_none()
            && !alone
            && panes.len() < MAX_PANES + usize::from(frees)
    }

    /// Divide `target` e põe a aba na metade nova.
    pub fn split(&mut self, tab: Tab, target: u32, side: Side) {
        if !self.can_split(tab, target) {
            return;
        }
        for pane in self.panes_mut() {
            pane.remove(tab);
        }
        let ids: Vec<_> = self.panes().iter().map(|p| p.id).collect();
        let id = (0..).find(|n| !ids.contains(n)).expect("há número livre");
        let new = Pane {
            id,
            tabs: vec![tab],
            active: 0,
        };
        self.root.split(target, side, new);
        self.focused = id;
        self.tidy();
    }

    /// Conserta o que veio do disco: sem repetidas, com a Cena principal e no limite.
    pub fn sane(mut self) -> Self {
        if self.panes().len() > MAX_PANES || self.depth_is_odd() {
            return Self::default();
        }
        let mut seen: Vec<Tab> = Vec::new();
        for (i, pane) in self.panes_mut().into_iter().enumerate() {
            pane.id = i as u32;
            pane.tabs.retain(|t| {
                let new = !seen.contains(t) && seen.len() < MAX_TABS;
                if new {
                    seen.push(*t);
                }
                new
            });
            pane.active = pane.active.min(pane.tabs.len().saturating_sub(1));
        }
        fix_ratios(&mut self.root);
        if !seen.contains(&Tab::Scene) {
            self.panes_mut()[0].tabs.insert(0, Tab::Scene);
        }
        // As abas locais só valem na sessão atual. As laterais ficam fora do centro.
        self.keep(|tab| tab.sidebar().is_none() && !matches!(tab, Tab::Image(_) | Tab::Pdf(_)));
        self
    }

    fn depth_is_odd(&self) -> bool {
        fn depth(node: &Node) -> usize {
            match node {
                Node::Pane(_) => 0,
                Node::Split { first, second, .. } => 1 + depth(first).max(depth(second)),
            }
        }
        depth(&self.root) >= MAX_PANES
    }
}

fn fix_ratios(node: &mut Node) {
    if let Node::Split {
        ratio,
        first,
        second,
        ..
    } = node
    {
        *ratio = if ratio.is_finite() {
            ratio.clamp(0.1, 0.9)
        } else {
            0.5
        };
        fix_ratios(first);
        fix_ratios(second);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Tab = Tab::Doc(DocId(1));
    const B: Tab = Tab::Doc(DocId(2));
    const C: Tab = Tab::Sheet(SheetId(1));

    fn tabs(dock: &Dock) -> Vec<Vec<Tab>> {
        dock.panes().iter().map(|p| p.tabs.clone()).collect()
    }

    #[test]
    fn old_combat_split_disappears_without_closing_other_tabs() {
        let mut dock = Dock::default();
        dock.open(A);
        dock.split(B, 0, Side::Right);
        let right = dock.focused;
        dock.pane_mut(right).unwrap().tabs = vec![Tab::Combat, Tab::Library];
        let mut dock = dock.sane();
        assert_eq!(tabs(&dock), [vec![Tab::Scene, A]]);
        assert!(dock.shows(A));
        dock.open(Tab::Combat);
        dock.split(Tab::Encounters, 0, Side::Right);
        assert_eq!(tabs(&dock), [vec![Tab::Scene, A]]);
    }

    #[test]
    fn an_open_tab_is_reused_wherever_it_is() {
        let mut dock = Dock::default();
        dock.open(A);
        dock.open(B);
        dock.open(A);
        assert_eq!(tabs(&dock), [vec![Tab::Scene, A, B]]);
        assert!(dock.shows(A));
        dock.split(B, 0, Side::Right);
        dock.select(0, 0);
        dock.open(B);
        assert_eq!(tabs(&dock), [vec![Tab::Scene, A], vec![B]]);
        assert_eq!(dock.focused, 1);
        // Abrir atrás não muda o que está à vista nem o foco.
        dock.select(0, 0);
        dock.open_behind(C);
        assert_eq!(tabs(&dock)[0], [Tab::Scene, A, C]);
        assert!(dock.shows(Tab::Scene) && !dock.shows(C));
        assert_eq!(dock.focused, 0);
    }

    #[test]
    fn splitting_and_closing_keep_the_scene() {
        let mut dock = Dock::default();
        dock.split(Tab::Scene, 0, Side::Left);
        dock.close(Tab::Scene);
        assert_eq!(tabs(&dock), [vec![Tab::Scene]]);
        dock.open(A);
        dock.split(A, 0, Side::Left);
        assert_eq!(tabs(&dock), [vec![A], vec![Tab::Scene]]);
        assert!(!dock.can_split(A, 1), "a única aba não se divide sozinha");
        dock.open(B);
        dock.move_to(B, 0, 0);
        assert_eq!(tabs(&dock), [vec![A], vec![Tab::Scene, B]]);
        dock.close(A);
        assert_eq!(tabs(&dock), [vec![Tab::Scene, B]]);
        assert_eq!(dock.focused, 0);

        for (n, tab) in [A, C, Tab::Party, Tab::Players].into_iter().enumerate() {
            dock.open(tab);
            dock.split(tab, 0, Side::Bottom);
            assert_eq!(dock.panes().len(), (n + 2).min(MAX_PANES));
        }
        dock.keep(|_| false);
        assert_eq!(tabs(&dock), [vec![Tab::Scene]]);
    }

    #[test]
    fn tabs_reorder_inside_a_pane() {
        let mut dock = Dock::default();
        for tab in [A, B, C] {
            dock.open(tab);
        }
        dock.move_to(A, 0, 4);
        assert_eq!(tabs(&dock)[0], [Tab::Scene, B, C, A]);
        dock.move_to(A, 0, 1);
        assert_eq!(tabs(&dock)[0], [Tab::Scene, A, B, C]);
        assert!(dock.shows(A));
        dock.close(A);
        assert!(dock.panes()[0].shown().is_some());
    }

    #[test]
    fn layouts_survive_the_disk_and_bad_ones_are_fixed() {
        let mut dock = Dock::default();
        dock.open(A);
        dock.split(A, 0, Side::Right);
        dock.open(C);
        let text = serde_json::to_string(&dock).unwrap();
        let back: Dock = serde_json::from_str(&text).unwrap();
        assert_eq!(back.sane(), dock);

        let bad = Dock {
            root: Node::Split {
                beside: true,
                ratio: f32::NAN,
                first: Node::Pane(Pane {
                    id: 7,
                    tabs: vec![A, A, B],
                    active: 9,
                })
                .into(),
                second: Node::Pane(Pane {
                    id: 7,
                    tabs: vec![B],
                    active: 0,
                })
                .into(),
            },
            focused: 99,
        };
        assert_eq!(tabs(&bad.sane()), [vec![Tab::Scene, A, B]]);
    }
}
