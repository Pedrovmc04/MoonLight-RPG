//! Leitor de Markdown dos documentos: entende o texto e desenha na tela.
//! Nada aqui executa ou baixa coisa alguma; imagem só vem da própria sala.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, FontId, Frame, Grid, Label, Margin, OpenUrl, RichText, ScrollArea, Sense,
    TextFormat, TextStyle, Ui, load::SizedTexture, text::LayoutJob, vec2,
};
use moonlight_core::docs::{ImageId, next_link};

use crate::{
    design::{self, Tokens, line, radius, space},
    icons::Icon,
    images::{Images, State},
    widgets::{inline_icon, message},
};

const MAX_QUOTES: usize = 6;
const MAX_NESTING: usize = 8;
const MAX_COLUMNS: usize = 20;
const MAX_LINK: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String, Style),
    /// Link para outro documento, pelo título.
    Doc {
        title: String,
        text: String,
    },
    Url {
        url: String,
        text: String,
    },
    Image {
        id: ImageId,
        alt: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Marker {
    Bullet,
    Number(String),
    Task(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading(u8, Vec<Inline>),
    Paragraph(Vec<Inline>),
    Item {
        level: usize,
        marker: Marker,
        text: Vec<Inline>,
    },
    Quote(Vec<Block>),
    Code(String),
    Table(Vec<Vec<Vec<Inline>>>),
    Rule,
}

/// Lê o texto inteiro.
pub fn parse(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    blocks(&lines, 0)
}

fn blocks(lines: &[&str], depth: usize) -> Vec<Block> {
    let mut out = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let text = line.trim();
        let special = special_block(lines, &mut i, depth);
        if special.is_some() || text.is_empty() {
            if !paragraph.is_empty() {
                out.push(Block::Paragraph(inline(&paragraph.join("\n"))));
                paragraph.clear();
            }
            out.extend(special);
        } else {
            paragraph.push(text);
        }
        i += 1;
    }
    if !paragraph.is_empty() {
        out.push(Block::Paragraph(inline(&paragraph.join("\n"))));
    }
    out
}

/// Bloco que não é parágrafo. Avança `i` até a última linha usada.
fn special_block(lines: &[&str], i: &mut usize, depth: usize) -> Option<Block> {
    let line = lines[*i];
    let text = line.trim();
    if let Some(fence) = ["```", "~~~"].into_iter().find(|f| text.starts_with(f)) {
        let body = &lines[*i + 1..];
        let end = body.iter().position(|l| l.trim().starts_with(fence));
        let end = end.unwrap_or(body.len());
        *i += end + 1;
        return Some(Block::Code(body[..end].join("\n")));
    }
    let hashes = text.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) && text[hashes..].starts_with(' ') {
        let title = text[hashes..].trim().trim_end_matches('#').trim_end();
        return Some(Block::Heading(hashes as u8, inline(title)));
    }
    let bare: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if bare.len() >= 3
        && ["-", "*", "_"]
            .iter()
            .any(|c| bare.replace(c, "").is_empty())
    {
        return Some(Block::Rule);
    }
    if text.starts_with('>') {
        let count = lines[*i..]
            .iter()
            .take_while(|l| l.trim_start().starts_with('>'))
            .count();
        let inner: Vec<&str> = lines[*i..*i + count]
            .iter()
            .map(|l| {
                let l = &l.trim_start()[1..];
                l.strip_prefix(' ').unwrap_or(l)
            })
            .collect();
        *i += count - 1;
        return Some(Block::Quote(if depth < MAX_QUOTES {
            blocks(&inner, depth + 1)
        } else {
            vec![Block::Paragraph(inline(&inner.join("\n")))]
        }));
    }
    if let Some((marker, rest)) = item(text) {
        let indent: usize = line
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum();
        return Some(Block::Item {
            level: (indent / 2).min(8),
            marker,
            text: inline(rest),
        });
    }
    if text.contains('|') && lines.get(*i + 1).is_some_and(|l| is_table_rule(l)) {
        let rows = lines[*i + 2..]
            .iter()
            .take_while(|l| l.contains('|'))
            .count();
        let head = std::iter::once(&lines[*i]);
        let all = head.chain(&lines[*i + 2..*i + 2 + rows]);
        let table = all.map(|l| cells(l)).collect();
        *i += 1 + rows;
        return Some(Block::Table(table));
    }
    None
}

