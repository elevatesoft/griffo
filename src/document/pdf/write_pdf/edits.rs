use std::collections::{BTreeMap, BTreeSet};

use super::{Dict, Graph, Id, Result, SaveError, Value};

pub(super) fn delete_pages(
    graph: &mut Graph<'_>,
    keep: &[usize],
    total: usize,
) -> Result<BTreeSet<Id>> {
    let root = graph.root;
    let mut catalog = graph.dict(root)?.clone();
    let pages = catalog
        .get(b"Pages".as_slice())
        .and_then(Value::id)
        .ok_or(SaveError::Damaged)?;
    let mut tree = PageTree {
        keep,
        seen: BTreeSet::new(),
        all: Vec::new(),
        forbidden: BTreeSet::new(),
        removed_pages: BTreeSet::new(),
        removed_annotations: BTreeSet::new(),
        removed_structure_keys: BTreeSet::new(),
    };
    if tree.prune(graph, pages, None, 0)? != keep.len() || tree.all.len() != total {
        return Err(SaveError::Damaged);
    }
    if tree.removed_pages.is_empty() {
        return Ok(tree.forbidden);
    }
    let mut removed_names = BTreeSet::new();
    prune_destinations(graph, &mut catalog, &tree.removed_pages, &mut removed_names)?;
    let destinations = Destinations {
        pages: &tree.removed_pages,
        names: &removed_names,
    };
    if let Some(action) = catalog.get(b"OpenAction".as_slice()) {
        let deleted = if matches!(graph.resolve(action)?, Value::Dict(_)) {
            destinations.action_deleted(graph, action)?
        } else {
            destinations.points_to_deleted(graph, action)?
        };
        if deleted {
            catalog.remove(b"OpenAction".as_slice());
        }
    }
    if let Some(outline) = catalog.get(b"Outlines".as_slice()).and_then(Value::id) {
        let mut seen = BTreeSet::new();
        prune_outline(graph, outline, &destinations, &mut seen, 0)?;
    }
    for &index in keep {
        prune_page_links(graph, tree.all[index], &destinations)?;
    }
    if let Some(form) = catalog.get(b"AcroForm".as_slice()).cloned() {
        let mut fields = as_dict(graph.resolve(&form)?)?.clone();
        if fields.contains_key(b"XFA".as_slice()) {
            return Err(SaveError::Xfa);
        }
        let mut removed_fields = tree.removed_annotations.clone();
        if let Some(roots) = fields.get(b"Fields".as_slice()) {
            let children = array(graph, roots)?.to_vec();
            let mut seen = BTreeSet::new();
            let kept = prune_fields(graph, &children, &mut seen, &mut removed_fields, 0)?;
            if kept != children {
                fields.insert(b"Fields".to_vec(), Value::Array(kept));
            }
        }
        if let Some(order) = fields.get(b"CO".as_slice()) {
            let old = array(graph, order)?;
            let new = remove_references(old, &removed_fields);
            if new != old {
                fields.insert(b"CO".to_vec(), Value::Array(new));
            }
        }
        tree.forbidden.extend(removed_fields);
        replace_dict(graph, &mut catalog, b"AcroForm", &form, fields)?;
    }
    if let Some(labels) = catalog.get(b"PageLabels".as_slice()).cloned() {
        let label_tree = number_tree(graph, &labels)?;
        let nums = kept_labels(graph, &label_tree, keep)?;
        let previous = as_dict(graph.resolve(&labels)?)?;
        let mut new = previous.clone();
        new.remove(b"Kids".as_slice());
        new.remove(b"Limits".as_slice());
        new.insert(b"Nums".to_vec(), Value::Array(nums));
        replace_dict(graph, &mut catalog, b"PageLabels", &labels, new)?;
    }
    if let Some(structure) = catalog
        .get(b"StructTreeRoot".as_slice())
        .and_then(Value::id)
    {
        prune_structure(graph, structure, &mut tree)?;
    }
    graph.set(root, Value::Dict(catalog))?;
    Ok(tree.forbidden)
}

struct PageTree<'a> {
    keep: &'a [usize],
    seen: BTreeSet<Id>,
    all: Vec<Id>,
    forbidden: BTreeSet<Id>,
    removed_pages: BTreeSet<Id>,
    removed_annotations: BTreeSet<Id>,
    removed_structure_keys: BTreeSet<i64>,
}

