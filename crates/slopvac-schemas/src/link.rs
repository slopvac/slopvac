use std::collections::{BTreeMap, BTreeSet};

use schemars::json_schema;
use serde_json::{Map, Value};

use crate::error::{Error, Result};

const LOCAL: &str = "#/$defs/";

/// Point every `$defs` entry that an imported file publishes at that file.
///
/// `root` is the schema generated for `file`; `imports` are the finished schemas of the files
/// it may reference, by file name. For each local definition an import also has, the local
/// copy must equal the import's (else two Rust types share a schema name). Each
/// `#/$defs/X...` reference to such a definition becomes `<owner>#/$defs/X...`, and the local
/// copy is removed. When the file has a root shape, local definitions it no longer reaches are
/// removed too.
pub fn link_shared_defs(
    file: &'static str,
    root: &mut Value,
    imports: &[(&'static str, &Value)],
) -> Result<()> {
    link_shared_defs_keeping(file, root, imports, &[])
}

/// As [`link_shared_defs`], with the definitions named in `keep` counted as roots. A local one
/// stays, so does every local definition it reaches, and their references link and qualify
/// like those of the root shape. A kept name that an import publishes becomes a `$ref`-only
/// definition that points at the owner, so a reference to this file's copy keeps resolving.
pub fn link_shared_defs_keeping(
    file: &'static str,
    root: &mut Value,
    imports: &[(&'static str, &Value)],
    keep: &[&str],
) -> Result<()> {
    let owners = owners(file, imports)?;
    let Some(object) = root.as_object_mut() else {
        return Err(Error::NotAnObject { file });
    };
    let mut defs = match object.remove("$defs") {
        Some(Value::Object(defs)) => defs,
        _ => Map::new(),
    };
    let mut aliases = Map::new();
    for name in keep {
        if let Some((owner, _)) = owners.get(*name) {
            aliases.insert((*name).to_owned(), alias(owner, name));
        } else if !defs.contains_key(*name) {
            return Err(Error::UnknownKeep {
                file,
                def: (*name).to_owned(),
            });
        }
    }
    for (name, local) in &defs {
        if let Some((owner, published)) = owners.get(name.as_str()) {
            let mut local = local.clone();
            qualify(&mut local, &|def| owners.get(def).map(|(f, _)| *f));
            let mut published = (*published).clone();
            qualify(&mut published, &|_| Some(*owner));
            if local != published {
                return Err(Error::SharedDefDiffers {
                    file,
                    def: name.clone(),
                    owner,
                });
            }
        }
    }
    defs.retain(|name, _| !owners.contains_key(name.as_str()));
    let owner_of = |def: &str| owners.get(def).map(|(f, _)| *f);
    for def in defs.values_mut() {
        qualify(def, &owner_of);
    }
    let mut shape = Value::Object(std::mem::take(object));
    qualify(&mut shape, &owner_of);
    let Value::Object(shape) = shape else {
        return Err(Error::NotAnObject { file });
    };
    *object = shape;
    if has_root_shape(object) {
        let reached = reachable(object, &defs, keep);
        defs.retain(|name, _| reached.contains(name));
    }
    defs.extend(aliases);
    if !defs.is_empty() {
        object.insert("$defs".into(), Value::Object(defs));
    }
    Ok(())
}

/// Write each named local definition in place of every reference to it, and drop it from
/// `$defs`, so it is published only where its owner publishes it. Keywords beside a `$ref`
/// (a description, say) are kept and win over the definition's own. Returns every copy as it
/// is written at each reference, with one exception: an [`ANNOTATIONS`] keyword beside the
/// reference is set back to the definition's own value, so only annotations may differ
/// between copies. A definition on the list that nothing references is dropped and returns no
/// copy.
///
/// # Errors
/// [`Error::InlineRecursive`] when a written copy would reach its own definition again,
/// since writing it in place would never end.
pub(crate) fn inline_defs(
    file: &'static str,
    root: &mut Value,
    names: &[&str],
) -> Result<Vec<(String, Value)>> {
    let Some(object) = root.as_object_mut() else {
        return Err(Error::NotAnObject { file });
    };
    let mut defs = match object.remove("$defs") {
        Some(Value::Object(defs)) => defs,
        _ => Map::new(),
    };
    let mut bodies = Map::new();
    for name in names {
        let Some(body) = defs.remove(*name) else {
            return Err(Error::UnknownInline {
                file,
                def: (*name).to_owned(),
            });
        };
        if !body.is_object() {
            return Err(Error::InlineBoolean {
                file,
                def: (*name).to_owned(),
            });
        }
        bodies.insert((*name).to_owned(), body);
    }
    let mut inliner = Inliner {
        file,
        bodies: &bodies,
        expanding: Vec::new(),
        copies: Vec::new(),
        failure: None,
    };
    for def in defs.values_mut() {
        inliner.expand(def);
    }
    let mut shape = Value::Object(std::mem::take(object));
    inliner.expand(&mut shape);
    if let Some(err) = inliner.failure {
        return Err(err);
    }
    let copies = inliner.copies;
    let Value::Object(shape) = shape else {
        return Err(Error::NotAnObject { file });
    };
    *object = shape;
    if !defs.is_empty() {
        object.insert("$defs".into(), Value::Object(defs));
    }
    Ok(copies)
}

/// The definition that only forwards to `name` in `owner`.
fn alias(owner: &str, name: &str) -> Value {
    json_schema!({"$ref": format!("{owner}{LOCAL}{name}")}).to_value()
}

/// Whether `def` only forwards to the definition of the same `name` in `owner`: it
/// republishes that definition, so it is not a second definition of the name.
pub(crate) fn is_alias_of(def: &Value, owner: &str, name: &str) -> bool {
    *def == alias(owner, name)
}

/// The file `def` forwards to when it only forwards to the definition of the same `name`
/// there, as [`alias`] writes it.
fn alias_owner<'a>(def: &'a Value, name: &str) -> Option<&'a str> {
    let map = def.as_object().filter(|map| map.len() == 1)?;
    let (owner, rest) = map.get("$ref")?.as_str()?.split_once(LOCAL)?;
    (rest == name && !owner.is_empty()).then_some(owner)
}

/// Rewrite every reference in `schema` to name the file it resolves in: a local reference to
/// a definition an import publishes names that import, and any other local reference names
/// `file`. Two copies of a definition from different files then compare equal only when
/// their references reach the same definitions.
pub(crate) fn resolve_refs(
    file: &'static str,
    schema: &mut Value,
    imports: &[(&'static str, &Value)],
) -> Result<()> {
    let owners = owners(file, imports)?;
    qualify(schema, &|def| {
        Some(owners.get(def).map_or(file, |(f, _)| *f))
    });
    Ok(())
}

/// Keywords beside an inlined `$ref` that a copy may carry without counting as drift. Each is
/// an annotation or a comment: it never changes which instances a schema accepts, so a copy
/// that differs from the published definition only here still validates the same data.
///
/// - `description`, `title`: human text about the value at this place.
/// - `default`, `examples`: sample values; a validator does not apply them.
/// - `deprecated`, `readOnly`, `writeOnly`: usage hints that a validator reports, not checks.
/// - `$comment`: a note for schema maintainers.
///
/// Any other keyword beside the reference, such as `pattern`, `type` or `enum`, changes the
/// constraint written in place, so it is compared.
const ANNOTATIONS: [&str; 8] = [
    "description",
    "title",
    "default",
    "examples",
    "deprecated",
    "readOnly",
    "writeOnly",
    "$comment",
];

/// Writes inlined definitions in place of their references, and records each copy it writes.
struct Inliner<'a> {
    file: &'static str,
    bodies: &'a Map<String, Value>,
    /// The definitions whose copies are being written, outermost first.
    expanding: Vec<String>,
    copies: Vec<(String, Value)>,
    failure: Option<Error>,
}

impl Inliner<'_> {
    fn fail(&mut self, err: Error) {
        self.failure.get_or_insert(err);
    }

    /// Replace each object whose `$ref` names a definition in `bodies` with that definition
    /// plus the object's other keywords. A reference into such a definition fails with
    /// [`Error::InlinePointer`], and a reference to a definition already being written fails
    /// with [`Error::InlineRecursive`].
    fn expand(&mut self, schema: &mut Value) {
        match schema {
            Value::Object(map) => {
                let target = map
                    .get("$ref")
                    .and_then(Value::as_str)
                    .and_then(|r| r.strip_prefix(LOCAL))
                    .map(str::to_owned);
                if let Some(rest) = target {
                    if let Some(Value::Object(body)) = self.bodies.get(rest.as_str()) {
                        self.write_in_place(map, rest, body.clone());
                        return;
                    }
                    if self.bodies.contains_key(def_name(&rest)) {
                        let def = def_name(&rest).to_owned();
                        self.fail(Error::InlinePointer {
                            file: self.file,
                            def,
                        });
                    }
                }
                self.members(map);
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.expand(item)),
            _ => {}
        }
    }

    fn write_in_place(
        &mut self,
        map: &mut Map<String, Value>,
        def: String,
        body: Map<String, Value>,
    ) {
        if self.expanding.contains(&def) {
            self.fail(Error::InlineRecursive {
                file: self.file,
                def,
            });
            return;
        }
        map.remove("$ref");
        // The siblings come from the caller, so they are walked with the caller's stack.
        let mut siblings = std::mem::take(map);
        self.members(&mut siblings);
        // The definition's own value of each annotation that a sibling replaces.
        let own: Vec<(String, Option<Value>)> = siblings
            .keys()
            .filter(|key| ANNOTATIONS.contains(&key.as_str()))
            .map(|key| (key.clone(), body.get(key).cloned()))
            .collect();
        // The body is walked whole with `def` on the stack, so a body that is itself a
        // reference (an alias) is replaced too, and an alias cycle back to `def` is refused.
        self.expanding.push(def);
        let mut body = Value::Object(body);
        self.expand(&mut body);
        let def = self.expanding.pop().unwrap_or_default();
        if let Value::Object(body) = body {
            *map = body;
        }
        map.extend(siblings);
        let mut copy = map.clone();
        for (key, value) in own {
            match value {
                Some(value) => copy.insert(key, value),
                None => copy.remove(&key),
            };
        }
        self.copies.push((def, Value::Object(copy)));
    }

    fn members(&mut self, map: &mut Map<String, Value>) {
        for (key, member) in map.iter_mut() {
            match key.as_str() {
                keyword if DATA.contains(&keyword) => {}
                keyword if NAMED.contains(&keyword) => {
                    if let Value::Object(named) = member {
                        named.values_mut().for_each(|sub| self.expand(sub));
                    }
                }
                _ => self.expand(member),
            }
        }
    }
}

/// Definition name to owning file and its published definition.
fn owners<'a>(
    file: &'static str,
    imports: &[(&'static str, &'a Value)],
) -> Result<BTreeMap<&'a str, (&'static str, &'a Value)>> {
    let mut owners: BTreeMap<&str, (&'static str, &Value)> = BTreeMap::new();
    for (import, schema) in imports {
        let Some(defs) = schema.get("$defs").and_then(Value::as_object) else {
            continue;
        };
        for (name, def) in defs
            .iter()
            .filter(|(name, def)| alias_owner(def, name).is_none())
        {
            if let Some((first, _)) = owners.insert(name.as_str(), (import, def)) {
                return Err(Error::AmbiguousOwner {
                    file,
                    def: name.clone(),
                    first,
                    second: import,
                });
            }
        }
    }
    Ok(owners)
}

/// Keywords whose value is instance data, not a schema.
const DATA: [&str; 4] = ["const", "enum", "default", "examples"];
/// Keywords whose value maps names to schemas; the names are not keywords.
const NAMED: [&str; 4] = [
    "properties",
    "patternProperties",
    "$defs",
    "dependentSchemas",
];

/// Call `f` on the target of every `$ref` in `schema` and its subschemas.
fn each_ref(schema: &mut Value, f: &mut dyn FnMut(&mut String)) {
    match schema {
        Value::Object(map) => {
            for (key, member) in map.iter_mut() {
                match key.as_str() {
                    "$ref" => {
                        if let Value::String(target) = member {
                            f(target);
                        }
                    }
                    keyword if DATA.contains(&keyword) => {}
                    keyword if NAMED.contains(&keyword) => {
                        if let Value::Object(named) = member {
                            named.values_mut().for_each(|sub| each_ref(sub, f));
                        }
                    }
                    _ => each_ref(member, f),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| each_ref(item, f)),
        _ => {}
    }
}

/// Rewrite each local reference `#/$defs/X...` to `<file>#/$defs/X...` where `owner_of(X)`
/// names a file.
fn qualify(value: &mut Value, owner_of: &dyn Fn(&str) -> Option<&'static str>) {
    each_ref(value, &mut |target| {
        if let Some(rest) = target.strip_prefix(LOCAL)
            && let Some(owner) = owner_of(def_name(rest))
        {
            *target = format!("{owner}{target}");
        }
    });
}

/// The definition name at the start of a pointer tail such as `LineCol/properties/line`.
fn def_name(rest: &str) -> &str {
    rest.split('/').next().unwrap_or(rest)
}

/// Whether the schema validates something itself, rather than only holding `$defs`.
fn has_root_shape(object: &Map<String, Value>) -> bool {
    object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "$schema" | "$id" | "$comment" | "title" | "description" | "$defs"
        )
    })
}