fn item(text: &str) -> Option<(Marker, &str)> {
    if let Some(rest) = ["- ", "* ", "+ "].iter().find_map(|m| text.strip_prefix(m)) {
        for (mark, done) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
            if let Some(rest) = rest.strip_prefix(mark) {
                return Some((Marker::Task(done), rest));
            }
        }
        return Some((Marker::Bullet, rest.trim_start()));
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let rest = text.get(digits..)?;
    let after = rest
        .strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))?;
    (1..=6)
        .contains(&digits)
        .then(|| (Marker::Number(format!("{}.", &text[..digits])), after))
}

fn is_table_rule(line: &str) -> bool {
    line.contains('-') && line.contains('|') && line.trim().chars().all(|c| "|:- ".contains(c))
}

/// Separa nas barras, menos nas que estão dentro de `[[Título|texto]]`.
fn cells(row: &str) -> Vec<Vec<Inline>> {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = row.strip_suffix('|').unwrap_or(row);
    let mut out = Vec::new();
    let (mut start, mut at) = (0, 0);
    let mut link = next_link(row, 0);
    while at < row.len() && out.len() + 1 < MAX_COLUMNS {
        if let Some(l) = link.as_ref().filter(|l| l.range.start <= at) {
            at = at.max(l.range.end);
            link = next_link(row, at);
            continue;
        }
        if row.as_bytes()[at] == b'|' {
            out.push(inline(row[start..at].trim()));
            start = at + 1;
        }
        at += 1;
    }
    out.push(inline(row[start..].trim()));
    out
}

fn inline(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    spans(text, Style::default(), 0, &mut out);
    out
}

fn push(out: &mut Vec<Inline>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    match out.last_mut() {
        Some(Inline::Text(last, s)) if *s == style => last.push_str(text),
        _ => out.push(Inline::Text(text.into(), style)),
    }
}

fn spans(text: &str, style: Style, depth: usize, out: &mut Vec<Inline>) {
    let mut at = 0;
    // Sinal que não fecha daqui para a frente também não fecha adiante: procurar uma vez
    // só mantém a leitura rápida em qualquer texto.
    let mut hopeless: Vec<&str> = Vec::new();
    let mut link = next_link(text, 0);
    while at < text.len() {
        let rest = &text[at..];
        if let Some(l) = link.clone().filter(|l| l.range.start <= at) {
            if l.range.start == at {
                out.push(Inline::Doc {
                    title: l.title.into(),
                    text: l.text.unwrap_or(l.title).into(),
                });
                at = l.range.end;
            }
            link = next_link(text, at);
            continue;
        }
        let next = rest.chars().next().expect("há texto");
        if next == '\\'
            && let Some(c) = rest[1..].chars().next().filter(char::is_ascii_punctuation)
        {
            push(out, &rest[1..1 + c.len_utf8()], style);
            at += 1 + c.len_utf8();
            continue;
        }
        if next == '`'
            && !hopeless.contains(&"`")
            && let Some(len) = closing(&rest[1..], "`", &mut hopeless)
        {
            push(
                out,
                &rest[1..1 + len],
                Style {
                    code: true,
                    ..style
                },
            );
            at += len + 2;
            continue;
        }
        if let Some((found, len)) = web(rest) {
            out.push(found);
            at += len;
            continue;
        }
        let word_before = text[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        let mark = ["**", "__", "~~", "*", "_"]
            .into_iter()
            .find(|m| rest.starts_with(m));
        if let Some(mark) = mark
            && depth < MAX_NESTING
            // `_` no meio de uma palavra é só um sublinhado.
            && !(mark.starts_with('_') && word_before)
            && !hopeless.contains(&mark)
            && rest[mark.len()..].starts_with(|c: char| !c.is_whitespace())
            && let Some(len) = closing(&rest[mark.len()..], mark, &mut hopeless)
        {
            let style = match mark {
                "**" | "__" => Style {
                    bold: true,
                    ..style
                },
                "~~" => Style {
                    strike: true,
                    ..style
                },
                _ => Style {
                    italic: true,
                    ..style
                },
            };
            spans(&rest[mark.len()..mark.len() + len], style, depth + 1, out);
            at += len + 2 * mark.len();
            continue;
        }
        let step = mark.map_or(next.len_utf8(), str::len);
        push(out, &rest[..step], style);
        at += step;
    }
}

/// Distância até o sinal que fecha.
fn closing<'a>(text: &str, mark: &'a str, hopeless: &mut Vec<&'a str>) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = text[from..].find(mark).map(|f| f + from) {
        let after = &text[found + mark.len()..];
        let before = text[..found].chars().next_back();
        let double = mark.len() == 1 && mark != "`" && after.starts_with(mark);
        let spaced = mark != "`" && before.is_some_and(char::is_whitespace);
        if found > 0 && !double && !spaced && before != Some('\\') {
            // `**a *b***`: o sinal mais longo fecha por último.
            let extra = usize::from(mark.len() == 2 && after.starts_with(&mark[..1]));
            return Some(found + extra);
        }
        from = found + mark.len() * if double { 2 } else { 1 };
    }
    hopeless.push(mark);
    None
}

