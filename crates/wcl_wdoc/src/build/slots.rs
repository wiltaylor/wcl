//! The slot contract: what a template or component declares, checked
//! against what its caller fills in.

use std::collections::{BTreeMap, HashSet};

use wcl_lang::ast::control::ELSE_KIND;
use wcl_lang::{Block, DeclName, Document, TypeRef};

use super::check::BuildError;
use super::sites::{SiteSpec, block_in_site, page_name};
use crate::kits::literal_default_template;
use crate::pages::{is_page, type_template};
use crate::render::{MAX_LOWER_DEPTH, expand_generator, is_generator, label_string};

#[derive(Clone)]
/// One `slot` a template declares: its name and the declaring block,
/// kept so a fill can be checked against the slot's declared type.
pub(super) struct DeclaredSlot<'a> {
    /// The slot name, from the block's inline label.
    pub(super) name: String,
    /// The `slot` block itself.
    pub(super) declaration: Block<'a>,
}

/// Every `slot` a template declares, in source order.
pub(super) fn declared_slots<'a>(template: &Block<'a>) -> Vec<DeclaredSlot<'a>> {
    template
        .blocks()
        .filter(|block| block.kind() == "slot")
        .filter_map(|declaration| {
            label_string(&declaration).map(|name| DeclaredSlot { name, declaration })
        })
        .collect()
}

