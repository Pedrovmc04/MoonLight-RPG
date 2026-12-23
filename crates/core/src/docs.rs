//! Documentos do mestre: quem vê o quê e a versão de cada um que sai do computador dele.

use std::{collections::BTreeSet, ops::Range};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::{PlayerId, clean_name, is_deceptive};

pub const MAX_TITLE: usize = 80;
pub const MAX_FOLDER: usize = 120;

/// Preferências do mestre, por caminho completo da pasta. Não fazem parte de DocView.
pub type FolderStyles = std::collections::BTreeMap<String, FolderStyle>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderStyle {
    pub icon: String,
    pub color: Option<[u8; 3]>,
}

/// Caracteres do texto de um documento.
pub const MAX_BODY: usize = 100_000;
pub const MAX_DOCS: usize = 2000;
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// Lado máximo de uma imagem, em pixels.
pub const MAX_IMAGE_SIDE: u32 = 8192;
/// O que aparece no lugar de um link para algo que o jogador não pode ver.
pub const HIDDEN_LINK: &str = "…";
const IMAGE_SCHEME: &str = "imagem:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DocId(pub u64);

/// O número é sorteado: conhecer um não ajuda a achar outro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ImageId(pub u64);

impl ImageId {
    /// Endereço para usar no texto: `![descrição](imagem:…)`.
    pub fn address(self) -> String {
        format!("{IMAGE_SCHEME}{:016x}", self.0)
    }