/// `![texto](imagem:…)`, `[texto](https://…)` ou um endereço solto.
fn web(rest: &str) -> Option<(Inline, usize)> {
    let is_web = |u: &str| u.starts_with("https://") || u.starts_with("http://");
    if is_web(rest) {
        let end = rest
            .find(|c: char| c.is_whitespace() || "<>\"`|".contains(c))
            .unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches([')', ']', '.', ',', ';', ':', '!', '?', '*', '_']);
        return Some((
            Inline::Url {
                url: url.into(),
                text: url.into(),
            },
            url.len(),
        ));
    }
    let image = rest.starts_with("![");
    if !(image || rest.starts_with('[')) {
        return None;
    }
    // Procura perto: assim um texto cheio de colchetes não fica lento.
    let near = |text: &str, stop: char| {
        let mut chars = text.char_indices().take(MAX_LINK);
        chars
            .find(|(_, c)| *c == stop || matches!(c, '\n' | '['))
            .filter(|(_, c)| *c == stop)
            .map(|(at, _)| at)
    };
    let start = if image { 2 } else { 1 };
    let middle = start + near(&rest[start..], ']')?;
    let text = &rest[start..middle];
    let address = rest[middle + 1..].strip_prefix('(')?;
    let end = near(address, ')')?;
    let target = address[..end].trim();
    let found = if image {
        Inline::Image {
            id: ImageId::from_address(target)?,
            alt: text.into(),
        }
    } else if is_web(target) {
        Inline::Url {
            url: target.into(),
            text: if text.is_empty() { target } else { text }.into(),
        }
    } else {
        return None;
    };
    Some((found, middle + 2 + end + 1))
}

/// Texto já lido, com as alturas medidas para desenhar só o que está à vista.
#[derive(Default)]
pub struct Page {
    source: Option<Arc<str>>,
    blocks: Vec<Block>,
    heights: Vec<Option<f32>>,
    measured_for: (f32, f32),
}

impl Page {
    /// Desenha o documento. `known` diz se um título existe; só o mestre pode clicar em
    /// um que não existe, para criar. Devolve o título clicado.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        body: &str,
        images: &mut Images,
        known: &dyn Fn(&str) -> bool,
        gm: bool,
    ) -> Option<String> {
        if self.source.as_deref() != Some(body) {
            self.source = Some(body.into());
            self.blocks = parse(body);
            self.heights = vec![None; self.blocks.len()];
        }
        let key = (ui.available_width(), ui.text_style_height(&TextStyle::Body));
        if self.measured_for != key {
            self.measured_for = key;
            self.heights.fill(None);
        }
        let mut painter = Painter {
            t,
            images,
            known,
            gm,
            clicked: None,
            unsettled: false,
        };
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, block) in self.blocks.iter().enumerate() {
            if let Some(h) = self.heights[i] {
                let size = vec2(ui.available_width(), h);
                let area = egui::Rect::from_min_size(ui.cursor().min, size);
                if !ui.is_rect_visible(area) {
                    ui.allocate_space(size);
                    continue;
                }
            }
            painter.unsettled = false;
            let previous = i.checked_sub(1).map(|p| &self.blocks[p]);
            let shown = ui.push_id(i, |ui| {
                ui.vertical(|ui| {
                    ui.add_space(gap(previous, block));
                    painter.block(ui, block);
                })
            });
            // Imagem que ainda vai chegar muda de altura depois.
            self.heights[i] = (!painter.unsettled).then(|| shown.response.rect.height());
        }
        painter.clicked
    }
}

