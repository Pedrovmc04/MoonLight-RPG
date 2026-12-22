//! “Minhas fichas”: ver, criar e editar as fichas guardadas neste computador, sem sala.

use std::{collections::HashMap, sync::Arc};

use eframe::egui::{Align, Layout};
use eframe::egui::{
    Label, RichText, Role, ScrollArea, Sense, TextStyle, Ui, UiBuilder, WidgetInfo, vec2,
};
use moonlight_core::{
    library::{Library, LocalSheet},
    protocol::TemplateInfo,
    sheet::{Sheet, SheetId, catalog::Catalog},
};

use crate::{
    design::{Tokens, radius, space},
    icons::Icon,
    sheet_view::{Ask, Rights, SheetView, mark},
    sheets::NewSheet,
    widgets::{Btn, Kind, bold, confirm, empty_state, focus_ring, message, title},
};

/// Uma ficha é reconhecida pela sala e pelo número: outra mesa pode repetir o número.
type Key = (Option<[u8; 32]>, SheetId);

fn key(sheet: &LocalSheet) -> Key {
    (sheet.origin.as_ref().map(|o| o.host), sheet.id())
}

#[derive(Default)]
pub struct LibraryView {
    open: Option<Key>,
    views: HashMap<Key, SheetView>,
    new: Option<NewSheet>,
    deleting: Option<Key>,
    error: Option<String>,
}

/// Modelos para oferecer a quem cria uma ficha sem sala.
pub fn offered(catalog: &Catalog) -> Vec<TemplateInfo> {
    let all = catalog.newest().into_iter();
    all.map(|t| TemplateInfo {
        reference: t.reference(),
        name: t.name.clone(),
    })
    .collect()
}

