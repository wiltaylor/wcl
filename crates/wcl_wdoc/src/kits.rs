//! Kits: a folder that holds one design, and the `kit` block that names it.
//!
//! A site selects a kit with `kit = :name`. The kit's block then answers for
//! every setting the site leaves out, and what its folder declares ranks
//! between the author's own declarations and the library's.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use wcl_lang::{Block, Document};

use crate::render::{field_bool, field_symbol, field_utf8_list, label_string};

/// Whose declaration a block is, the winner first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    /// The document's own files.
    Author,
    /// The kit the site selects.
    Kit,
    /// The wdoc library.
    Library,
}

/// The kits a document imports, as one of its sites sees them.
#[derive(Default)]
pub(crate) struct Kits {
    /// Each kit's name and folder. A kit that shares the document's own
    /// folder has none, because it would claim the author's files.
    folders: Vec<(String, PathBuf)>,
    /// The kit the site selects.
    selected: Option<String>,
    /// Where the selected kit's own paths start.
    folder: Option<PathBuf>,
}

impl Kits {
    /// Read the document's `kit` blocks and the one `site` selects.
    /// `base_dir` is the folder of the document.
    pub(crate) fn read(
        doc: &Document,
        site: Option<&Block<'_>>,
        base_dir: Option<&Path>,
    ) -> Result<Self, String> {
        let mut kits = Kits {
            selected: site.and_then(|site| field_symbol(site, "kit")),
            ..Kits::default()
        };
        let base = base_dir.map(real_path);
        let mut names = Vec::new();
        for (origin, block) in doc.blocks_with_source() {
            if block.kind() != "kit" {
                continue;
            }
            let name = label_string(&block).unwrap_or_default();
            if names.contains(&name) {
                return Err(format!("the kit \"{name}\" is declared more than once"));
            }
            let folder = origin
                .and_then(Path::parent)
                .map_or_else(|| base.clone().unwrap_or_default(), real_path);
            if kits.selected.as_ref() == Some(&name) {
                kits.folder = Some(folder.clone());
            }
            if origin.is_some() && base.as_ref() != Some(&folder) {
                kits.folders.push((name.clone(), folder));
            }
            names.push(name);
        }
        if let Some(want) = &kits.selected
            && !names.contains(want)
        {
            let known = match names.is_empty() {
                true => "the document imports none".to_string(),
                false => format!("declared: {}", names.join(", ")),
            };
            return Err(format!("unknown kit \"{want}\" ({known})"));
        }
        Ok(kits)
    }

    /// The kit whose folder holds the file `origin`.
    pub(crate) fn owner(&self, origin: Option<&Path>) -> Option<&str> {
        if self.folders.is_empty() {
            return None;
        }
        let file = real_path(origin?);
        self.folders
            .iter()
            .filter(|(_, folder)| file.starts_with(folder))
            .max_by_key(|(_, folder)| folder.components().count())
            .map(|(name, _)| name.as_str())
    }

    /// How what the file `origin` declares ranks for the site: `None` when it
    /// belongs to a kit the site does not select.
    pub(crate) fn rank(&self, origin: Option<&Path>) -> Option<Rank> {
        if wcl_lang::is_system_source(origin) {
            return Some(Rank::Library);
        }
        match self.owner(origin) {
            None => Some(Rank::Author),
            Some(name) if Some(name) == self.selected.as_deref() => Some(Rank::Kit),
            Some(_) => None,
        }
    }