impl PageTree<'_> {
    fn prune(
        &mut self,
        graph: &mut Graph<'_>,
        id: Id,
        parent: Option<Id>,
        depth: usize,
    ) -> Result<usize> {
        if depth == 64 || !self.seen.insert(id) {
            return Err(SaveError::Damaged);
        }
        let mut node = graph.dict(id)?.clone();
        if parent.is_some() && node.get(b"Parent".as_slice()).and_then(Value::id) != parent {
            return Err(SaveError::Damaged);
        }
        let typ = node.get(b"Type".as_slice()).ok_or(SaveError::Damaged)?;
        if typ.is_name(b"Page") {
            let index = self.all.len();
            self.all.push(id);
            if self.keep.binary_search(&index).is_ok() {
                return Ok(1);
            }
            self.forbidden.insert(id);
            self.removed_pages.insert(id);
            collect_structure_key(
                graph,
                &node,
                b"StructParents",
                &mut self.removed_structure_keys,
            )?;
            if let Some(annotations) = node.get(b"Annots".as_slice()) {
                for annotation in array(graph, annotations)? {
                    if let Some(id) = annotation.id() {
                        self.removed_annotations.insert(id);
                    }
                    collect_structure_key(
                        graph,
                        as_dict(graph.resolve(annotation)?)?,
                        b"StructParent",
                        &mut self.removed_structure_keys,
                    )?;
                }
            }
            return Ok(0);
        }
        if !typ.is_name(b"Pages") {
            return Err(SaveError::Damaged);
        }
        let kids_value = node
            .get(b"Kids".as_slice())
            .ok_or(SaveError::Damaged)?
            .clone();
        let kids = array(graph, &kids_value)?.to_vec();
        let mut children = Vec::new();
        let mut total = 0;
        let original_start = self.all.len();
        for kid in &kids {
            let child = kid.id().ok_or(SaveError::Damaged)?;
            let count = self.prune(graph, child, Some(id), depth + 1)?;
            if count > 0 {
                children.push(kid.clone());
                total += count;
            }
        }
        let original = self.all.len() - original_start;
        if node.get(b"Count".as_slice()).and_then(Value::integer) != Some(original as i64) {
            return Err(SaveError::Damaged);
        }
        if total == 0 {
            self.forbidden.insert(id);
        } else if total != original {
            if children != kids {
                node.insert(b"Kids".to_vec(), Value::Array(children));
            }
            node.insert(b"Count".to_vec(), Value::Integer(total as i64));
            graph.set(id, Value::Dict(node))?;
        }
        Ok(total)
    }
}

fn as_dict<'a, 'b>(value: &'b Value<'a>) -> Result<&'b Dict<'a>> {
    let Value::Dict(dict) = value else {
        return Err(SaveError::Damaged);
    };
    Ok(dict)
}

fn array<'a, 'b>(graph: &'b Graph<'a>, value: &'b Value<'a>) -> Result<&'b [Value<'a>]> {
    let Value::Array(items) = graph.resolve(value)? else {
        return Err(SaveError::Damaged);
    };
    Ok(items)
}

fn replace_dict<'a>(
    graph: &mut Graph<'a>,
    parent: &mut Dict<'a>,
    key: &[u8],
    original: &Value<'a>,
    dict: Dict<'a>,
) -> Result<()> {
    if let Some(id) = original.id() {
        graph.set(id, Value::Dict(dict))
    } else {
        parent.insert(key.to_vec(), Value::Dict(dict));
        Ok(())
    }
}

fn pairs<'a, 'b>(
    graph: &'b Graph<'a>,
    node: &'b Value<'a>,
    key: &[u8],
    seen: &mut BTreeSet<Id>,
    output: &mut Vec<(&'b Value<'a>, &'b Value<'a>)>,
    depth: usize,
) -> Result<()> {
    if depth == 64 || node.id().is_some_and(|id| !seen.insert(id)) {
        return Err(SaveError::Damaged);
    }
    let dict = as_dict(graph.resolve(node)?)?;
    if let Some(list) = dict.get(key) {
        let (entries, remainder) = array(graph, list)?.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(SaveError::Damaged);
        }
        output.extend(entries.iter().map(|[key, value]| (key, value)));
    }
    if let Some(kids) = dict.get(b"Kids".as_slice()) {
        for child in array(graph, kids)? {
            pairs(graph, child, key, seen, output, depth + 1)?;
        }
    }
    Ok(())
}