fn gap(previous: Option<&Block>, block: &Block) -> f32 {
    match (previous, block) {
        (None, _) => 0.0,
        (Some(Block::Item { .. }), Block::Item { .. }) => space::XS,
        (_, Block::Heading(1 | 2, _)) => space::XL,
        (_, Block::Heading(..)) => space::L,
        _ => space::M,
    }
}

struct Painter<'a> {
    t: &'a Tokens,
    images: &'a mut Images,
    known: &'a dyn Fn(&str) -> bool,
    gm: bool,
    clicked: Option<String>,
    unsettled: bool,
}

impl Painter<'_> {
    fn block(&mut self, ui: &mut Ui, block: &Block) {
        let t = self.t;
        let body = TextStyle::Body.resolve(ui.style());
        match block {
            Block::Heading(level, text) => {
                let mut font = TextStyle::Heading.resolve(ui.style());
                font.size =
                    (body.size * [1.6, 1.4, 1.2, 1.0, 1.0, 1.0][usize::from(level - 1)]).round();
                if *level > 3 {
                    font = design::strong().resolve(ui.style());
                }
                self.text(ui, text, &font);
            }
            Block::Paragraph(text) => self.text(ui, text, &body),
            Block::Item {
                level,
                marker,
                text,
            } => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    ui.add_space(body.size * 1.4 * *level as f32 + space::XS);
                    match marker {
                        Marker::Bullet => {
                            let row = ui.text_style_height(&TextStyle::Body);
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(space::S, row), Sense::hover());
                            ui.painter()
                                .circle_filled(rect.center(), body.size * 0.17, t.muted);
                        }
                        Marker::Number(n) => {
                            ui.label(RichText::new(n).color(t.muted));
                        }
                        Marker::Task(true) => inline_icon(ui, Icon::Check, t.success),
                        Marker::Task(false) => {
                            let side = ui.text_style_height(&TextStyle::Body).round();
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(side, side), Sense::hover());
                            ui.painter().rect_stroke(
                                rect.shrink(side * 0.18),
                                2.0,
                                egui::Stroke::new(1.5, t.muted),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    ui.vertical(|ui| self.text(ui, text, &body));
                });
            }
            Block::Quote(inner) => {
                let shown = Frame::new()
                    .inner_margin(Margin {
                        left: space::L as i8,
                        ..Margin::ZERO
                    })
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        for (i, block) in inner.iter().enumerate() {
                            ui.push_id(i, |ui| {
                                ui.add_space(gap(i.checked_sub(1).map(|p| &inner[p]), block));
                                self.block(ui, block);
                            });
                        }
                    });
                let mut bar = shown.response.rect;
                bar.max.x = bar.min.x + 3.0;
                ui.painter().rect_filled(bar, 1.5, t.accent_text);
            }
            Block::Code(text) => {
                t.raised_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    let text = RichText::new(text).monospace();
                    ui.add(Label::new(text).wrap());
                });
            }
            Block::Table(rows) => self.table(ui, rows),
            Block::Rule => {
                let size = vec2(ui.available_width(), line::THIN);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect_filled(rect, 0.0, t.border);
            }
        }
    }

    fn table(&mut self, ui: &mut Ui, rows: &[Vec<Vec<Inline>>]) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let widest = (ui.available_width() / columns as f32 - space::L).max(120.0);
        ScrollArea::horizontal().show(ui, |ui| {
            Grid::new("table")
                .striped(true)
                .spacing(vec2(space::L, space::S))
                .max_col_width(widest)
                .show(ui, |ui| {
                    for (i, row) in rows.iter().enumerate() {
                        let style = if i == 0 {
                            design::strong()
                        } else {
                            TextStyle::Body
                        };
                        let font = style.resolve(ui.style());
                        for (j, cell) in row.iter().enumerate() {
                            ui.push_id(j, |ui| {
                                ui.vertical(|ui| self.text(ui, cell, &font));
                            });
                        }
                        ui.end_row();
                    }
                });
        });
    }

    /// Texto corrido, com quebra de linha. As imagens ficam em linhas próprias.
    fn text(&mut self, ui: &mut Ui, text: &[Inline], font: &FontId) {
        let is_image = |i: &Inline| matches!(i, Inline::Image { .. });
        for (n, run) in text
            .chunk_by(|a, b| !is_image(a) && !is_image(b))
            .enumerate()
        {
            if n > 0 {
                ui.add_space(space::S);
            }
            match run {
                [Inline::Image { id, alt }] => self.image(ui, *id, alt),
                run if run.iter().all(|i| matches!(i, Inline::Text(..))) => {
                    let mut job = LayoutJob::default();
                    for part in run {
                        if let Inline::Text(text, style) = part {
                            job.append(text, 0.0, self.format(ui, font, *style));
                        }
                    }
                    ui.add(Label::new(job).wrap());
                }
                run => {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        ui.spacing_mut().interact_size.y = 0.0;
                        for part in run {
                            self.part(ui, part, font);
                        }
                    });
                }
            }
        }
    }

    fn part(&mut self, ui: &mut Ui, part: &Inline, font: &FontId) {
        let t = self.t;
        match part {
            Inline::Text(text, style) => {
                // Cada linha à parte: um rótulo com quebra ocuparia a largura toda.
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        ui.end_row();
                    }
                    if !line.is_empty() {
                        let mut job = LayoutJob::default();
                        job.append(line, 0.0, self.format(ui, font, *style));
                        ui.label(job);
                    }
                }
            }
            Inline::Doc { title, text } => {
                let known = (self.known)(title);
                if !known && !self.gm {
                    ui.label(RichText::new(text).font(font.clone()));
                    return;
                }
                let color = if known { t.accent_text } else { t.muted };
                let label = RichText::new(text).font(font.clone()).color(color);
                let link = ui.link(label.underline());
                let tip = if known {
                    format!("Abrir “{title}”")
                } else {
                    format!("“{title}” ainda não existe. Clique para criar.")
                };
                if link.on_hover_text(tip).clicked() {
                    self.clicked = Some(title.clone());
                }
            }
            Inline::Url { url, text } => {
                let label = RichText::new(text).font(font.clone()).color(t.accent_text);
                // O endereço real aparece antes de abrir no navegador.
                if ui.link(label.underline()).on_hover_text(url).clicked() {
                    ui.ctx().open_url(OpenUrl::new_tab(url));
                }
            }
            Inline::Image { .. } => {}
        }
    }

    fn format(&self, ui: &Ui, font: &FontId, style: Style) -> TextFormat {
        let t = self.t;
        let mut font = font.clone();
        if style.bold {
            font.family = design::strong().resolve(ui.style()).family;
        }
        if style.code {
            font.family = egui::FontFamily::Monospace;
        }
        TextFormat {
            font_id: font,
            color: t.text,
            // A mesma altura dos links na mesma linha.
            valign: egui::Align::Center,
            italics: style.italic,
            background: if style.code {
                t.raised
            } else {
                Color32::TRANSPARENT
            },
            strikethrough: egui::Stroke::new(if style.strike { 1.0 } else { 0.0 }, t.text),
            ..Default::default()
        }
    }

    fn image(&mut self, ui: &mut Ui, id: ImageId, alt: &str) {
        let t = self.t;
        match self.images.get(id) {
            State::Ready(texture) => {
                let size = texture.resolution_vec2() / ui.ctx().pixels_per_point();
                let room = vec2(ui.available_width(), 640.0);
                let scale = (room / size).min_elem().min(1.0);
                let texture = SizedTexture::new(texture.id(), size * scale);
                let image = egui::Image::new(texture)
                    .corner_radius(radius::M)
                    .alt_text(alt);
                let shown = ui.add(image);
                if !alt.is_empty() {
                    shown.on_hover_text(alt);
                }
            }
            State::Loading => {
                self.unsettled = true;
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Carregando imagem…").color(t.muted));
                });
            }
            State::Failed => {
                self.unsettled = true;
                let text = if alt.is_empty() {
                    "Não foi possível mostrar esta imagem.".to_owned()
                } else {
                    format!("Não foi possível mostrar a imagem “{alt}”.")
                };
                message(ui, Icon::Alert, t.warn, RichText::new(text).color(t.muted));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Inline {
        Inline::Text(t.into(), Style::default())
    }

    fn bold(t: &str) -> Inline {
        let style = Style {
            bold: true,
            ..Style::default()
        };
        Inline::Text(t.into(), style)
    }

    #[test]
    fn blocks_are_recognized() {
        let doc = "# A Mina\nPrimeira linha\nsegunda\n\n- um\n  - [x] dois\n3. três\n> citado\n> - x\n\n---\n```\n**cru**\n```\n| a | b |\n|---|---|\n| 1 | [[Zé|o velho]] |";
        let blocks = parse(doc);
        let item = |level, marker, t: &str| Block::Item {
            level,
            marker,
            text: vec![text(t)],
        };
        assert_eq!(
            blocks,
            [
                Block::Heading(1, vec![text("A Mina")]),
                Block::Paragraph(vec![text("Primeira linha\nsegunda")]),
                item(0, Marker::Bullet, "um"),
                item(1, Marker::Task(true), "dois"),
                item(0, Marker::Number("3.".into()), "três"),
                Block::Quote(vec![
                    Block::Paragraph(vec![text("citado")]),
                    item(0, Marker::Bullet, "x"),
                ]),
                Block::Rule,
                Block::Code("**cru**".into()),
                Block::Table(vec![
                    vec![vec![text("a")], vec![text("b")]],
                    vec![
                        vec![text("1")],
                        vec![Inline::Doc {
                            title: "Zé".into(),
                            text: "o velho".into(),
                        }],
                    ],
                ]),
            ]
        );
    }

    #[test]
    fn styles_links_and_images() {
        assert_eq!(
            inline("a **b** c\\*d snake_case 2 * 3 * 4"),
            [text("a "), bold("b"), text(" c*d snake_case 2 * 3 * 4")]
        );
        assert_eq!(
            inline("**a *b***"),
            [
                bold("a "),
                Inline::Text(
                    "b".into(),
                    Style {
                        bold: true,
                        italic: true,
                        ..Style::default()
                    }
                )
            ]
        );
        let id = ImageId(0xab);
        let link = |url: &str, text: &str| Inline::Url {
            url: url.into(),
            text: text.into(),
        };
        assert_eq!(
            inline(&format!("![mapa]({}) (https://a.b/c).", id.address())),
            [
                Inline::Image {
                    id,
                    alt: "mapa".into()
                },
                text(" ("),
                link("https://a.b/c", "https://a.b/c"),
                text(")."),
            ]
        );
        assert_eq!(inline("[aqui](http://x)"), [link("http://x", "aqui")]);
        // Nem arquivo local, nem imagem da internet.
        for bad in ["[x](file:///c:/a)", "![x](https://a.b/c.png)"] {
            assert!(!inline(bad).iter().any(|i| match i {
                Inline::Image { .. } => true,
                Inline::Url { url, .. } => !url.starts_with("http"),
                _ => false,
            }));
        }
    }

    #[test]
    fn odd_text_is_read_quickly_and_never_panics() {
        let start = std::time::Instant::now();
        for piece in [
            "*",
            "**a ",
            "_a ",
            "`",
            "[",
            "![",
            "[[",
            "[a](",
            "~~",
            ">",
            "|",
            "[[a|",
            "é*",
            "\\",
            "# ",
            "- ",
            "***",
            "a|b\n|-|\n",
        ] {
            let many = piece.repeat(100_000 / piece.chars().count());
            parse(&many);
        }
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