    /// The highest-ranked top-level block of a kind with a name.
    fn pick<'a>(&self, doc: &'a Document, kind: &str, name: &str) -> Option<Block<'a>> {
        doc.blocks_with_source()
            .filter(|(_, b)| b.kind() == kind && label_string(b).as_deref() == Some(name))
            .filter_map(|(origin, b)| Some((self.rank(origin)?, b)))
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, block)| block)
    }

    /// The template a site or a page names.
    pub(crate) fn template<'a>(&self, doc: &'a Document, name: &str) -> Option<Block<'a>> {
        self.pick(doc, "template", name)
    }

    /// Why `template` found nothing: the name is unknown, or it belongs to a
    /// kit that the site does not select.
    pub(crate) fn unknown_template(&self, doc: &Document, name: &str) -> String {
        let kit = doc
            .blocks_with_source()
            .filter(|(_, b)| b.kind() == "template" && label_string(b).as_deref() == Some(name))
            .find_map(|(origin, _)| self.owner(origin));
        match kit {
            Some(kit) => format!(
                "template \"{name}\" belongs to the kit \"{kit}\"; select it with `kit = :{kit}` \
                 on the site"
            ),
            None => format!("unknown template \"{name}\""),
        }
    }

    /// The folders the site copies into its output, each with the name it
    /// keeps there. The site's own come last, so its files win.
    pub(crate) fn assets(
        &self,
        site: &Block<'_>,
        base_dir: Option<&Path>,
    ) -> Vec<(PathBuf, String)> {
        let from = |block: &Block<'_>, folder: Option<&Path>| {
            field_utf8_list(block, "assets")
                .into_iter()
                .map(|entry| {
                    let source =
                        folder.map_or_else(|| PathBuf::from(&entry), |dir| dir.join(&entry));
                    (source, entry)
                })
                .collect::<Vec<_>>()
        };
        let mut out = site_kit(site)
            .map(|kit| from(&kit, self.folder.as_deref()))
            .unwrap_or_default();
        out.extend(from(site, base_dir));
        out
    }
}

/// `path` with links and `..` resolved, so two spellings of a folder compare.
fn real_path(path: &Path) -> PathBuf {
    let path = match path.as_os_str().is_empty() {
        true => Path::new("."),
        false => path,
    };
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// The `kit` block a site selects.
pub(crate) fn site_kit<'a>(site: &Block<'a>) -> Option<Block<'a>> {
    let name = field_symbol(site, "kit")?;
    site.doc()
        .blocks()
        .find(|b| b.kind() == "kit" && label_string(b).as_deref() == Some(name.as_str()))
}

/// A symbol setting of a site, or of its kit when the site leaves it out.
pub(crate) fn site_symbol(site: &Block<'_>, name: &str) -> Option<String> {
    field_symbol(site, name).or_else(|| field_symbol(&site_kit(site)?, name))
}

/// A switch of a site, or of its kit when the site leaves it out.
pub(crate) fn site_bool(site: &Block<'_>, name: &str) -> bool {
    field_bool(site, name)
        .or_else(|| field_bool(&site_kit(site)?, name))
        .unwrap_or(false)
}

/// A list setting of a site: the entries of its kit, then its own.
pub(crate) fn site_list(site: &Block<'_>, name: &str) -> Vec<String> {
    let mut out = site_kit(site)
        .map(|kit| field_utf8_list(&kit, name))
        .unwrap_or_default();
    out.extend(field_utf8_list(site, name));
    out
}

/// The site's `default_template` as the source writes it: `None` when neither
/// the site nor its kit has one, `Some(None)` when an expression computes it.
pub(crate) fn literal_default_template(site: &Block<'_>) -> Option<Option<String>> {
    let read = |block: &Block<'_>| {
        block
            .field("default_template")
            .map(|field| field.literal_symbol().map(str::to_string))
    };
    read(site).or_else(|| read(&site_kit(site)?))
}

/// The `output` blocks of a site: its own, then those of its kit for the
/// files the site does not write itself.
pub(crate) fn site_outputs<'a>(site: &Block<'a>) -> Vec<Block<'a>> {
    let read = |block: &Block<'a>| -> Vec<Block<'a>> {
        block.blocks().filter(|b| b.kind() == "output").collect()
    };
    let mut out = read(site);
    let own: HashSet<_> = out.iter().filter_map(label_string).collect();
    if let Some(kit) = site_kit(site) {
        out.extend(
            read(&kit)
                .into_iter()
                .filter(|b| label_string(b).is_none_or(|path| !own.contains(&path))),
        );
    }
    out
}