fn number_tree<'a>(graph: &Graph<'a>, value: &Value<'a>) -> Result<BTreeMap<i64, Value<'a>>> {
    let mut entries = Vec::new();
    pairs(graph, value, b"Nums", &mut BTreeSet::new(), &mut entries, 0)?;
    let mut values = BTreeMap::new();
    for (key, value) in entries {
        let key = key.integer().ok_or(SaveError::Damaged)?;
        if key < 0 || values.insert(key, value.clone()).is_some() {
            return Err(SaveError::Damaged);
        }
    }
    Ok(values)
}

fn kept_labels<'a>(
    graph: &Graph<'a>,
    labels: &BTreeMap<i64, Value<'a>>,
    keep: &[usize],
) -> Result<Vec<Value<'a>>> {
    let mut result = Vec::new();
    let mut previous: Option<(i64, i64, i64)> = None;
    for (page, &old) in keep.iter().enumerate() {
        let old = old as i64;
        let (start, source) = labels
            .range(..=old)
            .next_back()
            .map_or((0, None), |(&n, v)| (n, Some(v)));
        let mut label = if let Some(source) = source {
            as_dict(graph.resolve(source)?)?.clone()
        } else {
            Dict::from([(b"S".to_vec(), Value::Atom(b"/D"))])
        };
        let base = label
            .get(b"St".as_slice())
            .map(|v| graph.resolve(v)?.integer().ok_or(SaveError::Damaged))
            .transpose()?
            .unwrap_or(1);
        let serial = base.checked_add(old - start).ok_or(SaveError::Damaged)?;
        let numbered = label.contains_key(b"S".as_slice());
        if previous.is_none_or(|(prior_start, prior_old, prior_serial)| {
            start != prior_start || (numbered && prior_old + 1 != old && prior_serial + 1 != serial)
        }) {
            if numbered && old != start {
                label.insert(b"St".to_vec(), Value::Integer(serial));
            }
            result.extend([Value::Integer(page as i64), Value::Dict(label)]);
        }
        previous = Some((start, old, serial));
    }
    Ok(result)
}

struct Destinations<'a> {
    pages: &'a BTreeSet<Id>,
    names: &'a BTreeSet<Vec<u8>>,
}

impl Destinations<'_> {
    fn points_to_deleted(&self, graph: &Graph<'_>, value: &Value<'_>) -> Result<bool> {
        self.target(graph, value, 0)
    }

    fn target(&self, graph: &Graph<'_>, value: &Value<'_>, depth: usize) -> Result<bool> {
        if depth == 16 {
            return Err(SaveError::Damaged);
        }
        let value = graph.resolve(value)?;
        Ok(match value {
            Value::Array(items) => items
                .first()
                .and_then(Value::id)
                .is_some_and(|id| self.pages.contains(&id)),
            Value::Dict(dict) => match dict.get(b"D".as_slice()) {
                Some(value) => self.target(graph, value, depth + 1)?,
                None => false,
            },
            atom => atom.key().is_some_and(|name| self.names.contains(&name)),
        })
    }

    fn action_deleted(&self, graph: &Graph<'_>, value: &Value<'_>) -> Result<bool> {
        let Value::Dict(action) = graph.resolve(value)? else {
            return Ok(false);
        };
        if action
            .get(b"S".as_slice())
            .is_some_and(|v| v.is_name(b"GoTo"))
            && let Some(dest) = action.get(b"D".as_slice())
        {
            return self.points_to_deleted(graph, dest);
        }
        Ok(false)
    }

    fn clear(&self, graph: &Graph<'_>, dict: &mut Dict<'_>) -> Result<bool> {
        let mut removed = false;
        if let Some(dest) = dict.get(b"Dest".as_slice())
            && self.points_to_deleted(graph, dest)?
        {
            dict.remove(b"Dest".as_slice());
            removed = true;
        }
        if let Some(action) = dict.get(b"A".as_slice())
            && self.action_deleted(graph, action)?
        {
            dict.remove(b"A".as_slice());
            removed = true;
        }
        Ok(removed)
    }
}