/// Names of the local definitions reached from the root shape, directly or through other
/// local definitions.
fn reachable(
    object: &Map<String, Value>,
    defs: &Map<String, Value>,
    keep: &[&str],
) -> BTreeSet<String> {
    let shape: Map<String, Value> = object
        .iter()
        .filter(|(key, _)| *key != "$defs")
        .map(|(key, member)| (key.clone(), member.clone()))
        .collect();
    let mut queue = local_refs(Value::Object(shape));
    queue.extend(keep.iter().map(|name| (*name).to_owned()));
    let mut seen = BTreeSet::new();
    while let Some(name) = queue.pop() {
        if seen.insert(name.clone())
            && let Some(def) = defs.get(&name)
        {
            queue.extend(local_refs(def.clone()));
        }
    }
    seen
}

/// The definition names of the local references in `schema`.
fn local_refs(mut schema: Value) -> Vec<String> {
    let mut names = Vec::new();
    each_ref(&mut schema, &mut |target| {
        if let Some(rest) = target.strip_prefix(LOCAL) {
            names.push(def_name(rest).to_owned());
        }
    });
    names
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn common() -> Value {
        json!({"$defs": {
            "Span": {"type": "object", "properties": {"start": {"type": "integer"}}},
            "Edit": {"type": "object", "properties": {"span": {"$ref": "#/$defs/Span"}}},
        }})
    }

    #[test]
    fn a_def_another_file_owns_is_referenced_there_and_dropped_here() {
        let mut report = json!({
            "type": "object",
            "properties": {
                "fix": {"$ref": "#/$defs/Fix"},
                "start": {"$ref": "#/$defs/Span/properties/start"},
            },
            "$defs": {
                "Fix": {"type": "array", "items": {"$ref": "#/$defs/Edit"}},
                "Edit": {"type": "object", "properties": {"span": {"$ref": "#/$defs/Span"}}},
                "Span": {"type": "object", "properties": {"start": {"type": "integer"}}},
            },
        });
        link_shared_defs(
            "lint-report.schema.json",
            &mut report,
            &[("common.schema.json", &common())],
        )
        .unwrap();
        assert_eq!(
            report,
            json!({
                "type": "object",
                "properties": {
                    "fix": {"$ref": "#/$defs/Fix"},
                    "start": {"$ref": "common.schema.json#/$defs/Span/properties/start"},
                },
                "$defs": {
                    "Fix": {"type": "array", "items": {"$ref": "common.schema.json#/$defs/Edit"}},
                },
            })
        );
    }

    #[test]
    fn a_local_def_the_root_no_longer_reaches_is_dropped() {
        let mut schema = json!({
            "type": "object",
            "$defs": {"Unused": {"type": "string"}, "Kept": {"type": "integer"}},
            "properties": {"n": {"$ref": "#/$defs/Kept"}},
        });
        link_shared_defs("x.schema.json", &mut schema, &[]).unwrap();
        assert_eq!(schema["$defs"], json!({"Kept": {"type": "integer"}}));
    }

    #[test]
    fn a_defs_only_file_keeps_every_def() {
        let mut schema = common();
        link_shared_defs("common.schema.json", &mut schema, &[]).unwrap();
        assert_eq!(schema, common());
    }

    #[test]
    fn a_local_def_that_differs_from_the_owners_is_an_error() {
        let mut report = json!({
            "$ref": "#/$defs/Span",
            "$defs": {"Span": {"type": "string"}},
        });
        let err = link_shared_defs(
            "lint-report.schema.json",
            &mut report,
            &[("common.schema.json", &common())],
        )
        .unwrap_err();
        assert!(matches!(err, Error::SharedDefDiffers { ref def, .. } if def == "Span"));
    }

    #[test]
    fn two_imports_that_define_one_name_are_an_error() {
        let mut schema = json!({"$ref": "#/$defs/Span"});
        let other = json!({"$defs": {"Span": {"type": "string"}}});
        let err = link_shared_defs(
            "x.schema.json",
            &mut schema,
            &[
                ("common.schema.json", &common()),
                ("rule.schema.json", &other),
            ],
        )
        .unwrap_err();
        assert!(matches!(err, Error::AmbiguousOwner { ref def, .. } if def == "Span"));
    }

    #[test]
    fn keeping_a_def_the_file_lacks_fails_in_the_linker() {
        let mut schema = json!({"type": "object", "$defs": {"Used": {"type": "string"}}});
        let err =
            link_shared_defs_keeping("x.schema.json", &mut schema, &[], &["Missing"]).unwrap_err();
        assert!(matches!(err, Error::UnknownKeep { ref def, .. } if def == "Missing"));
    }

    #[test]
    fn keeping_a_def_that_an_import_publishes_leaves_a_ref_only_alias() {
        let mut schema = json!({
            "type": "object",
            "$defs": {"Span": {"type": "object", "properties": {"start": {"type": "integer"}}}},
        });
        link_shared_defs_keeping(
            "x.schema.json",
            &mut schema,
            &[("common.schema.json", &common())],
            &["Span"],
        )
        .unwrap();
        assert_eq!(
            schema["$defs"],
            json!({"Span": {"$ref": "common.schema.json#/$defs/Span"}})
        );
    }

    #[test]
    fn a_kept_alias_needs_no_local_definition() {
        let mut schema = json!({"type": "object"});
        link_shared_defs_keeping(
            "x.schema.json",
            &mut schema,
            &[("common.schema.json", &common())],
            &["Span"],
        )
        .unwrap();
        assert_eq!(
            schema["$defs"],
            json!({"Span": {"$ref": "common.schema.json#/$defs/Span"}})
        );
    }

    #[test]
    fn a_kept_def_that_differs_from_the_owners_is_an_error() {
        let mut schema = json!({"type": "object", "$defs": {"Span": {"type": "string"}}});
        let err = link_shared_defs_keeping(
            "x.schema.json",
            &mut schema,
            &[("common.schema.json", &common())],
            &["Span"],
        )
        .unwrap_err();
        assert!(matches!(err, Error::SharedDefDiffers { ref def, .. } if def == "Span"));
    }

    #[test]
    fn a_property_named_like_a_data_keyword_is_still_a_schema() {
        let mut schema = json!({
            "type": "object",
            "properties": {"examples": {"items": {"$ref": "#/$defs/Span"}}},
        });
        link_shared_defs(
            "x.schema.json",
            &mut schema,
            &[("common.schema.json", &common())],
        )
        .unwrap();
        assert_eq!(
            schema["properties"]["examples"]["items"]["$ref"],
            "common.schema.json#/$defs/Span"
        );
    }

    #[test]
    fn instance_values_that_look_like_references_are_left_alone() {
        let mut schema = json!({"const": {"$ref": "#/$defs/Span"}});
        link_shared_defs(
            "x.schema.json",
            &mut schema,
            &[("common.schema.json", &common())],
        )
        .unwrap();
        assert_eq!(schema, json!({"const": {"$ref": "#/$defs/Span"}}));
    }
}