impl LibraryView {
    /// Devolve `true` para voltar ao início.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        library: &mut Library,
        catalog: &Arc<Catalog>,
    ) -> bool {
        let at = self
            .open
            .and_then(|open| library.sheets.iter().position(|s| key(s) == open));
        let mut back = false;
        crate::home::page(ui, t, |ui| match at {
            Some(at) => self.sheet(ui, t, &mut library.sheets[at]),
            None => self.list(ui, t, library),
        })
        .then(|| match at {
            Some(_) => {
                self.save(library);
                self.open = None;
            }
            None => back = true,
        });
        self.dialogs(ui, t, library, catalog);
        back
    }

    /// Grava o que ainda está nos campos.
    pub fn save(&mut self, library: &mut Library) {
        for (which, view) in &mut self.views {
            for change in view.flush() {
                let sheet = library.sheets.iter_mut().find(|s| key(s) == *which);
                if let Some(Err(e)) = sheet.map(|s| s.edit(change)) {
                    self.error = Some(e.to_string());
                }
            }
        }
    }

    fn sheet(&mut self, ui: &mut Ui, t: &Tokens, local: &mut LocalSheet) {
        if let Some(error) = &self.error {
            message(ui, Icon::Alert, t.error, error);
        }
        if let Some(origin) = &local.origin {
            let text = format!(
                "Esta ficha é da sala “{}”. O que você mudar aqui vai para o mestre aceitar quando você voltar.",
                origin.room
            );
            message(ui, Icon::Alert, t.warn, RichText::new(text).color(t.muted));
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let view = self.views.entry(key(local)).or_default();
            let rights = Rights {
                edit: true,
                roll: false,
            };
            let template = local.template.clone();
            for ask in view.show(ui, t, &local.shown(), &template, rights) {
                if let Ask::Change(change) = ask {
                    self.error = local.edit(change).err().map(|e| e.to_string());
                }
            }
            ui.add_space(space::XXL);
        });
    }

    fn list(&mut self, ui: &mut Ui, t: &Tokens, library: &Library) {
        ui.label(title("Minhas fichas"));
        let text = "Elas ficam neste computador. Dentro de uma sala, você pode levar qualquer uma: a mesa recebe uma cópia.";
        ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
        let new = Btn::new(Kind::Primary, "Nova ficha").icon(Icon::Plus);
        if new.show(ui, t).clicked() {
            self.new = Some(NewSheet::new());
        }
        if let Some(error) = &self.error {
            message(ui, Icon::Alert, t.error, error);
        }
        ui.add_space(space::S);
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if library.sheets.is_empty() {
                ui.add_space(space::XL);
                empty_state(
                    ui,
                    t,
                    Icon::Person,
                    "Nenhuma ficha ainda",
                    "Crie uma aqui, ou entre em uma sala: as suas fichas de lá aparecem sozinhas.",
                );
            }
            ui.spacing_mut().item_spacing.y = space::XS;
            for local in &library.sheets {
                ui.push_id(key(local), |ui| self.row(ui, t, local));
            }
            for problem in &library.problems {
                let text = RichText::new(problem).color(t.muted);
                message(ui, Icon::Alert, t.warn, text);
            }
        });
    }

    fn row(&mut self, ui: &mut Ui, t: &Tokens, local: &LocalSheet) {
        let line = ui.text_style_height(&TextStyle::Body);
        let height = 2.0 * line + 2.0 * t.gap + space::S;
        let size = vec2(ui.available_width(), height);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let sheet = local.shown();
        let label = format!("Abrir {}", sheet.name);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
        let fill = if response.hovered() {
            t.hover
        } else {
            t.raised
        };
        ui.painter().rect_filled(rect, radius::M, fill);
        focus_ring(ui, t, rect, &response);
        let inner = rect.shrink2(vec2(space::M, 0.0));
        let layout = Layout::right_to_left(Align::Center);
        let mut delete = false;
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(layout), |ui| {
            let tip = format!("Apagar {}", sheet.name);
            delete = Btn::icon_only(Icon::Trash, &tip).show(ui, t).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                mark(ui, t, line * 1.5);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space((height - 2.0 * line) / 2.0);
                    ui.add(Label::new(bold(&sheet.name)).truncate().selectable(false));
                    let place = match (&local.origin, &local.draft) {
                        (None, _) => "sem sala".to_owned(),
                        (Some(o), None) => format!("sala {}", o.room),
                        (Some(o), Some(d)) => format!(
                            "sala {}, com {} esperando o mestre",
                            o.room,
                            match d.changes.len() {
                                1 => "1 mudança".to_owned(),
                                n => format!("{n} mudanças"),
                            }
                        ),
                    };
                    let detail = format!("{}, {place}", local.template.name);
                    let detail = RichText::new(detail).color(t.muted);
                    ui.add(Label::new(detail).truncate().selectable(false));
                });
            });
        });
        if delete {
            self.deleting = Some(key(local));
        } else if response.clicked() {
            self.open = Some(key(local));
            self.error = None;
        }
    }

    fn dialogs(&mut self, ui: &Ui, t: &Tokens, library: &mut Library, catalog: &Arc<Catalog>) {
        if let Some(new) = &mut self.new
            && let Some(answer) = new.show(ui.ctx(), t, &offered(catalog), None)
        {
            self.new = None;
            if let Some(wanted) = answer
                && let Some(template) = catalog.get(&wanted.template)
            {
                let made = Sheet::new(&wanted.name, template)
                    .map_err(Into::into)
                    .and_then(|sheet| library.create(sheet, template.clone()));
                match made {
                    Ok(id) => self.open = Some((None, id)),
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
        }
        if let Some(which) = self.deleting
            && let Some(at) = library.sheets.iter().position(|s| key(s) == which)
        {
            let local = &library.sheets[at];
            let heading = format!("Apagar “{}”?", local.shown().name);
            let detail = if local.origin.is_some() {
                "A cópia deste computador some, com as mudanças que o mestre ainda não viu. A da sala continua com o mestre."
            } else {
                "Esta é a única cópia. Ela some para sempre."
            };
            if let Some(yes) = confirm(ui.ctx(), t, &heading, detail, "Apagar ficha") {
                self.deleting = None;
                if yes {
                    self.views.remove(&which);
                    self.error = library.delete(at).err().map(|e| e.to_string());
                }
            }
        }
    }
}