fn prune_destinations<'a>(
    graph: &mut Graph<'a>,
    catalog: &mut Dict<'a>,
    pages: &BTreeSet<Id>,
    removed: &mut BTreeSet<Vec<u8>>,
) -> Result<()> {
    let empty = BTreeSet::new();
    let targets = Destinations {
        pages,
        names: &empty,
    };
    if let Some(legacy) = catalog.get(b"Dests".as_slice()).cloned() {
        let mut dict = as_dict(graph.resolve(&legacy)?)?.clone();
        let keys: Vec<_> = dict.keys().cloned().collect();
        for key in keys {
            if targets.points_to_deleted(graph, &dict[&key])? {
                dict.remove(&key);
                removed.insert(key);
            }
        }
        replace_dict(graph, catalog, b"Dests", &legacy, dict)?;
    }
    if let Some(original) = catalog.get(b"Names".as_slice()).cloned() {
        let mut names = as_dict(graph.resolve(&original)?)?.clone();
        if let Some(dests) = names.get(b"Dests".as_slice()).cloned() {
            let mut all = Vec::new();
            pairs(graph, &dests, b"Names", &mut BTreeSet::new(), &mut all, 0)?;
            let mut kept = Vec::new();
            let mut changed = false;
            for (key, value) in all {
                if targets.points_to_deleted(graph, value)? {
                    removed.insert(key.key().ok_or(SaveError::Damaged)?);
                    changed = true;
                } else {
                    kept.extend([key.clone(), value.clone()]);
                }
            }
            if changed {
                let mut dict = as_dict(graph.resolve(&dests)?)?.clone();
                dict.remove(b"Kids".as_slice());
                dict.remove(b"Limits".as_slice());
                dict.insert(b"Names".to_vec(), Value::Array(kept));
                replace_dict(graph, &mut names, b"Dests", &dests, dict)?;
                replace_dict(graph, catalog, b"Names", &original, names)?;
            }
        }
    }
    Ok(())
}

fn prune_page_links(graph: &mut Graph<'_>, id: Id, destinations: &Destinations<'_>) -> Result<()> {
    let mut page = graph.dict(id)?.clone();
    let Some(value) = page.get(b"Annots".as_slice()).cloned() else {
        return Ok(());
    };
    let mut list = array(graph, &value)?.to_vec();
    let mut changed = false;
    for annotation in &mut list {
        let mut dict = as_dict(graph.resolve(annotation)?)?.clone();
        if dict
            .get(b"Subtype".as_slice())
            .is_some_and(|v| v.is_name(b"Link"))
            && destinations.clear(graph, &mut dict)?
        {
            if let Some(id) = annotation.id() {
                graph.set(id, Value::Dict(dict))?;
            } else {
                *annotation = Value::Dict(dict);
                changed = true;
            }
        }
    }
    if changed {
        page.insert(b"Annots".to_vec(), Value::Array(list));
        graph.set(id, Value::Dict(page))?;
    }
    Ok(())
}

fn prune_outline(
    graph: &mut Graph<'_>,
    id: Id,
    targets: &Destinations<'_>,
    seen: &mut BTreeSet<Id>,
    depth: usize,
) -> Result<()> {
    let mut parent = graph.dict(id)?.clone();
    let (children, changed) = outline_children(graph, &parent, targets, seen, depth)?;
    if changed {
        set_outline_children(graph, id, &mut parent, &children)?;
        graph.set(id, Value::Dict(parent))?;
    }
    Ok(())
}

fn outline_children(
    graph: &mut Graph<'_>,
    parent: &Dict<'_>,
    targets: &Destinations<'_>,
    seen: &mut BTreeSet<Id>,
    depth: usize,
) -> Result<(Vec<Id>, bool)> {
    if depth == 64 {
        return Err(SaveError::Damaged);
    }
    let mut child = parent.get(b"First".as_slice()).and_then(Value::id);
    let mut children = Vec::new();
    let mut changed = false;
    while let Some(id) = child {
        if !seen.insert(id) {
            return Err(SaveError::Damaged);
        }
        let mut node = graph.dict(id)?.clone();
        child = node.get(b"Next".as_slice()).and_then(Value::id);
        let (nested, nested_changed) = outline_children(graph, &node, targets, seen, depth + 1)?;
        if targets.clear(graph, &mut node)? {
            changed = true;
            children.extend(nested);
            continue;
        }
        if nested_changed {
            changed = true;
            set_outline_children(graph, id, &mut node, &nested)?;
            graph.set(id, Value::Dict(node))?;
        }
        children.push(id);
    }
    Ok((children, changed))
}