    pub fn from_address(text: &str) -> Option<Self> {
        let hex = text.trim().strip_prefix(IMAGE_SCHEME)?;
        (hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u64::from_str_radix(hex, 16).ok().map(Self))?
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Access {
    #[default]
    GmOnly,
    Players(BTreeSet<PlayerId>),
    Everyone,
}

impl Access {
    pub fn allows(&self, player: PlayerId) -> bool {
        match self {
            Self::GmOnly => false,
            Self::Players(chosen) => chosen.contains(&player),
            Self::Everyone => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    pub id: DocId,
    pub title: String,
    /// Caminho como `Vilões/Norte`. Nunca é enviado aos jogadores.
    pub folder: String,
    pub body: String,
    pub access: Access,
    pub updated: i64,
}

/// Tudo que um jogador recebe de um documento liberado.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DocView {
    pub id: DocId,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DocError {
    #[error("Escolha um título de 1 a {MAX_TITLE} caracteres.")]
    BadTitle,
    #[error("Já existe um documento com esse título.")]
    SameTitle,
    #[error("O nome da pasta é longo demais.")]
    BadFolder,
    #[error("O texto passou de {MAX_BODY} caracteres. Divida em dois documentos.")]
    TooLong,
    #[error("A sala chegou ao limite de {MAX_DOCS} documentos.")]
    TooMany,
    #[error("Este documento não existe mais.")]
    Unknown,
    #[error("A imagem precisa ser PNG ou JPEG.")]
    ImageKind,
    #[error("A imagem passa de {} MB ou de {MAX_IMAGE_SIDE} pixels de lado.", MAX_IMAGE_BYTES / 1024 / 1024)]
    ImageTooBig,
}

/// Título sem os sinais usados pelos links.
pub fn clean_title(raw: &str) -> Option<String> {
    let plain: String = raw.chars().filter(|c| !"[]|".contains(*c)).collect();
    clean_name(&plain, MAX_TITLE)
}

pub fn clean_folder(raw: &str) -> Result<String, DocError> {
    let parts: Vec<_> = raw
        .split(['/', '\\'])
        .filter_map(|p| clean_name(p, MAX_FOLDER))
        .collect();
    let folder = parts.join("/");
    if folder.chars().count() > MAX_FOLDER
        || (folder.is_empty() && raw.chars().count() > MAX_FOLDER)
    {
        return Err(DocError::BadFolder);
    }
    Ok(folder)
}

/// A própria pasta ou uma subpasta, com o separador entre os nomes.
pub fn in_folder(path: &str, folder: &str) -> bool {
    !folder.is_empty()
        && (path == folder
            || path
                .strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/')))
}

pub fn clean_body(raw: &str) -> Result<String, DocError> {
    let body: String = raw
        .chars()
        .filter(|c| matches!(c, '\n' | '\t') || !is_deceptive(*c))
        .collect();
    if body.chars().count() > MAX_BODY {
        Err(DocError::TooLong)
    } else {
        Ok(body)
    }
}

/// Compara sem maiúsculas nem acentos do português.
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

pub fn same_title(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// `[[Título]]` ou `[[Título|texto mostrado]]`, sempre em uma linha só.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link<'a> {
    pub range: Range<usize>,
    pub title: &'a str,
    pub text: Option<&'a str>,
}

/// Próximo link a partir de `from`. O leitor de Markdown e o filtro de permissões usam
/// esta mesma função, para nunca discordarem do que é um link.
pub fn next_link(body: &str, from: usize) -> Option<Link<'_>> {
    let mut at = from;
    loop {
        let start = at + body[at..].find("[[")?;
        let inner = start + 2;
        let end = body[inner..].find("]]").map(|e| inner + e)?;
        // O começo mais próximo do fim é o que vale: `[[a [[b]]` aponta para b.
        let start = start + body[start..end].rfind("[[").unwrap_or(0);
        let content = &body[start + 2..end];
        if content.contains('\n') || content.trim().is_empty() {
            at = end + 2;
            continue;
        }
        let (title, text) = match content.split_once('|') {
            Some((title, text)) => (title, Some(text.trim()).filter(|t| !t.is_empty())),
            None => (content, None),
        };
        return Some(Link {
            range: start..end + 2,
            title: title.trim(),
            text,
        });
    }
}

fn rewrite<'a>(body: &'a str, mut replace: impl FnMut(&Link<'a>) -> Option<String>) -> String {
    let mut out = String::with_capacity(body.len());
    let mut done = 0;
    while let Some(link) = next_link(body, done) {
        out.push_str(&body[done..link.range.start]);
        match replace(&link) {
            Some(text) => out.push_str(&text),
            None => out.push_str(&body[link.range.clone()]),
        }
        done = link.range.end;
    }
    out.push_str(&body[done..]);
    out
}

/// O documento como este jogador pode ver. Link para algo não liberado perde o título:
/// fica só o texto que o mestre escolheu mostrar, ou reticências.
pub fn view_for(doc: &Doc, player: PlayerId, all: &[&Doc]) -> Option<DocView> {
    if !doc.access.allows(player) {
        return None;
    }
    let open = |title: &str| {
        all.iter()
            .any(|d| d.access.allows(player) && same_title(&d.title, title))
    };
    let hide = |body: &str| {
        rewrite(body, |link| {
            (!open(link.title)).then(|| link.text.unwrap_or(HIDDEN_LINK).to_owned())
        })
    };
    // Tirar um link pode juntar colchetes e formar outro: repete até não mudar.
    let mut body = hide(&doc.body);
    loop {
        let next = hide(&body);
        if next == body {
            break;
        }
        body = next;
    }
    Some(DocView {
        id: doc.id,
        title: doc.title.clone(),
        body,
    })
}

/// Acompanha a troca de título nos links de outro documento.
pub fn rename_links(body: &str, old: &str, new: &str) -> Option<String> {
    let mut changed = false;
    let text = rewrite(body, |link| {
        same_title(link.title, old).then(|| {
            changed = true;
            match link.text {
                Some(text) => format!("[[{new}|{text}]]"),
                None => format!("[[{new}]]"),
            }
        })
    });
    changed.then_some(text)
}

/// Imagens citadas no texto.
pub fn images(body: &str) -> BTreeSet<ImageId> {
    body.match_indices(IMAGE_SCHEME)
        .filter_map(|(at, _)| ImageId::from_address(body.get(at..at + IMAGE_SCHEME.len() + 16)?))
        .collect()
}

/// Se o texto combina com a busca, um trecho em volta do achado. Título vale primeiro.
pub fn search(title: &str, body: &str, query: &str) -> Option<Option<String>> {
    let words = fold(query);
    let words: Vec<_> = words.split_whitespace().collect();
    let (title, folded) = (fold(title), fold(body));
    if words.is_empty() || words.iter().all(|w| title.contains(w)) {
        return Some(None);
    }
    if !words
        .iter()
        .all(|w| title.contains(w) || folded.contains(w))
    {
        return None;
    }
    let at = words.iter().find_map(|w| folded.find(w))?;
    // `fold` troca letra por letra, então a contagem de letras vale nos dois textos.
    let letters = folded[..at].chars().count();
    let before = letters.saturating_sub(24);
    let snippet: String = body
        .chars()
        .skip(before)
        .take(90)
        .map(|c| if c == '\n' { ' ' } else { c })
        .collect();
    Some(Some(format!(
        "{}{}…",
        if before > 0 { "…" } else { "" },
        snippet.trim()
    )))
}

/// Confere o tipo e o tamanho pelos bytes, sem confiar no nome do arquivo.
pub fn check_image(bytes: &[u8]) -> Result<(), DocError> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(DocError::ImageTooBig);
    }
    let (w, h) = image_size(bytes).ok_or(DocError::ImageKind)?;
    if w == 0 || h == 0 {
        Err(DocError::ImageKind)
    } else if w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
        Err(DocError::ImageTooBig)
    } else {
        Ok(())
    }
}

pub(crate) fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let number = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        return (bytes.get(12..16)? == b"IHDR").then_some((number(16)?, number(20)?));
    }
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let short = |at: usize| Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let mut at = 2;
    loop {
        while *bytes.get(at)? == 0xFF && *bytes.get(at + 1)? == 0xFF {
            at += 1;
        }
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        match bytes.get(at + 1)? {
            // Quadros SOF; C4, C8 e CC são tabelas.
            0xC0..=0xCF if !matches!(bytes[at + 1], 0xC4 | 0xC8 | 0xCC) => {
                return Some((short(at + 7)?.into(), short(at + 5)?.into()));
            }
            0xD9 | 0xDA => return None,
            _ => at += 2 + usize::from(short(at + 2)?.max(2)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANA: PlayerId = PlayerId([1; 32]);
    const BIA: PlayerId = PlayerId([2; 32]);

    fn doc(id: u64, title: &str, body: &str, access: Access) -> Doc {
        Doc {
            id: DocId(id),
            title: title.into(),
            folder: "Segredos".into(),
            body: body.into(),
            access,
            updated: 0,
        }
    }

    fn body_for(player: PlayerId, docs: &[Doc], index: usize) -> Option<String> {
        let all: Vec<_> = docs.iter().collect();
        view_for(&docs[index], player, &all).map(|v| v.body)
    }

    #[test]
    fn links_to_hidden_documents_lose_their_titles() {
        let docs = [
            doc(
                1,
                "Vila",
                "Vá ao [[Templo]], fuja de [[A Traição|alguém]] e de [[a traição]]. `[[A Traição]]` [[Nada]]",
                Access::Everyone,
            ),
            doc(2, "Templo", "x", Access::Players([ANA].into())),
            doc(3, "A Traição", "x", Access::GmOnly),
        ];
        assert_eq!(
            body_for(ANA, &docs, 0).unwrap(),
            "Vá ao [[Templo]], fuja de alguém e de …. `…` …"
        );
        assert_eq!(
            body_for(BIA, &docs, 0).unwrap(),
            "Vá ao …, fuja de alguém e de …. `…` …"
        );
        assert_eq!(body_for(BIA, &docs, 1), None);
        assert_eq!(body_for(ANA, &docs, 2), None);
    }

    #[test]
    fn nested_brackets_do_not_smuggle_titles() {
        for body in [
            "[[x [[Traição]]",
            "[[[[Traição]]]]",
            "[[a|[]][[Traição]]",
            "[[a|[[Traição]]]]",
            "[[[a|x]][Traição]]",
        ] {
            let docs = [
                doc(1, "Vila", body, Access::Everyone),
                doc(3, "Traição", "x", Access::GmOnly),
            ];
            let seen = body_for(ANA, &docs, 0).unwrap();
            assert!(!seen.contains("[[Traição"), "{body} virou {seen}");
            assert!(next_link(&seen, 0).is_none(), "{body} virou {seen}");
        }
    }

    #[test]
    fn renaming_updates_links() {
        assert_eq!(
            rename_links("[[vila]] e [[Vila|a aldeia]] e [[Outra]]", "Vila", "Porto").unwrap(),
            "[[Porto]] e [[Porto|a aldeia]] e [[Outra]]"
        );
        assert_eq!(rename_links("[[Outra]]", "Vila", "Porto"), None);
    }

    #[test]
    fn search_ignores_case_and_accents() {
        assert_eq!(search("Dragão", "", "dragao"), Some(None));
        let text = "Um texto comprido antes do achado, com a Princesa Élia no meio.";
        let found = search("Vila", text, "elia").unwrap().unwrap();
        assert!(found.contains("Princesa Élia"), "{found}");
        assert_eq!(search("Vila", text, "vila elia"), search("x", text, "elia"));
        assert_eq!(search("Vila", text, "orc"), None);
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_title(" A [[B|C]] ").as_deref(), Some("A BC"));
        assert_eq!(clean_title("[]"), None);
        assert_eq!(clean_folder(" Vilões / Norte//").unwrap(), "Vilões/Norte");
        assert!(clean_folder(&"a".repeat(200)).is_err());
        assert!(clean_body(&"a".repeat(MAX_BODY + 1)).is_err());
    }

    #[test]
    fn images_are_checked_by_content() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(40u32.to_be_bytes());
        png.extend(30u32.to_be_bytes());
        assert_eq!(check_image(&png), Ok(()));
        png[16] = 1;
        assert_eq!(check_image(&png), Err(DocError::ImageTooBig));
        let jpeg = b"\xFF\xD8\xFF\xE0\0\x04ab\xFF\xC0\0\x11\x08\0\x1E\0\x28";
        assert_eq!(image_size(jpeg), Some((40, 30)));
        assert_eq!(check_image(jpeg), Ok(()));
        for cut in 0..jpeg.len() {
            let _ = check_image(&jpeg[..cut]);
        }
        assert_eq!(check_image(b"<svg/>"), Err(DocError::ImageKind));
        assert_eq!(
            check_image(&vec![0; MAX_IMAGE_BYTES + 1]),
            Err(DocError::ImageTooBig)
        );

        let id = ImageId(0xAB);
        let body = format!("![m]({}) imagem:zz imagem:é", id.address());
        assert_eq!(images(&body), [id].into());
    }
}