/// Whether these slots make the template a *collection* template —
/// a repeated `content` slot, which is what turns one template into
/// one page per member.
pub(super) fn declares_collection(slots: &[DeclaredSlot<'_>]) -> bool {
    slots
        .iter()
        .any(|slot| slot.name == "content" && slot.declaration.slot_repeated())
}

/// Check the page/layout side of the slot contract before rendering. The
/// selected template is the page's literal override or the site's default;
/// a page whose template cannot be resolved is left quiet, because a false
/// positive is worse than deferring the check to render.
pub(super) fn validate_slot_contracts(
    doc: &Document,
    spec: &SiteSpec<'_>,
) -> Result<(), BuildError> {
    validate_component_slot_contracts(doc)?;
    let global_slot_names: HashSet<String> = doc
        .blocks()
        .filter(|block| block.kind() == "template")
        .flat_map(|template| declared_slots(&template))
        .map(|slot| slot.name)
        .collect();
    let site_slot_names = site_declared_slot_names(doc, spec);
    let mut validated_collection_templates = HashSet::new();
    if let Some(template_name) = spec
        .block
        .as_ref()
        .and_then(|site| literal_default_template(site).flatten())
        && let Some(template) = spec.kits.template(doc, &template_name)
    {
        let slots = declared_slots(&template);
        if declares_collection(&slots) {
            validate_collection_site_slots(spec, &template_name, &slots)?;
            validated_collection_templates.insert(template_name);
        }
    }

    // Root repeater-generated pages deliberately stay quiet: their layout
    // pairing is dynamic. Direct authored pages are checked once each, while
    // repeaters *inside* a page are inspected structurally as possible fills.
    let authored_pages: Vec<Block<'_>> = doc
        .blocks()
        .filter(is_page)
        .filter(|page| block_in_site(page, spec.name.as_deref()))
        .collect();
    for page in &authored_pages {
        let template_name = if let Some(field) = page.field("template") {
            let Some(name) = field.literal_symbol() else {
                continue;
            };
            name.to_string()
        } else if let Some(name) = type_template(page) {
            name
        } else if let Some(name) = spec.block.as_ref().and_then(literal_default_template) {
            let Some(name) = name else {
                continue;
            };
            name
        } else {
            continue;
        };
        let Some(template) = spec.kits.template(doc, &template_name) else {
            continue; // the existing unknown-template diagnostic owns this case
        };
        let declared = declared_slots(&template);
        if let Some(slot) = declared.iter().find(|slot| {
            slot.name == "content"
                && !matches!(
                    slot.declaration.slot_type_ref(),
                    Some(TypeRef::Named { path, .. })
                        if path.last().is_some_and(|name| name == "content")
                )
        }) {
            return Err(BuildError::BadPage(format!(
                "template `{template_name}`: reserved slot `content` must have a `content` type, found `{}`",
                slot.declaration
                    .slot_type_ref()
                    .map_or_else(|| "unknown".to_string(), ToString::to_string)
            )));
        }
        let collection = declares_collection(&declared);
        if collection
            && spec
                .block
                .as_ref()
                .and_then(|site| literal_default_template(site).flatten())
                .as_ref()
                != Some(&template_name)
        {
            let page_name = page_name(page).unwrap_or_else(|| "<unnamed>".to_string());
            return Err(BuildError::BadPage(format!(
                "page `{page_name}` selects collection template `{template_name}`, but collection templates must be selected by the site"
            )));
        }
        if collection && validated_collection_templates.insert(template_name.clone()) {
            validate_collection_site_slots(spec, &template_name, &declared)?;
        }
        let slots: Vec<_> = declared
            .into_iter()
            .filter(|slot| !collection || slot.declaration.slot_repeated())
            .collect();
        let slot_names: HashSet<&str> = slots.iter().map(|slot| slot.name.as_str()).collect();
        let page_name = page_name(page).unwrap_or_else(|| "<unnamed>".to_string());
        let mut fills: BTreeMap<String, usize> = BTreeMap::new();
        let mut fill_children: BTreeMap<String, Vec<Block<'_>>> = BTreeMap::new();
        let mut implicit_content = false;
        let mut content_children = Vec::new();

        for child in page.blocks() {
            if is_generator(child.kind()) {
                let mut possible_fills = Vec::new();
                let mut possible_content = false;
                collect_possible_page_items(
                    &child,
                    &global_slot_names,
                    &mut possible_fills,
                    &mut possible_content,
                );
                for fill in possible_fills {
                    record_slot_fill(
                        &fill,
                        &slot_names,
                        &site_slot_names,
                        &global_slot_names,
                        &page_name,
                        &template_name,
                        &mut fills,
                        &mut fill_children,
                    )?;
                }
                if possible_content {
                    implicit_content = true;
                    content_children.push(child.clone());
                }
                continue;
            }
            if !record_slot_fill(
                &child,
                &slot_names,
                &site_slot_names,
                &global_slot_names,
                &page_name,
                &template_name,
                &mut fills,
                &mut fill_children,
            )? {
                implicit_content = true;
                content_children.push(child.clone());
            }
        }
        if implicit_content {
            if !slot_names.contains("content") {
                return Err(BuildError::BadPage(format!(
                    "page `{page_name}` has loose content, but template `{template_name}` does not declare the reserved `content` slot"
                )));
            }
            *fills.entry("content".to_string()).or_default() += 1;
            fill_children.insert("content".to_string(), content_children);
        }

        if let Some((name, _)) = fills.iter().find(|(_, count)| **count > 1) {
            return Err(BuildError::BadPage(format!(
                "page `{page_name}` fills slot `{name}` more than once"
            )));
        }

        for slot in slots {
            let required =
                !slot.declaration.slot_optional() && slot.declaration.field("default").is_none();
            if required && !fills.contains_key(&slot.name) {
                return Err(BuildError::BadPage(format!(
                    "page `{page_name}`: required slot `{}` is unfilled for template `{template_name}`",
                    slot.name
                )));
            }
            let Some(accepted) = slot.declaration.slot_type_ref().and_then(|ty| match ty {
                TypeRef::Named { path, args }
                    if path.last().is_some_and(|name| name == "content") =>
                {
                    args.first()
                }
                _ => None,
            }) else {
                continue;
            };
            let Some(children) = fill_children.get(&slot.name) else {
                continue;
            };
            for child in children {
                let contextual = child
                    .decorators()
                    .any(|decorator| decorator.name() == "contextual");
                if contextual || block_matches_accepted_type(child, accepted) {
                    continue;
                }
                return Err(BuildError::BadPage(format!(
                    "page `{page_name}`: slot `{}` accepts `{accepted}`, but found `{}`",
                    slot.name,
                    child.kind()
                )));
            }
        }
    }
    Ok(())
}

/// Check that a collection site fills only slots its template
/// declares, and fills every one the template requires.
pub(super) fn validate_collection_site_slots(
    spec: &SiteSpec<'_>,
    template_name: &str,
    slots: &[DeclaredSlot<'_>],
) -> Result<(), BuildError> {
    let site_slots: Vec<&DeclaredSlot<'_>> = slots
        .iter()
        .filter(|slot| !slot.declaration.slot_repeated())
        .collect();
    let names: HashSet<&str> = site_slots.iter().map(|slot| slot.name.as_str()).collect();
    let mut fills: BTreeMap<String, usize> = BTreeMap::new();
    let mut fill_children: BTreeMap<String, Vec<Block<'_>>> = BTreeMap::new();
    let mut loose_content = Vec::new();

    if let Some(site) = &spec.block {
        for child in site.blocks() {
            if names.contains(child.kind()) {
                *fills.entry(child.kind().to_string()).or_default() += 1;
                fill_children
                    .entry(child.kind().to_string())
                    .or_default()
                    .extend(child.blocks());
            } else if child
                .schema()
                .is_some_and(|schema| schema.is_descendant_of("wdoc.ContentBlock"))
            {
                loose_content.push(child);
            }
        }
    }
    if !loose_content.is_empty() {
        if !names.contains("content") {
            return Err(BuildError::BadPage(format!(
                "site has loose content, but collection template `{template_name}` does not declare a non-repeated `content` slot"
            )));
        }
        *fills.entry("content".to_string()).or_default() += 1;
        fill_children.insert("content".to_string(), loose_content);
    }
    if let Some((name, _)) = fills.iter().find(|(_, count)| **count > 1) {
        return Err(BuildError::BadPage(format!(
            "site fills slot `{name}` more than once"
        )));
    }
    for slot in site_slots {
        let required =
            !slot.declaration.slot_optional() && slot.declaration.field("default").is_none();
        if required && !fills.contains_key(&slot.name) {
            return Err(BuildError::BadPage(format!(
                "site: required slot `{}` is unfilled for collection template `{template_name}`",
                slot.name
            )));
        }
        let Some(accepted) = slot.declaration.slot_type_ref().and_then(|ty| match ty {
            TypeRef::Named { path, args } if path.last().is_some_and(|name| name == "content") => {
                args.first()
            }
            _ => None,
        }) else {
            continue;
        };
        for child in fill_children.get(&slot.name).into_iter().flatten() {
            if !block_matches_accepted_type(child, accepted) {
                return Err(BuildError::BadPage(format!(
                    "site: slot `{}` accepts `{accepted}`, but found `{}`",
                    slot.name,
                    child.kind()
                )));
            }
        }
    }
    Ok(())
}

/// Every slot name the site's template declares.
pub(super) fn site_declared_slot_names(doc: &Document, spec: &SiteSpec<'_>) -> HashSet<String> {
    let mut templates = HashSet::new();
    if let Some(name) = spec
        .block
        .as_ref()
        .and_then(|site| literal_default_template(site).flatten())
    {
        templates.insert(name);
    }
    for page in &spec.pages {
        let own = page.field("template");
        let own = own.as_ref().and_then(|field| field.literal_symbol());
        templates.extend(own.map(str::to_string).or_else(|| type_template(page)));
    }
    templates
        .into_iter()
        .filter_map(|name| spec.kits.template(doc, &name))
        .flat_map(|template| declared_slots(&template))
        .map(|slot| slot.name)
        .collect()
}

/// Check named content holes on component instances using the declaring
/// component as the scope. Scalar parameters remain owned by the generic
/// `@declares_kind` schema; this is the content half whose bare wrapper names
/// cannot be represented by a document-global block schema.
pub(super) fn validate_component_slot_contracts(doc: &Document) -> Result<(), BuildError> {
    fn visit(doc: &Document, block: &Block<'_>, depth: usize) -> Result<(), BuildError> {
        if depth > MAX_LOWER_DEPTH {
            return Ok(());
        }
        if let Some(def) = doc.kind_declarer(block.kind()) {
            let slots: Vec<DeclaredSlot<'_>> = declared_slots(&def)
                .into_iter()
                .filter(|slot| {
                    matches!(
                        slot.declaration.slot_type_ref(),
                        Some(TypeRef::Named { path, .. })
                            if path.last().is_some_and(|name| name == "content")
                    )
                })
                .collect();
            if !slots.is_empty() {
                let names: HashSet<&str> = slots.iter().map(|slot| slot.name.as_str()).collect();
                let mut fills: BTreeMap<String, usize> = BTreeMap::new();
                let mut fill_children: BTreeMap<String, Vec<Block<'_>>> = BTreeMap::new();
                let mut loose = Vec::new();
                for child in block.blocks() {
                    if names.contains(child.kind()) {
                        *fills.entry(child.kind().to_string()).or_default() += 1;
                        fill_children
                            .entry(child.kind().to_string())
                            .or_default()
                            .extend(child.blocks());
                    } else {
                        loose.push(child);
                    }
                }
                if names.contains("content") && !loose.is_empty() {
                    *fills.entry("content".to_string()).or_default() += 1;
                    fill_children.insert("content".to_string(), loose.clone());
                }
                if let Some((name, _)) = fills.iter().find(|(_, count)| **count > 1) {
                    return Err(BuildError::BadPage(format!(
                        "component `{}` fills slot `{name}` more than once",
                        block.kind()
                    )));
                }
                for slot in &slots {
                    let required = !slot.declaration.slot_optional()
                        && slot.declaration.field("default").is_none();
                    if required && !fills.contains_key(&slot.name) {
                        return Err(BuildError::BadPage(format!(
                            "component `{}`: required slot `{}` is unfilled",
                            block.kind(),
                            slot.name
                        )));
                    }
                    let Some(accepted) = slot.declaration.slot_type_ref().and_then(|ty| match ty {
                        TypeRef::Named { path, args }
                            if path.last().is_some_and(|name| name == "content") =>
                        {
                            args.first()
                        }
                        _ => None,
                    }) else {
                        continue;
                    };
                    for child in fill_children.get(&slot.name).into_iter().flatten() {
                        if !child.is_contextual() && !block_matches_accepted_type(child, accepted) {
                            return Err(BuildError::BadPage(format!(
                                "component `{}`: slot `{}` accepts `{accepted}`, but found `{}`",
                                block.kind(),
                                slot.name,
                                child.kind()
                            )));
                        }
                    }
                }
                for child in block.blocks() {
                    if names.contains(child.kind()) {
                        for nested in child.blocks() {
                            visit(doc, &nested, depth + 1)?;
                        }
                    } else {
                        visit(doc, &child, depth + 1)?;
                    }
                }
                return Ok(());
            }
        }
        for child in block.blocks() {
            visit(doc, &child, depth + 1)?;
        }
        Ok(())
    }

    for root in doc.blocks() {
        if is_page(&root) || is_generator(root.kind()) {
            visit(doc, &root, 0)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
/// Record one slot fill, rejecting a second fill of a slot that is
/// not declared repeated.
pub(super) fn record_slot_fill<'a>(
    fill: &Block<'a>,
    slot_names: &HashSet<&str>,
    site_slot_names: &HashSet<String>,
    global_slot_names: &HashSet<String>,
    page_name: &str,
    template_name: &str,
    fills: &mut BTreeMap<String, usize>,
    fill_children: &mut BTreeMap<String, Vec<Block<'a>>>,
) -> Result<bool, BuildError> {
    let name = fill.kind();
    if slot_names.contains(name) {
        *fills.entry(name.to_string()).or_default() += 1;
        fill_children
            .entry(name.to_string())
            .or_default()
            .extend(fill.blocks());
        return Ok(true);
    }
    if fill.is_conditional() && !site_slot_names.contains(name) {
        return Err(BuildError::BadPage(format!(
            "page `{page_name}` conditionally fills slot `{name}`, but no layout used by this site declares it"
        )));
    }
    if site_slot_names.contains(name) {
        if fill.is_conditional() {
            return Ok(true); // author requested that this absent fill be dropped
        }
        return Err(BuildError::BadPage(format!(
            "page `{page_name}` fills slot `{name}`, but template `{template_name}` does not declare it"
        )));
    }
    if global_slot_names.contains(name) {
        return Err(BuildError::BadPage(format!(
            "page `{page_name}` fills slot `{name}`, but no layout used by this site declares it"
        )));
    }
    Ok(false)
}

/// Classify authored sites inside a repeater without evaluating its data.
/// Each named fill remains one possible fill regardless of iteration count;
/// any other generated block is possible implicit `content`.
pub(super) fn collect_possible_page_items<'a>(
    block: &Block<'a>,
    global_slot_names: &HashSet<String>,
    fills: &mut Vec<Block<'a>>,
    has_content: &mut bool,
) {
    for child in block.blocks() {
        if child.kind() == ELSE_KIND {
            // Only one branch of an `if` gives its fills.
            let mut otherwise = Vec::new();
            collect_possible_page_items(&child, global_slot_names, &mut otherwise, has_content);
            otherwise.retain(|fill| fills.iter().all(|f| f.kind() != fill.kind()));
            fills.append(&mut otherwise);
        } else if is_generator(child.kind()) {
            collect_possible_page_items(&child, global_slot_names, fills, has_content);
        } else if global_slot_names.contains(child.kind()) {
            fills.push(child);
        } else {
            *has_content = true;
        }
    }
}

/// Expand page-level repeaters before routing their generated blocks into
/// slots. Component instances stay intact — they are ordinary content
/// handles whose own expansion happens only when the template places them.
pub(super) fn expand_page_repeaters<'a>(block: Block<'a>, out: &mut Vec<Block<'a>>) {
    if is_generator(block.kind()) {
        for generated in expand_generator(&block) {
            expand_page_repeaters(generated, out);
        }
    } else {
        out.push(block);
    }
}

/// Whether a block satisfies a slot's declared type, following the
/// `extends` chain and accepting any variant of a declared union.
pub(super) fn block_matches_accepted_type(block: &Block<'_>, accepted: &TypeRef) -> bool {
    let TypeRef::Named { path, .. } = accepted else {
        return true; // stay conservative for a type shape wdoc cannot classify
    };
    let expected = path.join(".");
    let Some(last) = path.last() else {
        return true;
    };
    block.schema().is_some_and(|schema| {
        schema.name() == last
            || schema.is_descendant_of(&expected)
            || (path.len() == 1 && schema.is_descendant_of(&format!("wdoc.{expected}")))
    })
}