fn set_outline_children(
    graph: &mut Graph<'_>,
    id: Id,
    dict: &mut Dict<'_>,
    children: &[Id],
) -> Result<()> {
    let closed = dict
        .get(b"Count".as_slice())
        .and_then(Value::integer)
        .is_some_and(|v| v < 0);
    set_ref(dict, b"First", children.first().copied());
    set_ref(dict, b"Last", children.last().copied());
    let mut visible = children.len() as i64;
    for (index, &child) in children.iter().enumerate() {
        let mut node = graph.dict(child)?.clone();
        visible = visible
            .checked_add(
                node.get(b"Count".as_slice())
                    .and_then(Value::integer)
                    .unwrap_or(0)
                    .max(0),
            )
            .ok_or(SaveError::Damaged)?;
        set_ref(&mut node, b"Parent", Some(id));
        set_ref(
            &mut node,
            b"Prev",
            index.checked_sub(1).map(|i| children[i]),
        );
        set_ref(&mut node, b"Next", children.get(index + 1).copied());
        graph.set(child, Value::Dict(node))?;
    }
    if visible == 0 {
        dict.remove(b"Count".as_slice());
    } else {
        dict.insert(
            b"Count".to_vec(),
            Value::Integer(if closed { -visible } else { visible }),
        );
    }
    Ok(())
}

fn set_ref(dict: &mut Dict<'_>, key: &[u8], id: Option<Id>) {
    if let Some(id) = id {
        dict.insert(key.to_vec(), Value::Ref(id));
    } else {
        dict.remove(key);
    }
}

fn prune_fields<'a>(
    graph: &mut Graph<'a>,
    fields: &[Value<'a>],
    seen: &mut BTreeSet<Id>,
    removed: &mut BTreeSet<Id>,
    depth: usize,
) -> Result<Vec<Value<'a>>> {
    if depth == 64 {
        return Err(SaveError::Damaged);
    }
    let mut kept = Vec::new();
    for field in fields {
        let id = field.id().ok_or(SaveError::Unsupported)?;
        if !seen.insert(id) {
            return Err(SaveError::Damaged);
        }
        if removed.contains(&id) {
            continue;
        }
        let mut dict = graph.dict(id)?.clone();
        if let Some(children) = dict.get(b"Kids".as_slice()) {
            let old = array(graph, children)?.to_vec();
            let new = prune_fields(graph, &old, seen, removed, depth + 1)?;
            if new != old {
                if new.is_empty() {
                    removed.insert(id);
                    continue;
                }
                dict.insert(b"Kids".to_vec(), Value::Array(new));
                graph.set(id, Value::Dict(dict))?;
            }
        }
        kept.push(field.clone());
    }
    Ok(kept)
}

fn remove_references<'a>(values: &[Value<'a>], removed: &BTreeSet<Id>) -> Vec<Value<'a>> {
    values
        .iter()
        .filter(|v| v.id().is_none_or(|id| !removed.contains(&id)))
        .cloned()
        .collect()
}

fn collect_structure_key(
    graph: &Graph<'_>,
    dict: &Dict<'_>,
    key: &[u8],
    removed: &mut BTreeSet<i64>,
) -> Result<()> {
    if let Some(value) = dict.get(key) {
        let number = graph.resolve(value)?.integer().ok_or(SaveError::Damaged)?;
        removed.insert(number);
    }
    Ok(())
}

fn prune_structure(graph: &mut Graph<'_>, root: Id, tree: &mut PageTree<'_>) -> Result<()> {
    let mut dict = graph.dict(root)?.clone();
    if let Some(kids) = dict.get(b"K".as_slice()).cloned() {
        let mut seen = BTreeSet::new();
        if let Some(kept) = structure_kids(graph, &kids, tree, &mut seen, false, 0)? {
            dict.insert(b"K".to_vec(), kept);
        } else {
            dict.remove(b"K".as_slice());
        }
    }
    if let Some(parent_tree) = dict.get(b"ParentTree".as_slice()).cloned() {
        let old = number_tree(graph, &parent_tree)?;
        let mut updated = Vec::new();
        let mut changed = false;
        for (key, value) in old {
            if tree.removed_structure_keys.contains(&key)
                || value.id().is_some_and(|id| tree.forbidden.contains(&id))
            {
                changed = true;
                continue;
            }
            let new = if let Value::Array(values) = graph.resolve(&value)? {
                let remapped: Vec<_> = values
                    .iter()
                    .map(|v| {
                        if v.id().is_some_and(|id| tree.forbidden.contains(&id)) {
                            Value::Atom(b"null")
                        } else {
                            v.clone()
                        }
                    })
                    .collect();
                if remapped == *values {
                    value
                } else {
                    changed = true;
                    Value::Array(remapped)
                }
            } else {
                value
            };
            updated.extend([Value::Integer(key), new]);
        }
        if changed {
            let mut parent = as_dict(graph.resolve(&parent_tree)?)?.clone();
            parent.remove(b"Kids".as_slice());
            parent.remove(b"Limits".as_slice());
            parent.insert(b"Nums".to_vec(), Value::Array(updated));
            replace_dict(graph, &mut dict, b"ParentTree", &parent_tree, parent)?;
        }
    }
    if let Some(id_tree) = dict.get(b"IDTree".as_slice()).cloned() {
        let mut old = Vec::new();
        pairs(graph, &id_tree, b"Names", &mut BTreeSet::new(), &mut old, 0)?;
        let mut kept = Vec::new();
        let mut removed = false;
        for (key, value) in old {
            if value.id().is_some_and(|id| tree.forbidden.contains(&id)) {
                removed = true;
            } else {
                kept.extend([key.clone(), value.clone()]);
            }
        }
        if removed {
            let mut identities = as_dict(graph.resolve(&id_tree)?)?.clone();
            identities.remove(b"Kids".as_slice());
            identities.remove(b"Limits".as_slice());
            identities.insert(b"Names".to_vec(), Value::Array(kept));
            replace_dict(graph, &mut dict, b"IDTree", &id_tree, identities)?;
        }
    }
    graph.set(root, Value::Dict(dict))
}

fn structure_kids<'a>(
    graph: &mut Graph<'a>,
    value: &Value<'a>,
    tree: &mut PageTree<'_>,
    seen: &mut BTreeSet<Id>,
    inherited_deleted_page: bool,
    depth: usize,
) -> Result<Option<Value<'a>>> {
    if depth == 96 || value.id().is_some_and(|id| !seen.insert(id)) {
        return Err(SaveError::Damaged);
    }
    let resolved = graph.resolve(value)?.clone();
    let changed = match resolved {
        Value::Array(items) => {
            let mut kept = Vec::new();
            for item in &items {
                if let Some(item) =
                    structure_kids(graph, item, tree, seen, inherited_deleted_page, depth + 1)?
                {
                    kept.push(item);
                }
            }
            if kept.is_empty() && !items.is_empty() {
                None
            } else {
                Some(Value::Array(kept))
            }
        }
        Value::Dict(mut node) => {
            let page = node.get(b"Pg".as_slice()).and_then(Value::id);
            let deleted_page = page.map_or(inherited_deleted_page, |id| {
                tree.removed_pages.contains(&id)
            });
            let deleted_object = node
                .get(b"Obj".as_slice())
                .and_then(Value::id)
                .is_some_and(|id| tree.removed_annotations.contains(&id));
            let item =
                node.contains_key(b"MCID".as_slice()) || node.contains_key(b"Obj".as_slice());
            if deleted_object || (deleted_page && item) {
                None
            } else {
                if deleted_page {
                    node.remove(b"Pg".as_slice());
                }
                if let Some(kids) = node.get(b"K".as_slice()).cloned() {
                    if let Some(kept) =
                        structure_kids(graph, &kids, tree, seen, deleted_page, depth + 1)?
                    {
                        node.insert(b"K".to_vec(), kept);
                    } else {
                        node.remove(b"K".as_slice());
                    }
                }
                if deleted_page && !node.contains_key(b"K".as_slice()) {
                    None
                } else {
                    Some(Value::Dict(node))
                }
            }
        }
        atom => (!inherited_deleted_page).then_some(atom),
    };
    if let Some(id) = value.id() {
        if let Some(changed) = changed {
            graph.set(id, changed)?;
            Ok(Some(value.clone()))
        } else {
            tree.forbidden.insert(id);
            Ok(None)
        }
    } else {
        Ok(changed)
    }
}
